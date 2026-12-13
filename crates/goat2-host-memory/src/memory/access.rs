//! Server-side memory access ceilings and thread-scope enforcement.
//!
//! Ceilings are derived strictly from authoritative host/thread state (`ThreadKind`,
//! `HostSettings::memory_enabled`, and any host-captured thread ceiling) — never from MCP tool
//! arguments.

use goat2_contracts::{MemoryAccessCeiling, MemoryScope, ThreadId, ThreadKind};

use crate::api::{Caller, ErrorCode, SurfaceError};

/// Authoritative 3-state session memory policy derived from host settings, incognito status,
/// thread kind, and launch ceiling.
///
/// Unifies L1 frozen prompt injection, per-turn recall, MCP tool authorization, and post-run
/// episodic extraction under one explicit state machine:
/// - [`Self::Disabled`]: zero L1 injection, zero per-turn recall, zero MCP access, zero extraction.
/// - [`Self::ReadOnly`]: L1 injection + per-turn recall + MCP read/search allowed; writes and
///   post-run episodic extraction blocked (e.g. `ThreadKind::Worker` or explicit `Read` ceiling).
/// - [`Self::ReadWrite`]: full read/recall + MCP write/forget + post-run episodic extraction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SessionMemoryPolicy {
    Disabled,
    ReadOnly,
    ReadWrite,
}

impl SessionMemoryPolicy {
    /// Resolves the 3-state policy from host `memory_enabled`, `incognito`, [`ThreadKind`], and
    /// [`LaunchMemoryCeiling`].
    pub fn resolve(
        memory_enabled: bool,
        incognito: bool,
        kind: &ThreadKind,
        ceiling: LaunchMemoryCeiling,
    ) -> Self {
        if !memory_enabled || incognito {
            return Self::Disabled;
        }
        Self::from_resolved_ceiling(ceiling.resolve(true, kind))
    }

    /// Resolves the 3-state policy from an already-resolved [`MemoryAccessCeiling`].
    pub fn from_ceiling(
        memory_enabled: bool,
        incognito: bool,
        ceiling: MemoryAccessCeiling,
    ) -> Self {
        if !memory_enabled || incognito {
            return Self::Disabled;
        }
        Self::from_resolved_ceiling(ceiling)
    }

    pub fn from_resolved_ceiling(ceiling: MemoryAccessCeiling) -> Self {
        match ceiling {
            MemoryAccessCeiling::None => Self::Disabled,
            MemoryAccessCeiling::Read => Self::ReadOnly,
            MemoryAccessCeiling::ReadWrite => Self::ReadWrite,
        }
    }

    /// Converts back to the wire/storage [`MemoryAccessCeiling`].
    pub fn to_ceiling(self) -> MemoryAccessCeiling {
        match self {
            Self::Disabled => MemoryAccessCeiling::None,
            Self::ReadOnly => MemoryAccessCeiling::Read,
            Self::ReadWrite => MemoryAccessCeiling::ReadWrite,
        }
    }

    /// True when L1 injection, per-turn recall, and read-only memory queries are permitted.
    pub fn allows_read(self) -> bool {
        matches!(self, Self::ReadOnly | Self::ReadWrite)
    }

    /// True when memory writes (`memory.remember`, `memory.forget`) are permitted.
    pub fn allows_write(self) -> bool {
        matches!(self, Self::ReadWrite)
    }

    /// True when post-run episodic extraction and completed-session dream counting are permitted.
    pub fn allows_extraction(self) -> bool {
        matches!(self, Self::ReadWrite)
    }
}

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

/// Authoritative bot isolation context resolved server-side from the caller's thread lineage
/// (`core::actor::resolve_owning_bot`), never from MCP tool arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BotMemoryScope {
    /// Owning bot ID when the caller is a bot thread or descended from a bot thread
    /// (via `parent`, `launched_by`, or `side_chat_of`).
    pub bot_id: Option<String>,
    /// True when the owning bot enforces strict bidirectional shared-memory isolation.
    pub exclude_shared_memory: bool,
}

