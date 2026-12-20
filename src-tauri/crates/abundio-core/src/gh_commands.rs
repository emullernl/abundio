//! GitHub PR fetching via the `gh` CLI.
//!
//! All PR data is fetched by the app-global `pr_poller` (see `pr_poller.rs`)
//! through **one** `gh api graphql` call returning both lists — the user's own
//! open PRs and PRs where review is requested of them — each carrying CI status
//! (`statusCheckRollup`) and approval status (`reviewDecision`). This module
//! owns the gh runner, the availability/auth cache, the combined query, and the
//! response parser. All-vs-Repo filtering happens client-side. See ADR-0019.

use crate::error::AbundioError;
use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};

// ── Output type (frontend-bound) ──

/// Where a PR came from: none (this computer's GitHub account), or the
/// **Host** whose account was asked because this computer's account cannot
/// see the PR's repository (ADR-0095).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PrSource {
	pub host_id: String,
	pub host_name: String,
	pub account: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
	pub number: i32,
	pub title: String,
	pub url: String,
	pub author: String,
	pub created_at: String,
	pub updated_at: String,
	pub head_ref: String,
	pub base_ref: String,
	pub additions: i32,
	pub deletions: i32,
	pub review_decision: String,
	pub status_check_rollup: String,
	pub is_draft: bool,
	pub labels: Vec<String>,
	pub repository: String,
	/// Id of the PR's GitHub notification thread when that thread is **unread**
	/// for the user, else `None`. Both the unread flag and the handle
	/// `pr_mark_read` needs. Filled by `apply_unread` after the GraphQL fetch.
	pub unread_thread_id: Option<String>,
	/// `None` for this computer's account; the Host and account for a
	/// **Host-account PR**. The desktop stamps its own, never trusting one a
	/// Host sends.
	#[serde(default)]
	pub source: Option<PrSource>,
}

impl PullRequest {
	/// The merge key: lower-case repository and number (two accounts' casing
	/// need not agree).
	pub fn key(&self) -> (String, i32) {
		(self.repository.to_lowercase(), self.number)
	}
}

// ── gh runner ──

fn gh_command(args: &[&str]) -> Command {
	let mut cmd = Command::new("gh");
	crate::shell_env::no_window(&mut cmd);
	cmd.args(args).env("PATH", crate::shell_env::shell_path());
	cmd
}

fn gh_cwd(cmd: &mut Command, cwd: &str) {
	if cwd.is_empty() {
		cmd.current_dir(dirs::home_dir().unwrap_or_else(|| std::path::PathBuf::from("/")));
	} else {
		cmd.current_dir(cwd);
	}
}

/// Run `gh` with `args` from `cwd` (or the home dir when `cwd` is empty —
/// account-wide queries are repo-independent). `PATH` is forced to the login
/// shell's PATH so `gh` resolves the same way it would in a terminal.
pub fn run_gh(cwd: &str, args: &[&str]) -> Result<String, AbundioError> {
	let mut cmd = gh_command(args);
	gh_cwd(&mut cmd, cwd);
	let output = cmd
		.output()
		.map_err(|e| AbundioError::Git(format!("Failed to run gh: {}", e)))?;

	if !output.status.success() {
		let stderr = String::from_utf8_lossy(&output.stderr);
		let stderr = stderr.trim();
		// Offline / can't-reach-GitHub failures carry a raw transport error (and,
		// for `gh api graphql`, the entire echoed query) that is useless to the
		// user. Collapse those to one human-readable line. See ADR-0019.
		if let Some(friendly) = offline_message(stderr) {
			return Err(AbundioError::Git(friendly.to_string()));
		}
		return Err(AbundioError::Git(format!(
			"gh {} failed: {}",
			args.join(" "),
			stderr
		)));
	}

	Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

/// Run `gh` and return its stdout even when it exits non-zero, which `gh api
/// graphql` does when a partly-failed query still carries its JSON on stdout
/// (the visibility check). Only a spawn failure is an error.
fn run_gh_output(cwd: &str, args: &[&str]) -> Result<(bool, String), AbundioError> {
	let mut cmd = gh_command(args);
	gh_cwd(&mut cmd, cwd);
	let output = cmd
		.output()
		.map_err(|e| AbundioError::Git(format!("Failed to run gh: {}", e)))?;
	Ok((
		output.status.success(),
		String::from_utf8_lossy(&output.stdout).to_string(),
	))
}

/// Detect the family of `gh` failures caused by the machine being offline or
/// otherwise unable to reach GitHub, and map them to a short, friendly message.
/// Returns `None` for everything else (auth errors, rate limits, bad queries…)
/// so those still surface their original detail.
fn offline_message(stderr: &str) -> Option<&'static str> {
	// Lower-cased substring match across the transport-layer errors Go's net
	// stack emits on each platform when a request can't reach the host.
	const NETWORK_MARKERS: &[&str] = &[
		"dial tcp",                            // generic Go dial failure
		"no such host",                        // DNS lookup failed (offline)
		"could not resolve host",              // curl/libc DNS failure
		"temporary failure in name resolution", // glibc DNS failure (Linux)
		"network is unreachable",              // no route (Unix)
		"network is down",                     // interface down (Unix)
		"connection refused",
		"connection attempt failed",           // Windows WSAETIMEDOUT (connectex)
		"i/o timeout",
		"tls handshake timeout",
		"server misbehaving",                  // Go resolver, no DNS reachable
	];
	let lower = stderr.to_lowercase();
	NETWORK_MARKERS
		.iter()
		.any(|m| lower.contains(m))
		.then_some("Can't reach GitHub — check your internet connection.")
}

// ── availability / auth cache ──

/// Cached result of `gh --version` + `gh auth status`. Invalidated on manual
/// refresh (e.g. after the user runs `gh auth login`).
static GH_AUTH_CACHE: RwLock<Option<(bool, bool)>> = RwLock::new(None);

pub fn gh_available_and_authenticated() -> (bool, bool) {
	if let Some(cached) = *GH_AUTH_CACHE.read().unwrap() {
		return cached;
	}
	let result = check_gh_auth();
	*GH_AUTH_CACHE.write().unwrap() = Some(result);
	result
}

pub fn invalidate_gh_auth_cache() {
	*GH_AUTH_CACHE.write().unwrap() = None;
}

