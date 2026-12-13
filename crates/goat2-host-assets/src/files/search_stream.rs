//! TOCTOU-safe streaming file reader for workspace document content search (PRD Part 3 §2.2).
//!
//! Security invariants:
//! - Never follows symlinks (`O_NOFOLLOW` on Unix via [`super::anchored`];
//!   `FILE_FLAG_OPEN_REPARSE_POINT` + reparse-attribute check on Windows).
//! - Verifies regular-file kind (`S_ISREG`), root containment, `.git` exclusion, host data-dir
//!   exclusion, and [`super::policy::is_sensitive_path`] (`AccessPurpose::WorkspaceConfined`).
//! - Streams line-by-line from the already-validated `File` descriptor using a bounded `BufReader`
//!   (never re-opens by path string and never loads giant files wholesale into memory).
//! - Pins file identity `(dev, ino)` (Unix) or `(volume_serial, file_index)` (Windows) before
//!   streaming and re-verifies after streaming, discarding matches on mismatch.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use super::policy::{self, AccessPurpose};
use super::search::Excluded;

/// Default context window before a match start in UTF-8 scalar values.
pub const CONTEXT_SNIPPET_BEFORE_CHARS: usize = 48;
/// Default context window after a match start in UTF-8 scalar values.
pub const CONTEXT_SNIPPET_AFTER_CHARS: usize = 128;

/// Smartcase: case-sensitive iff `pattern` contains any Unicode uppercase character.
#[must_use]
pub fn smartcase_sensitive(pattern: &str) -> bool {
    pattern.chars().any(char::is_uppercase)
}

/// Extracts a UTF-8 char-boundary-safe context snippet around `match_byte_start` with at most
/// `before_chars` scalar values before and `after_chars` scalar values after `match_byte_start`.
#[must_use]
pub fn context_snippet(
    line: &str,
    match_byte_start: usize,
    before_chars: usize,
    after_chars: usize,
) -> String {
    if line.is_empty() {
        return String::new();
    }
    let mut pivot = match_byte_start.min(line.len());
    while pivot > 0 && !line.is_char_boundary(pivot) {
        pivot -= 1;
    }
    let start_byte = line[..pivot]
        .char_indices()
        .rev()
        .nth(before_chars.saturating_sub(1))
        .map_or(0, |(idx, _)| if before_chars == 0 { pivot } else { idx });
    let end_byte = if after_chars == 0 {
        pivot
    } else {
        line[pivot..]
            .char_indices()
            .nth(after_chars)
            .map_or(line.len(), |(off, _)| pivot + off)
    };
    line[start_byte..end_byte].to_owned()
}

/// Outcome of streaming a single file for content search.
pub(super) enum StreamFileOutcome {
    /// File was scanned cleanly; `truncated` is true when bytes past `max_bytes` or deadline/cancel
    /// stopped the scan early.
    Scanned {
        truncated: bool,
        stopped_global: bool,
    },
    /// File was skipped (symlink, non-regular file, binary NUL byte, `.git`, or sensitive path).
    Skipped,
    /// File could not be read, vanished, or failed post-read TOCTOU identity verification.
    /// Callers must discard any staged matches for this file and mark the search incomplete.
    Error,
}

/// Control flow returned by the per-line visitor callback.
pub(super) enum LineControl {
    Continue,
    StopFile,
    StopAll,
}

/// Platform file identity tuple: `(dev, ino)` on Unix, `(volume_serial, file_index)` on Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileIdentity(u64, u64);

struct ValidatedFile {
    file: File,
    len: u64,
    before_id: FileIdentity,
    #[cfg(unix)]
    parent_fd: std::os::fd::OwnedFd,
    #[cfg(unix)]
    leaf: std::ffi::OsString,
}

fn is_symlink_open_err(err: &io::Error) -> bool {
    #[cfg(unix)]
    {
        matches!(
            err.raw_os_error(),
            Some(libc::ELOOP | libc::ENOTDIR | libc::EISDIR)
        )
    }
    #[cfg(not(unix))]
    {
        let _ = err;
        false
    }
}

