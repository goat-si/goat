//! Accept only bounded UTF-8 regular files resolving strictly inside the workspace.
//! Unix walks the canonical path from `/` with `openat` and `O_NOFOLLOW` at every step.
//! A nonblocking final open prevents FIFO hangs. Windows checks the final reparse point and
//! resolves again after opening, but a parent junction can still race the open.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

/// Default maximum byte size for a single workspace instruction markdown file.
pub const WORKSPACE_INSTRUCTION_MAX_BYTES: usize = 20_000;

/// Most bytes of one instruction file that go into a prompt, the notice of a cut included.
pub const WORKSPACE_INSTRUCTION_CLIP_BYTES: usize = 24 * 1024;

/// Standard workspace instruction file names checked by [`discover_workspace_instruction_files`].
pub const DEFAULT_WORKSPACE_INSTRUCTION_FILES: &[&str] = &["AGENTS.md", "CLAUDE.md", "GEMINI.md"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedInstructionFile {
    pub requested_path: PathBuf,
    pub canonical_path: PathBuf,
    pub content: String,
    pub content_hash: String,
}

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

/// Return the canonical root and target only if the target lies strictly beneath it.
pub(crate) fn resolve_confined_workspace_path(
    workspace_root: &Path,
    path: &Path,
) -> Result<(PathBuf, PathBuf), InstructionLoadError> {
    if workspace_root.as_os_str().is_empty()
        || goat2_host_kit::workspace_policy::for_path(workspace_root).untrusted_project
    {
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
    if !canon_target.starts_with(&canon_root)
        || goat2_host_kit::workspace_policy::for_path(&canon_target).untrusted_project
    {
        return Err(InstructionLoadError::SymlinkEscape);
    }
    Ok((canon_root, canon_target))
}

/// Traversal needs search permission only, even on a mode 0311 ancestor.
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionHead {
    /// The whole file, or its beginning up to the end of a line.
    pub text: String,
    pub total_bytes: u64,
}

impl InstructionHead {
    pub fn is_clipped(&self) -> bool {
        (self.text.len() as u64) < self.total_bytes
    }

    /// The text, and after a clipped one a notice of how much is missing.
    pub fn into_prompt_text(mut self) -> String {
        if self.is_clipped() {
            let notice = clip_notice(self.text.len() as u64, self.total_bytes);
            self.text.push_str(&notice);
        }
        self.text
    }
}

fn clip_notice(kept: u64, total: u64) -> String {
    format!(
        "\n\n[Truncated by GOAT: the first {kept} of {total} bytes are shown. The rest was left out.]"
    )
}

/// Read at most one extra byte to detect clipping. The notice counts toward `max_bytes`.
pub fn read_workspace_instruction_head(
    workspace_root: &Path,
    path: &Path,
    max_bytes: usize,
) -> Result<InstructionHead, InstructionLoadError> {
    let (canon_root, canon_target) = resolve_confined_workspace_path(workspace_root, path)?;
    let file = open_confined_regular_file(&canon_root, &canon_target)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(InstructionLoadError::NotAFile);
    }
    read_head(file, meta.len(), max_bytes)
}

fn read_head(
    reader: impl Read,
    size: u64,
    max_bytes: usize,
) -> Result<InstructionHead, InstructionLoadError> {
    let mut bytes = Vec::new();
    reader
        .take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    // The file may have grown since its size was read.
    let total_bytes = if bytes.len() > max_bytes {
        size.max(bytes.len() as u64)
    } else {
        bytes.len() as u64
    };
    if bytes.len() > max_bytes {
        bytes.truncate(max_bytes.saturating_sub(clip_notice(total_bytes, total_bytes).len()));
        // Only a character cut in two at the end is dropped; broken text before it is refused below.
        if let Err(error) = std::str::from_utf8(&bytes)
            && error.error_len().is_none()
        {
            bytes.truncate(error.valid_up_to());
        }
        // End on a whole line, unless that would drop most of a file of very long lines.
        if let Some(end) = bytes.iter().rposition(|b| *b == b'\n')
            && end >= bytes.len() / 2
        {
            bytes.truncate(end);
        }
    }
    let text = String::from_utf8(bytes).map_err(|_| InstructionLoadError::InvalidUtf8)?;
    Ok(InstructionHead { text, total_bytes })
}

/// Read a verified regular file, allowing symlinks only to targets inside the workspace.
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

/// Load in order, skipping duplicate canonical targets, escapes and unreadable files.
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
