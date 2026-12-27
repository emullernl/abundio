pub mod agent_control;
mod user_guide;
mod worktree_quit;
mod refresh_quit;
pub mod hosts;
pub mod host_setup_commands;
mod joined_commands;
pub mod server_binary;
pub mod remote_windows;
pub use abundio_core::agent_names;
pub use abundio_core::agent_skills;
pub mod host_commands;
pub use abundio_core::agent_hooks;
pub use abundio_core::container;
pub mod app_badge;
pub use abundio_core::app_paths;
pub use abundio_core::askpass;
pub use abundio_core::agent_registry;
pub mod app_metrics;
pub mod clipboard_image;
pub mod clipboard_thread;
pub mod commands;
pub use abundio_core::config;
pub mod db_startup;
pub mod dev_environments;
pub use abundio_core::env_crypto;
pub use abundio_core::env_vars;
pub use abundio_core::error;
pub use abundio_core::change_hub;
pub use abundio_core::event_sink;
pub use abundio_core::screen;
pub use abundio_core::status_machine;
pub use abundio_core::layout_ops;
pub use abundio_core::layout_store;
pub use abundio_core::pdf_position;
pub use abundio_core::control_host;
pub use abundio_core::control_local;
pub use abundio_core::control_protocol;
pub use abundio_core::git_core;
pub use abundio_core::db_open;
pub use abundio_core::env_vars_commands;
pub mod tauri_sink;
pub use abundio_core::status_store;
pub use abundio_core::program_status;
pub use abundio_core::progress_status;
pub use abundio_core::title_status;
pub use abundio_core::events;
pub use abundio_core::file_explorer;
pub use abundio_core::file_watcher;
pub mod file_windows;
pub use abundio_core::gh_commands;
pub use abundio_core::git_commands;
pub use abundio_core::git_libgit2;
pub use abundio_core::git_scheduler;
pub use abundio_core::hook_apply;
pub use abundio_core::host_api;
pub use abundio_core::host_router;
pub use abundio_core::hook_route;
pub use abundio_core::hook_server;
pub use abundio_core::migrations;
pub use abundio_core::orchestrator;
pub use abundio_core::owner_map;
pub mod pr_poller;
pub use abundio_core::process_monitor;
pub use abundio_core::profile_store;
pub use abundio_core::pasted_images;
pub mod env_export;
pub mod pasted_image_handoff;
pub use abundio_core::prompt_actions;
pub mod prompt_attachments;
pub use abundio_core::joined_profiles;
pub use abundio_core::pty_manager;
pub use abundio_core::search;
pub mod updater;
pub mod window_management;
pub mod window_persistence;
pub mod window_placement;
pub mod window_frame;
pub mod system_appearance;
pub mod window_background;
pub mod control_forward;
pub mod desktop;
pub mod window_raise;
pub use abundio_core::workspace_holders;
pub use abundio_core::control_state;
pub use abundio_core::workspace_store;
pub use abundio_core::workspace_folders;
pub use abundio_core::worktree_commands;
pub use abundio_core::worktree_watcher;
pub use abundio_core::worktree_removals;
pub use abundio_core::shell_env;
pub use abundio_core::shell_integration;
pub mod unsaved_edits;

use tauri::menu::{AboutMetadata, CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Manager, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use profile_store::ProfileStore;
use pty_manager::PtyManager;
use workspace_store::WorkspaceStore;

/// Fingerprint of everything `build_menu` reads, so a rebuild can be skipped
/// when the menu would come out identical.
///
/// Rebuilding is not free. `AppHandle::set_menu` is genuinely app-wide only on
/// macOS (one NSMenu, swapped invisibly). On Windows and Linux it first
/// *removes* the native menu bar from every window and then adds a new one —
/// two changes to the window's non-client area, so the client area grows and
/// shrinks again. The webview relayouts both times, our `ResizeObserver`
/// refits the terminal, and the row change is pushed to the PTY, which makes a
/// full-screen TUI redraw. The user sees the menu bar and the status bar blink
/// and the whole window jump.
///
/// That would be tolerable if it happened rarely, but `WindowEvent::Focused`
/// fires often on Windows: the WebView2 surface is a child HWND, so focus
/// bounces between it and the parent window during ordinary use, and every
/// bounce used to trigger an unconditional rebuild.
#[derive(Default)]
pub struct MenuSignature(pub std::sync::Mutex<Option<String>>);

impl MenuSignature {
    fn matches(&self, candidate: &str) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(candidate)
    }

    fn store(&self, signature: String) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(signature);
    }
}

/// Everything the menu is rendered from, read once per rebuild.
///
/// Both the signature and `build_menu` need the profile list and the
/// ownership map. Reading them twice would let the two disagree — most
/// damagingly when `ProfileStore::list()` succeeds for the signature and then
/// fails inside `build_menu` (both swallow the error and fall back to an empty
/// list). That would put an empty menu on screen and cache it under the
/// full-profile signature, so every later rebuild would match and return early
/// and the profile submenus would stay empty for the rest of the session.
/// One read, passed to both, makes that unrepresentable.
pub struct MenuInputs {
    profiles: Vec<profile_store::Profile>,
    ownership: std::collections::HashMap<String, String>,
    /// The Settings… item's accelerator; `None` when the user Unbound it.
    settings_accelerator: Option<String>,
}

/// The accelerator on the menu's Settings… item. It follows the frontend's
/// **Open settings** Shortcut (see `set_settings_accelerator`), so a rebind
/// frees Cmd+, and the menu shows the chord that actually works.
pub struct SettingsAccelerator(pub std::sync::Mutex<Option<String>>);

/// Spelled exactly as the frontend spells the default Open settings chord
/// (`toTauriAccelerator`), so its first push on launch matches and does not
/// rebuild the menu — `set_menu` visibly resizes every window on
/// Windows/Linux.
#[cfg(target_os = "macos")]
pub const DEFAULT_SETTINGS_ACCELERATOR: &str = "Cmd+Comma";
#[cfg(not(target_os = "macos"))]
pub const DEFAULT_SETTINGS_ACCELERATOR: &str = "Ctrl+Comma";

impl Default for SettingsAccelerator {
    fn default() -> Self {
        Self(std::sync::Mutex::new(Some(DEFAULT_SETTINGS_ACCELERATOR.to_string())))
    }
}

impl SettingsAccelerator {
    pub fn get(&self) -> Option<String> {
        self.0.lock().map(|g| g.clone()).unwrap_or_else(|e| e.into_inner().clone())
    }

    /// Stores the value; true when it changed.
    pub fn set(&self, value: Option<String>) -> bool {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if *guard == value {
            return false;
        }
        *guard = value;
        true
    }
}

/// Whether a string from the frontend is a well-formed accelerator we are
/// willing to hand to the menu: modifiers from a fixed list, then one key
/// spelled as a name (`Comma`, `ArrowUp`, `F5`, `K`), never punctuation. An
/// invalid accelerator would make `build_menu` fail and leave the menu stale,
/// so it is refused at the IPC boundary instead.
pub fn is_valid_accelerator(accel: &str) -> bool {
    if accel.is_empty() || accel.len() > 64 {
        return false;
    }
    let parts: Vec<&str> = accel.split('+').collect();
    let (key, modifiers) = match parts.split_last() {
        Some(split) => split,
        None => return false,
    };
    // A function key may stand alone (the recorder allows bare F1–F24); any
    // other key needs a modifier.
    let is_function_key = key.len() >= 2
        && key.starts_with('F')
        && key[1..].parse::<u8>().map(|n| (1..=24).contains(&n)).unwrap_or(false);
    if modifiers.is_empty() && !is_function_key {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    for m in modifiers {
        if !matches!(*m, "Cmd" | "Ctrl" | "Alt" | "Shift" | "Super" | "CmdOrCtrl") || !seen.insert(*m) {
            return false;
        }
    }
    !key.is_empty() && key.len() <= 16 && key.chars().all(|c| c.is_ascii_alphanumeric())
}

pub fn menu_inputs(app: &AppHandle<Wry>) -> MenuInputs {
    MenuInputs {
        profiles: app
            .try_state::<ProfileStore>()
            .and_then(|s| s.list().ok())
            .unwrap_or_default(),
        ownership: app
            .try_state::<profile_store::ActiveProfileState>()
            .map(|s| s.snapshot())
            .unwrap_or_default(),
        settings_accelerator: app
            .try_state::<SettingsAccelerator>()
            .map(|s| s.get())
            .unwrap_or_else(|| Some(DEFAULT_SETTINGS_ACCELERATOR.to_string())),
    }
}

/// The Window currently showing `profile_id`, if any.
///
/// `ActiveProfileState::set_for_window` inserts without an exclusivity check
/// (unlike `try_claim`), so two Windows can transiently map to one profile. A
/// plain `find_map` over the `HashMap` would then pick an arbitrary one, and
/// `HashMap` iteration order is unspecified and shifts as the map is mutated —
/// an insert that triggers a resize reorders everything — so two reads taken
/// across an ownership change can legitimately disagree. (Cloning is not the
/// hazard: `snapshot()` clones the `RandomState` with the table, so a clone
/// iterates in its source's order.) A disagreement flaps the signature against
/// the label `build_menu` actually renders: spurious rebuilds (the very
/// flicker this cache exists to stop) or, worse, a match that leaves the wrong
/// "(this window)" / "(open elsewhere)" suffix on screen. Lowest label wins,
/// so the choice is stable.
fn owner_of<'a>(
    ownership: &'a std::collections::HashMap<String, String>,
    profile_id: &str,
) -> Option<&'a str> {
    ownership
        .iter()
        .filter(|(_, pid)| pid.as_str() == profile_id)
        .map(|(label, _)| label.as_str())
        .min()
}

/// Serialises every input `build_menu` renders from: the focused window's
/// label and the profile it is showing (together they decide the "Switch
/// Profile" checkmark and the "(this window)" vs "(open elsewhere)" suffix),
/// the profile list in order, and which window owns each profile. Two calls
/// that produce the same string produce the same menu, so the second one can
/// be skipped. See [`MenuSignature`].
pub fn format_menu_signature(focused_window_label: Option<&str>, inputs: &MenuInputs) -> String {
    let mut out = String::with_capacity(64 + inputs.profiles.len() * 64);
    push_field(&mut out, focused_window_label.unwrap_or(""));
    // The checkmark comes from the focused window's own entry, which is what
    // `build_menu` reads. It is NOT recoverable from the per-profile owner
    // below: `owner_of` reports the lowest label owning a profile, so when two
    // windows transiently map to one profile, that window releasing it leaves
    // every other field unchanged while the checkmark disappears.
    push_field(
        &mut out,
        focused_window_label
            .and_then(|l| inputs.ownership.get(l))
            .map(String::as_str)
            .unwrap_or(""),
    );
    // `-` for no accelerator can never collide with a real one, which always
    // ends in an alphanumeric key.
    push_field(&mut out, inputs.settings_accelerator.as_deref().unwrap_or("-"));
    for profile in &inputs.profiles {
        push_field(&mut out, &profile.id);
        push_field(&mut out, &profile.name);
        push_field(&mut out, owner_of(&inputs.ownership, &profile.id).unwrap_or(""));
    }
    out
}

