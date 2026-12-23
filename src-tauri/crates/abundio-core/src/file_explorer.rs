use base64::Engine;
use ignore::WalkBuilder;
use serde::Serialize;
use std::fs;
use std::fs::OpenOptions;
use std::io;
use std::path::Path;

use crate::error::AbundioError;

const MAX_FILE_SIZE: u64 = 5 * 1024 * 1024; // 5 MB
/// PDFs are often bigger than other files a pane shows (manuals, specs), and
/// are still read whole, as base64 (docs/plans/pdf-viewer.md).
pub const MAX_PDF_SIZE: u64 = 50 * 1024 * 1024; // 50 MB
const DEFAULT_MAX_FILES: usize = 50_000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirEntry {
	pub name: String,
	pub path: String,
	pub is_dir: bool,
	pub is_symlink: bool,
	pub size: u64,
	pub extension: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
	pub name: String,
	pub path: String,
	pub relative_path: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileContent {
	pub file_type: String, // "text" | "image" | "pdf" | "binary"
	pub content: Option<String>,
	pub mime: Option<String>,
	pub size: u64,
}

/// Image extensions and their MIME types. Shared with the frontend's
/// `src/lib/fileWindowKind.ts`; a test in `file_windows.rs` checks they match.
pub const IMAGE_MIMES: &[(&str, &str)] = &[
	("png", "image/png"),
	("jpg", "image/jpeg"),
	("jpeg", "image/jpeg"),
	("gif", "image/gif"),
	("webp", "image/webp"),
	("svg", "image/svg+xml"),
	("ico", "image/x-icon"),
	("bmp", "image/bmp"),
];

/// Extensions read as binary without looking at the bytes. Shared with the
/// frontend like `IMAGE_MIMES`.
pub const BINARY_EXTS: &[&str] = &[
	"exe", "o", "so", "dylib", "a", "wasm", "zip", "tar", "gz", "bz2", "xz", "7z", "rar", "pdf",
	"doc", "docx", "xls", "xlsx", "ppt", "pptx", "class", "pyc", "pyo", "dll", "lib", "bin",
	"dat", "db", "sqlite", "sqlite3", "ttf", "otf", "woff", "woff2", "eot", "mp3", "mp4", "avi",
	"mov", "mkv", "flac", "wav", "ogg", "jar",
];

fn extension_to_mime(ext: &str) -> Option<&'static str> {
	IMAGE_MIMES.iter().find(|(e, _)| *e == ext).map(|(_, m)| *m)
}

pub fn is_image_ext(ext: &str) -> bool {
	extension_to_mime(ext).is_some()
}

/// A PDF, shown by the app's own viewer. `pdf` is also in `BINARY_EXTS`, so
/// anything that skips binary files (search) still skips it.
pub fn is_pdf_ext(ext: &str) -> bool {
	ext == "pdf"
}

pub fn is_binary_ext(ext: &str) -> bool {
	BINARY_EXTS.contains(&ext)
}

fn has_null_bytes(data: &[u8]) -> bool {
	data.iter().any(|&b| b == 0)
}

/// The home folder of whoever runs this backend: on a Host, where its
/// folder picker starts (docs/plans/remote-hosts.md phase 10).
pub fn fs_home_dir() -> Result<String, AbundioError> {
	std::env::var_os("HOME")
		.or_else(|| std::env::var_os("USERPROFILE"))
		.map(|h| h.to_string_lossy().into_owned())
		.ok_or_else(|| AbundioError::NotFound("no home folder".into()))
}

/// The tops of the folder tree, for the **Folder picker**: every drive on
/// Windows (`C:\`, `D:\`…), `/` elsewhere. Windows asks the drive bitmask,
/// which touches no disk, so an empty card reader or a lost network drive
/// cannot stall it.
pub fn fs_roots() -> Result<Vec<String>, AbundioError> {
	#[cfg(windows)]
	{
		#[link(name = "kernel32")]
		extern "system" {
			fn GetLogicalDrives() -> u32;
		}
		// SAFETY: no arguments, no pointers; returns 0 only on failure.
		let mask = unsafe { GetLogicalDrives() };
		if mask == 0 {
			return Err(AbundioError::Io(io::Error::last_os_error()));
		}
		Ok(drive_roots(mask))
	}
	#[cfg(not(windows))]
	{
		Ok(vec!["/".to_string()])
	}
}

