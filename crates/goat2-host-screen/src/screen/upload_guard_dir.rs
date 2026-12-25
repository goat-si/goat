//! Staging a whole directory for an `<input type="file" webkitdirectory>`.
//!
//! Chromium enumerates the directory itself, hidden files included, so every entry is checked and one bad
//! entry refuses the whole upload. A listing only gives names. Each file is then opened from the authorized
//! root without following a link in any part of its path and copied from that open file, so a folder
//! that is swapped for a link while it is read cannot add anything. The limits match the desktop's check
//! (apps/desktop/src/preview/automation/UploadDirectoryGuard.ts).

use super::{StagedUpload, is_sensitive_upload_path, open_under_canonical_root, sanitize_basename};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug)]
pub(super) struct DirectoryLimits {
    pub(super) files: usize,
    /// Files and folders together, so a tree of empty folders is bounded too.
    pub(super) entries: usize,
    pub(super) depth: usize,
    pub(super) bytes: u64,
}

pub(super) const DIRECTORY_LIMITS: DirectoryLimits = DirectoryLimits {
    files: 1_000,
    entries: 4_000,
    depth: 16,
    bytes: 100 * 1024 * 1024,
};

/// Bytes of staged directories this process may keep at once: open tabs hold theirs until they close.
const MAX_HELD_BYTES: u64 = 1024 * 1024 * 1024;
static HELD_BYTES: AtomicU64 = AtomicU64::new(0);

/// A share of [MAX_HELD_BYTES], given back when the staging folder goes.
#[derive(Debug, Default)]
struct HeldBytes(u64);

impl HeldBytes {
    fn grow(&mut self, bytes: u64) -> bool {
        let taken = HELD_BYTES.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |held| {
            held.checked_add(bytes).filter(|sum| *sum <= MAX_HELD_BYTES)
        });
        if taken.is_ok() {
            self.0 += bytes;
        }
        taken.is_ok()
    }
}

impl Drop for HeldBytes {
    fn drop(&mut self) {
        HELD_BYTES.fetch_sub(self.0, Ordering::SeqCst);
    }
}

/// RAII handle for a private (`0700` on Unix) upload staging directory.
/// Automatically removes the staged file(s) when the owning tab closes or drops.
pub(crate) struct StagedUploadDir {
    path: PathBuf,
    /// What a staged directory holds of the process-wide limit; given back on drop.
    #[allow(dead_code)] // reason: read by its own Drop
    held: HeldBytes,
}

impl Drop for StagedUploadDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

impl StagedUploadDir {
    pub(super) fn new(path: PathBuf) -> Self {
        Self {
            path,
            held: HeldBytes::default(),
        }
    }
}

/// A new private (`0700` on Unix) folder for staged uploads.
pub(super) fn new_staging_dir() -> Result<PathBuf, &'static str> {
    let path = std::env::temp_dir().join(format!("goat2-up-{}", crate::util::new_id("s")));
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder
        .create(&path)
        .map_err(|_| "failed to create upload staging dir")?;
    Ok(path)
}

fn is_plain_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink())
}

/// Whether `segments` below the canonical root name a directory reached without any link.
pub(super) fn is_directory_under(canonical_root: &Path, segments: &[&OsStr]) -> bool {
    let mut at = canonical_root.to_path_buf();
    segments.iter().all(|segment| {
        at.push(segment);
        is_plain_directory(&at)
    })
}

/// The name as it is staged. A name that would have to change is refused: two of them could meet.
fn staged_name(name: &OsStr) -> Result<String, &'static str> {
    let clean = sanitize_basename(name);
    if OsStr::new(&clean) == name {
        Ok(clean)
    } else {
        Err("upload directory contains a name that cannot be uploaded")
    }
}

pub(super) fn stage_directory(
    canonical_root: &Path,
    segments: &[&OsStr],
    limits: DirectoryLimits,
) -> Result<StagedUpload, &'static str> {
    let leaf = segments.last().ok_or("upload directory has no name")?;
    let staging = new_staging_dir()?;
    let staged_root = fs::canonicalize(&staging).map_err(|_| "staging canonicalize failed")?;
    let mut guard = StagedUploadDir::new(staging);
    let target = staged_root.join(staged_name(leaf)?);
    fs::create_dir(&target).map_err(|_| "failed to create staged directory")?;

    let mut left = limits;
    // Path below the upload root, the staged folder it goes to, and how deep it is.
    let base: Vec<OsString> = segments.iter().map(|s| (*s).to_os_string()).collect();
    let mut pending: Vec<(Vec<OsString>, PathBuf, usize)> = vec![(base, target.clone(), 0)];
    while let Some((from, to, depth)) = pending.pop() {
        let source: PathBuf = canonical_root.join(from.iter().collect::<PathBuf>());
        for entry in fs::read_dir(&source).map_err(|_| "upload directory is not readable")? {
            let entry = entry.map_err(|_| "upload directory is not readable")?;
            left.entries = left
                .entries
                .checked_sub(1)
                .ok_or("upload directory holds too many entries")?;
            let name = entry.file_name();
            let mut path = from.clone();
            path.push(name.clone());
            // The whole path: some credential folders are only known by their parent (.config/gh).
            if is_sensitive_upload_path(&canonical_root.join(path.iter().collect::<PathBuf>())) {
                return Err("upload directory contains a credential file or folder");
            }
            let staged = to.join(staged_name(&name)?);
            let kind = entry
                .file_type()
                .map_err(|_| "upload directory is not readable")?;
            if kind.is_symlink() {
                return Err("upload directory contains a symbolic link");
            }
            if kind.is_dir() {
                if depth + 1 > limits.depth {
                    return Err("upload directory is nested too deeply");
                }
                fs::create_dir(&staged).map_err(|_| "failed to create staged directory")?;
                pending.push((path, staged, depth + 1));
                continue;
            }
            if !kind.is_file() {
                return Err("upload directory contains something other than files and folders");
            }
            left.files = left
                .files
                .checked_sub(1)
                .ok_or("upload directory holds too many files")?;
            let parts: Vec<&OsStr> = path.iter().map(OsString::as_os_str).collect();
            let file = open_under_canonical_root(canonical_root, &parts)?;
            copy_open_file(file, &staged, &mut left.bytes, &mut guard.held)?;
        }
    }
    if left.files == limits.files {
        return Err("upload directory holds no files");
    }
    Ok(StagedUpload {
        dir: guard,
        root: staged_root,
        path: target,
        is_directory: true,
    })
}

/// Copies an open file, counting what is really read: the file may grow meanwhile.
fn copy_open_file(
    mut from: fs::File,
    to: &Path,
    left: &mut u64,
    held: &mut HeldBytes,
) -> Result<(), &'static str> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let mut out = options
        .open(to)
        .map_err(|_| "failed to create staged upload file")?;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = from
            .read(&mut buf)
            .map_err(|_| "failed to read verified upload file")?;
        if read == 0 {
            return Ok(());
        }
        *left = left
            .checked_sub(read as u64)
            .ok_or("upload directory is too large")?;
        if !held.grow(read as u64) {
            return Err("too many uploaded directories are open");
        }
        out.write_all(&buf[..read])
            .map_err(|_| "failed to write staged upload file")?;
    }
}
