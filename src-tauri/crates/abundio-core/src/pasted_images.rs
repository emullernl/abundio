//! The **Pasted image cache**: where an image pasted, dropped or attached
//! for an Agent on a remote **Host** or in a **Container workspace** is
//! saved, so the Agent can open it by path (the remote and container image
//! hand-off ADR).
//!
//! The desktop app prepares the PNG on the computer the user works on and
//! sends it here as `pasted_image_save` (its `png`, base64); the Host checks it again, picks the
//! folder and the content-hashed name itself (never a path from the
//! Window), and answers with the path the Agent sees:
//!
//! - an ordinary Workspace: `pasted-images/` under this Host's versioned
//!   root (ADR-0025);
//! - a Container workspace: `~/.abundio/pasted-images/` in the container
//!   user's home, written through `docker exec` as that user (ADR-0071).
//!
//! Like `prompt-attachments/` it is a cache, not user data: the same bytes
//! always get the same name, an existing file is never rewritten, and files
//! older than [`MAX_AGE`] are swept best-effort.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use crate::error::AbundioError;

/// The largest PNG handed off. Base64 makes it about 33.4 MiB inside the
/// request, well under the Host protocol's 64 MiB frame limit.
pub const MAX_BYTES: usize = 25 * 1024 * 1024;

/// How long a cached image survives.
pub const MAX_AGE: Duration = Duration::from_secs(60 * 60 * 24 * 14);

/// Stable error codes, matched by the Window (`src/lib/pastedImageErrors.ts`)
/// anywhere in the error text, so keep them when rewording.
pub const E_HOST: &str = "E_PASTED_IMAGE_HOST";
pub const E_CONTAINER_NOT_READY: &str = "E_PASTED_IMAGE_CONTAINER_NOT_READY";
pub const E_TOO_LARGE: &str = "E_PASTED_IMAGE_TOO_LARGE";
pub const E_UNREADABLE: &str = "E_PASTED_IMAGE_UNREADABLE";
pub const E_SAVE_FAILED: &str = "E_PASTED_IMAGE_SAVE_FAILED";

/// An error carrying one of the codes above: `CODE: reason`.
pub fn coded(code: &str, reason: impl std::fmt::Display) -> AbundioError {
    AbundioError::InvalidOperation(format!("{code}: {reason}"))
}

/// The folder on this Host.
pub fn host_dir() -> PathBuf {
    crate::app_paths::versioned_root().join("pasted-images")
}

/// The container folder under the container user's `home`.
pub fn container_dir(home: &str) -> String {
    format!("{}/.abundio/pasted-images", home.trim_end_matches('/'))
}

/// The cache name of `png`: the first 16 hex characters of its SHA-256.
pub fn file_name(png: &[u8]) -> String {
    let digest = format!("{:x}", Sha256::digest(png));
    format!("{}.png", &digest[..16])
}

/// The size rule, checked again on the Host whatever the Window did.
pub fn check(png: &[u8]) -> Result<(), AbundioError> {
    if png.is_empty() {
        return Err(coded(E_UNREADABLE, "the image is empty"));
    }
    if png.len() > MAX_BYTES {
        return Err(coded(E_TOO_LARGE, format!("the image is larger than {} MB", MAX_BYTES / (1024 * 1024))));
    }
    Ok(())
}

/// The PNG from the request's `png` (base64). The text is never echoed back.
pub fn decode(png_base64: &str) -> Result<Vec<u8>, AbundioError> {
    use base64::Engine;
    // A quick bound before decoding: base64 is 4 characters per 3 bytes.
    if png_base64.len() > MAX_BYTES.div_ceil(3) * 4 + 4 {
        return Err(coded(E_TOO_LARGE, format!("the image is larger than {} MB", MAX_BYTES / (1024 * 1024))));
    }
    let png = base64::engine::general_purpose::STANDARD
        .decode(png_base64.trim())
        .map_err(|_| coded(E_UNREADABLE, "the image data is not valid"))?;
    check(&png)?;
    Ok(png)
}

/// Save `png` in `dir` under its content-hashed name, unless a file of that
/// name is there already, and return its path. Written to a temporary file
/// of its own first and renamed into place, owner-only where the platform
/// allows.
pub fn save_in(dir: &Path, png: &[u8]) -> std::io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    let path = dir.join(file_name(png));
    if path.exists() {
        // Reused: it starts a new fourteen days, or the sweep that follows
        // this save could delete the file whose path is about to be given out.
        touch(&path);
        return Ok(path);
    }
    let nanos = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let tmp = dir.join(format!(".{}.{}.{nanos}.tmp", file_name(png), std::process::id()));
    let written = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(png)?;
        f.sync_all()?;
        drop(f);
        if path.exists() {
            // Another save of the same bytes got there first.
            let _ = fs::remove_file(&tmp);
            return Ok(());
        }
        fs::rename(&tmp, &path)
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(path)
}

