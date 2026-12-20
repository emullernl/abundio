//! App-global GitHub PR poller. See ADR-0019 and ADR-0095.
//!
//! Runs **once for the whole application** (not per Window). On a focus-adaptive
//! cadence it makes one `gh api graphql` call for this computer's account (both
//! PR lists, with CI + approval status). For a repository on a Host that this
//! account cannot see, it asks that Host's own account with `pr_host_fetch`
//! (ADR-0095). It then:
//!   - broadcasts the merged lists as `pr-state` to every Window (display data);
//!   - diffs each source against its own previous baseline and emits
//!     `pr-changes` to **one** profile-bound Window (the focused one, else any)
//!     so N Windows don't each fire duplicate OS notifications.
//!
//! Cadence: the user-configured interval (default 5 min, 1–30) while any Window
//! is frontmost, else a fixed 1 hour. "Off" disables timer + focus fetches; the
//! manual Refresh command still does a one-shot fetch (bypasses both).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Notify;

use crate::error::AbundioError;
use crate::gh_commands::{self, HostPrAnswer, PrSource, PullRequest, RepoVisibility};
use crate::host_router::{CallError, HostRouter};
use crate::hosts;

/// Delay before the first poll so it stays off the launch critical path.
const INITIAL_DELAY: Duration = Duration::from_secs(2);
/// Fixed cadence while the app is backgrounded (no Window focused).
const BACKGROUND_INTERVAL_MINS: u32 = 60;
/// Default focused cadence; mirrors the frontend setting default.
const DEFAULT_INTERVAL_MINS: u32 = 5;
/// How long a Host's answer is waited for, and when it is given up.
pub const HOST_TIMEOUT: Duration = Duration::from_secs(30);
/// How often a repository's visibility is asked again (manual Refresh, a new
/// repository and a change of sign-in ask sooner).
const VISIBILITY_MAX_AGE: Duration = Duration::from_secs(3600);
/// The Client name the poller uses for its calls to a Host.
const POLL_CLIENT: &str = "pr-poller";

// ── Event payloads (frontend-bound, camelCase) ──

#[derive(Debug, Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrStatePayload {
	pub available: bool,
	pub authenticated: bool,
	pub review_requested: Vec<PullRequest>,
	pub mine: Vec<PullRequest>,
	pub error: Option<String>,
	/// Why the unread markers couldn't be fetched (e.g. a fine-grained token
	/// with no notifications access). The PR lists are still good; the panel
	/// shows a quiet note instead of letting "no markers" pass as "all read".
	pub unread_error: Option<String>,
	/// Repositories this computer's account cannot see (lower-case). Includes
	/// every Window's repositories when `gh` is missing or not signed in here.
	pub not_visible: Vec<String>,
	/// The Hosts the Windows' repositories belong to: connection and `gh`
	/// state, and which asked repositories their account can see.
	pub hosts: Vec<HostPrState>,
	/// Whether this emission ends the poll. The computer's result is sent
	/// first with `false`; the Refresh spinner stops only on a `true`.
	pub complete: bool,
}

#[derive(Debug, Serialize, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct HostPrState {
	pub host_id: String,
	pub host_name: String,
	pub connected: bool,
	pub gh_available: bool,
	pub gh_authenticated: bool,
	pub account: Option<String>,
	pub mac: bool,
	/// A failed or timed-out check, shown in place of "cannot see" and "not
	/// connected".
	pub error: Option<String>,
	pub visible_repositories: Vec<String>,
	/// Asked repositories whose visibility was unknown: never "cannot see".
	pub unknown_repositories: Vec<String>,
	/// Why this Host's unread markers could not be fetched, if they could not.
	pub unread_error: Option<String>,
	/// Whether this Host has answered any poll yet (stops a false "gh missing"
	/// before its first answer).
	pub answered: bool,
	/// When this Host last answered, in milliseconds since the Unix epoch.
	pub last_updated: Option<u64>,
}

/// A single notification-worthy change, with a preformatted `body`. The
/// receiving Window adds the profile-aware title and workspace-routing payload.
#[derive(Debug, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PrChange {
	pub kind: String,
	pub body: String,
}

/// One repository a Window shows, with the Host it belongs to (`None`: this
/// computer) and whether it is its Workspace's main remote.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowRepository {
	pub repository: String,
	pub host_id: Option<String>,
	pub main: bool,
}

// ── Shared state (cloned into the background task) ──

#[derive(Debug, Clone, Default)]
struct HostResult {
	host_name: String,
	connected: bool,
	gh_available: bool,
	gh_authenticated: bool,
	account: Option<String>,
	mac: bool,
	error: Option<String>,
	visible_repositories: HashSet<String>,
	unknown_repositories: HashSet<String>,
	unread_error: Option<String>,
	answered: bool,
	review_requested: Vec<PullRequest>,
	mine: Vec<PullRequest>,
	last_updated: Option<u64>,
}

#[derive(Debug, Clone, Default)]
struct SourceBaseline {
	review: Vec<PullRequest>,
	mine: Vec<PullRequest>,
	/// Lower-case repositories this source covered last time.
	repos: HashSet<String>,
}

#[derive(Debug, Clone, Default)]
struct LocalPoll {
	available: bool,
	authenticated: bool,
	review: Vec<PullRequest>,
	mine: Vec<PullRequest>,
	error: Option<String>,
	unread_error: Option<String>,
	good: bool,
}

#[derive(Clone)]
struct PollerShared {
	interval_minutes: Arc<AtomicU32>,
	enabled: Arc<AtomicBool>,
	notify: Arc<Notify>,
	/// Set by manual refresh — forces a fetch this iteration (ignores
	/// `enabled` and the min-gap).
	force_fetch: Arc<AtomicBool>,
	/// Set by manual refresh — recheck visibility and Host sign-in too.
	force_visibility: Arc<AtomicBool>,
	/// Set on window focus-gain — fetches only if `enabled` and the min-gap
	/// (= the focused interval) has elapsed.
	focus_pending: Arc<AtomicBool>,
	/// Each Window's repositories, by Window label.
	window_repos: Arc<Mutex<HashMap<String, Vec<WindowRepository>>>>,
	/// (Host id or none, repository) pairs already reported by some Window:
	/// a set change triggers work only for pairs not seen before.
	seen_repo_hosts: Arc<Mutex<HashSet<(Option<String>, String)>>>,
	/// Lower-case repository → what this computer's account's answer was.
	visibility: Arc<Mutex<HashMap<String, RepoVisibility>>>,
	visibility_checked_at: Arc<Mutex<Option<Instant>>>,
	visibility_checked_auth: Arc<Mutex<Option<(bool, bool)>>>,
	/// Host id → its last state and last good result.
	hosts: Arc<Mutex<HashMap<String, HostResult>>>,
	/// Source name (`local` or the Host id) → its last good lists, for the
	/// notification diff.
	baselines: Arc<Mutex<HashMap<String, SourceBaseline>>>,
	last: Arc<Mutex<Option<PrStatePayload>>>,
	/// Last complete payload with this computer's result good — kept separate
	/// from `last` so unread-clearing tests and snapshots stay consistent.
	last_success: Arc<Mutex<Option<PrStatePayload>>>,
	last_fetch: Arc<Mutex<Option<Instant>>>,
}

pub struct PrPoller {
	shared: PollerShared,
}

impl Default for PrPoller {
	fn default() -> Self {
		Self::new()
	}
}

impl PrPoller {
	pub fn new() -> Self {
		Self {
			shared: PollerShared {
				interval_minutes: Arc::new(AtomicU32::new(DEFAULT_INTERVAL_MINS)),
				// Off until the frontend pushes the persisted setting (mirrors
				// UpdaterState::auto_check, updater.rs). This guarantees the
				// PR's "zero when Off" promise with no startup race — the poller
				// never fetches before it knows the user's real config.
				enabled: Arc::new(AtomicBool::new(false)),
				notify: Arc::new(Notify::new()),
				force_fetch: Arc::new(AtomicBool::new(false)),
				force_visibility: Arc::new(AtomicBool::new(false)),
				focus_pending: Arc::new(AtomicBool::new(false)),
				window_repos: Arc::new(Mutex::new(HashMap::new())),
				seen_repo_hosts: Arc::new(Mutex::new(HashSet::new())),
				visibility: Arc::new(Mutex::new(HashMap::new())),
				visibility_checked_at: Arc::new(Mutex::new(None)),
				visibility_checked_auth: Arc::new(Mutex::new(None)),
				hosts: Arc::new(Mutex::new(HashMap::new())),
				baselines: Arc::new(Mutex::new(HashMap::new())),
				last: Arc::new(Mutex::new(None)),
				last_success: Arc::new(Mutex::new(None)),
				last_fetch: Arc::new(Mutex::new(None)),
			},
		}
	}

