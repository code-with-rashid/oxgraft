//! Open the file [`crate::util::resolve`] chose without looking its path up a
//! second time (SPEC-0002 AC107-AC110).
//!
//! `resolve` follows symbolic links and returns a canonical path inside the
//! workspace. Opening that path again by name would let anything that renames
//! entries in the workspace meanwhile (a sandboxed background command, say)
//! swap a parent directory for a link and send the write elsewhere. So the
//! path is opened relative to a handle on the workspace root, one component at
//! a time, and no symbolic link is followed on the way: `resolve` already
//! followed every link, so a link found now was put there since, and the open
//! fails closed ([`OpenError::Moved`]).
//!
//! - Linux: `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS |
//!   RESOLVE_NO_MAGICLINKS)` for the parent directories, falling back to the
//!   component walk below when the kernel lacks it (or refuses for any other
//!   reason; the walk then gives the real error). The final name is opened
//!   with `openat(O_NOFOLLOW)` in the parent's handle. Before and after
//!   that, the parent handle's path (`/proc/self/fd/N`) must be the resolved
//!   path's parent.
//! - Other Unix (macOS): the walk, `openat(O_DIRECTORY | O_NOFOLLOW)` per
//!   directory, each relative to the previous handle; on macOS the parent
//!   handle's path (`F_GETPATH`) must be the resolved path's parent.
//! - Windows: no `openat`; every directory on the way is checked not to be a
//!   link before and after the open, the file itself is opened without
//!   following a reparse point, and its canonical path must be the resolved
//!   path. A swap and a swap back between those checks is not caught
//!   (documented in SPEC-0002 AC107).
//!
//! Every open is non-blocking until the handle's type is checked, so a named
//! pipe swapped in never blocks (AC109); only regular files are returned.

use std::fs::File;
use std::path::{Component, Path};

/// How [`open`] opens the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Read only.
    Read,
    /// Read and write an existing file (`edit`).
    ReadWrite,
    /// Write, creating the file and missing parent directories (`write`).
    /// Never truncates: the caller does, once the handle is checked.
    Create,
}

/// Why [`open`] returned no handle.
#[derive(Debug)]
pub enum OpenError {
    /// The path changed since it was resolved: a component is now a symbolic
    /// link, or the opened file is not at the resolved path.
    Moved,
    /// The path names a directory.
    Directory,
    /// A pipe, socket or device.
    NotRegular,
    /// Any other error from the file system.
    Io(std::io::Error),
}

impl OpenError {
    /// The tool error for `shown` (the path as the model gave it); `done` is
    /// what did not happen ("read", "written", "edited").
    pub fn message(&self, shown: &str, done: &str) -> String {
        match self {
            Self::Moved => format!(
                "`{shown}` changed while it was being opened (a directory on its path was replaced, or a symbolic \
                 link put there); not {done}"
            ),
            Self::Directory => format!("`{shown}` is a directory"),
            Self::NotRegular => {
                format!("`{shown}` is not a regular file (a pipe, socket or device); it can't be read or edited")
            }
            Self::Io(e) => format!("cannot open `{shown}`: {e}"),
        }
    }
}

/// Open `full`, a path [`crate::util::resolve`] returned, relative to the
/// canonical workspace `root`, following no symbolic link and accepting only a
/// regular file.
pub fn open(root: &Path, full: &Path, access: Access) -> Result<File, OpenError> {
    let rel = full.strip_prefix(root).map_err(|_| OpenError::Moved)?;
    let mut names = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(n) => names.push(n),
            // `resolve` returns a normalised path: anything else means it changed.
            _ => return Err(OpenError::Moved),
        }
    }
    let Some((name, dirs)) = names.split_last() else { return Err(OpenError::Directory) };
    imp::open(root, full, dirs, name, access, true)
}

/// Whether the opened file's real path `real` is the resolved path `full`.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple", windows))]
fn same_path(real: &Path, full: &Path) -> bool {
    if cfg!(any(target_vendor = "apple", windows)) {
        // Case-insensitive file systems: the stored name's case may differ.
        real.to_string_lossy().to_lowercase() == full.to_string_lossy().to_lowercase()
    } else {
        real == full
    }
}

#[cfg(unix)]
mod imp {
    use std::ffi::OsStr;
    use std::fs::File;
    use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
    use std::path::Path;

    use rustix::fs::{self as rfs, AtFlags, FileType, Mode, OFlags};
    use rustix::io::Errno;

    use super::{Access, OpenError};

    const DIR: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

    fn io(e: Errno) -> OpenError {
        OpenError::Io(e.into())
    }