/// `C:\`-style roots for each bit set in a `GetLogicalDrives` mask (bit 0 = A).
#[cfg_attr(not(windows), allow(dead_code))]
fn drive_roots(mask: u32) -> Vec<String> {
	(0..26u8)
		.filter(|i| mask & (1 << i) != 0)
		.map(|i| format!("{}:\\", (b'A' + i) as char))
		.collect()
}

pub fn fs_list_dir(path: String) -> Result<Vec<DirEntry>, AbundioError> {
	let dir = Path::new(&path);
	let mut entries = Vec::new();

	for entry in fs::read_dir(dir)? {
		let entry = entry?;
		let name = entry.file_name().to_string_lossy().to_string();

		let file_type = entry.file_type()?;
		let metadata = entry.metadata()?;
		let ext = Path::new(&name)
			.extension()
			.map(|e| e.to_string_lossy().to_lowercase());

		entries.push(DirEntry {
			name,
			path: entry.path().to_string_lossy().to_string(),
			is_dir: file_type.is_dir(),
			is_symlink: file_type.is_symlink(),
			size: metadata.len(),
			extension: ext,
		});
	}

	// Sort: directories first, then alphabetical (case-insensitive)
	entries.sort_by(|a, b| {
		b.is_dir
			.cmp(&a.is_dir)
			.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
	});

	Ok(entries)
}

pub fn fs_read_file(path: String) -> Result<FileContent, AbundioError> {
	let file_path = Path::new(&path);
	let metadata = fs::metadata(file_path)?;
	let size = metadata.len();

	// Check executable bit (Unix only — Windows has no permission bits)
	#[cfg(unix)]
	{
		use std::os::unix::fs::PermissionsExt;
		let perms = metadata.permissions();
		if perms.mode() & 0o111 != 0 && !metadata.is_dir() {
			let ext = file_path
				.extension()
				.map(|e| e.to_string_lossy().to_lowercase())
				.unwrap_or_default();

			// A PDF with the executable bit (common on FAT and NTFS mounts)
			// is still a PDF.
			// So is a `.env`, which counts as having no extension; its bytes are
			// still checked below.
			let is_env = file_path.file_name().is_some_and(|n| n == ".env");
			if (ext.is_empty() && !is_env) || (is_binary_ext(&ext) && !is_pdf_ext(&ext)) {
				return Ok(FileContent {
					file_type: "binary".to_string(),
					content: None,
					mime: None,
					size,
				});
			}
		}
	}

	let ext = file_path
		.extension()
		.map(|e| e.to_string_lossy().to_lowercase())
		.unwrap_or_default();

	// Image files
	if is_image_ext(&ext) {
		if size > MAX_FILE_SIZE {
			return Ok(FileContent {
				file_type: "binary".to_string(),
				content: None,
				mime: None,
				size,
			});
		}
		let bytes = fs::read(file_path)?;
		let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
		return Ok(FileContent {
			file_type: "image".to_string(),
			content: Some(b64),
			mime: Some(extension_to_mime(&ext).unwrap_or("application/octet-stream").to_string()),
			size,
		});
	}

	// PDFs, before the binary check that also lists them
	if is_pdf_ext(&ext) {
		if size > MAX_PDF_SIZE {
			return Ok(FileContent {
				file_type: "binary".to_string(),
				content: None,
				mime: None,
				size,
			});
		}
		let bytes = fs::read(file_path)?;
		return Ok(FileContent {
			file_type: "pdf".to_string(),
			content: Some(base64::engine::general_purpose::STANDARD.encode(&bytes)),
			mime: Some("application/pdf".to_string()),
			size,
		});
	}

	// Known binary extensions
	if is_binary_ext(&ext) {
		return Ok(FileContent {
			file_type: "binary".to_string(),
			content: None,
			mime: None,
			size,
		});
	}

	// Size guard for text files
	if size > MAX_FILE_SIZE {
		return Ok(FileContent {
			file_type: "binary".to_string(),
			content: None,
			mime: None,
			size,
		});
	}

	// Try reading as text — check for null bytes in first 8KB
	let bytes = fs::read(file_path)?;
	let check_len = bytes.len().min(8192);
	if has_null_bytes(&bytes[..check_len]) {
		return Ok(FileContent {
			file_type: "binary".to_string(),
			content: None,
			mime: None,
			size,
		});
	}

	let text = String::from_utf8_lossy(&bytes).to_string();
	Ok(FileContent {
		file_type: "text".to_string(),
		content: Some(text),
		mime: None,
		size,
	})
}