	/// Push the persisted frontend setting. Clamps the interval to 1–30 and
	/// wakes the loop so the new cadence / enabled-state takes effect now.
	pub fn set_config(&self, enabled: bool, minutes: u32) {
		let was_enabled = self.shared.enabled.swap(enabled, Ordering::Relaxed);
		self.shared
			.interval_minutes
			.store(minutes.clamp(1, 30), Ordering::Relaxed);
		// Just turned on (including the frontend's first push at startup) →
		// populate immediately instead of waiting for the first timer tick. A
		// redundant push from another Window (already on) does not refetch.
		if enabled && !was_enabled {
			self.shared.force_fetch.store(true, Ordering::Relaxed);
		}
		self.shared.notify.notify_one();
	}

	/// Manual Refresh: force an immediate one-shot fetch regardless of
	/// `enabled` or the min-gap.
	pub fn request_refresh(&self) {
		self.shared.force_fetch.store(true, Ordering::Relaxed);
		self.shared.notify.notify_one();
	}

	/// Window focus-gain: maybe fetch (gated by `enabled` + min-gap in the loop).
	pub fn on_focus(&self) {
		self.shared.focus_pending.store(true, Ordering::Relaxed);
		self.shared.notify.notify_one();
	}

	/// A Window's repositories: sent when its set changes. Changing only the
	/// set triggers work only for repositories not seen before; otherwise the
	/// normal times apply (ADR-0019).
	pub fn set_window_repos(&self, window: &str, repositories: Vec<WindowRepository>) {
		let pairs: Vec<(Option<String>, String)> = repositories
			.iter()
			.map(|r| (r.host_id.clone(), r.repository.to_lowercase()))
			.collect();
		self.shared
			.window_repos
			.lock()
			.unwrap()
			.insert(window.to_string(), repositories);
		let current_pairs: HashSet<(Option<String>, String)> = {
			let map = self.shared.window_repos.lock().unwrap();
			map.values()
				.flatten()
				.map(|r| (r.host_id.clone(), r.repository.to_lowercase()))
				.collect()
		};
		let new_any = {
			let mut seen = self.shared.seen_repo_hosts.lock().unwrap();
			// A pair no Window reports any more is forgotten, so reopening that
			// Workspace later asks again for its Host's PRs.
			seen.retain(|p| current_pairs.contains(p));
			let mut any = false;
			for p in &pairs {
				if seen.insert(p.clone()) {
					any = true;
				}
			}
			any
		};
		if new_any && self.shared.enabled.load(Ordering::Relaxed) {
			self.shared.force_fetch.store(true, Ordering::Relaxed);
			self.shared.notify.notify_one();
		}
	}

	/// A Host connected (or reconnected): whose repositories a Window shows
	/// asks again, unless polling is Off (a manual Refresh is the only thing
	/// that asks then).
	pub fn on_host_connected(&self, host: &str) {
		if !self.shared.enabled.load(Ordering::Relaxed) {
			return;
		}
		let has_repos = self
			.shared
			.window_repos
			.lock()
			.unwrap()
			.values()
			.flatten()
			.any(|r| r.host_id.as_deref() == Some(host));
		if has_repos {
			self.shared.force_fetch.store(true, Ordering::Relaxed);
			self.shared.notify.notify_one();
		}
	}

	/// Clear `thread_id`'s unread marker from the cached payloads and the Host
	/// cache. `host_id` names the account it belongs to (`None`: this
	/// computer). Returns whether any cached PR carried it — in either cache,
	/// so the caller's broadcast can never be skipped after a cache was mutated.
	pub fn clear_unread(&self, host_id: Option<&str>, thread_id: &str) -> bool {
		let in_baseline = {
			let mut guard = self.shared.last_success.lock().unwrap();
			guard
				.as_mut()
				.is_some_and(|p| clear_unread_in(p, host_id, thread_id))
		};
		let in_last = {
			let mut guard = self.shared.last.lock().unwrap();
			guard
				.as_mut()
				.is_some_and(|p| clear_unread_in(p, host_id, thread_id))
		};
		let in_host = match host_id {
			Some(id) => {
				let mut guard = self.shared.hosts.lock().unwrap();
				guard
					.get_mut(id)
					.is_some_and(|h| clear_unread_in_host(h, id, thread_id))
			}
			None => false,
		};
		in_baseline || in_last || in_host
	}

	/// Last emitted payload, for new Windows to hydrate from without a gh call.
	pub fn snapshot(&self) -> Option<PrStatePayload> {
		self.shared.last.lock().unwrap().clone()
	}

	fn shared(&self) -> PollerShared {
		self.shared.clone()
	}
}

/// Returns whether any PR in `payload` carried `thread_id` with source
/// `host_id`.
fn clear_unread_in(payload: &mut PrStatePayload, host_id: Option<&str>, thread_id: &str) -> bool {
	let mut hit = false;
	for pr in payload.review_requested.iter_mut().chain(payload.mine.iter_mut()) {
		let same_source = pr.source.as_ref().map(|s| s.host_id.as_str()) == host_id;
		if same_source && pr.unread_thread_id.as_deref() == Some(thread_id) {
			pr.unread_thread_id = None;
			hit = true;
		}
	}
	hit
}

fn clear_unread_in_host(host: &mut HostResult, host_id: &str, thread_id: &str) -> bool {
	let mut hit = false;
	for pr in host.review_requested.iter_mut().chain(host.mine.iter_mut()) {
		let same_source = pr.source.as_ref().map(|s| s.host_id.as_str()) == Some(host_id);
		if same_source && pr.unread_thread_id.as_deref() == Some(thread_id) {
			pr.unread_thread_id = None;
			hit = true;
		}
	}
	hit
}

/// True if any Abundio Window is frontmost (Settings included).
fn app_focused(app: &AppHandle) -> bool {
	app.webview_windows()
		.values()
		.any(|w| w.is_focused().unwrap_or(false))
}

/// Min-gap clock: has at least `interval_mins` elapsed since the last fetch?
fn gap_elapsed(shared: &PollerShared, interval_mins: u32) -> bool {
	match *shared.last_fetch.lock().unwrap() {
		Some(t) => t.elapsed() >= Duration::from_secs(interval_mins as u64 * 60),
		None => true,
	}
}

// ── Poll context: what the Windows show ──

struct PollContext {
	/// Lower-case repository → a spelling from the Windows.
	all_repos: HashMap<String, String>,
	/// Host id → the lower-case repositories some Window shows on it.
	by_host: HashMap<String, HashSet<String>>,
	host_ids: HashSet<String>,
	host_names: HashMap<String, String>,
}

fn build_context(shared: &PollerShared) -> PollContext {
	let mut ctx = PollContext {
		all_repos: HashMap::new(),
		by_host: HashMap::new(),
		host_ids: HashSet::new(),
		host_names: HashMap::new(),
	};
	for list in shared.window_repos.lock().unwrap().values() {
		for r in list {
			if !gh_commands::valid_repo_name(&r.repository) {
				continue;
			}
			let lower = r.repository.to_lowercase();
			ctx.all_repos.entry(lower.clone()).or_insert_with(|| r.repository.clone());
			if let Some(h) = &r.host_id {
				ctx.host_ids.insert(h.clone());
				ctx.by_host.entry(h.clone()).or_default().insert(lower);
			}
		}
	}
	for h in hosts::load() {
		ctx.host_names.insert(h.id, h.name);
	}
	ctx
}

// ── Visibility check ──

fn repo_hidden_locally(
	repo: &str,
	visibility: &HashMap<String, RepoVisibility>,
	available: bool,
	authenticated: bool,
) -> bool {
	if !available || !authenticated {
		true
	} else {
		visibility.get(repo) == Some(&RepoVisibility::NotVisible)
	}
}

/// Which repositories this poll asks GitHub about: all of them on a full
/// check; otherwise ones never checked, plus `Unknown` ones when the network
/// just worked (so a cold start offline does not hide Host PRs for an hour).
fn repos_to_check(
	lower_repos: &[String],
	visibility: &HashMap<String, RepoVisibility>,
	full: bool,
	retry_unknown: bool,
) -> Vec<String> {
	if full {
		return lower_repos.to_vec();
	}
	lower_repos
		.iter()
		.filter(|r| match visibility.get(*r) {
			None => true,
			Some(&RepoVisibility::Unknown) => retry_unknown,
			Some(_) => false,
		})
		.cloned()
		.collect()
}

