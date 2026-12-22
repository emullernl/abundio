//! What is saved of each pane's terminal, in the pty-logs folder: the
//! **recording** of its output (`<pane>.log`), and the picture a Window saved
//! when it put the pane away (`<pane>.snapshot`), with the length the
//! recording had then (`<pane>.mark`).
//!
//! A recording belongs to one PTY at a time. The PTY's reader writes to it
//! under the lock of the PTY's screen, so **Clear Terminal** (ADR-0099) can
//! replace it in the same step as it clears that screen.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use base64::Engine;
use dashmap::DashMap;

use crate::error::AbundioError;

const MAX_LOG_SIZE: u64 = 5 * 1024 * 1024; // 5 MB

/// How long after a clear a picture is not saved: a Window may have drawn it
/// before the clear reached it. Nothing is lost meanwhile, since a pane with
/// no picture is restored from its recording.
const LATE_PICTURE: Duration = Duration::from_secs(10);

/// One PTY's recording, shared with its reader. Writes go nowhere once a
/// reset took the recording from it, or when it could not be opened.
#[derive(Clone, Default)]
pub struct Recording(Arc<Mutex<Option<(File, PathBuf)>>>);

impl Recording {
    fn lock(&self) -> MutexGuard<'_, Option<(File, PathBuf)>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Append raw output, and cut the file short when it grew too long.
    pub fn append(&self, data: &[u8]) {
        let mut open = self.lock();
        let Some((file, path)) = open.as_mut() else { return };
        let _ = file.write_all(data);
        if file.metadata().is_ok_and(|m| m.len() > MAX_LOG_SIZE) {
            truncate_log_file(path, MAX_LOG_SIZE / 2);
            if let Ok(f) = OpenOptions::new().append(true).open(&*path) {
                *file = f;
            }
        }
    }
}

pub struct Recordings {
    /// `None`: the app's own folder, looked up at each use.
    dir: Option<PathBuf>,
    /// Pane → the recording last opened for it. It outlives the PTY's entry:
    /// a killed PTY's reader can still write for a moment.
    current: Arc<DashMap<String, Recording>>,
    /// Pane → when it was last cleared or reset.
    cleared: DashMap<String, Instant>,
    late_picture: Duration,
}

impl Default for Recordings {
    fn default() -> Self {
        Self { dir: None, current: Arc::default(), cleared: DashMap::new(), late_picture: LATE_PICTURE }
    }
}

impl Recordings {
    /// Recordings in a folder of their own, for tests.
    #[cfg(test)]
    pub(crate) fn in_dir(dir: &Path, late_picture: Duration) -> Self {
        Self { dir: Some(dir.to_path_buf()), late_picture, ..Self::default() }
    }

    fn dir(&self) -> PathBuf {
        // Epoch-scoped: pane ids are carried over when a new epoch imports the
        // previous database, so a shared directory would have two builds
        // interleaving writes into the same `<paneId>.log`.
        self.dir.clone().unwrap_or_else(crate::app_paths::pty_logs_dir)
    }

    /// A pane id comes from a Window or a connected app, so it must be a plain
    /// file name: anything else could reach outside the folder.
    fn file(&self, pane: &str, kind: &str) -> Result<PathBuf, AbundioError> {
        if pane.is_empty() || pane.contains(['/', '\\', ':', '\0']) || pane.contains("..") {
            return Err(AbundioError::NotFound(format!("Pane not found: {pane}")));
        }
        Ok(self.dir().join(format!("{pane}.{kind}")))
    }

    /// The recording a new PTY of `pane` adds its output to.
    pub fn open(&self, pane: &str) -> Recording {
        let log = self.file(pane, "log").ok().and_then(|path| open_log(&path));
        let recording = Recording(Arc::new(Mutex::new(log)));
        self.current.insert(pane.to_string(), recording.clone());
        recording
    }