/// Appends one length-prefixed field (`5:Emil`). Profile names are arbitrary
/// user text — nothing validates them on the way in — so there is no byte we
/// could rely on not appearing inside one and use as a delimiter. A length
/// prefix is injective whatever the contents, which is what the cache needs:
/// two different profile lists must never serialise to one signature, or a
/// stale menu would be left on screen.
fn push_field(out: &mut String, value: &str) {
    use std::fmt::Write;
    let _ = write!(out, "{}:", value.len());
    out.push_str(value);
}

/// Builds the application menu for the currently focused Window. Reads the
/// per-window profile ownership map from `ActiveProfileState` and the profile
/// list from `ProfileStore` (managed state). The "Switch Profile" submenu's
/// checkmark reflects the *focused* Window's active Profile; the "New Window
/// with Profile" submenu dims entries whose profile is owned by a non-focused
/// Window.
pub fn build_menu(
    handle: &AppHandle<Wry>,
    focused_window_label: Option<&str>,
    inputs: &MenuInputs,
) -> tauri::Result<Menu<Wry>> {
    let pkg = handle.package_info();

    // Ownership and the profile list arrive as one snapshot from the caller,
    // which is also what the cache signature was computed from — see
    // [`MenuInputs`].
    let ownership_snapshot = &inputs.ownership;
    let active_profile_id =
        focused_window_label.and_then(|l| ownership_snapshot.get(l).cloned());

    let about_metadata = AboutMetadata {
        name: Some(pkg.name.clone()),
        version: Some(pkg.version.to_string()),
        copyright: Some("Copyright © 2026 Emil Müller and contributors".to_string()),
        license: Some("MIT OR Apache-2.0".to_string()),
        ..Default::default()
    };

    let settings_item = MenuItem::with_id(
        handle,
        "settings",
        "Settings...",
        true,
        inputs.settings_accelerator.as_deref(),
    )?;

    // Custom Quit item (replaces PredefinedMenuItem::quit) so we can intercept
    // Cmd+Q BEFORE Tauri's destroy storm starts. The predefined quit goes
    // straight to [NSApp terminate:], which destroys windows before any of
    // our Rust handlers can snapshot windows.json. Our custom item routes
    // through on_menu_event, where we save the snapshot, set QuittingFlag,
    // and only then call app.exit(0). See ADR-0007.
    let quit_item =
        MenuItem::with_id(handle, "quit-app", "Quit Abundio", true, Some("CmdOrCtrl+Q"))?;

    // Profile-related submenus. "New Window with Profile" lists every profile
    // (dimmed if owned by another window) plus a "New Untitled Profile…"
    // footer. "Switch Profile" is the in-window switch with the checkmark
    // reflecting the focused window's active profile.
    let new_window_with_profile_submenu = build_new_window_with_profile_submenu(
        handle,
        ownership_snapshot,
        focused_window_label,
        &inputs.profiles,
    )?;
    let switch_profile_submenu =
        build_switch_profile_submenu(handle, active_profile_id.as_deref(), &inputs.profiles)?;

    // macOS app submenu (Abundio menu)
    #[cfg(target_os = "macos")]
    let app_submenu = Submenu::with_items(
        handle,
        pkg.name.clone(),
        true,
        &[
            &PredefinedMenuItem::about(handle, None, Some(about_metadata.clone()))?,
            &PredefinedMenuItem::separator(handle)?,
            &settings_item,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::services(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::hide(handle, None)?,
            &PredefinedMenuItem::hide_others(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &quit_item,
        ],
    )?;

    // File menu — "New Window with Profile" is first (additive), "Switch
    // Profile" is second (in-window swap, lossy). See ADR-0007. "Open Remote
    // Profile…" opens a Host's Profile in a Window of its own (phase 7d).
    let open_remote_item = MenuItem::with_id(handle, "open-remote-profile", "Open Remote Profile…", true, None::<&str>)?;
    let file_separator = PredefinedMenuItem::separator(handle)?;
    let file_separator_2 = PredefinedMenuItem::separator(handle)?;
    let close_item = PredefinedMenuItem::close_window(handle, None)?;
    let mut file_items: Vec<&dyn tauri::menu::IsMenuItem<Wry>> = Vec::new();
    #[cfg(not(target_os = "macos"))]
    file_items.extend([&settings_item as &dyn tauri::menu::IsMenuItem<Wry>, &file_separator_2]);
    file_items.extend([
        &new_window_with_profile_submenu as &dyn tauri::menu::IsMenuItem<Wry>,
        &switch_profile_submenu,
        &open_remote_item,
        &file_separator,
        &close_item,
    ]);
    #[cfg(not(target_os = "macos"))]
    file_items.push(&quit_item);
    #[cfg(target_os = "macos")]
    let _ = &file_separator_2;
    let file_menu = Submenu::with_items(handle, "File", true, &file_items)?;

    let edit_menu = Submenu::with_items(
        handle,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(handle, None)?,
            &PredefinedMenuItem::redo(handle, None)?,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::cut(handle, None)?,
            &PredefinedMenuItem::copy(handle, None)?,
            &PredefinedMenuItem::paste(handle, None)?,
            &PredefinedMenuItem::select_all(handle, None)?,
        ],
    )?;

    #[cfg(target_os = "macos")]
    let view_menu = Submenu::with_items(
        handle,
        "View",
        true,
        &[&PredefinedMenuItem::fullscreen(handle, None)?],
    )?;

    // Go menu: the Navigator. No accelerator: a native one would take the key
    // before the webview and would have to follow rebinds the way Settings…
    // does; the webview's own Keymap already handles Cmd+J / Ctrl+Shift+J.
    let navigator_item =
        MenuItem::with_id(handle, "navigator", "Navigator…", true, None::<&str>)?;
    let orchestrator_item =
        MenuItem::with_id(handle, "orchestrator", "Orchestrator", true, None::<&str>)?;
    let go_menu =
        Submenu::with_items(handle, "Go", true, &[&navigator_item, &orchestrator_item])?;

    let window_menu = Submenu::with_items(
        handle,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(handle, None)?,
            &PredefinedMenuItem::maximize(handle, None)?,
            #[cfg(target_os = "macos")]
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::close_window(handle, None)?,
        ],
    )?;

    // Help menu: the User guide on every platform (ADR-0083); About sits in
    // the app menu on macOS, here elsewhere.
    let docs_item = MenuItem::with_id(
        handle,
        user_guide::MENU_ID,
        "Abundio Documentation",
        true,
        None::<&str>,
    )?;
    #[cfg(not(target_os = "macos"))]
    let help_menu = Submenu::with_items(
        handle,
        "Help",
        true,
        &[
            &docs_item,
            &PredefinedMenuItem::separator(handle)?,
            &PredefinedMenuItem::about(handle, None, Some(about_metadata))?,
        ],
    )?;
    #[cfg(target_os = "macos")]
    let help_menu = Submenu::with_items(handle, "Help", true, &[&docs_item])?;

    Menu::with_items(
        handle,
        &[
            #[cfg(target_os = "macos")]
            &app_submenu,
            &file_menu,
            &edit_menu,
            #[cfg(target_os = "macos")]
            &view_menu,
            &go_menu,
            &window_menu,
            &help_menu,
        ],
    )
}

/// Builds the "Switch Profile" submenu: one CheckMenuItem per profile (the
/// focused window's active profile is checked), separator, "Manage Profiles…".
/// Menu item IDs use the `switch-profile:<uuid>` convention.
fn build_switch_profile_submenu(
    handle: &AppHandle<Wry>,
    active_profile_id: Option<&str>,
    profiles: &[profile_store::Profile],
) -> tauri::Result<Submenu<Wry>> {
    let mut items: Vec<CheckMenuItem<Wry>> = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let id = format!("switch-profile:{}", profile.id);
        let checked = active_profile_id.map(|a| a == profile.id).unwrap_or(false);
        items.push(CheckMenuItem::with_id(
            handle, &id, &profile.name, true, checked, None::<&str>,
        )?);
    }

    let separator = PredefinedMenuItem::separator(handle)?;
    let manage_item = MenuItem::with_id(
        handle,
        "manage-profiles",
        "Manage Profiles...",
        true,
        None::<&str>,
    )?;

    let mut refs: Vec<&dyn tauri::menu::IsMenuItem<Wry>> = Vec::new();
    for item in &items {
        refs.push(item);
    }
    refs.push(&separator);
    refs.push(&manage_item);

    Submenu::with_items(handle, "Switch Profile", true, &refs)
}

/// Builds the "New Window with Profile" submenu: one MenuItem per profile,
/// disabled when the profile is owned by a Window other than the focused one
/// (and also when it is owned by the focused window — opening "in a new
/// window" would just duplicate the current view). Separator, then "New
/// Untitled Profile…" footer. Menu item IDs:
///   - `open-profile-in-new-window:<uuid>`
///   - `new-untitled-profile-window`
fn build_new_window_with_profile_submenu(
    handle: &AppHandle<Wry>,
    ownership: &std::collections::HashMap<String, String>,
    focused_window_label: Option<&str>,
    profiles: &[profile_store::Profile],
) -> tauri::Result<Submenu<Wry>> {
    let mut items: Vec<MenuItem<Wry>> = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let id = format!("open-profile-in-new-window:{}", profile.id);
        // Find the window (if any) currently showing this profile. Shared with
        // the cache signature so the two cannot disagree — see `owner_of`.
        let owner = owner_of(ownership, &profile.id);
        let is_owned = owner.is_some();
        // Show "(open)" annotation when this profile is in use anywhere.
        let label = if is_owned {
            // If the focused window itself owns it, suffix with "(this window)";
            // otherwise the generic "(open elsewhere)".
            let self_owns = focused_window_label
                .zip(owner)
                .is_some_and(|(focused, owner)| focused == owner);
            if self_owns {
                format!("{} (this window)", profile.name)
            } else {
                format!("{} (open elsewhere)", profile.name)
            }
        } else {
            profile.name.clone()
        };
        items.push(MenuItem::with_id(
            handle,
            &id,
            &label,
            !is_owned,
            None::<&str>,
        )?);
    }

    let separator = PredefinedMenuItem::separator(handle)?;
    let untitled_item = MenuItem::with_id(
        handle,
        "new-untitled-profile-window",
        "New Untitled Profile...",
        true,
        None::<&str>,
    )?;

    let mut refs: Vec<&dyn tauri::menu::IsMenuItem<Wry>> = Vec::new();
    for item in &items {
        refs.push(item);
    }
    refs.push(&separator);
    refs.push(&untitled_item);

    Submenu::with_items(handle, "New Window with Profile", true, &refs)
}

