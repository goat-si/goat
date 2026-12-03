//! Moved down from `cua::audit_log` (PART_HOT Wave 1c, the screen<->cua cycle in
//! `docs/lanes/PART_HOT.md` section 2): the app port names this code, so it lives on the screen side
//! and goat2-host's `cua::audit_log` re-exports it.

use serde::{Deserialize, Serialize};

/// Machine-readable reason why the computer-use audit log is degraded or unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditErrorCode {
    AuditOpenFailed,
    AuditRotationFailed,
    AuditPruneFailed,
    AuditWriteFailed,
}

impl AuditErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AuditOpenFailed => "audit_open_failed",
            Self::AuditRotationFailed => "audit_rotation_failed",
            Self::AuditPruneFailed => "audit_prune_failed",
            Self::AuditWriteFailed => "audit_write_failed",
        }
    }
}
