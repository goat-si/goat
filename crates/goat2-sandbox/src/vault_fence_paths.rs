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

/// Where macOS mounts the volume of all data. Its folders also appear under `/`, so `/Users` and
/// `/System/Volumes/Data/Users` are one folder, and `canonicalize` keeps whichever name it was given.
const MACOS_DATA_VOLUME: &str = "/System/Volumes/Data";

/// `path` without links and, on macOS, without [MACOS_DATA_VOLUME]. Every path of a plan goes through this, because
/// they are compared as text.
pub(super) fn real_path(path: &Path) -> io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    if cfg!(target_os = "macos")
        && let Ok(rest) = real.strip_prefix(MACOS_DATA_VOLUME)
        && let Ok(short) = std::fs::canonicalize(Path::new("/").join(rest))
        && folder_id(&short).is_some_and(|id| folder_id(&real) == Some(id))
    {
        return Ok(short);
    }
    Ok(real)
}

fn folder_id(path: &Path) -> Option<(u64, u64)> {
    let meta = path.symlink_metadata().ok()?;
    Some((meta.dev(), meta.ino()))
}

/// Whether `path` is `folder` or lies in it. Both must be resolved.
pub(super) fn holds(folder: &Path, path: &Path) -> bool {
    let on_data_volume = || {
        let rest = path.strip_prefix("/").unwrap_or(path);
        Path::new(MACOS_DATA_VOLUME).join(rest).starts_with(folder)
    };
    path.starts_with(folder) || (cfg!(target_os = "macos") && on_data_volume())
}

/// Whether `path` lies in `folder`, also when one folder on the way has a second name (a bind mount).
pub(super) fn is_inside(path: &Path, folder: &Path) -> bool {
    let id = folder_id(folder);
    path != folder
        && (holds(folder, path)
            || path
                .ancestors()
                .skip(1)
                .any(|above| id.is_some() && folder_id(above) == id))
}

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
    let err = match real_path(path) {
        Ok(real) => return Ok(Found::At(real)),
        Err(err) => err,
    };
    if path.symlink_metadata().is_ok_and(|meta| meta.is_symlink())
        && let (Some(parent), Some(name)) = (path.parent(), path.file_name())
    {
        return Ok(Found::BrokenLink(real_path(parent)?.join(name)));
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
