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
            let decoded: api::ThreadForkArgs =
                serde_json::from_value(args.clone()).expect("decoded");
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
            let decoded: api::ThreadMergeBackArgs =
                serde_json::from_value(args.clone()).expect("decoded");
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
            let decoded: api::QueuedRunStartArgs =
                serde_json::from_value(args.clone()).expect("decoded");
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
            let decoded: api::ThreadInterruptArgs =
                serde_json::from_value(args.clone()).expect("decoded");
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
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_thread_organize(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "thread.resend" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_thread_resend(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "worktree.cleanup" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_worktree_cleanup(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "worktree.remove" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_worktree_remove(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "project.create" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_project_create(caller, &decoded).await {
                return Some(error.into());
            }
        }
        if path == "project.update" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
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
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self
                .host
                .authorize_attachment_prepare_upload(caller, &decoded)
                .await
            {
                return Some(error.into());
            }
        }
        if path == "thread.send_attachments" {
            let decoded: api::ThreadSendAttachmentsArgs =
                serde_json::from_value(args.clone()).expect("decoded");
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
            let decoded: api::ThreadLaunchArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_thread_launch(caller, &decoded) {
                return Some(err);
            }
        }
        if path == "task.create" {
            let decoded: api::TaskCreateArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_task_create(caller, &decoded) {
                return Some(err);
            }
        }
        if path == "thread.send" {
            let decoded: api::ThreadSendArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_thread_send(&decoded) {
                return Some(err);
            }
        }
        if path == "origin.report" {
            let decoded: api::OriginReportArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_origin_report(&decoded) {
                return Some(err);
            }
        }
        None
    }
}
