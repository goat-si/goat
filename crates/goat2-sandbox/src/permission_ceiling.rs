//! Immutable exec grants, fail-closed `min(sender, target)` permission ceiling intersection,
//! and monotonic per-turn permission ceiling tracking.
//!
//! Security invariants:
//! - Unknown permission modes always fail closed to [`PermissionCeiling::ApprovalRequired`].
//! - [`PermissionCeiling::intersect`] computes `min(sender, target)` strictly.
//! - [`ImmutableExecGrant`] seals all fields privately with no widening mutator.
//! - [`TurnPermissionState`] only allows monotonic narrowing; any attempt to steer/elevate an
//!   already-narrowed turn above its active effective ceiling fails closed with
//!   [`ExecApprovalError::TurnCeilingEscalationDenied`].

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Canonical non-retryable error codes emitted by exec approval & ceiling checks.
pub const ERR_TURN_CEILING_ESCALATION_DENIED: &str = "turn_ceiling_escalation_denied";
pub const ERR_EXEC_APPROVAL_SCRIPT_HASH_MISMATCH: &str = "exec_approval_script_hash_mismatch";
pub const ERR_EXEC_APPROVAL_CWD_MISMATCH: &str = "exec_approval_cwd_mismatch";
pub const ERR_EXEC_APPROVAL_ALREADY_CONSUMED: &str = "exec_approval_already_consumed";
pub const ERR_EXEC_APPROVAL_UNSANDBOXED_RETRY_NEW_ID: &str =
    "exec_approval_unsandboxed_retry_requires_new_id";
pub const ERR_FILESYSTEM_ASK_DENIED: &str = "filesystem_ask_denied";
pub const ERR_EXEC_APPROVAL_WAIT_TIMED_OUT: &str = "exec_approval_wait_timed_out";
pub const ERR_EXEC_REVIEWER_PAYLOAD_INVALID: &str = "exec_reviewer_payload_invalid";

/// Structured fail-closed error returned by exec approval, ceiling, and reviewer checks.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ExecApprovalError {
    #[error(
        "{ERR_TURN_CEILING_ESCALATION_DENIED}: cannot elevate turn ceiling from {active:?} to {requested:?}"
    )]
    TurnCeilingEscalationDenied {
        active: PermissionCeiling,
        requested: PermissionCeiling,
    },
    #[error("invalid exec approval input: {0}")]
    InvalidInput(String),
    #[error(
        "{ERR_EXEC_APPROVAL_SCRIPT_HASH_MISMATCH}: login-shell script SHA-256 mismatch for approval {approval_id:?}"
    )]
    ScriptHashMismatch {
        approval_id: String,
        expected: String,
        actual: String,
    },
    #[error(
        "{ERR_EXEC_APPROVAL_CWD_MISMATCH}: canonical CWD mismatch for approval {approval_id:?} (expected {expected:?}, got {actual:?})"
    )]
    CwdMismatch {
        approval_id: String,
        expected: PathBuf,
        actual: PathBuf,
    },
    #[error("{ERR_EXEC_APPROVAL_ALREADY_CONSUMED}: approval {approval_id:?} was already consumed")]
    ApprovalAlreadyConsumed { approval_id: String },
    #[error(
        "{ERR_EXEC_APPROVAL_UNSANDBOXED_RETRY_NEW_ID}: unsandboxed retry cannot reuse approval {approval_id:?}; a brand-new approval ID is required"
    )]
    UnsandboxedRetryRequiresNewApprovalId { approval_id: String },
    #[error("unknown approval id {approval_id:?}")]
    UnknownApprovalId { approval_id: String },
    #[error("approval registry capacity exceeded (limit {limit})")]
    RegistryFull { limit: usize },
    #[error("{ERR_EXEC_APPROVAL_WAIT_TIMED_OUT}: approval wait exceeded budget ({budget_ms} ms)")]
    ApprovalWaitTimedOut { budget_ms: u64 },
    #[error("{ERR_FILESYSTEM_ASK_DENIED}: {path:?}: {reason}")]
    FilesystemAskDenied { path: PathBuf, reason: String },
    #[error("{ERR_EXEC_REVIEWER_PAYLOAD_INVALID}: {0}")]
    ReviewerPayloadInvalid(String),
}

