//! Confined file operations for the skill approval gate. Every path is walked from the canonical
//! scope root with `lstat`; links (symlinks, junctions and other reparse points) are refused; files
//! open without following a final link; create and rename never replace an existing file.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{MAX_SKILL_APPROVAL_FILE_BYTES, RESOURCE_DIRS, fold_case, sha256_hex};

/// Entries the delete and rename classification scans before it gives up (fail closed).
const MAX_SCAN_ENTRIES: usize = 4096;
/// Folder depth the same scan descends before it gives up (fail closed).
const MAX_SCAN_DEPTH: usize = 6;
/// Symlink hops the alias check follows before it gives up (fail closed).
const MAX_LINK_HOPS: usize = 8;

#[derive(Debug)]
pub(super) enum FsError {
    /// The disk no longer matches the proposal (SHA-256 of what is there now, when readable).
    Drift(Option<String>),
    /// A folder on the path is a link or not a folder, or the path leaves the root.
    Unsafe(&'static str),
    /// The file itself is a link or not a regular file.
    NotRegular,
    NotFound,
    Exists,
    TooLarge,
    Io(io::ErrorKind),
}

impl From<io::Error> for FsError {
    fn from(err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::NotFound => Self::NotFound,
            kind => Self::Io(kind),
        }
    }
}

/// A regular file read in full (bounded), with the metadata of the open handle.
pub(super) struct Current {
    pub(super) bytes: Vec<u8>,
    pub(super) meta: Metadata,
    pub(super) path: PathBuf,
}

pub(in super::super) fn is_link_like(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    false
}

#[derive(Clone, Copy)]
enum Missing {
    Refuse,
    Allow,
    Create,
}

/// Walks from the canonical `root` to the folder holding `rel`, refusing links and non-folders.
/// Returns the canonical folder, or `None` when a folder is missing and `missing` allows it.
/// With `Missing::Create` each missing folder is created on its own and checked again.
fn confined_parent(
    root: &Path,
    rel: &[String],
    missing: Missing,
) -> Result<Option<PathBuf>, FsError> {
    let Some((_, folders)) = rel.split_last() else {
        return Err(FsError::Unsafe("the path is empty"));
    };
    let mut current = root.to_path_buf();
    for folder in folders {
        current.push(folder);
        match fs::symlink_metadata(&current) {
            Ok(meta) => check_folder(&meta)?,
            Err(err) if err.kind() == io::ErrorKind::NotFound => match missing {
                Missing::Refuse => return Err(FsError::NotFound),
                Missing::Allow => return Ok(None),
                Missing::Create => {
                    match fs::create_dir(&current) {
                        Ok(()) => {}
                        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                        Err(err) => return Err(err.into()),
                    }
                    check_folder(&fs::symlink_metadata(&current)?)?;
                }
            },
            Err(err) => return Err(err.into()),
        }
    }
    let canonical = fs::canonicalize(&current)?;
    if !canonical.starts_with(root) {
        return Err(FsError::Unsafe("the path leaves the skill root"));
    }
    Ok(Some(canonical))
}

fn check_folder(meta: &Metadata) -> Result<(), FsError> {
    if is_link_like(meta) {
        return Err(FsError::Unsafe("a folder on the path is a link"));
    }
    if !meta.is_dir() {
        return Err(FsError::Unsafe("a folder on the path is not a folder"));
    }
    Ok(())
}

fn file_name(rel: &[String]) -> Result<&str, FsError> {
    rel.last()
        .map(String::as_str)
        .ok_or(FsError::Unsafe("the path is empty"))
}

/// Succeeds when nothing (not even a dangling link) exists at `rel`.
pub(super) fn probe_absent(root: &Path, rel: &[String]) -> Result<(), FsError> {
    let Some(parent) = confined_parent(root, rel, Missing::Allow)? else {
        return Ok(());
    };
    match fs::symlink_metadata(parent.join(file_name(rel)?)) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(FsError::Exists),
        Err(err) => Err(err.into()),
    }
}