pub fn fs_write_file(path: String, content: String) -> Result<(), AbundioError> {
	fs::write(&path, content)?;
	Ok(())
}

/// What each dropped path is (**File open drop**): `"file"`, `"dir"` or
/// `"missing"`, in the order given, so folders can be skipped before
/// anything opens. Symlinks are followed, as opening would.
pub fn fs_path_kinds(paths: Vec<String>) -> Result<Vec<String>, AbundioError> {
	Ok(paths
		.iter()
		.map(|p| match fs::metadata(p) {
			Ok(m) if m.is_dir() => "dir",
			Ok(_) => "file",
			Err(_) => "missing",
		})
		.map(str::to_string)
		.collect())
}

pub fn fs_file_exists(path: String) -> Result<bool, AbundioError> {
	Ok(Path::new(&path).exists())
}

pub fn fs_list_files(
	root_path: String,
	max_files: Option<usize>,
) -> Result<Vec<FileEntry>, AbundioError> {
	let max = max_files.unwrap_or(DEFAULT_MAX_FILES);
	list_files_inner(&root_path, max)
}

fn list_files_inner(root_path: &str, max_files: usize) -> Result<Vec<FileEntry>, AbundioError> {
	let root = Path::new(root_path);
	let walker = WalkBuilder::new(root)
		.hidden(true)
		.git_ignore(true)
		.git_global(true)
		.git_exclude(true)
		.build();

	let mut out = Vec::new();
	for entry in walker {
		if out.len() >= max_files {
			break;
		}
		let entry = match entry {
			Ok(e) => e,
			Err(_) => continue,
		};
		if !entry.file_type().map_or(false, |ft| ft.is_file()) {
			continue;
		}
		let path = entry.path();
		let rel = path.strip_prefix(root).unwrap_or(path);
		let relative_path = rel.to_string_lossy().to_string();
		let name = path
			.file_name()
			.map(|n| n.to_string_lossy().to_string())
			.unwrap_or_default();
		out.push(FileEntry {
			name,
			path: path.to_string_lossy().to_string(),
			relative_path,
		});
	}
	Ok(out)
}

/// Walk the workspace tree and return every file's absolute path as a flat list,
/// suitable for building an in-memory index. Mirrors the `file_watcher` ignore
/// set (skip `node_modules`, `target`, `.git`, `.DS_Store`) but otherwise
/// includes everything — hidden files like `.env` or `.github/workflows/*.yml`
/// are returned, unlike `fs_list_files` which honours `.gitignore` and skips
/// hidden entries. The terminal-file-link feature uses this to decide whether
/// a path mentioned in a PTY's output should become a clickable link.
///
/// Capped at `DEFAULT_MAX_FILES`. A workspace rooted at `$HOME` or a huge
/// monorepo would otherwise serialize millions of strings over IPC and pin
/// each one in a JS `Set`; once the cap is hit, the link provider just
/// returns no link for paths past the boundary (graceful degradation —
/// hover stays silent rather than slowly OOM-ing the renderer).
pub fn fs_index_workspace_files(
	root_path: String,
) -> Result<Vec<String>, AbundioError> {
	index_workspace_files_inner(&root_path, DEFAULT_MAX_FILES)
}