#[cfg(windows)]
fn windows_file_info(file: &File) -> io::Result<(u32, FileIdentity)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `file.as_raw_handle()` is a valid open file handle and `info` is a valid out-pointer.
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut info) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let index = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
    Ok((
        info.dwFileAttributes,
        FileIdentity(info.dwVolumeSerialNumber as u64, index),
    ))
}

#[cfg(unix)]
fn open_validated(
    _root: &Path,
    held: &std::os::fd::OwnedFd,
    relative: &Path,
    _absolute: &Path,
) -> Result<Option<ValidatedFile>, ()> {
    let (parent_fd, file, leaf) = match super::anchored::open_file_in_with_parent(held, relative) {
        Ok(opened) => opened,
        Err(err) if is_symlink_open_err(&err) => return Ok(None),
        Err(_) => return Err(()),
    };
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.is_file() {
        return Ok(None);
    }
    let (dev, ino) = super::anchored::file_identity(&file).map_err(|_| ())?;
    Ok(Some(ValidatedFile {
        file,
        len: meta.len(),
        before_id: FileIdentity(dev, ino),
        parent_fd,
        leaf,
    }))
}

#[cfg(windows)]
fn open_validated(
    root: &Path,
    _held: &(),
    _relative: &Path,
    absolute: &Path,
) -> Result<Option<ValidatedFile>, ()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(absolute)
        .map_err(|_| ())?;
    let (attrs, before_id) = windows_file_info(&file).map_err(|_| ())?;
    if (attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) != 0 {
        return Ok(None);
    }
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.is_file() {
        return Ok(None);
    }
    let canonical = std::fs::canonicalize(absolute).map_err(|_| ())?;
    if !canonical.starts_with(root) {
        return Ok(None);
    }
    Ok(Some(ValidatedFile {
        file,
        len: meta.len(),
        before_id,
    }))
}

#[cfg(not(any(unix, windows)))]
fn open_validated(
    root: &Path,
    _held: &(),
    _relative: &Path,
    absolute: &Path,
) -> Result<Option<ValidatedFile>, ()> {
    let lmeta = std::fs::symlink_metadata(absolute).map_err(|_| ())?;
    if lmeta.file_type().is_symlink() || !lmeta.is_file() {
        return Ok(None);
    }
    let canonical = std::fs::canonicalize(absolute).map_err(|_| ())?;
    if !canonical.starts_with(root) {
        return Ok(None);
    }
    let file = File::open(absolute).map_err(|_| ())?;
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.is_file() {
        return Ok(None);
    }
    Ok(Some(ValidatedFile {
        file,
        len: meta.len(),
        before_id: FileIdentity(0, meta.len()),
    }))
}

fn verify_identity_after_read(opened: &ValidatedFile, absolute: &Path) -> bool {
    #[cfg(unix)]
    {
        let _ = absolute;
        let Ok((after_dev, after_ino)) = super::anchored::file_identity(&opened.file) else {
            return false;
        };
        if FileIdentity(after_dev, after_ino) != opened.before_id {
            return false;
        }
        let Ok((entry_dev, entry_ino, is_reg)) =
            super::anchored::identity_at(&opened.parent_fd, &opened.leaf)
        else {
            return false;
        };
        is_reg && FileIdentity(entry_dev, entry_ino) == opened.before_id
    }
    #[cfg(windows)]
    {
        let Ok((attrs, after_id)) = windows_file_info(&opened.file) else {
            return false;
        };
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
        };
        if (attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) != 0 {
            return false;
        }
        if after_id != opened.before_id {
            return false;
        }
        // Re-open the path with FILE_FLAG_OPEN_REPARSE_POINT to verify it still names the same file.
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        let Ok(probe) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(absolute)
        else {
            return false;
        };
        matches!(
            windows_file_info(&probe),
            Ok((p_attrs, p_id))
                if (p_attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) == 0
                    && p_id == opened.before_id
        )
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::fs::symlink_metadata(absolute)
            .is_ok_and(|now| !now.file_type().is_symlink() && now.is_file())
    }
}