/// Reads the regular file at `rel` in full. Larger than the cap is an error, never a truncated read.
pub(super) fn read_existing(root: &Path, rel: &[String]) -> Result<Current, FsError> {
    let parent = confined_parent(root, rel, Missing::Refuse)?.ok_or(FsError::NotFound)?;
    let path = parent.join(file_name(rel)?);
    let link_meta = fs::symlink_metadata(&path)?;
    if is_link_like(&link_meta) || !link_meta.is_file() {
        return Err(FsError::NotRegular);
    }
    let file = open_nofollow(&path)?;
    let meta = file.metadata()?;
    if is_link_like(&meta) || !meta.is_file() {
        return Err(FsError::NotRegular);
    }
    let bytes = read_capped(file, &meta)?;
    Ok(Current { bytes, meta, path })
}

fn read_capped(file: File, meta: &Metadata) -> Result<Vec<u8>, FsError> {
    let cap = MAX_SKILL_APPROVAL_FILE_BYTES as u64;
    if meta.len() > cap {
        return Err(FsError::TooLarge);
    }
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0));
    file.take(cap + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SKILL_APPROVAL_FILE_BYTES {
        return Err(FsError::TooLarge);
    }
    Ok(bytes)
}

#[cfg(unix)]
fn open_nofollow(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    // O_NONBLOCK: a FIFO swapped in after the lstat cannot hang the gate.
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
}

#[cfg(windows)]
fn open_nofollow(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // Opens a reparse point itself; the handle's attributes then show it and the read is refused.
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

#[cfg(not(any(unix, windows)))]
fn open_nofollow(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// SHA-256 of a regular file for a drift report, or `None` when it is not one.
fn hash_regular(path: &Path) -> Option<String> {
    let link_meta = fs::symlink_metadata(path).ok()?;
    if is_link_like(&link_meta) || !link_meta.is_file() {
        return None;
    }
    let file = open_nofollow(path).ok()?;
    let meta = file.metadata().ok()?;
    if is_link_like(&meta) || !meta.is_file() {
        return None;
    }
    read_capped(file, &meta)
        .ok()
        .map(|bytes| sha256_hex(&bytes))
}

/// Re-reads `rel` right before a write: anything but the same bytes (gone, now a link, grown past
/// the cap, different content) is drift.
fn read_base(root: &Path, rel: &[String], base_sha: &str) -> Result<Current, FsError> {
    match read_existing(root, rel) {
        Ok(current) => {
            let actual = sha256_hex(&current.bytes);
            if actual == base_sha {
                Ok(current)
            } else {
                Err(FsError::Drift(Some(actual)))
            }
        }
        Err(FsError::NotFound | FsError::NotRegular | FsError::TooLarge) => {
            Err(FsError::Drift(None))
        }
        Err(other) => Err(other),
    }
}

fn ensure_absent(target: &Path) -> Result<(), FsError> {
    match fs::symlink_metadata(target) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(FsError::Drift(hash_regular(target))),
        Err(err) => Err(err.into()),
    }
}

pub(super) fn create(root: &Path, rel: &[String], content: &[u8]) -> Result<(), FsError> {
    let parent = confined_parent(root, rel, Missing::Create)?.ok_or(FsError::NotFound)?;
    let target = parent.join(file_name(rel)?);
    ensure_absent(&target)?;
    let temp = write_temp(&parent, content, None)?;
    match temp.persist_noclobber(&target) {
        Ok(()) => Ok(()),
        Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => {
            Err(FsError::Drift(hash_regular(&target)))
        }
        // No atomic no-replace rename on this file system: an exclusive create still never
        // replaces a file that appeared meanwhile.
        Err(err) => {
            drop(err.path);
            write_exclusive(&target, content, None)
        }
    }
}

pub(super) fn modify(
    root: &Path,
    rel: &[String],
    base_sha: &str,
    content: &[u8],
) -> Result<(), FsError> {
    let current = read_base(root, rel, base_sha)?;
    let parent = current
        .path
        .parent()
        .ok_or(FsError::Unsafe("the file has no folder"))?;
    let temp = write_temp(parent, content, Some(&current.meta))?;
    replace(temp, &current.path)
}

pub(super) fn delete(root: &Path, rel: &[String], base_sha: &str) -> Result<(), FsError> {
    let current = read_base(root, rel, base_sha)?;
    match fs::remove_file(&current.path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Err(FsError::Drift(None)),
        Err(err) => Err(err.into()),
    }
}

pub(super) fn rename(
    root: &Path,
    from: &[String],
    to: &[String],
    base_sha: &str,
) -> Result<(), FsError> {
    let source = read_base(root, from, base_sha)?;
    let parent = confined_parent(root, to, Missing::Create)?.ok_or(FsError::NotFound)?;
    let target = parent.join(file_name(to)?);
    ensure_absent(&target)?;
    // A hard link fails when the target exists, so a rename never replaces a file.
    match fs::hard_link(&source.path, &target) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            return Err(FsError::Drift(hash_regular(&target)));
        }
        Err(_) => write_exclusive(&target, &source.bytes, Some(&source.meta))?,
    }
    if let Err(err) = fs::remove_file(&source.path) {
        let _ = fs::remove_file(&target);
        return Err(err.into());
    }
    Ok(())
}

