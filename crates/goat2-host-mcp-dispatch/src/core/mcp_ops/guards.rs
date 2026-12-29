//! Shared authorization, memory-scope, fencing, and error-mapping guards for `core/mcp_ops/*`.

use super::*;

pub(super) fn mcp_command_key(caller: &Caller, path: &str, id: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(
        serde_json::to_vec(&(caller.thread_id.as_str(), path, id)).expect("serializable key"),
    );
    format!(
        "mcp-{}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    )
}

/// Closes a newly-opened waiting secret card if the `handoff.create` future is dropped before it
/// settles (v1 `SecretRequestTool.ts:194-199` `closeCard` on exit).
pub(super) struct CloseSecretOnDrop<'a> {
    pub(super) host: &'a Host,
    pub(super) thread_id: &'a ThreadId,
    pub(super) request_id: &'a RequestId,
    pub(super) armed: bool,
}

impl Drop for CloseSecretOnDrop<'_> {
    fn drop(&mut self) {
        if self.armed {
            crate::core::secret_ledger::close_secret_request_if_open(
                self.host,
                self.thread_id,
                self.request_id,
                RequestOutcome::Cancel,
            );
        }
    }
}

pub(super) fn caller_bot_memory_scope(
    host: &Host,
    caller: &Caller,
) -> crate::memory::access::BotMemoryScope {
    let Some(card) = host.store().card(&caller.thread_id) else {
        // Fail closed if a Bot/Worker caller's card cannot be loaded.
        return crate::memory::access::BotMemoryScope {
            bot_id: None,
            exclude_shared_memory: matches!(caller.kind, ThreadKind::Bot | ThreadKind::Worker),
        };
    };
    match crate::core::actor::resolve_owning_bot_status(host, &card) {
        crate::core::actor::OwningBotResolution::Found(bot) => {
            crate::memory::access::BotMemoryScope::for_bot(
                bot.bot_id.as_str(),
                !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
                    .personal_memory,
            )
        }
        crate::core::actor::OwningBotResolution::OrphanedBot => {
            // Fail closed for orphaned/deleted bot threads or workers whose bot lineage no longer
            // resolves to a live BotProfile.
            crate::memory::access::BotMemoryScope {
                bot_id: None,
                exclude_shared_memory: true,
            }
        }
        crate::core::actor::OwningBotResolution::NotABot => {
            crate::memory::access::BotMemoryScope::default()
        }
    }
}

pub(super) fn isolated_memory_denial(host: &Host, caller: &Caller) -> Option<SurfaceResult> {
    (!crate::bot::capabilities::personal_memory_access(host, &caller.thread_id)).then(|| {
        err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "This thread cannot access personal memory.",
        )
    })
}

/// Memory reaches every later chat, on any provider, and does not say where a line came from.
pub(super) fn workspace_memory_denial(host: &Host, caller: &Caller) -> Option<SurfaceResult> {
    host.keeps_workspace_data(&caller.thread_id).then(|| {
        err(
            ErrorCode::PermissionDenied,
            goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            "This chat holds Google Workspace data, so it cannot write to memory that other chats read.",
        )
    })
}

pub(super) fn history_denial(
    host: &Host,
    caller: &Caller,
    target: &ThreadId,
) -> Option<SurfaceError> {
    (outside_client_for_caller(caller).is_none()
        && &caller.thread_id != target
        && !crate::bot::capabilities::effective_thread_capabilities(host, &caller.thread_id)
            .history)
        .then(|| {
            SurfaceError::new(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot read other conversation history.",
                false,
            )
        })
}

pub(super) fn command_surface(reply: crate::api::CommandReply) -> SurfaceResult {
    match reply {
        Ok(value) => SurfaceResult::ok(value),
        Err(error) => SurfaceError {
            code: error.code,
            reason: error.reason,
            message: error.message,
            retryable: error.retryable,
            details: error.details,
        }
        .into(),
    }
}

pub(super) fn authorize_project_creator(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "bots_only",
            "Only bots can create projects",
            false,
        )))
    }
}

pub(super) fn authorize_project_updater(caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if caller.kind == ThreadKind::Bot {
        Ok(())
    } else {
        Err(Box::new(SurfaceError::new(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "Only bots can update projects",
            false,
        )))
    }
}

/// The error inside an ownership refusal (ownership checks only return errors).
pub(super) fn refusal(result: Box<SurfaceResult>) -> SurfaceError {
    match *result {
        SurfaceResult::Error { error } => error,
        _ => unreachable!("ownership checks only return errors"),
    }
}

