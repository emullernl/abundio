//! In-app updater (Tauri updater plugin + GitHub Releases). See ADR-0014.
//!
//! The version *check* runs here in Rust — the single source of truth — and
//! emits `update-available` to the focused Window only, so N open Windows don't
//! each surface a prompt. Updates are **downloaded eagerly** when the user
//! accepts, then **installed on the next natural quit** (`apply_staged_update_on_quit`,
//! wired into the quit paths in `lib.rs`) so live PTYs and mid-turn Agents are
//! never killed mid-session. "Install & Restart now" (`updater_install_now`) is
//! the only path that interrupts running work, and the frontend guards it behind
//! an explicit confirm.
//!
//! Everything goes through these `#[tauri::command]`s rather than the JS updater
//! plugin, so no extra capability permissions are required (app-defined commands
//! are already callable from every Window).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::error::AbundioError;
use crate::workspace_store::WorkspaceStore;

/// Delay before the first auto-check so it stays off the launch critical path.
const INITIAL_CHECK_DELAY: Duration = Duration::from_secs(8);
/// Interval between background auto-checks for long-running sessions.
const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);

/// The repository whose Releases hold the release notes. Never taken from the
/// frontend — `updater_release_notes` accepts no URL, only a validated version.
const GITHUB_REPO: &str = "emullernl/abundio";
/// One page of releases, newest first. Deliberately not paginated: see ADR-0036.
const RELEASES_PAGE_SIZE: usize = 30;
/// How long a fetched release list is reused. Matches GitHub's unauthenticated
/// budget of 60 requests per hour per IP — the Settings page fetches on every
/// mount, so without this a few visits would exhaust it.
const NOTES_CACHE_TTL: Duration = Duration::from_secs(60 * 60);
/// Guards against a hung connection holding the What's new check open at launch.
const NOTES_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a *failed* fetch is remembered. Without this the rate-limited state
/// is the one state with no brake: every Settings mount, every Retry and every
/// "Check for updates" click would go straight back out to a GitHub that is
/// refusing us, spending the budget it is waiting for us to stop spending.
/// Short, so a user who reconnects is not locked out for long.
const NOTES_ERROR_TTL: Duration = Duration::from_secs(60);
/// Back-off when GitHub says we are rate-limited but gives no reset time.
const RATE_LIMIT_FALLBACK_BACKOFF: Duration = Duration::from_secs(10 * 60);
/// Ceiling on a server-supplied back-off, so a bad `X-RateLimit-Reset` cannot
/// wedge the feature shut for the rest of the session.
const MAX_RATE_LIMIT_BACKOFF: Duration = Duration::from_secs(60 * 60);
/// `settings` key holding the newest version whose notes the user has seen.
const LAST_SEEN_VERSION_KEY: &str = "last_seen_version";
/// `settings` key holding the *Get beta versions* choice: `on` or `off`, absent
/// until the user makes one. See `adopt_choice`.
const BETA_CHOICE_KEY: &str = "beta_updates";
/// How often a check starts over because the channel was switched meanwhile.
const MAX_CHECK_ATTEMPTS: usize = 3;

/// Update metadata surfaced to the frontend. Mirrors the relevant fields of
/// `tauri_plugin_updater::Update`.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub body: Option<String>,
    pub date: Option<String>,
    /// A **Beta**, also one that only GitHub's mark makes so. See `offers_beta`.
    pub beta: bool,
}

/// A snapshot of the app-global updater state, for a Window to hydrate from.
/// `UpdaterState` is owned by Rust and shared by every Window, but each Window's
/// Zustand store is its own JS context — without this, a Window that did not
/// itself run the check/download has no idea an update is staged.
///
/// Both slots can be filled at once: an older release downloaded and waiting to
/// install on quit, and a newer one found since. See the ADR-0014 addendum.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct UpdaterStatus {
    /// Downloaded and waiting to install on quit (or on "Restart now").
    pub staged: Option<UpdateInfo>,
    /// Found by a check, not downloaded. Always newer than `staged`.
    pub available: Option<UpdateInfo>,
}

/// Payload-free event sent whenever `pending` or `staged` changes. Receivers
/// re-read through `updater_status`. Only the Settings window listens: the
/// prompt in Profile windows is driven by `update-available`, which goes to one
/// Window only.
const STATE_CHANGED_EVENT: &str = "updater-state-changed";

/// One published GitHub Release, reduced to what the app renders. See ADR-0036.
///
/// `version` has the tag's leading `v` stripped, so it compares directly against
/// the running version. `body` is raw Markdown — the frontend renders it through
/// the sanitizing Markdown pipeline, never as HTML.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseNote {
    pub version: String,
    pub body: String,
    pub published_at: Option<String>,
    pub url: String,
    /// A **Beta**: GitHub's pre-release mark, or a `-beta.N` version. The
    /// frontend hides these off the Beta channel (ADR-0092).
    pub beta: bool,
}

/// One page of release notes, plus whether GitHub had more to give.
///
/// `has_more` is computed **before** filtering, because `parse_releases` drops
/// drafts and tags it cannot read, and the frontend hides betas off the Beta
/// channel — so a full page of 30 can end up as a handful of entries. Without this the frontend cannot tell
/// "your version fell off the page" from "your version was never published",
/// and the anchoring rule would claim older releases exist that do not.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseNotesPage {
    pub releases: Vec<ReleaseNote>,
    pub has_more: bool,
}

/// The subset of GitHub's release JSON we read. Everything else is ignored, so
/// the API growing new fields cannot break the parse.
#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
}

/// Download progress, emitted as `update-download-progress`.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct DownloadProgress {
    downloaded: u64,
    total: Option<u64>,
}

/// Managed state holding the most recent check result and, once downloaded, the
/// staged installer bytes ready to apply on quit or on demand.
pub struct UpdaterState {
    inner: Mutex<UpdaterInner>,
    /// Whether the background loop should hit the network. Mirrors the frontend
    /// "Automatically check for updates" setting. The manual "Check now" button
    /// bypasses this entirely.
    ///
    /// Defaults to `false`: Rust never auto-checks until the frontend explicitly
    /// pushes the persisted setting via `updater_set_auto_check` on rehydrate.
    /// This avoids a startup TOCTOU where an opted-out user's first auto-check
    /// could fire before the disabled flag arrived. Do not flip this to `true`
    /// without also dropping the frontend's explicit push.
    auto_check: AtomicBool,
    /// Whether checks follow the **Beta channel** (ADR-0092). The effective
    /// value, worked out by `updater_set_beta` from the user's choice and the
    /// running version. Pushed by the frontend before `auto_check`, so no
    /// background check runs on the wrong channel.
    beta: AtomicBool,
}

#[derive(Default)]
struct UpdaterInner {
    /// Result of the last check, consumed by `download`.
    pending: Option<Update>,
    /// Downloaded installer bytes + the matching `Update`, ready to install.
    staged: Option<(Update, Vec<u8>)>,
    /// The user's *Get beta versions* choice, once read from the `settings`
    /// table or heard from a Window. See `adopt_choice`.
    beta_choice: Option<bool>,
    /// A `download` is in flight. Between taking `pending` and setting `staged`
    /// the state holds neither, so without this a second caller would be told
    /// "no pending update" — true, but misleading. Deliberately NOT surfaced by
    /// `updater_status`: reporting a downloading state would oblige us to
    /// broadcast a completion event, and a missed one would strand a Window on
    /// a progress bar forever. See docs/plans/updater-quit-routes-and-settings-parity.md.
    downloading: bool,
    /// Last successful release-notes fetch and when it landed. App-global, so
    /// the Settings page in one Window and the What's new check share one
    /// result rather than each spending a request. Behind an `Arc` because the
    /// What's new check only reads it, and copying 30 Markdown bodies to answer
    /// "which release am I on?" is pure waste. See ADR-0036.
    notes: Option<(Instant, Arc<ReleaseNotesPage>)>,
    /// Last *failed* fetch: when it happened, how long to honour it for, and
    /// what to say meanwhile. Separate from `notes` so a failure never evicts a
    /// good list. The duration is per-failure because a rate-limited response
    /// tells us when it lifts, while an offline one gets the short default.
    notes_error: Option<(Instant, Duration, String)>,
}