    /// What closes `recording`'s file, for its PTY's thread to run once the
    /// PTY ended and its reader is done.
    pub fn closer(&self, pane: &str, recording: &Recording) -> impl FnOnce() + Send + 'static {
        let (current, pane, recording) = (self.current.clone(), pane.to_string(), recording.clone());
        move || {
            current.remove_if(&pane, |_, r| Arc::ptr_eq(&r.0, &recording.0));
            *recording.lock() = None;
        }
    }

    /// **Reset Terminal**: the next PTY of `pane` starts with nothing saved.
    /// Whatever the old one still prints is written nowhere.
    pub fn start_fresh(&self, pane: &str) -> Result<(), AbundioError> {
        if let Some((_, old)) = self.current.remove(pane) {
            *old.lock() = None;
        }
        self.cleared.insert(pane.to_string(), Instant::now());
        self.delete_log(pane)
    }

    /// **Clear Terminal**: make `bytes` the whole recording of `pane`, which
    /// `recording`'s PTY goes on adding to, and remove its saved picture. The
    /// new file takes the old one's place at once, so a crash leaves one or
    /// the other. When it cannot be written (a full disk), the old one is at
    /// least deleted. An error means old text is still on disk.
    pub fn replace(&self, pane: &str, recording: &Recording, bytes: &[u8]) -> Result<(), AbundioError> {
        self.cleared.insert(pane.to_string(), Instant::now());
        let path = self.file(pane, "log")?;
        let replaced = {
            let mut open = recording.lock();
            // Closed first: Windows does not replace a file that is open.
            let was_open = open.take().is_some();
            let new = self.file(pane, "log.new")?;
            let replaced = fs::create_dir_all(self.dir())
                .and_then(|()| fs::write(&new, bytes))
                .and_then(|()| fs::rename(&new, &path))
                .or_else(|e| {
                    log::warn!("[pty] cannot replace {pane}'s recording, deleting it: {e}");
                    let _ = fs::remove_file(&new);
                    remove(&path)
                });
            if was_open {
                *open = open_log(&path);
            }
            replaced
        };
        let picture = self.remove_picture(pane);
        replaced?;
        picture
    }

    fn remove_picture(&self, pane: &str) -> Result<(), AbundioError> {
        remove(&self.file(pane, "snapshot")?)?;
        remove(&self.file(pane, "mark")?)?;
        Ok(())
    }

    /// The recording, as base64.
    pub fn read_log(&self, pane: &str) -> Result<Option<String>, AbundioError> {
        let path = self.file(pane, "log")?;
        if !path.exists() {
            return Ok(None);
        }
        let data = fs::read(&path)?;
        if data.is_empty() {
            return Ok(None);
        }
        Ok(Some(base64::engine::general_purpose::STANDARD.encode(&data)))
    }

    fn just_cleared(&self, pane: &str) -> bool {
        let recent = self.cleared.get(pane).map(|at| at.elapsed() < self.late_picture);
        if recent == Some(false) {
            self.cleared.remove_if(pane, |_, at| at.elapsed() >= self.late_picture);
        }
        recent == Some(true)
    }

    /// Save a serialized terminal (from xterm's SerializeAddon), and how long
    /// the pane's recording was then, so a restore can add what it gained
    /// after it. Ignored just after a clear, see [`LATE_PICTURE`].
    pub fn write_snapshot(&self, pane: &str, data: &str) -> Result<(), AbundioError> {
        if self.just_cleared(pane) {
            return Ok(());
        }
        fs::create_dir_all(self.dir())?;
        let log_len = fs::metadata(self.file(pane, "log")?).map(|m| m.len()).unwrap_or(0);
        fs::write(self.file(pane, "snapshot")?, data.as_bytes())?;
        fs::write(self.file(pane, "mark")?, log_len.to_string())?;
        // Cleared while it was being written.
        if self.just_cleared(pane) {
            self.remove_picture(pane)?;
        }
        Ok(())
    }

    /// Read a saved picture, with the output its pane logged after it was
    /// taken (a shell that kept running after it: a server that stopped
    /// without the app quitting, an app that crashed). `None` when there is
    /// none, or when the recording was cut short since and the picture's
    /// place in it is lost: the recording alone is then the better restore.
    pub fn read_snapshot(&self, pane: &str) -> Result<Option<String>, AbundioError> {
        let path = self.file(pane, "snapshot")?;
        if !path.exists() {
            return Ok(None);
        }
        let data = fs::read_to_string(&path)?;
        if data.is_empty() {
            return Ok(None);
        }
        let mark = fs::read_to_string(self.file(pane, "mark")?).ok().and_then(|m| m.trim().parse::<u64>().ok());
        let log = self.file(pane, "log")?;
        let modified = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).ok();
        // A shell's last words after the app quit are a second or so later.
        let stale = match (modified(&path), modified(&log)) {
            (Some(snap), Some(log)) => log.duration_since(snap).is_ok_and(|d| d > Duration::from_secs(5)),
            _ => false,
        };
        Ok(snapshot_with_tail(data, &log, mark, stale))
    }

    /// Delete everything saved of a pane.
    pub fn delete_log(&self, pane: &str) -> Result<(), AbundioError> {
        remove(&self.file(pane, "log")?)?;
        self.remove_picture(pane)
    }

    /// Remove the files that belong to no pane of `valid_pane_ids`.
    pub fn cleanup_stale_logs(&self, valid_pane_ids: &[String]) -> Result<(), AbundioError> {
        let dir = self.dir();
        if !dir.exists() {
            return Ok(());
        }
        let valid: HashSet<&str> = valid_pane_ids.iter().map(|s| s.as_str()).collect();
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if !valid.contains(stem) {
                    let _ = fs::remove_file(&path);
                }
            }
        }
        Ok(())
    }
}