fn index_workspace_files_inner(
	root_path: &str,
	max_files: usize,
) -> Result<Vec<String>, AbundioError> {
	let root = Path::new(root_path);
	let walker = WalkBuilder::new(root)
		.hidden(false)
		.git_ignore(false)
		.git_global(false)
		.git_exclude(false)
		.ignore(false)
		.parents(false)
		.filter_entry(|entry| {
			let name = match entry.file_name().to_str() {
				Some(n) => n,
				None => return true,
			};
			!matches!(name, "node_modules" | "target" | ".git" | ".DS_Store")
		})
		.build();

	let mut out = Vec::new();
	let mut truncated = false;
	for entry in walker {
		if out.len() >= max_files {
			truncated = true;
			break;
		}
		let entry = match entry {
			Ok(e) => e,
			Err(_) => continue,
		};
		if !entry.file_type().map_or(false, |ft| ft.is_file()) {
			continue;
		}
		out.push(entry.path().to_string_lossy().to_string());
	}
	if truncated {
		eprintln!(
			"[abundio:fs_index_workspace_files] reached {} file cap at {} — terminal file links will be partial",
			max_files, root_path
		);
	}
	Ok(out)
}

pub fn fs_create_file(path: String) -> Result<(), AbundioError> {
    if Path::new(&path).exists() {
        return Err(AbundioError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("file already exists: {}", path),
        )));
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    Ok(())
}

pub fn fs_create_folder(path: String) -> Result<(), AbundioError> {
    if Path::new(&path).exists() {
        return Err(AbundioError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("folder already exists: {}", path),
        )));
    }
    fs::create_dir(&path)?;
    Ok(())
}

pub fn fs_rename(from: String, to: String) -> Result<(), AbundioError> {
    let from_path = Path::new(&from);
    let to_path = Path::new(&to);

    // Allow case-only renames (e.g. "Foo.ts" → "foo.ts" on macOS APFS).
    // On case-insensitive filesystems, `to_path.exists()` returns true even
    // when the only difference is case, so we skip the exists check in that case.
    let is_case_only = from.to_lowercase() == to.to_lowercase();
    if !is_case_only && to_path.exists() {
        return Err(AbundioError::Io(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("target already exists: {}", to),
        )));
    }

    if is_case_only && from_path.exists() {
        // Two-step rename to work around case-insensitive filesystems.
        let mut tmp = to.clone();
        tmp.push_str(".__abundio_tmp");
        fs::rename(&from, &tmp)?;
        fs::rename(&tmp, &to)?;
    } else {
        fs::rename(&from, &to)?;
    }
    Ok(())
}

pub fn fs_delete(path: String) -> Result<(), AbundioError> {
    // Use symlink_metadata to avoid following symlinks.
    let meta = fs::symlink_metadata(&path)?;
    if meta.file_type().is_dir() {
        fs::remove_dir_all(&path)?;
    } else {
        fs::remove_file(&path)?;
    }
    Ok(())
}


#[cfg(test)]
mod tests {
	#[test]
	fn drive_roots_reads_the_mask() {
		assert_eq!(super::drive_roots(0b1101), vec!["A:\\", "C:\\", "D:\\"]);
		assert!(super::drive_roots(0).is_empty());
		assert_eq!(super::drive_roots(1 << 25), vec!["Z:\\"]);
	}

	#[cfg(not(windows))]
	#[test]
	fn fs_roots_is_slash_off_windows() {
		assert_eq!(super::fs_roots().unwrap(), vec!["/"]);
	}

	use super::*;

	#[test]
	fn extension_to_mime_known() {
		assert_eq!(extension_to_mime("png"), Some("image/png"));
		assert_eq!(extension_to_mime("jpg"), Some("image/jpeg"));
		assert_eq!(extension_to_mime("jpeg"), Some("image/jpeg"));
		assert_eq!(extension_to_mime("gif"), Some("image/gif"));
		assert_eq!(extension_to_mime("webp"), Some("image/webp"));
		assert_eq!(extension_to_mime("svg"), Some("image/svg+xml"));
		assert_eq!(extension_to_mime("ico"), Some("image/x-icon"));
		assert_eq!(extension_to_mime("bmp"), Some("image/bmp"));
	}

