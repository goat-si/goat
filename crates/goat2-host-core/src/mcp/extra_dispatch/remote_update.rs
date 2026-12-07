//! The remote_update.* tools.
//!
//! Split out of `extra_dispatch.rs` (PART_HOT W3 slice 5); items keep their `extra_dispatch::` paths.

use super::*;

// ------------------------------------------------------------------ Remote Update

pub(super) fn mcp_remote_update_caller(
    host: &Host,
    caller: &Caller,
) -> crate::remote_update::RemoteUpdateCaller {
    let card = host.store().card(&caller.thread_id);
    let has_parent = card.as_ref().is_some_and(|c| c.parent.is_some());
    let is_user_thread = caller.kind == goat2_contracts::ThreadKind::User
        && card
            .as_ref()
            .is_some_and(|c| c.kind == goat2_contracts::ThreadKind::User);
    let is_child_or_worker = has_parent
        || caller.kind == goat2_contracts::ThreadKind::Worker
        || card
            .as_ref()
            .is_some_and(|c| c.kind == goat2_contracts::ThreadKind::Worker);
    let is_owner_root = is_user_thread && !is_child_or_worker;
    crate::remote_update::RemoteUpdateCaller::mcp_caller(
        caller.thread_id.to_string(),
        is_owner_root,
        is_child_or_worker,
    )
}

pub(super) fn remote_update_response_to_surface(
    resp: crate::remote_update_dispatch::RemoteUpdateResponse,
) -> SurfaceResult {
    if resp.ok {
        SurfaceResult::ok(resp.data.unwrap_or(Value::Null))
    } else if let Some(err) = resp.error {
        SurfaceResult::err(err.code, err.reason, err.message, false)
    } else {
        SurfaceResult::err(
            ErrorCode::Internal,
            "remote_update_failed",
            "Remote update operation failed.",
            false,
        )
    }
}

pub(super) async fn handle_remote_update_status(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: RemoteUpdateStatusArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let ru_caller = mcp_remote_update_caller(host, caller);
    let resp = crate::remote_update_dispatch::execute_remote_update_request(
        &host.remote_update(),
        host.remote_update_executor(),
        &ru_caller,
        crate::remote_update_dispatch::RemoteUpdateRequest {
            req_id: None,
            action: crate::remote_update_dispatch::RemoteUpdateDispatchAction::Status {
                target: args.target,
            },
        },
    )
    .await;
    remote_update_response_to_surface(resp)
}

pub(super) async fn handle_remote_update_pre_stage(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: RemoteUpdatePreStageArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.client_request_id.trim().is_empty() {
        return invalid_params("clientRequestId is required.");
    }
    let ru_caller = mcp_remote_update_caller(host, caller);
    if let Err(err) = crate::remote_update::authorize_remote_update(
        &ru_caller,
        crate::remote_update::RemoteUpdateAction::PreStage,
    ) {
        return remote_update_response_to_surface(
            crate::remote_update_dispatch::RemoteUpdateResponse::from_error(None, err),
        );
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Remote update pre-stage") {
        return err_res;
    }
    let resp = crate::remote_update_dispatch::execute_remote_update_request(
        &host.remote_update(),
        host.remote_update_executor(),
        &ru_caller,
        crate::remote_update_dispatch::RemoteUpdateRequest {
            req_id: Some(args.client_request_id),
            action: crate::remote_update_dispatch::RemoteUpdateDispatchAction::PreStage {
                target: args.target,
                version: args.version,
                transfer_mode: args.transfer_mode,
                staged_path: args.staged_path,
                checksum_sha256: args.checksum_sha256,
            },
        },
    )
    .await;
    remote_update_response_to_surface(resp)
}

pub(super) async fn handle_remote_update_apply_staged_restart(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: RemoteUpdateApplyStagedRestartArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.client_request_id.trim().is_empty() {
        return invalid_params("clientRequestId is required.");
    }
    let ru_caller = mcp_remote_update_caller(host, caller);
    if let Err(err) = crate::remote_update::authorize_remote_update(
        &ru_caller,
        crate::remote_update::RemoteUpdateAction::ApplyStagedRestart,
    ) {
        return remote_update_response_to_surface(
            crate::remote_update_dispatch::RemoteUpdateResponse::from_error(None, err),
        );
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Remote update apply") {
        return err_res;
    }
    let resp = crate::remote_update_dispatch::execute_remote_update_request(
        &host.remote_update(),
        host.remote_update_executor(),
        &ru_caller,
        crate::remote_update_dispatch::RemoteUpdateRequest {
            req_id: Some(args.client_request_id),
            action: crate::remote_update_dispatch::RemoteUpdateDispatchAction::ApplyStagedRestart {
                target: args.target,
                expected_version: args.expected_version,
            },
        },
    )
    .await;
    remote_update_response_to_surface(resp)
}

pub(super) async fn handle_remote_update_rollback(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let args: RemoteUpdateRollbackArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    if args.client_request_id.trim().is_empty() {
        return invalid_params("clientRequestId is required.");
    }
    let ru_caller = mcp_remote_update_caller(host, caller);
    if let Err(err) = crate::remote_update::authorize_remote_update(
        &ru_caller,
        crate::remote_update::RemoteUpdateAction::Rollback,
    ) {
        return remote_update_response_to_surface(
            crate::remote_update_dispatch::RemoteUpdateResponse::from_error(None, err),
        );
    }
    let _fenced = match host.fence(caller).await {
        Ok(guard) => guard,
        Err(e) => return *e,
    };
    if let Err(err_res) = check_plan_mode(host, caller, "Remote update rollback") {
        return err_res;
    }
    let resp = crate::remote_update_dispatch::execute_remote_update_request(
        &host.remote_update(),
        host.remote_update_executor(),
        &ru_caller,
        crate::remote_update_dispatch::RemoteUpdateRequest {
            req_id: Some(args.client_request_id),
            action: crate::remote_update_dispatch::RemoteUpdateDispatchAction::Rollback {
                target: args.target,
                reason: args.reason,
            },
        },
    )
    .await;
    remote_update_response_to_surface(resp)
}
