//! Removing what GOAT's own Antigravity use leaves on disk: the sessions it made for one answer,
//! which the CLI cannot delete, and the temp files older versions had its shells write into GOAT's
//! folders.
//!
//! The host's storage cleanup (goat2-host-diagnostics, reclaim) covers the same places later and by
//! its own rules. Whatever cannot be proven here stays for it. Everything in this module blocks.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use goat2_engine_api::ONE_OFF_SESSIONS_DIR;
use goat2_engine_api::open_paths::{OpenPaths, holds, open_paths};
use goat2_engine_api::private_fs;

use super::antigravity_transcript::is_valid_session_id;
use crate::disposable::{DisposableOwner, unix_ms};

/// Unused for this long, a leftover goes.
const IDLE: Duration = Duration::from_secs(14 * 24 * 60 * 60);
const SWEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// The host's cleanup deletes entries of this name without a second look, so an entry gets it only
/// once every check is done. In return the host finishes a deletion that was cut short.
const CHECKED_PREFIX: &str = ".goat-reclaim-";
/// An entry of a temp folder while it is checked again.
const ASIDE_PREFIX: &str = ".goat-idle-";
/// File times can lag behind the clock the owner was stamped with.
const BIRTH_SLACK_MS: u64 = 2_000;
const MAX_MARKS: usize = 1_024;
const MAX_TREE_ENTRIES: usize = 100_000;
const CONVERSATION_FILES: [&str; 6] = ["db", "db-wal", "db-shm", "db-journal", "meta", "pb"];

pub(super) fn is_real_dir(path: &Path) -> bool {
    private_fs::is_real_dir_no_follow(path)
}

/// The CLI's data folder in `profile`. Links above the profile are the person's; the folder itself
/// and everything below it must be real.
pub(super) fn data_dir(profile: &Path) -> Option<PathBuf> {
    if profile.as_os_str().is_empty() {
        return None;
    }
    let data = fs::canonicalize(profile).ok()?.join("antigravity-acp");
    is_real_dir(&data).then_some(data)
}

/// A new file only the person can read. Never replaces anything and never follows a link.
pub(super) fn create_private(path: &Path, contents: &[u8]) -> io::Result<()> {
    use std::io::Write;
    private_fs::create_private_file(path)?.write_all(contents)
}

/// The mark of a session, when it is a small regular file.
pub(super) fn read_mark(path: &Path) -> Option<String> {
    let bytes = private_fs::read_regular_file_no_follow(path, 256)
        .ok()
        .flatten()?;
    String::from_utf8(bytes).ok()
}

/// Record that `session` is `owner`'s. A mark that is there already is left alone.
pub(super) fn opened(profile: &Path, session: &str, owner: &DisposableOwner) {
    let Some(data) = data_dir(profile).filter(|_| is_valid_session_id(session)) else {
        return;
    };
    let marks = data.join(ONE_OFF_SESSIONS_DIR);
    let _ = fs::create_dir(&marks);
    if is_real_dir(&marks) {
        let _ = create_private(&marks.join(session), owner.to_mark().as_bytes());
    }
}

/// Remove the files of `session` once its agent has ended. False: something says that they are not
/// `owner`'s, or are in use, and all of them stay.
pub(super) fn ended(profile: &Path, session: &str, owner: &DisposableOwner) -> bool {
    data_dir(profile).is_some_and(|data| remove_owned(&data, session, owner).is_some())
}

