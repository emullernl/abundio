//! Sizing a PTY, and asking its program to draw its screen again (ADR-0099).
//!
//! Claude Code and OpenCode ignore a SIGWINCH when the size has not changed,
//! so a sure redraw is a real resize: one row less for a moment, and back.
//! It runs on a thread of its own, one per PTY at a time, and never holds a
//! lock or the PTY's thread while it waits.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use crossbeam_channel::Sender;

use crate::error::AbundioError;
use crate::pty_manager::PtyCommand;
use crate::screen::Screen;

/// How long a program gets to answer the signal, and how long the PTY stays
/// one row short: two resizes with nothing between them were ignored too.
const PAUSE: Duration = Duration::from_millis(150);

/// How to ask a program to draw its screen again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Redraw {
    /// Signal it (SIGWINCH), and resize only when it prints nothing: a resize
    /// can make Claude Code print its conversation again. Windows has no
    /// signal, so there it is always the resize.
    Gentle,
    /// Resize it.
    Full,
}

/// The size a PTY should have, and how often it changed.
#[derive(Clone, Copy)]
struct Size {
    cols: u16,
    rows: u16,
    resizes: u64,
    /// A redraw has it one row short right now, and will give it back.
    short: bool,
}

#[derive(Default)]
struct Asked {
    running: bool,
    /// A Full one was asked for while another ran, which may have been
    /// answered already.
    again: bool,
}