	#[test]
	fn extension_to_mime_unknown() {
		assert_eq!(extension_to_mime("txt"), None);
		assert_eq!(extension_to_mime("rs"), None);
		assert_eq!(extension_to_mime("pdf"), None);
	}

	#[test]
	fn is_image_ext_true() {
		for ext in &["png", "jpg", "jpeg", "gif", "webp", "svg", "ico", "bmp"] {
			assert!(is_image_ext(ext), "{} should be image", ext);
		}
	}

	#[test]
	fn is_image_ext_false() {
		assert!(!is_image_ext("txt"));
		assert!(!is_image_ext("pdf"));
		assert!(!is_image_ext("rs"));
	}

	#[test]
	fn is_binary_ext_true() {
		for ext in &["exe", "zip", "pdf", "wasm", "sqlite3", "jar", "dll", "mp3"] {
			assert!(is_binary_ext(ext), "{} should be binary", ext);
		}
	}

	#[test]
	fn is_binary_ext_false() {
		assert!(!is_binary_ext("txt"));
		assert!(!is_binary_ext("rs"));
		assert!(!is_binary_ext("js"));
		assert!(!is_binary_ext("html"));
	}

	#[test]
	fn has_null_bytes_true() {
		assert!(has_null_bytes(b"hel\0lo"));
		assert!(has_null_bytes(&[0u8]));
	}

	#[test]
	fn has_null_bytes_false() {
		assert!(!has_null_bytes(b"hello"));
		assert!(!has_null_bytes(b""));
	}

	#[test]
	fn a_pdf_is_read_as_pdf() {
		let tmp = tempfile::TempDir::new().unwrap();
		let path = tmp.path().join("Doc.PDF");
		fs::write(&path, b"%PDF-1.7\n\0binary").unwrap();
		let read = fs_read_file(path.to_string_lossy().into_owned()).unwrap();
		assert_eq!(read.file_type, "pdf");
		assert_eq!(read.mime.as_deref(), Some("application/pdf"));
		let bytes = base64::engine::general_purpose::STANDARD
			.decode(read.content.unwrap())
			.unwrap();
		assert_eq!(bytes, b"%PDF-1.7\n\0binary");
		// Search still treats it as binary.
		assert!(is_binary_ext("pdf"));
	}

	#[test]
	fn a_pdf_over_the_limit_is_binary() {
		let tmp = tempfile::TempDir::new().unwrap();
		let path = tmp.path().join("big.pdf");
		let f = fs::File::create(&path).unwrap();
		f.set_len(MAX_PDF_SIZE + 1).unwrap();
		let read = fs_read_file(path.to_string_lossy().into_owned()).unwrap();
		assert_eq!(read.file_type, "binary");
		assert!(read.content.is_none());
	}

	#[cfg(unix)]
	#[test]
	fn an_executable_pdf_is_still_a_pdf() {
		use std::os::unix::fs::PermissionsExt;
		let tmp = tempfile::TempDir::new().unwrap();
		let path = tmp.path().join("x.pdf");
		fs::write(&path, b"%PDF-1.4").unwrap();
		fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
		let read = fs_read_file(path.to_string_lossy().into_owned()).unwrap();
		assert_eq!(read.file_type, "pdf");
	}

	fn make_file(dir: &Path, rel: &str, body: &str) {
		let full = dir.join(rel);
		if let Some(parent) = full.parent() {
			fs::create_dir_all(parent).unwrap();
		}
		fs::write(full, body).unwrap();
	}

	#[test]
	fn list_files_returns_all_plain_files() {
		let tmp = tempfile::TempDir::new().unwrap();
		make_file(tmp.path(), "a.txt", "a");
		make_file(tmp.path(), "sub/b.txt", "b");
		make_file(tmp.path(), "sub/nested/c.txt", "c");

		let files = list_files_inner(tmp.path().to_str().unwrap(), 100).unwrap();
		let rels: Vec<String> = files.iter().map(|f| f.relative_path.clone()).collect();
		assert_eq!(rels.len(), 3);
		assert!(rels.iter().any(|r| r == "a.txt"));
		assert!(rels.iter().any(|r| r.ends_with("b.txt") && r.contains("sub")));
		assert!(rels.iter().any(|r| r.ends_with("c.txt")));
	}