impl BotMemoryScope {
    pub fn for_bot(bot_id: impl Into<String>, exclude_shared_memory: bool) -> Self {
        Self {
            bot_id: Some(bot_id.into()),
            exclude_shared_memory,
        }
    }

    pub fn owns_bot_dir(&self, target_bot: &str) -> bool {
        let Some(own) = self
            .bot_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return false;
        };
        !target_bot.is_empty() && target_bot == own
    }
}

fn normalize_memory_rel_path(path: &str) -> Result<String, MemoryAccessError> {
    let replaced = path.trim().replace('\\', "/");
    let mut s = replaced.as_str();
    loop {
        if let Some(rest) = s.strip_prefix("./") {
            s = rest;
        } else if let Some(rest) = s.strip_prefix('/') {
            s = rest;
        } else {
            break;
        }
    }
    if s.split('/').any(|seg| seg == "..") {
        return Err(MemoryAccessError {
            code: ErrorCode::InvalidRequest,
            reason: "memory_path_invalid",
            message: format!("Invalid memory path {path}: path traversal is not allowed."),
        });
    }
    Ok(s.to_owned())
}

/// Enforces that `threads/<id>.md` is only accessible from that exact caller thread.
pub fn authorize_thread_path(
    caller_thread_id: &ThreadId,
    path: &str,
) -> Result<(), MemoryAccessError> {
    let normalized = normalize_memory_rel_path(path)?;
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

/// Enforces strict per-bot and bidirectional `exclude_shared_memory` path isolation:
/// - `threads/<other>.md` is always refused.
/// - `bots/<botId>/*` is refused unless `scope` owns `<botId>` (blocks both cross-bot access and
///   non-bot threads reading/writing private bot memory via MCP).
/// - When `scope.exclude_shared_memory == true`, every path outside `bots/<ownBotId>/*` and
///   `threads/<callerThreadId>.md` is refused.
pub fn authorize_bot_path(
    caller_thread_id: &ThreadId,
    scope: &BotMemoryScope,
    path: &str,
) -> Result<(), MemoryAccessError> {
    authorize_thread_path(caller_thread_id, path)?;
    let normalized = normalize_memory_rel_path(path)?;

    let is_own_thread = normalized == format!("threads/{}.md", caller_thread_id.as_str());
    let bot_owner = if normalized == "bots" {
        Some("")
    } else {
        normalized
            .strip_prefix("bots/")
            .map(|rest| rest.split('/').next().unwrap_or(""))
    };

    if let Some(owner) = bot_owner
        && !scope.owns_bot_dir(owner)
    {
        return Err(MemoryAccessError {
            code: ErrorCode::PermissionDenied,
            reason: "capability_denied",
            message:
                "Bot memory files under bots/<botId>/ may only be accessed by their owning bot."
                    .to_owned(),
        });
    }

    if scope.exclude_shared_memory {
        let is_own_bot = bot_owner.is_some_and(|owner| scope.owns_bot_dir(owner));
        if !is_own_bot && !is_own_thread {
            return Err(MemoryAccessError {
                code: ErrorCode::PermissionDenied,
                reason: "capability_denied",
                message: "Isolated bot (excludeSharedMemory=true) cannot access shared memory outside its own bots/<botId>/ or threads/<threadId>.md scope."
                    .to_owned(),
            });
        }
    }

    Ok(())
}

/// Enforces bidirectional isolation on `memory.remember`: isolated bots cannot write to shared
/// `user` or `project` scopes (only `thread` scope is allowed via `memory.remember`).
pub fn authorize_bot_remember_scope(
    scope: &BotMemoryScope,
    mem_scope: MemoryScope,
) -> Result<(), MemoryAccessError> {
    if scope.exclude_shared_memory && mem_scope != MemoryScope::Thread {
        return Err(MemoryAccessError {
            code: ErrorCode::PermissionDenied,
            reason: "capability_denied",
            message: "Isolated bot (excludeSharedMemory=true) cannot write to shared user or project memory; use scope:\"thread\" or edit bots/<ownBotId>/."
                .to_owned(),
        });
    }
    Ok(())
}

/// Enforces strict thread and bot isolation on `memory.forget`:
/// - Any explicit `path` must satisfy [`authorize_bot_path`].
/// - Isolated bots (`exclude_shared_memory == true`) MUST supply an allowed `path` inside
///   `bots/<ownBotId>/` or `threads/<callerThreadId>.md` and cannot run unscoped shared forgets.
/// - `sourceId` targeting another thread (`thread:<other>`) or another bot (`bot:<other>`) is refused.
pub fn authorize_bot_forget(
    caller_thread_id: &ThreadId,
    scope: &BotMemoryScope,
    path: Option<&str>,
    source_id: Option<&str>,
) -> Result<(), MemoryAccessError> {
    if let Some(p) = path {
        authorize_bot_path(caller_thread_id, scope, p)?;
    } else if scope.exclude_shared_memory {
        return Err(MemoryAccessError {
            code: ErrorCode::PermissionDenied,
            reason: "capability_denied",
            message: "Isolated bot (excludeSharedMemory=true) cannot run unscoped memory.forget across shared memory; specify a path inside bots/<ownBotId>/ or threads/<ownThreadId>.md."
                .to_owned(),
        });
    } else if scope.bot_id.is_some() {
        // Non-isolated bot callers must also specify an explicit target path so they cannot emit
        // unscoped global tombstones that replicate across Pen 2 peers and scrub other bots' files.
        return Err(MemoryAccessError {
            code: ErrorCode::PermissionDenied,
            reason: "capability_denied",
            message: "Bot callers must specify an explicit path for memory.forget (e.g. bots/<ownBotId>/MEMORY.md, projects/<key>.md, or MEMORY.md) to prevent cross-bot tombstone propagation."
                .to_owned(),
        });
    }

    if let Some(src) = source_id {
        let trimmed = src.trim();
        if let Some(target_tid) = trimmed.strip_prefix("thread:")
            && target_tid != caller_thread_id.as_str()
        {
            return Err(MemoryAccessError {
                code: ErrorCode::PermissionDenied,
                reason: "capability_denied",
                message: "Cannot forget memories scoped to another thread's sourceId.".to_owned(),
            });
        }
        if let Some(target_bot) = trimmed.strip_prefix("bot:")
            && !scope.owns_bot_dir(target_bot)
        {
            return Err(MemoryAccessError {
                code: ErrorCode::PermissionDenied,
                reason: "capability_denied",
                message: "Cannot forget memories scoped to another bot's sourceId.".to_owned(),
            });
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_thread_paths_never_reach_another_threads_memory() {
        // Page families (part/history pages) exist for every scoped folder except threads/; a
        // nested threads/ path is refused for other threads here and by the store's classifier.
        let tid = ThreadId::new("thr-1");
        let scope = BotMemoryScope::default();
        for path in [
            "threads/thr-2/part-2.md",
            "threads/thr-2/history.md",
            "threads/thr-2.md/part-2.md",
            "./threads/thr-2/part-2.md",
        ] {
            assert!(authorize_thread_path(&tid, path).is_err(), "{path}");
            assert!(authorize_bot_path(&tid, &scope, path).is_err(), "{path}");
        }
        for path in ["threads/thr-1/part-2.md", "threads/thr-1/history.md"] {
            assert!(goat2_memory::paths::classify_path(path).is_err(), "{path}");
        }
        // Shared pages' members stay reachable like their parent page.
        assert!(authorize_bot_path(&tid, &scope, "projects/goat2/part-2.md").is_ok());
        let isolated = BotMemoryScope::for_bot("bot-alpha", true);
        assert!(authorize_bot_path(&tid, &isolated, "projects/goat2/part-2.md").is_err());
    }

    #[test]
    fn bot_path_isolation_blocks_cross_bot_and_shared_when_excluded() {
        let tid = ThreadId::new("thr-1");
        let user_scope = BotMemoryScope::default();
        assert!(authorize_bot_path(&tid, &user_scope, "MEMORY.md").is_ok());
        assert!(authorize_bot_path(&tid, &user_scope, "projects/goat2.md").is_ok());
        assert!(authorize_bot_path(&tid, &user_scope, "threads/thr-1.md").is_ok());
        assert!(authorize_bot_path(&tid, &user_scope, "threads/thr-2.md").is_err());
        assert!(authorize_bot_path(&tid, &user_scope, "bots/alpha/MEMORY.md").is_err());

        let shared_bot = BotMemoryScope::for_bot("bot-alpha", false);
        assert!(authorize_bot_path(&tid, &shared_bot, "bots/bot-alpha/MEMORY.md").is_ok());
        assert!(authorize_bot_path(&tid, &shared_bot, "MEMORY.md").is_ok());
        assert!(authorize_bot_path(&tid, &shared_bot, "bots/bot-beta/MEMORY.md").is_err());
        assert!(
            authorize_bot_path(&tid, &shared_bot, "bots/bot-alpha/../bot-beta/MEMORY.md").is_err()
        );

        let isolated_bot = BotMemoryScope::for_bot("bot-alpha", true);
        assert!(authorize_bot_path(&tid, &isolated_bot, "bots/bot-alpha/MEMORY.md").is_ok());
        assert!(
            authorize_bot_path(&tid, &isolated_bot, "bots/bot-alpha/routines/nightly.md").is_ok()
        );
        assert!(authorize_bot_path(&tid, &isolated_bot, "threads/thr-1.md").is_ok());
        for forbidden in [
            "USER.md",
            "MEMORY.md",
            "projects/goat2.md",
            "concepts/arch.md",
            "episodic/2026-12-01/dev.md",
            "bots/bot-beta/MEMORY.md",
            "threads/thr-2.md",
        ] {
            let err = authorize_bot_path(&tid, &isolated_bot, forbidden)
                .expect_err(&format!("expected isolated bot denied for {forbidden}"));
            assert_eq!(err.code, ErrorCode::PermissionDenied);
            assert_eq!(err.reason, "capability_denied");
        }
    }

    #[test]
    fn bot_remember_and_forget_enforce_bidirectional_isolation() {
        let tid = ThreadId::new("thr-iso");
        let isolated = BotMemoryScope::for_bot("bot-alpha", true);

        assert!(authorize_bot_remember_scope(&isolated, MemoryScope::User).is_err());
        assert!(authorize_bot_remember_scope(&isolated, MemoryScope::Project).is_err());
        assert!(authorize_bot_remember_scope(&isolated, MemoryScope::Thread).is_ok());

        // Unscoped forget is refused for isolated bots.
        assert!(authorize_bot_forget(&tid, &isolated, None, None).is_err());
        assert!(authorize_bot_forget(&tid, &isolated, Some("MEMORY.md"), None).is_err());
        assert!(
            authorize_bot_forget(&tid, &isolated, Some("bots/bot-beta/MEMORY.md"), None).is_err()
        );
        assert!(
            authorize_bot_forget(&tid, &isolated, Some("bots/bot-alpha/MEMORY.md"), None).is_ok()
        );
        assert!(authorize_bot_forget(&tid, &isolated, Some("threads/thr-iso.md"), None).is_ok());
        assert!(
            authorize_bot_forget(
                &tid,
                &isolated,
                Some("bots/bot-alpha/MEMORY.md"),
                Some("bot:bot-beta")
            )
            .is_err()
        );
    }
}