    pub(super) fn open(
        root: &Path,
        full: &Path,
        dirs: &[&OsStr],
        name: &OsStr,
        access: Access,
        try_openat2: bool,
    ) -> Result<File, OpenError> {
        let root_fd =
            rfs::open(root, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()).map_err(io)?;
        let parent = open_dirs(&root_fd, dirs, access == Access::Create, try_openat2)?;
        let at = parent.as_ref().map_or(root_fd.as_fd(), |p| p.as_fd());
        moved_check(at, full)?;
        let mode = match access {
            Access::Read => OFlags::RDONLY,
            Access::ReadWrite => OFlags::RDWR,
            Access::Create => OFlags::WRONLY | OFlags::CREATE,
        };
        // Non-blocking: opening a FIFO for reading never waits for a writer,
        // and for writing fails (ENXIO) instead of waiting for a reader (AC109).
        let flags = mode | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
        let file_mode = Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::WGRP | Mode::ROTH | Mode::WOTH;
        let fd = match rfs::openat(at, name, flags, file_mode) {
            Ok(fd) => fd,
            Err(Errno::LOOP) => return Err(OpenError::Moved),
            Err(Errno::ISDIR) => return Err(OpenError::Directory),
            Err(Errno::NXIO) => return Err(OpenError::NotRegular),
            Err(e) => return Err(io(e)),
        };
        let stat = rfs::fstat(&fd).map_err(io)?;
        match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile => {}
            FileType::Directory => return Err(OpenError::Directory),
            _ => return Err(OpenError::NotRegular),
        }
        let fl = rfs::fcntl_getfl(&fd).map_err(io)?;
        rfs::fcntl_setfl(&fd, fl - OFlags::NONBLOCK).map_err(io)?;
        moved_check(at, full)?;
        Ok(File::from(fd))
    }

    /// The directory `dirs` (relative to `root`), or `None` for the root itself.
    fn open_dirs(
        root: &OwnedFd,
        dirs: &[&OsStr],
        create: bool,
        try_openat2: bool,
    ) -> Result<Option<OwnedFd>, OpenError> {
        if dirs.is_empty() {
            return Ok(None);
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        if try_openat2 {
            let rel: std::path::PathBuf = dirs.iter().collect();
            let how = rfs::ResolveFlags::BENEATH | rfs::ResolveFlags::NO_SYMLINKS | rfs::ResolveFlags::NO_MAGICLINKS;
            // Any failure (ENOSYS on kernels before 5.6, EPERM under some
            // seccomp filters, ENOENT for directories to create, ELOOP for a
            // link) falls through to the walk, which gives the real answer.
            if let Ok(fd) = rfs::openat2(root, &rel, DIR, Mode::empty(), how) {
                return Ok(Some(fd));
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let _ = try_openat2;
        let mut current: Option<OwnedFd> = None;
        for name in dirs {
            let at = current.as_ref().map_or(root.as_fd(), |f| f.as_fd());
            let next = match rfs::openat(at, *name, DIR, Mode::empty()) {
                Err(Errno::NOENT) if create => {
                    match rfs::mkdirat(at, *name, Mode::RWXU | Mode::RWXG | Mode::RWXO) {
                        Ok(()) | Err(Errno::EXIST) => {}
                        Err(e) => return Err(io(e)),
                    }
                    rfs::openat(at, *name, DIR, Mode::empty())
                }
                other => other,
            };
            current = Some(match next {
                Ok(fd) => fd,
                Err(Errno::LOOP) => return Err(OpenError::Moved),
                // O_DIRECTORY | O_NOFOLLOW on a link can also say ENOTDIR.
                Err(Errno::NOTDIR)
                    if rfs::statat(at, *name, AtFlags::SYMLINK_NOFOLLOW)
                        .is_ok_and(|s| FileType::from_raw_mode(s.st_mode) == FileType::Symlink) =>
                {
                    return Err(OpenError::Moved);
                }
                Err(e) => return Err(io(e)),
            });
        }
        Ok(current)
    }

    /// Defence in depth: a directory already opened on the way could have
    /// been moved elsewhere in the workspace during the walk. Checked on the
    /// parent directory (before and after the file is opened), whose path is
    /// unique, not on the file, which may have other hard links.
    fn moved_check(parent: BorrowedFd<'_>, full: &Path) -> Result<(), OpenError> {
        match (real_path(parent), full.parent()) {
            (Some(real), Some(want)) if !super::same_path(&real, want) => Err(OpenError::Moved),
            _ => Ok(()),
        }
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    fn real_path(fd: BorrowedFd<'_>) -> Option<std::path::PathBuf> {
        use std::os::fd::AsRawFd;
        // Without /proc the walk alone has kept the open inside the workspace.
        std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).ok()
    }

    #[cfg(target_vendor = "apple")]
    fn real_path(fd: BorrowedFd<'_>) -> Option<std::path::PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        rfs::getpath(fd).ok().map(|c| std::ffi::OsString::from_vec(c.into_bytes()).into())
    }

    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    fn real_path(_: BorrowedFd<'_>) -> Option<std::path::PathBuf> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::OsStr;
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::{FileTypeExt, OpenOptionsExt};
    use std::path::{Path, PathBuf};

    use super::{Access, OpenError};

    /// `FILE_FLAG_OPEN_REPARSE_POINT`: open a link itself, never its target.
    const OPEN_REPARSE_POINT: u32 = 0x0020_0000;

    /// Every directory from the root down to the parent must be a real
    /// directory, not a link or junction (created when `create` and missing).
    fn check_dirs(root: &Path, dirs: &[&OsStr], create: bool) -> Result<(), OpenError> {
        let mut at = root.to_path_buf();
        for name in dirs {
            at.push(name);
            let meta = match std::fs::symlink_metadata(&at) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && create => {
                    if let Err(e) = std::fs::create_dir(&at)
                        && e.kind() != std::io::ErrorKind::AlreadyExists
                    {
                        return Err(OpenError::Io(e));
                    }
                    std::fs::symlink_metadata(&at).map_err(OpenError::Io)?
                }
                other => other.map_err(OpenError::Io)?,
            };
            if meta.file_type().is_symlink() || meta.file_type().is_symlink_dir() || !meta.is_dir() {
                return Err(if meta.is_file() {
                    OpenError::Io(std::io::Error::new(std::io::ErrorKind::NotADirectory, "not a directory"))
                } else {
                    OpenError::Moved
                });
            }
        }
        Ok(())
    }

    pub(super) fn open(
        root: &Path,
        full: &Path,
        dirs: &[&OsStr],
        _name: &OsStr,
        access: Access,
        _try_openat2: bool,
    ) -> Result<File, OpenError> {
        check_dirs(root, dirs, access == Access::Create)?;
        if let Ok(meta) = std::fs::symlink_metadata(full) {
            if meta.file_type().is_symlink() || meta.file_type().is_symlink_file() {
                return Err(OpenError::Moved);
            }
            if meta.is_dir() {
                return Err(OpenError::Directory);
            }
        }
        let mut options = OpenOptions::new();
        match access {
            Access::Read => options.read(true),
            Access::ReadWrite => options.read(true).write(true),
            Access::Create => options.write(true).create(true),
        };
        options.custom_flags(OPEN_REPARSE_POINT);
        let file = options.open(full).map_err(OpenError::Io)?;
        let meta = file.metadata().map_err(OpenError::Io)?;
        if meta.file_type().is_symlink() {
            return Err(OpenError::Moved);
        }
        if meta.is_dir() {
            return Err(OpenError::Directory);
        }
        if !meta.is_file() {
            return Err(OpenError::NotRegular);
        }
        check_dirs(root, dirs, false)?;
        let real: PathBuf = std::fs::canonicalize(full).map_err(OpenError::Io)?;
        if !super::same_path(&real, full) {
            return Err(OpenError::Moved);
        }
        Ok(file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("oxgraft-beneath-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn opens_creates_and_refuses() {
        // SPEC-0002 AC107
        let root = fixture("basic");
        std::fs::write(root.join("a.txt"), "hi").unwrap();
        assert!(open(&root, &root.join("a.txt"), Access::Read).is_ok());
        assert!(
            matches!(open(&root, &root.join("b.txt"), Access::Read), Err(OpenError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound)
        );
        // Missing parents are created for `Create` only.
        assert!(open(&root, &root.join("x/y/z.txt"), Access::Read).is_err());
        assert!(open(&root, &root.join("x/y/z.txt"), Access::Create).is_ok());
        assert!(root.join("x/y/z.txt").is_file());
        assert!(matches!(open(&root, &root.join("x"), Access::Read), Err(OpenError::Directory)));
        assert!(matches!(open(&root, &root, Access::Read), Err(OpenError::Directory)));
        assert!(matches!(open(&root, Path::new("/elsewhere/a"), Access::Read), Err(OpenError::Moved)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn links_on_the_path_are_never_followed() {
        // SPEC-0002 AC107: with openat2 and with the component walk.
        let root = fixture("links");
        let outside = root.with_extension("out");
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("d")).unwrap();
        std::fs::write(root.join("real.txt"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("real.txt"), root.join("l.txt")).unwrap();
        for try_openat2 in [true, false] {
            let parts = |p: &'static str| p.split('/').map(OsStr::new).collect::<Vec<_>>();
            use std::ffi::OsStr;
            let d = parts("d");
            for access in [Access::Read, Access::ReadWrite, Access::Create] {
                let r = imp::open(&root, &root.join("d/f.txt"), &d, OsStr::new("f.txt"), access, try_openat2);
                assert!(matches!(r, Err(OpenError::Moved)), "{access:?} {try_openat2}: {r:?}");
                let r = imp::open(&root, &root.join("l.txt"), &[], OsStr::new("l.txt"), access, try_openat2);
                assert!(matches!(r, Err(OpenError::Moved)), "{access:?} {try_openat2}: {r:?}");
            }
            let deep = parts("d/e");
            let r = imp::open(&root, &root.join("d/e/f.txt"), &deep, OsStr::new("f.txt"), Access::Create, try_openat2);
            assert!(matches!(r, Err(OpenError::Moved)), "{r:?}");
        }
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "nothing created outside");
        let _ = std::fs::remove_dir_all(&outside);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_is_refused_without_blocking() {
        // SPEC-0002 AC109
        let root = fixture("fifo");
        assert!(std::process::Command::new("mkfifo").arg(root.join("p")).status().unwrap().success());
        for access in [Access::Read, Access::ReadWrite, Access::Create] {
            assert!(matches!(open(&root, &root.join("p"), access), Err(OpenError::NotRegular)), "{access:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