/// Shared per-search context for [`stream_search_file`].
pub(super) struct StreamSearchContext<'a> {
    pub(super) root: &'a Path,
    #[cfg(unix)]
    pub(super) held: &'a std::os::fd::OwnedFd,
    #[cfg(not(unix))]
    pub(super) held: &'a (),
    pub(super) excluded: Option<&'a Excluded>,
    pub(super) max_bytes: u64,
    pub(super) deadline: Instant,
    pub(super) cancel: Option<&'a AtomicBool>,
}

/// Validates path containment/sensitivity, opens without following symlinks, streams line-by-line
/// up to `ctx.max_bytes`, and verifies `(dev, ino)` identity after reading.
pub(super) fn stream_search_file(
    ctx: &StreamSearchContext<'_>,
    relative_str: &str,
    absolute: &Path,
    mut on_line: impl FnMut(u64, &str) -> LineControl,
) -> StreamFileOutcome {
    let relative = Path::new(relative_str);
    if relative.as_os_str().is_empty()
        || relative.components().any(|c| match c {
            Component::Normal(name) => name == ".git",
            _ => true,
        })
    {
        return StreamFileOutcome::Skipped;
    }
    if policy::is_sensitive_path(relative, AccessPurpose::WorkspaceConfined) {
        return StreamFileOutcome::Skipped;
    }
    if let Some(excluded) = ctx.excluded
        && excluded.holds(ctx.root, absolute)
    {
        return StreamFileOutcome::Skipped;
    }

    let mut opened = match open_validated(ctx.root, ctx.held, relative, absolute) {
        Ok(Some(f)) => f,
        Ok(None) => return StreamFileOutcome::Skipped,
        Err(()) => return StreamFileOutcome::Error,
    };

    let mut reader = BufReader::with_capacity(16 * 1024, opened.file.by_ref().take(ctx.max_bytes));
    let mut line_buf = Vec::with_capacity(256);
    let mut bytes_read = 0u64;
    let mut line_number = 0u64;
    let mut stopped_file = false;
    let mut stopped_global = false;

    loop {
        if Instant::now() > ctx.deadline
            || ctx.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            stopped_global = true;
            break;
        }
        line_buf.clear();
        match reader.read_until(b'\n', &mut line_buf) {
            Ok(0) => break,
            Ok(n) => {
                bytes_read = bytes_read.saturating_add(n as u64);
                if line_buf.contains(&0) {
                    return StreamFileOutcome::Skipped;
                }
                if line_buf.last() == Some(&b'\n') {
                    line_buf.pop();
                    if line_buf.last() == Some(&b'\r') {
                        line_buf.pop();
                    }
                }
                line_number += 1;
                let line = String::from_utf8_lossy(&line_buf);
                match on_line(line_number, &line) {
                    LineControl::Continue => {}
                    LineControl::StopFile => {
                        stopped_file = true;
                        break;
                    }
                    LineControl::StopAll => {
                        stopped_global = true;
                        break;
                    }
                }
            }
            Err(_) => return StreamFileOutcome::Error,
        }
    }

    drop(reader);

    #[cfg(test)]
    toctou_hook::run(relative);

    if !verify_identity_after_read(&opened, absolute) {
        tracing::warn!(
            path = %relative_str,
            "discarding content search matches after TOCTOU file identity change"
        );
        return StreamFileOutcome::Error;
    }

    let cut = opened.len > bytes_read && !stopped_file && !stopped_global;
    StreamFileOutcome::Scanned {
        truncated: cut || stopped_file || stopped_global,
        stopped_global,
    }
}

#[cfg(test)]
pub(crate) mod toctou_hook {
    use std::cell::RefCell;
    use std::path::Path;

    type Hook = Box<dyn FnMut(&Path)>;

    thread_local! {
        static HOOK: RefCell<Option<Hook>> = RefCell::new(None);
    }

    pub(crate) struct Guard;

    impl Drop for Guard {
        fn drop(&mut self) {
            HOOK.with(|h| *h.borrow_mut() = None);
        }
    }

    pub(crate) fn install(hook: impl FnMut(&Path) + 'static) -> Guard {
        HOOK.with(|h| *h.borrow_mut() = Some(Box::new(hook)));
        Guard
    }

    pub(super) fn run(relative: &Path) {
        HOOK.with(|h| {
            if let Some(cb) = h.borrow_mut().as_mut() {
                cb(relative);
            }
        });
    }
}
