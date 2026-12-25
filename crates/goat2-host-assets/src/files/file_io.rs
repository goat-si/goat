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
use std::ffi::{OsStr, OsString};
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
use super::policy::{self, AccessPurpose, InternalSubpathKind, ThreadInternalScope};

mod create_dir;
mod preview;
pub use preview::checked_preview;
mod read_file;
mod write_file;
pub use create_dir::{
    CreateDirectoryError, FOLDER_NAME_MAX_BYTES, create_browsed_directory, create_directory,
    valid_folder_name_on,
};
use read_file::{in_git_folder, libc_eloop, libc_enotdir, read_up_to, same_file_state};
pub(crate) use read_file::{is_git_metadata_name, open_asset_file};
pub use read_file::{read, read_anchored, read_budget, read_with_scope, resolve_asset_file};
#[cfg(test)]
pub(crate) use write_file::AFTER_MISSING;
use write_file::names_dos_device;
#[cfg(test)]
use write_file::resolve_write_target_on;
pub use {read_file::read_opened, write_file::encode};
// Keeps the crate path this test type had before the W3-2 split; no caller uses it there today.
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use write_file::MissingHook;
pub use write_file::{
    canonical_known_root, canonical_workspace_cwd, create, inside_known_root, known_workspace,
    relative_display, write,
};

/// v1 `PROJECT_READ_FILE_MAX_BYTES` (WorkspaceFileSystem.ts:70): the most a whole-file read returns.
pub const READ_MAX_BYTES: u64 = limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES as u64;

/// v1 `ProjectFileFailure` (packages/contracts/src/project.ts:482-491), plus `PermissionDenied`
/// for OS `EACCES`/`EPERM` reads so the UI never shows a generic read failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileFailure {
    WorkspacePathOutsideRoot,
    ResolvedPathOutsideRoot,
    SensitivePathBlocked,
    PermissionDenied,
    PathNotFile,
    BinaryFile,
    ChangedOnDisk,
    DeletedOnDisk,
    UnsupportedTextFormat,
    /// New folder: the name is taken (a file, a folder or a link).
    AlreadyExists,
    /// New folder: a segment is not a plain folder name (`create_dir::valid_folder_name_on`).
    InvalidName,
    /// Media asset URL: the file is over the size a media URL serves (`host_media.rs`).
    TooLarge,
    /// Media asset URL: the file is empty, not a media type GOAT serves, or its bytes do not
    /// match its extension (`host_media.rs` `verify_host_media_fd`).
    UnsupportedMedia,
    OperationFailed,
}

