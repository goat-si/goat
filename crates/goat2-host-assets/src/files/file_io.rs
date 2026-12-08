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
use std::collections::VecDeque;
use std::ffi::OsString;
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

/// v1 `ProjectFileFailure` (packages/contracts/src/project.ts:482-491), plus `PermissionDenied`
/// for OS `EACCES`/`EPERM` reads so the UI never shows a generic read failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFailure {
    WorkspacePathOutsideRoot,
    ResolvedPathOutsideRoot,
    PermissionDenied,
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
            Self::WorkspacePathOutsideRoot => "workspace_path_outside_root",
            Self::ResolvedPathOutsideRoot => "resolved_path_outside_root",
            Self::PermissionDenied => "permission_denied",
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
            Self::WorkspacePathOutsideRoot => "The file is outside the workspace.",
            Self::ResolvedPathOutsideRoot => "The file resolves outside the workspace.",
            Self::PermissionDenied => "Permission denied reading the file.",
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
            Self::WorkspacePathOutsideRoot
            | Self::ResolvedPathOutsideRoot
            | Self::PermissionDenied => AgentSurfaceErrorCode::PermissionDenied,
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

fn failed<T>(_: impl std::fmt::Debug) -> Outcome<T> {
    Err(FileFailure::OperationFailed)
}

fn io_failed<T>(e: io::Error) -> Outcome<T> {
    match e.kind() {
        io::ErrorKind::NotFound => Err(FileFailure::DeletedOnDisk),
        io::ErrorKind::PermissionDenied => Err(FileFailure::PermissionDenied),
        _ => Err(FileFailure::OperationFailed),
    }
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

/// The host data folder's subfolder that holds GOAT's managed worktrees by default
/// (worktree/wiring.rs): user workspaces, readable like any other (review on f90cd1e04).
pub const MANAGED_WORKTREES: &str = "worktrees";

const MAX_SYMLINK_HOPS: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum InternalPlace {
    Outside,
    DataRoot,
    WorktreesRoot,
    Worktree,
    DataSecret,
    SystemForbidden,
}

#[derive(Debug)]
struct InternalData {
    #[cfg(unix)]
    data: PathBuf,
    #[cfg(unix)]
    worktrees: PathBuf,
    #[cfg(unix)]
    data_id: (u64, u64),
    #[cfg(unix)]
    worktrees_id: Option<(u64, u64)>,
    #[cfg(not(unix))]
    data_folded: String,
    #[cfg(not(unix))]
    worktrees_folded: String,
}

/// Guards the host's own data folder (outside managed worktrees) and Unix fd pseudo-paths
/// (`/dev/fd`, `/proc/{self,thread-self,<pid>}/fd`, matching GOAT 1 `serverInternalPaths.ts:24-25`).
///
/// On Unix, identity is checked by both canonical path and `(dev, ino)` so case-insensitive mounts
/// (`ext4 casefold`, exFAT, SMB, APFS) cannot bypass it with alternate spellings; elsewhere by
/// case-folded paths with any `\\?\` prefix stripped.
#[derive(Debug)]
pub(crate) struct InternalGuard {
    data: Option<InternalData>,
}

enum OwnedComponent {
    Prefix(OsString),
    RootDir,
    CurDir,
    ParentDir,
    Normal(OsString),
}

impl From<Component<'_>> for OwnedComponent {
    fn from(component: Component<'_>) -> Self {
        match component {
            Component::Prefix(p) => Self::Prefix(p.as_os_str().to_os_string()),
            Component::RootDir => Self::RootDir,
            Component::CurDir => Self::CurDir,
            Component::ParentDir => Self::ParentDir,
            Component::Normal(s) => Self::Normal(s.to_os_string()),
        }
    }
}

#[cfg(unix)]
fn unix_identity(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    (meta.dev(), meta.ino())
}

#[cfg(not(unix))]
fn fold_non_unix_path(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches('\\').to_lowercase()
}