fn remove_owned(data: &Path, session: &str, owner: &DisposableOwner) -> Option<()> {
    if !is_valid_session_id(session) || !is_real_dir(&data.join(ONE_OFF_SESSIONS_DIR)) {
        return None;
    }
    let mark = data.join(ONE_OFF_SESSIONS_DIR).join(session);
    if DisposableOwner::from_mark(&read_mark(&mark)?).as_ref() != Some(owner)
        || is_locked(&data.join("presence").join(format!("{session}.lock")))
    {
        return None;
    }
    let mut parts = Vec::new();
    for (path, folder) in session_paths(data, session) {
        let parent = path.parent()?;
        match fs::symlink_metadata(parent) {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            _ => return None,
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        let expected = if folder {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        // The agent named the session: one that existed before is the person's.
        let born = meta.created().map(unix_ms).ok()?;
        if !expected || born.saturating_add(BIRTH_SLACK_MS) < owner.opened_at_ms() {
            return None;
        }
        parts.push(path);
    }
    // The mark goes last: a removal that was cut short is found again.
    parts.push(mark);
    for path in parts {
        delete(&path).ok()?;
    }
    Some(())
}

/// Where the CLI keeps `session`, with whether the entry is a folder.
fn session_paths(data: &Path, session: &str) -> Vec<(PathBuf, bool)> {
    let conversations = data.join("conversations");
    let mut paths: Vec<(PathBuf, bool)> = CONVERSATION_FILES
        .iter()
        .map(|suffix| (conversations.join(format!("{session}.{suffix}")), false))
        .collect();
    paths.push((
        data.join("annotations").join(format!("{session}.pbtxt")),
        false,
    ));
    paths.push((data.join("brain").join(session), true));
    paths
}

/// Delete a checked entry under a name nobody opens.
fn delete(path: &Path) -> io::Result<()> {
    let aside = path.with_file_name(format!("{CHECKED_PREFIX}{}", uuid::Uuid::new_v4().simple()));
    fs::rename(path, &aside)?;
    if is_real_dir(&aside) {
        fs::remove_dir_all(&aside)
    } else {
        fs::remove_file(&aside)
    }
}

/// Whether some process holds the CLI's lock on a session.
#[cfg(unix)]
fn is_locked(path: &Path) -> bool {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        // SAFETY: the descriptor is open for the whole call; closing it drops the lock.
        Ok(file) => unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) != 0 },
        Err(e) => e.kind() != io::ErrorKind::NotFound,
    }
}

/// Windows: a file another program has open cannot be opened without sharing.
#[cfg(not(unix))]
fn is_locked(path: &Path) -> bool {
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    options
        .open(path)
        .is_err_and(|e| e.kind() != io::ErrorKind::NotFound)
}

/// At most once a day per profile, on a thread of its own: sessions made for one answer that a stopped
/// host left, and the old temp entries of `temp_roots`.
pub(super) fn sweep_in_background(profile: &Path, temp_roots: Vec<PathBuf>) {
    use std::collections::HashMap;
    use std::sync::{LazyLock, Mutex, PoisonError};
    use std::time::Instant;
    static SWEPT: LazyLock<Mutex<HashMap<PathBuf, Instant>>> = LazyLock::new(Mutex::default);

    let Some(data) = data_dir(profile) else {
        return;
    };
    {
        let mut swept = SWEPT.lock().unwrap_or_else(PoisonError::into_inner);
        if swept
            .get(&data)
            .is_some_and(|last| last.elapsed() < SWEEP_EVERY)
        {
            return;
        }
        swept.insert(data.clone(), Instant::now());
    }
    let _ = std::thread::Builder::new()
        .name("antigravity-sweep".into())
        .spawn(move || {
            let now = SystemTime::now();
            sweep_sessions(&data, now);
            for root in temp_roots {
                sweep_temp(&root, now, open_paths);
            }
        });
}

fn is_idle(last_used: SystemTime, now: SystemTime) -> bool {
    now.duration_since(last_used).is_ok_and(|idle| idle >= IDLE)
}