/// Returns true when no *profile-bound* windows remain (the settings window
/// alone doesn't count). Used by the quit-on-last-window logic so closing
/// every profile window quits the app even if the settings window is open.
fn no_profile_windows_open(app: &AppHandle<Wry>) -> bool {
    app.webview_windows()
        .keys()
        .all(|label| !window_management::is_profile_window_label(label))
}

/// Set as soon as the app starts to quit (`pane_agent_saver`).
#[derive(Default)]
struct AppStopping(std::sync::Arc<std::sync::atomic::AtomicBool>);

/// Quit-time work shared by every **Quit route**: snapshot the full set of open
/// Windows to `windows.json`, then apply any staged update. The single body all
/// three routes run — `perform_quit` (menu quit) calls it directly, and the run
/// loop calls it for both `ExitRequested` and `Exit`.
///
/// Idempotent via the `QuittingFlag`, and it must be — the routes overlap. On a
/// menu quit this has already run once via `perform_quit`; by the time `Exit`
/// arrives the per-window `Destroyed` handlers have emptied
/// `ActiveProfileState`, so re-saving would replace the good snapshot with an
/// empty one. The same protects a re-entrant `perform_quit` (a second Cmd+Q
/// while windows tear down). On a Dock quit no `Destroyed` fires at all, the
/// flag is still clear, and this is the *only* thing that runs — hence the full
/// snapshot here is the correct one.
///
/// Applying the update sits inside the guard deliberately: whichever route set
/// the flag already took the staged bytes, and a re-attempt within the same quit
/// would face identical conditions.
fn on_app_exit(app: &AppHandle<Wry>) {
    // First: the Agents end with the app, and must be remembered.
    if let Some(stopping) = app.try_state::<AppStopping>() {
        stopping.0.store(true, std::sync::atomic::Ordering::SeqCst);
    }
    let already_handled = app
        .try_state::<profile_store::QuittingFlag>()
        .map(|f| {
            let mut guard = f.0.lock().unwrap();
            let was = *guard;
            *guard = true;
            was
        })
        .unwrap_or(true);
    if already_handled {
        return;
    }
    if let Some(state) = app.try_state::<profile_store::ActiveProfileState>() {
        window_frame::record_all(app);
        if let Err(e) = window_persistence::save(&windows_snapshot(app, &state)) {
            eprintln!("[abundio] failed to persist windows.json at exit: {e}");
        }
    }
    // Container workspaces stop with the app (ADR-0071).
    if let Some(containers) = app.try_state::<container::Containers>() {
        containers.stop_all();
    }
    // Apply a staged update (if any) AFTER persisting windows.json, so the
    // restoration snapshot is never lost to a stalled or failed install.
    // See ADR-0014.
    updater::apply_staged_update_on_quit(app);
}

/// What `windows.json` should hold now: the open Profile windows with their
/// placements. With none open (the user closed the last one), it keeps that
/// window's placement alone, for the next launch's main window. Every save
/// goes through here, because closing the last window saves twice: once in
/// its `Destroyed`, and again at exit, which must not overwrite the first.
fn windows_snapshot(
    app: &AppHandle<Wry>,
    state: &profile_store::ActiveProfileState,
) -> Vec<window_persistence::WindowEntry> {
    let tracker = app.try_state::<window_frame::PlacementTracker>();
    let mut entries = window_persistence::snapshot_from_state(state, tracker.as_deref());
    // Windows on a remote Host come back on it (phase 7d).
    if let Some(remote) = app.try_state::<remote_windows::RemoteWindows>() {
        for (label, binding) in remote.snapshot() {
            entries.push(window_persistence::WindowEntry {
                placement: tracker.as_deref().and_then(|t| t.get(&label)),
                profile_id: binding.profile_id.clone(),
                label,
                remote: Some(binding),
            });
        }
    }
    if entries.is_empty() {
        if let Some((label, placement)) = tracker.and_then(|t| t.last_closed()) {
            entries.extend(window_persistence::placement_only_entry(&label, Some(placement)));
        }
    }
    entries
}

/// The custom Quit (`quit-app`, Cmd+Q). A worktree still being removed is
/// asked about first (ADR-0068), and before it a Host whose server is being
/// restarted (ADR-0102); then [`quit_checks`].
pub(crate) fn request_quit(app: &AppHandle<Wry>) {
    if refresh_quit::ask_first(app) {
        return;
    }
    quit_after_refresh(app);
}

pub(crate) fn quit_after_refresh(app: &AppHandle<Wry>) {
    if worktree_quit::ask_first(app) {
        return;
    }
    quit_checks(app);
}

/// Quit, asking first about unsaved edits and busy work.
pub(crate) fn quit_checks(app: &AppHandle<Wry>) {
    // Custom Quit handler — must run BEFORE Tauri starts
    // destroying windows so we can snapshot windows.json with the
    // full pre-quit set. Tauri 2 fires RunEvent::ExitRequested
    // only after the LAST window destroys (see ADR-0007 / source
    // of tauri-runtime-wry::lib.rs), so we can't rely on it for
    // the menu-driven quit path.
    //
    // Confirm first only if something is actually **Busy** — a
    // Working agent, an agent waiting on the user, or a running
    // command. A quiet Abundio quits without asking: scrollback,
    // Windows, Workspaces and layouts all restore, and a prompt the
    // user always gets is a prompt they stop reading (ADR-0034,
    // superseding ADR-0016's Opened-workspace count). The per-window
    // tallies live in each window's frontend and are mirrored into
    // BusyCountsState, so this is the only place a cross-window
    // total exists. Shown as a NATIVE
    // dialog because the quit decision runs here in Rust (the
    // frontend never sees the quit-app path) and it must work even
    // if a webview is hung. This gates ONLY the custom quit-app menu
    // item (Cmd+Q / "Quit Abundio"); dock-icon Quit and OS shutdown
    // go through ExitRequested AFTER windows tear down — too late to
    // gate gracefully. See ADR-0016.
    let totals = app
        .try_state::<profile_store::BusyCountsState>()
        .map(|s| s.total())
        .unwrap_or_default();

    // Unsaved edits come first, and get three answers: they can be
    // saved, which busy work cannot. Busy work, if any, is named
    // in the same dialog so there is only ever one. File panes
    // and File windows (ADR-0046) both count.
    let unsaved = unsaved_edits::unsaved_paths(app);
    if !unsaved.is_empty() {
        if let Some(flag) =
            app.try_state::<profile_store::QuitConfirmInFlight>()
        {
            let mut in_flight = flag.0.lock().unwrap();
            if *in_flight {
                return;
            }
            *in_flight = true;
        }
        let busy = window_management::describe_busy(&totals);
        let busy = (totals.blocks_quit() && !busy.is_empty()).then_some(busy);
        let message = unsaved_edits::unsaved_quit_message(&unsaved, busy.as_deref());
        let app_handle = app.clone();
        app.dialog()
            .message(message)
            .title("Quit Abundio?")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::YesNoCancelCustom(
                unsaved_edits::SAVE_AND_QUIT.to_string(),
                unsaved_edits::QUIT_WITHOUT_SAVING.to_string(),
                "Cancel".to_string(),
            ))
            .show_with_result(move |result| {
                let choice = unsaved_edits::quit_choice(&result);
                if choice == unsaved_edits::QuitChoice::Save {
                    // The guard stays up while the saves land, so
                    // a second Cmd+Q cannot stack another dialog;
                    // `save_all_then_quit` lowers it if it gives up.
                    unsaved_edits::save_all_then_quit(&app_handle, perform_quit);
                    return;
                }
                if let Some(flag) =
                    app_handle.try_state::<profile_store::QuitConfirmInFlight>()
                {
                    *flag.0.lock().unwrap() = false;
                }
                if choice == unsaved_edits::QuitChoice::Discard {
                    perform_quit(&app_handle);
                }
            });
        return;
    }

    if totals.blocks_quit() {
        // The native dialog is non-blocking, so a second Cmd+Q while
        // it's open would re-enter here and stack another dialog.
        // Skip if one is already in flight. See ADR-0016.
        if let Some(flag) =
            app.try_state::<profile_store::QuitConfirmInFlight>()
        {
            let mut in_flight = flag.0.lock().unwrap();
            if *in_flight {
                return;
            }
            *in_flight = true;
        }
        let window_count = app
            .webview_windows()
            .keys()
            .filter(|l| window_management::is_profile_window_label(l))
            .count();
        // `blocks_quit()` above already established there is
        // something to say; `None` here would mean the two had
        // drifted apart, so fall through to quitting rather than
        // show a dialog with a hole in it.
        let Some(message) =
            window_management::quit_confirm_message(&totals, window_count)
        else {
            // Release the in-flight guard set just above, so a
            // cancelled quit could still re-prompt later.
            if let Some(flag) =
                app.try_state::<profile_store::QuitConfirmInFlight>()
            {
                *flag.0.lock().unwrap() = false;
            }
            perform_quit(app);
            return;
        };
        let app_handle = app.clone();
        // Non-blocking: the callback fires when the dialog is
        // dismissed. Returning from the menu handler without exiting
        // is safe — quit-app is a custom MenuItem with no default
        // behaviour, so nothing quits unless we say so.
        app.dialog()
            .message(message)
            .title("Quit Abundio?")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom(
                "Quit Abundio".to_string(),
                "Cancel".to_string(),
            ))
            .show(move |confirmed| {
                // Clear the in-flight guard on both paths so a later
                // cancelled quit can re-prompt.
                if let Some(flag) =
                    app_handle.try_state::<profile_store::QuitConfirmInFlight>()
                {
                    *flag.0.lock().unwrap() = false;
                }
                if confirmed {
                    perform_quit(&app_handle);
                }
            });
        return;
    }
    perform_quit(app);
}