fn check_gh_auth() -> (bool, bool) {
	let path = crate::shell_env::shell_path();
	let mut cmd = Command::new("gh");
	cmd.arg("--version").env("PATH", &path);
	crate::shell_env::no_window(&mut cmd);
	let available = cmd.output().map(|o| o.status.success()).unwrap_or(false);
	if !available {
		return (false, false);
	}
	let mut cmd = Command::new("gh");
	cmd.args(["auth", "status"]).env("PATH", &path);
	crate::shell_env::no_window(&mut cmd);
	let authenticated = cmd.output().map(|o| o.status.success()).unwrap_or(false);
	(available, authenticated)
}

// ── Combined GraphQL query ──

/// PR field set, as an inline fragment on `PullRequest` (the `search` connection
/// returns a union — `is:pr` guarantees only PR nodes, the fragment is for
/// type-correctness). `statusCheckRollup { state }` gives the rolled-up CI state
/// directly, so we don't fold individual check contexts.
const PR_FIELDS: &str = "... on PullRequest { number title url isDraft createdAt updatedAt additions deletions author { login } repository { nameWithOwner } headRefName baseRefName reviewDecision labels(first: 20) { nodes { name } } commits(last: 1) { nodes { commit { statusCheckRollup { state } } } } }";

/// `first: 100` per list = parity with the previous `--limit 100`.
const PR_LIMIT: u32 = 100;

fn build_combined_query() -> String {
	format!(
		"query {{ reviewRequested: search(query: \"is:open is:pr review-requested:@me archived:false\", type: ISSUE, first: {limit}) {{ nodes {{ {fields} }} }} mine: search(query: \"is:open is:pr author:@me archived:false\", type: ISSUE, first: {limit}) {{ nodes {{ {fields} }} }} }}",
		limit = PR_LIMIT,
		fields = PR_FIELDS,
	)
}

/// Run the single combined query from the home dir. Returns
/// `(review_requested, mine)`.
pub fn fetch_prs() -> Result<(Vec<PullRequest>, Vec<PullRequest>), AbundioError> {
	let query = build_combined_query();
	let output = run_gh("", &["api", "graphql", "-f", &format!("query={}", query)])?;
	parse_combined_prs(&output)
}

// ── GraphQL response shapes ──

