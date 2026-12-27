//! Building and starting a terminal's command, one at a time in the whole
//! process.
//!
//! `portable-pty` reads the account database with `getpwuid`, which is not
//! thread-safe: every call shares one buffer of the C library, and in musl
//! (the released Linux server) two calls at once can both free it, which
//! crashes the process. It does so whenever a `CommandBuilder` is made, and
//! again while starting one whose `HOME` is not set or whose `SHELL` cannot
//! be run. Terminals start on several threads at once (bringing Agents back
//! after a restart), so nothing else may make or start a `CommandBuilder`:
//! `terminal_command_scan.rs` in the desktop crate checks that.
//!
//! The lock is held for each call only, never between building and starting.
//! It keeps only `portable-pty`'s calls apart: any other code that reads the
//! account database must use the `_r` functions, as `nix` and `dirs` do.

use std::ffi::{OsStr, OsString};
use std::sync::{Mutex, MutexGuard};

use portable_pty::{Child, CommandBuilder, SlavePty};

use crate::error::AbundioError;

static ACCOUNT_DATABASE: Mutex<()> = Mutex::new(());

/// The lock guards no data of its own, so a panic while it was held leaves
/// nothing broken and must not stop later terminals.
fn lock() -> MutexGuard<'static, ()> {
    ACCOUNT_DATABASE.lock().unwrap_or_else(|e| e.into_inner())
}

/// `CommandBuilder::new`.
pub(crate) fn new(program: impl AsRef<OsStr>) -> CommandBuilder {
    let _held = lock();
    CommandBuilder::new(program)
}

/// `CommandBuilder::from_argv`.
pub(crate) fn from_argv(argv: Vec<OsString>) -> CommandBuilder {
    let _held = lock();
    CommandBuilder::from_argv(argv)
}

/// Start `cmd` in the terminal `slave` belongs to.
pub(crate) fn spawn(
    slave: &(dyn SlavePty + Send),
    cmd: CommandBuilder,
) -> Result<Box<dyn Child + Send + Sync>, AbundioError> {
    let _held = lock();
    slave.spawn_command(cmd).map_err(|e| AbundioError::Pty(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_while_the_lock_is_held_does_not_stop_later_commands() {
        let _ = std::thread::spawn(|| {
            let _held = lock();
            panic!("on purpose, while holding the lock");
        })
        .join();
        assert_eq!(new("later").get_argv(), &vec![OsString::from("later")]);
    }

    /// Without the lock this can crash the test process on musl. Other
    /// systems may not show it.
    #[cfg(unix)]
    #[test]
    fn many_terminals_can_start_at_the_same_time() {
        use portable_pty::{native_pty_system, PtySize};
        use std::sync::Barrier;

        const THREADS: usize = 8;
        const STARTS: usize = 5;
        const BUILDS: usize = 200;

        let begin = Barrier::new(THREADS);
        std::thread::scope(|scope| {
            for _ in 0..THREADS {
                scope.spawn(|| {
                    begin.wait();
                    for _ in 0..STARTS {
                        for _ in 0..BUILDS {
                            from_argv(vec!["true".into()]);
                        }
                        let pair = native_pty_system().openpty(PtySize::default()).unwrap();
                        let mut cmd = new("/bin/sh");
                        cmd.args(["-c", "exit 7"]);
                        // Makes the start read the account database too.
                        cmd.env_remove("HOME");
                        let mut child = spawn(&*pair.slave, cmd).unwrap();
                        assert_eq!(child.wait().unwrap().exit_code(), 7);
                    }
                });
            }
        });
    }
}