fn update_visibility(
	shared: &PollerShared,
	ctx: &PollContext,
	available: bool,
	authenticated: bool,
	force: bool,
	retry_unknown: bool,
) {
	let now = Instant::now();
	let last_at = *shared.visibility_checked_at.lock().unwrap();
	let last_auth = *shared.visibility_checked_auth.lock().unwrap();
	let full = force
		|| last_at.is_none_or(|t| t.elapsed() >= VISIBILITY_MAX_AGE)
		|| last_auth != Some((available, authenticated));
	let lower_repos: Vec<String> = ctx.all_repos.keys().cloned().collect();
	if !available || !authenticated {
		// `gh` missing or not signed in counts as "cannot see" for a Host's
		// repositories, but is not a definite GitHub answer: the map keeps what
		// GitHub said last.
		if full {
			*shared.visibility_checked_at.lock().unwrap() = Some(now);
			*shared.visibility_checked_auth.lock().unwrap() = Some((available, authenticated));
		}
		return;
	}
	let to_check: Vec<String> = {
		let vis = shared.visibility.lock().unwrap();
		repos_to_check(&lower_repos, &vis, full, retry_unknown)
	};
	if !to_check.is_empty() {
		let names: Vec<String> = to_check
			.iter()
			.map(|r| ctx.all_repos.get(r).cloned().unwrap_or_else(|| r.clone()))
			.collect();
		let results = gh_commands::check_repositories_visibility(&names);
		let mut vis = shared.visibility.lock().unwrap();
		for (repo, v) in results {
			match v {
				// Unknown keeps the last answer; a first-time unknown is recorded
				// and asked again once the local account's network works.
				RepoVisibility::Unknown => {
					vis.entry(repo).or_insert(RepoVisibility::Unknown);
				}
				other => {
					vis.insert(repo, other);
				}
			}
		}
	}
	if full {
		*shared.visibility_checked_at.lock().unwrap() = Some(now);
		*shared
			.visibility_checked_auth
			.lock()
			.unwrap() = Some((available, authenticated));
	}
}

// ── Local fetch ──

fn fetch_local(available: bool, authenticated: bool) -> LocalPoll {
	if !available || !authenticated {
		return LocalPoll {
			available,
			authenticated,
			..Default::default()
		};
	}
	match gh_commands::fetch_prs() {
		Ok((review_requested, mine)) => {
			let (review_requested, mine, unread_error) =
				apply_local_unread(review_requested, mine);
			LocalPoll {
				available: true,
				authenticated: true,
				review: review_requested,
				mine,
				error: None,
				unread_error,
				good: true,
			}
		}
		Err(e) => LocalPoll {
			available: true,
			authenticated: true,
			review: Vec::new(),
			mine: Vec::new(),
			error: Some(pr_error_message(e)),
			unread_error: None,
			good: false,
		},
	}
}

/// A failure here costs only the markers, never the lists. With no PRs to
/// mark, `unread_since` is None and the call is skipped.
fn apply_local_unread(
	mut review_requested: Vec<PullRequest>,
	mut mine: Vec<PullRequest>,
) -> (Vec<PullRequest>, Vec<PullRequest>, Option<String>) {
	let unread = match gh_commands::unread_since(review_requested.iter().chain(&mine)) {
		Some(since) => gh_commands::fetch_unread_pr_threads(&since),
		None => Ok(Default::default()),
	};
	match unread {
		Ok(threads) => {
			gh_commands::apply_unread(&mut review_requested, &threads);
			gh_commands::apply_unread(&mut mine, &threads);
			(review_requested, mine, None)
		}
		Err(e) => (review_requested, mine, Some(pr_error_message(e))),
	}
}

/// User-facing text for a PR-fetch failure. `fetch_prs` only ever yields
/// `AbundioError::Git`, whose `Display` prepends a technical "Git error: " —
/// strip it so the friendly messages built in `gh_commands` (offline /
/// unparseable response) read cleanly in the panel.
fn pr_error_message(e: AbundioError) -> String {
	gh_commands::friendly_error(e)
}

// ── Host results ──

/// Whether a Host's link belongs to the repository it claims: it must start
/// with `https://github.com/<repository>/` (GitHub URLs are case-insensitive).
fn url_belongs_to_repo(url: &str, repo: &str) -> bool {
	let prefix = format!("https://github.com/{}/", repo.to_ascii_lowercase());
	let u = url.to_ascii_lowercase();
	u.starts_with(&prefix) && u.len() > prefix.len()
}

/// Accept a Host-sent PR only if its repository was asked for and its link
/// belongs to that repository; ignore any source the Host named and stamp ours.
fn accept_host_pr(
	pr: PullRequest,
	asked: &HashSet<String>,
	source: &PrSource,
) -> Option<PullRequest> {
	let repo = pr.repository.to_lowercase();
	if !asked.contains(&repo) || !url_belongs_to_repo(&pr.url, &pr.repository) {
		return None;
	}
	Some(PullRequest {
		source: Some(source.clone()),
		..pr
	})
}

fn host_failure_text(e: &CallError) -> Option<String> {
	match e {
		CallError::NotConnected(_) => None,
		CallError::ConnectionLost => Some("the connection was lost".to_string()),
		CallError::TimedOut => Some("timed out".to_string()),
		CallError::Failed(v) => Some(match v {
			serde_json::Value::String(s) => s.clone(),
			other => other
				.get("message")
				.and_then(|m| m.as_str())
				.map(str::to_string)
				.unwrap_or_else(|| other.to_string()),
		}),
	}
}

/// Apply one Host's answer to the shared state and diff its notifications.
#[allow(clippy::too_many_arguments)]
fn apply_host_result(
	shared: &PollerShared,
	ctx: &PollContext,
	router: &HostRouter,
	host_id: &str,
	asked_repos: &[String],
	result: Result<serde_json::Value, CallError>,
	prior_keys: &HashSet<(String, i32)>,
) -> Vec<PrChange> {
	let asked: HashSet<String> = asked_repos.iter().map(|r| r.to_lowercase()).collect();
	let host_name = ctx
		.host_names
		.get(host_id)
		.cloned()
		.unwrap_or_else(|| host_id.to_string());
	let mut changes = Vec::new();
	let mut good_for_baseline = false;
	let mut baseline_review: Vec<PullRequest> = Vec::new();
	let mut baseline_mine: Vec<PullRequest> = Vec::new();

	match result {
		Ok(value) => match serde_json::from_value::<HostPrAnswer>(value) {
			Ok(answer) => {
				let account = answer.account.clone();
				let source = PrSource {
					host_id: host_id.to_string(),
					host_name: host_name.clone(),
					account: account.clone().unwrap_or_default(),
				};
				let good = answer.error.is_none() && answer.gh_available && answer.gh_authenticated;
				let review: Vec<PullRequest> = answer
					.review_requested
					.into_iter()
					.filter_map(|p| accept_host_pr(p, &asked, &source))
					.collect();
				let mine: Vec<PullRequest> = answer
					.mine
					.into_iter()
					.filter_map(|p| accept_host_pr(p, &asked, &source))
					.collect();
				let visible: HashSet<String> = answer
					.visible_repositories
					.into_iter()
					.map(|r| r.to_lowercase())
					.filter(|r| asked.contains(r))
					.collect();
				{
					let mut hs = shared.hosts.lock().unwrap();
					let entry = hs.entry(host_id.to_string()).or_insert_with(|| HostResult {
						host_name: host_name.clone(),
						..Default::default()
					});
					entry.host_name = host_name.clone();
					entry.connected = true;
					entry.answered = true;
					entry.last_updated = Some(
						SystemTime::now()
							.duration_since(UNIX_EPOCH)
							.map(|d| d.as_millis() as u64)
							.unwrap_or(0),
					);
					entry.gh_available = answer.gh_available;
					entry.gh_authenticated = answer.gh_authenticated;
					entry.account = account;
					entry.mac = answer.mac;
					if answer.error.is_some() {
						// An error on one Host keeps its last good list.
						entry.error = answer.error;
					} else if !answer.gh_available || !answer.gh_authenticated {
						entry.error = None;
						entry.visible_repositories = HashSet::new();
						entry.unknown_repositories = HashSet::new();
						entry.unread_error = None;
						entry.review_requested = Vec::new();
						entry.mine = Vec::new();
					} else {
						let unknown: HashSet<String> = answer
							.unknown_repositories
							.into_iter()
							.map(|r| r.to_lowercase())
							.filter(|r| asked.contains(r))
							.collect();
						entry.error = None;
						entry.visible_repositories = visible;
						entry.unknown_repositories = unknown;
						entry.unread_error = answer.unread_error;
						entry.review_requested = review.clone();
						entry.mine = mine.clone();
					}
				}
				if good {
					good_for_baseline = true;
					baseline_review = review;
					baseline_mine = mine;
				}
			}
			Err(e) => {
				eprintln!("[pr] could not read {host_name}'s answer: {e}");
				let mut hs = shared.hosts.lock().unwrap();
				let entry = hs.entry(host_id.to_string()).or_insert_with(|| HostResult {
					host_name: host_name.clone(),
					..Default::default()
				});
				entry.host_name = host_name.clone();
				entry.connected = router.is_connected(host_id);
				entry.error = Some("couldn't read its answer".to_string());
			}
		},
		Err(e) => {
			let mut hs = shared.hosts.lock().unwrap();
			let entry = hs.entry(host_id.to_string()).or_insert_with(|| HostResult {
				host_name: host_name.clone(),
				..Default::default()
			});
			entry.host_name = host_name.clone();
			entry.connected = router.is_connected(host_id);
			entry.error = host_failure_text(&e);
		}
	}

	if good_for_baseline {
		changes = update_baseline_and_diff(
			shared,
			host_id,
			Some(&host_name),
			&baseline_review,
			&baseline_mine,
			&asked,
			true,
			prior_keys,
		);
	}
	changes
}