impl FileFailure {
    pub fn tag(self) -> &'static str {
        match self {
            Self::WorkspacePathOutsideRoot => "workspace_path_outside_root",
            Self::ResolvedPathOutsideRoot => "resolved_path_outside_root",
            Self::SensitivePathBlocked => "sensitive_path_blocked",
            Self::PermissionDenied => "permission_denied",
            Self::PathNotFile => "path_not_file",
            Self::BinaryFile => "binary_file",
            Self::ChangedOnDisk => "changed_on_disk",
            Self::DeletedOnDisk => "deleted_on_disk",
            Self::UnsupportedTextFormat => "unsupported_text_format",
            Self::AlreadyExists => "already_exists",
            Self::InvalidName => "invalid_name",
            Self::TooLarge => "too_large",
            Self::UnsupportedMedia => "unsupported_media",
            Self::OperationFailed => "operation_failed",
        }
    }

    /// A fixed sentence per failure: no path, no contents.
    fn message(self) -> &'static str {
        match self {
            Self::WorkspacePathOutsideRoot => "The file is outside the workspace.",
            Self::ResolvedPathOutsideRoot => "The file resolves outside the workspace.",
            Self::SensitivePathBlocked => "Access to credential and secret files is restricted.",
            Self::PermissionDenied => "Permission denied reading the file.",
            Self::PathNotFile => "The path is not a file.",
            Self::BinaryFile => "The file is binary and cannot be shown as text.",
            Self::ChangedOnDisk => "The file changed on disk.",
            Self::DeletedOnDisk => "The file was deleted on disk.",
            Self::UnsupportedTextFormat => "The file's text format is not supported.",
            Self::AlreadyExists => "A file or folder with this name already exists.",
            Self::InvalidName => "The folder name is not valid.",
            Self::TooLarge => "The file is too large to show.",
            Self::UnsupportedMedia => {
                "The file is empty, in a format GOAT cannot show, or does not match its extension."
            }
            Self::OperationFailed => "The file operation failed.",
        }
    }

    fn code(self) -> AgentSurfaceErrorCode {
        match self {
            Self::WorkspacePathOutsideRoot
            | Self::ResolvedPathOutsideRoot
            | Self::SensitivePathBlocked
            | Self::PermissionDenied => AgentSurfaceErrorCode::PermissionDenied,
            Self::PathNotFile
            | Self::BinaryFile
            | Self::UnsupportedTextFormat
            | Self::TooLarge
            | Self::UnsupportedMedia => AgentSurfaceErrorCode::FailedPrecondition,
            Self::ChangedOnDisk | Self::AlreadyExists => AgentSurfaceErrorCode::Conflict,
            Self::InvalidName => AgentSurfaceErrorCode::InvalidRequest,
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
            details: matches!(self, Self::BinaryFile | Self::UnsupportedTextFormat)
                .then(|| serde_json::json!({"non_text_reason": self.tag()})),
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
pub(crate) enum InternalPlace {
    Outside,
    DataRoot,
    WorktreesRoot,
    Worktree,
    UserReadableInternal,
    AllowedPrefix,
    DataSecret,
    SystemForbidden,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CandidateHit {
    None,
    Internal,
    Sensitive,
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
pub(super) fn fold_non_unix_path(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', "\\");
    crate::assets::agent_files::strip_verbatim(&s)
        .trim_end_matches('\\')
        .to_lowercase()
}

fn classify_under_internal(rel: &Path, scope: Option<&ThreadInternalScope>) -> InternalPlace {
    let segments = policy::normalized_normal_segments(rel);
    match policy::classify_internal_subpath(&segments, scope) {
        InternalSubpathKind::UserReadable => InternalPlace::UserReadableInternal,
        InternalSubpathKind::AllowedPrefix => InternalPlace::AllowedPrefix,
        InternalSubpathKind::Secret => InternalPlace::DataSecret,
    }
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

    #[cfg(not(unix))]
    fn place(&self, path: &Path) -> InternalPlace {
        self.place_with_scope(path, None)
    }

    pub(crate) fn place_with_scope(
        &self,
        path: &Path,
        scope: Option<&ThreadInternalScope>,
    ) -> InternalPlace {
        if policy::is_forbidden_system_path(path) {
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
            if let Ok(rel) = path.strip_prefix(&d.data) {
                return classify_under_internal(rel, scope);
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
                    } else if let Ok(rel) = path.strip_prefix(ancestor) {
                        classify_under_internal(rel, scope)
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
            if let Some(rest) = folded
                .strip_prefix(&d.data_folded)
                .and_then(|rest| rest.strip_prefix('\\'))
            {
                return classify_under_internal(Path::new(rest), scope);
            }
            InternalPlace::Outside
        }
    }

    /// True if a resolved/canonical path must not be accessed for strictly workspace-confined calls.
    pub(crate) fn is_blocked_resolved(&self, real: &Path) -> bool {
        self.is_blocked_resolved_for(real, AccessPurpose::WorkspaceConfined, None)
    }

    /// True if a resolved/canonical path must not be accessed under `purpose` and `scope`.
    pub(crate) fn is_blocked_resolved_for(
        &self,
        real: &Path,
        purpose: AccessPurpose,
        scope: Option<&ThreadInternalScope>,
    ) -> bool {
        match purpose {
            AccessPurpose::WorkspaceConfined => !matches!(
                self.place_with_scope(real, None),
                InternalPlace::Outside | InternalPlace::Worktree
            ),
            AccessPurpose::WorkspaceDocumentRead
            | AccessPurpose::ExternalDocumentRead
            | AccessPurpose::MediaAsset => !matches!(
                self.place_with_scope(real, scope),
                InternalPlace::Outside
                    | InternalPlace::Worktree
                    | InternalPlace::UserReadableInternal
            ),
        }
    }

    /// True if a direct directory entry (file or folder) must be hidden from listings.
    pub(crate) fn blocks_entry_for(
        &self,
        child: &Path,
        purpose: AccessPurpose,
        scope: Option<&ThreadInternalScope>,
    ) -> bool {
        if policy::is_sensitive_path(child, purpose) {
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
        self.is_blocked_resolved_for(child, purpose, scope)
    }

    /// Component-by-component walk of `candidate` resolving symlinks (including dangling ones via
    /// `read_link`) BEFORE popping `..`, so `symlink/..`, dangling symlinks, case-insensitive
    /// spellings, sensitive credential stores, and missing/unreadable entries inside host
    /// `internal` or `/dev/fd` are refused before `canonicalize` can act as an existence or
    /// permission oracle.
    pub(crate) fn hits_candidate_for(
        &self,
        candidate: &Path,
        allowed_network_root: Option<&Path>,
        purpose: AccessPurpose,
        scope: Option<&ThreadInternalScope>,
    ) -> CandidateHit {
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
                OwnedComponent::ParentDir => match self.place_with_scope(&current, scope) {
                    InternalPlace::SystemForbidden
                    | InternalPlace::DataSecret
                    | InternalPlace::DataRoot
                    | InternalPlace::WorktreesRoot
                    | InternalPlace::AllowedPrefix => return CandidateHit::Internal,
                    InternalPlace::Worktree => {
                        current.pop();
                        if self.place_with_scope(&current, scope) != InternalPlace::Worktree {
                            return CandidateHit::Internal;
                        }
                    }
                    InternalPlace::UserReadableInternal => {
                        current.pop();
                        if self.place_with_scope(&current, scope)
                            != InternalPlace::UserReadableInternal
                        {
                            return CandidateHit::Internal;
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
                    if policy::is_forbidden_system_path(&next) {
                        return CandidateHit::Internal;
                    }
                    if policy::is_sensitive_path(&next, purpose) {
                        return CandidateHit::Sensitive;
                    }
                    match fs::symlink_metadata(&next) {
                        Ok(meta) if meta.file_type().is_symlink() => {
                            symlink_hops += 1;
                            if symlink_hops > MAX_SYMLINK_HOPS {
                                return if touched_internal {
                                    CandidateHit::Internal
                                } else {
                                    CandidateHit::None
                                };
                            }
                            match fs::read_link(&next) {
                                Ok(target) => {
                                    if policy::is_forbidden_system_path(&target) {
                                        return CandidateHit::Internal;
                                    }
                                    if policy::is_sensitive_path(&target, purpose) {
                                        return CandidateHit::Sensitive;
                                    }
                                    if is_network_path(&target)
                                        && !allowed_network_root.is_some_and(|root| {
                                            paths::lexical(&target).starts_with(root)
                                        })
                                    {
                                        return CandidateHit::Internal;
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
                                        || !matches!(
                                            self.place_with_scope(&next, scope),
                                            InternalPlace::Outside
                                        )
                                    {
                                        return CandidateHit::Internal;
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
                    match self.place_with_scope(&current, scope) {
                        InternalPlace::SystemForbidden | InternalPlace::DataSecret => {
                            return CandidateHit::Internal;
                        }
                        InternalPlace::DataRoot
                        | InternalPlace::WorktreesRoot
                        | InternalPlace::Worktree
                        | InternalPlace::UserReadableInternal
                        | InternalPlace::AllowedPrefix => {
                            touched_internal = true;
                        }
                        InternalPlace::Outside => {}
                    }
                }
            }
        }
        if policy::is_sensitive_path(&current, purpose) {
            return CandidateHit::Sensitive;
        }
        if self.is_blocked_resolved_for(&current, purpose, scope) {
            return CandidateHit::Internal;
        }
        CandidateHit::None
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
    scope: Option<&ThreadInternalScope>,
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
    // An absolute or ~/ path reads a host file in place (a report an agent wrote elsewhere), as v1,
    // subject to SensitivePathPolicy and thread-scoped HostStatePolicy.
    // A network/device path still has to sit inside the workspace (Windows signs in to its host).
    if host_path.is_absolute() {
        if requested.chars().any(char::is_control) {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        let ws_root = paths::normalize_root(cwd).ok();
        let ws_real_root = ws_root.as_deref().and_then(|r| fs::canonicalize(r).ok());
        let mut allowed_network_root: Option<PathBuf> = None;
        if is_network_path(&host_path) {
            let root = ws_root.clone().ok_or(FileFailure::OperationFailed)?;
            let normalized = paths::lexical(&host_path);
            if !normalized.starts_with(&root) {
                return Err(FileFailure::WorkspacePathOutsideRoot);
            }
            // Match GOAT 1 WorkspaceFileSystem.ts:302-306: pass lexically resolved path for
            // approved network targets so verbatim UNC paths never carry raw `..` segments.
            host_path = normalized;
            allowed_network_root = Some(root);
        }
        let lex_inside_ws = ws_root
            .as_deref()
            .is_some_and(|root| paths::lexical(&host_path).starts_with(root));
        let pre_purpose = if lex_inside_ws {
            AccessPurpose::WorkspaceDocumentRead
        } else {
            AccessPurpose::ExternalDocumentRead
        };
        // Check sensitive paths, host data folder and /dev/fd BEFORE canonicalize so absent/unreadable
        // entries and symlink/.. or dangling-symlink probes never become existence or permission oracles.
        match guard.hits_candidate_for(
            &host_path,
            allowed_network_root.as_deref(),
            pre_purpose,
            scope,
        ) {
            CandidateHit::Sensitive => return Err(FileFailure::SensitivePathBlocked),
            CandidateHit::Internal => return Err(FileFailure::WorkspacePathOutsideRoot),
            CandidateHit::None => {}
        }
        if paths::has_raw_parent_dir_segment(requested) {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        return match fs::canonicalize(&host_path) {
            Ok(real) => {
                let post_purpose = if ws_real_root.as_deref().is_some_and(|rr| inside(rr, &real)) {
                    AccessPurpose::WorkspaceDocumentRead
                } else {
                    AccessPurpose::ExternalDocumentRead
                };
                if policy::is_sensitive_path(&real, post_purpose) {
                    return Err(FileFailure::SensitivePathBlocked);
                }
                if guard.is_blocked_resolved_for(&real, post_purpose, scope) {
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
    for probe in [root.as_path(), absolute.as_path()] {
        match guard.hits_candidate_for(
            probe,
            allowed_network_root,
            AccessPurpose::WorkspaceDocumentRead,
            scope,
        ) {
            CandidateHit::Sensitive => return Err(FileFailure::SensitivePathBlocked),
            CandidateHit::Internal => return Err(FileFailure::WorkspacePathOutsideRoot),
            CandidateHit::None => {}
        }
    }
    let real_root = fs::canonicalize(&root).or_else(io_failed)?;
    if guard.is_blocked_resolved_for(&real_root, AccessPurpose::WorkspaceDocumentRead, scope) {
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
    // Read/write symlink asymmetry: viewer reads may follow a workspace-relative symlink to a
    // non-secret external host file (strictly checked with ExternalDocumentRead, blocking external
    // `.env`, credentials, host secrets, and unapproved network targets). Writes stay confined.
    let target_purpose = if inside(&real_root, &real_target) {
        AccessPurpose::WorkspaceDocumentRead
    } else {
        if is_network_path(&real_target) {
            return Err(FileFailure::WorkspacePathOutsideRoot);
        }
        AccessPurpose::ExternalDocumentRead
    };
    if policy::is_sensitive_path(&real_target, target_purpose) {
        return Err(FileFailure::SensitivePathBlocked);
    }
    if guard.is_blocked_resolved_for(&real_target, target_purpose, scope) {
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
    // Else a folder reads as access denied; callers check that what they opened is a file.
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(
        &mut options,
        windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS,
    );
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

#[cfg(test)]
mod preview_tests;