/// Resolves whether a target `host` argument refers to a remote peer (`Ok(true)`), the local host
/// (`Ok(false)`), or an invalid/unresolvable host (`Err`).
pub(super) fn resolve_remote_target_for_auth(
    host: &Host,
    target_host: Option<&str>,
) -> Result<bool, Box<SurfaceError>> {
    match crate::mcp::remote_dispatch::resolve_target_host(host, target_host) {
        Ok(peer) => Ok(peer.is_some()),
        Err(SurfaceResult::Error { error }) => Err(Box::new(error)),
        Err(_) => Err(Box::new(SurfaceError::new(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "invalid host",
            false,
        ))),
    }
}

pub(super) fn caller_project_id_or_default(host: &Host, caller: &Caller) -> String {
    host.store()
        .card(&caller.thread_id)
        .and_then(|c| c.project_id)
        .map(|p| p.as_str().to_owned())
        .unwrap_or_else(|| "default".to_owned())
}

pub(super) fn require_bot_proposals_enabled(host: &Host) -> Result<(), Box<SurfaceResult>> {
    if host.options().bot_proposals_enabled {
        Ok(())
    } else {
        Err(Box::new(SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "bot proposals are disabled",
            false,
        )))
    }
}

pub(super) fn build_code_run_snapshot(
    cell_id: &str,
    title: Option<String>,
    inner_calls: Vec<goat2_contracts::CodeRunInnerCall>,
    total: u32,
) -> crate::mcp::cell_recover::CodeRunSnapshot {
    let tool_summary =
        goat2_contracts::format_code_run_summary(&inner_calls, Some(total), title.as_deref());
    crate::mcp::cell_recover::CodeRunSnapshot {
        cell_id: cell_id.to_owned(),
        title,
        inner_calls,
        inner_calls_total: total,
        tool_summary,
    }
}

/// The thread an attachment call acts on. Upload preparation, listing and discard always pass
/// `None`, keeping them caller-only. A cross-thread send is authorized by thread.send in its
/// effect, so this step only verifies the calling thread and resolves the requested target.
pub(super) fn attachment_target(
    host: &Host,
    caller: &Caller,
    thread: Option<&ThreadId>,
) -> Result<ThreadId, Box<SurfaceError>> {
    if host.store().card(&caller.thread_id).is_none() {
        return Err(Box::new(SurfaceError::new(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        )));
    }
    Ok(thread.cloned().unwrap_or_else(|| caller.thread_id.clone()))
}

/// Tries a reply inbox watch makes to read a thread log that fails (backing off 2, 4, 8 and 16 s)
/// before it files a `failed` delivery saying the reply could not be followed.
pub(super) const INBOX_WATCH_ATTEMPTS: u32 = 5;

/// Pages prepared at once across the host (html.render; lane E review of 8c583c014a).
pub(crate) fn render_permits() -> &'static std::sync::Arc<tokio::sync::Semaphore> {
    static PERMITS: std::sync::OnceLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::OnceLock::new();
    PERMITS.get_or_init(|| {
        std::sync::Arc::new(tokio::sync::Semaphore::new(
            crate::html_render::RENDERS_AT_ONCE,
        ))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ThreadReadView {
    Default,
    Messages,
    Activity,
    Summary,
}

impl ThreadReadView {
    pub(super) fn as_str(self) -> Option<&'static str> {
        match self {
            Self::Default => None,
            Self::Messages => Some("messages"),
            Self::Activity => Some("activity"),
            Self::Summary => Some("summary"),
        }
    }
}

/// Who a Slack or Discord workspace tool call works for, from the caller's lineage on every call:
/// the owner only when it crosses no external boundary and every Slack sender in it is linked to
/// the owner's account (an outside MCP client's `client:<id>` has no card and never is), plus
/// the caller's bot name for posts.
pub(super) fn workspace_caller(
    host: &Host,
    thread_id: &ThreadId,
) -> goat2_host_channels::slack::tools::SlackCaller {
    let mut notes = goat2_host_channels::slack::tools::SlackLineage::default();
    let walk =
        crate::bot::capabilities::walk_capabilities(host, thread_id, false, Some(&mut notes));
    let mut who = notes.caller(!walk.1);
    who.bot_name = (host.store().card(thread_id))
        .and_then(|card| card.bot_id)
        .filter(|id| id.as_str() != "goat")
        .and_then(|id| host.bot(&id))
        .map(|bot| bot.name);
    who
}