#[derive(Debug, Deserialize)]
struct GqlResponse {
	data: GqlData,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlData {
	#[serde(default)]
	review_requested: GqlConnection,
	#[serde(default)]
	mine: GqlConnection,
}

#[derive(Debug, Deserialize, Default)]
struct GqlConnection {
	#[serde(default)]
	nodes: Vec<GqlPrNode>,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct GqlPrNode {
	#[serde(default)]
	number: i32,
	#[serde(default)]
	title: String,
	#[serde(default)]
	url: String,
	#[serde(default)]
	is_draft: bool,
	#[serde(default)]
	created_at: String,
	#[serde(default)]
	updated_at: String,
	#[serde(default)]
	additions: i32,
	#[serde(default)]
	deletions: i32,
	#[serde(default)]
	author: GqlAuthor,
	#[serde(default)]
	repository: GqlRepository,
	#[serde(default)]
	head_ref_name: String,
	#[serde(default)]
	base_ref_name: String,
	#[serde(default)]
	review_decision: Option<String>,
	#[serde(default)]
	labels: GqlLabels,
	#[serde(default)]
	commits: GqlCommits,
}

#[derive(Debug, Deserialize, Default)]
struct GqlAuthor {
	#[serde(default)]
	login: String,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct GqlRepository {
	#[serde(default)]
	name_with_owner: String,
}

#[derive(Debug, Deserialize, Default)]
struct GqlLabels {
	#[serde(default)]
	nodes: Vec<GqlLabel>,
}

#[derive(Debug, Deserialize)]
struct GqlLabel {
	#[serde(default)]
	name: String,
}

#[derive(Debug, Deserialize, Default)]
struct GqlCommits {
	#[serde(default)]
	nodes: Vec<GqlCommitWrapper>,
}

#[derive(Debug, Deserialize)]
struct GqlCommitWrapper {
	#[serde(default)]
	commit: GqlCommit,
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct GqlCommit {
	#[serde(default)]
	status_check_rollup: Option<GqlRollup>,
}

#[derive(Debug, Deserialize)]
struct GqlRollup {
	#[serde(default)]
	state: String,
}

/// Map GitHub's `StatusState` enum to the SUCCESS/FAILURE/PENDING set the
/// frontend `CiDot` renders. Empty string = no checks (no dot).
fn map_rollup_state(state: &str) -> String {
	match state {
		"SUCCESS" => "SUCCESS",
		"FAILURE" | "ERROR" => "FAILURE",
		"PENDING" | "EXPECTED" => "PENDING",
		_ => "",
	}
	.to_string()
}

fn node_to_pr(node: GqlPrNode) -> PullRequest {
	let status_check_rollup = node
		.commits
		.nodes
		.first()
		.and_then(|w| w.commit.status_check_rollup.as_ref())
		.map(|r| map_rollup_state(&r.state))
		.unwrap_or_default();

	PullRequest {
		number: node.number,
		title: node.title,
		url: node.url,
		author: node.author.login,
		created_at: node.created_at,
		updated_at: node.updated_at,
		head_ref: node.head_ref_name,
		base_ref: node.base_ref_name,
		additions: node.additions,
		deletions: node.deletions,
		review_decision: node.review_decision.unwrap_or_default(),
		status_check_rollup,
		is_draft: node.is_draft,
		labels: node.labels.nodes.into_iter().map(|l| l.name).collect(),
		repository: node.repository.name_with_owner,
		unread_thread_id: None,
		source: None,
	}
}

/// Parse the combined-query response into `(review_requested, mine)`. Nodes with
/// `number == 0` (a non-PR union member that slipped past the `is:pr` filter)
/// are dropped.
pub fn parse_combined_prs(json: &str) -> Result<(Vec<PullRequest>, Vec<PullRequest>), AbundioError> {
	let resp: GqlResponse = serde_json::from_str(json).map_err(|e| {
		// `gh` exited 0 but its stdout isn't the shape we expect — truncated
		// JSON, a captive-portal HTML page, an unexpected schema, etc. The serde
		// detail is useless to the user, so show a friendly line and keep the raw
		// reason in the log for debugging.
		// Cap the logged body to 500 chars: a captive-portal page or misbehaving
		// proxy could otherwise dump hundreds of KB every poll cycle. The serde
		// reason `e` is the high-signal part anyway.
		eprintln!("gh graphql parse error: {} — body: {:.500}", e, json);
		AbundioError::Git("Couldn't read GitHub's response — try refreshing.".to_string())
	})?;
	let to_prs = |conn: GqlConnection| -> Vec<PullRequest> {
		conn.nodes
			.into_iter()
			.filter(|n| n.number > 0)
			.map(node_to_pr)
			.collect()
	};
	Ok((to_prs(resp.data.review_requested), to_prs(resp.data.mine)))
}

// ── Unread notification threads ──
//
// Whether the user has read a PR is GitHub's call, not Abundio's: the flag is
// the PR's notification thread being unread, which clears when they open the
// PR on github.com, read it in their inbox, or on another device. GraphQL has
// no notifications API, so this is a second (REST) call per poll.

/// Notifications per page — GitHub's maximum for this endpoint.
const UNREAD_PER_PAGE: usize = 50;
/// Hard cap on pages per poll. `since` alone doesn't bound the walk much: one
/// long-lived PR (a parked draft, a stale review request) pushes it months
/// back, and the endpoint returns unread threads of *every* type. GitHub sorts
/// newest-first, so the cap drops the oldest tail — a PR whose only unread
/// activity is older than the 200 newest unread threads goes unmarked.
const UNREAD_MAX_PAGES: usize = 4;

/// `(lowercased owner/repo, number)` → thread id, for every unread PR thread.
pub type UnreadThreads = HashMap<(String, i32), String>;

/// Fetch the user's unread PR notification threads, newest first, at most
/// `UNREAD_MAX_PAGES` pages. The endpoint returns only unread threads by
/// default (`all=false`). Pages are walked by hand rather than `--paginate`
/// so the walk can be capped. Any page failing fails the set: a partial set
/// would pass for "the rest are read".
pub fn fetch_unread_pr_threads(since: &str) -> Result<UnreadThreads, AbundioError> {
	let mut threads = UnreadThreads::new();
	for page in 1..=UNREAD_MAX_PAGES {
		let endpoint = format!(
			"notifications?per_page={}&page={}&since={}",
			UNREAD_PER_PAGE, page, since
		);
		let output = run_gh("", &["api", &endpoint]).map_err(unread_fetch_error)?;
		let (entries, items) = parse_unread_page(&output)?;
		threads.extend(entries);
		if items < UNREAD_PER_PAGE {
			break;
		}
	}
	Ok(threads)
}

/// Rewrite a `run_gh` failure for the "Unread markers unavailable" tooltip.
/// `run_gh` prefixes the whole command line, which reads as noise there. The
/// likeliest cause — a fine-grained token, which can never read
/// notifications — gets a sentence naming it, the way `offline_message` does.
fn unread_fetch_error(e: AbundioError) -> AbundioError {
	match e {
		AbundioError::Git(msg) => AbundioError::Git(unread_error_text(&msg)),
		other => other,
	}
}

fn unread_error_text(msg: &str) -> String {
	if msg.contains("HTTP 403") || msg.contains("HTTP 404") || msg.contains("Resource not accessible") {
		return "Your GitHub token can't read notifications. Fine-grained tokens never can; \
		        `gh auth login` gives one that can."
			.to_string();
	}
	match msg.find(" failed: ") {
		Some(i) => msg[i + " failed: ".len()..].trim().to_string(),
		None => msg.to_string(),
	}
}

/// Lower bound for the notifications fetch: the oldest `createdAt` across the
/// listed PRs. A PR's thread can have no activity from before the PR existed,
/// so nothing we could mark is lost. (`updatedAt` would not be safe: it moves
/// on events that notify no one, such as a label change, and can pass the
/// thread's own last update.) GitHub's ISO-8601 UTC timestamps order correctly
/// as strings.
///
/// `None` means "skip the fetch": there are no PRs to mark. A PR with an empty
/// `createdAt` (`PR_FIELDS` always requests it, so this shouldn't happen) is
/// left out of the bound rather than widening it to the whole inbox; at worst
/// that one PR misses its marker.
pub fn unread_since<'a>(prs: impl IntoIterator<Item = &'a PullRequest>) -> Option<String> {
	prs.into_iter()
		.map(|pr| pr.created_at.as_str())
		.filter(|c| !c.is_empty())
		.min()
		.map(str::to_string)
}

/// Parse one page of `GET /notifications`. Returns the unread PR threads on it
/// and how many items (of any type) it held, which drives pagination.
///
/// One odd item is skipped — a missing marker beats failing the set. But a page
/// that isn't a JSON array, or whose items *all* lack the expected shape, is an
/// error: GitHub has reshaped the payload, and returning an empty set would
/// silently show every PR as read, the exact confusion `unread_error` prevents.
fn parse_unread_page(
	json: &str,
) -> Result<(Vec<((String, i32), String)>, usize), AbundioError> {
	let reshaped = || AbundioError::Git("Couldn't read GitHub's notifications.".to_string());
	let items: Vec<serde_json::Value> = serde_json::from_str(json).map_err(|e| {
		eprintln!("gh notifications parse error: {} — body: {:.500}", e, json);
		reshaped()
	})?;
	let mut entries = Vec::new();
	let mut recognised = 0;
	for item in &items {
		let (Some(id), Some(kind)) = (item["id"].as_str(), item["subject"]["type"].as_str()) else {
			continue;
		};
		recognised += 1;
		if kind != "PullRequest" {
			continue;
		}
		if let Some(key) = item["subject"]["url"].as_str().and_then(pr_key_from_api_url) {
			entries.push((key, id.to_string()));
		}
	}
	if !items.is_empty() && recognised == 0 {
		eprintln!("gh notifications: no item has the expected shape — body: {:.500}", json);
		return Err(reshaped());
	}
	Ok((entries, items.len()))
}

/// `https://api.github.com/repos/Owner/Repo/pulls/12` → `("owner/repo", 12)`.
/// Lowercased because `nameWithOwner` and the notification URL need not agree
/// on casing after a rename.
fn pr_key_from_api_url(url: &str) -> Option<(String, i32)> {
	let rest = &url[url.find("/repos/")? + "/repos/".len()..];
	let mut parts = rest.split('/');
	let (owner, repo, kind, number) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
	if kind != "pulls" || parts.next().is_some() {
		return None;
	}
	Some((format!("{}/{}", owner, repo).to_lowercase(), number.parse().ok()?))
}

/// Stamp each PR with its unread thread id (or clear it).
pub fn apply_unread(prs: &mut [PullRequest], threads: &UnreadThreads) {
	for pr in prs {
		pr.unread_thread_id = threads
			.get(&(pr.repository.to_lowercase(), pr.number))
			.cloned();
	}
}

/// Mark one notification thread read on GitHub. The id is interpolated into a
/// URL path, so anything but digits is refused.
pub fn mark_thread_read(thread_id: &str) -> Result<(), AbundioError> {
	if thread_id.is_empty() || !thread_id.bytes().all(|b| b.is_ascii_digit()) {
		return Err(AbundioError::InvalidOperation(format!(
			"invalid notification thread id: {}",
			thread_id
		)));
	}
	run_gh(
		"",
		&["api", "-X", "PATCH", &format!("notifications/threads/{}", thread_id)],
	)?;
	Ok(())
}

// ── Can this account see the repository? ──
//
// Asked once per repository for the repositories the Windows show, many per
// request. GitHub answers `null` for a hidden one plus a `NOT_FOUND` entry in
// `errors` whose `path[0]` is the alias; the visible ones stay in `data`.
// `gh` exits 1 when there is an error entry, though the JSON is on stdout.

/// How many repositories one visibility query asks about.
pub const VISIBILITY_BATCH: usize = 50;

/// What GitHub's answer says about one repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepoVisibility {
	Visible,
	/// A definite "not found / no access": `NOT_FOUND` or `FORBIDDEN`.
	NotVisible,
	/// Offline, rate limited, garbled: unknown. Never triggers a Host's
	/// account or a "cannot see" message.
	Unknown,
}

/// Whether `owner/name` is a repository name safe to put in a GraphQL
/// variable: letters, digits, `.`, `_`, `-` on each side of one `/`.
pub fn valid_repo_name(repo: &str) -> bool {
	let ok = |s: &str| {
		!s.is_empty()
			&& s.bytes()
				.all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
	};
	let mut parts = repo.split('/');
	matches!((parts.next(), parts.next(), parts.next()), (Some(owner), Some(name), None) if ok(owner) && ok(name))
}

/// The visibility query and its `gh` arguments for one batch. Repository names
/// are passed as GraphQL variables, never pasted into the query text.
fn visibility_args(repos: &[String]) -> Vec<String> {
	let mut fields = Vec::new();
	let mut defs = Vec::new();
	let mut vars = Vec::new();
	for (i, repo) in repos.iter().enumerate() {
		let (owner, name) = repo.split_once('/').unwrap_or(("", ""));
		fields.push(format!("r{i}: repository(owner: $o{i}, name: $n{i}) {{ nameWithOwner }}"));
		defs.push(format!("$o{i}: String!, $n{i}: String!"));
		vars.push(format!("o{i}={owner}"));
		vars.push(format!("n{i}={name}"));
	}
	let query = format!("query ({}) {{ {} }}", defs.join(", "), fields.join(" "));
	let mut args = vec!["api".to_string(), "graphql".to_string(), "-f".to_string(), format!("query={query}")];
	for v in vars {
		args.push("-f".to_string());
		args.push(v);
	}
	args
}

/// Parse one visibility answer for the repositories aliased `r0`, `r1`, …
/// (`repos` in the same order). Anything that is not a definite answer is
/// `Unknown`.
fn parse_visibility(json: &str, repos: &[String]) -> HashMap<String, RepoVisibility> {
	let mut out: HashMap<String, RepoVisibility> =
		repos.iter().map(|r| (r.to_lowercase(), RepoVisibility::Unknown)).collect();
	let Ok(root) = serde_json::from_str::<serde_json::Value>(json) else {
		return out;
	};
	let data = root.get("data").and_then(|d| d.as_object());
	let mut not_visible: HashSet<String> = HashSet::new();
	if let Some(errors) = root.get("errors").and_then(|e| e.as_array()) {
		for e in errors {
			let type_ = e.get("type").and_then(|t| t.as_str()).unwrap_or("");
			if type_ != "NOT_FOUND" && type_ != "FORBIDDEN" {
				continue;
			}
			if let Some(alias) = e.get("path").and_then(|p| p.as_array()).and_then(|p| p.first()).and_then(|a| a.as_str()) {
				not_visible.insert(alias.to_string());
			}
		}
	}
	for (i, repo) in repos.iter().enumerate() {
		let alias = format!("r{i}");
		let key = repo.to_lowercase();
		let visible = data.and_then(|d| d.get(&alias)).map(|v| !v.is_null()).unwrap_or(false);
		if visible {
			out.insert(key, RepoVisibility::Visible);
		} else if not_visible.contains(&alias) {
			out.insert(key, RepoVisibility::NotVisible);
		}
	}
	out
}

/// Ask this computer's account which `repos` it can see, in batches of
/// `VISIBILITY_BATCH`. A failed or garbled batch answers `Unknown` for its
/// repositories; invalid names are skipped.
pub fn check_repositories_visibility(repos: &[String]) -> HashMap<String, RepoVisibility> {
	let valid: Vec<String> = repos.iter().filter(|r| valid_repo_name(r)).cloned().collect();
	let mut out = HashMap::new();
	for chunk in valid.chunks(VISIBILITY_BATCH) {
		let args = visibility_args(chunk);
		let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
		let answer = match run_gh_output("", &arg_refs) {
			Ok((_ok, stdout)) => parse_visibility(&stdout, chunk),
			Err(e) => {
				debug_gh_failure(&e);
				chunk.iter().map(|r| (r.to_lowercase(), RepoVisibility::Unknown)).collect()
			}
		};
		out.extend(answer);
	}
	out
}

fn debug_gh_failure(e: &AbundioError) {
	eprintln!("gh visibility check failed: {e}");
}

// ── A Host's GitHub account (ADR-0095) ──

/// The Host's answer to `pr_host_fetch`: its `gh` state, the account signed in
/// there, both PR lists filtered to the repositories asked for, and which of
/// those repositories that account can see.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HostPrAnswer {
	pub gh_available: bool,
	pub gh_authenticated: bool,
	pub account: Option<String>,
	pub review_requested: Vec<PullRequest>,
	pub mine: Vec<PullRequest>,
	pub error: Option<String>,
	pub unread_error: Option<String>,
	pub visible_repositories: Vec<String>,
	/// Asked repositories whose visibility was unknown (offline, rate limited,
	/// or garbled): never treated as "cannot see".
	pub unknown_repositories: Vec<String>,
	pub mac: bool,
}

/// On a Host's server: cache only a good answer (`gh` available and signed
/// in), so signing in there is noticed at the next poll.
static HOST_GH_AUTH_CACHE: RwLock<Option<(bool, bool)>> = RwLock::new(None);
/// The login `gh` is signed in as on this Host; cleared with the auth cache.
static HOST_GH_LOGIN_CACHE: RwLock<Option<String>> = RwLock::new(None);

pub fn host_gh_available_and_authenticated(recheck: bool) -> (bool, bool) {
	if recheck {
		*HOST_GH_AUTH_CACHE.write().unwrap() = None;
		*HOST_GH_LOGIN_CACHE.write().unwrap() = None;
	}
	if let Some(cached) = *HOST_GH_AUTH_CACHE.read().unwrap() {
		if cached.0 && cached.1 {
			return cached;
		}
	}
	let result = check_gh_auth();
	if result.0 && result.1 {
		*HOST_GH_AUTH_CACHE.write().unwrap() = Some(result);
	}
	result
}

/// The login of the account `gh` is signed in as on this machine, cached
/// until the Host's sign-in is checked again (`recheck_auth`).
fn host_gh_login() -> Option<String> {
	if let Some(login) = HOST_GH_LOGIN_CACHE.read().unwrap().clone() {
		return Some(login);
	}
	let login = run_gh("", &["api", "user", "--jq", ".login"])
		.ok()
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty());
	if let Some(l) = &login {
		*HOST_GH_LOGIN_CACHE.write().unwrap() = Some(l.clone());
	}
	login
}