/// One PTY's size and redraws.
pub(crate) struct Sizer {
    tx: Sender<PtyCommand>,
    alive: Arc<AtomicBool>,
    screen: Arc<Mutex<Screen>>,
    /// Never the short size of a redraw. Held while a size is applied, so the
    /// last one set is the one the PTY keeps.
    size: Mutex<Size>,
    /// Reads of output so far.
    printed: AtomicU64,
    asked: Mutex<Asked>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Sizer {
    pub fn new(
        tx: Sender<PtyCommand>,
        alive: Arc<AtomicBool>,
        screen: Arc<Mutex<Screen>>,
        cols: u16,
        rows: u16,
    ) -> Self {
        Self {
            tx,
            alive,
            screen,
            size: Mutex::new(Size { cols, rows, resizes: 0, short: false }),
            printed: AtomicU64::new(0),
            asked: Mutex::default(),
        }
    }

    /// The PTY printed something.
    pub fn note_output(&self) {
        self.printed.fetch_add(1, Ordering::Relaxed);
    }

    /// The size it should have, as (columns, rows).
    pub fn size(&self) -> (u16, u16) {
        let size = lock(&self.size);
        (size.cols, size.rows)
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), AbundioError> {
        let mut size = lock(&self.size);
        if (cols, rows) == (size.cols, size.rows) {
            // No program hears of a size it already has, so it is no answer
            // to a redraw, and must not cut one short.
            return if size.short { Ok(()) } else { self.apply(cols, rows) };
        }
        *size = Size { cols, rows, resizes: size.resizes + 1, short: false };
        self.apply(cols, rows)
    }

    /// Size the program's terminal and the live screen together.
    fn apply(&self, cols: u16, rows: u16) -> Result<(), AbundioError> {
        if let Ok(mut screen) = self.screen.lock() {
            screen.resize(cols, rows);
        }
        self.tx.send(PtyCommand::Resize(cols, rows)).map_err(|e| AbundioError::Channel(e.to_string()))
    }

    /// Ask for a redraw, and return at once. `expect_output` is told just
    /// before the program is asked, each time: what it prints is an answer,
    /// not work.
    pub fn redraw(self: &Arc<Self>, how: Redraw, expect_output: impl Fn() + Send + 'static) {
        {
            let mut asked = lock(&self.asked);
            if asked.running {
                asked.again |= how == Redraw::Full;
                return;
            }
            asked.running = true;
        }
        let me = self.clone();
        let started = std::thread::Builder::new().name("pty-redraw".into()).spawn(move || {
            let mut how = how;
            loop {
                me.redraw_once(how, &expect_output);
                let mut asked = lock(&me.asked);
                if !std::mem::take(&mut asked.again) {
                    asked.running = false;
                    return;
                }
                how = Redraw::Full;
            }
        });
        if let Err(e) = started {
            log::warn!("[pty] cannot start a redraw: {e}");
            *lock(&self.asked) = Asked::default();
        }
    }

    fn redraw_once(&self, how: Redraw, expect_output: &impl Fn()) {
        if !self.alive.load(Ordering::Relaxed) {
            return;
        }
        let before = lock(&self.size).resizes;
        if how == Redraw::Gentle && cfg!(unix) {
            let printed = self.printed.load(Ordering::Relaxed);
            expect_output();
            let _ = self.tx.send(PtyCommand::Signal);
            std::thread::sleep(PAUSE);
            if self.printed.load(Ordering::Relaxed) != printed {
                return;
            }
        }
        {
            let mut size = lock(&self.size);
            // Resized for real meanwhile: that made it draw.
            if size.resizes != before || size.rows < 2 {
                return;
            }
            expect_output();
            size.short = true;
            let _ = self.apply(size.cols, size.rows - 1);
        }
        std::thread::sleep(PAUSE);
        let mut size = lock(&self.size);
        size.short = false;
        // A real resize during the pause already gave it its size.
        if size.resizes == before {
            expect_output();
            let _ = self.apply(size.cols, size.rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossbeam_channel::Receiver;

    fn sizer(rows: u16) -> (Arc<Sizer>, Receiver<PtyCommand>, Arc<Mutex<Screen>>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let screen = Arc::new(Mutex::new(Screen::new(80, rows, 100)));
        (Arc::new(Sizer::new(tx, Arc::new(AtomicBool::new(true)), screen.clone(), 80, rows)), rx, screen)
    }

    fn next(rx: &Receiver<PtyCommand>) -> String {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(PtyCommand::Resize(c, r)) => format!("{c}x{r}"),
            Ok(PtyCommand::Signal) => "signal".into(),
            Ok(_) => "other".into(),
            Err(_) => "nothing".into(),
        }
    }

    fn done(s: &Sizer) {
        for _ in 0..500 {
            if !lock(&s.asked).running {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the redraw never ended");
    }

    #[test]
    fn a_full_redraw_takes_a_row_and_gives_it_back() {
        let (s, rx, _) = sizer(24);
        let told = Arc::new(AtomicU64::new(0));
        let t = told.clone();
        s.redraw(Redraw::Full, move || {
            t.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!((next(&rx), next(&rx)), ("80x23".into(), "80x24".into()));
        done(&s);
        assert_eq!(told.load(Ordering::Relaxed), 2, "both resizes make it print");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_real_resize_during_a_redraw_wins() {
        let (s, rx, _) = sizer(24);
        s.redraw(Redraw::Full, || {});
        assert_eq!(next(&rx), "80x23");
        s.resize(100, 30).unwrap();
        assert_eq!(next(&rx), "100x30");
        done(&s);
        assert!(rx.try_recv().is_err(), "not undone");
    }

    /// A second Window attaching sends the size the PTY already has.
    #[test]
    fn a_resize_to_the_same_size_does_not_cut_a_redraw_short() {
        let (s, rx, _) = sizer(24);
        s.redraw(Redraw::Full, || {});
        assert_eq!(next(&rx), "80x23");
        s.resize(80, 24).unwrap();
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err(), "still short");
        assert_eq!(next(&rx), "80x24");
        done(&s);
        assert!(rx.try_recv().is_err());
        s.resize(80, 24).unwrap();
        assert_eq!(next(&rx), "80x24");
    }

    #[cfg(unix)]
    #[test]
    fn a_gentle_redraw_resizes_only_a_program_that_does_not_answer() {
        let (s, rx, _) = sizer(24);
        s.redraw(Redraw::Gentle, || {});
        assert_eq!(next(&rx), "signal");
        s.note_output();
        done(&s);
        assert!(rx.try_recv().is_err(), "it answered");
        s.redraw(Redraw::Gentle, || {});
        assert_eq!((next(&rx), next(&rx), next(&rx)), ("signal".into(), "80x23".into(), "80x24".into()));
    }

    #[test]
    fn one_redraw_at_a_time_and_a_full_one_asked_meanwhile_follows() {
        let (s, rx, _) = sizer(24);
        s.redraw(Redraw::Full, || {});
        assert_eq!(next(&rx), "80x23");
        s.redraw(Redraw::Gentle, || {});
        s.redraw(Redraw::Full, || {});
        s.redraw(Redraw::Full, || {});
        assert_eq!((next(&rx), next(&rx), next(&rx)), ("80x24".into(), "80x23".into(), "80x24".into()));
        done(&s);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_terminal_of_one_row_or_an_ended_one_is_left_alone() {
        let (s, rx, _) = sizer(1);
        s.redraw(Redraw::Full, || {});
        done(&s);
        assert!(rx.try_recv().is_err());
        let (s, rx, _) = sizer(24);
        s.alive.store(false, Ordering::Relaxed);
        s.redraw(Redraw::Full, || {});
        done(&s);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn the_live_screen_is_resized_along_and_keeps_its_text() {
        let (s, rx, screen) = sizer(2);
        screen.lock().unwrap().feed(b"1\r\n2\r\n3");
        s.redraw(Redraw::Full, || {});
        assert_eq!(next(&rx), "80x1");
        assert_eq!(screen.lock().unwrap().read(true, None), vec!["3"]);
        next(&rx);
        done(&s);
        assert_eq!(screen.lock().unwrap().read(true, None), vec!["2", "3"]);
        assert_eq!(screen.lock().unwrap().read(false, None), vec!["1", "2", "3"]);
    }
}
