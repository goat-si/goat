//! MCP handlers for `goal.pause`, `goal.resume`, `thread.side_chat.create`,
//! and `thread.pre_compact_fork`.

use goat2_contracts::GoalControlAction;

use super::*;
use crate::api::Command;
use crate::core::queue_ops::command_surface;

pub(super) fn check_caller_ceiling(
    host: &Host,
    caller: &Caller,
    target: &ThreadCard,
) -> Result<(), Box<SurfaceResult>> {
    if target.id == caller.thread_id {
        return Ok(());
    }
    let Some(caller_card) = host.store().card(&caller.thread_id) else {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "runtime_mode_escalation_denied",
            format!(
                "Caller thread '{}' metadata is unavailable to verify runtime mode ceiling.",
                caller.thread_id
            ),
            false,
        )));
    };
    if crate::bot::routing::exceeds(
        &caller_card.engine.runtime_mode,
        &target.engine.runtime_mode,
    ) {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "runtime_mode_escalation_denied",
            format!(
                "Thread '{}' runs in {} mode, above caller '{}' ({} mode).",
                target.id,
                target.engine.runtime_mode.as_str(),
                caller.thread_id,
                caller_card.engine.runtime_mode.as_str()
            ),
            false,
        )));
    }
    Ok(())
}

pub(super) async fn handle_goal_control_mcp(
    host: &Host,
    caller: &Caller,
    path: &'static str,
    action: GoalControlAction,
    thread_id: Option<ThreadId>,
) -> SurfaceResult {
    let card = match resolve_thread_target(host, caller, thread_id.as_ref()) {
        Ok(card) => card,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = check_caller_ceiling(host, caller, &card) {
        return *res;
    }
    if let Err(res) = enforce_extra_write_approval(host, caller, path).await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(err) => return *err,
    };
    match host.goal_control(&card.id, action).await {
        Ok(outcome) => SurfaceResult::ok(outcome),
        Err(refusal) => {
            let mut err = crate::api::command_error(refusal.code, refusal.message);
            err.details = refusal.details;
            SurfaceError {
                code: err.code,
                reason: err.reason,
                message: err.message,
                retryable: err.retryable,
                details: err.details,
            }
            .into()
        }
    }
}

pub(super) async fn handle_goal_pause(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    match serde_json::from_value::<GoalPauseArgs>(args) {
        Ok(args) => {
            handle_goal_control_mcp(
                host,
                caller,
                "goal.pause",
                GoalControlAction::Pause,
                args.thread_id,
            )
            .await
        }
        Err(err) => invalid_params(err.to_string()),
    }
}

pub(super) async fn handle_goal_resume(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    match serde_json::from_value::<GoalResumeArgs>(args) {
        Ok(args) => {
            handle_goal_control_mcp(
                host,
                caller,
                "goal.resume",
                GoalControlAction::Resume,
                args.thread_id,
            )
            .await
        }
        Err(err) => invalid_params(err.to_string()),
    }
}

pub(super) async fn handle_thread_side_chat_create(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: ThreadSideChatCreateArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(card) => card,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = check_caller_ceiling(host, caller, &card) {
        return *res;
    }
    if let Err(res) = enforce_extra_write_approval(host, caller, "thread.side_chat.create").await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(err) => return *err,
    };
    let key = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "thread.side_chat.create", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_sidechat"));
    let create = Command::CreateSideChat {
        machine: None,
        req_id: crate::util::new_id("mcp"),
        client_request_id: key.clone(),
        thread_id: card.id,
        title: args.title,
        prompt: args.prompt,
        model_selection: None,
        context_records: None,
    };
    let created = WsHost::command(host, create).await;
    // The log keeps the prompt as the person's own words. For what only the owner may do it counts when the run that
    // wrote it is the owner's.
    if let Ok(created) = &created
        && let Some(side_chat) = &created.side_chat
        && crate::cua::desk::is_inside_run(host, &caller.thread_id, &caller.run_id).await
    {
        let words = format!("{key}:initial");
        let screen = host.screen_state();
        screen.note_owner_words(&side_chat.thread_id, words, true);
    }
    command_surface(created)
}

pub(super) async fn handle_thread_pre_compact_fork(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: ThreadPreCompactForkArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let card = match resolve_thread_target(host, caller, args.thread_id.as_ref()) {
        Ok(card) => card,
        Err(err) => return (*err).into(),
    };
    if let Err(res) = check_caller_ceiling(host, caller, &card) {
        return *res;
    }
    if let Err(res) = enforce_extra_write_approval(host, caller, "thread.pre_compact_fork").await {
        return res;
    }
    let _fenced = match fence_for_target_actor(host, caller, &card.id).await {
        Ok(guard) => guard,
        Err(err) => return *err,
    };
    let key = args
        .client_request_id
        .as_deref()
        .map(|k| mcp_command_key(caller, "thread.pre_compact_fork", k))
        .unwrap_or_else(|| crate::util::new_id("mcp_precompact"));
    command_surface(
        WsHost::command(
            host,
            Command::PreCompactFork {
                machine: None,
                req_id: crate::util::new_id("mcp"),
                client_request_id: key,
                thread_id: card.id,
                title: args.title,
                force: args.force,
            },
        )
        .await,
    )
}
