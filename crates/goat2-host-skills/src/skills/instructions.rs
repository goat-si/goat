//! In-root symlink containment loader for workspace instruction markdown files
//! (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, etc. — PRD Part 2-03 §3.3, `B100-03`).
//!
//! Security properties:
//! - Symlinked instruction files load ONLY when their canonical `realpath` stays strictly inside
//!   `canonicalize(workspace_root)` (`canon_target != canon_root && canon_target.starts_with(&canon_root)`).
//! - Rejects escaping symlinks, chained escapes, prefix-confused sibling dirs, dangling symlinks,
//!   symlink loops, directories, FIFOs/devices, oversized files, and invalid UTF-8 fail-closed.
//! - On Unix, walks every canonicalized relative component from an `OwnedFd` on `canon_root` via
//!   `libc::openat` with `O_NOFOLLOW | O_CLOEXEC` (and `O_NONBLOCK` on the final file) to close
//!   both parent-directory and final-component TOCTOU races and prevent FIFO open hangs.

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

#[cfg(unix)]
fn open_confined_regular_file(
    canon_root: &Path,
    canon_target: &Path,
) -> Result<File, InstructionLoadError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let rel = canon_target
        .strip_prefix(canon_root)
        .map_err(|_| InstructionLoadError::SymlinkEscape)?;
    let components: Vec<&std::ffi::OsStr> = rel
        .components()
        .map(|c| match c {
            Component::Normal(s) => Ok(s),
            _ => Err(InstructionLoadError::SymlinkEscape),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if components.is_empty() {
        return Err(InstructionLoadError::NotAFile);
    }

    let c_root = CString::new(canon_root.as_os_str().as_bytes())
        .map_err(|_| InstructionLoadError::InvalidWorkspaceRoot)?;
    let root_raw = unsafe {
        libc::open(
            c_root.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if root_raw < 0 {
        return Err(InstructionLoadError::InvalidWorkspaceRoot);
    }
    let mut dir_fd = unsafe { OwnedFd::from_raw_fd(root_raw) };

    let last_idx = components.len() - 1;
    for comp in &components[..last_idx] {
        let c_comp =
            CString::new(comp.as_bytes()).map_err(|_| InstructionLoadError::InvalidPath)?;
        let next_raw = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                c_comp.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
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
    let lmeta = fs::symlink_metadata(canon_target).map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => InstructionLoadError::NotFound,
        _ => InstructionLoadError::Io(e),
    })?;
    if lmeta.file_type().is_symlink() {
        return Err(InstructionLoadError::SymlinkEscape);
    }
    if !lmeta.is_file() {
        return Err(InstructionLoadError::NotAFile);
    }
    let recheck = fs::canonicalize(canon_target).map_err(InstructionLoadError::Io)?;
    if !recheck.starts_with(canon_root) || recheck == canon_root {
        return Err(InstructionLoadError::SymlinkEscape);
    }
    File::open(canon_target).map_err(InstructionLoadError::Io)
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
