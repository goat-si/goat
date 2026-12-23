//! How a path is looked up: where it ends, and which folders and links it passes on the way.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use super::FolderIdentity;
use crate::unix_paths::is_symlink_loop_error;

/// Most links followed for one path, as in the kernel.
const MAX_LINKS: usize = 40;

/// What is at a path now.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Found {
    Missing,
    /// The resolved path.
    At(PathBuf),
    /// The path is a link that cannot be followed: its target is missing or unreadable, or it leads back to
    /// itself. This is the link, below its resolved folder.
    BrokenLink(PathBuf),
}

pub(super) fn is_missing(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

pub(super) fn find(path: &Path) -> io::Result<Found> {
    let err = match std::fs::canonicalize(path) {
        Ok(real) => return Ok(Found::At(real)),
        Err(err) => err,
    };
    if path.symlink_metadata().is_ok_and(|meta| meta.is_symlink())
        && let (Some(parent), Some(name)) = (path.parent(), path.file_name())
    {
        return Ok(Found::BrokenLink(std::fs::canonicalize(parent)?.join(name)));
    }
    // A loop among the folders above leads nowhere for anyone.
    if is_missing(&err) || is_symlink_loop_error(&err) {
        return Ok(Found::Missing);
    }
    Err(err)
}

/// `real` must be resolved.
pub(super) fn folder_identity(real: PathBuf) -> io::Result<FolderIdentity> {
    let meta = real.symlink_metadata()?;
    Ok(FolderIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
        real,
    })
}

/// The folders and links the lookup of `path` passes, each below its resolved folder, and whether it is a link.
/// `path` itself is among them only when it is a link. Stops where the lookup fails.
pub(super) fn passed(path: &Path) -> BTreeMap<PathBuf, bool> {
    fn enqueue(rest: &mut VecDeque<OsString>, path: &Path) {
        for part in path.components().rev() {
            rest.push_front(part.as_os_str().to_os_string());
        }
    }
    let mut out = BTreeMap::new();
    let mut here = PathBuf::from("/");
    let mut rest = VecDeque::new();
    enqueue(&mut rest, path);
    let mut links = 0;
    while let Some(part) = rest.pop_front() {
        match Path::new(&part).components().next() {
            Some(Component::Normal(_)) => {}
            Some(Component::RootDir) => {
                here = PathBuf::from("/");
                continue;
            }
            Some(Component::ParentDir) => {
                here.pop();
                continue;
            }
            Some(Component::CurDir | Component::Prefix(_)) | None => continue,
        }
        let next = here.join(&part);
        let Ok(meta) = next.symlink_metadata() else {
            break;
        };
        if meta.is_symlink() {
            links += 1;
            let Some(target) = std::fs::read_link(&next)
                .ok()
                .filter(|_| links <= MAX_LINKS)
            else {
                break;
            };
            out.insert(next, true);
            enqueue(&mut rest, &target);
        } else {
            if !rest.is_empty() {
                out.insert(next.clone(), false);
            }
            here = next;
        }
    }
    out
}

/// Whether a program of this user can rename or replace `entry`: the folder above is writable, or belongs to
/// the user, who can then make it writable. Pinning more than that would only add mounts.
pub(super) fn can_be_replaced(entry: &Path) -> bool {
    let Some(parent) = entry.parent() else {
        return false;
    };
    let Ok(meta) = parent.symlink_metadata() else {
        return true;
    };
    // SAFETY: infallible query.
    if meta.uid() == unsafe { libc::geteuid() } {
        return true;
    }
    std::ffi::CString::new(parent.as_os_str().as_bytes()).map_or(true, |name| {
        // SAFETY: `name` is NUL-terminated.
        unsafe { libc::access(name.as_ptr(), libc::W_OK) == 0 }
    })
}
