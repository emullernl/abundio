//! Session files of one JSON object a line, read from the end: a long
//! session's file is large, and a Turn is its last part.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::Value;

use super::{Unknown, Window};

const FIRST_READ: u64 = 1024 * 1024;
/// A single Turn that writes more than this is not measured.
const MAX_READ: u64 = 512 * 1024 * 1024;
/// How long before the Turn's start a line must be to prove the read went
/// far enough back: lines of parallel work are not in strict order.
const SLACK_MS: i64 = 5 * 60_000;

pub fn rfc3339(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text).ok().map(|t| t.timestamp_millis())
}

/// `timestamp` as most Agents write it.
pub fn timestamp(v: &Value) -> Option<i64> {
    rfc3339(v.get("timestamp")?.as_str()?)
}

/// The JSON lines in `window` that contain one of `needles`. `time_of` gives
/// a line's time. A line that cannot be read fails the whole file, unless a
/// later one shows that it is from before the window.
pub fn lines_in(
    path: &Path,
    window: Window,
    needles: &[&str],
    time_of: impl Fn(&Value) -> Option<i64>,
) -> Result<Vec<Value>, Unknown> {
    let fail = |e: std::io::Error| format!("cannot read the session file: {}", e.kind());
    // Looked at before it is opened: opening a pipe would hang.
    if !std::fs::symlink_metadata(path).map_err(fail)?.is_file() {
        return Err("the session file is not a file".into());
    }
    let mut file = std::fs::File::open(path).map_err(fail)?;
    let len = file.metadata().map_err(fail)?.len();
    let mut size = FIRST_READ;
    loop {
        let start = len.saturating_sub(size);
        file.seek(SeekFrom::Start(start)).map_err(fail)?;
        let mut bytes = Vec::new();
        (&mut file).take(len - start).read_to_end(&mut bytes).map_err(fail)?;
        let mut lines: Vec<&[u8]> = bytes.split(|b| *b == b'\n').collect();
        // After the last newline: nothing, or a line still being written.
        lines.pop();
        if start > 0 && !lines.is_empty() {
            lines.remove(0);
        }
        if start == 0 || reaches_back(&lines, window.since - SLACK_MS, &time_of) {
            return pick(&lines, window, needles, &time_of);
        }
        size = next_size(size).ok_or("the Turn wrote too much to read")?;
    }
}

/// How much to read after `size` was not enough; never over [`MAX_READ`].
fn next_size(size: u64) -> Option<u64> {
    (size < MAX_READ).then(|| (size * 4).min(MAX_READ))
}

/// Whether the first lines that have a time are all from before `before`.
fn reaches_back(lines: &[&[u8]], before: i64, time_of: &impl Fn(&Value) -> Option<i64>) -> bool {
    let times: Vec<i64> =
        lines.iter().take(500).filter_map(|l| time_of(&serde_json::from_slice(l).ok()?)).take(10).collect();
    !times.is_empty() && times.iter().all(|t| *t < before)
}

fn pick(
    lines: &[&[u8]],
    window: Window,
    needles: &[&str],
    time_of: &impl Fn(&Value) -> Option<i64>,
) -> Result<Vec<Value>, Unknown> {
    let has = |line: &[u8], what: &str| line.windows(what.len()).any(|w| w == what.as_bytes());
    let mut out = Vec::new();
    let mut unreadable = false;
    for line in lines.iter().filter(|l| needles.iter().any(|n| has(l, n))) {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            unreadable = true;
            continue;
        };
        match time_of(&v) {
            Some(t) if t < window.since => unreadable = false,
            Some(t) if window.has(t) => out.push(v),
            Some(_) => {}
            None => return Err("a record without a time".into()),
        }
    }
    if unreadable {
        return Err("an unreadable line".into());
    }
    Ok(out)
}

/// The first line of a file, if it is short enough to be a header.
pub fn first_line(path: &Path) -> Option<Value> {
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(4 * FIRST_READ).read_to_end(&mut bytes).ok()?;
    serde_json::from_slice(bytes.split(|b| *b == b'\n').next()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_grows_to_the_limit_and_never_over_it() {
        let sizes: Vec<u64> = std::iter::successors(Some(FIRST_READ), |s| next_size(*s)).collect();
        assert_eq!(sizes.last(), Some(&MAX_READ));
        assert!(sizes.iter().all(|s| *s <= MAX_READ));
    }
}