	#[test]
	fn list_files_respects_gitignore() {
		let tmp = tempfile::TempDir::new().unwrap();
		// WalkBuilder only applies gitignore inside a git repo, so mark it as one.
		fs::create_dir_all(tmp.path().join(".git")).unwrap();
		make_file(tmp.path(), ".gitignore", "ignored.txt\nbuild/\n");
		make_file(tmp.path(), "kept.txt", "k");
		make_file(tmp.path(), "ignored.txt", "x");
		make_file(tmp.path(), "build/out.txt", "x");

		let files = list_files_inner(tmp.path().to_str().unwrap(), 100).unwrap();
		let rels: Vec<String> = files.iter().map(|f| f.relative_path.clone()).collect();
		assert!(rels.iter().any(|r| r == "kept.txt"));
		assert!(!rels.iter().any(|r| r == "ignored.txt"));
		assert!(!rels.iter().any(|r| r.starts_with("build")));
	}

	#[test]
	fn list_files_skips_hidden_and_git_dir() {
		let tmp = tempfile::TempDir::new().unwrap();
		fs::create_dir_all(tmp.path().join(".git")).unwrap();
		make_file(tmp.path(), ".git/HEAD", "ref: refs/heads/main");
		make_file(tmp.path(), ".env", "SECRET=1");
		make_file(tmp.path(), "visible.txt", "v");

		let files = list_files_inner(tmp.path().to_str().unwrap(), 100).unwrap();
		let rels: Vec<String> = files.iter().map(|f| f.relative_path.clone()).collect();
		assert!(rels.iter().any(|r| r == "visible.txt"));
		assert!(!rels.iter().any(|r| r.starts_with(".git")));
		assert!(!rels.iter().any(|r| r == ".env"));
	}

	#[test]
	fn list_files_respects_max_cap() {
		let tmp = tempfile::TempDir::new().unwrap();
		for i in 0..20 {
			make_file(tmp.path(), &format!("f{}.txt", i), "x");
		}
		let files = list_files_inner(tmp.path().to_str().unwrap(), 5).unwrap();
		assert_eq!(files.len(), 5);
	}

	#[test]
	fn index_workspace_files_includes_hidden_and_skips_watcher_ignores() {
		let tmp = tempfile::TempDir::new().unwrap();
		// gitignore + .git so a regular walker would respect them — the index
		// walker must NOT, except for the watcher-aligned set.
		fs::create_dir_all(tmp.path().join(".git")).unwrap();
		make_file(tmp.path(), ".git/HEAD", "ref");
		make_file(tmp.path(), ".gitignore", "ignored.txt\n");
		make_file(tmp.path(), ".env", "X=1");
		make_file(tmp.path(), "ignored.txt", "x");
		make_file(tmp.path(), "kept.txt", "k");
		make_file(tmp.path(), "node_modules/dep/index.js", "x");
		make_file(tmp.path(), "target/debug/build", "x");
		make_file(tmp.path(), ".DS_Store", "x");
		make_file(tmp.path(), "src/main.rs", "x");

		let paths = index_workspace_files_inner(tmp.path().to_str().unwrap(), DEFAULT_MAX_FILES).unwrap();

		// Hidden files like .env are included — terminal links must reach them
		assert!(paths.iter().any(|p| p.ends_with("/.env")), "{:?}", paths);
		// .gitignored entries are NOT skipped (the walker doesn't honour .gitignore)
		assert!(paths.iter().any(|p| p.ends_with("/ignored.txt")));
		// Watcher's ignore set IS skipped
		assert!(!paths.iter().any(|p| p.contains("/node_modules/")));
		assert!(!paths.iter().any(|p| p.contains("/target/")));
		assert!(!paths.iter().any(|p| p.contains("/.git/")));
		assert!(!paths.iter().any(|p| p.ends_with("/.DS_Store")));
		// Normal files come through
		assert!(paths.iter().any(|p| p.ends_with("/kept.txt")));
		assert!(paths.iter().any(|p| p.ends_with("/src/main.rs")));
	}