/// GOAT 1 `serverInternalPaths.ts:24-25`: `/dev/fd` (and Linux `/proc/{self,thread-self,<pid>}/fd`)
/// expose open host descriptors without resolving to the underlying file's real path.
#[cfg(unix)]
fn is_forbidden_system_path(path: &Path) -> bool {
    let mut comps = path.components();
    if !matches!(comps.next(), Some(Component::RootDir)) {
        return false;
    }
    let Some(Component::Normal(first)) = comps.next() else {
        return false;
    };
    let Some(Component::Normal(second)) = comps.next() else {
        return false;
    };
    let first = first.to_string_lossy();
    let second = second.to_string_lossy();
    if first.eq_ignore_ascii_case("dev") && second.eq_ignore_ascii_case("fd") {
        return true;
    }
    if first == "proc"
        && (second == "self"
            || second == "thread-self"
            || second.parse::<u32>().ok() == Some(std::process::id()))
        && let Some(Component::Normal(third)) = comps.next()
    {
        let third = third.to_string_lossy();
        if third == "fd" || third == "fdinfo" {
            return true;
        }
    }
    false
}

#[cfg(not(unix))]
fn is_forbidden_system_path(_: &Path) -> bool {
    false
}

impl InternalGuard {
    /// Builds a guard for `internal`, failing closed if a configured data folder cannot be
    /// resolved or identified (review on 05762a37d).
    pub(crate) fn new(internal: Option<&Path>) -> Outcome<Self> {
        let Some(internal) = internal else {
            return Ok(Self { data: None });
        };
        let data = fs::canonicalize(internal).or_else(failed)?;
        let worktrees = data.join(MANAGED_WORKTREES);
        #[cfg(unix)]
        let inner = {
            let data_id = unix_identity(&fs::metadata(&data).or_else(failed)?);
            let worktrees_id = fs::metadata(&worktrees).ok().map(|m| unix_identity(&m));
            InternalData {
                data,
                worktrees,
                data_id,
                worktrees_id,
            }
        };
        #[cfg(not(unix))]
        let inner = {
            let data_folded = fold_non_unix_path(&data);
            let worktrees_folded = fold_non_unix_path(&worktrees);
            InternalData {
                data_folded,
                worktrees_folded,
            }
        };
        Ok(Self { data: Some(inner) })
    }

    #[cfg(unix)]
    pub(crate) fn data_id(&self) -> Option<(u64, u64)> {
        self.data.as_ref().map(|d| d.data_id)
    }

    #[cfg(unix)]
    fn canonicalize_known_step(&self, next: PathBuf, meta: &fs::Metadata) -> PathBuf {
        if let Some(d) = &self.data {
            let id = unix_identity(meta);
            if id == d.data_id {
                return d.data.clone();
            }
            if Some(id) == d.worktrees_id {
                return d.worktrees.clone();
            }
        }
        next
    }

    #[cfg(not(unix))]
    fn canonicalize_known_step(&self, next: PathBuf, _meta: &fs::Metadata) -> PathBuf {
        next
    }

    fn place(&self, path: &Path) -> InternalPlace {
        if is_forbidden_system_path(path) {
            return InternalPlace::SystemForbidden;
        }
        let Some(d) = &self.data else {
            return InternalPlace::Outside;
        };
        #[cfg(unix)]
        {
            if path == d.data {
                return InternalPlace::DataRoot;
            }
            if path == d.worktrees {
                return InternalPlace::WorktreesRoot;
            }
            if inside(&d.worktrees, path) {
                return InternalPlace::Worktree;
            }
            if inside(&d.data, path) {
                return InternalPlace::DataSecret;
            }
            for (depth, ancestor) in path.ancestors().enumerate() {
                let Ok(meta) = fs::symlink_metadata(ancestor) else {
                    continue;
                };
                let id = unix_identity(&meta);
                if Some(id) == d.worktrees_id {
                    return if depth == 0 {
                        InternalPlace::WorktreesRoot
                    } else {
                        InternalPlace::Worktree
                    };
                }
                if id == d.data_id {
                    return if depth == 0 {
                        InternalPlace::DataRoot
                    } else {
                        InternalPlace::DataSecret
                    };
                }
            }
            InternalPlace::Outside
        }
        #[cfg(not(unix))]
        {
            let folded = fold_non_unix_path(path);
            if folded == d.data_folded {
                return InternalPlace::DataRoot;
            }
            if folded == d.worktrees_folded {
                return InternalPlace::WorktreesRoot;
            }
            if folded
                .strip_prefix(&d.worktrees_folded)
                .is_some_and(|rest| rest.starts_with('\\'))
            {
                return InternalPlace::Worktree;
            }
            if folded
                .strip_prefix(&d.data_folded)
                .is_some_and(|rest| rest.starts_with('\\'))
            {
                return InternalPlace::DataSecret;
            }
            InternalPlace::Outside
        }
    }