/// Writes `content` to a new temporary file in `parent` (same folder, so the final rename is atomic),
/// copying the permission bits of `mode_from` so a script keeps its executable bit.
fn write_temp(
    parent: &Path,
    content: &[u8],
    mode_from: Option<&Metadata>,
) -> Result<tempfile::TempPath, FsError> {
    let mut file = tempfile::Builder::new()
        .prefix(".goat-skill-")
        .tempfile_in(parent)?;
    file.write_all(content)?;
    #[cfg(unix)]
    if let Some(meta) = mode_from {
        file.as_file().set_permissions(meta.permissions())?;
    }
    #[cfg(not(unix))]
    let _ = mode_from;
    file.as_file().sync_all()?;
    Ok(file.into_temp_path())
}

/// Creates `target` only if nothing is there (never following a link), then writes `content`.
fn write_exclusive(
    target: &Path,
    content: &[u8],
    mode_from: Option<&Metadata>,
) -> Result<(), FsError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.custom_flags(libc::O_NOFOLLOW);
        if let Some(meta) = mode_from {
            options.mode(meta.permissions().mode());
        }
    }
    #[cfg(not(unix))]
    let _ = mode_from;
    let mut file = match options.open(target) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            return Err(FsError::Drift(hash_regular(target)));
        }
        Err(err) => return Err(err.into()),
    };
    if let Err(err) = file.write_all(content).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(target);
        return Err(err.into());
    }
    Ok(())
}

/// Atomically replaces `target`, retrying briefly on Windows while an indexer or antivirus holds it.
fn replace(mut temp: tempfile::TempPath, target: &Path) -> Result<(), FsError> {
    let attempts: u64 = if cfg!(windows) { 5 } else { 1 };
    let mut attempt = 1;
    loop {
        match temp.persist(target) {
            Ok(()) => return Ok(()),
            Err(err)
                if attempt < attempts && err.error.kind() == io::ErrorKind::PermissionDenied =>
            {
                temp = err.path;
                std::thread::sleep(Duration::from_millis(25 * attempt));
                attempt += 1;
            }
            Err(err) => return Err(err.error.into()),
        }
    }
}

/// Every path `path` may really name: canonicalized paths and every hop of a link/reparse-point
/// chain (including symlinked/dangling ancestors and relative paths resolved against `cwd`).
/// Errors (including a chain longer than [MAX_LINK_HOPS] or an unreadable reparse point) mean the
/// caller cannot tell and must fail closed.
pub(super) fn aliases(path: &Path) -> io::Result<Vec<PathBuf>> {
    if path.is_absolute() {
        aliases_from_base(path, None)
    } else {
        let cwd = std::env::current_dir()?;
        aliases_from_base(path, Some(&cwd))
    }
}

