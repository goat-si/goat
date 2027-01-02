//! Outside-client policy (threadless MCP callers), reply-wait guards and client-token redaction;
//! moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;
use goat2_host_ports::external_jobs::origin::{ACTIVE_CALLER_HEADERS, active_caller_headers};

pub(crate) const OUTSIDE_CLIENT_THREAD_REQUIRED_REASON: &str =
    "Needs an agent running inside a GOAT thread.";

/// The longest a reply-mode `thread.wait` waits in the host (the host's `max_wait`).
const REPLY_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(60);

/// The MCP edge's outer guard on `thread.wait`. The host bounds every wait itself; a reply-mode
/// wait promises `still_running` with its cursor at its timeout, so its guard leaves room past
/// the wait: the caller's run slot resume (local), or the Pen handshake (up to 30 s) and GOAT 1's
/// 60 s answer margin (remote, HostThreadsMcpService.ts:760 @916b5ccc1b2). Only plain local waits keep 60 s.
#[cfg(test)]
pub(super) fn thread_wait_guard(a: &api::ThreadWaitArgs) -> std::time::Duration {
    thread_wait_guard_for(a, a.host.is_some())
}

pub(super) fn thread_wait_guard_for(a: &api::ThreadWaitArgs, remote: bool) -> std::time::Duration {
    if !remote && !a.reply_mode() {
        return std::time::Duration::from_secs(60);
    }
    let wait = a.timeout_ms.map_or(REPLY_WAIT_MAX, |ms| {
        std::time::Duration::from_millis(ms).min(REPLY_WAIT_MAX)
    });
    let margin = if remote { 95 } else { 15 };
    wait + std::time::Duration::from_secs(margin)
}

fn outside_client_thread_required(path: &str) -> api::SurfaceError {
    api::SurfaceError::new(
        ErrorCode::Unauthenticated,
        "thread_credential_required",
        format!(
            "{path} acts as the calling GOAT thread, so it needs an agent running inside GOAT. This MCP client signed in from outside a thread."
        ),
        false,
    )
}

fn outside_client_capability_denied(message: impl Into<String>) -> api::SurfaceError {
    api::SurfaceError::new(
        ErrorCode::PermissionDenied,
        "capability_denied",
        message,
        false,
    )
}