/// Runs the actual app quit: the shared quit-time work, then exit. Used by the
/// confirmed and no-confirmation-needed `quit-app` paths. See ADR-0016 / ADR-0007.
///
/// Delegating to `on_app_exit` is what makes a re-entrant quit safe.
/// `app.exit(0)` posts to the event loop rather than terminating synchronously,
/// and `QuitConfirmInFlight` gates only the *dialog* branch — so a second Cmd+Q
/// while windows are tearing down lands here again. Doing the snapshot inline
/// (as this used to) would save it a second time, after the `Destroyed` handlers
/// had emptied `ActiveProfileState`, replacing the good `windows.json` with an
/// empty one. `on_app_exit`'s `QuittingFlag` guard makes the second call a
/// no-op instead.
fn perform_quit(app: &AppHandle<Wry>) {
    on_app_exit(app);
    app.exit(0);
}

/// Rebuilds the application menu, sourcing the focused-window label from the
/// app's currently-focused webview. Called after any change that could affect
/// menu rendering: profile CRUD, in-window profile switch, window focus
/// change, window open/close.
pub fn rebuild_menu_for_focused_window(app: &AppHandle<Wry>) {
    let focused_label = app
        .webview_windows()
        .iter()
        .find_map(|(label, w)| w.is_focused().unwrap_or(false).then(|| label.clone()))
        // Fall back to a window if none reports focused — happens on startup
        // before the OS has assigned focus, and during rapid open/close
        // events. On Windows the focus query can also catch the in-between
        // moment while focus bounces between the parent HWND and the WebView2
        // child, which is the premise of this whole cache. Take the lowest
        // label rather than an arbitrary `HashMap` pick: this label is the
        // signature's first field, so an unstable choice would flap the entire
        // cache entry and rebuild on every bounce. Same reasoning as
        // `owner_of`.
        .or_else(|| app.webview_windows().keys().min().cloned());

    // Bail out when the menu we would build is the one already on screen.
    // `set_menu` resizes every window on Windows/Linux, so a no-op rebuild is
    // a visible jump, not just wasted work. See [`MenuSignature`].
    //
    // The signature and the menu come from one `MenuInputs` read, so whatever
    // we cache always describes the menu we actually put up. Rebuilds do run
    // concurrently — window focus arrives on the main thread while the profile
    // commands are async — and the lock is deliberately NOT held across
    // `set_menu`: on Windows that call reaches into the Win32 menu bar, which
    // can dispatch window messages synchronously, and a re-entrant rebuild
    // would deadlock on a non-reentrant mutex. Freezing the app would be a far
    // worse trade than the race this leaves: two overlapping rebuilds can lose
    // the later one's update, which the next state change repairs.
    let inputs = menu_inputs(app);
    let signature = format_menu_signature(focused_label.as_deref(), &inputs);
    let cache = app.try_state::<MenuSignature>();
    if let Some(cache) = &cache {
        if cache.matches(&signature) {
            return;
        }
    }

    match build_menu(app, focused_label.as_deref(), &inputs) {
        Ok(menu) => {
            if let Err(e) = app.set_menu(menu) {
                eprintln!("[abundio] failed to set menu: {e}");
                return;
            }
            // Only record the signature once the menu is actually up, so a
            // failed set_menu is retried by the next rebuild rather than
            // suppressed by a cache entry that never matched reality.
            if let Some(cache) = &cache {
                cache.store(signature);
            }
        }
        Err(e) => eprintln!("[abundio] failed to build menu: {e}"),
    }
}

/// Before the window-state plugin loads its geometry cache, make the main
/// window adopt a surviving window's saved geometry when the user closed the
/// main window last session. Without this, a survivor that takes over the main
/// window (see `plan_restoration`) would appear at the *old* main window's
/// position/size rather than its own. Best-effort: any failure leaves the main
/// window at its own saved geometry. MUST run before the window-state plugin's
/// setup reads `.window-state.json` into its in-memory cache.
///
/// Returns the computed `RestorationPlan` in the (rare) case where it opened the
/// DB, so `setup()` can reuse the *exact same* plan instead of recomputing it —
/// this guarantees the profile restoration matches the geometry migration just
/// performed and avoids a second DB open. Returns `None` on the common fast
/// path (a persisted "main" entry exists, so no adoption is possible), where
/// `setup()` computes the plan itself.
fn adopt_survivor_geometry_into_main() -> Option<window_persistence::RestorationPlan> {
    let entries = window_persistence::load();
    let main_label = window_management::MAIN_WINDOW_LABEL;

    // Fast path: only the "main entry missing, another profile window survives"
    // case can require adoption. Checking windows.json alone avoids the DB open
    // + migration run on the common launch path, keeping it off first paint.
    let has_main = entries.iter().any(|e| e.label == main_label);
    let has_survivor = entries
        .iter()
        .any(|e| e.label != main_label && window_management::is_profile_window_label(&e.label));
    if has_main || !has_survivor {
        return None;
    }

    let conn = migrations::open_db().ok()?;
    let profile_store = ProfileStore::new(conn);
    let all_profiles = profile_store.list().ok()?;
    let valid_ids: std::collections::HashSet<&str> =
        all_profiles.iter().map(|p| p.id.as_str()).collect();
    let plan = window_persistence::plan_restoration(
        entries,
        &valid_ids,
        main_label,
        all_profiles.first().map(|p| p.id.as_str()),
    );
    if let Some(from_label) = &plan.main_adopted_label {
        migrate_main_geometry(from_label, main_label);
    }
    Some(plan)
}

/// The bundle identifier, which names the window-state plugin's folder. Must
/// match `identifier` in `tauri.conf.json` (checked by a test).
const BUNDLE_IDENTIFIER: &str = "com.abundio.desktop";

/// The window-state plugin's file: `<app config dir>/.window-state.json`,
/// where the app config dir is `config_dir()/<bundle identifier>`. Resolved by
/// hand because the helpers using it run before the Tauri builder exists.
fn window_state_file() -> Option<std::path::PathBuf> {
    dirs::config_dir().map(|d| d.join(BUNDLE_IDENTIFIER).join(tauri_plugin_window_state::DEFAULT_FILENAME))
}

/// Writes the window-state file atomically (tmp + rename): a half-written
/// file would make the plugin reset *every* window's geometry next launch.
fn write_window_state_file(path: &std::path::Path, contents: &str, what: &str) {
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = std::fs::write(&tmp, contents) {
        eprintln!("[abundio] failed to write window-state {what}: {e}");
        return;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        eprintln!("[abundio] failed to commit window-state {what}: {e}");
    }
}

/// Copies `from_label`'s geometry onto the main window's key inside the
/// window-state plugin's `.window-state.json`, atomically (tmp + rename). A
/// half-written file would make the plugin reset *all* window geometries on the
/// next launch, not just the adopted one — hence the same tmp+rename pattern as
/// `window_persistence::save()`.
fn migrate_main_geometry(from_label: &str, main_label: &str) {
    // The plugin stores geometry at <app_config_dir>/.window-state.json, where
    // app_config_dir = config_dir()/<bundle identifier> (see tauri.conf.json's
    // "identifier"). We're pre-Builder here, so resolve the path ourselves.
    let Some(path) = window_state_file() else {
        return;
    };
    let contents = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        // No file yet (first-ever launch) is expected; only surface real errors.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Err(e) => {
            eprintln!("[abundio] failed to read window-state for geometry adoption: {e}");
            return;
        }
    };
    let Some(rewritten) =
        window_persistence::migrate_geometry_to_main(&contents, from_label, main_label)
    else {
        return;
    };
    write_window_state_file(&path, &rewritten, "geometry adoption");
}