fn open_log(path: &Path) -> Option<(File, PathBuf)> {
    fs::create_dir_all(path.parent()?).ok()?;
    let file = OpenOptions::new().create(true).append(true).open(path).ok()?;
    Some((file, path.to_path_buf()))
}

/// Delete a file that may not be there.
fn remove(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// A snapshot plus what the log at `log` gained after `mark` (its length
/// when the snapshot was taken). A snapshot from before marks existed is
/// taken as it is unless the log was written well after it (`stale`), when
/// the log alone is the better restore.
fn snapshot_with_tail(snapshot: String, log: &Path, mark: Option<u64>, stale: bool) -> Option<String> {
    let Some(mark) = mark else { return (!stale).then_some(snapshot) };
    let Ok(bytes) = fs::read(log) else { return Some(snapshot) };
    let len = bytes.len() as u64;
    if len < mark {
        // Cut short (`truncate_log_file`) after the snapshot.
        return None;
    }
    if len == mark {
        return Some(snapshot);
    }
    let mut out = snapshot;
    out.push_str(&String::from_utf8_lossy(&bytes[mark as usize..]));
    Some(out)
}

/// Truncate a log file by keeping only the last `keep_bytes` bytes.
fn truncate_log_file(path: &Path, keep_bytes: u64) {
    let Ok(data) = fs::read(path) else { return };
    let len = data.len() as u64;
    if len <= keep_bytes {
        return;
    }
    let start = (len - keep_bytes) as usize;
    if let Ok(mut file) = File::create(path) {
        let _ = file.write_all(&data[start..]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(r: &Recordings, pane: &str) -> Option<String> {
        fs::read_to_string(r.file(pane, "log").unwrap()).ok()
    }

    #[test]
    fn a_replaced_recording_goes_on_with_what_is_printed_after() {
        let dir = tempfile::tempdir().unwrap();
        let r = Recordings::in_dir(dir.path(), LATE_PICTURE);
        let rec = r.open("p");
        rec.append(b"secret");
        fs::write(r.file("p", "snapshot").unwrap(), "secret").unwrap();
        fs::write(r.file("p", "mark").unwrap(), "6").unwrap();
        r.replace("p", &rec, b"$ ").unwrap();
        rec.append(b"new");
        assert_eq!(text(&r, "p").as_deref(), Some("$ new"));
        assert_eq!(r.read_snapshot("p").unwrap(), None);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "nothing else is left");
    }

    #[test]
    fn a_picture_from_before_a_clear_is_not_saved_and_a_later_one_is() {
        let dir = tempfile::tempdir().unwrap();
        let r = Recordings::in_dir(dir.path(), Duration::from_millis(200));
        let rec = r.open("p");
        r.replace("p", &rec, b"$ ").unwrap();
        r.write_snapshot("p", "secret").unwrap();
        r.write_snapshot("other", "kept").unwrap();
        assert_eq!(r.read_snapshot("p").unwrap(), None);
        assert_eq!(r.read_snapshot("other").unwrap().as_deref(), Some("kept"));
        std::thread::sleep(Duration::from_millis(250));
        r.write_snapshot("p", "later").unwrap();
        assert_eq!(r.read_snapshot("p").unwrap().as_deref(), Some("later"));
    }

    #[test]
    fn a_reset_keeps_the_old_ptys_last_words_out_of_the_new_recording() {
        let dir = tempfile::tempdir().unwrap();
        let r = Recordings::in_dir(dir.path(), LATE_PICTURE);
        let old = r.open("p");
        old.append(b"old");
        r.start_fresh("p").unwrap();
        old.append(b"late");
        assert_eq!(text(&r, "p"), None);
        let new = r.open("p");
        old.append(b"later");
        new.append(b"new");
        // The old reader ends after the new PTY started.
        r.closer("p", &old)();
        assert!(r.current.contains_key("p"));
        assert_eq!(text(&r, "p").as_deref(), Some("new"));
        r.closer("p", &new)();
        assert!(r.current.is_empty());
    }

    #[test]
    fn a_pane_id_never_reaches_outside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let r = Recordings::in_dir(&dir.path().join("logs"), LATE_PICTURE);
        let outside = dir.path().join("x.log");
        fs::write(&outside, "kept").unwrap();
        for id in ["../x", "..\\x", "", "/x", "c:x", dir.path().join("x").to_str().unwrap()] {
            assert!(r.delete_log(id).is_err(), "{id:?}");
            assert!(r.write_snapshot(id, "s").is_err() && r.read_log(id).is_err() && r.start_fresh(id).is_err());
            r.open(id).append(b"no");
        }
        assert_eq!(fs::read_to_string(&outside).unwrap(), "kept");
    }

    #[test]
    fn text_that_cannot_be_removed_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let r = Recordings::in_dir(dir.path(), LATE_PICTURE);
        // A folder where the recording should be: neither replaced nor deleted.
        fs::create_dir(r.file("p", "log").unwrap()).unwrap();
        fs::write(r.file("p", "log").unwrap().join("x"), "").unwrap();
        assert!(r.replace("p", &Recording::default(), b"$ ").is_err());
    }

    #[test]
    fn a_snapshot_is_restored_with_what_its_pane_logged_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("p.log");
        fs::write(&log, b"old output\r\n").unwrap();
        let mark = Some(12);
        // Nothing since: the snapshot alone.
        assert_eq!(snapshot_with_tail("SNAP".into(), &log, mark, false).as_deref(), Some("SNAP"));
        // The shell went on after it (the server stopped, not the app).
        fs::write(&log, b"old output\r\n$ ls\r\nfile\r\n").unwrap();
        assert_eq!(snapshot_with_tail("SNAP".into(), &log, mark, false).as_deref(), Some("SNAP$ ls\r\nfile\r\n"));
        // The log was cut short since: the snapshot's place in it is lost.
        fs::write(&log, b"tail").unwrap();
        assert_eq!(snapshot_with_tail("SNAP".into(), &log, mark, false), None);
        // A snapshot from before marks, or with no log.
        assert_eq!(snapshot_with_tail("SNAP".into(), &log, None, false).as_deref(), Some("SNAP"));
        assert_eq!(snapshot_with_tail("SNAP".into(), &log, None, true), None);
        assert_eq!(snapshot_with_tail("SNAP".into(), &dir.path().join("none.log"), mark, false).as_deref(), Some("SNAP"));
    }
}