impl UpdaterState {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(UpdaterInner::default()),
            // Off until the frontend pushes the persisted setting — see field doc.
            auto_check: AtomicBool::new(false),
            beta: AtomicBool::new(false),
        }
    }
}

// ── Release notes (ADR-0036) ──

/// A version this app can be, ordered as semver orders it: `2.3.0-beta.1` <
/// `2.3.0-beta.2` < `2.3.0`. The derived order compares the fields in turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct AppVersion {
    major: u64,
    minor: u64,
    patch: u64,
    stage: Stage,
}

/// The variant order matters: a Beta comes before its normal release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Beta(u64),
    Normal,
}

/// Reads `major.minor.patch`, with an optional `-beta.N` (N from 1).
///
/// Deliberately strict rather than a full semver implementation:
/// `scripts/release.sh` refuses to tag anything else, so a tag with another
/// suffix is not a release this app can be running. `parseVersion` in
/// `releaseNotes.ts` is its twin.
fn parse_version(version: &str) -> Option<AppVersion> {
    let (numbers, stage) = match version.split_once("-beta.") {
        Some((numbers, n)) => {
            if !n.bytes().all(|b| b.is_ascii_digit()) || n.starts_with('0') {
                return None;
            }
            (numbers, Stage::Beta(n.parse().ok()?))
        }
        None => (version, Stage::Normal),
    };
    let mut parts = numbers.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(AppVersion {
        major,
        minor,
        patch,
        stage,
    })
}

/// Whether this version is a **Beta** (`x.y.z-beta.N`).
fn is_beta(version: &str) -> bool {
    parse_version(version).is_some_and(|v| matches!(v.stage, Stage::Beta(_)))
}

/// Which choice to follow when a Window sends one. Only the switch itself
/// (`toggled`) may change a known choice: every Window also sends its stored
/// copy when its settings load, and a new Window's storage can be empty or
/// stale, which must not move the user to the other channel. The known choice
/// is kept in the database, so this holds across restarts too.
fn adopt_choice(known: Option<bool>, sent: Option<bool>, toggled: bool) -> Option<bool> {
    if toggled {
        sent
    } else {
        known.or(sent)
    }
}

fn choice_from_setting(value: Option<&str>) -> Option<bool> {
    match value {
        Some("on") => Some(true),
        Some("off") => Some(false),
        _ => None,
    }
}

/// Whether the release on offer is a Beta: by its version, or because the
/// releases list says GitHub marks it as a pre-release.
fn offers_beta(version: &str, releases: &[ReleaseNote]) -> bool {
    is_beta(version) || releases.iter().any(|r| r.beta && r.version == version)
}

impl UpdaterInner {
    fn is_beta_update(&self, update: &Update) -> bool {
        let releases = self.notes.as_ref().map_or(&[][..], |(_, page)| &page.releases);
        offers_beta(&update.version, releases)
    }

    fn info(&self, update: &Update) -> UpdateInfo {
        UpdateInfo {
            version: update.version.clone(),
            current_version: update.current_version.clone(),
            body: update.body.clone(),
            date: update.date.map(|d| d.to_string()),
            beta: self.is_beta_update(update),
        }
    }
}

/// Whether the user is on the **Beta channel**: their own choice, and without
/// one only while a Beta is running. `betaUpdatesOn` in `releaseNotes.ts` is
/// its twin.
fn beta_channel(choice: Option<bool>, running: &str) -> bool {
    choice.unwrap_or_else(|| is_beta(running))
}

/// True when `a` is strictly newer than `b`. Unparseable versions are never
/// newer — a version we cannot read must not trigger a What's new card.
fn is_newer(a: &str, b: &str) -> bool {
    match (parse_version(a), parse_version(b)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// Turns GitHub's releases JSON into the list the frontend renders.
///
/// Keeps prereleases, marked as `beta`: the Beta channel picks its Update from
/// this list and the frontend hides them from everyone else (ADR-0092). Drops
/// drafts (belt and braces: the unauthenticated API does not return them, which
/// is ADR-0014's publish-is-the-gate rule enforced by GitHub). Tags that are not
/// `vMAJOR.MINOR.PATCH` or `vMAJOR.MINOR.PATCH-beta.N` are skipped rather than
/// guessed at. Order is preserved: GitHub returns newest first.
fn parse_releases(json: &str) -> Result<ReleaseNotesPage, AbundioError> {
    let raw: Vec<GithubRelease> = serde_json::from_str(json).map_err(|e| {
        AbundioError::InvalidOperation(format!("could not read GitHub releases: {e}"))
    })?;
    // Counted before the filter: a full page means GitHub had at least this
    // many, whatever we then discard. See `ReleaseNotesPage::has_more`.
    let has_more = raw.len() >= RELEASES_PAGE_SIZE;
    let releases = raw
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let version = r.tag_name.strip_prefix('v').unwrap_or(&r.tag_name);
            parse_version(version)?;
            Some(ReleaseNote {
                version: version.to_string(),
                beta: r.prerelease || is_beta(version),
                body: r.body.unwrap_or_default().trim().to_string(),
                published_at: r.published_at,
                url: r.html_url.unwrap_or_else(|| {
                    format!("https://github.com/{GITHUB_REPO}/releases/tag/{}", r.tag_name)
                }),
            })
        })
        .collect();
    Ok(ReleaseNotesPage {
        releases,
        has_more,
    })
}

/// Installs rustls' process-wide default crypto provider, once.
///
/// We build reqwest with `rustls-no-provider` to match what tauri-plugin-updater
/// already resolves, which keeps this off a second TLS stack — but that feature
/// means exactly what it says: rustls having its `ring` backend *compiled in* is
/// not the same as a provider being *installed*, and `Client::build()` panics
/// with "No provider set" when it goes looking. The updater plugin installs one
/// for its own client, so nothing is inherited here.
///
/// `install_default` returns `Err` when a provider is already set, which is a
/// success for our purposes — any provider will do.
pub(crate) fn ensure_crypto_provider() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Builds the HTTP client used for release notes.
///
/// Separate from `fetch_releases` so it can be tested without the network:
/// building the client is where the missing-provider panic lived.
fn build_client() -> Result<reqwest::Client, AbundioError> {
    ensure_crypto_provider();
    reqwest::Client::builder()
        .timeout(NOTES_REQUEST_TIMEOUT)
        .build()
        .map_err(|e| AbundioError::InvalidOperation(format!("http client: {e}")))
}

/// Fetches one page of published releases from GitHub.
///
/// Unauthenticated: these are public releases, and asking the user for a token
/// to read their own changelog would be absurd. That caps us at 60 requests per
/// hour per IP, which is what `NOTES_CACHE_TTL` is sized against.
async fn fetch_releases(app: &AppHandle) -> Result<ReleaseNotesPage, AbundioError> {
    let agent = format!("Abundio/{}", app.package_info().version);
    fetch_releases_as(&agent).await
}