    /// True if a resolved/canonical path must not be accessed (inside host data outside a managed
    /// worktree, the `worktrees` container itself, or `/dev/fd` / `/proc/*/fd`).
    pub(crate) fn is_blocked_resolved(&self, real: &Path) -> bool {
        !matches!(
            self.place(real),
            InternalPlace::Outside | InternalPlace::Worktree
        )
    }

    /// True if a direct directory entry (file or folder) must be hidden from listings.
    pub(crate) fn blocks_entry(&self, child: &Path) -> bool {
        if is_forbidden_system_path(child) {
            return true;
        }
        #[cfg(unix)]
        if let Some(d) = &self.data
            && let Ok(meta) = fs::symlink_metadata(child)
        {
            let id = unix_identity(&meta);
            if id == d.data_id || Some(id) == d.worktrees_id {
                return true;
            }
        }
        self.is_blocked_resolved(child)
    }

    /// Component-by-component walk of `candidate` resolving symlinks (including dangling ones via
    /// `read_link`) BEFORE popping `..`, so `symlink/..`, dangling symlinks, case-insensitive
    /// spellings, and missing/unreadable entries inside host `internal` or `/dev/fd` are refused
    /// before `canonicalize` can act as an existence or permission oracle.
    ///
    /// If `allowed_network_root` is `None`, any symlink targeting a Windows network/device path is
    /// also refused before `canonicalize` can contact it.
    pub(crate) fn hits_candidate(
        &self,
        candidate: &Path,
        allowed_network_root: Option<&Path>,
    ) -> bool {
        let mut queue: VecDeque<OwnedComponent> =
            candidate.components().map(OwnedComponent::from).collect();
        let mut current = PathBuf::new();
        let mut symlink_hops = 0usize;
        let mut touched_internal = false;

        while let Some(component) = queue.pop_front() {
            match component {
                OwnedComponent::Prefix(p) => current.push(p),
                OwnedComponent::RootDir => current.push(Component::RootDir.as_os_str()),
                OwnedComponent::CurDir => {}
                OwnedComponent::ParentDir => match self.place(&current) {
                    InternalPlace::SystemForbidden
                    | InternalPlace::DataSecret
                    | InternalPlace::DataRoot
                    | InternalPlace::WorktreesRoot => return true,
                    InternalPlace::Worktree => {
                        current.pop();
                        if self.place(&current) != InternalPlace::Worktree {
                            return true;
                        }
                    }
                    InternalPlace::Outside => {
                        if current.parent().is_some() {
                            current.pop();
                        }
                    }
                },
                OwnedComponent::Normal(name) => {
                    let next = current.join(name);
                    if is_forbidden_system_path(&next) {
                        return true;
                    }
                    match fs::symlink_metadata(&next) {
                        Ok(meta) if meta.file_type().is_symlink() => {
                            symlink_hops += 1;
                            if symlink_hops > MAX_SYMLINK_HOPS {
                                return touched_internal;
                            }
                            match fs::read_link(&next) {
                                Ok(target) => {
                                    if is_forbidden_system_path(&target) {
                                        return true;
                                    }
                                    if is_network_path(&target)
                                        && !allowed_network_root.is_some_and(|root| {
                                            paths::lexical(&target).starts_with(root)
                                        })
                                    {
                                        return true;
                                    }
                                    if target.is_absolute() {
                                        current.clear();
                                    } else if target.has_root() {
                                        if let Some(Component::Prefix(prefix)) =
                                            current.components().next()
                                        {
                                            current = PathBuf::from(prefix.as_os_str());
                                        } else {
                                            current.clear();
                                        }
                                    }
                                    let comps: Vec<OwnedComponent> =
                                        target.components().map(OwnedComponent::from).collect();
                                    for comp in comps.into_iter().rev() {
                                        queue.push_front(comp);
                                    }
                                    continue;
                                }
                                Err(_) => {
                                    if touched_internal
                                        || !matches!(self.place(&next), InternalPlace::Outside)
                                    {
                                        return true;
                                    }
                                    current = next;
                                }
                            }
                        }
                        Ok(meta) => {
                            current = self.canonicalize_known_step(next, &meta);
                        }
                        Err(_) => {
                            current = next;
                        }
                    }
                    match self.place(&current) {
                        InternalPlace::SystemForbidden | InternalPlace::DataSecret => return true,
                        InternalPlace::DataRoot
                        | InternalPlace::WorktreesRoot
                        | InternalPlace::Worktree => {
                            touched_internal = true;
                        }
                        InternalPlace::Outside => {}
                    }
                }
            }
        }
        self.is_blocked_resolved(&current)
    }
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
    guard: &InternalGuard,
) -> Outcome<(String, Option<PathBuf>)> {
    // A device name is never a file to read on Windows (CON could wait on console input).
    if names_dos_device(Path::new(requested), cfg!(windows)) {
        return Err(FileFailure::PathNotFile);
    }
    let mut host_path =
        if requested == "~" || requested.starts_with("~/") || requested.starts_with("~\\") {
            paths::expand_home(requested)
        } else {
            PathBuf::from(requested)
        };
    // An absolute or ~/ path reads a host file in place (a report an agent wrote elsewhere), as v1.
    // A network/device path still has to sit inside the workspace (Windows signs in to its host).
    if host_path.is_absolute() {
        let mut allowed_network_root: Option<PathBuf> = None;
        if is_network_path(&host_path) {
            let root = paths::normalize_root(cwd).map_err(|_| FileFailure::OperationFailed)?;
            let normalized = paths::lexical(&host_path);
            if !normalized.starts_with(&root) {
                return Err(FileFailure::WorkspacePathOutsideRoot);
            }
            // Match GOAT 1 WorkspaceFileSystem.ts:302-306: pass lexically resolved path for
            // approved network targets so verbatim UNC paths never carry raw `..` segments.
            host_path = normalized;
            allowed_network_root = Some(root);
        }
        // Check host data folder and /dev/fd BEFORE canonicalize so absent/unreadable entries and
        // symlink/.. or dangling-symlink probes never become existence or permission oracles.
        if guard.hits_candidate(&host_path, allowed_network_root.as_deref()) {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        return match fs::canonicalize(&host_path) {
            Ok(real) => {
                if guard.is_blocked_resolved(&real) {
                    return Err(FileFailure::WorkspacePathOutsideRoot);
                }
                if is_network_path(&real) {
                    let allowed = allowed_network_root
                        .as_deref()
                        .and_then(|r| fs::canonicalize(r).ok())
                        .is_some_and(|real_root| inside(&real_root, &real));
                    if !allowed {
                        return Err(FileFailure::WorkspacePathOutsideRoot);
                    }
                }
                Ok((requested.to_owned(), Some(real)))
            }
            Err(e) if allow_missing && not_found(&e) => {
                if fs::symlink_metadata(&host_path).is_ok() {
                    return failed(e);
                }
                Ok((requested.to_owned(), None))
            }
            Err(e) => {
                if not_found(&e) && fs::symlink_metadata(&host_path).is_ok() {
                    return failed(e);
                }
                io_failed(e)
            }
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
    let allowed_network_root = is_network_path(&root).then_some(root.as_path());
    if guard.hits_candidate(&root, allowed_network_root)
        || guard.hits_candidate(&absolute, allowed_network_root)
    {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let real_root = fs::canonicalize(&root).or_else(io_failed)?;
    if guard.is_blocked_resolved(&real_root) {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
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
            Err(e) => {
                if not_found(&e) && fs::symlink_metadata(&candidate).is_ok() {
                    return failed(e);
                }
                return io_failed(e);
            }
        }
    };
    if !inside(&real_root, &real_target) {
        return Err(FileFailure::ResolvedPathOutsideRoot);
    }
    if guard.is_blocked_resolved(&real_target) {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    Ok((relative, exists.then_some(real_target)))
}

/// Pure Windows network/device namespace classifier (cross-platform testable): matches UNC
/// (`\\server\share`, `//server/share`), verbatim UNC (`\\?\UNC\...`), verbatim device namespaces
/// (`\\?\GLOBALROOT\Device\Mup\...`), and Win32 device paths (`\\.\pipe\...`), while excluding
/// local verbatim drive paths (`\\?\C:\...`).
#[cfg(any(windows, test))]
pub(crate) fn is_windows_network_or_device_str(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    let starts_double_sep = matches!((bytes[0], bytes[1]), (b'\\', b'\\') | (b'/', b'/'));
    if !starts_double_sep {
        return false;
    }
    // Allow verbatim local disk paths `\\?\C:\...` (or `\\?\C:/...`).
    if bytes.len() >= 7
        && matches!(bytes[0], b'\\' | b'/')
        && matches!(bytes[1], b'\\' | b'/')
        && bytes[2] == b'?'
        && matches!(bytes[3], b'\\' | b'/')
        && bytes[4].is_ascii_alphabetic()
        && bytes[5] == b':'
        && matches!(bytes[6], b'\\' | b'/')
    {
        return false;
    }
    true
}

#[cfg(windows)]
pub(crate) fn is_network_path(path: &Path) -> bool {
    use std::path::Prefix;
    let prefix_blocked = matches!(
        path.components().next(),
        Some(Component::Prefix(p))
            if matches!(
                p.kind(),
                Prefix::UNC(..)
                    | Prefix::VerbatimUNC(..)
                    | Prefix::Verbatim(..)
                    | Prefix::DeviceNS(..)
            )
    );
    prefix_blocked || path.to_str().is_some_and(is_windows_network_or_device_str)
}
#[cfg(not(windows))]
pub(crate) fn is_network_path(_: &Path) -> bool {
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
pub fn resolve_asset_file(cwd: &str, requested: &str, internal: Option<&Path>) -> Outcome<PathBuf> {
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
    let guard = InternalGuard::new(internal)?;
    if guard.is_blocked_resolved(&target) {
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
    let guard = InternalGuard::new(internal)?;
    let (relative, target) = resolve_read_target(cwd, requested, allow_missing, &guard)?;
    let Some(target) = target else {
        return Ok(absent(relative));
    };
    if guard.is_blocked_resolved(&target) {
        return Err(FileFailure::WorkspacePathOutsideRoot);
    }
    let mut file = match open_read(&target) {
        Ok(file) => file,
        Err(e) if allow_missing && not_found(&e) => return Ok(absent(relative)),
        Err(e) => return io_failed(e),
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
    let guard = InternalGuard::new(internal)?;
    // Unix: the host data folder is refused by identity (device and inode), never by spelling: a
    // case- or normalization-insensitive volume opens it under another spelling of its name (review
    // on c9ac0aeee). Every folder opened on the way, the held root included, is compared with it.
    #[cfg(unix)]
    let mut file = {
        use super::anchored::{hold_root, identity_of, open_dir_at, open_file_at};
        let refuse = |e: io::Error| match e.raw_os_error() {
            Some(libc::ENOENT) => FileFailure::DeletedOnDisk,
            Some(libc::EACCES | libc::EPERM) => FileFailure::PermissionDenied,
            Some(libc::ELOOP | libc::ENOTDIR) => FileFailure::ResolvedPathOutsideRoot,
            _ => FileFailure::OperationFailed,
        };
        let (real_root, held) = hold_root(root).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => FileFailure::DeletedOnDisk,
            io::ErrorKind::PermissionDenied => FileFailure::PermissionDenied,
            _ => FileFailure::OperationFailed,
        })?;
        // A root inside a managed worktree never passes through the data folder itself on a walk
        // down (no "..", no links), so only a root in the rest of the data folder is refused here.
        if guard.is_blocked_resolved(&real_root) {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        let avoid = guard.data_id();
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
        let real_root = fs::canonicalize(root).or_else(io_failed)?;
        if guard.is_blocked_resolved(&real_root) {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        let joined = real_root.join(Path::new(relative));
        let real = fs::canonicalize(&joined).map_err(|e| {
            if not_found(&e) && fs::symlink_metadata(&joined).is_ok() {
                FileFailure::OperationFailed
            } else {
                match e.kind() {
                    io::ErrorKind::NotFound => FileFailure::DeletedOnDisk,
                    io::ErrorKind::PermissionDenied => FileFailure::PermissionDenied,
                    _ => FileFailure::OperationFailed,
                }
            }
        })?;
        if !inside(&real_root, &real) || in_git_folder(&real) {
            return Err(FileFailure::ResolvedPathOutsideRoot);
        }
        // Refuse both direct internal targets and a root above the data folder stepping through it.
        if guard.is_blocked_resolved(&real)
            || (matches!(guard.place(&real_root), InternalPlace::Outside)
                && !matches!(guard.place(&real), InternalPlace::Outside))
        {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        open_read(&real).or_else(io_failed)?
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
pub(crate) fn is_git_metadata_name(segment: &str) -> bool {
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
    resolve_write_target_on(cwd, requested, cfg!(windows))
}

/// On Windows, whether a segment of `path` is an MS-DOS device name (see
/// [goat2_thread_store::is_windows_reserved_device_name]): Win32 turns such a path into the device
/// itself, so it never names a file in the workspace. Elsewhere these are ordinary names.
fn names_dos_device(path: &Path, windows: bool) -> bool {
    windows
        && path.components().any(|c| match c {
            Component::Normal(name) => {
                goat2_thread_store::is_windows_reserved_device_name(&name.to_string_lossy())
            }
            _ => false,
        })
}

/// [resolve_write_target] with the host's platform as a parameter, so tests on any host drive the
/// Windows rules.
fn resolve_write_target_on(cwd: &str, requested: &str, windows: bool) -> Outcome<WriteTarget> {
    // Windows opens a device name (NUL.txt, sub\con) as the device in every folder, so the save
    // would report success and write nothing (fuck-powershell case reserved-dos-device-names).
    if names_dos_device(Path::new(requested), windows) {
        return Err(FileFailure::PathNotFile);
    }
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
    let Some(real) = canonical_workspace_cwd(cwd) else {
        return false;
    };
    known.iter().any(|candidate| {
        canonical_known_root(candidate)
            .is_some_and(|resolved| inside_known_root(&real, std::slice::from_ref(&resolved)))
    })
}

/// The disk half of [known_workspace] for the folder asked about: its canonical path, `None`
/// when it is not an existing absolute folder. Blocking (callers bound it, fs_gate).
pub fn canonical_workspace_cwd(cwd: &str) -> Option<PathBuf> {
    let root = paths::normalize_root(cwd).ok()?;
    fs::canonicalize(&root).ok()
}

/// The disk half of [known_workspace] for one known root: canonical, else its lexical path (a
/// missing root); `None` for a relative one. Blocking (callers bound it, fs_gate).
pub fn canonical_known_root(candidate: &Path) -> Option<PathBuf> {
    if !candidate.is_absolute() {
        return None;
    }
    Some(fs::canonicalize(candidate).unwrap_or_else(|_| paths::lexical(candidate)))
}

/// The pure half of [known_workspace]: whether the canonical `real` lies inside one of the
/// resolved roots (a filesystem root grants nothing).
pub fn inside_known_root(real: &Path, resolved: &[PathBuf]) -> bool {
    resolved
        .iter()
        .any(|root| root.parent().is_some() && inside(root, real))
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
    save(cwd, requested, contents, expected_version, format, false)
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
    save(cwd, requested, contents, None, format, true)
}

fn save(
    cwd: &str,
    requested: &str,
    contents: &str,
    expected_version: Option<&str>,
    format: Option<&WorkspaceTextFormat>,
    create_only: bool,
) -> Outcome<WorkspaceFileWritten> {
    let target = resolve_write_target(cwd, requested)?;
    let lock = write_lock(&target.real_target);
    let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
    let current = resolve_write_target(cwd, requested)?;
    if current.real_target != target.real_target {
        return Err(FileFailure::ChangedOnDisk);
    }
    let bytes = encode(contents, format)?;
    if bytes.len() > limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES {
        return Err(FileFailure::UnsupportedTextFormat);
    }
    atomic_write(&target, &bytes, expected_version, create_only)?;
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
    let held_root = super::anchored::open_root(real_root).or_else(failed)?;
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
    if p.create_only {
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
                ) => {}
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
        /// Just before the version is checked a last time.
        Version,
        Before,
        #[cfg(unix)]
        After,
    }

    type Hook = (PathBuf, Stage, Box<dyn FnOnce() + Send>);
    static HOOKS: Mutex<Vec<Hook>> = Mutex::new(Vec::new());

    #[cfg(unix)]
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

#[cfg(test)]
mod device_name_tests {
    use super::*;

    /// fuck-powershell case reserved-dos-device-names: on Windows a path segment such as NUL.txt
    /// opens the Null device in every folder, so a save would report success and write nothing.
    /// The Windows rules refuse it; elsewhere these are ordinary file names.
    #[test]
    fn windows_refuses_dos_device_names_in_a_workspace_write() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let cwd = dir.path().to_str().unwrap();
        for bad in [
            "NUL.txt",
            "sub/con",
            "sub/AUX.tar.gz",
            "COM1",
            "lpt9.log",
            "nul. ",
            "CON .txt",
            "com\u{b9}.txt",
            "sub/NUL/a.txt",
            "PRN:",
        ] {
            assert!(
                matches!(
                    resolve_write_target_on(cwd, bad, true),
                    Err(FileFailure::PathNotFile)
                ),
                "{bad}"
            );
        }
        for ok in ["console.txt", "COM10", "CON1.txt", "nulls.md", "sub/lpt0"] {
            assert!(resolve_write_target_on(cwd, ok, true).is_ok(), "{ok}");
        }
        assert!(resolve_write_target_on(cwd, "NUL.txt", false).is_ok());
    }
}
