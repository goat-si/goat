//! Caller authorization for thread, project and remote dispatch.

use goat2_host_ports::mcp::provider_lifecycle::aside_thread_mcp_gate_target;
use serde::Deserialize as _;

use super::*;

fn valid_id(s: &str) -> bool {
    !s.trim().is_empty() && s.encode_utf16().count() <= 256
}

fn validate_source_point(
    source_point: &api::MergeBackSourcePoint,
    client_request_id: &str,
    title: Option<&str>,
    message: &str,
    e: &Value,
) -> Option<SurfaceResult> {
    let source_id = match source_point {
        api::MergeBackSourcePoint::LatestStable => None,
        api::MergeBackSourcePoint::Run { run_id } => Some(run_id.as_str()),
        api::MergeBackSourcePoint::Checkpoint { checkpoint_id } => Some(checkpoint_id.as_str()),
    };
    if !valid_id(client_request_id)
        || title.is_some_and(|t| t.chars().count() > 200)
        || source_id.is_some_and(|id| !valid_id(id))
    {
        return Some(invalid(e, message.into()));
    }
    selected_run(source_point.clone())
        .err()
        .map(|error| (*error).into())
}

impl Service {
    pub(super) async fn authorize_call(
        &self,
        caller: &api::Caller,
        path: &str,
        args: Value,
        e: &Value,
    ) -> Option<SurfaceResult> {
        match path {
            "thread.fork" => {
                let decoded: api::ThreadForkArgs = decode_or_invalid!(args, e, Some);
                if let Some(err) = validate_source_point(
                    &decoded.source_point,
                    &decoded.client_request_id,
                    decoded.title.as_deref(),
                    "invalid fork arguments",
                    e,
                ) {
                    return Some(err);
                }
                if let Err(error) = self.host.authorize_thread_fork(caller, &decoded).await {
                    return Some(error.into());
                }
            }
            "thread.merge_back" => {
                let decoded: api::ThreadMergeBackArgs = decode_or_invalid!(args, e, Some);
                if let Some(err) = validate_source_point(
                    &decoded.source_point,
                    &decoded.client_request_id,
                    None,
                    "invalid merge arguments",
                    e,
                ) {
                    return Some(err);
                }
                if let Err(error) = self
                    .host
                    .authorize_thread_merge_back(caller, &decoded)
                    .await
                {
                    return Some(error.into());
                }
            }
            "queued_run.start" => {
                let decoded: api::QueuedRunStartArgs = decode_or_invalid!(args, e, Some);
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
            "thread.interrupt" => {
                let decoded: api::ThreadInterruptArgs = decode_or_invalid!(args, e, Some);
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
            "thread.organize" => {
                let decoded = decode_or_invalid!(args, e, Some);
                if let Err(error) = self.host.authorize_thread_organize(caller, &decoded).await {
                    return Some(error.into());
                }
            }
            "thread.resend" => {
                let decoded = decode_or_invalid!(args, e, Some);
                if let Err(error) = self.host.authorize_thread_resend(caller, &decoded).await {
                    return Some(error.into());
                }
            }
            "worktree.cleanup" => {
                let decoded = decode_or_invalid!(args, e, Some);
                if let Err(error) = self.host.authorize_worktree_cleanup(caller, &decoded).await {
                    return Some(error.into());
                }
            }
            "worktree.remove" => {
                let decoded = decode_or_invalid!(args, e, Some);
                if let Err(error) = self.host.authorize_worktree_remove(caller, &decoded).await {
                    return Some(error.into());
                }
            }
            "project.create" => {
                let decoded = decode_or_invalid!(args, e, Some);
                if let Err(error) = self.host.authorize_project_create(caller, &decoded).await {
                    return Some(error.into());
                }
            }
            "project.update" => {
                let decoded = decode_or_invalid!(args, e, Some);
                if let Err(error) = self.host.authorize_project_update(caller, &decoded).await {
                    return Some(error.into());
                }
            }
            "attachment.prepare_upload" => {
                let decoded = decode_or_invalid!(args, e, Some);
                if let Err(error) = self
                    .host
                    .authorize_attachment_prepare_upload(caller, &decoded)
                    .await
                {
                    return Some(error.into());
                }
            }
            "thread.send_attachments" => {
                let decoded: api::ThreadSendAttachmentsArgs = decode_or_invalid!(args, e, Some);
                if let Err(error) = self
                    .host
                    .authorize_thread_send_attachments(caller, &decoded)
                    .await
                {
                    return Some(error.into());
                }
            }
            "thread.report_result" if caller.kind != goat2_contracts::ThreadKind::Worker => {
                return Some(SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "worker_only",
                    "Only worker threads can report results",
                    false,
                ));
            }
            // Validate and authorize remote-dispatch paths before reserving any idempotency key (P1-2).
            "thread.launch" => {
                let decoded: api::ThreadLaunchArgs = decode_or_invalid!(args, e, Some);
                if let Err(err) = remote_dispatch::precheck_thread_launch(caller, &decoded) {
                    return Some(err);
                }
            }
            "task.create" => {
                let decoded: api::TaskCreateArgs = decode_or_invalid!(args, e, Some);
                if let Err(err) = remote_dispatch::precheck_task_create(caller, &decoded) {
                    return Some(err);
                }
            }
            "thread.send" => {
                let decoded: api::ThreadSendArgs = decode_or_invalid!(args, e, Some);
                if let Err(err) = remote_dispatch::precheck_thread_send(&decoded) {
                    return Some(err);
                }
            }
            "origin.report" => {
                let decoded: api::OriginReportArgs = decode_or_invalid!(args, e, Some);
                if let Err(err) = remote_dispatch::precheck_origin_report(&decoded) {
                    return Some(err);
                }
            }
            _ if part5_ops::is_part5_path(path) => {
                if let Err(error) = self.host.authorize_part5(caller, path, &args).await {
                    return Some(error.into());
                }
            }
            _ => {}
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
    match path {
        "machine.trust" => {
            let decoded = api::MachineTrustArgs::deserialize(args)
                .map_err(|err| invalid_args(e, args, err.to_string()))?;
            Ok(Some(format!(
                "{}:{}",
                decoded.pen_node_id, decoded.device_id
            )))
        }
        "machine.forget" => {
            let decoded = api::MachineForgetArgs::deserialize(args)
                .map_err(|err| invalid_args(e, args, err.to_string()))?;
            Ok(Some(decoded.node_id))
        }
        "provider.update" if args["shareActiveThreadMcp"] == true => {
            let instance = args["instanceId"].as_str().unwrap_or_default();
            Ok(Some(aside_thread_mcp_gate_target(instance)))
        }
        "environment.settings_update"
        | "provider.set_enabled"
        | "provider.update"
        | "provider.set_default"
        | "provider.use"
        | "provider.check" => Ok(args
            .get("host")
            .and_then(Value::as_str)
            .map(|host| format!("mcp_host:{host}"))),
        _ => Ok(control_extended::write_gate_target(path, args)),
    }
}