/// How long GitHub wants us to wait, if this response says we are rate-limited.
///
/// `x-ratelimit-remaining: 0` is the signal (a 403 can mean other things), and
/// `x-ratelimit-reset` is a Unix timestamp. Clamped, because a clock skew or a
/// malformed header must not wedge release notes shut for the session.
fn rate_limit_backoff(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let header = |name: &str| headers.get(name)?.to_str().ok()?.parse::<u64>().ok();
    if header("x-ratelimit-remaining") != Some(0) {
        return None;
    }
    let Some(reset) = header("x-ratelimit-reset") else {
        return Some(RATE_LIMIT_FALLBACK_BACKOFF);
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    let wait = Duration::from_secs(reset.saturating_sub(now));
    Some(wait.clamp(NOTES_ERROR_TTL, MAX_RATE_LIMIT_BACKOFF))
}

/// The network half, with no Tauri in it — so it can be exercised for real
/// against GitHub by the ignored test at the bottom of this file.
async fn fetch_releases_as(user_agent: &str) -> Result<ReleaseNotesPage, AbundioError> {
    let url = format!(
        "https://api.github.com/repos/{GITHUB_REPO}/releases?per_page={RELEASES_PAGE_SIZE}"
    );
    let client = build_client()?;
    let response = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        // GitHub rejects requests without one.
        .header("User-Agent", user_agent)
        .send()
        .await
        .map_err(|e| {
            AbundioError::InvalidOperation(format!("could not reach GitHub: {e}"))
        })?;
    if !response.status().is_success() {
        let status = response.status();
        // A rate-limited response carries how long to wait; honour it so the
        // negative cache backs off for exactly as long as GitHub wants.
        let backoff = rate_limit_backoff(response.headers());
        let message = format!("GitHub returned {status}");
        return Err(match backoff {
            Some(wait) => AbundioError::RateLimited { message, wait },
            None => AbundioError::InvalidOperation(message),
        });
    }
    let body = response.text().await.map_err(|e| {
        AbundioError::InvalidOperation(format!("could not read GitHub response: {e}"))
    })?;
    parse_releases(&body)
}

/// How long a cached failure should be honoured for.
fn error_backoff(err: &AbundioError) -> Duration {
    match err {
        AbundioError::RateLimited { wait, .. } => *wait,
        _ => NOTES_ERROR_TTL,
    }
}

/// Returns the cached release list, fetching when it is missing or stale.
///
/// `refresh` bypasses the *success* cache but deliberately **not** the failure
/// one. That is what makes the error branch's Retry honest: while GitHub is
/// refusing us, clicking Retry (or holding down "Check for updates") returns the
/// remembered failure instead of spending another request against the budget we
/// are waiting on. See ADR-0036.
///
/// The cache lock is never held across the network call. Two Windows opening
/// Settings at the same moment therefore each spend a request — the cache makes
/// repeat visits free, not concurrent first visits.
async fn releases_cached(
    app: &AppHandle,
    refresh: bool,
) -> Result<Arc<ReleaseNotesPage>, AbundioError> {
    if let Some(state) = app.try_state::<UpdaterState>() {
        let inner = state.inner.lock().unwrap();
        if let Some((failed_at, wait, message)) = inner.notes_error.as_ref() {
            if failed_at.elapsed() < *wait {
                return Err(AbundioError::InvalidOperation(message.clone()));
            }
        }
        if !refresh {
            if let Some((fetched_at, page)) = inner.notes.as_ref() {
                if fetched_at.elapsed() < NOTES_CACHE_TTL {
                    return Ok(page.clone());
                }
            }
        }
    }
    match fetch_releases(app).await {
        Ok(page) => {
            let page = Arc::new(page);
            if let Some(state) = app.try_state::<UpdaterState>() {
                let mut inner = state.inner.lock().unwrap();
                inner.notes = Some((Instant::now(), page.clone()));
                // A success clears the back-off, so a reconnecting user is not
                // held to the remainder of a stale one.
                inner.notes_error = None;
            }
            Ok(page)
        }
        Err(e) => {
            if let Some(state) = app.try_state::<UpdaterState>() {
                let mut inner = state.inner.lock().unwrap();
                inner.notes_error = Some((Instant::now(), error_backoff(&e), e.to_string()));
                // `notes` is deliberately left alone: a failed refresh must not
                // throw away a list that is already on screen.
            }
            Err(e)
        }
    }
}

/// What a successful check did to the held `pending` slot.
#[derive(Debug, PartialEq)]
struct Settled {
    /// The found release is now held as available.
    stored: bool,
    /// `pending` was filled, replaced or cleared.
    changed: bool,
}

/// Applies a successful check result to `pending`. The Update is the newest
/// release (see the ADR-0014 addendum), so:
///
/// - a release newer than the staged one (or with nothing staged) replaces
///   whatever is held;
/// - a release no newer than the staged one is not worth offering — it is
///   already downloaded — and clears `pending`;
/// - no release at all (up to date, or the release was pulled) clears
///   `pending` too. `staged` is never touched here.
///
/// A *failed* check must not reach this function: it says nothing about which
/// release is newest, so it changes nothing.
///
/// Generic over the held value because a real `Update` cannot be constructed
/// outside the plugin, which would leave this untestable.
fn settle_check<T>(
    pending: &mut Option<T>,
    held_version: Option<&str>,
    found: Option<(T, &str)>,
    staged_version: Option<&str>,
) -> Settled {
    match found {
        Some((update, version))
            if staged_version.is_none_or(|staged| is_newer(version, staged)) =>
        {
            *pending = Some(update);
            Settled {
                stored: true,
                // Re-finding the release already held is not a change.
                changed: held_version != Some(version),
            }
        }
        _ => Settled {
            stored: false,
            changed: pending.take().is_some(),
        },
    }
}

/// Whether the held release must survive a check that could not see Betas (see
/// `Found::complete`): unless that check found something newer, it says nothing
/// about the one on offer.
fn keeps_held(complete: bool, held: Option<&str>, found: Option<&str>) -> bool {
    !complete
        && held.is_some_and(|held| found.is_none_or(|found| !is_newer(found, held)))
}

/// `settle_check` on the real state. Returns the info of the release now on
/// offer, if this check stored or confirmed one.
fn settle_found(inner: &mut UpdaterInner, found: Found) -> (Option<UpdateInfo>, bool) {
    let Found { update: found, complete } = found;
    if keeps_held(
        complete,
        inner.pending.as_ref().map(|u| u.version.as_str()),
        found.as_ref().map(|u| u.version.as_str()),
    ) {
        return (inner.pending.as_ref().map(|u| inner.info(u)), false);
    }
    let info = found.as_ref().map(|u| inner.info(u));
    let version = found.as_ref().map(|u| u.version.clone());
    let staged_version = inner.staged.as_ref().map(|(u, _)| u.version.clone());
    let held_version = inner.pending.as_ref().map(|u| u.version.clone());
    let settled = settle_check(
        &mut inner.pending,
        held_version.as_deref(),
        found.zip(version.as_deref()),
        staged_version.as_deref(),
    );
    (info.filter(|_| settled.stored), settled.changed)
}

/// The result of asking GitHub for an Update.
struct Found {
    update: Option<Update>,
    /// False when the Beta channel had to fall back to the normal address, so
    /// the answer does not cover Betas.
    complete: bool,
}

/// The newest release by version, not by publish date: a `2.2.1` published
/// after `2.3.0-beta.1` is still the older one.
fn newest_release(releases: &[ReleaseNote]) -> Option<&ReleaseNote> {
    releases.iter().max_by_key(|r| parse_version(&r.version))
}

/// The version the Beta channel offers to someone running `running`, if any.
fn beta_target<'a>(releases: &'a [ReleaseNote], running: &str) -> Option<&'a str> {
    newest_release(releases)
        .map(|r| r.version.as_str())
        .filter(|version| is_newer(version, running))
}

/// The updater manifest of one release. CI attaches it to every release.
fn manifest_url(version: &str) -> String {
    format!("https://github.com/{GITHUB_REPO}/releases/download/v{version}/latest.json")
}

/// Checks the normal address, `releases/latest`, which skips prereleases.
async fn check_stable(app: &AppHandle) -> Result<Option<Update>, String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    updater.check().await.map_err(|e| e.to_string())
}

/// Checks for the Beta channel: the newest release in the (cached) list, read
/// from that release's own manifest.
async fn check_beta(app: &AppHandle, refresh: bool) -> Result<Option<Update>, String> {
    let page = releases_cached(app, refresh).await.map_err(|e| e.to_string())?;
    let running = app.package_info().version.to_string();
    let Some(version) = beta_target(&page.releases, &running) else {
        return Ok(None);
    };
    let url = manifest_url(version)
        .parse()
        .map_err(|e| format!("bad manifest address: {e}"))?;
    let updater = app
        .updater_builder()
        .endpoints(vec![url])
        .and_then(|builder| builder.build())
        .map_err(|e| e.to_string())?;
    updater.check().await.map_err(|e| e.to_string())
}