/// Moves a Settings window still saved at its old default size to the new
/// one, in the window-state plugin's file (atomically, like
/// [`migrate_main_geometry`]).
fn upgrade_settings_default_size() {
    let Some(path) = window_state_file() else {
        return;
    };
    let Ok(contents) = std::fs::read_to_string(&path) else {
        return;
    };
    let Some(rewritten) = window_persistence::upgrade_old_default_size(
        &contents,
        window_management::SETTINGS_WINDOW_LABEL,
        window_management::SETTINGS_OLD_DEFAULT_SIZE,
        window_management::SETTINGS_DEFAULT_SIZE,
    ) else {
        return;
    };
    write_window_state_file(&path, &rewritten, "size upgrade");
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // First: every `log::` line from here on reaches the terminal.
    abundio_core::stderr_log::init();
    // Must happen before the window-state plugin is initialised below. Returns
    // the precomputed plan (rare case) for setup() to reuse.
    let preplan = adopt_survivor_geometry_into_main();
    // Also before the plugin: it reads the file once, at initialisation.
    upgrade_settings_default_size();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            // Only the Settings window: Abundio places the others itself, so
            // they land on the right monitor whatever its scale (ADR-0051).
            tauri_plugin_window_state::Builder::new()
                .with_filter(|label| !window_frame::has_placement(label))
                // Settings is built hidden and shown once it fits its screen
                // (`open_settings_window`); the plugin must not show it first.
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::all()
                        - tauri_plugin_window_state::StateFlags::VISIBLE,
                )
                .build(),
        )
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(move |app| {
            // Tauri runs setup on the main thread; `desktop::on_main` needs to
            // know which thread that is.
            desktop::mark_main_thread();
            // Initialize SQLite + run migrations. Three connections so the
            // ProfileStore, WorkspaceStore and EnvVarStore can be locked
            // independently; SQLite WAL mode (set in open_db) handles
            // concurrent access. `open_db` runs migrations on every call, but
            // the `_migrations` guard makes the second and third no-ops. These
            // are sequential on purpose — do not move any of them into a
            // spawned task, or two connections could race the same migration.
            let conn = db_startup::open_db_or_quit();
            let store = WorkspaceStore::new(conn);

            // Agent seeding is for new installs only (ADR-0037). Which case
            // this is cannot be read from the database file's existence alone:
            // that is true on every launch after the first, so a new install
            // whose first scan came back empty would have its claim spent
            // unseeded the very next time the app started. The pending marker
            // is what separates "created by an earlier launch, still owes a
            // seed" from "predates the feature".
            let action = workspace_store::seeding_startup_action(
                migrations::db_was_absent_at_startup(),
                store.agent_seeding_is_done().unwrap_or(false),
                store.agent_seeding_is_pending().unwrap_or(false),
            );
            let recorded = match action {
                workspace_store::SeedingStartupAction::MarkPending => {
                    store.mark_agent_seeding_pending()
                }
                workspace_store::SeedingStartupAction::MarkDone => {
                    store.mark_agent_seeding_done()
                }
                workspace_store::SeedingStartupAction::Nothing => Ok(()),
            };
            if let Err(e) = recorded {
                log::warn!("[agents] could not record agent seeding state ({action:?}): {e}");
            }

            app.manage(store);

            let profile_conn = db_startup::open_db_or_quit();
            let profile_store = ProfileStore::new(profile_conn);
            app.manage(profile_store);

            // Own connection: resolving a Workspace's environment sits on the
            // PTY spawn hot path and must not queue behind the WorkspaceStore
            // mutex while a git or telemetry write holds it.
            let env_conn = db_startup::open_db_or_quit();
            app.manage(env_vars::EnvVarStore::new(env_conn));

            // Own connection for the same reason: the Action bar reads this on
            // every pane render, and must not queue behind a git or telemetry
            // write holding the WorkspaceStore mutex.
            let prompt_actions_conn = db_startup::open_db_or_quit();
            app.manage(prompt_actions::PromptActionStore::new(prompt_actions_conn));

            // Own connection: File windows read their row on every open and
            // view toggle, independent of the WorkspaceStore mutex. ADR-0046.
            let file_window_conn = db_startup::open_db_or_quit();
            app.manage(file_windows::FileWindowStore::new(file_window_conn));
            // Window placement (ADR-0051). The old plugin file is read before
            // any window is placed, so a window with no placement yet can
            // start from where the plugin had it.
            app.manage(agent_control::PendingRequests::default());
            app.manage(agent_control::WaitGraph::default());
            app.manage(window_frame::PlacementTracker::default());
            app.manage(window_frame::LaunchRestore::default());
            app.manage(window_frame::LegacyPlacements::load(app.handle()));

            // Pasted Prompt action attachments are a cache, not user data
            // (ADR-0038). Nothing owns their lifetime, so they are swept by age
            // at startup. Best-effort: this must never stop the app opening.
            prompt_attachments::sweep();
            // The Pasted image cache on this Host, the same way.
            pasted_images::sweep();

            // Active profile cache (set by the frontend after rehydrating its
            // settings store). Used by the menu rebuild.
            app.manage(profile_store::ActiveProfileState::default());
            // Flag flipped on by `on_app_exit` (from `perform_quit`, or from
            // either `RunEvent::ExitRequested` or `RunEvent::Exit`) so per-window
            // Destroyed events know to skip their save-to-windows.json logic
            // — the quit handler captured the full pre-quit state once. It also
            // makes `on_app_exit` itself idempotent across overlapping routes.
            app.manage(profile_store::QuittingFlag::default());
            // Per-window Opened-workspace counts (pushed by the frontend),
            // summed at quit time to drive the quit confirmation. See ADR-0016.
            app.manage(profile_store::BusyCountsState::default());
            app.manage(app_badge::AttentionCountsState::default());
            // Reduce transparency's System choice follows macOS live (ADR-0087).
            system_appearance::watch(app.handle());
            app.manage(unsaved_edits::UnsavedFilesState::default());
            // Guards against stacking quit-confirmation dialogs on a repeated
            // Cmd+Q (the native dialog is non-blocking). See ADR-0016.
            app.manage(profile_store::QuitConfirmInFlight::default());

            // Build and set the application menu. At this point no window is
            // focused yet (we're still in setup), so the menu falls back to
            // building against the first window once one exists; the focus
            // listener below triggers a rebuild as soon as one comes online.
            app.manage(MenuSignature::default());
            app.manage(SettingsAccelerator::default());
            let startup_inputs = menu_inputs(&app.handle());
            let menu = build_menu(&app.handle(), None, &startup_inputs)?;
            app.set_menu(menu)?;
            // Keep the cache describing what is actually on screen. The first
            // Focused(true) still rebuilds — it carries a real window label,
            // where this seed has none, and the checkmark and the
            // "(this window)" suffix genuinely depend on it. The seed only
            // suppresses a rebuild triggered before any window has focus.
            app.state::<MenuSignature>()
                .store(format_menu_signature(None, &startup_inputs));

            // Initialize PTY manager
            let pty_mgr = PtyManager::new();
            app.manage(pty_mgr);
            // Every PTY's status in Rust, the authority (ADR-0063). Its idle
            // scan starts once the event sink exists, below.
            let status_store = std::sync::Arc::new(status_store::StatusStore::new());
            app.manage(status_store.clone());
            // Every Tab's layout, the authority (ADR-0063, phase 4).
            app.manage(std::sync::Arc::new(layout_store::LayoutStore::new()));

            // Where core modules send events (docs/plans/remote-hosts.md).
            let pty_channels = std::sync::Arc::new(tauri_sink::PtyChannels::default());
            app.manage(pty_channels.clone());
            // Remote Hosts: one connection each, shared by the Windows on them.
            app.manage(host_router::HostRouter::new(std::sync::Arc::new(
                host_commands::RouterWindows(app.handle().clone()),
            )));
            app.manage(remote_windows::RemoteWindows::default());
            // Agent control reaches the Joined profiles' Hosts (ADR-0065).
            abundio_core::control_host::set_forward(Box::new(control_forward::Forwarder::new(app.handle().clone())));
            // SSH prompts answered in Abundio's dialog (phase 7d).
            app.manage(askpass::Askpass::default());
            if let Some(dir) = remote_windows::askpass_script().parent() {
                if let Err(e) = askpass::write_script(dir) {
                    log::warn!("[host] cannot write the SSH prompt helper: {e}");
                }
            }
            app.manage::<event_sink::Events>(tauri_sink::TauriSink::shared(
                app.handle(),
                pty_channels,
            ));
            // A PTY's exit reaches its status in Rust first (phase 6d): the
            // owning Window takes it from `status-updates`.
            {
                let status = status_store.clone();
                let events = app.state::<event_sink::Events>().inner().clone();
                app.state::<PtyManager>().on_exit(std::sync::Arc::new(move |pty, code| {
                    use event_sink::EventsExt;
                    let config = status_machine::StatusConfig::default();
                    for (watcher, update) in status.exit_update(pty, code, &config) {
                        events.to_client(&watcher, "status-updates", vec![update]);
                    }
                }));
            }
            // Output and input: the output heuristic for an Agent with no
            // hooks (phase 6d-5).
            status_store::listen_activity(
                &app.state::<PtyManager>(),
                status_store.clone(),
                app.state::<event_sink::Events>().inner().clone(),
            );
            // And the shell's reports: a command's Working and Error, a typed
            // Agent entering and leaving agent mode (phase 6d-4).
            {
                let agents = std::sync::Arc::new(shell_integration::AgentCommands::default());
                app.manage(agents.clone());
                shell_integration::listen(
                    &app.state::<PtyManager>(),
                    status_store.clone(),
                    agents,
                    app.state::<event_sink::Events>().inner().clone(),
                );
            }
            // Titles too: a Title-status Agent's status is read from the
            // PTY's own screen (phase 6d-3).
            title_status::listen(
                &app.state::<PtyManager>(),
                status_store.clone(),
                app.state::<event_sink::Events>().inner().clone(),
            );
            // And the status an Agent announces itself with OSC 7501
            // (Mistral Vibe 3), which its titles then yield to (ADR-0090).
            program_status::listen(
                &app.state::<PtyManager>(),
                status_store.clone(),
                app.state::<event_sink::Events>().inner().clone(),
            );
            // And what Lumo Code says with the progress sequence (ADR-0091).
            progress_status::listen(
                &app.state::<PtyManager>(),
                status_store.clone(),
                app.state::<event_sink::Events>().inner().clone(),
            );
            // And, for an Agent with a Screen status (Antigravity), its
            // approval prompts from the PTY's screen (ADR-0070).
            {
                let handle = app.handle().clone();
                abundio_core::screen_status::listen(
                    status_store.clone(),
                    std::sync::Arc::new(move |pty: &str| {
                        handle.state::<PtyManager>().read_screen(pty, true, None).ok()
                    }),
                    app.state::<event_sink::Events>().inner().clone(),
                );
            }
            abundio_core::copilot_log::start(
                status_store.clone(),
                app.state::<event_sink::Events>().inner().clone(),
            );
            status_store::start_ticker(
                status_store,
                app.state::<event_sink::Events>().inner().clone(),
            );

            // Initialize file watcher; it tells the git scheduler of changes
            // through the hub.
            let change_hub = std::sync::Arc::new(change_hub::ChangeHub::new());
            app.manage(file_watcher::FileWatcher::new(change_hub.clone()));
            app.manage(git_scheduler::GitScheduler::new(change_hub));
            // Per-repo live-sync watcher for git worktree add/remove. See ADR-0017.
            app.manage(worktree_watcher::WorktreeWatcher::new());
            app.manage(worktree_removals::WorktreeRemovals::default());
            app.manage(workspace_holders::WorkspaceHolders::new());
            app.manage(control_state::ControlState::default());
            worktree_quit::install(app.handle());

            // Initialize search manager
            app.manage(search::SearchManager::new());

            // In-app updater state + background auto-check loop. The check runs
            // in Rust and emits `update-available` to the focused Window; the
            // loop honours the frontend's auto-check setting. See ADR-0014.
            app.manage(updater::UpdaterState::new());
            updater::start_auto_check(app.handle().clone());
            // What's new after an upgrade — compares the running version against
            // `last_seen_version` and emits `whats-new` to one Window. See ADR-0036.
            updater::start_whats_new_check(app.handle().clone());

            // App-global GitHub PR poller. One `gh api graphql` call (both PR
            // lists, with CI + approval status) on a focus-adaptive cadence,
            // broadcast to all Windows; client-side All-vs-Repo filter. The
            // poller must be managed before `start` (it reads its own state).
            // See ADR-0019.
            app.manage(pr_poller::PrPoller::new());
            {
                // A Host reconnecting asks again for PRs of the repositories a
                // Window shows there (ADR-0095), unless polling is Off.
                let router = app
                    .state::<std::sync::Arc<host_router::HostRouter>>()
                    .inner()
                    .clone();
                let handle = app.handle().clone();
                router.on_connected(std::sync::Arc::new(move |host: &str| {
                    if let Some(poller) = handle.try_state::<pr_poller::PrPoller>() {
                        poller.on_host_connected(host);
                    }
                }));
            }
            pr_poller::start(app.handle().clone());

            // Start the resource-usage sampler. Pushes `app-metrics` events
            // (whole-tree CPU + memory) to the status bar on a background
            // thread; see app_metrics.rs for why this is a push, not an invoke.
            app_metrics::start_metrics_sampler(app.handle().clone());

            // Initialize the agent hook server (loopback HTTP receiver for
            // Agent lifecycle hooks). Non-fatal if it fails to bind.
            let hook_started = hook_server::HookServer::start(std::sync::Arc::new(
                agent_control::AppHookHost(app.handle().clone()),
            ));
            // Container workspaces (ADR-0071), with a database connection of
            // their own: a build writes from its own thread.
            let containers = {
                let handle = app.handle().clone();
                let bridge_handle = app.handle().clone();
                let bridge_token = hook_started.as_ref().map(|s| s.token.clone()).unwrap_or_default();
                container::Containers::new(
                    workspace_store::WorkspaceStore::new(db_startup::open_db_or_quit()),
                    app.state::<event_sink::Events>().inner().clone(),
                    container::ContainersConfig {
                        local_forwards: true,
                        server_binary: Box::new(move |cpu| server_binary::for_container(&handle, cpu)),
                        bridge_listener: Box::new(move |ip| {
                            hook_server::HookServer::listen_extra(
                                std::sync::Arc::new(agent_control::AppHookHost(bridge_handle.clone())),
                                bridge_token.clone(),
                                ip,
                            )
                        }),
                        docker: None,
                        contexts: None,
                        agents_asked_file: None,
                        dns_dir: None,
                    },
                )
            };
            match hook_started {
                Ok(server) => {
                    containers.set_hook_port(server.port);
                    app.manage(server);
                }
                Err(e) => {
                    eprintln!("[abundio] agent hook server failed to start: {e}");
                }
            }
            containers.remove_orphans();
            {
                let (handle, containers) = (app.handle().clone(), containers.clone());
                let turns = app.state::<std::sync::Arc<status_store::StatusStore>>().turns().clone();
                abundio_core::turn_tokens::start_marking(turns, move |pty| abundio_core::turn_tokens::Place {
                    containers: containers.clone(),
                    workspace_id: handle.state::<pty_manager::PtyManager>().workspace_of(pty),
                });
            }
            app.manage(containers);

            // Always refresh the relay scripts on disk so they match this
            // binary's RELAY_SH/RELAY_PS1. Independent of the user's
            // hooks-enabled setting — those scripts are inert no-ops outside
            // an Abundio-spawned PTY. The frontend's rehydrate path still
            // owns provisioning hook entries into user agent configs.
            if let Err(e) = agent_hooks::refresh_relay_scripts() {
                eprintln!("[abundio] relay script refresh failed: {e}");
            }

            // One-shot guard so startup hook provisioning runs a single time
            // per process even though every Window's settings rehydrate calls
            // `agent_hooks_provision_startup`. See ADR-0003 (Revisited).
            app.manage(agent_hooks::StartupProvisionGuard::default());
            app.manage(agent_skills::SkillStartupGuard::default());
            app.manage(agent_names::HandleReservations::default());
            // Which Agent each pane runs, saved here as it changes, as an
            // Abundio server does. Last: it reaches everything above.
            {
                let stopping = AppStopping::default();
                let handle = app.handle().clone();
                abundio_core::pane_agent_saver::start(
                    app.state::<std::sync::Arc<status_store::StatusStore>>().inner().clone(),
                    abundio_core::pane_agent_saver::FORGET_DELAY,
                    stopping.0.clone(),
                    Box::new(move |f| host_commands::with_host(&handle, |h| f(h))),
                );
                let repeating = std::sync::Arc::new(abundio_core::repeating_runs::Repeating::new(
                    Default::default(),
                    stopping.0.clone(),
                ));
                app.manage(stopping);
                app.manage(repeating.clone());
                // Another build of the app may run on the same data.
                host_commands::with_host(app.handle(), |h| abundio_core::repeating_runs::recover(h, false));
                let handle = app.handle().clone();
                abundio_core::repeating_runs::start(
                    &repeating,
                    &app.state::<std::sync::Arc<status_store::StatusStore>>(),
                    std::sync::Arc::new(move |f| {
                        host_commands::with_host(&handle, |h| f(h));
                    }),
                );
            }

            // Restore windows from windows.json. The tauri.conf-spawned main
            // window is already mounting; we seed its profile from the
            // persisted entry if present (else first profile in position
            // order). Then spawn additional windows for any further entries.
            //
            // Invariant: a Profile cannot be owned by two windows at once. We
            // dedupe entries by profile id, keeping the first occurrence.
            let active_state = app.state::<profile_store::ActiveProfileState>();
            let ps = app.state::<ProfileStore>();
            let all_profiles = ps.list().unwrap_or_default();
            let valid_ids: std::collections::HashSet<&str> =
                all_profiles.iter().map(|p| p.id.as_str()).collect();

            let main_label = window_management::MAIN_WINDOW_LABEL;
            // The conf-spawned main window is still hidden: give it the
            // theme's background before it shows, as every other window gets.
            if let Some(w) = app.get_webview_window(main_label) {
                let _ = w.set_background_color(Some(window_background::current()));
            }

            // Decide which profile the always-present main window adopts and
            // which additional windows to spawn. See plan_restoration — closing
            // the main window while others stay open must NOT resurrect it.
            // Reuse the plan already computed by the pre-Builder geometry step
            // when present, so the profile restoration matches the geometry
            // migration exactly (and we skip a redundant DB read); otherwise
            // compute it here (the common, no-adoption launch path).
            let plan = preplan.unwrap_or_else(|| {
                window_persistence::plan_restoration(
                    window_persistence::load(),
                    &valid_ids,
                    main_label,
                    all_profiles.first().map(|p| p.id.as_str()),
                )
            });
            if let Some(pid) = plan.main_profile_id {
                active_state.set_for_window(main_label, &pid);
                // Override the tauri.conf static title with the profile-aware
                // title. The frontend will re-set it on profile change.
                if let Some(name) = all_profiles
                    .iter()
                    .find(|p| p.id == pid)
                    .map(|p| p.name.clone())
                {
                    if let Some(main_window) = app.get_webview_window(main_label) {
                        let _ = main_window.set_title(
                            &window_management::window_title_for(&name),
                        );
                    }
                }
            }

            // Windows restored now get their desktop back, and so do the File
            // windows each of them reopens first (ADR-0051).
            // Windows on a remote Host come back on it (phase 7d), apart
            // from the local Profiles (a Host's Profile ids are its own).
            let remote_entries: Vec<window_persistence::WindowEntry> = window_persistence::load()
                .into_iter()
                .filter(|e| e.remote.is_some())
                .collect();
            {
                let launch = app.state::<window_frame::LaunchRestore>();
                launch.add(main_label);
                for entry in plan.additional.iter().chain(&remote_entries) {
                    launch.add(&entry.label);
                }
            }

            // The main window is built hidden (tauri.conf.json `visible:
            // false`), so it can be placed before it shows.
            // Placed now, shown with every other restored window once all
            // are built (`show_launch_windows` explains why).
            if let Some(main_window) = app.get_webview_window(main_label) {
                let desktop = window_frame::place(&main_window, plan.main_placement, true);
                app.state::<window_frame::LaunchRestore>().defer_show(main_label, desktop);
            }

            // Spawn additional windows from the remaining persisted entries.
            // Defer spawning until after setup() returns so the main window is
            // fully initialised; otherwise the second window can race and end
            // up without its assets fully wired.
            let app_handle = app.handle().clone();
            let additional = plan.additional;
            tauri::async_runtime::spawn(async move {
                    for entry in additional {
                        // Reuse the persisted label so tauri-plugin-window-state
                        // can match the saved geometry — its per-window state
                        // file is keyed by label, so a fresh UUID per launch
                        // would reset position/size to defaults.
                        if let Err(e) =
                            window_management::open_window_with_profile_and_label(
                                &app_handle,
                                &entry.profile_id,
                                Some(&entry.label),
                                entry.placement.clone(),
                            )
                        {
                            eprintln!(
                                "[abundio] failed to restore window for profile {}: {}",
                                entry.profile_id, e
                            );
                        }
                    }
                    // Bound at once, connected in the background: a slow or
                    // unreachable Host never holds up the other windows.
                    let mut hosts_to_connect = std::collections::BTreeSet::new();
                    for entry in remote_entries {
                        let Some(binding) = entry.remote else { continue };
                        hosts_to_connect.insert(binding.host_id.clone());
                        if let Err(e) = remote_windows::open(
                            &app_handle,
                            binding,
                            Some((entry.label.clone(), entry.placement.clone())),
                        ) {
                            eprintln!("[abundio] failed to restore a remote window: {e}");
                        }
                    }
                    window_frame::show_launch_windows(&app_handle);
                    for host_id in hosts_to_connect {
                        let app_handle = app_handle.clone();
                        std::thread::spawn(move || {
                            if let Err(e) = remote_windows::connect(&app_handle, &host_id, None) {
                                log::warn!("[host] could not reconnect to {host_id} at start: {e}");
                            }
                        });
                    }
            });

            Ok(())
        })
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::Focused(true) => {
                let app_handle = window.app_handle().clone();
                rebuild_menu_for_focused_window(&app_handle);
                // Wake the PR poller for a focus-gain refresh (gated by its
                // own min-gap). See ADR-0019.
                if let Some(poller) = app_handle.try_state::<pr_poller::PrPoller>() {
                    poller.on_focus();
                }
            }
            tauri::WindowEvent::CloseRequested { .. } => {
                // Last chance to ask the window where it is, desktop included:
                // by `Destroyed` it is gone (ADR-0051). Window events arrive on
                // the main thread, which reading a desktop needs.
                let label = window.label();
                if window_frame::has_placement(label) {
                    if let (Some(t), Some(w)) = (
                        window.app_handle().try_state::<window_frame::PlacementTracker>(),
                        window.app_handle().get_webview_window(label),
                    ) {
                        t.record(&w, Some(desktop::read(&w)));
                    }
                }
            }
            tauri::WindowEvent::Destroyed => {
                let app_handle = window.app_handle().clone();
                let label = window.label().to_string();
                // React cleanup never runs on a destroyed webview: the PR
                // poller forgets this Window's repositories here.
                pr_poller::forget_window(&app_handle, &label);

                // A File window is Workspace-bound: no Profile, not in
                // windows.json, not counted by the quit rule. Its row stays
                // (only its own close handler forgets it); release what it
                // held. ADR-0046.
                if file_windows::is_file_window_label(&label) {
                    file_windows::on_destroyed(&app_handle, &label);
                    if let Some(fw) = app_handle.try_state::<file_watcher::FileWatcher>() {
                        fw.release_window(&label);
                    }
                    return;
                }

                // A Window on a remote Host: that Host forgets it (its PTYs
                // keep running there).
                if app_handle.try_state::<remote_windows::RemoteWindows>().is_some() {
                    remote_windows::on_destroyed(&app_handle, &label);
                }

                // The settings window is auxiliary — never claims a profile,
                // not persisted in windows.json, and doesn't count toward
                // "last window closing quits the app". Treat its destroy as
                // a no-op for all that bookkeeping.
                if !window_management::is_profile_window_label(&label) {
                    return;
                }

                // Are we in the middle of an app-level quit? If so, the
                // RunEvent::ExitRequested handler already saved the full
                // pre-quit snapshot; per-window destroys must NOT save (each
                // intermediate save would shrink the persisted set and lose
                // the windows that destroy later).
                let is_quitting = app_handle
                    .try_state::<profile_store::QuittingFlag>()
                    .map(|f| *f.0.lock().unwrap())
                    .unwrap_or(false);

                if let Some(state) =
                    app_handle.try_state::<profile_store::ActiveProfileState>()
                {
                    // The Profile's File windows close with its Window and
                    // are remembered. React cleanup never runs on a destroyed
                    // webview, so this is the backstop. ADR-0046.
                    if let Some(profile_id) = state.remove_for_window(&label) {
                        file_windows::destroy_for_profile(&app_handle, &profile_id);
                    }
                }
                // Drop this window's worktree watch contribution so closed
                // Windows don't keep repos watched forever. See ADR-0017.
                if let Some(ww) =
                    app_handle.try_state::<worktree_watcher::WorktreeWatcher>()
                {
                    if let Some(events) = app_handle.try_state::<event_sink::Events>() {
                        ww.forget_window(events.inner(), &label);
                    }
                }
                // Same for this window's git schedulers and file watchers:
                // React cleanup never runs when a webview is destroyed, so
                // without this they recompute git status for nobody until quit.
                if let Some(gs) = app_handle.try_state::<git_scheduler::GitScheduler>() {
                    gs.release_window(&label);
                }
                if let Some(fw) = app_handle.try_state::<file_watcher::FileWatcher>() {
                    fw.release_window(&label);
                }
                if let Some(ch) =
                    app_handle.try_state::<std::sync::Arc<tauri_sink::PtyChannels>>()
                {
                    ch.forget(&label);
                }
                if let Some(st) =
                    app_handle.try_state::<std::sync::Arc<status_store::StatusStore>>()
                {
                    st.forget_client(&label);
                }
                if let Some(pm) = app_handle.try_state::<PtyManager>() {
                    pm.sizes.forget_client(&label);
                }
                if let Some(control) = app_handle.try_state::<control_state::ControlState>() {
                    control.forget_client(&label);
                }
                // The Workspaces it had open: React cleanup never ran, so no
                // close came for them. Their containers stop when only it had
                // them open (ADR-0097); its PTYs die just below.
                if let Some(h) = app_handle.try_state::<workspace_holders::WorkspaceHolders>() {
                    let left = h.take_client(&label);
                    if let Some(c) = app_handle.try_state::<container::Containers>() {
                        c.stop_in_background(left);
                    }
                }
                // And its PTYs. Snapshots were saved before the window was
                // destroyed, and the logs stay, so nothing is lost; a Profile
                // opened again starts fresh PTYs and never reattaches.
                if let Some(pm) = app_handle.try_state::<PtyManager>() {
                    pm.kill_for_window(&label);
                }
                // Same for its unsaved File panes: a closed Window's edits
                // were already asked about (or discarded) by its own close.
                if let Some(unsaved) =
                    app_handle.try_state::<unsaved_edits::UnsavedFilesState>()
                {
                    unsaved.remove_for_window(&label);
                }
                // Drop this window's busy tally so it can't inflate the
                // quit-time total. See ADR-0034.
                if let Some(counts) =
                    app_handle.try_state::<profile_store::BusyCountsState>()
                {
                    counts.remove_for_window(&label);
                }
                // Same for its share of the Attention count, then redraw the
                // App icon badge without it.
                if let Some(attention) =
                    app_handle.try_state::<app_badge::AttentionCountsState>()
                {
                    attention.remove_for_window(&label);
                    app_badge::apply(&app_handle, Some(&label));
                }
                let _ = app_handle.emit("profile-ownership-changed", ());
                rebuild_menu_for_focused_window(&app_handle);

                if is_quitting {
                    // Quit-driven close — skip all saving (already done).
                    // Still need to call exit when the last window is gone,
                    // in case Tauri's quit was triggered by our own code.
                    if no_profile_windows_open(&app_handle) {
                        app_handle.exit(0);
                    }
                    return;
                }

                // User-initiated close of a single window (the other windows
                // remain open). Save the post-removal state so this window
                // disappears from the next launch's restoration. Both the
                // last-window and windows-remain paths persist the same
                // snapshot — only the last-window case additionally exits — so
                // do the save once up front.
                if let Some(state) =
                    app_handle.try_state::<profile_store::ActiveProfileState>()
                {
                    window_frame::record_all(&app_handle);
                    // Closing the last window starts over for Profiles, but
                    // not for where it was: the tracker keeps its placement
                    // and `windows_snapshot` saves it when no window is left.
                    if let Some(t) = app_handle.try_state::<window_frame::PlacementTracker>() {
                        t.close(&label);
                    }
                    let remaining = windows_snapshot(&app_handle, &state);
                    if let Err(e) = window_persistence::save(&remaining) {
                        eprintln!("[abundio] failed to persist windows.json: {e}");
                    }
                }
                if no_profile_windows_open(&app_handle) {
                    // Last window closed by user — equivalent to "quit". The
                    // snapshot just saved EXCLUDES this window (it's been
                    // explicitly closed, so the user wants it gone next run);
                    // it's empty, meaning next launch starts fresh with just
                    // the main window on first profile. That's the right
                    // semantics — if the user has intentionally closed every
                    // window, they're saying "start over."
                    app_handle.exit(0);
                }
            }
            _ => {}
        })
        .on_menu_event(|app, event| {
            let id = event.id().as_ref();
            if id == "open-remote-profile" {
                let _ = window_management::emit_to_one_profile_window(
                    app,
                    "open-remote-profile",
                    (),
                );
                return;
            }
            if id == "navigator" {
                // One Window only: a broadcast would open it in every Window.
                let _ = window_management::emit_to_one_profile_window(
                    app,
                    "open-navigator",
                    (),
                );
                return;
            }
            if id == "orchestrator" {
                let _ = window_management::emit_to_one_profile_window(
                    app,
                    "open-orchestrator",
                    (),
                );
                return;
            }
            if id == user_guide::MENU_ID {
                if let Err(e) = user_guide::open(app) {
                    eprintln!("[abundio] {e}");
                }
                return;
            }
            if id == "quit-app" {
                request_quit(app);
                return;
            }
            if id == "settings" {
                // Settings is a singleton global window — see ADR-0007 / the
                // window_management::open_or_focus_settings_window comment.
                if let Err(e) =
                    window_management::open_or_focus_settings_window(app, None)
                {
                    eprintln!("[abundio] failed to open settings window: {e}");
                }
            } else if id == "manage-profiles" {
                if let Err(e) =
                    window_management::open_or_focus_settings_window(app, Some("profiles"))
                {
                    eprintln!("[abundio] failed to open settings window: {e}");
                }
            } else if id == "new-untitled-profile-window" {
                // Spawn a new window with a freshly-created Untitled profile.
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) =
                        window_management::create_untitled_profile_in_new_window(&handle)
                    {
                        eprintln!("[abundio] failed to open untitled profile window: {e}");
                    }
                });
            } else if let Some(profile_id) = id.strip_prefix("switch-profile:") {
                // Three cases, in priority order:
                //   1. Profile is open in THIS focused window → no-op (already
                //      showing it; the menu has it checked).
                //   2. Profile is open in ANOTHER window → focus that window
                //      instead of switching here.
                //   3. Profile is unowned → emit the existing switch event so
                //      the frontend's close-opened-workspaces confirm dialog
                //      runs and then swaps this window's profile.
                let focused_label = app
                    .webview_windows()
                    .iter()
                    .find_map(|(label, w)| {
                        w.is_focused().unwrap_or(false).then(|| label.clone())
                    });
                let owner_label = app
                    .try_state::<profile_store::ActiveProfileState>()
                    .and_then(|s| s.owner_of_profile(profile_id));
                match (owner_label, focused_label.as_deref()) {
                    (Some(owner), Some(focused)) if owner == focused => {
                        // Case 1: already active here — nothing to do.
                    }
                    (Some(owner), _) => {
                        // Case 2: another window owns it; focus that window.
                        if let Some(window) = app.get_webview_window(&owner) {
                            let _ = window.set_focus();
                        }
                    }
                    (None, _) => {
                        // Case 3: profile is unowned; do the in-window switch.
                        let _ = window_management::emit_to_one_profile_window(
                            app,
                            "switch-profile-request",
                            profile_id.to_string(),
                        );
                    }
                }
            } else if let Some(profile_id) = id.strip_prefix("open-profile-in-new-window:") {
                let handle = app.clone();
                let pid = profile_id.to_string();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = window_management::open_window_with_profile(&handle, &pid) {
                        eprintln!("[abundio] failed to open window with profile: {e}");
                    }
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            user_guide::open_docs,
            host_commands::host_call,
            host_commands::host_connect,
            host_commands::host_bind,
            hosts::hosts_list,
            hosts::hosts_add,
            hosts::hosts_remove,
            host_setup_commands::host_check,
            host_setup_commands::host_install,
            joined_commands::joined_profiles_list,
            joined_commands::joined_profile_add,
            joined_commands::joined_profile_remove,
            joined_commands::joined_profile_seen,
            joined_commands::host_join,
            joined_commands::host_attach,
            host_setup_commands::host_start,
            host_setup_commands::host_refresh_login,
            host_setup_commands::host_uninstall,
            remote_windows::remote_profile_for_window,
            remote_windows::host_connect_saved,
            remote_windows::host_request,
            remote_windows::open_remote_profile_window,
            remote_windows::ssh_prompt_answer,
            commands::pty_output_subscribe,
            commands::profile_list,
            commands::profile_create,
            commands::profile_update,
            commands::profile_delete,
            commands::profile_reorder,
            commands::set_active_profile_id,
            commands::set_settings_accelerator,
            commands::report_busy_counts,
            app_badge::report_attention_count,
            unsaved_edits::report_unsaved_files,
            commands::get_active_profile_for_window,
            commands::get_profile_ownership_map,
            commands::open_window_with_profile,
            commands::create_untitled_profile_in_new_window,
            commands::open_settings_window,
            commands::gh_list_issues,
            commands::focus_window,
            commands::fs_reveal_in_folder,
            pr_poller::pr_poller_set_config,
            pr_poller::pr_poller_refresh,
            pr_poller::pr_poller_snapshot,
            pr_poller::pr_mark_read,
            pr_poller::pr_set_repositories,
            commands::list_system_fonts,
            dev_environments::list_dev_environments,
            dev_environments::launch_dev_environment,
            window_background::window_background_set,
            system_appearance::system_reduce_transparency,
            prompt_attachments::prompt_attachment_from_clipboard,
            file_windows::file_window_open,
            file_windows::file_window_info,
            file_windows::file_window_set_view,
            file_windows::file_window_set_pdf_position,
            file_windows::file_window_set_dirty,
            file_windows::file_window_forget,
            file_windows::file_windows_dirty,
            file_windows::file_windows_save,
            file_windows::file_windows_close,
            file_windows::file_windows_restore,
            file_windows::file_windows_raise,
            file_windows::file_windows_list,
            file_windows::file_window_focus,
            updater::updater_check,
            updater::updater_download,
            updater::updater_install_now,
            updater::updater_status,
            updater::updater_set_auto_check,
            updater::updater_set_beta,
            updater::updater_release_notes,
            updater::updater_mark_version_seen,
            clipboard_image::set_clipboard_image_from_path,
            clipboard_image::clipboard_image_peek,
            clipboard_image::clipboard_is_image_paste,
            env_export::env_export_to_local_path,
            pasted_image_handoff::pasted_image_handoff,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            // Every quit route must land here. `ExitRequested` is emitted only
            // when the LAST window is destroyed (tauri-runtime-wry), which
            // Dock-icon Quit / OS shutdown never do — `[NSApp terminate:]` goes
            // straight to tao's `applicationWillTerminate`, which emits only
            // `LoopDestroyed` → `RunEvent::Exit`. Handling both is what makes
            // "installs on the next natural quit" true for all three routes.
            // See the `Quit route` entry in GLOSSARY.md and ADR-0014.
            if matches!(
                event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                on_app_exit(app_handle);
            }
        });
}