// ── Notification diff, per source ──

/// Update one source's baseline from a good result and return the
/// notification-worthy changes. A bad result never touches the baseline.
///
/// The first good result of a source, and the first after its set of
/// repositories changed, only set the baseline for repositories that are new.
/// A PR that moves from one source to another (a key in another baseline, or
/// in any baseline before this poll) is not news. A Host-account change's text
/// ends with the Host's name.
#[allow(clippy::too_many_arguments)]
fn update_baseline_and_diff(
	shared: &PollerShared,
	source: &str,
	host_name: Option<&str>,
	review: &[PullRequest],
	mine: &[PullRequest],
	repos: &HashSet<String>,
	good: bool,
	prior_keys: &HashSet<(String, i32)>,
) -> Vec<PrChange> {
	if !good {
		return Vec::new();
	}
	let mut baselines = shared.baselines.lock().unwrap();
	let mut others_keys: HashSet<(String, i32)> = prior_keys.clone();
	for (name, b) in baselines.iter() {
		if name != source {
			others_keys.extend(b.review.iter().map(PullRequest::key));
			others_keys.extend(b.mine.iter().map(PullRequest::key));
		}
	}
	let prev = baselines.get(source).cloned();
	// A source's first good result only sets its baseline: every repository is
	// new to it, so nothing is news.
	let Some(prev) = prev else {
		baselines.insert(
			source.to_string(),
			SourceBaseline {
				review: review.to_vec(),
				mine: mine.to_vec(),
				repos: repos.clone(),
			},
		);
		return Vec::new();
	};
	let new_repos: HashSet<String> = repos
		.iter()
		.filter(|r| !prev.repos.contains(*r))
		.cloned()
		.collect();
	let mut out = Vec::new();
	let suffix = |body: String| match host_name {
		Some(h) => format!("{} — on {}", body, h),
		None => body,
	};
	let prev_review_keys: HashSet<(String, i32)> = prev.review.iter().map(PullRequest::key).collect();
	for pr in review {
		let repo = pr.repository.to_lowercase();
		if new_repos.contains(&repo) {
			continue;
		}
		let key = pr.key();
		if prev_review_keys.contains(&key) || others_keys.contains(&key) {
			continue;
		}
		out.push(PrChange {
			kind: "review-requested".to_string(),
			body: suffix(format!("Review requested: {} (#{})", pr.title, pr.number)),
		});
	}
	let prev_mine: HashMap<(String, i32), &PullRequest> =
		prev.mine.iter().map(|x| (x.key(), x)).collect();
	for pr in mine {
		let repo = pr.repository.to_lowercase();
		if new_repos.contains(&repo) {
			continue;
		}
		let Some(before) = prev_mine.get(&pr.key()) else {
			continue; // brand-new own PR — not notified (matches prior behaviour)
		};
		if before.review_decision != pr.review_decision && !pr.review_decision.is_empty() {
			let label = match pr.review_decision.as_str() {
				"APPROVED" => "approved".to_string(),
				"CHANGES_REQUESTED" => "has changes requested".to_string(),
				other => format!("review: {}", other.to_lowercase()),
			};
			out.push(PrChange {
				kind: "review".to_string(),
				body: suffix(format!("#{} {} — {}", pr.number, pr.title, label)),
			});
		}
		if before.status_check_rollup != pr.status_check_rollup && !pr.status_check_rollup.is_empty() {
			let label = match pr.status_check_rollup.as_str() {
				"SUCCESS" => "CI passed".to_string(),
				"FAILURE" => "CI failed".to_string(),
				other => format!("CI: {}", other.to_lowercase()),
			};
			out.push(PrChange {
				kind: "ci".to_string(),
				body: suffix(format!("#{} {} — {}", pr.number, pr.title, label)),
			});
		}
	}
	baselines.insert(
		source.to_string(),
		SourceBaseline {
			review: review.to_vec(),
			mine: mine.to_vec(),
			repos: repos.clone(),
		},
	);
	out
}

/// Drop Host baselines that no Window needs any more: a Host no Window
/// mentions, or a repository that is no longer hidden from this computer (so
/// an old key cannot suppress a later real notification when it moves back).
fn prune_host_baselines(
	shared: &PollerShared,
	ctx: &PollContext,
	visibility: &HashMap<String, RepoVisibility>,
	available: bool,
	authenticated: bool,
) {
	let mut baselines = shared.baselines.lock().unwrap();
	let host_keys: Vec<String> = baselines
		.keys()
		.filter(|k| k.as_str() != "local")
		.cloned()
		.collect();
	for key in host_keys {
		if !ctx.host_ids.contains(&key) {
			baselines.remove(&key);
			continue;
		}
		let needed: HashSet<String> = ctx
			.by_host
			.get(&key)
			.into_iter()
			.flatten()
			.filter(|r| repo_hidden_locally(r, visibility, available, authenticated))
			.cloned()
			.collect();
		let empty = {
			let b = baselines.get(&key).unwrap();
			!b.repos.iter().any(|r| needed.contains(r))
				&& !b
					.review
					.iter()
					.chain(&b.mine)
					.any(|p| needed.contains(&p.repository.to_lowercase()))
		};
		if empty {
			baselines.remove(&key);
			continue;
		}
		let b = baselines.get_mut(&key).unwrap();
		b.review.retain(|p| needed.contains(&p.repository.to_lowercase()));
		b.mine.retain(|p| needed.contains(&p.repository.to_lowercase()));
		b.repos.retain(|r| needed.contains(r));
	}
}

// ── Merging into the payload ──

/// Merge one list's sources: this computer's copy wins, then the first Host
/// by name; a PR reached twice is listed once.
fn merge_sources(
	local: &[PullRequest],
	host_sources: &[(String, Vec<PullRequest>)],
	accept: impl Fn(&str, &PullRequest) -> bool,
) -> Vec<PullRequest> {
	let mut seen: HashSet<(String, i32)> = HashSet::new();
	let mut out = Vec::new();
	for pr in local {
		if seen.insert(pr.key()) {
			out.push(pr.clone());
		}
	}
	for (host_id, prs) in host_sources {
		for pr in prs {
			if !accept(host_id, pr) {
				continue;
			}
			if seen.insert(pr.key()) {
				out.push(pr.clone());
			}
		}
	}
	out
}

fn publish(
	app: &AppHandle,
	shared: &PollerShared,
	ctx: &PollContext,
	local: &LocalPoll,
	complete: bool,
) {
	let visibility = shared.visibility.lock().unwrap().clone();
	let host_states = shared.hosts.lock().unwrap().clone();

	let mut host_ids: Vec<String> = ctx.host_ids.iter().cloned().collect();
	host_ids.sort_by_key(|id| {
		let name = ctx
			.host_names
			.get(id)
			.cloned()
			.unwrap_or_else(|| id.clone());
		(name.to_lowercase(), id.clone())
	});
	let mut hosts_out = Vec::new();
	let mut review_sources: Vec<(String, Vec<PullRequest>)> = Vec::new();
	let mut mine_sources: Vec<(String, Vec<PullRequest>)> = Vec::new();
	for id in &host_ids {
		let entry = host_states.get(id).cloned().unwrap_or_else(|| HostResult {
			host_name: ctx
				.host_names
				.get(id)
				.cloned()
				.unwrap_or_else(|| id.clone()),
			..Default::default()
		});
		let mut visible: Vec<String> = entry.visible_repositories.iter().cloned().collect();
		visible.sort();
		let mut unknown: Vec<String> = entry.unknown_repositories.iter().cloned().collect();
		unknown.sort();
		hosts_out.push(HostPrState {
			host_id: id.clone(),
			host_name: entry.host_name.clone(),
			connected: entry.connected,
			gh_available: entry.gh_available,
			gh_authenticated: entry.gh_authenticated,
			account: entry.account.clone(),
			mac: entry.mac,
			error: entry.error.clone(),
			visible_repositories: visible,
			unknown_repositories: unknown,
			unread_error: entry.unread_error.clone(),
			answered: entry.answered,
			last_updated: entry.last_updated,
		});
		review_sources.push((id.clone(), entry.review_requested));
		mine_sources.push((id.clone(), entry.mine));
	}

	let accepts = |host_id: &str, pr: &PullRequest| -> bool {
		let repo = pr.repository.to_lowercase();
		ctx.by_host
			.get(host_id)
			.is_some_and(|s| s.contains(&repo))
			&& repo_hidden_locally(&repo, &visibility, local.available, local.authenticated)
	};
	let review_requested = merge_sources(&local.review, &review_sources, accepts);
	let mine = merge_sources(&local.mine, &mine_sources, accepts);

	let mut not_visible: Vec<String> = ctx
		.all_repos
		.keys()
		.filter(|r| repo_hidden_locally(r, &visibility, local.available, local.authenticated))
		.cloned()
		.collect();
	not_visible.sort();

	let payload = PrStatePayload {
		available: local.available,
		authenticated: local.authenticated,
		review_requested,
		mine,
		error: local.error.clone(),
		unread_error: local.unread_error.clone(),
		not_visible,
		hosts: hosts_out,
		complete,
	};
	let _ = app.emit("pr-state", &payload);
	*shared.last.lock().unwrap() = Some(payload.clone());
	if complete && local.good && local.authenticated {
		*shared.last_success.lock().unwrap() = Some(payload);
	}
}

