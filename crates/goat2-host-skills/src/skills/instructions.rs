//! In-root symlink containment loader for workspace instruction markdown files
//! (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, etc. — PRD Part 2-03 §3.3, `B100-03`).
//!
//! Security properties:
//! - Symlinked instruction files load ONLY when their canonical `realpath` stays strictly inside
//!   `canonicalize(workspace_root)` (`canon_target != canon_root && canon_target.starts_with(&canon_root)`).
//! - Rejects escaping symlinks, chained escapes, prefix-confused sibling dirs, dangling symlinks,
//!   symlink loops, directories, FIFOs/devices, oversized files, and invalid UTF-8 fail-closed.
//! - On Unix, opens the checked file by walking its canonical path from `/` with `libc::openat`
//!   and `O_NOFOLLOW | O_CLOEXEC` on every component (`O_NONBLOCK` on the final file). A canonical
//!   path holds no symlinks, so a workspace root, ancestor or parent folder swapped for a symlink
//!   after the check makes the open fail instead of being followed, and a FIFO cannot hang it.
//! - Elsewhere (Windows), the final component is opened without following a reparse point and the
//!   path is resolved again after the open; a junction swapped into a parent folder in between is
//!   still followed, so the race-free guarantee is Unix-only.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

/// Default maximum byte size for a single workspace instruction markdown file.
pub const WORKSPACE_INSTRUCTION_MAX_BYTES: usize = 20_000;

/// Standard workspace instruction file names checked by [`discover_workspace_instruction_files`].
pub const DEFAULT_WORKSPACE_INSTRUCTION_FILES: &[&str] = &["AGENTS.md", "CLAUDE.md", "GEMINI.md"];

/// A verified, in-root workspace instruction file loaded with TOCTOU and symlink containment guards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedInstructionFile {
    pub requested_path: PathBuf,
    pub canonical_path: PathBuf,
    pub content: String,
    pub content_hash: String,
}

/// Fail-closed error variants returned by [`read_workspace_instruction_file`].
#[derive(Debug, thiserror::Error)]
pub enum InstructionLoadError {
    #[error("invalid workspace root")]
    InvalidWorkspaceRoot,
    #[error("invalid instruction path")]
    InvalidPath,
    #[error("instruction path escapes workspace root")]
    SymlinkEscape,
    #[error("instruction file not found")]
    NotFound,
    #[error("instruction target is not a regular file")]
    NotAFile,
    #[error("instruction file exceeds maximum size ({max_bytes} bytes)")]
    TooLarge { max_bytes: usize },
    #[error("instruction file is not valid UTF-8")]
    InvalidUtf8,
    #[error("failed to read instruction file: {0}")]
    Io(#[from] io::Error),
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Resolves `candidate` under `workspace_root` and ensures its canonical `realpath` stays strictly
/// inside `canonicalize(workspace_root)`. Returns `(canon_root, canon_target)`.
pub(crate) fn resolve_confined_workspace_path(
    workspace_root: &Path,
    path: &Path,
) -> Result<(PathBuf, PathBuf), InstructionLoadError> {
    if workspace_root.as_os_str().is_empty() {
        return Err(InstructionLoadError::InvalidWorkspaceRoot);
    }
    if path.as_os_str().is_empty() {
        return Err(InstructionLoadError::InvalidPath);
    }
    let canon_root =
        fs::canonicalize(workspace_root).map_err(|_| InstructionLoadError::InvalidWorkspaceRoot)?;
    if !canon_root.is_dir() {
        return Err(InstructionLoadError::InvalidWorkspaceRoot);
    }

    // Reject explicit parent-dir traversal (`..`) in caller-supplied relative paths before resolution.
    if !path.is_absolute() && path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(InstructionLoadError::InvalidPath);
    }

    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else {
        canon_root.join(path)
    };

    let canon_target = fs::canonicalize(&candidate).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => InstructionLoadError::NotFound,
        _ => InstructionLoadError::Io(e),
    })?;

    if canon_target == canon_root {
        return Err(InstructionLoadError::NotAFile);
    }
    if !canon_target.starts_with(&canon_root) {
        return Err(InstructionLoadError::SymlinkEscape);
    }
    Ok((canon_root, canon_target))
}

/// Flags for opening a folder only to walk through it: search (`x`) permission is enough, so a
/// traverse-only ancestor (mode 0311) does not block the walk.
#[cfg(any(target_os = "linux", target_os = "android"))]
const WALK_DIR_FLAGS: libc::c_int = libc::O_PATH | libc::O_DIRECTORY;
#[cfg(target_vendor = "apple")]
const WALK_DIR_FLAGS: libc::c_int = libc::O_SEARCH;
#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))
))]
const WALK_DIR_FLAGS: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY;