	#[test]
	fn index_workspace_files_returns_absolute_paths() {
		let tmp = tempfile::TempDir::new().unwrap();
		make_file(tmp.path(), "a.txt", "a");
		let paths = index_workspace_files_inner(tmp.path().to_str().unwrap(), DEFAULT_MAX_FILES).unwrap();
		assert!(paths.iter().all(|p| Path::new(p).is_absolute()));
	}

	#[test]
	fn index_workspace_files_respects_max_cap() {
		let tmp = tempfile::TempDir::new().unwrap();
		for i in 0..30 {
			make_file(tmp.path(), &format!("f{}.txt", i), "x");
		}
		let paths = index_workspace_files_inner(tmp.path().to_str().unwrap(), 10).unwrap();
		assert_eq!(paths.len(), 10);
	}

	#[test]
	fn list_files_relative_path_is_relative() {
		let tmp = tempfile::TempDir::new().unwrap();
		make_file(tmp.path(), "dir/x.txt", "x");
		let files = list_files_inner(tmp.path().to_str().unwrap(), 100).unwrap();
		let entry = files.iter().find(|f| f.name == "x.txt").unwrap();
		assert!(entry.path.contains("x.txt"));
		assert!(!entry.relative_path.starts_with('/'));
		assert!(entry.relative_path.contains("x.txt"));
	}

	// ── fs_create_file tests ──

	#[test]
	fn create_file_creates_empty_file() {
		let tmp = tempfile::TempDir::new().unwrap();
		let path = tmp.path().join("new.txt").to_string_lossy().to_string();
		fs_create_file(path.clone()).unwrap();
		assert!(Path::new(&path).exists());
		assert_eq!(fs::read_to_string(&path).unwrap(), "");
	}

	#[test]
	fn create_file_rejects_existing() {
		let tmp = tempfile::TempDir::new().unwrap();
		let path = tmp.path().join("existing.txt").to_string_lossy().to_string();
		fs::write(&path, "content").unwrap();
		let result = fs_create_file(path);
		assert!(result.is_err());
	}

	#[test]
	fn create_file_rejects_under_missing_parent() {
		let tmp = tempfile::TempDir::new().unwrap();
		let path = tmp
			.path()
			.join("missing_dir/new.txt")
			.to_string_lossy()
			.to_string();
		let result = fs_create_file(path);
		assert!(result.is_err());
	}

	// ── fs_create_folder tests ──

	#[test]
	fn create_folder_creates_dir() {
		let tmp = tempfile::TempDir::new().unwrap();
		let path = tmp.path().join("newdir").to_string_lossy().to_string();
		fs_create_folder(path.clone()).unwrap();
		assert!(Path::new(&path).is_dir());
	}

	#[test]
	fn create_folder_rejects_existing() {
		let tmp = tempfile::TempDir::new().unwrap();
		let path = tmp.path().join("existing").to_string_lossy().to_string();
		fs::create_dir(&path).unwrap();
		let result = fs_create_folder(path);
		assert!(result.is_err());
	}

	// ── fs_rename tests ──

	#[test]
	fn rename_file_moves_content() {
		let tmp = tempfile::TempDir::new().unwrap();
		let from = tmp.path().join("old.txt").to_string_lossy().to_string();
		let to = tmp.path().join("new.txt").to_string_lossy().to_string();
		fs::write(&from, "hello").unwrap();
		fs_rename(from.clone(), to.clone()).unwrap();
		assert!(!Path::new(&from).exists());
		assert_eq!(fs::read_to_string(&to).unwrap(), "hello");
	}

	#[test]
	fn rename_folder_with_contents() {
		let tmp = tempfile::TempDir::new().unwrap();
		let from_dir = tmp.path().join("oldfolder");
		let to_dir = tmp.path().join("newfolder");
		fs::create_dir(&from_dir).unwrap();
		fs::write(from_dir.join("child.txt"), "data").unwrap();
		fs_rename(
			from_dir.to_string_lossy().to_string(),
			to_dir.to_string_lossy().to_string(),
		)
		
		.unwrap();
		assert!(!from_dir.exists());
		assert!(to_dir.join("child.txt").exists());
	}

