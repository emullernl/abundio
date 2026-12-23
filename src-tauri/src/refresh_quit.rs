//! Quit while a Host's login is being refreshed (ADR-0102). Its server is
//! stopped meanwhile and only this app starts it again, so quitting asks
//! first, before every other quit check.

use std::sync::atomic::{AtomicUsize, Ordering};

use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// A refresh in progress, until dropped.
pub struct Refreshing(());

impl Refreshing {
    pub fn start() -> Self {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        Refreshing(())
    }
}

impl Drop for Refreshing {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

fn running() -> bool {
    RUNNING.load(Ordering::SeqCst) > 0
}

/// Ask about a running refresh. `true` when the dialog took over the quit.
pub fn ask_first(app: &AppHandle<Wry>) -> bool {
    if !running() {
        return false;
    }
    // One dialog at a time (ADR-0016).
    if let Some(flag) = app.try_state::<crate::profile_store::QuitConfirmInFlight>() {
        let mut in_flight = flag.0.lock().unwrap();
        if *in_flight {
            return true;
        }
        *in_flight = true;
    }
    let handle = app.clone();
    app.dialog()
        .message(
            "The server on a Host is being restarted with a new login. If you quit now it stays stopped, \
             until you click Check and Start for that Host. This takes about a minute.",
        )
        .title("Quit Abundio?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Quit Anyway".into(), "Cancel".into()))
        .show(move |quit| {
            if let Some(flag) = handle.try_state::<crate::profile_store::QuitConfirmInFlight>() {
                *flag.0.lock().unwrap() = false;
            }
            if quit {
                crate::quit_after_refresh(&handle);
            }
        });
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quitting_asks_only_while_a_refresh_runs() {
        assert!(!running());
        let (a, b) = (Refreshing::start(), Refreshing::start());
        drop(a);
        assert!(running());
        drop(b);
        assert!(!running());
    }
}
