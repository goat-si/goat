//! Workspace file reads and writes for the Files viewer (lane P3-F), ported from GOAT v1
//! `apps/server/src/workspace/WorkspaceFileSystem.ts` @ 916b5ccc1b2 (`resolveReadTarget` :288-418,
//! `readFile` :420-569, `resolveWriteTarget` :571-650, `writeFile` :652-738), `readFilePage.ts`
//! (paged reads, new here for large files) and `atomicWorkspaceWrite.ts` (adapted by v1 from
//! Emanuele-web04/synara @ 566efb1b1, MIT; Copyright (c) 2026 T3 Tools Inc., Copyright (c) 2026
//! Emanuele Di Pietro).
//!
//! Every refusal carries a v1 `ProjectFileFailure` tag and a fixed message: never the path or the
//! contents. All calls here touch the disk: run them on a blocking thread.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use goat2_contracts::workspace_files::{
    WorkspaceFile, WorkspaceFileRange, WorkspaceFileWritten, WorkspaceLineEnding,
    WorkspaceTextEncoding, WorkspaceTextFormat,
};
use goat2_contracts::{AgentSurfaceErrorCode, CommandError, limits};

use super::paths;

/// v1 `PROJECT_READ_FILE_MAX_BYTES` (WorkspaceFileSystem.ts:70): the most a whole-file read returns.
pub const READ_MAX_BYTES: u64 = limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES as u64;

/// v1 `ProjectFileFailure` (packages/contracts/src/project.ts:482-491).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFailure {
    WorkspaceBindingInvalid,
    WorkspacePathOutsideRoot,
    ResolvedPathOutsideRoot,
    PathNotFile,
    BinaryFile,
    ChangedOnDisk,
    DeletedOnDisk,
    UnsupportedTextFormat,
    OperationFailed,
}

impl FileFailure {
    pub fn tag(self) -> &'static str {
        match self {
            Self::WorkspaceBindingInvalid => "workspace_binding_invalid",
            Self::WorkspacePathOutsideRoot => "workspace_path_outside_root",
            Self::ResolvedPathOutsideRoot => "resolved_path_outside_root",
            Self::PathNotFile => "path_not_file",
            Self::BinaryFile => "binary_file",
            Self::ChangedOnDisk => "changed_on_disk",
            Self::DeletedOnDisk => "deleted_on_disk",
            Self::UnsupportedTextFormat => "unsupported_text_format",
            Self::OperationFailed => "operation_failed",
        }
    }

    /// A fixed sentence per failure: no path, no contents.
    fn message(self) -> &'static str {
        match self {
            Self::WorkspaceBindingInvalid => {
                "The workspace changed; reopen the file before saving."
            }
            Self::WorkspacePathOutsideRoot => "The file is outside the workspace.",
            Self::ResolvedPathOutsideRoot => "The file resolves outside the workspace.",
            Self::PathNotFile => "The path is not a file.",
            Self::BinaryFile => "The file is binary and cannot be shown as text.",
            Self::ChangedOnDisk => "The file changed on disk.",
            Self::DeletedOnDisk => "The file was deleted on disk.",
            Self::UnsupportedTextFormat => "The file's text format is not supported.",
            Self::OperationFailed => "The file operation failed.",
        }
    }

    fn code(self) -> AgentSurfaceErrorCode {
        match self {
            Self::WorkspaceBindingInvalid => AgentSurfaceErrorCode::FailedPrecondition,
            Self::WorkspacePathOutsideRoot | Self::ResolvedPathOutsideRoot => {
                AgentSurfaceErrorCode::PermissionDenied
            }
            Self::PathNotFile | Self::BinaryFile | Self::UnsupportedTextFormat => {
                AgentSurfaceErrorCode::FailedPrecondition
            }
            Self::ChangedOnDisk => AgentSurfaceErrorCode::Conflict,
            Self::DeletedOnDisk => AgentSurfaceErrorCode::NotFound,
            Self::OperationFailed => AgentSurfaceErrorCode::Internal,
        }
    }

    pub fn to_command_error(self) -> CommandError {
        CommandError {
            code: self.code(),
            reason: self.tag().to_owned(),
            message: self.message().to_owned(),
            retryable: false,
            details: None,
        }
    }
}

type Outcome<T> = Result<T, FileFailure>;

type PublicationFence<'a> = dyn Fn(&mut dyn FnMut() -> Outcome<()>) -> Outcome<()> + 'a;

struct SaveAuthorization<'a> {
    #[cfg(unix)]
    root: &'a std::os::fd::OwnedFd,
    #[cfg(unix)]
    root_path: &'a Path,
    fence: &'a PublicationFence<'a>,
}

fn failed<T>(_: impl std::fmt::Debug) -> Outcome<T> {
    Err(FileFailure::OperationFailed)
}

/// v1 `workspaceFileVersion` (atomicWorkspaceWrite.ts:56-58).
pub fn version_of(bytes: &[u8]) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(bytes);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{hex}")
}