/// Asks GitHub for an Update on the user's channel. `refresh` bypasses the
/// hourly cache of the releases list, which only the Beta channel reads.
///
/// Starts over when the channel was switched while it was on the network, or
/// the answer for the old channel would be held as if it were the new one's.
async fn find_update(app: &AppHandle, refresh: bool) -> Result<Found, String> {
    let on_beta = || {
        app.try_state::<UpdaterState>()
            .is_some_and(|s| s.beta.load(Ordering::Relaxed))
    };
    let mut attempt = 1;
    loop {
        let beta = on_beta();
        let result = if beta {
            match check_beta(app, refresh).await {
                Ok(update) => Ok(Found { update, complete: true }),
                // No list (offline, rate-limited) or no usable manifest. The
                // normal address still serves normal releases.
                Err(e) => {
                    eprintln!("[abundio] beta check failed, using the normal address: {e}");
                    check_stable(app)
                        .await
                        .map(|update| Found { update, complete: false })
                }
            }
        } else {
            check_stable(app).await.map(|update| Found {
                // A Beta published without GitHub's pre-release mark.
                update: update.filter(|u| !is_beta(&u.version)),
                complete: true,
            })
        };
        if on_beta() == beta || attempt == MAX_CHECK_ATTEMPTS {
            return result;
        }
        attempt += 1;
    }
}

/// Runs a check and settles the result into `pending` (see `settle_check`). A
/// newly stored release is announced with `update-available` to one
/// Profile-bound Window; any change to what is held is announced with
/// `updater-state-changed`. Shared by the background loop; the manual command
/// path uses `updater_check` directly.
async fn check_and_emit(app: &AppHandle) -> Result<(), String> {
    // Same rule as `updater_check`: a download in flight owns the update, and
    // refilling `pending` under it would offer an "Install update" that fails.
    // Checked again after the await, since a download can start mid-check.
    // Either way this returns `Ok`, so the loop sleeps its full interval: a
    // download that overlapped a check skips that round. Harmless — the
    // download itself ends in a staged update, and opening Settings → Updates
    // checks on its own.
    if app
        .try_state::<UpdaterState>()
        .is_some_and(|s| check_blocked(&s.inner.lock().unwrap()))
    {
        return Ok(());
    }
    let found = find_update(app, false).await?;
    let Some(state) = app.try_state::<UpdaterState>() else {
        return Ok(());
    };
    let (stored, changed) = {
        let mut inner = state.inner.lock().unwrap();
        if check_blocked(&inner) {
            return Ok(());
        }
        settle_found(&mut inner, found)
    };
    if changed {
        let _ = app.emit(STATE_CHANGED_EVENT, ());
    }
    if let Some(info) = stored {
        let _ = crate::window_management::emit_to_one_profile_window(
            app,
            "update-available",
            info,
        );
    }
    Ok(())
}

/// Spawns the background auto-check loop: one check shortly after launch, then
/// on a fixed interval, skipping the network entirely when auto-check is off.
pub fn start_auto_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(INITIAL_CHECK_DELAY).await;
        loop {
            let enabled = app
                .try_state::<UpdaterState>()
                .map(|s| s.auto_check.load(Ordering::Relaxed))
                .unwrap_or(false);
            if enabled {
                if let Err(e) = check_and_emit(&app).await {
                    eprintln!("[abundio] auto update check failed: {e}");
                }
            }
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

/// Installs a staged update, if any, as part of shutdown. Idempotent — the
/// staged bytes are taken out on the first call, so the multiple quit paths in
/// `lib.rs` can each call it safely. Best-effort; logs on failure rather than
/// blocking the quit. On macOS/Linux this swaps the bundle in place; on Windows
/// it launches the (passive) installer as the app exits.
pub fn apply_staged_update_on_quit(app: &AppHandle) {
    let Some(state) = app.try_state::<UpdaterState>() else {
        return;
    };
    let staged = state.inner.lock().unwrap().staged.take();
    if let Some((update, bytes)) = staged {
        let version = update.version.clone();
        // Borrow the bytes so we can re-stage them if the install fails.
        match update.install(&bytes) {
            Ok(()) => eprintln!("[abundio] staged update {version} installed on quit"),
            Err(e) => {
                eprintln!("[abundio] staged update {version} install on quit failed: {e}");
                // Re-stage so a subsequent quit retries rather than permanently
                // losing the downloaded bundle to a transient failure.
                state.inner.lock().unwrap().staged = Some((update, bytes));
            }
        }
    }
}

// ── What's new after an upgrade (ADR-0036) ──

/// Decides whether a version bump is worth a What's new card.
///
/// A fresh install (`last_seen` is `None`) is deliberately **not** a bump: the
/// user never upgraded from anything, so a changelog would be noise. A downgrade
/// is not one either, and it must not rewrite the flag — going back up to a
/// version already seen should stay quiet.
fn should_show_whats_new(running: &str, last_seen: Option<&str>) -> bool {
    match last_seen {
        None => false,
        Some(seen) => is_newer(running, seen),
    }
}

/// Runs the What's new check shortly after launch: compare the running version
/// against `last_seen_version`, fetch the notes, and emit `whats-new` to one
/// Window. See ADR-0036.
///
/// The flag advances **only** once notes were actually in hand, so an offline
/// launch shows nothing and tries again next time rather than silently
/// consuming the card. The one exception is a fetch that succeeded and found no
/// release for this version — a development build, or one still in draft. That
/// is an answer rather than a failure, so it marks the version seen; otherwise
/// every launch of a dev build would re-fetch forever.
pub fn start_whats_new_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(INITIAL_CHECK_DELAY).await;

        let running = app.package_info().version.to_string();
        let Some(store) = app.try_state::<WorkspaceStore>() else {
            return;
        };
        let last_seen = store.get_setting(LAST_SEEN_VERSION_KEY).ok().flatten();

        // Fresh install: record where we came in, and never show a card for it.
        if last_seen.is_none() {
            let _ = store.set_setting(LAST_SEEN_VERSION_KEY, &running);
            return;
        }
        if !should_show_whats_new(&running, last_seen.as_deref()) {
            return;
        }

        // Drop the state borrow before awaiting — `State` is not held across the
        // network call, and the store is re-borrowed afterwards.
        drop(store);

        let releases = match releases_cached(&app, false).await {
            Ok(releases) => releases,
            // Offline, rate-limited, or GitHub is down. Leave the flag alone so
            // a later launch still gets the card.
            Err(e) => {
                eprintln!("[abundio] what's new: could not fetch release notes: {e}");
                return;
            }
        };

        let Some(store) = app.try_state::<WorkspaceStore>() else {
            return;
        };
        match releases.releases.iter().find(|r| r.version == running) {
            Some(note) if !note.body.is_empty() => {
                let _ = crate::window_management::emit_to_one_profile_window(
                    &app,
                    "whats-new",
                    note.clone(),
                );
            }
            // Fetched successfully, but this version has no published notes.
            // Settled, not pending — mark it seen so we stop asking.
            _ => {
                let _ = store.set_setting(LAST_SEEN_VERSION_KEY, &running);
            }
        }
    });
}

// ── Commands ──


/// Whether a check must not run right now. While a download is in flight
/// `pending` is empty, so a check would refill it and the Settings page would
/// offer "Install update" — which then fails with "a download is already in
/// progress". Refusing here keeps `downloading` out of `updater_status` (see
/// the note on `UpdaterInner::downloading`). Issue #200.
fn check_blocked(inner: &UpdaterInner) -> bool {
    inner.downloading
}