fn emit_changes(app: &AppHandle, changes: Vec<PrChange>) {
	if changes.is_empty() {
		return;
	}
	// Exactly one Window, so N Windows don't each fire duplicate OS notifications.
	let _ = crate::window_management::emit_to_one_profile_window(app, "pr-changes", &changes);
}

// ── One poll ──

fn poll_run(app: &AppHandle, shared: &PollerShared, recheck_visibility: bool) {
	let ctx = build_context(shared);
	let router = app
		.try_state::<Arc<HostRouter>>()
		.map(|r| Arc::clone(r.inner()));
	let prior_keys: HashSet<(String, i32)> = {
		let baselines = shared.baselines.lock().unwrap();
		baselines
			.values()
			.flat_map(|b| b.review.iter().chain(&b.mine))
			.map(PullRequest::key)
			.collect()
	};

	let (available, authenticated) = gh_commands::gh_available_and_authenticated();
	let local = fetch_local(available, authenticated);
	update_visibility(
		shared,
		&ctx,
		available,
		authenticated,
		recheck_visibility,
		local.good,
	);

	// Connection state for every Host the Windows mention.
	if let Some(router) = &router {
		let mut hs = shared.hosts.lock().unwrap();
		for id in &ctx.host_ids {
			let name = ctx
				.host_names
				.get(id)
				.cloned()
				.unwrap_or_else(|| id.clone());
			let entry = hs.entry(id.clone()).or_insert_with(|| HostResult {
				host_name: name.clone(),
				..Default::default()
			});
			entry.host_name = name;
			entry.connected = router.is_connected(id);
			if !entry.connected {
				entry.error = None;
			}
		}
	}

	let local_repos: HashSet<String> = ctx.all_repos.keys().cloned().collect();
	let changes = update_baseline_and_diff(
		shared,
		"local",
		None,
		&local.review,
		&local.mine,
		&local_repos,
		local.good,
		&prior_keys,
	);
	emit_changes(app, changes);

	// Results of this computer are sent at once, without stopping the spinner.
	publish(app, shared, &ctx, &local, false);

	let visibility = shared.visibility.lock().unwrap().clone();
	prune_host_baselines(shared, &ctx, &visibility, available, authenticated);

	let Some(router) = router else {
		publish(app, shared, &ctx, &local, true);
		return;
	};

	let mut asked: Vec<(String, Vec<String>)> = Vec::new();
	for host_id in ctx.host_ids.iter() {
		if !router.is_connected(host_id) {
			continue;
		}
		let mut repos: Vec<String> = ctx
			.by_host
			.get(host_id)
			.into_iter()
			.flatten()
			.filter(|r| repo_hidden_locally(r, &visibility, available, authenticated))
			.cloned()
			.collect();
		if repos.is_empty() {
			continue;
		}
		repos.sort();
		asked.push((host_id.clone(), repos));
	}

	if !asked.is_empty() {
		let (tx, rx) = mpsc::channel::<(String, Result<serde_json::Value, CallError>)>();
		let deadline = Instant::now() + HOST_TIMEOUT + Duration::from_secs(1);
		for (host_id, repos) in &asked {
			let (tx, router, host_id, repos) = (
				tx.clone(),
				Arc::clone(&router),
				host_id.clone(),
				repos.clone(),
			);
			std::thread::spawn(move || {
				let result = router.call_on_with_timeout(
					&host_id,
					POLL_CLIENT,
					"pr_host_fetch",
					serde_json::json!({ "repositories": repos, "recheckAuth": recheck_visibility }),
					HOST_TIMEOUT,
				);
				let _ = tx.send((host_id, result));
			});
		}
		drop(tx);
		let mut pending: HashSet<String> = asked.iter().map(|(id, _)| id.clone()).collect();
		while !pending.is_empty() {
			let remaining = deadline.saturating_duration_since(Instant::now());
			if remaining.is_zero() {
				break;
			}
			match rx.recv_timeout(remaining) {
				Ok((host_id, result)) => {
					pending.remove(&host_id);
					let asked_for = asked
						.iter()
						.find(|(id, _)| id == &host_id)
						.map(|(_, r)| r.as_slice())
						.unwrap_or(&[]);
					let changes = apply_host_result(
						shared,
						&ctx,
						&router,
						&host_id,
						asked_for,
						result,
						&prior_keys,
					);
					emit_changes(app, changes);
					publish(app, shared, &ctx, &local, false);
				}
				Err(mpsc::RecvTimeoutError::Timeout) => break,
				Err(mpsc::RecvTimeoutError::Disconnected) => break,
			}
		}
		if !pending.is_empty() {
			let mut hs = shared.hosts.lock().unwrap();
			for id in pending {
				if let Some(entry) = hs.get_mut(&id) {
					entry.connected = router.is_connected(&id);
					entry.error = Some("timed out".to_string());
				}
			}
		}
	}

	publish(app, shared, &ctx, &local, true);
}

/// Spawn the single app-global poll loop. Called once from `lib.rs` setup.
pub fn start(app: AppHandle) {
	let shared = match app.try_state::<PrPoller>() {
		Some(p) => p.shared(),
		None => return,
	};
	tauri::async_runtime::spawn(async move {
		tokio::time::sleep(INITIAL_DELAY).await;
		// Whether the previous wait ended because the cadence timer elapsed (vs a
		// notify for refresh / focus / config change). Starts false so the first
		// iteration never fetches on its own — the frontend's config push (or a
		// manual refresh) drives the initial fetch via `force_fetch`.
		let mut timer_elapsed = false;
		loop {
			let force = shared.force_fetch.swap(false, Ordering::Relaxed);
			let focus = shared.focus_pending.swap(false, Ordering::Relaxed);
			let enabled = shared.enabled.load(Ordering::Relaxed);
			let interval = shared.interval_minutes.load(Ordering::Relaxed);

			// Fetch only for explicit reasons: a manual refresh, the cadence timer
			// firing, or a focus-gain past the min-gap. A bare notify (interval
			// change, or a redundant config push from another Window) just
			// recomputes the wait — it never fetches.
			let should_fetch = force
				|| (timer_elapsed && enabled)
				|| (focus && enabled && gap_elapsed(&shared, interval));

			if should_fetch {
				let recheck = shared.force_visibility.swap(false, Ordering::Relaxed);
				let app_for_poll = app.clone();
				let shared_for_poll = shared.clone();
				let polled = tokio::task::spawn_blocking(move || {
					poll_run(&app_for_poll, &shared_for_poll, recheck)
				})
				.await;
				if polled.is_err() {
					let payload = PrStatePayload {
						error: Some("pr poll task panicked".to_string()),
						complete: true,
						..Default::default()
					};
					let _ = app.emit("pr-state", &payload);
					*shared.last.lock().unwrap() = Some(payload);
				}
				// Stamp AFTER completion so the min-gap measures spacing between
				// finished fetches, not from fetch start.
				*shared.last_fetch.lock().unwrap() = Some(Instant::now());
			}

			let mins = if app_focused(&app) {
				shared.interval_minutes.load(Ordering::Relaxed)
			} else {
				BACKGROUND_INTERVAL_MINS
			};
			let dur = Duration::from_secs(mins as u64 * 60);
			timer_elapsed = tokio::select! {
				_ = tokio::time::sleep(dur) => true,
				_ = shared.notify.notified() => false,
			};
		}
	});
}

/// A Window closed: the poller forgets its repositories (React cleanup never
/// runs when a webview is destroyed).
pub fn forget_window(app: &AppHandle, label: &str) {
	if let Some(poller) = app.try_state::<PrPoller>() {
		poller
			.shared
			.window_repos
			.lock()
			.unwrap()
			.remove(label);
	}
}

// ── Tauri commands ──

#[tauri::command]
pub async fn pr_poller_set_config(
	poller: State<'_, PrPoller>,
	enabled: bool,
	minutes: u32,
) -> Result<(), AbundioError> {
	poller.set_config(enabled, minutes);
	Ok(())
}

#[tauri::command]
pub async fn pr_poller_refresh(poller: State<'_, PrPoller>) -> Result<(), AbundioError> {
	gh_commands::invalidate_gh_auth_cache();
	poller
		.shared
		.force_visibility
		.store(true, Ordering::Relaxed);
	poller.request_refresh();
	Ok(())
}