/// Keep only PRs whose repository is one of `asked` (lower-case compared).
pub fn filter_prs_to_repos(prs: &mut Vec<PullRequest>, asked: &HashSet<String>) {
	prs.retain(|p| asked.contains(&p.repository.to_lowercase()));
}

/// The Host's part: the PRs and visibility of the account signed in on the
/// Host, for `repositories` only. Runs off the async runtime.
pub fn host_pr_fetch(repositories: Vec<String>, recheck_auth: bool) -> HostPrAnswer {
	let mac = cfg!(target_os = "macos");
	let mut seen = HashSet::new();
	let valid: Vec<String> = repositories
		.iter()
		.filter(|r| valid_repo_name(r))
		.filter(|r| seen.insert(r.to_lowercase()))
		.cloned()
		.collect();
	let asked: HashSet<String> = valid.iter().map(|r| r.to_lowercase()).collect();
	let (available, authenticated) = host_gh_available_and_authenticated(recheck_auth);
	if !available || !authenticated {
		return HostPrAnswer {
			gh_available: available,
			gh_authenticated: authenticated,
			mac,
			..Default::default()
		};
	}
	let account = host_gh_login();
	let (review_requested, mine, error, unread_error) = match fetch_prs() {
		Ok((mut review, mut mine)) => {
			filter_prs_to_repos(&mut review, &asked);
			filter_prs_to_repos(&mut mine, &asked);
			let unread = match unread_since(review.iter().chain(&mine)) {
				Some(since) => fetch_unread_pr_threads(&since),
				None => Ok(Default::default()),
			};
			let unread_error = match unread {
				Ok(threads) => {
					apply_unread(&mut review, &threads);
					apply_unread(&mut mine, &threads);
					None
				}
				Err(e) => Some(friendly_error(e)),
			};
			(review, mine, None, unread_error)
		}
		Err(e) => (Vec::new(), Vec::new(), Some(friendly_error(e)), None),
	};
	let (visible_repositories, unknown_repositories) = if error.is_none() {
		let answer = check_repositories_visibility(&valid);
		let mut visible = Vec::new();
		let mut unknown = Vec::new();
		for repo in &valid {
			match answer.get(&repo.to_lowercase()).unwrap_or(&RepoVisibility::Unknown) {
				RepoVisibility::Visible => visible.push(repo.to_lowercase()),
				RepoVisibility::NotVisible => {}
				RepoVisibility::Unknown => unknown.push(repo.to_lowercase()),
			}
		}
		(visible, unknown)
	} else {
		(Vec::new(), valid.iter().map(|r| r.to_lowercase()).collect())
	};
	HostPrAnswer {
		gh_available: true,
		gh_authenticated: true,
		account,
		review_requested,
		mine,
		error,
		unread_error,
		visible_repositories,
		unknown_repositories,
		mac,
	}
}

