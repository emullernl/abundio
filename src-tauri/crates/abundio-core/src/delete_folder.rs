//! Deleting a folder that a container may be changing meanwhile (ADR-0094).
//! Below a folder a container can write, every step is opened from the one
//! above it and never through a link, so that swapping a folder for a link
//! at any moment cannot lead the deletion out of there.

use std::io;
use std::path::Path;

/// Delete `folder` and everything in it. `real` is the same folder with its
/// links resolved, used when no container can write around it.
pub fn delete_folder(folder: &Path, real: &Path) -> io::Result<()> {
    #[cfg(unix)]
    if let Some((mount, below)) = crate::container::below_container_writable(folder) {
        return unix::delete_below(&mount, &below);
    }
    #[cfg(not(unix))]
    let _ = folder;
    std::fs::remove_dir_all(real)
}

#[cfg(unix)]
mod unix {
    use std::ffi::{CStr, CString, OsStr, OsString};
    use std::io;
    use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use nix::dir::{Dir, Type};
    use nix::errno::Errno;
    use nix::fcntl::{openat, OFlag};
    use nix::sys::stat::Mode;
    use nix::unistd::{unlinkat, UnlinkatFlags};

    fn cstring(name: &OsStr) -> io::Result<CString> {
        Ok(CString::new(name.as_bytes())?)
    }

    /// The folder `name` in `parent`; an error when it is a link.
    fn open_in(parent: BorrowedFd, name: &CStr) -> nix::Result<OwnedFd> {
        let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
        openat(parent, name, flags, Mode::empty())
    }

    /// Delete the folder at `below`, a path of plain names under `mount`.
    pub fn delete_below(mount: &Path, below: &[OsString]) -> io::Result<()> {
        let Some((last, parents)) = below.split_last() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let mut dir: OwnedFd = std::fs::File::open(mount)?.into();
        for name in parents {
            dir = open_in(dir.as_fd(), &cstring(name)?)?;
        }
        Ok(delete_in(dir.as_fd(), &cstring(last)?)?)
    }

    fn delete_in(parent: BorrowedFd, name: &CStr) -> nix::Result<()> {
        let dir = open_in(parent, name)?;
        let mut entries = Vec::new();
        for entry in Dir::from_fd(dir.try_clone().map_err(|_| Errno::EMFILE)?)?.iter() {
            let entry = entry?;
            if entry.file_name() != c"." && entry.file_name() != c".." {
                entries.push((entry.file_name().to_owned(), entry.file_type()));
            }
        }
        for (entry, kind) in entries {
            let done = match kind {
                Some(Type::Directory) => delete_in(dir.as_fd(), &entry),
                Some(_) => unlinkat(dir.as_fd(), entry.as_c_str(), UnlinkatFlags::NoRemoveDir),
                // Some file systems do not say what it is.
                None => match delete_in(dir.as_fd(), &entry) {
                    Err(Errno::ENOTDIR | Errno::ELOOP) => {
                        unlinkat(dir.as_fd(), entry.as_c_str(), UnlinkatFlags::NoRemoveDir)
                    }
                    other => other,
                },
            };
            match done {
                // Something else deleted it first.
                Ok(()) | Err(Errno::ENOENT) => {}
                Err(e) => return Err(e),
            }
        }
        unlinkat(parent, name, UnlinkatFlags::RemoveDir)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::os::unix::fs::symlink;

        #[test]
        fn deletes_a_tree_but_never_through_a_link() {
            let dir = tempfile::tempdir().unwrap();
            let outside = dir.path().join("outside");
            std::fs::create_dir_all(outside.join("wt")).unwrap();
            std::fs::write(outside.join("wt/keep.txt"), "mine").unwrap();
            let mount = dir.path().join("mount");
            let wt = mount.join("sub/wt");
            std::fs::create_dir_all(wt.join("a/b")).unwrap();
            std::fs::write(wt.join("a/b/f"), "x").unwrap();
            symlink(&outside, wt.join("link")).unwrap();
            symlink(&outside, mount.join("swapped")).unwrap();

            let names = |p: &[&str]| p.iter().map(OsString::from).collect::<Vec<_>>();
            // A parent swapped for a link, and the folder itself.
            assert!(delete_below(&mount, &names(&["swapped", "wt"])).is_err());
            assert!(delete_below(&mount, &names(&["swapped"])).is_err());
            // A link inside the tree goes; what it points at stays.
            delete_below(&mount, &names(&["sub", "wt"])).unwrap();
            assert!(!wt.exists() && mount.join("sub").exists());
            assert!(outside.join("wt/keep.txt").exists());
        }
    }
}