/// Tell the poller which repositories this Window shows, their Host and
/// whether each is its Workspace's main remote.
#[tauri::command]
pub async fn pr_set_repositories(
	poller: State<'_, PrPoller>,
	window: tauri::Window,
	repositories: Vec<WindowRepository>,
) -> Result<(), AbundioError> {
	poller.set_window_repos(window.label(), repositories);
	Ok(())
}

/// Mark a PR's notification thread read: clear the marker in the cache (so
/// new Windows' snapshots agree) and in every Window at once, then tell the
/// account the marker came from (`host_id`: the Host's; none: this computer).
/// A failed PATCH is returned, and the next poll brings it back.
///
/// Windows hear a narrow `pr-unread-cleared`, not a `pr-state` rebroadcast:
/// `pr-state` means "a poll finished" to its receivers, which stop the
/// Refresh spinner on it — so a rebroadcast would stop it mid-fetch.
#[tauri::command]
pub async fn pr_mark_read(
	app: AppHandle,
	window: tauri::Window,
	poller: State<'_, PrPoller>,
	thread_id: String,
	host_id: Option<String>,
) -> Result<(), AbundioError> {
	if poller.clear_unread(host_id.as_deref(), &thread_id) {
		let _ = app.emit(
			"pr-unread-cleared",
			serde_json::json!({ "threadId": thread_id, "hostId": host_id }),
		);
	}
	match host_id {
		None => tokio::task::spawn_blocking(move || gh_commands::mark_thread_read(&thread_id))
			.await
			.map_err(|e| AbundioError::InvalidOperation(format!("mark-read task failed: {}", e)))?,
		Some(host) => {
			let router = Arc::clone(app.state::<Arc<HostRouter>>().inner());
			let window_label = window.label().to_string();
			tokio::task::spawn_blocking(move || {
				router
					.call_on_with_timeout(
						&host,
						&window_label,
						"pr_host_mark_read",
						serde_json::json!({ "threadId": thread_id }),
						HOST_TIMEOUT,
					)
					.map(|_| ())
					.map_err(crate::host_commands::remote_error)
			})
			.await
			.map_err(|e| AbundioError::InvalidOperation(format!("mark-read task failed: {}", e)))?
		}
	}
}