/// A PR-fetch failure as the panel shows it: `AbundioError::Git` prepends a
/// technical prefix that `gh_commands`' friendly messages do not need.
pub fn friendly_error(e: AbundioError) -> String {
	match e {
		AbundioError::Git(msg) => msg,
		other => other.to_string(),
	}
}

// ── Issues (New task) ──

/// An open GitHub issue offered by **New task** as an **Issue task**. Only its
/// reference reaches the Agent; the body is never fetched.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GithubIssue {
	pub number: i32,
	pub title: String,
	pub url: String,
	pub updated_at: String,
	pub labels: Vec<String>,
	pub assigned_to_me: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhIssueRow {
	number: i32,
	title: String,
	url: String,
	#[serde(default)]
	updated_at: String,
	#[serde(default)]
	labels: Vec<GhLabel>,
}

#[derive(Deserialize)]
struct GhLabel {
	name: String,
}

const ISSUE_LIMIT: &str = "100";

pub fn parse_issues(all_json: &str, mine_json: &str) -> Result<Vec<GithubIssue>, AbundioError> {
	let rows: Vec<GhIssueRow> = serde_json::from_str(all_json)
		.map_err(|e| AbundioError::Git(format!("Unexpected gh issue list output: {e}")))?;
	let mine_rows: Vec<GhIssueRow> = serde_json::from_str(mine_json)
		.map_err(|e| AbundioError::Git(format!("Unexpected gh issue list output: {e}")))?;
	let mine: std::collections::HashSet<i32> = mine_rows.iter().map(|r| r.number).collect();
	let mut seen = std::collections::HashSet::new();
	let mut issues: Vec<GithubIssue> = mine_rows
		.into_iter()
		.chain(rows)
		.filter(|r| seen.insert(r.number))
		.map(|r| GithubIssue {
			assigned_to_me: mine.contains(&r.number),
			number: r.number,
			title: r.title,
			url: r.url,
			updated_at: r.updated_at,
			labels: r.labels.into_iter().map(|l| l.name).collect(),
		})
		.collect();
	issues.sort_by(|a, b| b.number.cmp(&a.number));
	Ok(issues)
}

