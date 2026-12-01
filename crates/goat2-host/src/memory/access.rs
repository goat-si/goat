//! Server-side memory access ceilings and thread-scope enforcement.
//!
//! Ceilings are derived strictly from authoritative host/thread state (`ThreadKind`,
//! `HostSettings::memory_enabled`, and any host-captured thread ceiling) — never from MCP tool
//! arguments.

use goat2_contracts::{MemoryAccessCeiling, ThreadId, ThreadKind};

use crate::api::{Caller, ErrorCode, SurfaceError};

/// Authoritative launch-time ceiling captured by the host for a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchMemoryCeiling {
    /// Inherit the default ceiling for the thread's [`ThreadKind`].
    KindDefault,
    /// Explicit server-captured ceiling (can only narrow, never widen past kind default).
    Explicit(MemoryAccessCeiling),
}

impl LaunchMemoryCeiling {
    /// Resolve the effective [`MemoryAccessCeiling`] given `memory_enabled` and [`ThreadKind`].
    pub fn resolve(self, memory_enabled: bool, kind: &ThreadKind) -> MemoryAccessCeiling {
        if !memory_enabled {
            return MemoryAccessCeiling::None;
        }
        let kind_default = default_ceiling_for_kind(kind);
        match self {
            Self::KindDefault => kind_default,
            Self::Explicit(explicit) => min_ceiling(kind_default, explicit),
        }
    }
}

/// Default memory access ceiling by [`ThreadKind`]:
/// - `User` and `Bot` threads default to `ReadWrite`.
/// - `Worker` (child/subagent) threads default to `Read`.
/// - Unknown future thread kinds fail closed (`None`).
pub fn default_ceiling_for_kind(kind: &ThreadKind) -> MemoryAccessCeiling {
    match kind {
        ThreadKind::User | ThreadKind::Bot => MemoryAccessCeiling::ReadWrite,
        ThreadKind::Worker => MemoryAccessCeiling::Read,
        ThreadKind::Unknown(_) => MemoryAccessCeiling::None,
    }
}

fn rank(c: MemoryAccessCeiling) -> u8 {
    match c {
        MemoryAccessCeiling::None => 0,
        MemoryAccessCeiling::Read => 1,
        MemoryAccessCeiling::ReadWrite => 2,
    }
}

fn min_ceiling(a: MemoryAccessCeiling, b: MemoryAccessCeiling) -> MemoryAccessCeiling {
    if rank(a) <= rank(b) { a } else { b }
}

/// Operation class checked against the caller's resolved memory ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryOperation {
    Read,
    Write,
    Forget,
    Source,
    Status,
}

impl MemoryOperation {
    pub fn required_ceiling(self) -> MemoryAccessCeiling {
        match self {
            Self::Read | Self::Source | Self::Status => MemoryAccessCeiling::Read,
            Self::Write | Self::Forget => MemoryAccessCeiling::ReadWrite,
        }
    }
}

/// Structured refusal from [`authorize_caller`] or [`authorize_thread_path`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryAccessError {
    pub code: ErrorCode,
    pub reason: &'static str,
    pub message: String,
}

impl From<MemoryAccessError> for SurfaceError {
    fn from(err: MemoryAccessError) -> Self {
        SurfaceError {
            code: err.code,
            reason: err.reason.to_owned(),
            message: err.message,
            retryable: false,
            details: None,
        }
    }
}

/// Authorizes an MCP `Caller` for `op` under `memory_enabled` and `ceiling`.
pub fn authorize_caller(
    caller: &Caller,
    memory_enabled: bool,
    ceiling: LaunchMemoryCeiling,
    op: MemoryOperation,
) -> Result<MemoryAccessCeiling, MemoryAccessError> {
    if !memory_enabled {
        return Err(MemoryAccessError {
            code: ErrorCode::FailedPrecondition,
            reason: "memory_disabled",
            message: "GOAT memory is disabled in host settings.".to_owned(),
        });
    }
    let effective = ceiling.resolve(true, &caller.kind);
    let required = op.required_ceiling();
    if rank(effective) < rank(required) {
        return Err(MemoryAccessError {
            code: ErrorCode::PermissionDenied,
            reason: "capability_denied",
            message: format!(
                "Caller thread {:?} has {:?} memory ceiling; operation requires {:?}.",
                caller.kind, effective, required
            ),
        });
    }
    Ok(effective)
}

/// Enforces that `threads/<id>.md` is only accessible from that exact caller thread.
pub fn authorize_thread_path(
    caller_thread_id: &ThreadId,
    path: &str,
) -> Result<(), MemoryAccessError> {
    let normalized = path.trim().replace('\\', "/");
    let Some(rest) = normalized.strip_prefix("threads/") else {
        return Ok(());
    };
    let target_thread = rest.strip_suffix(".md").unwrap_or(rest);
    if target_thread != caller_thread_id.as_str() {
        return Err(MemoryAccessError {
            code: ErrorCode::PermissionDenied,
            reason: "capability_denied",
            message: "Thread-scoped memory files may only be accessed by their own thread."
                .to_owned(),
        });
    }
    Ok(())
}

/// Enforces that a `threadId` filter in `memory.search` only names the caller's own thread.
pub fn authorize_thread_filter(
    caller_thread_id: &ThreadId,
    filter_thread_id: Option<&str>,
) -> Result<(), MemoryAccessError> {
    if let Some(target) = filter_thread_id
        && target != caller_thread_id.as_str()
    {
        return Err(MemoryAccessError {
            code: ErrorCode::PermissionDenied,
            reason: "capability_denied",
            message: "Cannot search another thread's private thread-scoped memory.".to_owned(),
        });
    }
    Ok(())
}
