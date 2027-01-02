//! TOCTOU-safe streaming file reader for workspace document content search (PRD Part 3 §2.2).
//!
//! Security invariants:
//! - Never follows symlinks (`O_NOFOLLOW` on Unix via [`super::anchored`];
//!   `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS`, `FILE_TYPE_DISK`, and
//!   `GetFinalPathNameByHandleW` handle-bound containment on Windows).
//! - Verifies regular-file kind (`S_ISREG`), root containment, `.git` exclusion, host data-dir
//!   exclusion (fd-based on Unix), and [`super::policy::is_sensitive_path`]
//!   (`AccessPurpose::WorkspaceConfined` on full absolute paths).
//! - Streams line-by-line from the already-validated `File` descriptor using a bounded `BufReader`
//!   (never re-opens by path string and never loads giant files wholesale into memory).
//! - Pins file identity `(dev, ino)` (Unix) or `(volume_serial, file_index)` (Windows) before
//!   streaming and re-verifies after streaming, discarding matches on mismatch.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use goat2_host_kit::fenced_files::FencedFolder;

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
    #[cfg(windows)]
    expected_path: String,
}

#[cfg(unix)]
fn is_symlink_open_err(err: &io::Error) -> bool {
    matches!(
        err.raw_os_error(),
        Some(libc::ELOOP | libc::ENOTDIR | libc::EISDIR)
    )
}

#[cfg(windows)]
fn strip_windows_verbatim(path: &str) -> &str {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return rest;
    }
    path.strip_prefix(r"\\?\").unwrap_or(path)
}

#[cfg(windows)]
fn normalize_windows_path(path: &Path) -> String {
    strip_windows_verbatim(&path.to_string_lossy())
        .replace('/', "\\")
        .to_lowercase()
}

#[cfg(windows)]
pub(crate) fn windows_handle_info(
    file: &File,
) -> io::Result<windows_sys::Win32::Storage::FileSystem::BY_HANDLE_FILE_INFORMATION> {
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
    Ok(info)
}

#[cfg(windows)]
fn windows_file_info(file: &File) -> io::Result<(u32, FileIdentity)> {
    let info = windows_handle_info(file)?;
    let index = ((info.nFileIndexHigh as u64) << 32) | (info.nFileIndexLow as u64);
    Ok((
        info.dwFileAttributes,
        FileIdentity(info.dwVolumeSerialNumber as u64, index),
    ))
}

/// Whether an open file is the one at `path`, a canonical path: no folder on the way was a link when
/// it was opened.
#[cfg(windows)]
pub(crate) fn opened_at(file: &File, path: &Path) -> bool {
    windows_final_path(file)
        .is_ok_and(|real| normalize_windows_path(&real) == normalize_windows_path(path))
}

#[cfg(windows)]
fn windows_final_path(file: &File) -> io::Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_TYPE_DISK, GetFileType, GetFinalPathNameByHandleW,
    };

    let handle = file.as_raw_handle() as HANDLE;
    // SAFETY: `file` holds a live OS file handle for the duration of these kernel32 calls.
    if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    // SAFETY: null buffer queries the required UTF-16 length for the live handle.
    let needed = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, 0) };
    if needed == 0 || needed > 32_768 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0u16; needed as usize];
    // SAFETY: `buffer` has `needed` writable UTF-16 elements.
    let written = unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), needed, 0) };
    if written == 0 || written >= needed {
        return Err(io::Error::last_os_error());
    }
    let raw = std::ffi::OsString::from_wide(&buffer[..written as usize]);
    Ok(std::path::PathBuf::from(strip_windows_verbatim(
        &raw.to_string_lossy(),
    )))
}

#[cfg(unix)]
fn open_validated(
    ctx: &StreamSearchContext<'_>,
    relative: &Path,
    _absolute: &Path,
) -> Result<Option<ValidatedFile>, ()> {
    if let Some(work) = ctx.fenced {
        return open_fenced(ctx, work, relative);
    }
    let avoid = ctx.excluded.and_then(Excluded::id);
    let opened =
        match super::anchored::open_file_in_with_parent_excluding(ctx.held, relative, avoid) {
            Ok(Some(opened)) => opened,
            Ok(None) => return Ok(None),
            Err(err) if is_symlink_open_err(&err) => return Ok(None),
            Err(_) => return Err(()),
        };
    let (parent_fd, file, leaf) = opened;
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

/// [open_validated] through the guard of an agent behind the Vault fence.
#[cfg(unix)]
fn open_fenced(
    ctx: &StreamSearchContext<'_>,
    work: &FencedFolder,
    relative: &Path,
) -> Result<Option<ValidatedFile>, ()> {
    // A refusal, a link and a file that is gone are left out alike.
    let Ok(file) = work.read(relative) else {
        return Ok(None);
    };
    let len = file.metadata().map_err(|_| ())?.len();
    let (dev, ino) = super::anchored::file_identity(&file).map_err(|_| ())?;
    let folder = relative.parent().unwrap_or(Path::new(""));
    Ok(Some(ValidatedFile {
        file,
        len,
        before_id: FileIdentity(dev, ino),
        parent_fd: super::anchored::open_dir_in(ctx.held, folder).map_err(|_| ())?,
        leaf: relative.file_name().ok_or(())?.to_os_string(),
    }))
}

#[cfg(windows)]
fn open_validated(
    ctx: &StreamSearchContext<'_>,
    relative: &Path,
    absolute: &Path,
) -> Result<Option<ValidatedFile>, ()> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT,
    };

    // There is no Vault fence on this system.
    if ctx.fenced.is_some() {
        return Err(());
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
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
    let final_path = windows_final_path(&file).map_err(|_| ())?;
    let expected_path = normalize_windows_path(&ctx.root.join(relative));
    // Handle-bound final path must match the expected non-reparse path under `root`, rejecting
    // any intermediate directory symlink or NTFS junction.
    if normalize_windows_path(&final_path) != expected_path {
        return Ok(None);
    }
    if policy::is_sensitive_path(&final_path, AccessPurpose::WorkspaceConfined) {
        return Ok(None);
    }
    if let Some(excluded) = ctx.excluded
        && excluded.holds(ctx.root, &final_path)
    {
        return Ok(None);
    }
    Ok(Some(ValidatedFile {
        file,
        len: meta.len(),
        before_id,
        expected_path,
    }))
}