/// Manual check (the Settings "Check for updates" button, and opening the
/// Updates section). Settles the result into `pending` (see `settle_check`)
/// and returns the stored release's info. `None` means nothing newer than what
/// is installed or already downloaded. `refresh` (the button) makes the Beta
/// channel read a fresh releases list, which the release notes then share.
#[tauri::command]
pub async fn updater_check(
    app: AppHandle,
    state: State<'_, UpdaterState>,
    refresh: Option<bool>,
) -> Result<Option<UpdateInfo>, AbundioError> {
    // Scoped so the lock is released before the network await.
    {
        let inner = state.inner.lock().unwrap();
        if check_blocked(&inner) {
            return Err(AbundioError::UpdateDownloading);
        }
    }
    let found = find_update(&app, refresh.unwrap_or(false))
        .await
        .map_err(|e| AbundioError::InvalidOperation(format!("update check failed: {e}")))?;
    let complete = found.complete;
    let (stored, changed) = {
        // A download may have started while we were on the network.
        let mut inner = state.inner.lock().unwrap();
        if check_blocked(&inner) {
            return Err(AbundioError::UpdateDownloading);
        }
        settle_found(&mut inner, found)
    };
    if changed {
        let _ = app.emit(STATE_CHANGED_EVENT, ());
    }
    // "Up to date" would be a guess: the fallback cannot see Betas.
    if stored.is_none() && !complete {
        return Err(AbundioError::InvalidOperation(
            "beta versions could not be checked, try again later".into(),
        ));
    }
    Ok(stored)
}

/// Clears `UpdaterInner::downloading` however `updater_download` leaves — normal
/// return, `?`, panic, or the command future being dropped when its invoking
/// Window closes mid-download. Without this the flag latches `true` for the rest
/// of the process and every later download from every Window is refused with
/// "a download is already in progress", with no command able to reset it.
struct DownloadGuard<'a>(&'a Mutex<UpdaterInner>);

impl Drop for DownloadGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut inner) = self.0.lock() {
            inner.downloading = false;
        }
    }
}

/// Downloads the pending update's installer, emitting `update-download-progress`
/// as bytes arrive, and stages it for install. The bundle is NOT applied here —
/// that happens on quit (default) or via `updater_install_now`.
#[tauri::command]
pub async fn updater_download(
    app: AppHandle,
    state: State<'_, UpdaterState>,
) -> Result<(), AbundioError> {
    // Take ownership of the pending update so we can hold it across the await.
    // Distinguish "someone else is already downloading" from "nothing to
    // download" — both leave `pending` empty, but only one is a user error.
    let update = {
        let mut inner = state.inner.lock().unwrap();
        if inner.downloading {
            return Err(AbundioError::InvalidOperation(
                "a download is already in progress".into(),
            ));
        }
        let update = inner.pending.take().ok_or_else(|| {
            AbundioError::InvalidOperation("no pending update to download".into())
        })?;
        inner.downloading = true;
        update
    };
    // Own the flag from here on — see `DownloadGuard`.
    let _guard = DownloadGuard(&state.inner);

    let downloaded = Arc::new(AtomicU64::new(0));
    let progress_app = app.clone();
    let progress_downloaded = downloaded.clone();

    let result = update
        .download(
            move |chunk_len, content_len| {
                let total = progress_downloaded.fetch_add(chunk_len as u64, Ordering::Relaxed)
                    + chunk_len as u64;
                let _ = progress_app.emit(
                    "update-download-progress",
                    DownloadProgress {
                        downloaded: total,
                        total: content_len,
                    },
                );
            },
            || {},
        )
        .await;

    // The flag is cleared by `_guard` on every exit path. Put the update back as
    // `pending` on failure so a retry doesn't need a fresh check.
    //
    // On success the new bundle replaces any older staged one — which, until
    // this point, was kept so a quit mid-download still installs something.
    let outcome = {
        let mut inner = state.inner.lock().unwrap();
        match result {
            Ok(bytes) => {
                inner.staged = Some((update, bytes));
                Ok(())
            }
            Err(e) => {
                // Unless the user left the Beta channel meanwhile.
                if state.beta.load(Ordering::Relaxed) || !inner.is_beta_update(&update) {
                    inner.pending = Some(update);
                }
                Err(AbundioError::InvalidOperation(format!(
                    "update download failed: {e}"
                )))
            }
        }
    };
    let _ = app.emit(STATE_CHANGED_EVENT, ());
    outcome
}

/// Installs the staged update immediately and restarts the app. The frontend
/// guards this behind an explicit confirm (it terminates all Windows, PTYs and
/// Agents). `app.restart()` never returns.
#[tauri::command]
pub async fn updater_install_now(
    app: AppHandle,
    state: State<'_, UpdaterState>,
) -> Result<(), AbundioError> {
    let staged = {
        let mut inner = state.inner.lock().unwrap();
        // Restarting mid-download would install the older staged bundle and
        // abandon the newer one being fetched.
        if inner.downloading {
            return Err(AbundioError::UpdateDownloading);
        }
        inner.staged.take()
    };
    let (update, bytes) =
        staged.ok_or_else(|| AbundioError::InvalidOperation("no staged update to install".into()))?;
    if let Err(e) = update.install(&bytes) {
        // Re-stage rather than dropping the bundle, exactly as
        // `apply_staged_update_on_quit` does. The macOS admin-authorisation
        // prompt is user-cancellable, and losing the download to a cancelled
        // dialog would force a full re-check and re-download.
        state.inner.lock().unwrap().staged = Some((update, bytes));
        let _ = app.emit(STATE_CHANGED_EVENT, ());
        return Err(AbundioError::InvalidOperation(format!(
            "update install failed: {e}"
        )));
    }
    app.restart();
}

/// Reports the app-global updater state so any Window can hydrate its own
/// store. Both slots are reported: an older release can be staged while a newer
/// one is available, and the views show both.
#[tauri::command]
pub async fn updater_status(
    state: State<'_, UpdaterState>,
) -> Result<UpdaterStatus, AbundioError> {
    let inner = state.inner.lock().unwrap();
    Ok(UpdaterStatus {
        staged: inner.staged.as_ref().map(|(update, _)| inner.info(update)),
        available: inner.pending.as_ref().map(|u| inner.info(u)),
    })
}

/// Enables/disables the background auto-check loop's network calls. Called by
/// the frontend on startup (from the persisted setting) and on toggle change;
/// the Rust flag is the app-wide source of truth across all Windows.
#[tauri::command]
pub async fn updater_set_auto_check(
    state: State<'_, UpdaterState>,
    enabled: bool,
) -> Result<(), AbundioError> {
    state.auto_check.store(enabled, Ordering::Relaxed);
    Ok(())
}

/// Follows the user's *Get beta versions* choice; `None` means they never made
/// one (see `beta_channel`). Sent when a Window's settings load, and with
/// `toggled` when the user flips the switch (see `adopt_choice`). Returns the
/// choice now followed, so a Window with a stale copy can correct itself.
///
/// Leaving the channel drops a Beta that is on offer at once, without waiting
/// for a check that may fail. A downloaded one is kept and still installs on
/// quit, as the user already accepted it (ADR-0014 addendum).
#[tauri::command]
pub async fn updater_set_beta(
    app: AppHandle,
    state: State<'_, UpdaterState>,
    store: State<'_, WorkspaceStore>,
    choice: Option<bool>,
    toggled: Option<bool>,
) -> Result<Option<bool>, AbundioError> {
    let (followed, dropped) = {
        // Held while reading and writing the setting, so two Windows cannot
        // save their choices in another order than they were followed.
        let mut inner = state.inner.lock().unwrap();
        let stored = choice_from_setting(store.get_setting(BETA_CHOICE_KEY)?.as_deref());
        let known = inner.beta_choice.or(stored);
        let followed = adopt_choice(known, choice, toggled.unwrap_or(false));
        if let Some(on) = followed.filter(|_| followed != stored) {
            store.set_setting(BETA_CHOICE_KEY, if on { "on" } else { "off" })?;
        }
        inner.beta_choice = followed;
        let beta = beta_channel(inner.beta_choice, &app.package_info().version.to_string());
        state.beta.store(beta, Ordering::Relaxed);
        let drop = !beta && inner.pending.as_ref().is_some_and(|u| inner.is_beta_update(u));
        if drop {
            inner.pending = None;
        }
        (followed, drop)
    };
    if dropped {
        let _ = app.emit(STATE_CHANGED_EVENT, ());
    }
    Ok(followed)
}

