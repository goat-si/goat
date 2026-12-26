//! What one entry holds and when it was last used, and its removal: aside, checked again, deleted.
//! Whatever cannot be read completely, or holds something a removal must not touch, is kept.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use goat2_host_kit::safe_delete::safe_remove_dir_all;

/// Entries this module moved aside start with this; one left by a crash was checked already.
pub(super) const ASIDE_PREFIX: &str = ".goat-reclaim-";
/// In the name of an entry whose own name was taken when it was to go back.
pub(super) const KEPT_MARK: &str = ".goat-kept-";
const MAX_ENTRIES: u64 = 2_000_000;
const MAX_DEPTH: usize = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Keep {
    /// A Git checkout: it can hold work that exists nowhere else.
    Git,
    /// A socket, pipe or device: some program made it to talk to another.
    Special,
    /// Another file system is mounted inside.
    Mount,
    Unreadable,
    TooLarge,
}

impl Keep {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Git => "git_checkout",
            Self::Special => "socket_or_pipe",
            Self::Mount => "other_file_system",
            Self::Unreadable => "unreadable",
            Self::TooLarge => "too_large_to_check",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Tree {
    pub bytes: u64,
    pub files: u64,
    /// The newest write, metadata change or file read anywhere in the entry.
    pub last_used: SystemTime,
    pub keep: Option<Keep>,
    /// Device and inode of the entry itself (zero off Unix).
    pub id: (u64, u64),
}

/// Whether reading a file counts as using it. Not where the cleanup itself reads the files: its own
/// look would make them used again each time, and they would never go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reads {
    Count,
    Ignore,
}

/// The newest of an entry's times. `renamed`: this module just renamed it, which sets the change
/// time, so that one says nothing.
fn times(meta: &fs::Metadata, renamed: bool, reads: Reads) -> SystemTime {
    let mut newest = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        use std::time::Duration;
        let at = |secs: i64, nanos: i64| {
            SystemTime::UNIX_EPOCH
                + Duration::new(
                    u64::try_from(secs).unwrap_or(0),
                    u32::try_from(nanos).unwrap_or(0),
                )
        };
        if !renamed {
            newest = newest.max(at(meta.ctime(), meta.ctime_nsec()));
        }
        // Listing a folder sets its access time, and this scan lists every folder.
        if reads == Reads::Count && meta.is_file() {
            newest = newest.max(at(meta.atime(), meta.atime_nsec()));
        }
    }
    #[cfg(not(unix))]
    {
        // An unpacked archive keeps old change times; the creation time is when it came here.
        let _ = (renamed, reads);
        if let Ok(created) = meta.created() {
            newest = newest.max(created);
        }
    }
    newest
}

#[cfg(unix)]
fn identity(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

#[cfg(not(unix))]
fn identity(_meta: &fs::Metadata) -> (u64, u64) {
    (0, 0)
}

fn allocated(meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.blocks().saturating_mul(512)
    }
    #[cfg(not(unix))]
    {
        meta.len()
    }
}

/// Reads `path` completely, never through a link. `Err`: the entry itself is gone or unreadable.
pub(super) fn inspect(path: &Path, renamed: bool, reads: Reads) -> io::Result<Tree> {
    walk(path, renamed, reads, false)
}

/// As [inspect] for an entry a person chose to delete: a checkout or a socket in it is no reason to
/// keep it, another file system or a part that cannot be read still is.
pub(super) fn inspect_chosen(path: &Path) -> io::Result<Tree> {
    walk(path, false, Reads::Count, true)
}