impl ExecApprovalError {
    /// Stable non-retryable machine error code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::TurnCeilingEscalationDenied { .. } => ERR_TURN_CEILING_ESCALATION_DENIED,
            Self::InvalidInput(_) => "exec_approval_invalid_input",
            Self::ScriptHashMismatch { .. } => ERR_EXEC_APPROVAL_SCRIPT_HASH_MISMATCH,
            Self::CwdMismatch { .. } => ERR_EXEC_APPROVAL_CWD_MISMATCH,
            Self::ApprovalAlreadyConsumed { .. } => ERR_EXEC_APPROVAL_ALREADY_CONSUMED,
            Self::UnsandboxedRetryRequiresNewApprovalId { .. } => {
                ERR_EXEC_APPROVAL_UNSANDBOXED_RETRY_NEW_ID
            }
            Self::UnknownApprovalId { .. } => "exec_approval_unknown_id",
            Self::RegistryFull { .. } => "exec_approval_registry_full",
            Self::ApprovalWaitTimedOut { .. } => ERR_EXEC_APPROVAL_WAIT_TIMED_OUT,
            Self::FilesystemAskDenied { .. } => ERR_FILESYSTEM_ASK_DENIED,
            Self::ReviewerPayloadInvalid(_) => ERR_EXEC_REVIEWER_PAYLOAD_INVALID,
        }
    }
}

/// Ordered permission ceiling for execution admission and cross-thread delegation.
///
/// Any unknown wire/config value fails closed to [`PermissionCeiling::ApprovalRequired`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionCeiling {
    ApprovalRequired,
    AutoAcceptEdits,
    Auto,
    FullAccess,
    #[serde(untagged)]
    Unknown(String),
}

impl PermissionCeiling {
    /// Numeric privilege rank (`0` strictest, `3` widest). Unknown modes return `None`.
    pub const fn known_rank(&self) -> Option<u8> {
        match self {
            Self::ApprovalRequired => Some(0),
            Self::AutoAcceptEdits => Some(1),
            Self::Auto => Some(2),
            Self::FullAccess => Some(3),
            Self::Unknown(_) => None,
        }
    }

    /// Normalize unknown values fail-closed to [`Self::ApprovalRequired`].
    pub fn normalized(&self) -> Self {
        match self {
            Self::ApprovalRequired => Self::ApprovalRequired,
            Self::AutoAcceptEdits => Self::AutoAcceptEdits,
            Self::Auto => Self::Auto,
            Self::FullAccess => Self::FullAccess,
            Self::Unknown(_) => Self::ApprovalRequired,
        }
    }

    /// Parse a wire runtime mode string fail-closed.
    pub fn parse_mode(raw: &str) -> Self {
        match raw.trim() {
            "approval-required" => Self::ApprovalRequired,
            "auto-accept-edits" => Self::AutoAcceptEdits,
            "auto" => Self::Auto,
            "full-access" => Self::FullAccess,
            other => Self::Unknown(other.to_owned()),
        }
    }

    /// Canonical wire string representation.
    pub fn as_str(&self) -> &str {
        match self {
            Self::ApprovalRequired => "approval-required",
            Self::AutoAcceptEdits => "auto-accept-edits",
            Self::Auto => "auto",
            Self::FullAccess => "full-access",
            Self::Unknown(raw) => raw.as_str(),
        }
    }

    /// Compute the fail-closed intersection `min(sender, target)`.
    ///
    /// If either side is [`Self::Unknown`], fails closed to [`Self::ApprovalRequired`].
    pub fn intersect(sender: Self, target: Self) -> Self {
        let (Some(s_rank), Some(t_rank)) = (sender.known_rank(), target.known_rank()) else {
            return Self::ApprovalRequired;
        };
        if s_rank <= t_rank { sender } else { target }
    }

    /// Returns `true` if `candidate` strictly exceeds `self` (or either side is unknown).
    pub fn is_exceeded_by(&self, candidate: &Self) -> bool {
        let (Some(limit), Some(cand)) = (self.known_rank(), candidate.known_rank()) else {
            return true;
        };
        cand > limit
    }
}

/// Sealed, immutable execution grant bound to an intersected ceiling and canonical CWD.
///
/// All fields are private so callers can inspect or enforce the grant, never widen or mutate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImmutableExecGrant {
    grant_id: String,
    ceiling: PermissionCeiling,
    canonical_cwd: PathBuf,
    allow_unsandboxed: bool,
    script_sha256: Option<String>,
}