/// Set `path`'s modification time to now, best-effort.
fn touch(path: &Path) {
    if let Ok(f) = fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// Remove files in `dir` older than `max_age` (by modification time), our
/// leftover temporary files included. Best-effort: a missing folder, an
/// unreadable entry or a failed delete is skipped. Returns how many went.
pub fn sweep_dir(dir: &Path, max_age: Duration) -> usize {
    let Ok(entries) = fs::read_dir(dir) else { return 0 };
    let now = SystemTime::now();
    let mut removed = 0;
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let Ok(age) = meta.modified().and_then(|m| now.duration_since(m).map_err(std::io::Error::other)) else {
            continue;
        };
        if age > max_age && fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Sweep this Host's cache: at startup (the desktop app and
/// `abundio-server run`) and during a save. Never fails.
pub fn sweep() {
    let n = sweep_dir(&host_dir(), MAX_AGE);
    if n > 0 {
        log::info!("[pasted-images] swept {n} expired image(s)");
    }
}

/// The script a container runs as its user to save the image on stdin at
/// `$1`: parents made owner-only, nothing rewritten (a reused file is
/// touched, so the sweep after it keeps it), a temporary file of
/// this process renamed into place (and removed if that fails), then the
/// folder swept of files older than fourteen days, best-effort (`find`
/// rounds an age down to whole days, so `+13` is "14 days or more").
pub const CONTAINER_SCRIPT: &str = "umask 077; d=$(dirname \"$1\"); mkdir -p \"$d\" || exit 1; \
if [ -e \"$1\" ]; then cat > /dev/null; touch \"$1\"; else t=\"$1.abundio-tmp.$$\"; \
if cat > \"$t\" && mv -f \"$t\" \"$1\"; then :; else rm -f \"$t\"; exit 1; fi; fi; \
find \"$d\" -maxdepth 1 -type f -mtime +13 -exec rm -f {} + 2>/dev/null; exit 0";

/// The container user's home as the probe printed it: empty means the
/// image's default; anything not absolute is refused.
pub fn container_home(printed: &str) -> Result<String, AbundioError> {
    let home = printed.trim();
    let home = if home.is_empty() { "/home/abundio" } else { home };
    if !home.starts_with('/') || home.contains('\n') {
        return Err(coded(E_SAVE_FAILED, "the container user's home folder is not known"));
    }
    Ok(home.to_string())
}

/// `pasted_image_save`: save the image for `workspace_id`'s Agent and answer
/// with the path it sees there.
pub fn save(containers: &crate::container::Containers, workspace_id: &str, png_base64: &str) -> Result<String, AbundioError> {
    let png = decode(png_base64)?;
    if let Some(path) = containers.save_pasted_image(workspace_id, &png)? {
        return Ok(path);
    }
    let dir = host_dir();
    let path = save_in(&dir, &png).map_err(|e| coded(E_SAVE_FAILED, e))?;
    // A long-running Host reclaims space too, not only at its start.
    sweep();
    Ok(path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("abundio-pasted-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_same_bytes_get_the_same_name() {
        assert_eq!(file_name(b"abc"), file_name(b"abc"));
        assert_ne!(file_name(b"abc"), file_name(b"abd"));
        let n = file_name(b"abc");
        assert_eq!(n.len(), 16 + 4);
        assert!(n.ends_with(".png"));
        assert!(n[..16].chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn empty_and_oversize_are_refused_with_their_codes() {
        assert!(check(&[]).unwrap_err().to_string().contains(E_UNREADABLE));
        assert!(check(&vec![0; MAX_BYTES + 1]).unwrap_err().to_string().contains(E_TOO_LARGE));
        assert!(check(&vec![0; MAX_BYTES]).is_ok());
    }

    #[test]
    fn bad_base64_is_unreadable_and_never_echoed() {
        let e = decode("not base64 !!! secret-ish").unwrap_err().to_string();
        assert!(e.contains(E_UNREADABLE), "{e}");
        assert!(!e.contains("secret-ish"), "{e}");
        assert!(decode("").unwrap_err().to_string().contains(E_UNREADABLE));
    }

    #[test]
    fn a_too_long_base64_is_refused_before_decoding() {
        let s = "A".repeat(MAX_BYTES / 3 * 4 + 100);
        assert!(decode(&s).unwrap_err().to_string().contains(E_TOO_LARGE));
    }

    #[test]
    fn a_25_mb_payload_fits_the_protocol_frame() {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD.encode(vec![7u8; MAX_BYTES]);
        let request = serde_json::json!({ "workspaceId": "w", "png": b64 });
        let len = serde_json::to_vec(&request).unwrap().len();
        assert!(len < crate::host_protocol::MAX_FRAME, "{len}");
        assert_eq!(decode(request["png"].as_str().unwrap()).unwrap().len(), MAX_BYTES);
    }

    #[test]
    fn a_save_writes_once_under_its_hashed_name() {
        let d = dir();
        let p = save_in(&d, b"png bytes").unwrap();
        assert_eq!(p, d.join(file_name(b"png bytes")));
        assert_eq!(fs::read(&p).unwrap(), b"png bytes");
        // Never rewritten: an existing file is left as it is.
        fs::write(&p, b"kept").unwrap();
        assert_eq!(save_in(&d, b"png bytes").unwrap(), p);
        assert_eq!(fs::read(&p).unwrap(), b"kept");
        // No temporary files left behind.
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let q = save_in(&d, b"other").unwrap();
            assert_eq!(fs::metadata(&q).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(&d).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_save_makes_missing_parents() {
        let d = dir().join("a").join("b");
        assert!(save_in(&d, b"x").unwrap().starts_with(&d));
    }

    #[test]
    fn the_sweep_drops_old_files_and_keeps_recent_ones() {
        let d = dir();
        let old = d.join("old.png");
        let new = d.join("new.png");
        fs::write(&old, b"o").unwrap();
        fs::write(&new, b"n").unwrap();
        let f = fs::File::options().write(true).open(&old).unwrap();
        f.set_modified(SystemTime::now() - MAX_AGE - Duration::from_secs(60)).unwrap();
        drop(f);
        assert_eq!(sweep_dir(&d, MAX_AGE), 1);
        assert!(!old.exists());
        assert!(new.exists());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_sweep_of_a_missing_folder_is_harmless() {
        assert_eq!(sweep_dir(Path::new("/nonexistent/abundio/pasted-images"), MAX_AGE), 0);
        sweep();
    }

    #[test]
    fn the_container_home_must_be_absolute() {
        assert_eq!(container_home("").unwrap(), "/home/abundio");
        assert_eq!(container_home("/home/dev\n").unwrap(), "/home/dev");
        assert!(container_home("relative").unwrap_err().to_string().contains(E_SAVE_FAILED));
        assert_eq!(container_dir("/home/dev/"), "/home/dev/.abundio/pasted-images");
    }

    #[cfg(unix)]
    #[test]
    fn the_container_script_saves_skips_and_sweeps() {
        // Run it with the real `sh` against a folder on this machine.
        let d = dir();
        let target = d.join("h/.abundio/pasted-images/x.png");
        let run = |bytes: &[u8]| {
            let mut child = std::process::Command::new("sh")
                .args(["-c", CONTAINER_SCRIPT, "sh", target.to_str().unwrap()])
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            child.stdin.take().unwrap().write_all(bytes).unwrap();
            child.wait().unwrap().success()
        };
        assert!(run(b"one"));
        assert_eq!(fs::read(&target).unwrap(), b"one");
        assert!(run(b"two"), "an existing file is skipped, not an error");
        assert_eq!(fs::read(&target).unwrap(), b"one", "never rewritten");
        let folder = target.parent().unwrap();
        assert_eq!(fs::read_dir(folder).unwrap().count(), 1, "no temporary file left");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(fs::metadata(folder).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let old = folder.join("old.png");
        fs::write(&old, b"o").unwrap();
        let f = fs::File::options().write(true).open(&old).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(60 * 60 * 24 * 20)).unwrap();
        drop(f);
        let other = folder.join("y.png");
        let mut child = std::process::Command::new("sh")
            .args(["-c", CONTAINER_SCRIPT, "sh", other.to_str().unwrap()])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(b"y").unwrap();
        assert!(child.wait().unwrap().success());
        assert!(!old.exists(), "swept on a save");
        assert!(target.exists() && other.exists());
        // An expired file handed off again is touched, not swept.
        let f = fs::File::options().write(true).open(&target).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(60 * 60 * 24 * 20)).unwrap();
        drop(f);
        assert!(run(b"one"));
        assert!(target.exists(), "a reused file survives the sweep after it");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_reused_expired_file_is_kept_by_the_sweep_after_it() {
        let d = dir();
        let p = save_in(&d, b"again").unwrap();
        let f = fs::File::options().write(true).open(&p).unwrap();
        f.set_modified(SystemTime::now() - MAX_AGE - Duration::from_secs(60)).unwrap();
        drop(f);
        assert_eq!(save_in(&d, b"again").unwrap(), p);
        assert_eq!(sweep_dir(&d, MAX_AGE), 0);
        assert!(p.exists());
        let _ = fs::remove_dir_all(&d);
    }
}