	#[test]
	fn rename_rejects_when_target_exists() {
		let tmp = tempfile::TempDir::new().unwrap();
		let from = tmp.path().join("a.txt").to_string_lossy().to_string();
		let to = tmp.path().join("b.txt").to_string_lossy().to_string();
		fs::write(&from, "a").unwrap();
		fs::write(&to, "b").unwrap();
		let result = fs_rename(from, to);
		assert!(result.is_err());
	}

	// ── fs_delete tests ──

	#[test]
	fn delete_file_removes_it() {
		let tmp = tempfile::TempDir::new().unwrap();
		let path = tmp.path().join("del.txt").to_string_lossy().to_string();
		fs::write(&path, "x").unwrap();
		fs_delete(path.clone()).unwrap();
		assert!(!Path::new(&path).exists());
	}

	#[test]
	fn delete_folder_recursive() {
		let tmp = tempfile::TempDir::new().unwrap();
		let dir = tmp.path().join("subtree");
		fs::create_dir_all(dir.join("nested")).unwrap();
		fs::write(dir.join("nested/file.txt"), "x").unwrap();
		fs_delete(dir.to_string_lossy().to_string()).unwrap();
		assert!(!dir.exists());
	}

	#[cfg(unix)]
	#[test]
	fn delete_symlink_removes_link_not_target() {
		use std::os::unix::fs::symlink;
		let tmp = tempfile::TempDir::new().unwrap();
		let target = tmp.path().join("target.txt");
		let link = tmp.path().join("link.txt");
		fs::write(&target, "real").unwrap();
		symlink(&target, &link).unwrap();
		fs_delete(link.to_string_lossy().to_string()).unwrap();
		assert!(!link.exists());
		assert!(target.exists());
	}
}

#[cfg(test)]
mod dotfile_tests {
    use super::*;

    /// `.env` has NO extension as far as Rust is concerned (a leading dot makes
    /// it a hidden file, not an extension), so it takes the empty-extension
    /// path. It must still classify as text or the Bundle import file picker
    /// would silently reject the single most important filename.
    #[test]
    fn dotenv_style_names_are_not_treated_as_binary() {
        assert_eq!(Path::new(".env").extension(), None);
        assert!(!is_binary_ext(""));
        assert!(!is_image_ext(""));
        assert_eq!(
            Path::new(".env.production")
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
            "production"
        );
        assert!(!is_binary_ext("production"));
        assert!(!is_binary_ext("local"));
    }

	/// FAT, NTFS and SMB mounts show every file as executable.
	#[cfg(unix)]
	#[test]
	fn an_executable_env_file_is_still_text() {
		use std::os::unix::fs::PermissionsExt;
		let dir = tempfile::tempdir().unwrap();
		for (name, bytes, expected) in
			[(".env", &b"A=1\n"[..], "text"), ("tool", b"A=1\n", "binary")]
		{
			let path = dir.path().join(name);
			fs::write(&path, bytes).unwrap();
			fs::set_permissions(&path, fs::Permissions::from_mode(0o777)).unwrap();
			let read = fs_read_file(path.to_string_lossy().into_owned()).unwrap();
			assert_eq!(read.file_type, expected, "{name}");
		}
		let path = dir.path().join(".env");
		fs::write(&path, b"\0\x01").unwrap();
		assert_eq!(fs_read_file(path.to_string_lossy().into_owned()).unwrap().file_type, "binary");
	}

	#[test]
	fn path_kinds_tell_files_folders_and_missing_apart() {
		let dir = tempfile::tempdir().unwrap();
		let file = dir.path().join("a.txt");
		std::fs::write(&file, "x").unwrap();
		let kinds = fs_path_kinds(vec![
			file.to_string_lossy().to_string(),
			dir.path().to_string_lossy().to_string(),
			dir.path().join("gone").to_string_lossy().to_string(),
		])
		.unwrap();
		assert_eq!(kinds, vec!["file", "dir", "missing"]);
	}
}