fn walk(path: &Path, renamed: bool, reads: Reads, chosen: bool) -> io::Result<Tree> {
    let top = fs::symlink_metadata(path)?;
    let mut tree = Tree {
        bytes: allocated(&top),
        files: u64::from(!top.is_dir()),
        last_used: times(&top, renamed, reads),
        keep: None,
        id: identity(&top),
    };
    let mut seen = 0u64;
    let mut stack: Vec<(PathBuf, usize)> = Vec::new();
    if top.is_dir() {
        stack.push((path.to_path_buf(), 0));
    } else if !top.is_file() && !top.file_type().is_symlink() {
        tree.keep = Some(Keep::Special);
    }
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            tree.keep = Some(Keep::Unreadable);
            return Ok(tree);
        };
        for entry in entries {
            let Ok((name, meta)) = entry.and_then(|e| Ok((e.file_name(), e.metadata()?))) else {
                tree.keep = Some(Keep::Unreadable);
                return Ok(tree);
            };
            seen += 1;
            let kind = meta.file_type();
            let special = !(kind.is_dir() || kind.is_file() || kind.is_symlink());
            let keep = if !chosen && name == ".git" {
                Some(Keep::Git)
            } else if !chosen && special {
                Some(Keep::Special)
            } else if identity(&meta).0 != tree.id.0 {
                Some(Keep::Mount)
            } else if seen > MAX_ENTRIES || depth >= MAX_DEPTH {
                Some(Keep::TooLarge)
            } else {
                None
            };
            if keep.is_some() {
                tree.keep = keep;
                return Ok(tree);
            }
            tree.bytes = tree.bytes.saturating_add(allocated(&meta));
            // The cleanup reads this one to see that the folder is a cache.
            let reads = if name == "CACHEDIR.TAG" {
                Reads::Ignore
            } else {
                reads
            };
            tree.last_used = tree.last_used.max(times(&meta, false, reads));
            if kind.is_dir() {
                stack.push((dir.join(name), depth + 1));
            } else {
                tree.files += 1;
            }
        }
    }
    Ok(tree)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum NotRemoved {
    /// Used or replaced since it was checked; it is back under its name.
    Changed,
    Failed(String),
}

/// A private name directly in `root`.
pub(super) fn aside_name(root: &Path) -> PathBuf {
    root.join(format!("{ASIDE_PREFIX}{}", uuid::Uuid::new_v4().simple()))
}

/// Moves `path`, an entry that was `checked` before, to its private name `aside`, where nothing
/// can open it by its old name any more, and reads it again. It stays aside only when it is the
/// same entry and nothing in it was used since; otherwise it goes back.
///
/// On Unix, when `path` lies beneath `aside.parent()`, every intermediate directory from
/// `aside.parent()` down to `path.parent()` is opened step-by-step with `O_NOFOLLOW | O_DIRECTORY`
/// and moved via `renameat`, preventing symlink-traversal TOCTOU attacks.
pub(super) fn set_aside(
    path: &Path,
    aside: &Path,
    checked: &Tree,
    reads: Reads,
) -> Result<(), NotRemoved> {
    #[cfg(unix)]
    {
        anchored_rename_to_aside(path, aside)?;
    }
    #[cfg(not(unix))]
    {
        match fs::rename(path, aside) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(NotRemoved::Changed),
            Err(e) => return Err(NotRemoved::Failed(e.to_string())),
        }
    }
    let same = inspect(aside, true, reads).is_ok_and(|now| {
        now.id == checked.id && now.keep.is_none() && now.last_used <= checked.last_used
    });
    if !same {
        put_back(aside, path);
        return Err(NotRemoved::Changed);
    }
    Ok(())
}