impl ImmutableExecGrant {
    /// Construct a sealed grant from `min(sender_ceiling, target_ceiling)` and canonicalized `cwd`.
    pub fn new(
        grant_id: impl Into<String>,
        sender_ceiling: PermissionCeiling,
        target_ceiling: PermissionCeiling,
        cwd: &Path,
        allow_unsandboxed: bool,
        script_sha256: Option<String>,
    ) -> Result<Self, ExecApprovalError> {
        let grant_id = grant_id.into().trim().to_owned();
        if grant_id.is_empty() || grant_id.len() > 256 || grant_id.contains('\0') {
            return Err(ExecApprovalError::InvalidInput(
                "grant_id must be a non-empty string <= 256 bytes without NUL".into(),
            ));
        }
        let canonical_cwd = canonicalize_existing_dir(cwd)?;
        let ceiling = PermissionCeiling::intersect(sender_ceiling, target_ceiling);
        if let Some(ref digest) = script_sha256
            && !is_valid_sha256_hex(digest)
        {
            return Err(ExecApprovalError::InvalidInput(
                "script_sha256 must be a 64-character lowercase hexadecimal digest".into(),
            ));
        }
        Ok(Self {
            grant_id,
            ceiling,
            canonical_cwd,
            allow_unsandboxed,
            script_sha256: script_sha256.map(|d| d.to_ascii_lowercase()),
        })
    }

    pub fn grant_id(&self) -> &str {
        &self.grant_id
    }

    pub fn ceiling(&self) -> PermissionCeiling {
        self.ceiling.clone()
    }

    pub fn canonical_cwd(&self) -> &Path {
        &self.canonical_cwd
    }

    pub const fn allows_unsandboxed(&self) -> bool {
        self.allow_unsandboxed
    }

    pub fn script_sha256(&self) -> Option<&str> {
        self.script_sha256.as_deref()
    }
}

/// Monotonic per-turn permission ceiling state preventing mid-turn steer elevation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnPermissionState {
    initial_ceiling: PermissionCeiling,
    effective_ceiling: PermissionCeiling,
    narrowed: bool,
}

impl TurnPermissionState {
    /// Start a new turn with `initial_ceiling` (unknown modes normalize fail-closed).
    pub fn new(initial_ceiling: PermissionCeiling) -> Self {
        let normalized = initial_ceiling.normalized();
        Self {
            initial_ceiling: normalized.clone(),
            effective_ceiling: normalized,
            narrowed: false,
        }
    }

    /// Monotonically narrow the active turn's ceiling (`effective = min(effective, ceiling)`).
    ///
    /// A wider `ceiling` never widens `effective_ceiling`.
    pub fn narrow(&mut self, ceiling: PermissionCeiling) -> PermissionCeiling {
        let intersected = PermissionCeiling::intersect(self.effective_ceiling.clone(), ceiling);
        if self.effective_ceiling.known_rank() != intersected.known_rank() {
            self.effective_ceiling = intersected.clone();
            self.narrowed = true;
        }
        intersected
    }

    pub fn initial_ceiling(&self) -> PermissionCeiling {
        self.initial_ceiling.clone()
    }

    pub fn effective_ceiling(&self) -> PermissionCeiling {
        self.effective_ceiling.clone()
    }

    pub const fn is_narrowed(&self) -> bool {
        self.narrowed
    }

    /// Validate a steer request against the active turn's ceiling.
    ///
    /// Rejects any attempt to elevate above `effective_ceiling` (including steering an
    /// already-narrowed turn back toward `initial_ceiling` or `FullAccess`).
    pub fn validate_steer(&self, requested: PermissionCeiling) -> Result<(), ExecApprovalError> {
        if requested.known_rank().is_none() || self.effective_ceiling.is_exceeded_by(&requested) {
            return Err(ExecApprovalError::TurnCeilingEscalationDenied {
                active: self.effective_ceiling.clone(),
                requested,
            });
        }
        Ok(())
    }
}

/// Canonicalize an existing directory fail-closed.
pub(crate) fn canonicalize_existing_dir(path: &Path) -> Result<PathBuf, ExecApprovalError> {
    if !path.is_absolute() {
        return Err(ExecApprovalError::InvalidInput(format!(
            "working directory {path:?} must be absolute"
        )));
    }
    // Before the path is followed: a share signs in to its server at the first look.
    #[cfg(windows)]
    crate::windows_paths::validate_windows_file_link_target("cwd", &path.to_string_lossy())
        .map_err(|err| ExecApprovalError::InvalidInput(err.to_string()))?;
    let canonical = std::fs::canonicalize(path).map_err(|err| {
        ExecApprovalError::InvalidInput(format!("cannot canonicalize cwd {path:?}: {err}"))
    })?;
    if !canonical.is_dir() {
        return Err(ExecApprovalError::InvalidInput(format!(
            "working directory {canonical:?} is not a directory"
        )));
    }
    Ok(canonical)
}

/// Returns `true` when `raw` is a valid 64-character ASCII hex SHA-256 digest.
pub(crate) fn is_valid_sha256_hex(raw: &str) -> bool {
    raw.len() == 64 && raw.bytes().all(|b| b.is_ascii_hexdigit())
}