/// Returns the published release notes, newest first — one page, with betas
/// marked. `refresh` bypasses the hourly cache (the Settings "Check for
/// updates" button). Which of these entries the user actually sees is decided
/// frontend-side by `selectReleaseNotes`. See ADR-0036.
#[tauri::command]
pub async fn updater_release_notes(
    app: AppHandle,
    refresh: Option<bool>,
) -> Result<ReleaseNotesPage, AbundioError> {
    let page = releases_cached(&app, refresh.unwrap_or(false)).await?;
    // The one unavoidable copy: a command result has to be owned to serialize.
    // Everything upstream of here shares the `Arc`.
    Ok((*page).clone())
}

/// Marks the running version's notes as seen, so the What's new card does not
/// return on the next launch. Called when the card is dismissed.
#[tauri::command]
pub async fn updater_mark_version_seen(
    app: AppHandle,
    store: State<'_, WorkspaceStore>,
) -> Result<(), AbundioError> {
    let running = app.package_info().version.to_string();
    store.set_setting(LAST_SEEN_VERSION_KEY, &running)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_check_defaults_off() {
        // Off until the frontend explicitly enables it on rehydrate, so an
        // opted-out user never races a check before their setting arrives.
        let state = UpdaterState::new();
        assert!(!state.auto_check.load(Ordering::Relaxed));
        state.auto_check.store(true, Ordering::Relaxed);
        assert!(state.auto_check.load(Ordering::Relaxed));
    }

    #[test]
    fn fresh_state_has_no_pending_or_staged() {
        let state = UpdaterState::new();
        let inner = state.inner.lock().unwrap();
        assert!(inner.pending.is_none());
        assert!(inner.staged.is_none());
        assert!(!inner.downloading);
    }

    /// A real `Update` can't be constructed outside the plugin, so this only
    /// covers the empty state. `settle_check` carries the logic that decides
    /// what is held, and is tested below with a stand-in value.
    #[test]
    fn status_of_fresh_state_is_none() {
        let state = UpdaterState::new();
        let inner = state.inner.lock().unwrap();
        assert!(inner.staged.is_none() && inner.pending.is_none());
    }

    #[test]
    fn settle_stores_a_found_release_when_nothing_is_staged() {
        let mut pending = None;
        let settled = settle_check(&mut pending, None, Some(("u", "2.1.3")), None);
        assert_eq!(settled, Settled { stored: true, changed: true });
        assert_eq!(pending, Some("u"));
    }

    #[test]
    fn settle_holds_a_newer_release_beside_an_older_staged_one() {
        let mut pending = None;
        let settled = settle_check(&mut pending, None, Some(("new", "2.1.4")), Some("2.1.3"));
        assert_eq!(settled, Settled { stored: true, changed: true });
        assert_eq!(pending, Some("new"));
    }

    #[test]
    fn settle_replaces_an_older_available_release() {
        let mut pending = Some("old");
        let settled = settle_check(&mut pending, Some("2.1.3"), Some(("new", "2.1.4")), None);
        assert!(settled.stored);
        assert_eq!(pending, Some("new"));
    }

    /// Rule 9: a release that is already downloaded is never offered again.
    #[test]
    fn settle_drops_a_release_no_newer_than_the_staged_one() {
        let mut pending = Some("held");
        let settled = settle_check(&mut pending, Some("2.1.4"), Some(("same", "2.1.3")), Some("2.1.3"));
        assert_eq!(settled, Settled { stored: false, changed: true });
        assert_eq!(pending, None);

        let mut pending: Option<&str> = None;
        let settled = settle_check(&mut pending, None, Some(("older", "2.1.2")), Some("2.1.3"));
        assert_eq!(settled, Settled { stored: false, changed: false });
        assert_eq!(pending, None);
    }

    /// Rule 8: nothing newer (up to date, or the release was pulled) clears
    /// what is available. `staged` is not an argument, so it cannot be touched.
    #[test]
    fn settle_clears_the_available_release_when_nothing_is_found() {
        let mut pending = Some("pulled");
        let settled = settle_check::<&str>(&mut pending, Some("2.1.4"), None, Some("2.1.3"));
        assert_eq!(settled, Settled { stored: false, changed: true });
        assert_eq!(pending, None);
    }

    /// Re-finding the held release (most background checks while one is on
    /// offer) must not fire `updater-state-changed`.
    #[test]
    fn settle_reports_no_change_when_the_held_release_is_found_again() {
        let mut pending = Some("first");
        let settled = settle_check(&mut pending, Some("2.1.4"), Some(("again", "2.1.4")), None);
        assert_eq!(settled, Settled { stored: true, changed: false });
    }

    #[test]
    fn settle_reports_no_change_when_nothing_was_held_or_found() {
        let mut pending: Option<&str> = None;
        let settled = settle_check(&mut pending, None, None, None);
        assert_eq!(settled, Settled { stored: false, changed: false });
    }

    #[test]
    fn check_is_blocked_while_downloading() {
        let state = UpdaterState::new();
        let mut inner = state.inner.lock().unwrap();
        inner.downloading = true;
        assert!(check_blocked(&inner));
    }

    #[test]
    fn check_is_not_blocked_on_fresh_state() {
        let state = UpdaterState::new();
        let inner = state.inner.lock().unwrap();
        assert!(!check_blocked(&inner));
    }

    /// The in-flight flag is what lets `updater_download` tell "already
    /// downloading" apart from "nothing to download" — both leave `pending`
    /// empty, so the flag is the only distinguishing signal.
    #[test]
    fn downloading_flag_is_independent_of_pending() {
        let state = UpdaterState::new();
        {
            let mut inner = state.inner.lock().unwrap();
            inner.downloading = true;
        }
        let inner = state.inner.lock().unwrap();
        assert!(inner.downloading);
        assert!(inner.pending.is_none());
    }

    /// The guard is what makes the flag safe against a panic or a dropped
    /// (cancelled) command future — the paths that skip the normal reset.
    #[test]
    fn download_guard_clears_the_flag_on_drop() {
        let state = UpdaterState::new();
        state.inner.lock().unwrap().downloading = true;
        {
            let _guard = DownloadGuard(&state.inner);
        }
        assert!(!state.inner.lock().unwrap().downloading);
    }

    #[test]
    fn download_guard_clears_the_flag_while_unwinding() {
        let state = UpdaterState::new();
        state.inner.lock().unwrap().downloading = true;
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = DownloadGuard(&state.inner);
            panic!("download blew up");
        }));
        assert!(unwound.is_err());
        assert!(!state.inner.lock().unwrap().downloading);
    }

    /// `apply_staged_update_on_quit` is called from all three quit routes, so
    /// it must be safe to call with nothing staged and safe to call twice.
    #[test]
    fn taking_staged_twice_is_a_no_op() {
        let state = UpdaterState::new();
        assert!(state.inner.lock().unwrap().staged.take().is_none());
        assert!(state.inner.lock().unwrap().staged.take().is_none());
    }

    // ── Release notes (ADR-0036) ──

    #[test]
    fn parses_three_part_versions() {
        let normal = |major, minor, patch| AppVersion {
            major,
            minor,
            patch,
            stage: Stage::Normal,
        };
        assert_eq!(parse_version("1.2.3"), Some(normal(1, 2, 3)));
        assert_eq!(parse_version("0.0.0"), Some(normal(0, 0, 0)));
        assert_eq!(parse_version("10.20.30"), Some(normal(10, 20, 30)));
    }

    #[test]
    fn parses_beta_versions() {
        assert_eq!(parse_version("1.2.3-beta.4").unwrap().stage, Stage::Beta(4));
        assert!(is_beta("1.2.3-beta.10"));
        assert!(!is_beta("1.2.3"));
        assert!(!is_beta("nightly"));
    }

    /// `scripts/release.sh` tags nothing else, so anything else is not a
    /// release this app can be running.
    #[test]
    fn rejects_every_other_version() {
        for bad in [
            "1.2", "1.2.3.4", "v1.2.3", "1.2.3-beta", "", "abc", "1.2.x", "-1.2.3",
            "1.2.3-beta.", "1.2.3-beta.0", "1.2.3-beta.01", "1.2.3-beta.+1", "1.2.3-beta.x",
            "1.2.3-beta.1.2", "1.2.3-beta1", "1.2.3-alpha.1", "1.2.3-rc.1", "1.2-beta.1",
        ] {
            assert_eq!(parse_version(bad), None, "{bad} should not parse");
        }
        assert!(parse_version("1.2.3").is_some());
    }

    #[test]
    fn orders_betas_before_their_normal_release() {
        assert!(is_newer("2.3.0-beta.2", "2.3.0-beta.1"));
        assert!(is_newer("2.3.0-beta.10", "2.3.0-beta.9"));
        assert!(is_newer("2.3.0", "2.3.0-beta.10"));
        assert!(!is_newer("2.3.0-beta.1", "2.3.0"));
        assert!(is_newer("2.3.0-beta.1", "2.2.9"));
        assert!(is_newer("2.3.1-beta.1", "2.3.0"));
        assert!(!is_newer("2.3.0-beta.1", "2.3.0-beta.1"));
    }

    /// A new Window's empty or stale storage must not undo the user's choice.
    #[test]
    fn only_the_switch_changes_a_known_choice() {
        assert_eq!(adopt_choice(None, Some(true), false), Some(true));
        assert_eq!(adopt_choice(Some(true), None, false), Some(true));
        assert_eq!(adopt_choice(Some(true), Some(false), false), Some(true));
        assert_eq!(adopt_choice(Some(true), Some(false), true), Some(false));
    }

    #[test]
    fn reads_the_stored_choice() {
        assert_eq!(choice_from_setting(Some("on")), Some(true));
        assert_eq!(choice_from_setting(Some("off")), Some(false));
        assert_eq!(choice_from_setting(None), None);
        assert_eq!(choice_from_setting(Some("?")), None);
    }

    /// A plain version that only GitHub's mark makes a Beta counts too.
    #[test]
    fn a_marked_plain_version_is_offered_as_a_beta() {
        let releases = parsed(
            r#"[{"tag_name":"v0.4.1","prerelease":true},{"tag_name":"v0.4.0"}]"#,
        );
        assert!(offers_beta("0.4.1", &releases));
        assert!(!offers_beta("0.4.0", &releases));
        assert!(offers_beta("0.5.0-beta.1", &[]));
    }

    #[test]
    fn the_beta_channel_is_the_choice_or_a_running_beta() {
        assert!(!beta_channel(None, "2.3.0"));
        assert!(beta_channel(None, "2.3.0-beta.1"));
        assert!(!beta_channel(Some(false), "2.3.0-beta.1"));
        assert!(beta_channel(Some(true), "2.3.0"));
    }

    #[test]
    fn compares_versions_numerically_not_lexically() {
        // The case a string compare gets wrong.
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("0.9.0", "0.10.0"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(!is_newer("1.2.3", "1.2.3"));
    }

    /// A version we cannot read must never look newer — it would fire a What's
    /// new card for a version whose notes we could not identify anyway.
    #[test]
    fn unparseable_versions_are_never_newer() {
        assert!(!is_newer("nightly", "0.1.0"));
        assert!(!is_newer("0.1.0", "nightly"));
    }

    /// Shorthand: the filtered list from a JSON page.
    fn parsed(json: &str) -> Vec<ReleaseNote> {
        parse_releases(json).unwrap().releases
    }

    #[test]
    fn parses_releases_newest_first_and_strips_the_v() {
        let json = r#"[
            {"tag_name":"v0.4.0","body":"newer","published_at":"2026-02-01T00:00:00Z","html_url":"https://example.test/4"},
            {"tag_name":"v0.3.0","body":"older","published_at":"2026-01-01T00:00:00Z","html_url":"https://example.test/3"}
        ]"#;
        let releases = parsed(json);
        assert_eq!(releases.len(), 2);
        assert_eq!(releases[0].version, "0.4.0");
        assert_eq!(releases[0].body, "newer");
        assert_eq!(releases[0].url, "https://example.test/4");
        assert_eq!(releases[1].version, "0.3.0");
    }

    #[test]
    fn drops_drafts_and_marks_betas() {
        let json = r#"[
            {"tag_name":"v0.5.0-beta.1","body":"beta","prerelease":true},
            {"tag_name":"v0.5.0-beta.2","body":"mark forgotten"},
            {"tag_name":"v0.4.1","body":"held back","prerelease":true},
            {"tag_name":"v0.4.0","body":"draft","draft":true},
            {"tag_name":"v0.3.0","body":"real"}
        ]"#;
        let releases: Vec<(String, bool)> =
            parsed(json).into_iter().map(|r| (r.version, r.beta)).collect();
        assert_eq!(
            releases,
            [
                ("0.5.0-beta.1".to_string(), true),
                ("0.5.0-beta.2".to_string(), true),
                ("0.4.1".to_string(), true),
                ("0.3.0".to_string(), false),
            ]
        );
    }

    #[test]
    fn skips_tags_that_are_not_versions() {
        let json = r#"[
            {"tag_name":"nightly","body":"x"},
            {"tag_name":"v1.0.0-rc1","body":"y","prerelease":true},
            {"tag_name":"v1.0.0","body":"z"}
        ]"#;
        let releases = parsed(json);
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].version, "1.0.0");
    }

    // ── Beta channel (ADR-0092) ──

    /// By version, not by place in the list: a patch of the previous release
    /// can be published after a Beta of the next.
    #[test]
    fn the_beta_target_is_the_highest_published_version() {
        let releases = parsed(
            r#"[
            {"tag_name":"v2.4.0","draft":true},
            {"tag_name":"v2.2.1"},
            {"tag_name":"v2.3.0-beta.2","prerelease":true},
            {"tag_name":"v2.3.0-beta.1","prerelease":true},
            {"tag_name":"v2.2.0"}
        ]"#,
        );
        assert_eq!(beta_target(&releases, "2.2.0"), Some("2.3.0-beta.2"));
        assert_eq!(beta_target(&releases, "2.3.0-beta.1"), Some("2.3.0-beta.2"));
        assert_eq!(beta_target(&releases, "2.3.0-beta.2"), None);
        assert_eq!(beta_target(&releases, "2.3.0"), None);
        assert_eq!(beta_target(&[], "2.2.0"), None);
    }

    #[test]
    fn a_normal_release_overtakes_its_betas() {
        let releases = parsed(
            r#"[{"tag_name":"v2.3.0"},{"tag_name":"v2.3.0-beta.2","prerelease":true}]"#,
        );
        assert_eq!(beta_target(&releases, "2.3.0-beta.2"), Some("2.3.0"));
    }

    #[test]
    fn reads_the_manifest_of_the_release_itself() {
        assert_eq!(
            manifest_url("2.3.0-beta.1"),
            "https://github.com/emullernl/abundio/releases/download/v2.3.0-beta.1/latest.json"
        );
    }

    /// The fallback address cannot see Betas, so only something newer may
    /// replace the one on offer.
    #[test]
    fn a_fallback_check_keeps_the_beta_on_offer() {
        let held = Some("2.3.0-beta.1");
        assert!(keeps_held(false, held, None));
        assert!(keeps_held(false, held, Some("2.2.1")));
        assert!(!keeps_held(false, held, Some("2.3.0")));
        assert!(!keeps_held(false, None, None));
        // A complete check decides, as before.
        assert!(!keeps_held(true, held, None));
    }

    /// A release with no body is still a release — it is kept so the anchoring
    /// rule can find the running version, and the frontend words the empty case.
    #[test]
    fn keeps_releases_with_an_empty_body() {
        let releases = parsed(r#"[{"tag_name":"v1.0.0"}]"#);
        assert_eq!(releases.len(), 1);
        assert_eq!(releases[0].body, "");
        assert_eq!(releases[0].published_at, None);
        assert_eq!(
            releases[0].url,
            "https://github.com/emullernl/abundio/releases/tag/v1.0.0"
        );
    }

    /// Unknown fields must not break the parse — GitHub adds them over time.
    #[test]
    fn ignores_unknown_fields() {
        let json = r#"[{"tag_name":"v1.0.0","body":"b","reactions":{"+1":3},"assets":[]}]"#;
        assert_eq!(parsed(json).len(), 1);
    }

    #[test]
    fn malformed_json_is_an_error_not_an_empty_list() {
        assert!(parse_releases("not json").is_err());
        assert!(parse_releases("{}").is_err());
    }

    // ── has_more: the discriminator the frontend anchors on ──

    /// Counted before filtering. A short page means GitHub had nothing more, so
    /// a running version missing from it was never published — as opposed to
    /// having fallen off a full page.
    #[test]
    fn a_short_page_reports_no_more() {
        let json = r#"[{"tag_name":"v1.0.0","body":"a"},{"tag_name":"v0.9.0","body":"b"}]"#;
        assert!(!parse_releases(json).unwrap().has_more);
    }

    #[test]
    fn a_full_page_reports_more() {
        let items: Vec<String> = (0..RELEASES_PAGE_SIZE)
            .map(|i| format!(r#"{{"tag_name":"v1.0.{i}","body":"x"}}"#))
            .collect();
        let json = format!("[{}]", items.join(","));
        let page = parse_releases(&json).unwrap();
        assert!(page.has_more);
        assert_eq!(page.releases.len(), RELEASES_PAGE_SIZE);
    }

    /// The case that makes counting-before-filtering load-bearing: a full page
    /// that filters down to almost nothing still means more exist.
    #[test]
    fn a_full_page_of_unreadable_tags_still_reports_more() {
        let items: Vec<String> = (0..RELEASES_PAGE_SIZE)
            .map(|i| format!(r#"{{"tag_name":"nightly-{i}","body":"x"}}"#))
            .collect();
        let json = format!("[{}]", items.join(","));
        let page = parse_releases(&json).unwrap();
        assert!(page.has_more);
        assert!(page.releases.is_empty());
    }

    #[test]
    fn an_empty_page_reports_no_more() {
        let page = parse_releases("[]").unwrap();
        assert!(!page.has_more);
        assert!(page.releases.is_empty());
    }

    // ── Negative cache back-off ──

    /// An ordinary failure (offline, 500) gets the short default.
    #[test]
    fn ordinary_failures_back_off_briefly() {
        let err = AbundioError::InvalidOperation("could not reach GitHub".into());
        assert_eq!(error_backoff(&err), NOTES_ERROR_TTL);
    }

    /// A rate-limited failure backs off for as long as GitHub asked.
    #[test]
    fn rate_limited_failures_back_off_for_as_long_as_asked() {
        let err = AbundioError::RateLimited {
            message: "GitHub returned 403".into(),
            wait: Duration::from_secs(900),
        };
        assert_eq!(error_backoff(&err), Duration::from_secs(900));
    }

    fn headers(pairs: &[(&str, &str)]) -> reqwest::header::HeaderMap {
        let mut map = reqwest::header::HeaderMap::new();
        for (k, v) in pairs {
            map.insert(
                reqwest::header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                v.parse().unwrap(),
            );
        }
        map
    }

    /// A 403 is not automatically a rate limit — `remaining: 0` is the signal.
    #[test]
    fn no_backoff_when_requests_remain() {
        assert_eq!(
            rate_limit_backoff(&headers(&[("x-ratelimit-remaining", "57")])),
            None
        );
        assert_eq!(rate_limit_backoff(&headers(&[])), None);
    }

    #[test]
    fn backs_off_until_the_reset_time() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let reset = (now + 600).to_string();
        let wait = rate_limit_backoff(&headers(&[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", &reset),
        ]))
        .unwrap();
        assert!(wait > Duration::from_secs(540) && wait <= Duration::from_secs(600));
    }

    /// Rate-limited with no reset header: fall back rather than hammering.
    #[test]
    fn backs_off_by_default_when_no_reset_is_given() {
        assert_eq!(
            rate_limit_backoff(&headers(&[("x-ratelimit-remaining", "0")])),
            Some(RATE_LIMIT_FALLBACK_BACKOFF)
        );
    }

    /// A reset in the past (clock skew) must still back off a little, and an
    /// absurd one must not wedge the feature shut.
    #[test]
    fn clamps_a_nonsensical_reset_time() {
        let past = rate_limit_backoff(&headers(&[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1"),
        ]))
        .unwrap();
        assert_eq!(past, NOTES_ERROR_TTL);

        let absurd = rate_limit_backoff(&headers(&[
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "99999999999"),
        ]))
        .unwrap();
        assert_eq!(absurd, MAX_RATE_LIMIT_BACKOFF);
    }

    #[test]
    fn ignores_unparseable_rate_limit_headers() {
        assert_eq!(
            rate_limit_backoff(&headers(&[("x-ratelimit-remaining", "lots")])),
            None
        );
    }

    /// Regression test for a panic, not a failure: reqwest is built with
    /// `rustls-no-provider`, and without an installed provider `build()` panics
    /// with "No provider set" — which took down the tokio worker and left the
    /// Settings page on "Loading…" forever, since the command never replied.
    #[test]
    fn builds_an_https_client_without_panicking() {
        assert!(build_client().is_ok());
    }

    /// The provider install must tolerate being called repeatedly, and must
    /// tolerate another component (tauri-plugin-updater) having got there first.
    #[test]
    fn installing_the_crypto_provider_is_idempotent() {
        ensure_crypto_provider();
        ensure_crypto_provider();
        assert!(build_client().is_ok());
    }

    /// Hits the real GitHub API. Ignored by default so the suite stays offline
    /// and off the 60-per-hour rate limit; run it deliberately with
    /// `cargo test -- --ignored live_github`. It is the test that would have
    /// caught the missing crypto provider, which no fixture-based test could:
    /// the panic was in building the client, not in anything we parse.
    #[tokio::test]
    #[ignore = "hits the network"]
    async fn live_github_release_notes_fetch() {
        let page = fetch_releases_as("Abundio/test").await.unwrap();
        assert!(!page.releases.is_empty(), "expected published releases");
        for r in &page.releases {
            assert!(parse_version(&r.version).is_some(), "bad version {}", r.version);
            assert!(r.url.starts_with("https://github.com/"), "bad url {}", r.url);
        }
    }

    // ── What's new gate ──

    /// A fresh install never upgraded from anything, so it gets no card — the
    /// caller seeds the flag instead.
    #[test]
    fn fresh_install_shows_no_whats_new() {
        assert!(!should_show_whats_new("0.4.0", None));
    }

    #[test]
    fn upgrade_shows_whats_new() {
        assert!(should_show_whats_new("0.4.0", Some("0.3.0")));
        assert!(should_show_whats_new("0.10.0", Some("0.9.0")));
    }

    #[test]
    fn same_version_shows_nothing() {
        assert!(!should_show_whats_new("0.4.0", Some("0.4.0")));
    }

    #[test]
    fn betas_count_as_upgrades() {
        assert!(should_show_whats_new("2.3.0-beta.1", Some("2.2.0")));
        assert!(should_show_whats_new("2.3.0-beta.2", Some("2.3.0-beta.1")));
        assert!(should_show_whats_new("2.3.0", Some("2.3.0-beta.2")));
    }

    /// Going back down must stay quiet — and must not rewrite the flag, or
    /// returning to the newer version would show its card a second time.
    #[test]
    fn downgrade_shows_nothing() {
        assert!(!should_show_whats_new("0.3.0", Some("0.4.0")));
    }
}