#[cfg(unix)]
mod anchored {
    use std::ffi::{CString, OsStr};
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Component, Path};

    use super::{KEPT_MARK, NotRemoved};

    pub(super) struct DirFd(OwnedFd);

    impl DirFd {
        pub(super) fn as_raw_fd(&self) -> RawFd {
            self.0.as_raw_fd()
        }
    }

    pub(super) enum ParentFd {
        Root,
        Child(DirFd),
    }

    impl ParentFd {
        pub(super) fn raw<'a>(&'a self, root: &'a DirFd) -> RawFd {
            match self {
                Self::Root => root.as_raw_fd(),
                Self::Child(dir) => dir.as_raw_fd(),
            }
        }
    }

    fn cstr(os: &OsStr) -> io::Result<CString> {
        CString::new(os.as_bytes()).map_err(io::Error::other)
    }

    fn open_root(root: &Path) -> io::Result<DirFd> {
        let name = cstr(root.as_os_str())?;
        // SAFETY: `name` is NUL-terminated and live for the call.
        let fd = unsafe {
            libc::open(
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a newly opened valid descriptor owned exclusively here.
        Ok(DirFd(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn open_child(parent: RawFd, name: &CString) -> io::Result<DirFd> {
        // SAFETY: `parent` is a valid directory fd and `name` is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                parent,
                name.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a newly opened valid descriptor owned exclusively here.
        Ok(DirFd(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn rel_components(root: &Path, path: &Path) -> io::Result<Vec<CString>> {
        let rel = path
            .strip_prefix(root)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path outside aside root"))?;
        let mut out = Vec::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(part) => out.push(cstr(part)?),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "non-normal path component",
                    ));
                }
            }
        }
        if out.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path equals aside root",
            ));
        }
        Ok(out)
    }

    /// Opens `root` and walks each intermediate component of `path` beneath `root` with
    /// `O_NOFOLLOW | O_DIRECTORY`. When `create_missing` is true, absent intermediate directories
    /// are created via `mkdirat` without ever following a symlink.
    pub(super) fn open_parent(
        root: &Path,
        path: &Path,
        create_missing: bool,
    ) -> io::Result<(DirFd, ParentFd, CString)> {
        let root_fd = open_root(root)?;
        let mut comps = rel_components(root, path)?;
        let leaf = comps
            .pop()
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path equals aside root"))?;
        let mut current = ParentFd::Root;
        for comp in comps {
            let parent_raw = current.raw(&root_fd);
            let next = match open_child(parent_raw, &comp) {
                Ok(dir) => dir,
                Err(err) if create_missing && err.kind() == io::ErrorKind::NotFound => {
                    // SAFETY: `parent_raw` is an open directory fd and `comp` is NUL-terminated.
                    let mk = unsafe { libc::mkdirat(parent_raw, comp.as_ptr(), 0o700) };
                    if mk != 0 {
                        let mk_err = io::Error::last_os_error();
                        if mk_err.kind() != io::ErrorKind::AlreadyExists {
                            return Err(mk_err);
                        }
                    }
                    open_child(parent_raw, &comp)?
                }
                Err(err) => return Err(err),
            };
            current = ParentFd::Child(next);
        }
        Ok((root_fd, current, leaf))
    }

    pub(super) fn rename_to_aside(path: &Path, aside: &Path) -> Result<(), NotRemoved> {
        let Some(root) = aside.parent() else {
            return Err(NotRemoved::Failed("aside path has no parent".to_owned()));
        };
        let Some(aside_leaf) = aside.file_name() else {
            return Err(NotRemoved::Failed("aside path has no file name".to_owned()));
        };
        let aside_leaf = cstr(aside_leaf).map_err(|e| NotRemoved::Failed(e.to_string()))?;
        let (root_fd, parent_fd, leaf) = match open_parent(root, path, false) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(NotRemoved::Changed),
            Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR)) => {
                return Err(NotRemoved::Changed);
            }
            Err(e) => return Err(NotRemoved::Failed(e.to_string())),
        };
        // SAFETY: both fds are open directory descriptors and both names are NUL-terminated.
        let rc = unsafe {
            libc::renameat(
                parent_fd.raw(&root_fd),
                leaf.as_ptr(),
                root_fd.as_raw_fd(),
                aside_leaf.as_ptr(),
            )
        };
        if rc == 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::NotFound {
            Err(NotRemoved::Changed)
        } else {
            Err(NotRemoved::Failed(err.to_string()))
        }
    }

    /// A `renameat` that never replaces an existing entry at the destination.
    fn renameat_excl(from_fd: RawFd, from: &CString, to_fd: RawFd, to: &CString) -> io::Result<()> {
        // SAFETY: both fds are open directory descriptors and both names are NUL-terminated.
        #[cfg(target_os = "macos")]
        let failed = unsafe {
            libc::renameatx_np(
                from_fd,
                from.as_ptr(),
                to_fd,
                to.as_ptr(),
                libc::RENAME_EXCL,
            )
        } != 0;
        // SAFETY: as above; the raw syscall works across C libraries on Linux.
        #[cfg(target_os = "linux")]
        let failed = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                from_fd,
                from.as_ptr(),
                to_fd,
                to.as_ptr(),
                1 as libc::c_uint, // RENAME_NOREPLACE
            )
        } != 0;
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        let failed = {
            return renameat_if_free(from_fd, from, to_fd, to);
        };
        if !failed {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EINVAL | libc::ENOTSUP | libc::ENOSYS) => {
                renameat_if_free(from_fd, from, to_fd, to)
            }
            _ => Err(error),
        }
    }

    fn renameat_if_free(
        from_fd: RawFd,
        from: &CString,
        to_fd: RawFd,
        to: &CString,
    ) -> io::Result<()> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // SAFETY: `to_fd` is an open directory fd, `to` is NUL-terminated, `st` is valid storage.
        let exists = unsafe {
            libc::fstatat(
                to_fd,
                to.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } == 0;
        if exists {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let stat_err = io::Error::last_os_error();
        if stat_err.kind() != io::ErrorKind::NotFound {
            return Err(stat_err);
        }
        // SAFETY: both fds are open directory descriptors and both names are NUL-terminated.
        if unsafe { libc::renameat(from_fd, from.as_ptr(), to_fd, to.as_ptr()) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub(super) fn put_back_anchored(
        aside: &Path,
        path: &Path,
        create_missing: bool,
    ) -> io::Result<()> {
        let root = aside
            .parent()
            .ok_or_else(|| io::Error::other("aside path has no parent"))?;
        let aside_leaf = aside
            .file_name()
            .ok_or_else(|| io::Error::other("aside path has no file name"))?;
        let aside_c = cstr(aside_leaf)?;
        let (root_fd, parent_fd, leaf) = open_parent(root, path, create_missing)?;
        if renameat_excl(
            root_fd.as_raw_fd(),
            &aside_c,
            parent_fd.raw(&root_fd),
            &leaf,
        )
        .is_ok()
        {
            return Ok(());
        }
        let mut kept = leaf.into_bytes();
        kept.extend_from_slice(format!("{KEPT_MARK}{}", uuid::Uuid::new_v4().simple()).as_bytes());
        let kept_c = CString::new(kept).map_err(io::Error::other)?;
        // SAFETY: both fds are open directory descriptors and both names are NUL-terminated.
        if unsafe {
            libc::renameat(
                root_fd.as_raw_fd(),
                aside_c.as_ptr(),
                parent_fd.raw(&root_fd),
                kept_c.as_ptr(),
            )
        } == 0
        {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Fallback when `put_back` cannot traverse back to `path` without symlinks: rename `aside`
    /// inside `aside.parent()` to a `.goat-kept-*` name so later passes never treat it as
    /// checked-and-deletable `.goat-reclaim-*`.
    pub(super) fn keep_in_root(aside: &Path) -> io::Result<()> {
        let root = aside
            .parent()
            .ok_or_else(|| io::Error::other("aside path has no parent"))?;
        let aside_leaf = aside
            .file_name()
            .ok_or_else(|| io::Error::other("aside path has no file name"))?;
        let aside_c = cstr(aside_leaf)?;
        let root_fd = open_root(root)?;
        let kept_c = CString::new(format!("{KEPT_MARK}{}", uuid::Uuid::new_v4().simple()))
            .map_err(io::Error::other)?;
        // SAFETY: `root_fd` is an open directory fd and both names are NUL-terminated.
        if unsafe {
            libc::renameat(
                root_fd.as_raw_fd(),
                aside_c.as_ptr(),
                root_fd.as_raw_fd(),
                kept_c.as_ptr(),
            )
        } == 0
        {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(unix)]
fn anchored_rename_to_aside(path: &Path, aside: &Path) -> Result<(), NotRemoved> {
    anchored::rename_to_aside(path, aside)
}

#[cfg(not(unix))]
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    if fs::symlink_metadata(to).is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    fs::rename(from, to)
}

/// Never over something that took the name meanwhile: then the entry stays beside it, under a name
/// no later pass treats as checked.
pub(super) fn put_back(aside: &Path, path: &Path) {
    #[cfg(unix)]
    {
        if let Err(error) = anchored::put_back_anchored(aside, path, false) {
            tracing::warn!(%error, "an entry moved aside for cleanup could not be put back directly");
            if let Err(keep_err) = anchored::keep_in_root(aside) {
                tracing::warn!(%keep_err, "an entry moved aside for cleanup could not be kept in root");
            }
        }
    }
    #[cfg(not(unix))]
    {
        if rename_new(aside, path).is_ok() {
            return;
        }
        let mut kept = path.as_os_str().to_owned();
        kept.push(format!("{KEPT_MARK}{}", uuid::Uuid::new_v4().simple()));
        if let Err(error) = fs::rename(aside, &kept) {
            tracing::warn!(%error, "an entry moved aside for cleanup could not be put back");
        }
    }
}

/// Puts back an entry from an interrupted check, creating absent intermediate directories inside
/// `aside.parent()` without ever following symlinks.
pub(super) fn put_back_creating_parents(aside: &Path, path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        anchored::put_back_anchored(aside, path, true)
    }
    #[cfg(not(unix))]
    {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        put_back(aside, path);
        Ok(())
    }
}

/// Deletes an entry that already has a private name.
pub(super) fn delete_aside(aside: &Path, root: &Path) -> io::Result<()> {
    if fs::symlink_metadata(aside)?.is_dir() {
        safe_remove_dir_all(aside, Some(root)).map_err(io::Error::other)
    } else {
        fs::remove_file(aside)
    }
}
