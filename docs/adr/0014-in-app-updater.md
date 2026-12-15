# In-app updater via Tauri updater + GitHub Releases, applied on quit

Abundio shipped releases to GitHub but had no update mechanism, so users had to notice and reinstall by hand. We add `tauri-plugin-updater` pointed at `https://github.com/emullernl/abundio/releases/latest/download/latest.json`, with artifacts signed by a dedicated Tauri updater key (separate from Apple notarization, which we defer — unsigned macOS auto-updates may hit Gatekeeper friction, a known limitation).

Because Abundio is a terminal multiplexer where a relaunch kills every live **PTY** and mid-turn **Agent** across all **Windows**, updates **download eagerly but install on the next natural quit** by default: the frontend calls `updater_download` on accept, and `updater::apply_staged_update_on_quit` runs `Update::install` from **every quit route** (see the **Quit route** entry in `GLOSSARY.md`): the custom `quit-app` menu item, `RunEvent::ExitRequested` (raised when the last window is destroyed), and `RunEvent::Exit` — the last of which is the only one Dock-icon Quit and OS shutdown raise, because `[NSApp terminate:]` destroys no windows and so never triggers `ExitRequested`. Covering only the first two — as this ADR originally specified — silently discarded the staged bundle on a Dock quit. On macOS/Linux-AppImage the bundle swaps in place; on Windows the passive NSIS installer runs as the app exits. The only path that interrupts running work is an explicit, generically-warned "Install & Restart now" (`updater_install_now` → `AppHandle::restart`).

The version **check runs in Rust** (`updater.rs`) — a background loop that honours the frontend "Automatically check for updates" flag — and emits `update-available` to the **focused Window** only (via `emit_to_focused`), so N open Windows don't each prompt. Everything goes through app-defined `#[tauri::command]`s rather than the JS updater plugin, so no extra capability permissions were needed.

Releases stay **draft** in CI (`build.yml` keeps `releaseDraft: true`); clicking *Publish* on GitHub is the deliberate act that ships the update to all installs, since `releases/latest` only resolves to a published, non-prerelease release.

## Considered and rejected

- **Auto-relaunch on install** — destroys the app's core value (live terminals/agents) without consent.
- **Auto-publish on tag** — removes the human gate; a bad build would reach everyone the moment CI finishes.
- **Per-Window JS-plugin checks** — duplicate prompts across Windows and unnecessary capability surface.
- **Notify-only (open download page)** — simpler, no signing key, but no in-app install; rejected in favour of the full updater.

## Consequences

- The Tauri updater **private key must be backed up off-machine**: losing it means existing installs reject all future updates (no recovery short of a manual-reinstall migration).
- The install at quit runs **on the main thread inside `applicationWillTerminate`** on the Dock-quit route, where AppKit is waiting on us. `install_inner` extracts the whole `.app` tarball, then `remove_dir_all`s the live bundle before renaming the new one in — a non-atomic window in which a watchdog kill would leave no app installed — and its `PermissionDenied` fallback blocks on an AppleScript admin prompt dispatched to a main thread that is already winding down. Both hazards pre-date this and also apply to the `quit-app` route; accepted deliberately rather than reimplementing the swap in a detached helper process, which remains the correct long-term shape.
- `bundle.createUpdaterArtifacts` is enabled, so a local `pnpm tauri build` without `TAURI_SIGNING_PRIVATE_KEY` set will fail to sign — bundle builds are a CI/release concern.
- "Honours the Automatically check for updates flag" is true of the **background loop only**. Opening the Settings **Updates section** runs a check whatever the flag says (issue #200): the page already contacts GitHub for release notes regardless, and without the check it could list a release in its notes while never offering it. That check is throttled to once per 5 minutes per Window, emits no `update-available`, and `updater_check` refuses it while a download is in flight. Not a bug.

## Addendum: the Update is the newest release, and a downloaded one is kept until a newer one is downloaded

The **Update** is the newest published release, not the first one found. A still-newer release that comes out while the app is running replaces the held *available* release. The one exception is a download in progress, which is left to finish.

A **staged** (downloaded) release is not dropped when a newer one becomes *available*. It keeps its place, and still installs on quit, until the newer one finishes downloading and replaces it. So the updater can hold an older *staged* release and a newer *available* one at the same time, and `updater_status` reports both. Settings and the prompt card both show this: the newer release is offered for download, with a line saying the older one installs on quit.

Rejected alternatives:

- **Drop the staged release once a newer one is found.** A user who quits before downloading the newer one would get no update at all, although they had already accepted one.
- **Download the newer release automatically.** The user agreed to install a particular version. Downloading another one without asking goes further than that.

Other rules that follow from this:

- A check that finds nothing newer than the running app (for example, a pulled release) drops a held *available* release. It never touches a *staged* one, and a failed check changes nothing.
- A check result that is no newer than the staged release is never held as *available*.
- Opening the Updates section checks even when an Update is held, still at most once every 5 minutes. An open Settings window re-reads the state whenever Rust's held state changes.

## Addendum: pre-releases reach users on the Beta channel

`releases/latest` is no longer the only address checked. A user on the **Beta channel** is offered the newest published release including pre-releases. See ADR-0092. For everyone else this ADR holds unchanged.