/// Open issues of `repo` (`owner/name`), listed with this computer's own
/// `gh` and GitHub account, whatever machine the Workspace is on: a Host
/// needs no `gh` (its Agent then works on the issue there). The name comes
/// from git where the folder is (`git_repo_slug`).
pub fn list_issues_in_repo(repo: &str) -> Result<Vec<GithubIssue>, AbundioError> {
	let (available, authenticated) = gh_available_and_authenticated();
	if !available {
		return Err(AbundioError::Git(
			"The GitHub CLI (gh) is not installed on this computer.".into(),
		));
	}
	if !authenticated {
		return Err(AbundioError::Git(
			"The GitHub CLI is not signed in on this computer — run `gh auth login` here.".into(),
		));
	}
	let list = |extra: &[&str]| {
		let mut args = vec!["issue", "list", "-R", repo, "--state", "open", "--limit", ISSUE_LIMIT];
		args.extend_from_slice(extra);
		args.extend_from_slice(&["--json", "number,title,url,updatedAt,labels"]);
		run_gh("", &args).map_err(|e| repo_error(e, repo))
	};
	let all = list(&[])?;
	let mine = list(&["--assignee", "@me"])?;
	parse_issues(&all, &mine)
}

/// gh's failures for one named repository, in one line.
fn repo_error(e: AbundioError, repo: &str) -> AbundioError {
	let lower = e.to_string().to_lowercase();
	if lower.contains("could not resolve to a repository") || lower.contains("not found") {
		return AbundioError::Git(format!(
			"This computer's GitHub account cannot see {repo}."
		));
	}
	if lower.contains("has disabled issues") {
		return AbundioError::Git("Issues are turned off for this repository.".into());
	}
	e
}


#[cfg(test)]
mod tests {
	use super::*;