fn sweep_sessions(data: &Path, now: SystemTime) {
    let marks = data.join(ONE_OFF_SESSIONS_DIR);
    if !is_real_dir(&marks) {
        return;
    }
    for entry in fs::read_dir(&marks)
        .into_iter()
        .flatten()
        .take(MAX_MARKS)
        .flatten()
    {
        let Ok(session) = entry.file_name().into_string() else {
            continue;
        };
        let Some(owner) = read_mark(&entry.path()).and_then(|m| DisposableOwner::from_mark(&m))
        else {
            continue;
        };
        let unused = std::iter::once(entry.path())
            .chain(
                session_paths(data, &session)
                    .into_iter()
                    .map(|(path, _)| path),
            )
            .filter(|path| fs::symlink_metadata(path).is_ok())
            // The host reads conversations when it looks for their names: a read is no use.
            .all(|path| {
                inspect(&path, false, false).is_some_and(|tree| is_idle(tree.last_used, now))
            });
        if unused {
            let _ = remove_owned(data, &session, &owner);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tree {
    /// The newest write or change (and read) anywhere in the entry.
    last_used: SystemTime,
    id: (u64, u64),
}

#[cfg(unix)]
pub(super) fn identity(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

#[cfg(not(unix))]
pub(super) fn identity(_meta: &fs::Metadata) -> (u64, u64) {
    (0, 0)
}

/// Read `path` completely, never through a link. None: it holds something that must stay (a Git
/// checkout, a socket, pipe or device, another file system) or cannot be read. `renamed`: this module
/// just renamed the entry, so its own change time says nothing.
fn inspect(path: &Path, renamed: bool, reads: bool) -> Option<Tree> {
    let top = fs::symlink_metadata(path).ok()?;
    let mut tree = Tree {
        last_used: last_used(&top, !renamed, reads),
        id: identity(&top),
    };
    let known = |kind: fs::FileType| kind.is_dir() || kind.is_file() || kind.is_symlink();
    if !known(top.file_type()) {
        return None;
    }
    let mut seen = 0;
    let mut folders = Vec::new();
    if top.is_dir() {
        folders.push(path.to_path_buf());
    }
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).ok()? {
            let entry = entry.ok()?;
            let meta = entry.metadata().ok()?;
            seen += 1;
            if seen > MAX_TREE_ENTRIES
                || entry.file_name() == ".git"
                || !known(meta.file_type())
                || identity(&meta).0 != tree.id.0
            {
                return None;
            }
            tree.last_used = tree.last_used.max(last_used(&meta, true, reads));
            if meta.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    Some(tree)
}

#[cfg(unix)]
fn last_used(meta: &fs::Metadata, changes: bool, reads: bool) -> SystemTime {
    use std::os::unix::fs::MetadataExt;
    let at =
        |secs: i64| SystemTime::UNIX_EPOCH + Duration::from_secs(u64::try_from(secs).unwrap_or(0));
    let mut newest = meta.modified().unwrap_or_else(|_| SystemTime::now());
    if changes {
        newest = newest.max(at(meta.ctime()));
    }
    // Listing a folder reads it, and this module lists every folder.
    if reads && meta.is_file() {
        newest = newest.max(at(meta.atime()));
    }
    newest
}

#[cfg(not(unix))]
fn last_used(meta: &fs::Metadata, _changes: bool, _reads: bool) -> SystemTime {
    let now = SystemTime::now();
    // An unpacked file keeps its old time; it came here when it was created.
    meta.modified()
        .unwrap_or(now)
        .max(meta.created().unwrap_or(now))
}

/// Remove the entries of a temp folder nothing used for [IDLE]. The folder itself stays: a program that
/// still runs may have it as its temp folder. `open` is asked only when something is to go.
fn sweep_temp(root: &Path, now: SystemTime, open: fn() -> Option<OpenPaths>) {
    let Some(root) = root
        .parent()
        .zip(root.file_name())
        .and_then(|(parent, name)| Some(fs::canonicalize(parent).ok()?.join(name)))
        .filter(|root| is_real_dir(root))
    else {
        return;
    };
    let idle: Vec<(PathBuf, Tree)> = fs::read_dir(&root)
        .into_iter()
        .flatten()
        .flatten()
        // The host is checking or deleting these.
        .filter(|e| !e.file_name().to_string_lossy().starts_with(CHECKED_PREFIX))
        .filter_map(|e| Some((e.path(), inspect(&e.path(), false, true)?)))
        .filter(|(_, tree)| is_idle(tree.last_used, now))
        .collect();
    if idle.is_empty() {
        return;
    }
    // Not known what is in use: nothing goes.
    let Some(open) = open() else {
        return;
    };
    for (path, before) in idle {
        if holds(&open, &path) {
            continue;
        }
        let aside = root.join(format!("{ASIDE_PREFIX}{}", uuid::Uuid::new_v4().simple()));
        if fs::rename(&path, &aside).is_err() {
            continue;
        }
        let unchanged = inspect(&aside, true, true)
            .is_some_and(|after| after.id == before.id && after.last_used <= before.last_used);
        if unchanged {
            let _ = delete(&aside);
        } else if fs::symlink_metadata(&path).is_err() {
            let _ = fs::rename(&aside, &path);
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