#[cfg(test)]
mod background_spawn_scan;
#[cfg(test)]
mod command_table_scan;
#[cfg(test)]
mod terminal_command_scan;

#[cfg(test)]
mod window_state_file_tests {
    #[test]
    fn the_bundle_identifier_matches_tauri_conf() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"].as_str(), Some(super::BUNDLE_IDENTIFIER));
    }
}

#[cfg(test)]
mod menu_signature_tests {
    use super::{format_menu_signature, is_valid_accelerator, owner_of, MenuInputs};
    use crate::profile_store::Profile;
    use std::collections::HashMap;

    fn profile(id: &str, name: &str) -> Profile {
        Profile {
            id: id.to_string(),
            name: name.to_string(),
            position: 0,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn inputs(profiles: &[(&str, &str)], ownership: &[(&str, &str)]) -> MenuInputs {
        MenuInputs {
            profiles: profiles.iter().map(|(id, name)| profile(id, name)).collect(),
            ownership: ownership
                .iter()
                .map(|(label, pid)| (label.to_string(), pid.to_string()))
                .collect(),
            settings_accelerator: Some(super::DEFAULT_SETTINGS_ACCELERATOR.to_string()),
        }
    }

    /// Rebinding Open settings must rebuild the menu, or the old chord stays
    /// on the Settings… item (and keeps firing it).
    #[test]
    fn settings_accelerator_changes_the_signature() {
        let a = inputs(&[("a", "Work")], &[]);
        let mut b = inputs(&[("a", "Work")], &[]);
        b.settings_accelerator = Some("Cmd+Shift+Comma".to_string());
        let mut none = inputs(&[("a", "Work")], &[]);
        none.settings_accelerator = None;
        let sa = format_menu_signature(Some("main"), &a);
        let sb = format_menu_signature(Some("main"), &b);
        let sn = format_menu_signature(Some("main"), &none);
        assert_ne!(sa, sb);
        assert_ne!(sa, sn);
        assert_ne!(sb, sn);
    }

    #[test]
    fn accepts_the_accelerators_the_frontend_produces() {
        for ok in ["Cmd+Comma", "Ctrl+Shift+Comma", "Ctrl+Alt+Up", "Cmd+F5", "Super+K", "F5", "F24"] {
            assert!(is_valid_accelerator(ok), "{ok}");
        }
    }

    #[test]
    fn refuses_malformed_accelerators() {
        for bad in [
            "",
            "K",
            "F25",
            "F0",
            "Cmd+",
            "Cmd+Cmd+K",
            "Hyper+K",
            "Cmd+,",
            "Cmd+K\n",
            "Cmd+ThisKeyNameIsFarTooLong",
            &"Cmd+".repeat(20),
        ] {
            assert!(!is_valid_accelerator(bad), "{bad:?}");
        }
    }

    /// The whole point: a repeated Focused(true) on the same window with
    /// nothing else changed must not rebuild the menu. See MenuSignature.
    #[test]
    fn identical_inputs_produce_identical_signatures() {
        let a = inputs(&[("a", "Work"), ("b", "Personal")], &[("main", "a")]);
        let b = inputs(&[("a", "Work"), ("b", "Personal")], &[("main", "a")]);
        assert_eq!(
            format_menu_signature(Some("main"), &a),
            format_menu_signature(Some("main"), &b)
        );
    }

    #[test]
    fn focused_window_change_changes_the_signature() {
        let i = inputs(&[("a", "Work")], &[("main", "a")]);
        assert_ne!(
            format_menu_signature(Some("main"), &i),
            format_menu_signature(Some("window-2"), &i)
        );
    }

    #[test]
    fn rename_changes_the_signature() {
        assert_ne!(
            format_menu_signature(Some("main"), &inputs(&[("a", "Work")], &[])),
            format_menu_signature(Some("main"), &inputs(&[("a", "Client")], &[]))
        );
    }

    #[test]
    fn reorder_changes_the_signature() {
        assert_ne!(
            format_menu_signature(
                Some("main"),
                &inputs(&[("a", "Work"), ("b", "Personal")], &[])
            ),
            format_menu_signature(
                Some("main"),
                &inputs(&[("b", "Personal"), ("a", "Work")], &[])
            )
        );
    }

    /// Ownership drives both the dimming and the "(this window)" /
    /// "(open elsewhere)" suffix in the File menu.
    #[test]
    fn ownership_change_changes_the_signature() {
        let owned_here = inputs(&[("a", "Work")], &[("main", "a")]);
        assert_ne!(
            format_menu_signature(Some("main"), &owned_here),
            format_menu_signature(
                Some("main"),
                &inputs(&[("a", "Work")], &[("window-2", "a")])
            )
        );
        assert_ne!(
            format_menu_signature(Some("main"), &owned_here),
            format_menu_signature(Some("main"), &inputs(&[("a", "Work")], &[]))
        );
    }

    /// Field boundaries must be unambiguous — a name that "absorbs" the next
    /// field would let two different profile lists share one signature and
    /// leave a stale menu on screen.
    #[test]
    fn adjacent_fields_cannot_collide() {
        assert_ne!(
            format_menu_signature(Some("main"), &inputs(&[("a", "b"), ("c", "d")], &[])),
            format_menu_signature(Some("main"), &inputs(&[("a", "bc"), ("", "d")], &[]))
        );
    }

    /// Nothing validates profile names on the way in, so the encoding has to
    /// stay injective for arbitrary text — including the control characters an
    /// earlier version of this code used as delimiters, and the digits and
    /// colons the length prefix is made of.
    #[test]
    fn control_characters_and_digits_in_names_cannot_collide() {
        for hostile in ["\u{1}", "\u{2}", "4:Work", "1:", ":", "12"] {
            assert_ne!(
                format_menu_signature(Some("main"), &inputs(&[("a", hostile), ("b", "x")], &[])),
                format_menu_signature(Some("main"), &inputs(&[("a", ""), ("b", "x")], &[])),
                "name {hostile:?} collided with the empty name"
            );
        }
    }

    /// `set_for_window` does not enforce exclusivity, so two Windows can map
    /// to one profile. Iterating the HashMap would pick an arbitrary owner and
    /// flap the signature between rebuilds — reintroducing the flicker.
    #[test]
    fn duplicate_owners_resolve_deterministically() {
        let mut ownership = HashMap::new();
        for label in ["window-9", "main", "window-2"] {
            ownership.insert(label.to_string(), "a".to_string());
        }
        assert_eq!(owner_of(&ownership, "a"), Some("main"));

        // Insertion order must not leak into the pick.
        let first = format_menu_signature(
            Some("main"),
            &inputs(&[("a", "Work")], &[("window-9", "a"), ("main", "a")]),
        );
        for _ in 0..32 {
            assert_eq!(
                first,
                format_menu_signature(
                    Some("main"),
                    &inputs(&[("a", "Work")], &[("main", "a"), ("window-9", "a")]),
                )
            );
        }
    }

    /// The "Switch Profile" checkmark comes from the focused window's own
    /// entry, not from `owner_of`. With two windows transiently on one profile,
    /// the focused one releasing it changes the checkmark while leaving every
    /// other encoded field identical — so the signature has to carry it or the
    /// rebuild is skipped and a window keeps a checkmark next to a profile it
    /// no longer shows.
    #[test]
    fn focused_window_releasing_its_profile_changes_the_signature() {
        let both = inputs(&[("a", "Work")], &[("main", "a"), ("window-2", "a")]);
        let released = inputs(&[("a", "Work")], &[("main", "a")]);
        // `owner_of` reports "main" for both, so everything else matches.
        assert_eq!(owner_of(&both.ownership, "a"), owner_of(&released.ownership, "a"));
        assert_ne!(
            format_menu_signature(Some("window-2"), &both),
            format_menu_signature(Some("window-2"), &released)
        );
    }

    /// The mirror case, and the invariant the cache actually needs: the
    /// signature tracks what `build_menu` *renders*, not the raw state. With
    /// "main" focused and owning the profile, the extra "window-2" entry
    /// changes nothing on screen — `owner_of` reports "main" either way, so the
    /// checkmark, the "(this window)" suffix and the dimming are all identical
    /// — and skipping that rebuild is correct, not a missed update.
    #[test]
    fn a_change_the_menu_cannot_show_does_not_force_a_rebuild() {
        assert_eq!(
            format_menu_signature(
                Some("main"),
                &inputs(&[("a", "Work")], &[("main", "a"), ("window-2", "a")])
            ),
            format_menu_signature(Some("main"), &inputs(&[("a", "Work")], &[("main", "a")]))
        );
    }

    #[test]
    fn unowned_profile_has_no_owner() {
        let i = inputs(&[("a", "Work")], &[("main", "b")]);
        assert_eq!(owner_of(&i.ownership, "a"), None);
    }

    #[test]
    fn the_app_and_its_core_are_one_build() {
        // An Abundio server must be this build (`host_protocol::VERSION`);
        // the release script bumps every crate.
        assert_eq!(env!("CARGO_PKG_VERSION"), abundio_core::host_protocol::VERSION);
    }
}