fn not_found(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

/// `root` is `path` or contains it (both canonical).
/// The host data folder's subfolder that holds GOAT's managed worktrees by default
/// (worktree/wiring.rs): user workspaces, readable like any other (review on f90cd1e04).
pub const MANAGED_WORKTREES: &str = "worktrees";

/// `path` is the host's own data (inside `internal`, the canonical data folder), outside the managed
/// worktrees kept there. Host state (host.json, secrets, provider homes, keys, threads, logs) is never
/// readable; a worktree's files are.
fn internal_hit(internal: &Path, path: &Path) -> bool {
    inside(internal, path) && !inside(&internal.join(MANAGED_WORKTREES), path)
}

/// The canonical data folder, when one is configured. A configured folder that cannot be resolved
/// refuses the read instead of skipping the check (review on 05762a37d).
fn internal_dir(internal: Option<&Path>) -> Outcome<Option<PathBuf>> {
    internal.map(fs::canonicalize).transpose().or_else(failed)
}

fn inside(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
}

// ---------------------------------------------------------------------------------------------
// Reads

/// v1 `resolveReadTarget`: the relative path to report and the canonical file, `None` when it is
/// absent and `allow_missing` holds.
fn resolve_read_target(
    cwd: &str,
    requested: &str,
    allow_missing: bool,
) -> Outcome<(String, Option<PathBuf>)> {
    let host_path = if requested.starts_with("~/") || requested.starts_with("~\\") {
        paths::expand_home(requested)
    } else {
        PathBuf::from(requested)
    };
    // An absolute or ~/ path reads a host file in place (a report an agent wrote elsewhere), as v1.
    // A network path still has to sit inside the workspace (Windows signs in to its host).
    if host_path.is_absolute() {
        if is_network_path(&host_path) {
            let root = paths::normalize_root(cwd).map_err(|_| FileFailure::OperationFailed)?;
            if !paths::lexical(&host_path).starts_with(&root) {
                return Err(FileFailure::WorkspacePathOutsideRoot);
            }
        }
        return match fs::canonicalize(&host_path) {
            Ok(real) => Ok((requested.to_owned(), Some(real))),
            Err(e) if allow_missing && not_found(&e) => Ok((requested.to_owned(), None)),
            Err(e) => failed(e),
        };
    }
    let root = match paths::normalize_root(cwd) {
        Ok(root) => root,
        // A missing workspace (not a dangling link to one) reads as absent with allowMissing.
        Err(paths::FilesError::RootNotFound(_)) if allow_missing => {
            return match paths::lexical_root(cwd) {
                Some(root) if fs::symlink_metadata(&root).is_err() => {
                    let relative = paths::resolve_within_root(&root, requested)
                        .ok_or(FileFailure::WorkspacePathOutsideRoot)?
                        .1;
                    Ok((relative, None))
                }
                _ => Err(FileFailure::OperationFailed),
            };
        }
        Err(_) => return Err(FileFailure::OperationFailed),
    };
    let (absolute, relative) = paths::resolve_within_root(&root, requested)
        .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    let real_root = fs::canonicalize(&root).or_else(failed)?;
    // Like writes, a missing read checks its nearest existing ancestor; an entry that exists but
    // cannot resolve is a dangling link, not an absence.
    let mut candidate = absolute.clone();
    let (real_target, exists) = loop {
        match fs::canonicalize(&candidate) {
            Ok(real) => {
                let rest = absolute.strip_prefix(&candidate).unwrap_or(Path::new(""));
                let target = if rest.as_os_str().is_empty() {
                    real
                } else {
                    real.join(rest)
                };
                break (target, candidate == absolute);
            }
            Err(e) if allow_missing && not_found(&e) => {
                if fs::symlink_metadata(&candidate).is_ok() {
                    return failed(e);
                }
                match candidate.parent() {
                    Some(parent) if parent != candidate => candidate = parent.to_path_buf(),
                    _ => return failed(e),
                }
            }
            Err(e) => return failed(e),
        }
    };
    if !inside(&real_root, &real_target) {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    Ok((relative, exists.then_some(real_target)))
}

#[cfg(windows)]
fn is_network_path(path: &Path) -> bool {
    use std::path::Prefix;
    matches!(
        path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    )
}
#[cfg(not(windows))]
fn is_network_path(_: &Path) -> bool {
    false
}

/// Opens for reading without blocking on a FIFO before stat rejects it (v1 `O_NONBLOCK`; Windows
/// has no such flag).
fn open_read(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    options.open(path)
}

fn absent(relative: String) -> WorkspaceFile {
    WorkspaceFile {
        relative_path: relative,
        workspace_binding_token: None,
        contents: String::new(),
        byte_length: 0,
        truncated: false,
        version: None,
        text_format: None,
        exists: Some(false),
        offset: None,
        next_offset: None,
    }
}

/// Read from the already-authorized root; never reopen it by name.
#[cfg(unix)]
pub(crate) fn read_authorized(
    cwd: &str,
    root: (&std::os::fd::OwnedFd, &Path),
    requested: &str,
    allow_missing: bool,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    budget: usize,
) -> Outcome<WorkspaceFile> {
    let (root, root_path) = root;
    let named = paths::lexical_root(cwd).ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    let (absolute, relative) = paths::resolve_within_root(&named, requested)
        .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    let rel = absolute
        .strip_prefix(&named)
        .map_err(|_| FileFailure::WorkspacePathOutsideRoot)?;
    if rel.as_os_str().is_empty() || in_git_folder(&absolute) {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    let canonical_root = fs::canonicalize(&named).or_else(failed)?;
    if canonical_root != root_path {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    let now = super::anchored::open_root(&canonical_root).or_else(failed)?;
    if !super::anchored::same_folder(root, &now).or_else(failed)? {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    if internal_dir(internal)?
        .as_ref()
        .is_some_and(|data| internal_hit(data, &canonical_root.join(rel)))
    {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let mut file = match super::anchored::open_file_in(root, rel) {
        Ok(file) => file,
        Err(e) if allow_missing && not_found(&e) => return Ok(absent(relative)),
        Err(e) if not_found(&e) => return Err(FileFailure::DeletedOnDisk),
        Err(_) => return Err(FileFailure::ResolvedPathOutsideRoot),
    };
    let metadata = file.metadata().or_else(failed)?;
    if !metadata.is_file() {
        return Err(FileFailure::PathNotFile);
    }
    match range {
        None => read_whole(&mut file, metadata.len(), relative, budget),
        Some(range) => read_page(&mut file, &metadata, range, relative, budget),
    }
}

/// v1 line-ending and BOM detection (WorkspaceFileSystem.ts:526-543).
fn text_format(contents: &str, encoding: WorkspaceTextEncoding, bom: bool) -> WorkspaceTextFormat {
    let bytes = contents.as_bytes();
    let (mut crlf, mut lf, mut cr) = (false, false, false);
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                crlf = true;
                i += 1;
            }
            b'\r' => cr = true,
            b'\n' => lf = true,
            _ => {}
        }
        i += 1;
    }
    let line_ending = match (crlf, lf, cr) {
        _ if usize::from(crlf) + usize::from(lf) + usize::from(cr) > 1 => {
            WorkspaceLineEnding::Mixed
        }
        (true, _, _) => WorkspaceLineEnding::Crlf,
        (_, _, true) => WorkspaceLineEnding::Cr,
        _ => WorkspaceLineEnding::Lf,
    };
    WorkspaceTextFormat {
        encoding,
        bom,
        line_ending,
    }
}

const BOM: &[u8] = &[0xef, 0xbb, 0xbf];

/// A workspace file an asset URL may serve (P3-R asset service; v1 apps/server/src/assets/workspaceAssetFile.ts
/// `inspectCanonicalWorkspaceFile` @ 916b5ccc1b2): a path relative to the workspace that stays inside it (never
/// an absolute or `~` path: unlike a viewer read, an asset URL needs no token once minted, so it must never
/// reach a host file outside the workspace; review on fcb161bd0), whose real path is inside the real root,
/// outside `.git` and the host's data folder (its managed worktrees excepted), and a regular file. Used both
/// when minting and on every serve.
pub(crate) fn resolve_asset_file(
    cwd: &str,
    requested: &str,
    internal: Option<&Path>,
) -> Outcome<PathBuf> {
    if requested == "~" || requested.starts_with("~/") || requested.starts_with("~\\") {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let root = paths::normalize_root(cwd).map_err(|_| FileFailure::OperationFailed)?;
    let (absolute, _) = paths::resolve_within_root(&root, requested)
        .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    let real_root = fs::canonicalize(&root).or_else(failed)?;
    // A missing file fails like v1 readFile without allowMissing (realpath fails).
    let target = fs::canonicalize(&absolute).or_else(failed)?;
    if !inside(&real_root, &target)
        || target == real_root
        || in_git_folder(&target)
        || in_git_folder(&absolute)
    {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    if let Some(internal) = internal_dir(internal)?
        && internal_hit(&internal, &target)
    {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    if !fs::metadata(&target).is_ok_and(|m| m.is_file()) {
        return Err(FileFailure::PathNotFile);
    }
    Ok(target)
}

/// The workspace file an asset URL serves, resolved by [resolve_asset_file] and opened for reading
/// (P3-R asset route). On Unix it is opened from the held workspace root one name at a time without
/// following links, so a folder swapped for a link between the check and the open is refused instead
/// of followed (reviews on fcb161bd0 and 91738bfb8). Returns the file and its resolved path.
pub(crate) fn open_asset_file(
    cwd: &str,
    requested: &str,
    internal: Option<&Path>,
) -> Outcome<(File, PathBuf)> {
    let target = resolve_asset_file(cwd, requested, internal)?;
    #[cfg(unix)]
    let file = {
        let root = paths::normalize_root(cwd).map_err(|_| FileFailure::OperationFailed)?;
        let (real_root, held) = super::anchored::hold_root(&root).or_else(failed)?;
        let relative = target
            .strip_prefix(&real_root)
            .map_err(|_| FileFailure::ResolvedPathOutsideRoot)?;
        super::anchored::open_file_in(&held, relative).map_err(|e| match e.raw_os_error() {
            Some(libc::ELOOP | libc::ENOTDIR) => FileFailure::ResolvedPathOutsideRoot,
            _ => FileFailure::OperationFailed,
        })?
    };
    #[cfg(not(unix))]
    let file = open_read(&target).or_else(failed)?;
    if !file.metadata().or_else(failed)?.is_file() {
        return Err(FileFailure::PathNotFile);
    }
    Ok((file, target))
}

/// Reads a workspace file (v1 `readFile`), or one page of it when `range` is given (v1
/// `readFilePage` rules: the page starts on a character boundary and ends on one).
/// `internal` is the host's own data folder, never readable (v1 `isServerInternalPath`) except
/// the managed worktrees it holds ([MANAGED_WORKTREES]).
pub fn read(
    cwd: &str,
    requested: &str,
    allow_missing: bool,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let (relative, target) = resolve_read_target(cwd, requested, allow_missing)?;
    let Some(target) = target else {
        return Ok(absent(relative));
    };
    if let Some(internal) = internal_dir(internal)?
        && internal_hit(&internal, &target)
    {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let mut file = match open_read(&target) {
        Ok(file) => file,
        Err(e) if allow_missing && not_found(&e) => return Ok(absent(relative)),
        Err(e) => return failed(e),
    };
    let before = file.metadata().or_else(failed)?;
    if !before.is_file() {
        return Err(FileFailure::PathNotFile);
    }
    match range {
        None => read_whole(&mut file, before.len(), relative, escaped_budget),
        Some(range) => read_page(&mut file, &before, range, relative, escaped_budget),
    }
}

/// Reads `relative` under the workspace `root` for an agent that already checked the path (MCP
/// `workspace.read`, lane P5-M), with no window between check and open on Unix: the root is held
/// ([super::anchored::hold_root]) and the file opened one name at a time without following links,
/// so a link swapped in on the file or any folder on the way fails instead of leading outside the
/// workspace or into `.git`. Then the same decoding as [read] (whole file, or one page with
/// `range`). `relative` holds plain names only (no `..`, `.`, absolute path, or `.git` part).
/// Refusals: a bad name or the host's own data folder (by identity on Unix, whatever the spelling)
/// `WorkspacePathOutsideRoot`; a link, or a
/// non-folder, on the way `ResolvedPathOutsideRoot`; a missing file or folder `DeletedOnDisk`; not
/// a regular file `PathNotFile`. Other platforms open the named path after the same name checks
/// (the Windows residual of [super::anchored]).
pub fn read_anchored(
    root: &Path,
    relative: &str,
    range: Option<WorkspaceFileRange>,
    internal: Option<&Path>,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let parts: Vec<&str> = relative.split('/').collect();
    if relative.is_empty()
        || Path::new(relative).is_absolute()
        || parts
            .iter()
            .any(|p| p.is_empty() || *p == "." || *p == ".." || is_git_metadata_name(p))
        || (cfg!(windows) && relative.contains(['\\', ':']))
    {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let internal = internal_dir(internal)?;
    // Unix: the host data folder is refused by identity (device and inode), never by spelling: a
    // case- or normalization-insensitive volume opens it under another spelling of its name (review
    // on c9ac0aeee). Every folder opened on the way, the held root included, is compared with it.
    #[cfg(unix)]
    let mut file = {
        use super::anchored::{hold_root, identity_of, open_dir_at, open_file_at};
        let refuse = |e: io::Error| match e.raw_os_error() {
            Some(libc::ENOENT) => FileFailure::DeletedOnDisk,
            Some(libc::ELOOP | libc::ENOTDIR) => FileFailure::ResolvedPathOutsideRoot,
            _ => FileFailure::OperationFailed,
        };
        let (real_root, held) = hold_root(root).map_err(|e| {
            if not_found(&e) {
                FileFailure::DeletedOnDisk
            } else {
                FileFailure::OperationFailed
            }
        })?;
        // A root inside a managed worktree never passes through the data folder itself on a walk
        // down (no "..", no links), so only a root in the rest of the data folder is refused here.
        let avoid = match &internal {
            Some(internal) if internal_hit(internal, &real_root) => {
                return Err(FileFailure::WorkspacePathOutsideRoot);
            }
            Some(internal) => {
                use std::os::unix::fs::MetadataExt;
                // Refuse rather than skip the check when the data folder cannot be identified.
                let meta = fs::metadata(internal).or_else(failed)?;
                Some((meta.dev(), meta.ino()))
            }
            None => None,
        };
        if avoid.is_some() && identity_of(&held).ok() == avoid {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        let mut dir = held;
        for segment in &parts[..parts.len() - 1] {
            dir = open_dir_at(&dir, std::ffi::OsStr::new(segment)).map_err(refuse)?;
            if avoid.is_some() && identity_of(&dir).ok() == avoid {
                return Err(FileFailure::WorkspacePathOutsideRoot);
            }
        }
        let last = parts[parts.len() - 1];
        open_file_at(&dir, std::ffi::OsStr::new(last)).map_err(refuse)?
    };
    #[cfg(not(unix))]
    let mut file = {
        let real_root = fs::canonicalize(root).or_else(|e| {
            if not_found(&e) {
                Err(FileFailure::DeletedOnDisk)
            } else {
                failed(e)
            }
        })?;
        let real = fs::canonicalize(real_root.join(Path::new(relative))).map_err(|e| {
            if not_found(&e) {
                FileFailure::DeletedOnDisk
            } else {
                FileFailure::OperationFailed
            }
        })?;
        if !inside(&real_root, &real) || in_git_folder(&real) {
            return Err(FileFailure::ResolvedPathOutsideRoot);
        }
        // Windows canonical paths carry the names' real case, so this compares like for like.
        if internal
            .as_ref()
            .is_some_and(|internal| internal_hit(internal, &real))
        {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        open_read(&real).or_else(failed)?
    };
    let before = file.metadata().or_else(failed)?;
    if !before.is_file() {
        return Err(FileFailure::PathNotFile);
    }
    let shown = relative.to_owned();
    match range {
        None => read_whole(&mut file, before.len(), shown, escaped_budget),
        Some(range) => read_page(&mut file, &before, range, shown, escaped_budget),
    }
}

fn read_up_to(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

fn read_whole(
    file: &mut File,
    size: u64,
    relative: String,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let want = size.min(READ_MAX_BYTES) as usize;
    let mut bytes = vec![0u8; want];
    let got = read_up_to(file, &mut bytes).or_else(failed)?;
    bytes.truncate(got);
    if bytes.contains(&0) {
        return Err(FileFailure::BinaryFile);
    }
    // v1's decoder takes the BOM as a mark, not text.
    let bom = bytes.starts_with(BOM);
    let skip = if bom { BOM.len() } else { 0 };
    let at_end = got as u64 == size;
    let (contents, used, valid) = fill(&bytes[skip..], at_end, usize::MAX, escaped_budget);
    let consumed = (skip + used) as u64;
    let truncated = consumed < size;
    let encoding = if valid {
        WorkspaceTextEncoding::Utf8
    } else {
        WorkspaceTextEncoding::Unsupported
    };
    let format = text_format(&contents, encoding, bom);
    Ok(WorkspaceFile {
        relative_path: relative,
        workspace_binding_token: None,
        version: (!truncated).then(|| version_of(&bytes)),
        contents,
        byte_length: size,
        truncated,
        text_format: Some(format),
        exists: Some(true),
        // Where to continue when the answer stopped early (the cap, or the frame bound).
        offset: truncated.then_some(0),
        next_offset: truncated.then_some(consumed),
    })
}

/// The escaped-contents budget of a read answer for `req_id` (lane C review on 2c8a37e): the whole
/// frame stays under [limits::WS_MAX_CLIENT_MESSAGE_BYTES] with a margin, whatever the request id
/// and the file hold. `None` when the answer could not carry any text (`payload_too_large`).
pub fn read_budget(req_id: &str) -> Option<usize> {
    // Every other field of the answer, escaped at worst: the path (512 UTF-16 units, 6 bytes each),
    // the version (128 bytes), the text format, numbers and keys.
    const OTHER_FIELDS: usize = 512 * 6 + 128 * 6 + 2048;
    const MARGIN: usize = 64 * 1024;
    let envelope = req_id.chars().map(escaped_len).sum::<usize>() + OTHER_FIELDS + MARGIN;
    limits::WS_MAX_CLIENT_MESSAGE_BYTES
        .checked_sub(envelope)
        .filter(|budget| *budget >= 64)
}

/// How many bytes `c` takes in a JSON string as serde_json writes it.
fn escaped_len(c: char) -> usize {
    match c {
        '"' | '\\' | '\u{8}' | '\u{c}' | '\n' | '\r' | '\t' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

/// Text decoded from `bytes` under every bound at once (lane C review on 2c8a37e): at most
/// `source_cap` source bytes, at most [limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES] decoded bytes and at
/// most `escaped_budget` bytes once JSON-escaped. Invalid UTF-8 decodes as U+FFFD per invalid run, as
/// v1's lossy fallback (`TextDecoder` without `fatal`); a character cut at the very end of a capped
/// read is dropped (v1's streaming decode). Returns the text, the source bytes it covers, and whether
/// all of them were valid UTF-8.
fn fill(
    bytes: &[u8],
    at_end_of_file: bool,
    source_cap: usize,
    escaped_budget: usize,
) -> (String, usize, bool) {
    let decoded_cap = limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES;
    let mut out = String::new();
    let (mut consumed, mut escaped, mut valid) = (0usize, 0usize, true);
    let chunks: Vec<_> = bytes.utf8_chunks().collect();
    let last = chunks.len().saturating_sub(1);
    'chunks: for (i, chunk) in chunks.iter().enumerate() {
        for c in chunk.valid().chars() {
            let (size, cost) = (c.len_utf8(), escaped_len(c));
            if consumed + size > source_cap
                || out.len() + size > decoded_cap
                || escaped + cost > escaped_budget
            {
                break 'chunks;
            }
            out.push(c);
            consumed += size;
            escaped += cost;
        }
        let invalid = chunk.invalid();
        if invalid.is_empty() {
            continue;
        }
        // An incomplete character at the end of what was read, with more of the file after it.
        if i == last && !at_end_of_file && invalid.len() < 4 && utf8_tail_cut(invalid) == 0 {
            break;
        }
        let replacement = '\u{fffd}';
        if consumed + invalid.len() > source_cap
            || out.len() + replacement.len_utf8() > decoded_cap
            || escaped + escaped_len(replacement) > escaped_budget
        {
            break;
        }
        out.push(replacement);
        consumed += invalid.len();
        escaped += escaped_len(replacement);
        valid = false;
    }
    (out, consumed, valid)
}

/// Where a trailing, incomplete UTF-8 sequence starts (the whole length when there is none).
fn utf8_tail_cut(bytes: &[u8]) -> usize {
    let mut start = bytes.len();
    for back in 1..=3.min(bytes.len()) {
        let b = bytes[bytes.len() - back];
        if b & 0xc0 != 0x80 {
            let need = if b >= 0xf0 {
                4
            } else if b >= 0xe0 {
                3
            } else if b >= 0xc0 {
                2
            } else {
                1
            };
            if need > back {
                start = bytes.len() - back;
            }
            break;
        }
    }
    start
}

#[cfg(unix)]
fn same_file_state(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.len() == b.len()
        && a.mtime() == b.mtime()
        && a.mtime_nsec() == b.mtime_nsec()
        && a.ctime() == b.ctime()
        && a.ctime_nsec() == b.ctime_nsec()
}
#[cfg(not(unix))]
fn same_file_state(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    a.len() == b.len() && a.modified().ok() == b.modified().ok()
}

/// Whether \`offset\` falls inside a valid multibyte character: a lead byte up to three bytes before
/// it whose sequence, all continuation bytes, reaches past \`offset\`.
fn splits_character(file: &mut File, offset: u64) -> Outcome<bool> {
    let back = offset.min(3) as usize;
    if back == 0 {
        return Ok(false);
    }
    let mut before = [0u8; 3];
    file.seek(SeekFrom::Start(offset - back as u64))
        .or_else(failed)?;
    let got = read_up_to(file, &mut before[..back]).or_else(failed)?;
    let before = &before[..got];
    for distance in 1..=before.len() {
        let byte = before[before.len() - distance];
        if byte & 0xc0 == 0x80 {
            continue;
        }
        let need = match byte {
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Ok(false),
        };
        return Ok(need > distance);
    }
    Ok(false)
}

/// v1 `readFilePage` (readFilePage.ts:8-84) with the client's byte range: the page starts on a
/// character boundary and ends on one; text v1 could not decode comes back lossy, marked
/// `unsupported` (lane C ruling: v1's whole-file rule for pages too).
fn read_page(
    file: &mut File,
    before: &fs::Metadata,
    range: WorkspaceFileRange,
    relative: String,
    escaped_budget: usize,
) -> Outcome<WorkspaceFile> {
    let size = before.len();
    let offset = range.offset;
    if offset > size {
        return Err(FileFailure::OperationFailed);
    }
    let length = (range.length as usize).min(limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES);
    // Four bytes past the page tell whether its last character continues.
    let want = ((length + 4) as u64).min(size - offset) as usize;
    let mut bytes = vec![0u8; want];
    file.seek(SeekFrom::Start(offset)).or_else(failed)?;
    let got = read_up_to(file, &mut bytes).or_else(failed)?;
    bytes.truncate(got);
    if bytes.contains(&0) {
        return Err(FileFailure::BinaryFile);
    }
    if bytes.first().is_some_and(|b| b & 0xc0 == 0x80) && splits_character(file, offset)? {
        // The offset is inside a valid character. A stray continuation byte is not: it decodes
        // lossily below, so paging always moves on (lane C review on be147f7).
        return Err(FileFailure::OperationFailed);
    }
    let bom = offset == 0 && bytes.starts_with(BOM);
    let skip = if bom { BOM.len() } else { 0 };
    let at_end = offset + got as u64 == size;
    let (contents, used, valid) = fill(
        &bytes[skip..],
        at_end,
        length.saturating_sub(skip),
        escaped_budget,
    );
    let consumed = skip + used;
    if consumed == 0 && !bytes.is_empty() {
        // The page is smaller than the next character.
        return Err(FileFailure::OperationFailed);
    }
    let after = file.metadata().or_else(failed)?;
    if !same_file_state(before, &after) {
        return Err(FileFailure::ChangedOnDisk);
    }
    let next = offset + consumed as u64;
    let eof = next == size;
    let encoding = if valid {
        WorkspaceTextEncoding::Utf8
    } else {
        WorkspaceTextEncoding::Unsupported
    };
    Ok(WorkspaceFile {
        relative_path: relative,
        workspace_binding_token: None,
        version: (offset == 0 && eof && size <= READ_MAX_BYTES)
            .then(|| version_of(&bytes[..consumed])),
        text_format: Some(text_format(&contents, encoding, bom)),
        contents,
        byte_length: size,
        truncated: !eof,
        exists: Some(true),
        offset: Some(offset),
        next_offset: Some(next),
    })
}

// ---------------------------------------------------------------------------------------------
// Writes

/// v1 `isGitMetadataName` (WorkspaceFileSystem.ts:73-76): NTFS reaches `.git` through trailing dots
/// or spaces, stream suffixes and `GIT~1`.
fn is_git_metadata_name(segment: &str) -> bool {
    let name = segment.split(':').next().unwrap_or("");
    let name = name.trim_end_matches(['.', ' ']).to_uppercase();
    name == ".GIT" || name == "GIT~1"
}

/// v1 `isInGitFolder` (:264-286): inside a Git folder, a renamed bare repository included (its
/// config and hooks can run code). Stops at a linked worktree's `.git` file. A folder that cannot
/// be checked counts as one, so the write is refused.
fn in_git_folder(path: &Path) -> bool {
    if path
        .components()
        .any(|c| matches!(c, Component::Normal(n) if is_git_metadata_name(&n.to_string_lossy())))
    {
        return true;
    }
    let present = |p: PathBuf| -> Result<Option<fs::Metadata>, ()> {
        match fs::symlink_metadata(&p) {
            Ok(m) => Ok(Some(m)),
            Err(e) if not_found(&e) || e.raw_os_error() == Some(libc_enotdir()) => Ok(None),
            Err(_) => Err(()),
        }
    };
    let mut folder = path.parent();
    while let Some(dir) = folder {
        let checked = (|| -> Result<Option<bool>, ()> {
            let head = present(dir.join("HEAD"))?;
            let commondir = present(dir.join("commondir"))?;
            let objects = present(dir.join("objects"))?;
            let refs = present(dir.join("refs"))?;
            let dot_git = present(dir.join(".git"))?;
            if head.is_some() && (commondir.is_some() || (objects.is_some() && refs.is_some())) {
                return Ok(Some(true));
            }
            if dot_git.is_some_and(|m| m.is_file()) {
                return Ok(Some(false));
            }
            Ok(None)
        })();
        match checked {
            Ok(Some(answer)) => return answer,
            Ok(None) => {}
            Err(()) => return true,
        }
        folder = dir.parent();
    }
    false
}

#[cfg(unix)]
fn libc_enotdir() -> i32 {
    libc::ENOTDIR
}
#[cfg(unix)]
fn libc_eloop() -> i32 {
    libc::ELOOP
}
#[cfg(not(unix))]
fn libc_eloop() -> i32 {
    -1
}
#[cfg(not(unix))]
fn libc_enotdir() -> i32 {
    -1
}

struct WriteTarget {
    relative: String,
    real_root: PathBuf,
    segments: Vec<std::ffi::OsString>,
    real_target: PathBuf,
}

// Test seam: runs on the resolving thread between a failed resolve and the look that tells a missing
// entry from a dangling link, so a test can publish the entry in exactly that window.
#[cfg(test)]
pub(crate) type MissingHook = Box<dyn Fn(&Path)>;
#[cfg(test)]
thread_local! {
    pub(crate) static AFTER_MISSING: std::cell::RefCell<Option<MissingHook>> =
        const { std::cell::RefCell::new(None) };
}

/// v1 `resolveWriteTarget` (:571-650): workspace-relative only; existing ancestors resolved, a
/// dangling link refused; outside the workspace or inside a Git folder (resolved or as named) is
/// refused.
fn resolve_write_target(cwd: &str, requested: &str) -> Outcome<WriteTarget> {
    let root = paths::normalize_root(cwd).map_err(|_| FileFailure::OperationFailed)?;
    let (absolute, relative) = paths::resolve_within_root(&root, requested)
        .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    let real_root = fs::canonicalize(&root).or_else(failed)?;
    let segments: Vec<std::ffi::OsString> = absolute
        .strip_prefix(&root)
        .map_err(|_| FileFailure::WorkspacePathOutsideRoot)?
        .components()
        .map(|c| c.as_os_str().to_owned())
        .collect();
    let mut real_target = None;
    for depth in (1..=segments.len()).rev() {
        let candidate: PathBuf = segments[..depth]
            .iter()
            .fold(real_root.clone(), |p, s| p.join(s));
        match fs::canonicalize(&candidate) {
            Ok(real) => {
                real_target = Some(segments[depth..].iter().fold(real, |p, s| p.join(s)));
                break;
            }
            // Only a missing entry is skipped; one that exists but cannot resolve is a dangling link.
            // An entry that appeared after the failed resolve (another save publishing it, P5-S load
            // proof) is resolved once more rather than refused as a dangling link.
            Err(e) if not_found(&e) => {
                #[cfg(test)]
                AFTER_MISSING.with(|hook| {
                    if let Some(hook) = hook.borrow().as_ref() {
                        hook(&candidate);
                    }
                });
                match fs::symlink_metadata(&candidate) {
                    Err(_) => {}
                    Ok(_) => match fs::canonicalize(&candidate) {
                        Ok(real) => {
                            real_target =
                                Some(segments[depth..].iter().fold(real, |p, s| p.join(s)));
                            break;
                        }
                        // Gone again: missing after all.
                        Err(again)
                            if not_found(&again) && fs::symlink_metadata(&candidate).is_err() => {}
                        Err(_) => return failed(e),
                    },
                }
            }
            Err(e) => return failed(e),
        }
    }
    let real_target =
        real_target.unwrap_or_else(|| segments.iter().fold(real_root.clone(), |p, s| p.join(s)));
    // The path as named is checked too: a `.git/config` link resolves the `.git` away.
    let named = segments.iter().fold(real_root.clone(), |p, s| p.join(s));
    if !inside(&real_root, &real_target)
        || real_target == real_root
        || in_git_folder(&real_target)
        || in_git_folder(&named)
    {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    Ok(WriteTarget {
        relative,
        real_root,
        segments,
        real_target,
    })
}

/// v1 `KnownWorkspaces.contains` (KnownWorkspaces.ts): `cwd` resolves inside one of `known`
/// (missing roots keep their lexical path; a filesystem root grants nothing).
pub fn known_workspace(cwd: &str, known: &[PathBuf]) -> bool {
    let Ok(root) = paths::normalize_root(cwd) else {
        return false;
    };
    let Ok(real) = fs::canonicalize(&root) else {
        return false;
    };
    known.iter().any(|candidate| {
        if !candidate.is_absolute() {
            return false;
        }
        let resolved = fs::canonicalize(candidate).unwrap_or_else(|_| paths::lexical(candidate));
        resolved.parent().is_some() && inside(&resolved, &real)
    })
}

/// The workspace-relative name a save reports, worked out from the requested path alone, as
/// [paths::resolve_within_root] names it: `./b`, `a/../b` and `b/` all report `b`.
pub fn relative_display(requested: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    for component in Path::new(requested).components() {
        match component {
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            Component::ParentDir => {
                parts.pop();
            }
            _ => {}
        }
    }
    parts.join("/")
}

/// v1 `writeLocks` (KeyedLock): one writer per canonical file at a time.
fn write_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, std::sync::Weak<Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    locks.retain(|_, weak| weak.strong_count() > 0);
    if let Some(lock) = locks.get(path).and_then(std::sync::Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(path.to_path_buf(), Arc::downgrade(&lock));
    lock
}

/// v1 `writeFile` (:652-738) text handling: a known format is written back the same way (BOM,
/// line endings); a non-UTF-8 or mixed format cannot be.
fn encode(contents: &str, format: Option<&WorkspaceTextFormat>) -> Outcome<Vec<u8>> {
    let Some(format) = format else {
        return Ok(contents.as_bytes().to_vec());
    };
    if format.encoding != WorkspaceTextEncoding::Utf8
        || !matches!(
            format.line_ending,
            WorkspaceLineEnding::Lf | WorkspaceLineEnding::Crlf | WorkspaceLineEnding::Cr
        )
    {
        return Err(FileFailure::UnsupportedTextFormat);
    }
    let normalized = contents.replace("\r\n", "\n").replace('\r', "\n");
    let body = match format.line_ending {
        WorkspaceLineEnding::Crlf => normalized.replace('\n', "\r\n"),
        WorkspaceLineEnding::Cr => normalized.replace('\n', "\r"),
        _ => normalized,
    };
    let mut bytes = Vec::with_capacity(body.len() + 3);
    if format.bom {
        bytes.extend_from_slice(BOM);
    }
    bytes.extend_from_slice(body.as_bytes());
    Ok(bytes)
}

/// Saves a workspace file (v1 `writeFile` + `prepareAtomicWorkspaceWrite`): staged beside the
/// target and published with one rename, so a reader never sees half a file. With
/// `expected_version` the file must still have it (`changed_on_disk` / `deleted_on_disk`).
pub fn write(
    cwd: &str,
    requested: &str,
    contents: &str,
    expected_version: Option<&str>,
    format: Option<&WorkspaceTextFormat>,
) -> Outcome<WorkspaceFileWritten> {
    save(
        cwd,
        requested,
        contents,
        expected_version,
        format,
        false,
        None,
    )
}

/// Save using the directory descriptor authorized before the caller checked Git registration.
#[cfg(unix)]
pub(crate) fn write_authorized(
    cwd: &str,
    requested: &str,
    contents: &str,
    expected_version: Option<&str>,
    format: Option<&WorkspaceTextFormat>,
    root: (&std::os::fd::OwnedFd, &Path),
    fence: &PublicationFence<'_>,
) -> Outcome<WorkspaceFileWritten> {
    let (root, root_path) = root;
    save(
        cwd,
        requested,
        contents,
        expected_version,
        format,
        false,
        Some(SaveAuthorization {
            root,
            root_path,
            fence,
        }),
    )
}

/// Creates a workspace file that must not exist yet (v1 createOnly, atomicWorkspaceWrite.ts:233,
/// :297-304; MCP workspace.write with no expected version): an existing file, or one another
/// writer creates first, is changed_on_disk and keeps its bytes. Published with a hard link, which
/// fails atomically when the name is taken, instead of a rename, which would replace it.
pub fn create(
    cwd: &str,
    requested: &str,
    contents: &str,
    format: Option<&WorkspaceTextFormat>,
) -> Outcome<WorkspaceFileWritten> {
    save(cwd, requested, contents, None, format, true, None)
}

fn save(
    cwd: &str,
    requested: &str,
    contents: &str,
    expected_version: Option<&str>,
    format: Option<&WorkspaceTextFormat>,
    create_only: bool,
    authorization: Option<SaveAuthorization<'_>>,
) -> Outcome<WorkspaceFileWritten> {
    let target = resolve_write_target(cwd, requested)?;
    #[cfg(unix)]
    if authorization
        .as_ref()
        .is_some_and(|auth| auth.root_path != target.real_root)
    {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    let lock = write_lock(&target.real_target);
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    let current = resolve_write_target(cwd, requested)?;
    if current.real_target != target.real_target || current.real_root != target.real_root {
        return Err(FileFailure::ChangedOnDisk);
    }
    let bytes = encode(contents, format)?;
    if bytes.len() > limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES {
        return Err(FileFailure::UnsupportedTextFormat);
    }
    // The binding fence covers every filesystem mutation, including parent creation and staging.
    // A rebind cannot be admitted between those mutations and publication.
    #[cfg(test)]
    if authorization.is_some() {
        publish_hook::run(&target.real_target, publish_hook::Stage::BeforeFence);
    }
    let mut write = || {
        atomic_write(
            &target,
            &bytes,
            expected_version,
            create_only,
            authorization.as_ref(),
        )
    };
    match authorization.as_ref() {
        Some(authorization) => (authorization.fence)(&mut write)?,
        None => write()?,
    }
    Ok(WorkspaceFileWritten {
        relative_path: target.relative,
        version: Some(version_of(&bytes)),
    })
}

/// v1 `assertVersion` (atomicWorkspaceWrite.ts:60-96).
/// `open` opens the destination: on Unix through held descriptors without following links, so the
/// version is read from the file the save will replace (P5-M write review), elsewhere by its path.
/// It is called again afterwards to check the file there is still the one read.
fn assert_version(open: &dyn Fn() -> io::Result<File>, expected: &str) -> Outcome<()> {
    // A link (or a non-folder) on the way: the file there is not the one that was read.
    let swapped = |e: &io::Error| {
        cfg!(unix)
            && e.raw_os_error()
                .is_some_and(|c| c == libc_eloop() || c == libc_enotdir())
    };
    let mut file = match open() {
        Ok(file) => file,
        Err(e) if not_found(&e) => return Err(FileFailure::DeletedOnDisk),
        Err(e) if swapped(&e) => return Err(FileFailure::ChangedOnDisk),
        Err(e) => return failed(e),
    };
    let before = file.metadata().or_else(failed)?;
    if !before.is_file() || before.len() > READ_MAX_BYTES {
        return Err(FileFailure::ChangedOnDisk);
    }
    let mut bytes = vec![0u8; before.len() as usize + 1];
    let got = read_up_to(&mut file, &mut bytes).or_else(failed)?;
    let after = file.metadata().or_else(failed)?;
    let current = match open().and_then(|f| f.metadata()) {
        Ok(m) => m,
        Err(e) if not_found(&e) => return Err(FileFailure::DeletedOnDisk),
        Err(e) if swapped(&e) => return Err(FileFailure::ChangedOnDisk),
        Err(e) => return failed(e),
    };
    if before.len() != got as u64
        || !same_file_state(&before, &after)
        || !same_identity(&after, &current)
        || !same_file_state(&after, &current)
        || version_of(&bytes[..got]) != expected
    {
        return Err(FileFailure::ChangedOnDisk);
    }
    Ok(())
}

#[cfg(unix)]
fn same_identity(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}
#[cfg(not(unix))]
fn same_identity(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    true
}

/// v1 `prepareAtomicWorkspaceWrite` + publish (atomicWorkspaceWrite.ts:124-308).
fn atomic_write(
    target: &WriteTarget,
    bytes: &[u8],
    expected_version: Option<&str>,
    create_only: bool,
    authorization: Option<&SaveAuthorization<'_>>,
) -> Outcome<()> {
    let real_root = &target.real_root;
    let canonical = |p: &Path| -> Outcome<PathBuf> {
        let real = fs::canonicalize(p).or_else(failed)?;
        if inside(real_root, &real) {
            Ok(real)
        } else {
            Err(FileFailure::ResolvedPathOutsideRoot)
        }
    };
    // The root held once for the whole save, walked from `/` without links (review on 0b8e879b3).
    #[cfg(unix)]
    let held_root = match authorization {
        Some(authorization) => {
            let root = authorization.root;
            if authorization.root_path != real_root {
                return Err(FileFailure::ResolvedPathOutsideRoot);
            }
            let named = super::anchored::open_root(real_root).or_else(failed)?;
            if !super::anchored::same_folder(root, &named).or_else(failed)? {
                return Err(FileFailure::ResolvedPathOutsideRoot);
            }
            root.try_clone().or_else(failed)?
        }
        None => super::anchored::open_root(real_root).or_else(failed)?,
    };
    // Deletion is detected before any missing parent folder is made.
    if let Some(expected) = expected_version {
        let named = target
            .segments
            .iter()
            .fold(real_root.clone(), |p, s| p.join(s));
        let guarded = match fs::canonicalize(&named) {
            Ok(real) => real,
            Err(e) if not_found(&e) => return Err(FileFailure::DeletedOnDisk),
            Err(e) => return failed(e),
        };
        if !inside(real_root, &guarded) {
            return Err(FileFailure::ResolvedPathOutsideRoot);
        }
        #[cfg(unix)]
        {
            let relative = guarded
                .strip_prefix(real_root)
                .map_err(|_| FileFailure::ResolvedPathOutsideRoot)?;
            assert_version(
                &|| super::anchored::open_file_in(&held_root, relative),
                expected,
            )?;
        }
        #[cfg(not(unix))]
        assert_version(&|| open_read(&guarded), expected)?;
    }
    // The folder at `dir` (canonical, inside the root) opened from the root's descriptor without
    // following links (Unix): every create, link and rename below happens relative to it, so a
    // folder swapped for a link after a check cannot send them outside (review on 2a5a534cc). The
    // root is held once, walked from `/` without links (review on 0b8e879b3).
    #[cfg(unix)]
    let anchor = |dir: &Path| -> Outcome<std::os::fd::OwnedFd> {
        let relative = dir
            .strip_prefix(real_root)
            .map_err(|_| FileFailure::ResolvedPathOutsideRoot)?;
        super::anchored::open_dir_in(&held_root, relative).or_else(failed)
    };
    // One folder at a time: a recursive create on an unchecked suffix could leave the root through
    // a link.
    let (basename, folders) = target
        .segments
        .split_last()
        .ok_or(FileFailure::WorkspacePathOutsideRoot)?;
    let mut parent = real_root.clone();
    for folder in folders {
        let candidate = parent.join(folder);
        #[cfg(unix)]
        let made = super::anchored::mkdir_at(&anchor(&parent)?, folder);
        #[cfg(not(unix))]
        let made = fs::create_dir(&candidate);
        match made {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return failed(e),
        }
        parent = canonical(&candidate)?;
    }
    let mut destination = parent.join(basename);
    let existing_link = match fs::symlink_metadata(&destination) {
        Ok(m) => Some(m),
        Err(e) if not_found(&e) => None,
        Err(e) => return failed(e),
    };
    // A valid file alias is kept; a dangling link is never treated as a missing file.
    if existing_link.is_some() {
        destination = canonical(&destination)?;
    }
    let parent = destination
        .parent()
        .ok_or(FileFailure::OperationFailed)?
        .to_path_buf();
    let existing = match existing_link {
        Some(_) => Some(fs::metadata(&destination).or_else(failed)?),
        None => None,
    };
    // v1 :233: a create finds the name taken before staging anything.
    if create_only && existing_link.is_some() {
        return Err(FileFailure::ChangedOnDisk);
    }
    if existing.as_ref().is_some_and(|m| !m.is_file()) {
        return Err(FileFailure::PathNotFile);
    }
    if existing
        .as_ref()
        .is_some_and(|m| m.permissions().readonly())
    {
        return Err(FileFailure::OperationFailed);
    }
    // Staging names stay short even when the destination is near NAME_MAX.
    let temporary_name = std::ffi::OsString::from(format!(".goat.{}.tmp", uuid::Uuid::new_v4()));
    let temporary = parent.join(&temporary_name);
    #[cfg(unix)]
    let destination_name = destination
        .file_name()
        .ok_or(FileFailure::OperationFailed)?
        .to_owned();
    #[cfg(unix)]
    let parent_dir = anchor(&parent)?;
    #[cfg(unix)]
    let staged = {
        use std::os::unix::fs::PermissionsExt;
        super::anchored::create_new_at(
            &parent_dir,
            &temporary_name,
            existing
                .as_ref()
                .map_or(0o666, |m| m.permissions().mode() & 0o7777),
        )
        .or_else(failed)?
    };
    #[cfg(not(unix))]
    let staged = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)
        .or_else(failed)?;
    // The name in the held folder is still the staged file (same inode, never a link).
    #[cfg(unix)]
    let ours = {
        use std::os::unix::fs::MetadataExt;
        let staged_id = staged.metadata().or_else(failed)?;
        let (dev, ino) = (staged_id.dev(), staged_id.ino());
        let parent_dir = &parent_dir;
        move |name: &std::ffi::OsStr| {
            super::anchored::identity_at(parent_dir, name)
                .is_ok_and(|(d, i, regular)| regular && d == dev && i == ino)
        }
    };
    // The held folder is still the one at its checked path, walked afresh from `/`: a folder moved
    // out of the workspace (a link or another folder left in its place) fails this.
    #[cfg(unix)]
    let still_inside = || -> Outcome<()> {
        let relative = parent
            .strip_prefix(real_root)
            .map_err(|_| FileFailure::ResolvedPathOutsideRoot)?;
        match super::anchored::open_dir_under(real_root, relative) {
            Ok(now) if super::anchored::same_folder(&now, &parent_dir).unwrap_or(false) => Ok(()),
            _ => Err(FileFailure::ResolvedPathOutsideRoot),
        }
    };
    // Only ever removes the staged file: a name taken over by someone else is left alone.
    let cleanup = || {
        #[cfg(unix)]
        if ours(&temporary_name) {
            let _ = super::anchored::unlink_at(&parent_dir, &temporary_name);
        }
        #[cfg(not(unix))]
        let _ = fs::remove_file(&temporary);
    };
    let result = (|mut staged: File| -> Outcome<()> {
        let identity = staged.metadata().or_else(failed)?;
        let validate = || -> Outcome<()> {
            // The staged name in the held folder is still the file written (never a link).
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let (dev, ino, regular) =
                    super::anchored::identity_at(&parent_dir, &temporary_name).or_else(failed)?;
                if !regular || dev != identity.dev() || ino != identity.ino() {
                    return Err(FileFailure::OperationFailed);
                }
            }
            let real_parent = canonical(&parent)?;
            let real_temporary = canonical(&temporary)?;
            let current = fs::symlink_metadata(&temporary).or_else(failed)?;
            if real_parent != parent
                || real_temporary != temporary
                || !current.is_file()
                || !same_identity(&current, &identity)
            {
                return Err(FileFailure::OperationFailed);
            }
            Ok(())
        };
        validate()?;
        staged.write_all(bytes).or_else(failed)?;
        // Writing can clear set-id bits on POSIX: restore the existing mode, whatever the umask.
        #[cfg(unix)]
        if let Some(existing) = &existing {
            staged
                .set_permissions(existing.permissions())
                .or_else(failed)?;
        }
        staged.sync_all().or_else(failed)?;
        // Closed before the rename: Windows cannot rename an open file.
        drop(staged);
        validate()?;
        #[cfg(test)]
        publish_hook::run(&destination, publish_hook::Stage::Version);
        if let Some(expected) = expected_version {
            #[cfg(unix)]
            assert_version(
                &|| super::anchored::open_file_at(&parent_dir, &destination_name),
                expected,
            )?;
            #[cfg(not(unix))]
            assert_version(&|| open_read(&destination), expected)?;
        }
        #[cfg(test)]
        publish_hook::run(&destination, publish_hook::Stage::Before);
        #[cfg(unix)]
        return publish_held(PublishHeld {
            parent_dir: &parent_dir,
            temporary_name: &temporary_name,
            destination_name: &destination_name,
            create_only,
            replaces: existing.is_some(),
            require_rollback: authorization.is_some(),
            still_inside: &still_inside,
            ours: &ours,
            #[cfg(test)]
            destination: &destination,
        });
        #[cfg(not(unix))]
        if create_only {
            // v1 :298-303: a link, never a rename, so a file created meanwhile is not replaced.
            return match fs::hard_link(&temporary, &destination) {
                Ok(()) => {
                    cleanup();
                    Ok(())
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    Err(FileFailure::ChangedOnDisk)
                }
                Err(e) => failed(e),
            };
        }
        #[cfg(not(unix))]
        fs::rename(&temporary, &destination).or_else(failed)
    })(staged);
    if result.is_err() {
        cleanup();
    }
    result
}

/// What [publish_held] needs from [atomic_write].
#[cfg(unix)]
struct PublishHeld<'a> {
    parent_dir: &'a std::os::fd::OwnedFd,
    temporary_name: &'a std::ffi::OsStr,
    destination_name: &'a std::ffi::OsStr,
    create_only: bool,
    replaces: bool,
    require_rollback: bool,
    still_inside: &'a dyn Fn() -> Outcome<()>,
    ours: &'a dyn Fn(&std::ffi::OsStr) -> bool,
    #[cfg(test)]
    destination: &'a Path,
}

/// Publishes the staged file inside the held parent folder (Unix; reviews on 2a5a534cc and
/// 0b8e879b3). The folder is checked to still be at its path just before and just after: a folder
/// moved out of the workspace in between gets nothing. A create links (never replaces) and, if the
/// folder moved, removes its link only while the name is still its file. A save over an existing
/// file exchanges the two in one step, so if the folder moved the exchange is undone and the old
/// bytes are back; where the filesystem cannot exchange, it renames (the old bytes are then gone,
/// and the new ones stay). A save to a new name renames and, if the folder moved, removes its file.
/// A move after the last check is the same as one after the save finished.
#[cfg(unix)]
fn publish_held(p: PublishHeld<'_>) -> Outcome<()> {
    use super::anchored::{exchange_at, link_at, rename_at, unlink_at};
    let after = || {
        #[cfg(test)]
        publish_hook::run(p.destination, publish_hook::Stage::After);
    };
    (p.still_inside)()?;
    let undo_new = |failure: FileFailure| -> Outcome<()> {
        if (p.ours)(p.destination_name) {
            let _ = unlink_at(p.parent_dir, p.destination_name);
        }
        Err(failure)
    };
    if p.create_only || (p.require_rollback && !p.replaces) {
        // v1 :298-303: a link, never a rename, so a file created meanwhile is not replaced.
        return match link_at(p.parent_dir, p.temporary_name, p.destination_name) {
            Ok(()) => {
                let _ = unlink_at(p.parent_dir, p.temporary_name);
                after();
                (p.still_inside)().or_else(undo_new)
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(FileFailure::ChangedOnDisk),
            Err(e) => failed(e),
        };
    }
    if p.replaces {
        match exchange_at(p.parent_dir, p.temporary_name, p.destination_name) {
            Ok(()) => {
                after();
                if let Err(failure) = (p.still_inside)() {
                    // Put the old file back; the new bytes return to the staging name for cleanup.
                    if (p.ours)(p.destination_name) {
                        let _ = exchange_at(p.parent_dir, p.temporary_name, p.destination_name);
                    }
                    return Err(failure);
                }
                // The staging name now holds the old file.
                let _ = unlink_at(p.parent_dir, p.temporary_name);
                return Ok(());
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::Unsupported | io::ErrorKind::NotFound
                ) =>
            {
                if p.require_rollback {
                    return Err(FileFailure::OperationFailed);
                }
            }
            Err(e) => return failed(e),
        }
    }
    // A failed rename keeps the old bytes: the destination is never removed first.
    rename_at(p.parent_dir, p.temporary_name, p.destination_name).or_else(failed)?;
    after();
    match (p.still_inside)() {
        Ok(()) => Ok(()),
        Err(failure) if p.replaces => Err(failure),
        Err(failure) => undo_new(failure),
    }
}

/// Test seam: runs a step just before or just after one destination is published, so a test can
/// swap folders and names at exactly that point. Keyed by destination so parallel tests do not see
/// it.
#[cfg(test)]
pub(crate) mod publish_hook {
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Stage {
        /// Before binding validation and any workspace mutation.
        BeforeFence,
        /// Just before the version is checked a last time.
        Version,
        Before,
        After,
    }

    type Hook = (PathBuf, Stage, Box<dyn FnOnce() + Send>);
    static HOOKS: Mutex<Vec<Hook>> = Mutex::new(Vec::new());

    pub fn set(destination: PathBuf, stage: Stage, step: impl FnOnce() + Send + 'static) {
        HOOKS
            .lock()
            .unwrap()
            .push((destination, stage, Box::new(step)));
    }

    pub(super) fn run(destination: &Path, stage: Stage) {
        let step = {
            let mut hooks = HOOKS.lock().unwrap();
            let at = hooks
                .iter()
                .position(|(d, s, _)| d == destination && *s == stage);
            at.map(|at| hooks.remove(at).2)
        };
        if let Some(step) = step {
            step();
        }
    }
}
