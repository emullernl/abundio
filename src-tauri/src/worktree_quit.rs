//! Quit while a worktree is still being removed (ADR-0068). Asked before the
//! unsaved-edits and busy-work checks, with its own dialog: **Wait** quits by
//! itself once the last removal ends (then runs those checks), **Quit
//! Anyway** goes on to them now, **Cancel** stays. A removal that fails while
//! the app waits cancels the quit, so the user sees why. Only this
//! computer's removals count: a remote Host's finishes without the app.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult};

use crate::worktree_removals::{RemovalEnd, WorktreeRemovals};

pub const WAIT: &str = "Wait";
pub const QUIT_ANYWAY: &str = "Quit Anyway";

/// The user chose Wait: quit when the last removal ends.
#[derive(Default)]
pub struct QuitAfterRemovals(pub AtomicBool);

#[derive(Debug, PartialEq, Eq)]
pub enum Choice {
    Wait,
    QuitAnyway,
    Cancel,
}

/// Reads the dialog's answer; like `unsaved_edits::quit_choice`, rfd gives
/// `Yes`/`No` or the label, and anything else is Cancel.
pub fn choice(result: &MessageDialogResult) -> Choice {
    match result {
        MessageDialogResult::Yes => Choice::Wait,
        MessageDialogResult::Custom(s) if s == WAIT => Choice::Wait,
        MessageDialogResult::No => Choice::QuitAnyway,
        MessageDialogResult::Custom(s) if s == QUIT_ANYWAY => Choice::QuitAnyway,
        _ => Choice::Cancel,
    }
}

pub fn message(count: usize) -> String {
    let what = if count == 1 {
        "A worktree is still being removed.".to_string()
    } else {
        format!("{count} worktrees are still being removed.")
    };
    format!(
        "{what} Quitting now can leave a half-deleted folder. Wait quits as soon as it is done."
    )
}

/// What a removal's end means for a pending Wait: `Some(true)` quit now,
/// `Some(false)` give up the quit, `None` keep waiting.
pub fn on_end(waiting: bool, end: &RemovalEnd, left: usize) -> Option<bool> {
    if !waiting {
        return None;
    }
    if end.error.is_some() {
        return Some(false);
    }
    (left == 0).then_some(true)
}

/// Listen for removals' ends, for Wait, and close a removed worktree's File
/// windows. Once, at startup.
pub fn install(app: &AppHandle<Wry>) {
    let handle = app.clone();
    app.state::<WorktreeRemovals>().set_teardown_listener(Arc::new(move |workspace_id| {
        crate::file_windows::close_for_workspace(&handle, workspace_id);
    }));
    app.manage(QuitAfterRemovals::default());
    let handle = app.clone();
    app.state::<WorktreeRemovals>().set_end_listener(Arc::new(move |end, left| {
        let flag = handle.state::<QuitAfterRemovals>();
        let Some(quit) = on_end(flag.0.load(Ordering::SeqCst), end, left) else { return };
        // Whoever lowers the flag acts: the Wait answer may race this.
        if !flag.0.swap(false, Ordering::SeqCst) {
            return;
        }
        if quit {
            let h = handle.clone();
            let _ = handle.run_on_main_thread(move || crate::quit_checks(&h));
        } else {
            log::info!("[quit] a worktree removal failed while waiting to quit; staying open");
        }
    }));
}

/// Ask about running removals. `true` when the dialog took over the quit.
pub fn ask_first(app: &AppHandle<Wry>) -> bool {
    let Some(removals) = app.try_state::<WorktreeRemovals>() else { return false };
    let count = removals.count();
    if count == 0 {
        return false;
    }
    // One dialog at a time (ADR-0016); Cmd+Q while waiting asks again.
    if let Some(flag) = app.try_state::<crate::profile_store::QuitConfirmInFlight>() {
        let mut in_flight = flag.0.lock().unwrap();
        if *in_flight {
            return true;
        }
        *in_flight = true;
    }
    let handle = app.clone();
    app.dialog()
        .message(message(count))
        .title("Quit Abundio?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::YesNoCancelCustom(
            WAIT.to_string(),
            QUIT_ANYWAY.to_string(),
            "Cancel".to_string(),
        ))
        .show_with_result(move |result| {
            if let Some(flag) = handle.try_state::<crate::profile_store::QuitConfirmInFlight>() {
                *flag.0.lock().unwrap() = false;
            }
            let wait = handle.state::<QuitAfterRemovals>();
            match choice(&result) {
                Choice::Wait => {
                    wait.0.store(true, Ordering::SeqCst);
                    // It may have ended while the dialog was up.
                    if handle.state::<WorktreeRemovals>().count() == 0
                        && wait.0.swap(false, Ordering::SeqCst)
                    {
                        crate::quit_checks(&handle);
                    }
                }
                Choice::QuitAnyway => {
                    wait.0.store(false, Ordering::SeqCst);
                    crate::quit_checks(&handle);
                }
                Choice::Cancel => wait.0.store(false, Ordering::SeqCst),
            }
        });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end(error: Option<&str>) -> RemovalEnd {
        RemovalEnd { workspace_id: "w".into(), error: error.map(str::to_string) }
    }

    #[test]
    fn wait_quits_after_the_last_removal_and_gives_up_on_a_failure() {
        assert_eq!(on_end(false, &end(None), 0), None, "no Wait pending");
        assert_eq!(on_end(true, &end(None), 1), None, "another still runs");
        assert_eq!(on_end(true, &end(None), 0), Some(true));
        assert_eq!(on_end(true, &end(Some("EBUSY")), 1), Some(false));
        assert_eq!(on_end(true, &end(Some("EBUSY")), 0), Some(false));
    }

    #[test]
    fn reads_the_answer_safely() {
        assert_eq!(choice(&MessageDialogResult::Yes), Choice::Wait);
        assert_eq!(choice(&MessageDialogResult::Custom(WAIT.into())), Choice::Wait);
        assert_eq!(choice(&MessageDialogResult::No), Choice::QuitAnyway);
        assert_eq!(choice(&MessageDialogResult::Custom(QUIT_ANYWAY.into())), Choice::QuitAnyway);
        assert_eq!(choice(&MessageDialogResult::Cancel), Choice::Cancel);
        assert_eq!(choice(&MessageDialogResult::Ok), Choice::Cancel);
    }

    #[test]
    fn the_message_counts_the_removals() {
        assert!(message(1).starts_with("A worktree is still being removed."));
        assert!(message(3).starts_with("3 worktrees are still being removed."));
    }
}