pub(super) fn aliases_from_base(path: &Path, cwd: Option<&Path>) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut current = match cwd {
        Some(base) if !path.is_absolute() => {
            let joined = base.join(path);
            out.push(joined.clone());
            joined
        }
        _ => path.to_path_buf(),
    };

    for _ in 0..MAX_LINK_HOPS {
        let Some((probe, meta, suffix)) = nearest_existing_ancestor(&current)? else {
            return Ok(out);
        };
        if is_link_like(&meta) {
            if let (Some(parent), Some(name)) = (probe.parent(), probe.file_name())
                && !parent.as_os_str().is_empty()
            {
                let canon_parent = fs::canonicalize(parent)?;
                let mut at_link = canon_parent.join(name);
                for part in &suffix {
                    at_link.push(part);
                }
                out.push(at_link);
            }
            let target = fs::read_link(&probe)?;
            let mut next = if target.is_absolute() {
                target
            } else if let Some(parent) = probe.parent()
                && !parent.as_os_str().is_empty()
            {
                fs::canonicalize(parent)?.join(target)
            } else {
                target
            };
            for part in &suffix {
                next.push(part);
            }
            out.push(next.clone());
            current = next;
            continue;
        }
        let mut real = fs::canonicalize(&probe)?;
        for part in &suffix {
            real.push(part);
        }
        out.push(real);
        return Ok(out);
    }
    Err(io::Error::other("link chain too long"))
}

fn nearest_existing_ancestor(
    path: &Path,
) -> io::Result<Option<(PathBuf, Metadata, Vec<OsString>)>> {
    let mut probe = path.to_path_buf();
    let mut suffix = Vec::new();
    loop {
        match fs::symlink_metadata(&probe) {
            Ok(meta) => {
                suffix.reverse();
                return Ok(Some((probe, meta, suffix)));
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let Some(name) = probe.file_name().map(OsStr::to_os_string) else {
                    return Ok(None);
                };
                let Some(parent) = probe.parent() else {
                    return Ok(None);
                };
                if parent == probe {
                    return Ok(None);
                }
                suffix.push(name);
                probe = parent.to_path_buf();
            }
            Err(err) => return Err(err),
        }
    }
}

/// Whether the folder at `path` (a link is not followed) holds a `skills` folder, a `SKILL.md`,
/// or (when already inside a `skills` ancestor) a protected resource folder (`scripts`,
/// `references`, `assets`). A folder too large or too deep to scan is an error, so the caller
/// fails closed.
pub(super) fn folder_holds_skills(path: &Path, initially_under_skills: bool) -> io::Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    if is_link_like(&meta) || !meta.is_dir() {
        return Ok(false);
    }
    let mut stack = vec![(path.to_path_buf(), 0usize, initially_under_skills)];
    let mut seen = 0usize;
    while let Some((folder, depth, in_skills)) = stack.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            seen += 1;
            if seen > MAX_SCAN_ENTRIES {
                return Err(io::Error::other("folder too large to scan"));
            }
            let name = fold_case(&entry.file_name().to_string_lossy());
            if name == "skill.md"
                || name == "skills"
                || (in_skills && RESOURCE_DIRS.contains(&name.as_str()))
            {
                return Ok(true);
            }
            let entry_path = entry.path();
            let entry_meta = fs::symlink_metadata(&entry_path)?;
            if entry_meta.is_dir() && !is_link_like(&entry_meta) {
                if depth + 1 >= MAX_SCAN_DEPTH {
                    return Err(io::Error::other("folder too deep to scan"));
                }
                stack.push((entry_path, depth + 1, in_skills));
            }
        }
    }
    Ok(false)
}
