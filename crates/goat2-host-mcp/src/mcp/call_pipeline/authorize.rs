//! Caller authorization for thread, project and remote dispatch.

use super::*;

impl Service {
    pub(super) async fn authorize_call(
        &self,
        caller: &api::Caller,
        path: &str,
        args: Value,
        e: &Value,
    ) -> Option<SurfaceResult> {
        if path == "thread.fork" {
            let decoded: api::ThreadForkArgs = decode_or_invalid!(args.clone(), e, Some);
            let source_id = match &decoded.source_point {
                api::MergeBackSourcePoint::LatestStable => None,
                api::MergeBackSourcePoint::Run { run_id } => Some(run_id.as_str()),
                api::MergeBackSourcePoint::Checkpoint { checkpoint_id } => {
                    Some(checkpoint_id.as_str())
                }
            };
            if decoded.client_request_id.trim().is_empty()
                || decoded.client_request_id.encode_utf16().count() > 256
                || decoded
                    .title
                    .as_ref()
                    .is_some_and(|t| t.chars().count() > 200)
            {
                return Some(invalid(e, "invalid fork arguments".into()));
            }
            if source_id.is_some_and(|id| id.trim().is_empty() || id.encode_utf16().count() > 256) {
                return Some(invalid(e, "invalid fork arguments".into()));
            }
            if matches!(
                decoded.source_point,
                api::MergeBackSourcePoint::Checkpoint { .. }
            ) {
                return Some(Unshipped::CheckpointFork.surface());
            }
            if let Err(error) = self.host.authorize_thread_fork(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "thread.merge_back" {
            let decoded: api::ThreadMergeBackArgs = decode_or_invalid!(args.clone(), e, Some);
            let source_id = match &decoded.source_point {
                api::MergeBackSourcePoint::LatestStable => None,
                api::MergeBackSourcePoint::Run { run_id } => Some(run_id.as_str()),
                api::MergeBackSourcePoint::Checkpoint { checkpoint_id } => {
                    Some(checkpoint_id.as_str())
                }
            };
            if decoded.client_request_id.trim().is_empty()
                || decoded.client_request_id.encode_utf16().count() > 256
                || source_id
                    .is_some_and(|id| id.trim().is_empty() || id.encode_utf16().count() > 256)
            {
                return Some(invalid(e, "invalid merge arguments".into()));
            }
            if matches!(
                decoded.source_point,
                api::MergeBackSourcePoint::Checkpoint { .. }
            ) {
                return Some(Unshipped::CheckpointMergeBack.surface());
            }
            if let Err(error) = self
                .host
                .authorize_thread_merge_back(caller, &decoded)
                .await
            {
                return Some(error.into());
            }
        }
        if path == "queued_run.start" {
            let decoded: api::QueuedRunStartArgs = decode_or_invalid!(args.clone(), e, Some);
            let valid_id = |s: &str| !s.trim().is_empty() && s.encode_utf16().count() <= 256;
            if !valid_id(decoded.thread_id.as_str())
                || !valid_id(decoded.queued_run_id.as_str())
                || decoded
                    .client_request_id
                    .as_deref()
                    .is_none_or(|id| !valid_id(id))
            {
                return Some(invalid(e, "invalid queued start arguments".into()));
            }
            if let Err(error) = self.host.authorize_queued_run_start(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "thread.interrupt" {
            let decoded: api::ThreadInterruptArgs = decode_or_invalid!(args.clone(), e, Some);
            let valid_id = |s: &str| !s.trim().is_empty() && s.encode_utf16().count() <= 256;
            if !valid_id(decoded.thread_id.as_str())
                || !valid_id(&decoded.client_request_id)
                || decoded
                    .run_id
                    .as_ref()
                    .is_some_and(|id| !valid_id(id.as_str()))
                || decoded
                    .reason
                    .as_ref()
                    .is_some_and(|s| s.encode_utf16().count() > 2000)
            {
                return Some(invalid(e, "invalid interrupt arguments".into()));
            }
            if decoded.stop_cascade && decoded.run_id.is_some() {
                return Some(invalid(e, api::STOP_CASCADE_WITH_RUN_ID.into()));
            }
            if let Err(error) = self.host.authorize_thread_interrupt(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "thread.organize" {
            let decoded = decode_or_invalid!(args.clone(), e, Some);
            if let Err(error) = self.host.authorize_thread_organize(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "thread.resend" {
            let decoded = decode_or_invalid!(args.clone(), e, Some);
            if let Err(error) = self.host.authorize_thread_resend(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "worktree.cleanup" {
            let decoded = decode_or_invalid!(args.clone(), e, Some);
            if let Err(error) = self.host.authorize_worktree_cleanup(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "worktree.remove" {
            let decoded = decode_or_invalid!(args.clone(), e, Some);
            if let Err(error) = self.host.authorize_worktree_remove(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "project.create" {
            let decoded = decode_or_invalid!(args.clone(), e, Some);
            if let Err(error) = self.host.authorize_project_create(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "project.update" {
            let decoded = decode_or_invalid!(args.clone(), e, Some);
            if let Err(error) = self.host.authorize_project_update(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if part5_ops::is_part5_path(path)
            && let Err(error) = self.host.authorize_part5(caller, path, &args).await
        {
            return Some(error.into());
        }
        if path == "attachment.prepare_upload" {
            let decoded = decode_or_invalid!(args.clone(), e, Some);
            if let Err(error) = self
                .host
                .authorize_attachment_prepare_upload(caller, &decoded)
                .await
            {
                return Some(error.into());
            }
        }
        if path == "thread.send_attachments" {
            let decoded: api::ThreadSendAttachmentsArgs = decode_or_invalid!(args.clone(), e, Some);
            // Only the caller's own thread (lane E: two thread locks are never taken), refused
            // here before the host is asked or a key is reserved.
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| t != &caller.thread_id)
            {
                return Some(Unshipped::CrossThreadAttachment.surface());
            }
            if let Err(error) = self
                .host
                .authorize_thread_send_attachments(caller, &decoded)
                .await
            {
                return Some(error.into());
            }
        }
        if path == "thread.report_result" && caller.kind != goat2_contracts::ThreadKind::Worker {
            return Some(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "worker_only",
                "Only worker threads can report results",
                false,
            ));
        }
        // Validate and authorize remote-dispatch paths before reserving any idempotency key (P1-2).
        if path == "thread.launch" {
            let decoded: api::ThreadLaunchArgs = decode_or_invalid!(args.clone(), e, Some);
            if let Err(err) = remote_dispatch::precheck_thread_launch(caller, &decoded) {
                return Some(err);
            }
        }
        if path == "task.create" {
            let decoded: api::TaskCreateArgs = decode_or_invalid!(args.clone(), e, Some);
            if let Err(err) = remote_dispatch::precheck_task_create(caller, &decoded) {
                return Some(err);
            }
        }
        if path == "thread.send" {
            let decoded: api::ThreadSendArgs = decode_or_invalid!(args.clone(), e, Some);
            if let Err(err) = remote_dispatch::precheck_thread_send(&decoded) {
                return Some(err);
            }
        }
        if path == "origin.report" {
            let decoded: api::OriginReportArgs = decode_or_invalid!(args.clone(), e, Some);
            if let Err(err) = remote_dispatch::precheck_origin_report(&decoded) {
                return Some(err);
            }
        }
        None
    }
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP pipeline's response envelope
pub(super) fn control_write_gate_target(
    path: &str,
    args: &Value,
    e: &Value,
) -> Result<Option<String>, SurfaceResult> {
    if path == "machine.trust" {
        let decoded: api::MachineTrustArgs = serde_json::from_value(args.clone())
            .map_err(|err| invalid_args(e, args, err.to_string()))?;
        Ok(Some(format!(
            "{}:{}",
            decoded.pen_node_id, decoded.device_id
        )))
    } else if path == "machine.forget" {
        let decoded: api::MachineForgetArgs = serde_json::from_value(args.clone())
            .map_err(|err| invalid_args(e, args, err.to_string()))?;
        Ok(Some(decoded.node_id))
    } else if matches!(
        path,
        "environment.settings_update"
            | "provider.set_enabled"
            | "provider.update"
            | "provider.set_default"
            | "provider.check"
    ) {
        Ok(args
            .get("host")
            .and_then(Value::as_str)
            .map(|host| format!("mcp_host:{host}")))
    } else {
        Ok(control_extended::write_gate_target(path, args))
    }
}
