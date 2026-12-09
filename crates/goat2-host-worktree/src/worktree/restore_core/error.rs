//! Why a restore was refused or failed, and the path checks it runs before touching anything.

use super::*;

/// Why `RestoreThreadWorkspace` was refused or failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreError {
    pub kind: RestoreErrorKind,
    pub message: String,
    /// True only for refusals returned before any disk/git mutation happened.
    pub passing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreErrorKind {
    ThreadNotFound,
    ProjectUnavailable,
    NotAWorktreeThread,
    RestartRequired,
    Busy,
    SnapshotConflict,
    GitFailed,
    SetupFailed,
    VerifyFailed,
    Unavailable,
}

impl RestoreError {
    pub fn passing(kind: RestoreErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            passing: true,
        }
    }

    pub fn failed(kind: RestoreErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            passing: false,
        }
    }

    pub fn wire_reason(&self) -> &'static str {
        match self.kind {
            RestoreErrorKind::ThreadNotFound => "thread_not_found",
            RestoreErrorKind::ProjectUnavailable => {
                ThreadWorkspaceRestoreFailure::ProjectUnavailable.as_str()
            }
            RestoreErrorKind::NotAWorktreeThread => {
                ThreadWorkspaceRestoreFailure::NotAWorktreeThread.as_str()
            }
            RestoreErrorKind::RestartRequired => "restart_required",
            RestoreErrorKind::Busy => ThreadWorkspaceRestoreFailure::Busy.as_str(),
            RestoreErrorKind::SnapshotConflict => {
                ThreadWorkspaceRestoreFailure::SnapshotConflict.as_str()
            }
            RestoreErrorKind::GitFailed => ThreadWorkspaceRestoreFailure::GitFailed.as_str(),
            RestoreErrorKind::SetupFailed => ThreadWorkspaceRestoreFailure::SetupFailed.as_str(),
            RestoreErrorKind::VerifyFailed => ThreadWorkspaceRestoreFailure::VerifyFailed.as_str(),
            RestoreErrorKind::Unavailable => "not_available",
        }
    }
}

pub fn is_valid_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_valid_abs_path(raw: &str) -> bool {
    !raw.is_empty() && !raw.contains('\0') && Path::new(raw).is_absolute()
}

pub fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

pub fn is_recreatable_worktree_path(raw: &str, roots: &[PathBuf]) -> bool {
    if !is_valid_abs_path(raw) {
        return false;
    }
    let path = Path::new(raw);
    !is_symlink(path) && is_managed_worktree_path(path, roots)
}