#[cfg(not(any(unix, windows)))]
fn open_validated(
    ctx: &StreamSearchContext<'_>,
    relative: &Path,
    absolute: &Path,
) -> Result<Option<ValidatedFile>, ()> {
    // There is no Vault fence on this system.
    if ctx.fenced.is_some() {
        return Err(());
    }
    let lmeta = std::fs::symlink_metadata(absolute).map_err(|_| ())?;
    if lmeta.file_type().is_symlink() || !lmeta.is_file() {
        return Ok(None);
    }
    let canonical = std::fs::canonicalize(absolute).map_err(|_| ())?;
    if canonical != ctx.root.join(relative) {
        return Ok(None);
    }
    if policy::is_sensitive_path(&canonical, AccessPurpose::WorkspaceConfined) {
        return Ok(None);
    }
    if let Some(excluded) = ctx.excluded
        && excluded.holds(ctx.root, &canonical)
    {
        return Ok(None);
    }
    let file = File::open(&canonical).map_err(|_| ())?;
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
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT,
        };

        let Ok((attrs, after_id)) = windows_file_info(&opened.file) else {
            return false;
        };
        if (attrs & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)) != 0
            || after_id != opened.before_id
        {
            return false;
        }
        let Ok(final_path) = windows_final_path(&opened.file) else {
            return false;
        };
        if normalize_windows_path(&final_path) != opened.expected_path {
            return false;
        }
        let Ok(probe) = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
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
    pub(super) excluded: Option<&'a Excluded>,
    /// The same root, when an agent behind the Vault fence searches. Its guard then opens the files.
    pub(super) fenced: Option<&'a FencedFolder>,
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
    if policy::is_sensitive_path(absolute, AccessPurpose::WorkspaceConfined) {
        return StreamFileOutcome::Skipped;
    }
    if let Some(excluded) = ctx.excluded
        && excluded.holds(ctx.root, absolute)
    {
        return StreamFileOutcome::Skipped;
    }

    let mut opened = match open_validated(ctx, relative, absolute) {
        Ok(Some(f)) => f,
        Ok(None) => return StreamFileOutcome::Skipped,
        Err(()) => return StreamFileOutcome::Error,
    };

    let mut reader = BufReader::with_capacity(16 * 1024, opened.file.by_ref().take(ctx.max_bytes));
    // Upfront binary sniff on the first buffered chunk before emitting any match.
    match reader.fill_buf() {
        Ok(buf) if buf.contains(&0) => return StreamFileOutcome::Skipped,
        Ok(_) => {}
        Err(_) => return StreamFileOutcome::Error,
    }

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

    // If we stopped before EOF (per-file cap, global limit/budget, deadline, or cancel), finish
    // scanning the remaining capped bytes for NUL so binary files with a text header never leak
    // staged matches. If deadline/cancel interrupts before verification finishes, fail closed and
    // discard staged matches from this unverified file.
    if stopped_file || stopped_global {
        let mut probe = [0u8; 8192];
        loop {
            if Instant::now() > ctx.deadline
                || ctx.cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
            {
                return StreamFileOutcome::Error;
            }
            match reader.read(&mut probe) {
                Ok(0) => break,
                Ok(n) => {
                    if probe[..n].contains(&0) {
                        return StreamFileOutcome::Skipped;
                    }
                }
                Err(_) => return StreamFileOutcome::Error,
            }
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

    #[cfg(unix)]
    pub(crate) struct Guard;

    #[cfg(unix)]
    impl Drop for Guard {
        fn drop(&mut self) {
            HOOK.with(|h| *h.borrow_mut() = None);
        }
    }

    #[cfg(unix)]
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

    pub(crate) fn has_active_hook() -> bool {
        HOOK.with(|h| h.borrow().is_some())
    }
}