/// Centralized access-control policy for external MCP client bearer tokens (matching GOAT v1
/// `McpToolAccess.ts:97-642` and `toolAvailability.ts:69-117`), enforced by both `Service::call`
/// and `describe.rs` availability reporting.
// discipline-allow: suppression-reason moved unchanged from mcp/mod.rs
#[allow(clippy::result_large_err)]
pub(crate) fn check_outside_client_policy(
    client: &crate::auth::ClientTokenGrant,
    path: &str,
    entry: &Value,
    args: Option<&Value>,
) -> Result<(), api::SurfaceError> {
    use crate::auth::{
        ClientTokenMode, SCOPE_DIAGNOSTICS_READ, SCOPE_ENVIRONMENT_MAINTAIN, SCOPE_FILESYSTEM_READ,
        SCOPE_FILESYSTEM_WRITE, SCOPE_MEMORY_READ, SCOPE_MEMORY_WRITE, SCOPE_ORCHESTRATION_OPERATE,
        SCOPE_ORCHESTRATION_READ, SCOPE_PROVIDERS_MANAGE, SCOPE_SETTINGS_WRITE,
        SCOPE_SOURCE_CONTROL_WRITE, SCOPE_TERMINAL_OPERATE,
    };

    // 1. Strictly thread-only tools ALWAYS return `thread_credential_required` (checked before
    // read-only caps, matching v1 `toolAvailability.ts:94-108`).
    if matches!(
        path,
        "origin.report"
            | "attachment.deliver"
            | "thread.report_result"
            | "mailbox.send"
            | "task.create"
            | "task.read"
            | "task.cancel"
            | "thread.start"
            | "thread.stop"
            | "thread.unwatch"
            | "thread.fork"
            | "thread.merge_back"
            | "thread.delete"
            | "thread.delete_finished"
            | "thread.diff"
            | "thread.send_attachments"
            | "terminal.list"
            | "terminal.read"
            | "user.send"
            | "request.ask"
            | "handoff.create"
            | "handoff.withdraw"
            | "secret.fetch"
            | "secret.set"
            | "secret.create"
            | "secret.rotate"
            | "secret.delete"
            | "secret.locate_peer_vault"
            | "decision.request"
            | "decision.list"
            | "decision.read"
            | "decision.answer"
            | "decision.escalate"
            | "pending_request.list"
            | "pending_request.read"
            | "pending_request.respond"
            | "computer_use.request"
            | "computer_use.update"
            | "browser.export_state"
            | "browser.import_state"
            | "screen.run"
            | "code.run"
            | "html.preview"
            | "html.list"
            | "html.render"
            | "bot.notes_read"
            | "bot.wait_until"
            | "bot.list_waits"
            | "bot.cancel_wait"
            | "bot.notes_change"
            | "bot.proactive_update"
            | "bot.propose"
            | "bot.proposals"
            | "review_findings.record"
            | "review_findings.export"
            | "pull_request.watch"
            | "pull_request.unwatch"
            | "pull_request.link"
            | "pull_request.action"
            | "pull_request.create"
            | "worktree.handoff"
            | "worktree.restore"
            | "worktree.status"
            | "queue.promote_to_steer"
            | "queue.edit"
            | "queue.cancel"
            | "queue.reorder"
            | "queue.resume"
            | "queue.hold"
            | "goal.pause"
            | "goal.resume"
            | "thread.side_chat.create"
            | "thread.pre_compact_fork"
            | "queued_run.start"
            | "operation.read"
            | "operation.wait"
            | "operation.cancel"
            | "attachment.prepare_upload"
            | "attachment.pending_list"
            | "attachment.discard"
            | "ssh.thread_launch"
            | "ssh.host_prepare"
            | "pen.phone_pairings"
            | "pen.pair_machine"
            | "pen.unpair_machine"
            | "pen.create_phone_invite"
            | "pen.answer_phone_pairing"
            | "pen.cancel_phone_invite"
            | "ssh.host_add"
            | "ssh.host_forget"
            | "thread_group.create"
            | "thread_group.list"
            | "thread_group.read"
            | "thread_group.update"
            | "thread_group.delete"
            | "thread_group.spawn"
            | "thread.force_stop"
    ) {
        return Err(outside_client_thread_required(path));
    }

    // 2. Meta tools are always callable by any authenticated outside client.
    if matches!(path, "surface.describe" | "surface.call") {
        return Ok(());
    }

    // An outside client waits only for a reply (lane goat2_mcp_reply_delivery S1): a plain wait on
    // a child registers as the waiter of its run, and that run's result belongs to the thread that
    // owns it (GOAT 1 keeps thread.wait thread-only, toolAvailability.ts:94-95 @916b5ccc1b2).
    if path == "thread.wait"
        && args.is_some_and(|a| {
            !["afterSeq", "inputId", "returnReply"]
                .iter()
                .any(|k| a.get(*k).is_some_and(|v| !v.is_null()))
        })
    {
        return Err(api::SurfaceError::new(
            ErrorCode::Unauthenticated,
            "thread_credential_required",
            "thread.wait from outside a GOAT thread waits only for a reply: pass afterSeq (goat_thread_send's baselineSeq), inputId or returnReply.",
            false,
        ));
    }

    // Searching the forge reaches every pull request the host's forge credential can see, not only
    // GOAT's own links, so it stays with agent threads on this host (lane L5).
    if path == "pull_request.list"
        && args.is_some_and(|a| a.get("scope").and_then(Value::as_str) == Some("search"))
    {
        return Err(api::SurfaceError::new(
            ErrorCode::Unauthenticated,
            "thread_credential_required",
            "pull_request.list with scope \"search\" searches the forge with this host's credential, so it needs an agent running inside GOAT. Outside clients can list linked pull requests (scope \"linked\").",
            false,
        ));
    }

    // 3. SSH-reaching calls are always refused for read-only clients (v1 `McpToolAccess.ts:121-123`).
    if path.starts_with("ssh.") && client.is_read_only() {
        return Err(outside_client_capability_denied(
            "This call reaches other machines with this machine's SSH keys, and this MCP client was approved for read-only access.",
        ));
    }

    // 4. Approval-gated / control-plane / settings / project / workspace / terminal / worktree
    // write paths: enforce read-only cap, then FullAccess + scope cap, then refuse cleanly as
    // thread-bound since GOAT 2 approval cards require a live calling thread.
    if let Some(required_scope) = match path {
        "environment.settings_update"
        | "project.create"
        | "project.update"
        | "project.delete"
        | "project.clone"
        | "appearance.theme_set"
        | "bot.create"
        | "bot.update"
        | "skill.set_enabled" => Some(SCOPE_SETTINGS_WRITE),
        "provider.set_enabled"
        | "provider.update"
        | "provider.set_default"
        | "provider.use"
        | "provider.check"
        | "provider.add"
        | "provider.remove"
        | "provider.install"
        | "provider.login"
        | "provider.auth_respond"
        | "provider.logout" => Some(SCOPE_PROVIDERS_MANAGE),
        "machine.connect"
        | "machine.trust"
        | "machine.forget"
        | "machine.cordon"
        | "machine.uncordon"
        | "machine.drain"
        | "machine.complete_drain"
        | "machine.hide"
        | "machine.unhide"
        | "machine.decommission"
        | "machine.color_set"
        | "schedule.create"
        | "schedule.update"
        | "schedule.delete"
        | "schedule.run"
        // It can call this host's text-generation model (B-06): never a read scope.
        | "schedule.test_filter" => Some(SCOPE_ENVIRONMENT_MAINTAIN),
        "workspace.write" => Some(SCOPE_FILESYSTEM_WRITE),
        "terminal.open" | "terminal.write" | "terminal.clear" | "terminal.restart"
        | "terminal.close" => Some(SCOPE_TERMINAL_OPERATE),
        "worktree.remove" | "worktree.cleanup" => Some(SCOPE_SOURCE_CONTROL_WRITE),
        _ => None,
    } {
        if client.is_read_only() {
            return Err(outside_client_capability_denied(
                "This tool changes the environment, and this MCP client was approved for read-only access.",
            ));
        }
        if client.mode != ClientTokenMode::FullAccess || !client.has_scope(required_scope) {
            return Err(outside_client_capability_denied(
                "Changing projects or environment settings needs a live full-access/default calling thread or a full-access client.",
            ));
        }
        return Err(outside_client_thread_required(path));
    }

    // 5. Explicitly allowed outside-client tools: enforce read-only cap and scope requirements.
    let required_scope = match path {
        "thread.send" | "thread.launch" | "thread.interrupt" | "thread.organize"
        | "thread.set_model" | "thread.resend" | "mailbox.register" | "mailbox.close"
        | "job.create" | "job.stop_running" => SCOPE_ORCHESTRATION_OPERATE,
        "thread.list"
        | "thread.read"
        | "thread.status"
        | "thread.wait"
        | "thread.replies_inbox"
        | "job.list"
        | "job.read"
        | "mailbox.read"
        | "mailbox.wait"
        | "thread.search"
        | "thread.turn_diff"
        | "project.list"
        | "project.read"
        | "provider.list"
        | "provider.diagnose"
        | "provider.addable_list"
        | "host.status"
        | "machine.status"
        | "machine.placement"
        | "environment.read"
        | "environment.settings_read"
        | "environment.settings_schema"
        | "environment.usage"
        | "docs.search"
        | "docs.read"
        | "appearance.theme_read"
        | "bot.list"
        | "bot.read"
        | "mcp_server.list"
        | "mcp_server.status"
        | "mcp.events"
        | "skill.list"
        | "secret.list"
        | "channel.list"
        | "channel.status"
        | "scheduler.status"
        | "schedule.list"
        | "schedule.delivery_list"
        | "ssh.host_list"
        | "ssh.host_status"
        | "worktree.list"
        | "worktree.inventory"
        | "pull_request.list"
        | "pull_request.read"
        | "pull_request.checks"
        | "pull_request.activity"
        | "queue.list"
        | "queue.read" => SCOPE_ORCHESTRATION_READ,
        "host.diagnostics" | "storage.usage" => SCOPE_DIAGNOSTICS_READ,
        "memory.search" | "memory.read" | "memory.source" | "memory.status" => SCOPE_MEMORY_READ,
        "memory.edit" | "memory.remember" | "memory.forget" => SCOPE_MEMORY_WRITE,
        "workspace.list" | "workspace.read" | "workspace.search" | "repo.map" => {
            SCOPE_FILESYSTEM_READ
        }
        // The hub shows and runs only apps whose externalAcp a person turned on.
        goat2_host_ports::mcp::goat_apps::DISCOVER => SCOPE_ORCHESTRATION_READ,
        goat2_host_ports::mcp::goat_apps::APP_TOOL => SCOPE_ORCHESTRATION_OPERATE,
        // Fail closed for any unknown or future tool not explicitly opened to outside clients.
        _ => return Err(outside_client_thread_required(path)),
    };

    if client.is_read_only() && entry["effect"].as_str() != Some("read") {
        return Err(outside_client_capability_denied(
            "This tool changes the environment, and this MCP client was approved for read-only access.",
        ));
    }

    if path == "thread.organize"
        && args.is_some_and(|a| a["action"] == "reparent")
        && !client.has_scope(SCOPE_ORCHESTRATION_READ)
    {
        return Err(outside_client_capability_denied(
            "Choosing a display parent requires permission to read the destination thread.",
        ));
    }

    if path == "provider.update" && args.is_some_and(|args| args["shareActiveThreadMcp"] == true) {
        return Err(outside_client_capability_denied(
            "An outside MCP client cannot let itself act as a GOAT thread. A person turns this on in Settings > Providers > Aside.",
        ));
    }

    if !client.has_scope(required_scope) {
        return Err(outside_client_capability_denied(format!(
            "This MCP client token does not have the required '{required_scope}' scope for {path}."
        )));
    }

    Ok(())
}