	const SAMPLE: &str = r#"{
		"data": {
			"reviewRequested": {
				"nodes": [
					{
						"number": 42,
						"title": "Fix auth bug",
						"url": "https://github.com/org/repo/pull/42",
						"isDraft": false,
						"createdAt": "2026-03-28T10:00:00Z",
						"updatedAt": "2026-03-29T12:00:00Z",
						"additions": 24,
						"deletions": 8,
						"author": {"login": "alice"},
						"repository": {"nameWithOwner": "org/repo"},
						"headRefName": "fix-auth",
						"baseRefName": "main",
						"reviewDecision": "APPROVED",
						"labels": {"nodes": [{"name": "bug"}, {"name": "priority"}]},
						"commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "SUCCESS"}}}]}
					}
				]
			},
			"mine": {
				"nodes": [
					{
						"number": 10,
						"title": "WIP: Refactor",
						"url": "https://github.com/org/repo/pull/10",
						"isDraft": true,
						"author": {"login": "bob"},
						"repository": {"nameWithOwner": "org/lib"},
						"reviewDecision": null,
						"commits": {"nodes": [{"commit": {"statusCheckRollup": {"state": "FAILURE"}}}]}
					},
					{
						"number": 0,
						"title": "an issue, not a PR"
					}
				]
			}
		}
	}"#;

	#[test]
	fn parse_combined_basic() {
		let (review, _mine) = parse_combined_prs(SAMPLE).unwrap();
		assert_eq!(review.len(), 1);
		let pr = &review[0];
		assert_eq!(pr.number, 42);
		assert_eq!(pr.title, "Fix auth bug");
		assert_eq!(pr.author, "alice");
		assert_eq!(pr.repository, "org/repo");
		assert_eq!(pr.additions, 24);
		assert_eq!(pr.deletions, 8);
		assert_eq!(pr.head_ref, "fix-auth");
		assert_eq!(pr.base_ref, "main");
		assert_eq!(pr.review_decision, "APPROVED");
		assert_eq!(pr.status_check_rollup, "SUCCESS");
		assert_eq!(pr.labels, vec!["bug", "priority"]);
		assert!(!pr.is_draft);
	}

	#[test]
	fn parse_combined_mine_and_drops_non_pr() {
		let (_, mine) = parse_combined_prs(SAMPLE).unwrap();
		// number:0 node is filtered out
		assert_eq!(mine.len(), 1);
		let pr = &mine[0];
		assert_eq!(pr.number, 10);
		assert!(pr.is_draft);
		assert_eq!(pr.repository, "org/lib");
		assert_eq!(pr.review_decision, ""); // null → empty
		assert_eq!(pr.status_check_rollup, "FAILURE");
		assert!(pr.labels.is_empty());
	}

	#[test]
	fn parse_combined_empty() {
		let (review, mine) =
			parse_combined_prs(r#"{"data":{"reviewRequested":{"nodes":[]},"mine":{"nodes":[]}}}"#)
				.unwrap();
		assert!(review.is_empty());
		assert!(mine.is_empty());
	}

	#[test]
	fn parse_combined_no_checks() {
		let json = r#"{"data":{"reviewRequested":{"nodes":[]},"mine":{"nodes":[
			{"number": 5, "title": "no checks", "repository": {"nameWithOwner": "o/r"},
			 "commits": {"nodes": [{"commit": {"statusCheckRollup": null}}]}}
		]}}}"#;
		let (_, mine) = parse_combined_prs(json).unwrap();
		assert_eq!(mine.len(), 1);
		assert_eq!(mine[0].status_check_rollup, "");
	}

	#[test]
	fn rollup_state_mapping() {
		assert_eq!(map_rollup_state("SUCCESS"), "SUCCESS");
		assert_eq!(map_rollup_state("FAILURE"), "FAILURE");
		assert_eq!(map_rollup_state("ERROR"), "FAILURE");
		assert_eq!(map_rollup_state("PENDING"), "PENDING");
		assert_eq!(map_rollup_state("EXPECTED"), "PENDING");
		assert_eq!(map_rollup_state("WHATEVER"), "");
	}

	#[test]
	fn names_a_repository_this_computer_cannot_see() {
		let e = repo_error(
			AbundioError::Git("GraphQL: Could not resolve to a Repository with the name 'o/r'.".into()),
			"o/r",
		);
		assert_eq!(e.to_string(), "Git error: This computer's GitHub account cannot see o/r.");
	}

	#[test]
	fn build_query_contains_both_searches() {
		let q = build_combined_query();
		assert!(q.contains("review-requested:@me"));
		assert!(q.contains("author:@me"));
		assert!(q.contains("reviewDecision"));
		assert!(q.contains("statusCheckRollup"));
	}

	#[test]
	fn parse_combined_unparseable_is_friendly() {
		// Non-JSON noise (e.g. a captive-portal page) and JSON missing the
		// expected shape both yield the friendly message, never a serde dump.
		for bad in [
			"<html>Login to continue</html>",
			"",
			r#"{"errors":[{"message":"Something went wrong"}]}"#, // no `data`
		] {
			let AbundioError::Git(msg) = parse_combined_prs(bad).unwrap_err() else {
				panic!("expected Git error for input: {bad}");
			};
			assert_eq!(
				msg, "Couldn't read GitHub's response — try refreshing.",
				"input: {bad}"
			);
		}
	}

	#[test]
	fn offline_message_detects_windows_connectex() {
		// The exact shape from the user's offline report (Windows).
		let stderr = "gh: Post \"https://api.github.com/graphql\": dial tcp 140.82.121.5:443: connectex: A connection attempt failed because the connected party did not properly respond after a period of time, or established connection failed because connected host has failed to respond.";
		assert_eq!(
			offline_message(stderr),
			Some("Can't reach GitHub — check your internet connection.")
		);
	}

	#[test]
	fn offline_message_detects_dns_and_unreachable() {
		assert!(offline_message("dial tcp: lookup api.github.com: no such host").is_some());
		assert!(
			offline_message("dial tcp 140.82.121.6:443: connect: network is unreachable").is_some()
		);
		assert!(offline_message("Could not resolve host: github.com").is_some());
		assert!(
			offline_message("dial tcp: lookup api.github.com: Temporary failure in name resolution")
				.is_some()
		);
	}

	#[test]
	fn offline_message_ignores_non_network_errors() {
		// Auth / API errors must keep their original detail.
		assert!(offline_message("gh: Bad credentials (HTTP 401)").is_none());
		assert!(offline_message("GraphQL: Field 'foo' doesn't exist on type 'PullRequest'").is_none());
		assert!(offline_message("API rate limit exceeded").is_none());
	}

	fn notif(id: &str, kind: &str, url: &str) -> String {
		format!(r#"{{"id":"{id}","subject":{{"type":"{kind}","url":"{url}"}}}}"#)
	}

	#[test]
	fn parse_unread_page_keys_by_lowercased_repo_and_number() {
		let page = format!(
			"[{},{},{}]",
			notif("111", "PullRequest", "https://api.github.com/repos/Org/Repo/pulls/42"),
			notif("222", "PullRequest", "https://api.github.com/repos/org/other/pulls/7"),
			notif("333", "Issue", "https://api.github.com/repos/org/repo/issues/9"),
		);
		let (entries, items) = parse_unread_page(&page).unwrap();
		assert_eq!(items, 3, "every item counts toward pagination, PR or not");
		let t: UnreadThreads = entries.into_iter().collect();
		assert_eq!(t.len(), 2);
		assert_eq!(t.get(&("org/repo".to_string(), 42)), Some(&"111".to_string()));
		assert_eq!(t.get(&("org/other".to_string(), 7)), Some(&"222".to_string()));
	}

	#[test]
	fn parse_unread_page_skips_odd_items() {
		let page = format!(
			r#"[{{"id":"1","subject":{{"type":"PullRequest","url":null}}}},{},{},{{"no":"shape"}},{}]"#,
			notif("2", "PullRequest", "https://api.github.com/repos/o/r/issues/3"),
			notif("3", "PullRequest", "https://api.github.com/repos/o/r/pulls/x"),
			notif("4", "PullRequest", "https://api.github.com/repos/o/r/pulls/5"),
		);
		let (entries, items) = parse_unread_page(&page).unwrap();
		assert_eq!(items, 5);
		assert_eq!(entries, vec![(("o/r".to_string(), 5), "4".to_string())]);
	}

	#[test]
	fn parse_unread_page_empty_inbox_is_ok() {
		let (entries, items) = parse_unread_page("[]").unwrap();
		assert!(entries.is_empty());
		assert_eq!(items, 0);
	}

	#[test]
	fn parse_unread_page_reshaped_payload_is_an_error() {
		// An empty set here would show every PR as read with no note.
		for bad in [
			"<html>Login</html>",
			"",
			r#"{"message":"moved"}"#,
			r#"[{"thread_id":1,"topic":{}},{"thread_id":2,"topic":{}}]"#,
		] {
			assert!(parse_unread_page(bad).is_err(), "input: {bad}");
		}
	}

	#[test]
	fn unread_error_text_names_a_token_that_cannot_read_notifications() {
		let msg = "gh api notifications?per_page=50&page=1&since=2026-03-02T08:00:00Z failed: \
		           gh: Resource not accessible by personal access token (HTTP 403)";
		let text = unread_error_text(msg);
		assert!(text.contains("can't read notifications"), "{text}");
		assert!(!text.contains("per_page"), "no command line in the tooltip: {text}");
	}

	#[test]
	fn unread_error_text_keeps_only_stderr_otherwise() {
		assert_eq!(
			unread_error_text("gh api notifications?page=1 failed: gh: Bad gateway (HTTP 502)"),
			"gh: Bad gateway (HTTP 502)"
		);
		// Already-friendly messages (e.g. offline) pass through untouched.
		let offline = "Can't reach GitHub — check your internet connection.";
		assert_eq!(unread_error_text(offline), offline);
	}

	#[test]
	fn apply_unread_sets_and_clears() {
		let mut prs = vec![
			PullRequest { number: 42, repository: "Org/Repo".into(), ..Default::default() },
			PullRequest {
				number: 8,
				repository: "org/repo".into(),
				unread_thread_id: Some("stale".into()),
				..Default::default()
			},
		];
		let mut t = UnreadThreads::new();
		t.insert(("org/repo".to_string(), 42), "111".to_string());
		apply_unread(&mut prs, &t);
		assert_eq!(prs[0].unread_thread_id.as_deref(), Some("111"));
		assert_eq!(prs[1].unread_thread_id, None, "a PR with no unread thread is read");
	}

	#[test]
	fn unread_since_is_the_oldest_created_at() {
		let pr = |created: &str| PullRequest { created_at: created.into(), ..Default::default() };
		let a = [pr("2026-09-01T10:00:00Z"), pr("2026-03-02T08:00:00Z"), pr("2026-05-01T00:00:00Z")];
		assert_eq!(unread_since(&a).as_deref(), Some("2026-03-02T08:00:00Z"));
	}

	#[test]
	fn unread_since_is_none_with_no_prs_so_the_fetch_is_skipped() {
		assert_eq!(unread_since(&[] as &[PullRequest]), None);
	}

	#[test]
	fn unread_since_ignores_a_missing_timestamp_rather_than_widening() {
		let pr = |created: &str| PullRequest { created_at: created.into(), ..Default::default() };
		let b = [pr("2026-09-01T10:00:00Z"), pr("")];
		assert_eq!(unread_since(&b).as_deref(), Some("2026-09-01T10:00:00Z"));
		assert_eq!(unread_since(&[pr("")]), None, "no usable bound: skip, don't walk the inbox");
	}

	#[test]
	fn mark_thread_read_rejects_non_numeric_ids() {
		for bad in ["", "12/../../user", "abc", "1 2"] {
			assert!(matches!(
				mark_thread_read(bad),
				Err(AbundioError::InvalidOperation(_))
			));
		}
	}

	#[test]
	fn parse_issues_sorts_by_number_descending() {
		let all = r#"[
			{"number": 1, "title": "old", "url": "u1", "updatedAt": "2026-01-01T00:00:00Z", "labels": []},
			{"number": 2, "title": "new", "url": "u2", "updatedAt": "2026-03-01T00:00:00Z", "labels": [{"name": "bug"}]},
			{"number": 3, "title": "mine old", "url": "u3", "updatedAt": "2025-01-01T00:00:00Z", "labels": []}
		]"#;
		let mine = r#"[{"number": 1, "title": "old", "url": "u1", "updatedAt": "2026-01-01T00:00:00Z", "labels": []}]"#;
		let issues = parse_issues(all, mine).unwrap();
		let order: Vec<i32> = issues.iter().map(|i| i.number).collect();
		// Assigned #1 is marked, not pinned; #2 updated latest is not first.
		assert_eq!(order, vec![3, 2, 1]);
		assert!(issues[2].assigned_to_me);
		assert!(!issues[0].assigned_to_me);
		assert_eq!(issues[1].labels, vec!["bug".to_string()]);
	}

	/// An assigned issue beyond the general list's page must still be listed,
	/// once, and marked as the user's.
	#[test]
	fn parse_issues_includes_assigned_issues_the_general_page_missed() {
		let all = r#"[{"number": 1, "title": "a", "url": "u1", "updatedAt": "2026-01-01T00:00:00Z"}]"#;
		let mine = r#"[
			{"number": 900, "title": "far", "url": "u9", "updatedAt": "2024-01-01T00:00:00Z"},
			{"number": 1, "title": "a", "url": "u1", "updatedAt": "2026-01-01T00:00:00Z"}
		]"#;
		let issues = parse_issues(all, mine).unwrap();
		let order: Vec<(i32, bool)> = issues.iter().map(|i| (i.number, i.assigned_to_me)).collect();
		assert_eq!(order, vec![(900, true), (1, true)]);
	}

	#[test]
	fn parse_issues_rejects_garbage() {
		assert!(parse_issues("nope", "[]").is_err());
	}

	// ── Visibility (ADR-0095) ──

	#[test]
	fn valid_repo_name_takes_only_owner_slash_name() {
		for good in ["acme/app", "A.B/c_d-e", "a/b", "0/x"] {
			assert!(valid_repo_name(good), "{good}");
		}
		for bad in ["", "acme", "acme/app/extra", "/app", "acme/", "acme/app name", "acme/a?b", "acme/a;b"] {
			assert!(!valid_repo_name(bad), "{bad}");
		}
	}

	#[test]
	fn visibility_query_passes_names_as_variables_never_in_the_query() {
		let args = visibility_args(&["acme/app".to_string(), "org/lib".to_string()]);
		let query = args.iter().find(|a| a.starts_with("query=")).unwrap();
		assert!(!query.contains("acme/app"), "name must not be in the query text: {query}");
		assert!(!query.contains("org/lib"));
		assert!(query.contains("$o0: String!"));
		assert!(query.contains("r1: repository(owner: $o1, name: $n1)"));
		assert!(args.contains(&"o0=acme".to_string()));
		assert!(args.contains(&"n0=app".to_string()));
		assert!(args.contains(&"o1=org".to_string()));
		assert!(args.contains(&"n1=lib".to_string()));
	}

	#[test]
	fn parse_visibility_reads_visible_not_visible_and_unknown() {
		// Recorded shape: gh exits 1 while the JSON is on stdout; the hidden one
		// is null in `data` and NOT_FOUND in `errors` with its alias in `path`.
		let json = r#"{
			"data": {"r0": {"nameWithOwner": "acme/app"}, "r1": null, "r2": null},
			"errors": [
				{"type": "NOT_FOUND", "path": ["r1"], "message": "Could not resolve to a Repository with the name 'acme/hidden'."},
				{"type": "FORBIDDEN", "path": ["r2"], "message": "Resource not accessible"}
			]
		}"#;
		let repos: Vec<String> = ["acme/app", "acme/hidden", "acme/sso", "acme/other"]
			.iter()
			.map(|s| s.to_string())
			.collect();
		let out = parse_visibility(json, &repos);
		assert_eq!(out["acme/app"], RepoVisibility::Visible);
		assert_eq!(out["acme/hidden"], RepoVisibility::NotVisible);
		assert_eq!(out["acme/sso"], RepoVisibility::NotVisible);
		assert_eq!(out["acme/other"], RepoVisibility::Unknown);
	}

	#[test]
	fn parse_visibility_keeps_unknown_for_other_errors_and_bad_json() {
		let repos = vec!["acme/app".to_string()];
		// Rate limited / offline / wrong schema: never "not visible".
		for bad in [
			"",
			"<html>portal</html>",
			r#"{"errors":[{"type":"RATE_LIMITED","path":["r0"],"message":"API rate limit exceeded"}]}"#,
			r#"{"data":{"r0":null},"errors":[{"message":"Something else"}]}"#,
		] {
			assert_eq!(
				parse_visibility(bad, &repos)["acme/app"],
				RepoVisibility::Unknown,
				"{bad}"
			);
		}
	}

	#[test]
	fn parse_visibility_whole_query_failed_is_unknown() {
		// A GraphQL error with no path (whole-query failure) is not "cannot see".
		let repos = vec!["acme/app".to_string()];
		let json = r#"{"errors":[{"type":"NOT_FOUND","message":"Could not resolve"}]}"#;
		assert_eq!(
			parse_visibility(json, &repos)["acme/app"],
			RepoVisibility::Unknown
		);
	}

	#[test]
	fn filter_prs_to_repos_matches_in_lower_case() {
		let mut prs = vec![
			PullRequest { number: 1, repository: "Acme/App".into(), ..Default::default() },
			PullRequest { number: 2, repository: "acme/other".into(), ..Default::default() },
		];
		let asked: HashSet<String> = ["acme/app".to_string()].into_iter().collect();
		filter_prs_to_repos(&mut prs, &asked);
		assert_eq!(prs.len(), 1);
		assert_eq!(prs[0].number, 1);
	}
}