#[tauri::command]
pub async fn pr_poller_snapshot(
	poller: State<'_, PrPoller>,
) -> Result<Option<PrStatePayload>, AbundioError> {
	Ok(poller.snapshot())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn pr(repo: &str, number: i32, review: &str, ci: &str) -> PullRequest {
		PullRequest {
			number,
			title: format!("PR {}", number),
			url: format!("https://github.com/{}/pull/{}", repo, number),
			repository: repo.to_string(),
			review_decision: review.to_string(),
			status_check_rollup: ci.to_string(),
			..Default::default()
		}
	}

	fn payload(review: Vec<PullRequest>, mine: Vec<PullRequest>) -> PrStatePayload {
		PrStatePayload {
			available: true,
			authenticated: true,
			review_requested: review,
			mine,
			error: None,
			unread_error: None,
			not_visible: Vec::new(),
			hosts: Vec::new(),
			complete: true,
		}
	}

	fn diff_local(
		poller: &PrPoller,
		review: Vec<PullRequest>,
		mine: Vec<PullRequest>,
	) -> Vec<PrChange> {
		let (r, m, repos) = source(review, mine, &["org/repo"]);
		update_baseline_and_diff(
			&poller.shared,
			"local",
			None,
			&r,
			&m,
			&repos,
			true,
			&HashSet::new(),
		)
	}

	#[test]
	fn diff_flags_new_review_request() {
		let poller = PrPoller::new();
		// The first result only sets the baseline.
		assert!(diff_local(&poller, vec![], vec![]).is_empty());
		let changes = diff_local(&poller, vec![pr("org/repo", 7, "", "")], vec![]);
		assert_eq!(changes.len(), 1);
		assert_eq!(changes[0].kind, "review-requested");
		assert!(changes[0].body.contains("#7"));
	}

	#[test]
	fn diff_ignores_existing_review_request() {
		let poller = PrPoller::new();
		diff_local(&poller, vec![pr("org/repo", 7, "", "")], vec![]);
		assert!(diff_local(&poller, vec![pr("org/repo", 7, "", "")], vec![]).is_empty());
	}

	#[test]
	fn diff_flags_review_decision_and_ci_transitions() {
		let poller = PrPoller::new();
		diff_local(&poller, vec![], vec![pr("org/repo", 9, "", "PENDING")]);
		let changes = diff_local(&poller, vec![], vec![pr("org/repo", 9, "APPROVED", "SUCCESS")]);
		assert_eq!(changes.len(), 2);
		assert!(changes.iter().any(|c| c.kind == "review" && c.body.contains("approved")));
		assert!(changes.iter().any(|c| c.kind == "ci" && c.body.contains("CI passed")));
	}

	#[test]
	fn diff_skips_brand_new_own_pr() {
		let poller = PrPoller::new();
		diff_local(&poller, vec![], vec![]);
		// A brand-new own PR is not notified (no prior state to transition from).
		assert!(diff_local(&poller, vec![], vec![pr("org/repo", 9, "APPROVED", "SUCCESS")]).is_empty());
	}

	#[test]
	fn pr_error_message_strips_git_prefix() {
		// The friendly gh messages must reach the panel without the technical
		// "Git error: " prefix that AbundioError::Git's Display adds.
		let e = AbundioError::Git("Can't reach GitHub — check your internet connection.".into());
		assert_eq!(
			pr_error_message(e),
			"Can't reach GitHub — check your internet connection."
		);
	}

	#[test]
	fn gap_elapsed_true_when_never_fetched() {
		let poller = PrPoller::new();
		assert!(gap_elapsed(&poller.shared, 5));
	}

	#[test]
	fn gap_elapsed_false_right_after_fetch() {
		let poller = PrPoller::new();
		*poller.shared.last_fetch.lock().unwrap() = Some(Instant::now());
		assert!(!gap_elapsed(&poller.shared, 5));
	}

	#[test]
	fn clear_unread_updates_both_caches_and_both_lists() {
		let poller = PrPoller::new();
		let mut a = pr("org/repo", 1, "", "");
		a.unread_thread_id = Some("55".into());
		let mut b = pr("org/repo", 2, "", "");
		b.unread_thread_id = Some("66".into());
		let p = payload(vec![a], vec![b]);
		*poller.shared.last.lock().unwrap() = Some(p.clone());
		*poller.shared.last_success.lock().unwrap() = Some(p);

		assert!(poller.clear_unread(None, "55"), "thread 55 was cached");
		let out = poller.snapshot().unwrap();
		assert_eq!(out.review_requested[0].unread_thread_id, None);
		assert_eq!(out.mine[0].unread_thread_id.as_deref(), Some("66"));
		let baseline = poller.shared.last_success.lock().unwrap().clone().unwrap();
		assert_eq!(baseline.review_requested[0].unread_thread_id, None);
	}

	#[test]
	fn clear_unread_unknown_thread_is_false() {
		let poller = PrPoller::new();
		assert!(!poller.clear_unread(None, "1"), "nothing cached");
		*poller.shared.last.lock().unwrap() = Some(payload(vec![], vec![]));
		assert!(!poller.clear_unread(None, "1"), "no PR carries it");
	}

	#[test]
	fn clear_unread_reports_a_hit_in_the_baseline_alone() {
		// Symmetric by construction: if only `last_success` held the thread,
		// the caller must still broadcast.
		let poller = PrPoller::new();
		let mut a = pr("org/repo", 1, "", "");
		a.unread_thread_id = Some("55".into());
		*poller.shared.last_success.lock().unwrap() = Some(payload(vec![a], vec![]));
		assert!(poller.clear_unread(None, "55"));
	}

	#[test]
	fn clear_unread_is_keyed_by_source() {
		// Two accounts can have the same thread id; clearing one must not clear
		// the other.
		let poller = PrPoller::new();
		let mut local = pr("org/repo", 1, "", "");
		local.unread_thread_id = Some("55".into());
		let mut host = pr("other/repo", 2, "", "");
		host.unread_thread_id = Some("55".into());
		host.source = Some(PrSource {
			host_id: "box".into(),
			host_name: "build-box".into(),
			account: "other".into(),
		});
		*poller.shared.last.lock().unwrap() = Some(payload(vec![local], vec![host]));
		assert!(poller.clear_unread(Some("box"), "55"));
		let out = poller.snapshot().unwrap();
		assert_eq!(out.review_requested[0].unread_thread_id.as_deref(), Some("55"));
		assert_eq!(out.mine[0].unread_thread_id, None);
	}

	#[test]
	fn url_belongs_to_repo_checks_prefix_and_case() {
		assert!(url_belongs_to_repo("https://github.com/Acme/App/pull/12", "acme/app"));
		assert!(!url_belongs_to_repo("https://github.com/acme/app.evil/pull/1", "acme/app"));
		assert!(!url_belongs_to_repo("https://github.com/other/repo/pull/1", "acme/app"));
		assert!(!url_belongs_to_repo("https://example.com/acme/app/pull/1", "acme/app"));
	}

	#[test]
	fn accept_host_pr_drops_other_repos_and_bad_links() {
		let asked: HashSet<String> = ["acme/app".to_string()].into_iter().collect();
		let source = PrSource {
			host_id: "h".into(),
			host_name: "box".into(),
			account: "bot".into(),
		};
		let good = pr("Acme/App", 1, "", "");
		let mut bad_link = pr("acme/app", 2, "", "");
		bad_link.url = "https://evil.com/acme/app/pull/2".into();
		let other_repo = pr("acme/other", 3, "", "");
		let mut spoofed = pr("acme/app", 4, "", "");
		spoofed.source = Some(PrSource {
			host_id: "h2".into(),
			host_name: "spoof".into(),
			account: "x".into(),
		});
		let accepted: Vec<PullRequest> = [good, bad_link, other_repo, spoofed]
			.into_iter()
			.filter_map(|p| accept_host_pr(p, &asked, &source))
			.collect();
		assert_eq!(accepted.len(), 2);
		assert_eq!(accepted[0].number, 1);
		assert_eq!(accepted[1].number, 4);
		assert_eq!(accepted[1].source.as_ref().unwrap().host_id, "h");
	}

	#[test]
	fn visibility_check_retries_unknown_when_online_but_not_every_poll() {
		let mut vis: HashMap<String, RepoVisibility> = HashMap::new();
		vis.insert("a/unknown".into(), RepoVisibility::Unknown);
		vis.insert("a/hidden".into(), RepoVisibility::NotVisible);
		vis.insert("a/seen".into(), RepoVisibility::Visible);
		let repos: Vec<String> = ["a/unknown", "a/hidden", "a/seen", "a/missing"]
			.iter()
			.map(|s| s.to_string())
			.collect();
		// Offline: only a repository never checked is asked.
		assert_eq!(repos_to_check(&repos, &vis, false, false), vec!["a/missing"]);
		// Online again: Unknown is asked too; the answered ones are not.
		assert_eq!(
			repos_to_check(&repos, &vis, false, true),
			vec!["a/unknown", "a/missing"]
		);
		assert_eq!(repos_to_check(&repos, &vis, true, false), repos);
		// Unknown never triggers the Host account; the definitive answer does.
		assert!(!repo_hidden_locally("a/unknown", &vis, true, true));
		vis.insert("a/unknown".into(), RepoVisibility::NotVisible);
		assert!(repo_hidden_locally("a/unknown", &vis, true, true));
	}

	#[test]
	fn old_host_baselines_are_pruned_when_unneeded() {
		let poller = PrPoller::new();
		let ctx = PollContext {
			all_repos: [("acme/app".to_string(), "acme/app".to_string())]
				.into_iter()
				.collect(),
			by_host: [(
				"box".to_string(),
				["acme/app".to_string(), "acme/other".to_string()]
					.into_iter()
					.collect(),
			)]
			.into_iter()
			.collect(),
			host_ids: ["box".to_string()].into_iter().collect(),
			host_names: [("box".to_string(), "build-box".to_string())].into_iter().collect(),
		};
		let mut vis: HashMap<String, RepoVisibility> = HashMap::new();
		vis.insert("acme/app".into(), RepoVisibility::NotVisible);
		vis.insert("acme/other".into(), RepoVisibility::Visible);
		{
			let mut b = poller.shared.baselines.lock().unwrap();
			b.insert(
				"gone".into(),
				SourceBaseline {
					review: vec![],
					mine: vec![],
					repos: ["acme/x".to_string()].into_iter().collect(),
				},
			);
			b.insert(
				"box".into(),
				SourceBaseline {
					review: vec![],
					mine: vec![pr("acme/app", 1, "", ""), pr("acme/other", 2, "", "")],
					repos: ["acme/app", "acme/other"]
						.iter()
						.map(|s| s.to_string())
						.collect(),
				},
			);
		}
		prune_host_baselines(&poller.shared, &ctx, &vis, true, true);
		{
			let b = poller.shared.baselines.lock().unwrap();
			assert!(!b.contains_key("gone"));
			let box_b = b.get("box").unwrap();
			let numbers: Vec<i32> = box_b.mine.iter().map(|p| p.number).collect();
			assert_eq!(numbers, vec![1], "the now-visible repository's key goes");
			assert!(box_b.repos.contains("acme/app"));
			assert!(!box_b.repos.contains("acme/other"));
		}
		// Once the last hidden repository becomes visible too, the baseline goes.
		vis.insert("acme/app".into(), RepoVisibility::Visible);
		prune_host_baselines(&poller.shared, &ctx, &vis, true, true);
		assert!(!poller.shared.baselines.lock().unwrap().contains_key("box"));
	}

	#[test]
	fn merge_sources_prefers_local_then_first_host_and_dedupes() {
		let local = vec![pr("acme/app", 1, "", "")];
		let mut host_a = pr("acme/app", 1, "", "");
		host_a.title = "from host".into();
		let host_b = vec![pr("acme/app", 2, "", ""), pr("acme/other", 3, "", "")];
		let host_a = vec![host_a];
		let sources = vec![
			("a".to_string(), host_a),
			("b".to_string(), host_b.clone()),
			// A PR reached twice through the same Host is listed once.
			("b".to_string(), host_b),
		];
		let accept = |_host: &str, p: &PullRequest| p.repository == "acme/app" || p.repository == "acme/other";
		let merged = merge_sources(&local, &sources, accept);
		assert_eq!(merged.len(), 3);
		assert_eq!(merged[0].title, "PR 1", "this computer's copy wins");
		assert_eq!(merged[1].number, 2, "the first Host's copy is used");
		assert_eq!(merged[2].number, 3);
	}

	#[test]
	fn merge_sources_drops_host_prs_not_accepted() {
		let host = vec![pr("acme/app", 1, "", ""), pr("acme/seen", 2, "", "")];
		let sources = vec![("h".to_string(), host)];
		let merged = merge_sources(&[], &sources, |_, p| p.repository == "acme/app");
		assert_eq!(merged.len(), 1);
		assert_eq!(merged[0].number, 1);
	}

	fn source(review: Vec<PullRequest>, mine: Vec<PullRequest>, repos: &[&str]) -> (Vec<PullRequest>, Vec<PullRequest>, HashSet<String>) {
		(review, mine, repos.iter().map(|r| (*r).to_string()).collect())
	}

	#[test]
	fn first_good_result_only_sets_the_baseline() {
		let poller = PrPoller::new();
		let (review, mine, repos) = source(vec![pr("acme/app", 1, "", "")], vec![], &["acme/app"]);
		let changes = update_baseline_and_diff(
			&poller.shared,
			"local",
			None,
			&review,
			&mine,
			&repos,
			true,
			&HashSet::new(),
		);
		assert!(changes.is_empty(), "no burst on the first result");
	}

	#[test]
	fn first_good_result_suppresses_even_prs_outside_the_window_repos() {
		// The local source is account-wide: a review request in a repository no
		// Window shows is still part of the first result and must not notify.
		let poller = PrPoller::new();
		let (review, mine, repos) = source(
			vec![pr("acme/one", 1, "", ""), pr("other/unseen", 2, "", "")],
			vec![],
			&["acme/one"],
		);
		let changes = update_baseline_and_diff(
			&poller.shared,
			"local",
			None,
			&review,
			&mine,
			&repos,
			true,
			&HashSet::new(),
		);
		assert!(changes.is_empty(), "no burst on the first result: {changes:?}");
		// The next poll does notify a genuinely new review request outside the set.
		let (review2, mine2, repos2) = source(
			vec![
				pr("acme/one", 1, "", ""),
				pr("other/unseen", 2, "", ""),
				pr("other/new", 3, "", ""),
			],
			vec![],
			&["acme/one"],
		);
		let changes = update_baseline_and_diff(
			&poller.shared,
			"local",
			None,
			&review2,
			&mine2,
			&repos2,
			true,
			&HashSet::new(),
		);
		assert_eq!(changes.len(), 1);
		assert!(changes[0].body.contains("#3"));
	}

	#[test]
	fn window_repo_changes_only_trigger_for_unseen_host_repo_pairs() {
		let poller = PrPoller::new();
		poller.shared.enabled.store(true, Ordering::Relaxed);
		let local = vec![WindowRepository {
			repository: "Acme/App".into(),
			host_id: None,
			main: true,
		}];
		poller.set_window_repos("w", local.clone());
		assert!(poller.shared.force_fetch.swap(false, Ordering::Relaxed));
		// The same set again, or reordered/cased, is nothing new.
		poller.set_window_repos("w", vec![WindowRepository {
			repository: "acme/app".into(),
			host_id: None,
			main: true,
		}]);
		assert!(!poller.shared.force_fetch.swap(false, Ordering::Relaxed));
		// The same repository on a new Host is a new pair and needs that Host.
		poller.set_window_repos(
			"w",
			vec![WindowRepository {
				repository: "acme/app".into(),
				host_id: Some("box".into()),
				main: true,
			}],
		);
		assert!(poller.shared.force_fetch.swap(false, Ordering::Relaxed));
		// Removing it forgets the pair; reopening the Workspace asks again so the
		// Host's cached PRs are published again.
		poller.set_window_repos("w", vec![]);
		assert!(!poller.shared.force_fetch.swap(false, Ordering::Relaxed));
		poller.set_window_repos(
			"w",
			vec![WindowRepository {
				repository: "acme/app".into(),
				host_id: Some("box".into()),
				main: true,
			}],
		);
		assert!(poller.shared.force_fetch.swap(false, Ordering::Relaxed));
	}

	#[test]
	fn a_reconnected_host_asks_again_only_when_polling_is_on_and_it_has_repos() {
		let poller = PrPoller::new();
		poller.set_window_repos(
			"w",
			vec![WindowRepository {
				repository: "acme/app".into(),
				host_id: Some("box".into()),
				main: true,
			}],
		);
		poller.shared.force_fetch.store(false, Ordering::Relaxed);
		poller.on_host_connected("box");
		assert!(!poller.shared.force_fetch.load(Ordering::Relaxed), "polling Off asks nothing");
		poller.shared.enabled.store(true, Ordering::Relaxed);
		poller.on_host_connected("other");
		assert!(!poller.shared.force_fetch.load(Ordering::Relaxed), "no repos on that Host");
		poller.on_host_connected("box");
		assert!(poller.shared.force_fetch.load(Ordering::Relaxed));
	}

	#[test]
	fn failed_result_leaves_the_baseline_alone() {
		let poller = PrPoller::new();
		let (review, _mine, repos) = source(vec![], vec![], &["acme/app"]);
		update_baseline_and_diff(&poller.shared, "local", None, &review, &[], &repos, true, &HashSet::new());
		assert!(poller.shared.baselines.lock().unwrap().contains_key("local"));
		let before = poller.shared.baselines.lock().unwrap().get("local").cloned().unwrap();
		let changes = update_baseline_and_diff(&poller.shared, "local", None, &[], &[], &repos, false, &HashSet::new());
		assert!(changes.is_empty());
		let after = poller.shared.baselines.lock().unwrap().get("local").cloned().unwrap();
		assert_eq!(before.repos, after.repos);
	}

	#[test]
	fn a_new_repository_in_a_source_only_sets_its_baseline() {
		let poller = PrPoller::new();
		let (review, mine, repos) = source(vec![], vec![], &["acme/one"]);
		update_baseline_and_diff(&poller.shared, "h", Some("box"), &review, &mine, &repos, true, &HashSet::new());
		// A PR appears in a newly added repository: suppressed, and baselined.
		let (review, mine, repos2) = source(
			vec![pr("acme/one", 1, "", ""), pr("acme/two", 2, "", "")],
			vec![],
			&["acme/one", "acme/two"],
		);
		let changes = update_baseline_and_diff(
			&poller.shared,
			"h",
			Some("box"),
			&review,
			&mine,
			&repos2,
			true,
			&HashSet::new(),
		);
		assert_eq!(changes.len(), 1, "only the old repository's PR notifies: {changes:?}");
		assert!(changes[0].body.contains("#1"));
	}

	#[test]
	fn a_moved_pr_is_not_news() {
		let poller = PrPoller::new();
		// Previously seen from the Host's account.
		let (review, mine, repos) = source(vec![pr("acme/app", 7, "", "")], vec![], &["acme/app"]);
		update_baseline_and_diff(
			&poller.shared,
			"host-a",
			Some("box"),
			&review,
			&mine,
			&repos,
			true,
			&HashSet::new(),
		);
		// Now this computer's account sees it too, and the Host's list no longer has it.
		let prior: HashSet<(String, i32)> = poller
			.shared
			.baselines
			.lock()
			.unwrap()
			.values()
			.flat_map(|b| b.review.iter().map(PullRequest::key))
			.collect();
		let (creview, cmine, crepos) = source(vec![pr("acme/app", 7, "", "")], vec![], &["acme/app"]);
		let changes = update_baseline_and_diff(
			&poller.shared,
			"local",
			None,
			&creview,
			&cmine,
			&crepos,
			true,
			&prior,
		);
		assert!(changes.is_empty(), "the same PR moving sources is not news: {changes:?}");
	}

	#[test]
	fn host_notification_text_ends_with_the_host_name() {
		let poller = PrPoller::new();
		let (_, _, repos) = source(vec![], vec![], &["acme/app"]);
		update_baseline_and_diff(&poller.shared, "box", Some("build-box"), &[], &[], &repos, true, &HashSet::new());
		let (review, mine, repos) = source(vec![pr("acme/app", 3, "", "")], vec![], &["acme/app"]);
		let changes = update_baseline_and_diff(
			&poller.shared,
			"box",
			Some("build-box"),
			&review,
			&mine,
			&repos,
			true,
			&HashSet::new(),
		);
		assert_eq!(changes.len(), 1);
		assert!(changes[0].body.ends_with("build-box"), "{}", changes[0].body);
	}

	#[test]
	fn a_ready_host_result_keeps_its_previous_list_on_error() {
		let poller = PrPoller::new();
		let mut good = pr("acme/app", 1, "", "");
		good.source = Some(PrSource {
			host_id: "h".into(),
			host_name: "box".into(),
			account: "bot".into(),
		});
		*poller.shared.hosts.lock().unwrap() = [(
			"h".to_string(),
			HostResult {
				host_name: "box".into(),
				connected: true,
				gh_available: true,
				gh_authenticated: true,
				account: Some("bot".into()),
				review_requested: vec![good],
				..Default::default()
			},
		)]
		.into_iter()
		.collect();
		let ctx = PollContext {
			all_repos: [("acme/app".to_string(), "acme/app".to_string())].into_iter().collect(),
			by_host: [("h".to_string(), ["acme/app".to_string()].into_iter().collect())].into_iter().collect(),
			host_ids: ["h".to_string()].into_iter().collect(),
			host_names: [("h".to_string(), "box".to_string())].into_iter().collect(),
		};
		let router = HostRouter::new(Arc::new(NoEmit));
		let answer = HostPrAnswer {
			gh_available: true,
			gh_authenticated: true,
			account: Some("bot".into()),
			error: Some("Can't reach GitHub".into()),
			..Default::default()
		};
		let changes = apply_host_result(
			&poller.shared,
			&ctx,
			&router,
			"h",
			&["acme/app".to_string()],
			Ok(serde_json::to_value(answer).unwrap()),
			&HashSet::new(),
		);
		assert!(changes.is_empty());
		let hosts = poller.shared.hosts.lock().unwrap();
		let entry = hosts.get("h").unwrap();
		assert_eq!(entry.review_requested.len(), 1, "last good list stays");
		assert!(entry.error.as_deref().unwrap().contains("Can't reach"));
	}

	#[test]
	fn a_host_answer_carries_unknown_visibility_and_unread_error() {
		let poller = PrPoller::new();
		let ctx = PollContext {
			all_repos: [("acme/app".to_string(), "acme/app".to_string())]
				.into_iter()
				.collect(),
			by_host: [(
				"h".to_string(),
				["acme/app".to_string()].into_iter().collect(),
			)]
			.into_iter()
			.collect(),
			host_ids: ["h".to_string()].into_iter().collect(),
			host_names: [("h".to_string(), "box".to_string())].into_iter().collect(),
		};
		let router = HostRouter::new(Arc::new(NoEmit));
		let answer = HostPrAnswer {
			gh_available: true,
			gh_authenticated: true,
			account: Some("bot".into()),
			unknown_repositories: vec!["acme/app".into()],
			unread_error: Some("no notifications scope".into()),
			..Default::default()
		};
		apply_host_result(
			&poller.shared,
			&ctx,
			&router,
			"h",
			&["acme/app".to_string()],
			Ok(serde_json::to_value(answer).unwrap()),
			&HashSet::new(),
		);
		let hosts = poller.shared.hosts.lock().unwrap();
		let entry = hosts.get("h").unwrap();
		assert!(entry.answered);
		assert!(entry.unknown_repositories.contains("acme/app"));
		assert_eq!(entry.unread_error.as_deref(), Some("no notifications scope"));
	}

	struct NoEmit;
	impl crate::host_router::WindowSink for NoEmit {
		fn emit_to(&self, _w: &str, _e: &str, _p: serde_json::Value) {}
		fn pty_frame(&self, _w: &str, _f: &[u8]) {}
	}
}