/// Captures the `ACTIVE_OUTSIDE_CLIENT`, `ACTIVE_ASIDE_TOKEN`, `ACTIVE_REMOTE_MCP` and `ACTIVE_CALLER_HEADERS` task-locals from the
/// current task and binds them around a future before it crosses a `tokio::spawn` boundary.
pub(super) fn scope_spawned_caller_context<F: std::future::Future>(
    fut: F,
) -> impl std::future::Future<Output = F::Output> {
    let outside_client = crate::auth::active_outside_client();
    let remote_mcp = crate::auth::active_remote_mcp();
    let headers = active_caller_headers();
    let fut = crate::auth::ACTIVE_ASIDE_TOKEN.scope(crate::auth::active_aside_token(), fut);
    crate::auth::ACTIVE_REMOTE_MCP.scope(
        remote_mcp,
        crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(outside_client, ACTIVE_CALLER_HEADERS.scope(headers, fut)),
    )
}

pub(super) fn redact_surface_result_client_tokens(result: &mut SurfaceResult) {
    match result {
        SurfaceResult::Ok { value, meta, .. } => {
            crate::auth::redact_client_tokens_value(value);
            if let Some(meta) = meta {
                crate::auth::redact_client_tokens_value(meta);
            }
        }
        SurfaceResult::Error { error } => {
            error.message = crate::auth::redact_client_tokens(&error.message);
            if let Some(details) = &mut error.details {
                crate::auth::redact_client_tokens_value(details);
            }
        }
        SurfaceResult::NeedsHuman { handoff, next, .. } => {
            handoff.title = crate::auth::redact_client_tokens(&handoff.title);
            if let Some(next) = next
                && let Some(args) = &mut next.args
            {
                crate::auth::redact_client_tokens_value(args);
            }
        }
    }
}