#[cfg(unix)]
fn open_confined_regular_file(
    canon_root: &Path,
    canon_target: &Path,
) -> Result<File, InstructionLoadError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    if canon_target == canon_root || !canon_target.starts_with(canon_root) {
        return Err(InstructionLoadError::SymlinkEscape);
    }
    // `canon_target` is fully resolved: none of its components may be a symlink now.
    let mut components: Vec<&std::ffi::OsStr> = Vec::new();
    for component in canon_target.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(s) => components.push(s),
            _ => return Err(InstructionLoadError::InvalidPath),
        }
    }
    let Some(last_idx) = components.len().checked_sub(1) else {
        return Err(InstructionLoadError::NotAFile);
    };

    let root_raw = unsafe { libc::open(c"/".as_ptr(), WALK_DIR_FLAGS | libc::O_CLOEXEC) };
    if root_raw < 0 {
        return Err(InstructionLoadError::InvalidWorkspaceRoot);
    }
    let mut dir_fd = unsafe { OwnedFd::from_raw_fd(root_raw) };

    for comp in &components[..last_idx] {
        let c_comp =
            CString::new(comp.as_bytes()).map_err(|_| InstructionLoadError::InvalidPath)?;
        let next_raw = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                c_comp.as_ptr(),
                WALK_DIR_FLAGS | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next_raw < 0 {
            let err = io::Error::last_os_error();
            return Err(map_openat_error(err));
        }
        dir_fd = unsafe { OwnedFd::from_raw_fd(next_raw) };
    }

    let c_file = CString::new(components[last_idx].as_bytes())
        .map_err(|_| InstructionLoadError::InvalidPath)?;
    let file_raw = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            c_file.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
        )
    };
    if file_raw < 0 {
        let err = io::Error::last_os_error();
        return Err(map_openat_error(err));
    }
    let owned = unsafe { OwnedFd::from_raw_fd(file_raw) };
    Ok(File::from(owned))
}

#[cfg(unix)]
fn map_openat_error(err: io::Error) -> InstructionLoadError {
    match err.raw_os_error() {
        Some(libc::ELOOP) => InstructionLoadError::SymlinkEscape,
        Some(libc::ENOENT) => InstructionLoadError::NotFound,
        Some(libc::ENOTDIR | libc::EISDIR) => InstructionLoadError::NotAFile,
        _ => InstructionLoadError::Io(err),
    }
}

#[cfg(not(unix))]
fn open_confined_regular_file(
    canon_root: &Path,
    canon_target: &Path,
) -> Result<File, InstructionLoadError> {
    if canon_target == canon_root || !canon_target.starts_with(canon_root) {
        return Err(InstructionLoadError::SymlinkEscape);
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open a symlink or junction itself instead of what it points at.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(canon_target).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => InstructionLoadError::NotFound,
        _ => InstructionLoadError::Io(e),
    })?;
    let meta = file.metadata()?;
    if meta.file_type().is_symlink() {
        return Err(InstructionLoadError::SymlinkEscape);
    }
    if !meta.is_file() {
        return Err(InstructionLoadError::NotAFile);
    }
    // The path must still resolve to the file that was checked.
    let recheck = fs::canonicalize(canon_target).map_err(InstructionLoadError::Io)?;
    if recheck != canon_target {
        return Err(InstructionLoadError::SymlinkEscape);
    }
    Ok(file)
}

/// Reads a workspace instruction file (`AGENTS.md`, etc.) fail-closed:
/// symlinked files load ONLY when their canonical `realpath` stays strictly inside
/// `canonicalize(workspace_root)` and passes race-resistant `openat` + `O_NOFOLLOW` + `O_NONBLOCK` checks.
pub fn read_workspace_instruction_file(
    workspace_root: &Path,
    path: &Path,
    max_bytes: usize,
) -> Result<LoadedInstructionFile, InstructionLoadError> {
    let (canon_root, canon_target) = resolve_confined_workspace_path(workspace_root, path)?;
    let file = open_confined_regular_file(&canon_root, &canon_target)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(InstructionLoadError::NotAFile);
    }
    if meta.len() > max_bytes as u64 {
        return Err(InstructionLoadError::TooLarge { max_bytes });
    }

    let limit = (max_bytes as u64).saturating_add(1);
    let mut bytes = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(max_bytes));
    file.take(limit).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(InstructionLoadError::TooLarge { max_bytes });
    }
    let content = String::from_utf8(bytes).map_err(|_| InstructionLoadError::InvalidUtf8)?;
    let content_hash = sha256_hex(content.as_bytes());
    Ok(LoadedInstructionFile {
        requested_path: path.to_path_buf(),
        canonical_path: canon_target,
        content,
        content_hash,
    })
}

/// Discovers and loads workspace instruction files in order, deduplicating identical canonical targets
/// (e.g. when `CLAUDE.md` is an in-root symlink to `AGENTS.md`). Escaping or unreadable files are skipped.
pub fn discover_workspace_instruction_files(
    workspace_root: &Path,
    filenames: &[&str],
    max_bytes: usize,
) -> Vec<LoadedInstructionFile> {
    let mut seen_canonical: HashSet<PathBuf> = HashSet::new();
    let mut loaded = Vec::new();
    for name in filenames {
        if let Ok(file) =
            read_workspace_instruction_file(workspace_root, Path::new(name), max_bytes)
            && seen_canonical.insert(file.canonical_path.clone())
        {
            loaded.push(file);
        }
    }
    loaded
}

#[cfg(test)]
#[path = "instructions_tests.rs"]
mod tests;
