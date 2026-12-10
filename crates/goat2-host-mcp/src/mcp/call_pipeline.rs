//! [Service::call_inner]: decode, pre-key checks, caller resolution, fences, approvals and dispatch
//! for one MCP call; moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;
use goat2_host_ports::unshipped::Unshipped;

impl Service {
    pub(super) async fn call_inner(
        &self,
        breaker: &circuit_breaker::McpCircuitBreaker,
        grant: McpGrant,
        path: &str,
        args: Value,
    ) -> SurfaceResult {
        #[cfg(test)]
        let selected = self
            .producer_entry
            .filter(|e| e["path"] == path || e["name"] == path)
            .or_else(|| entry(path));
        #[cfg(not(test))]
        let selected = entry(path);
        let Some(e) = selected else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "unknown_path",
                goat2_host_mcp_catalog::unknown_path_message(path),
                false,
            );
        };
        let path = e["path"].as_str().unwrap_or("");
        let resolved_caller = if let Some(remote) = crate::auth::active_remote_mcp() {
            let caller = match self.host.caller(&grant).await {
                Ok(c) => c,
                Err(err) => return err.into(),
            };
            if let Err(err) = check_remote_external_mcp_policy(&remote, path, e, Some(&args)) {
                return err.into();
            }
            Some(caller)
        } else if let Some(client) = grant.client.as_ref() {
            let caller = match self.host.caller(&grant).await {
                Ok(c) => c,
                Err(err) => return err.into(),
            };
            if let Err(err) = check_outside_client_policy(client, path, e, Some(&args)) {
                return err.into();
            }
            Some(caller)
        } else {
            None
        };
        if code_run::current_active_code_cell().is_some()
            && (path.ends_with(".wait")
                || (matches!(path, "task.create" | "thread.start")
                    && args
                        .get("mode")
                        .and_then(Value::as_str)
                        .is_some_and(|m| m.trim().eq_ignore_ascii_case("wait"))))
        {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "wait_forbidden",
                "Blocking waits are forbidden inside a code cell.",
                false,
            );
        }
        if path == "screen.run" && !grant.screen_capable {
            if let Err(error) = self.host.caller(&grant).await {
                return error.into();
            }
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "screen_engine_not_ready",
                "This engine cannot run screen cells yet.",
                false,
            );
        }
        // A Slack tool the host's Slack gate holds back (not connected, opt-in off, no allowlisted
        // channel or user token) is refused before anything else, also when called by name.
        if let Some(refusal) = goat2_contracts::SlackToolTier::of_path(path)
            .and_then(|tier| self.host.slack_tool_gate().refusal(tier))
        {
            if let Err(error) = self.host.caller(&grant).await {
                return error.into();
            }
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                refusal.code,
                refusal.message,
                false,
            );
        }
        // Decode before reserving: invalid calls must never hold a key.
        // MCP-D21: a path whose catalog schema has no `host` refuses one here. Some argument structs
        // accept unknown fields, so a dropped `host` would run the call on this machine while the
        // caller believes it reached another one (tests/host_parity.rs).
        if args.get("host").is_some() && e["inputSchema"]["properties"].get("host").is_none() {
            let message = match path {
                "project.create" | "project.update" => {
                    "host is not supported: projects are created and changed on their own machine"
                        .to_owned()
                }
                _ => format!("host is not supported: {path} runs on this machine only"),
            };
            return invalid(e, message);
        }
        let valid = match path {
            "screen.run" => {
                serde_json::from_value::<goat2_contracts::ScreenRunRequest>(args.clone())
                    .map(|_| ())
            }
            "code.run" => {
                serde_json::from_value::<goat2_contracts::CodeRunRequest>(args.clone()).map(|_| ())
            }
            "thread.start" => {
                serde_json::from_value::<api::ThreadStartMcpInput>(args.clone()).map(|_| ())
            }
            "thread.launch" => {
                serde_json::from_value::<api::ThreadLaunchArgs>(args.clone()).map(|_| ())
            }
            "task.create" => {
                serde_json::from_value::<api::TaskCreateArgs>(args.clone()).map(|_| ())
            }
            "thread.status" => {
                serde_json::from_value::<api::ThreadStatusArgs>(args.clone()).map(|_| ())
            }
            "origin.report" => {
                serde_json::from_value::<api::OriginReportArgs>(args.clone()).map(|_| ())
            }
            "artifact.pull" => {
                serde_json::from_value::<api::ArtifactPullArgs>(args.clone()).map(|_| ())
            }
            "artifact.push" => {
                serde_json::from_value::<api::ArtifactPushArgs>(args.clone()).map(|_| ())
            }
            "thread.fork" => {
                serde_json::from_value::<api::ThreadForkArgs>(args.clone()).map(|_| ())
            }
            "thread.merge_back" => {
                serde_json::from_value::<api::ThreadMergeBackArgs>(args.clone()).map(|_| ())
            }
            "thread.organize" => {
                serde_json::from_value::<goat2_contracts::ThreadOrganizeInput>(args.clone())
                    .map(|_| ())
            }
            "thread.resend" => {
                serde_json::from_value::<api::ThreadResendArgs>(args.clone()).map(|_| ())
            }
            "thread.send" => {
                serde_json::from_value::<api::ThreadSendArgs>(args.clone()).map(|_| ())
            }
            "thread.send_attachments" => {
                serde_json::from_value::<api::ThreadSendAttachmentsArgs>(args.clone()).map(|_| ())
            }
            "attachment.prepare_upload" => {
                serde_json::from_value::<api::AttachmentPrepareUploadArgs>(args.clone()).map(|_| ())
            }
            "attachment.pending_list" => {
                serde_json::from_value::<api::AttachmentPendingListArgs>(args.clone()).map(|_| ())
            }
            "attachment.discard" => {
                serde_json::from_value::<api::AttachmentDiscardArgs>(args.clone()).map(|_| ())
            }
            "workspace.list" => {
                serde_json::from_value::<api::WorkspaceListArgs>(args.clone()).map(|_| ())
            }
            "workspace.search" => {
                serde_json::from_value::<api::WorkspaceSearchArgs>(args.clone()).map(|_| ())
            }
            "workspace.write" => {
                serde_json::from_value::<api::WorkspaceWriteArgs>(args.clone()).map(|_| ())
            }
            "workspace.read" => {
                serde_json::from_value::<api::WorkspaceReadArgs>(args.clone()).map(|_| ())
            }
            "worktree.list" => {
                serde_json::from_value::<api::WorktreeListArgs>(args.clone()).map(|_| ())
            }
            "worktree.inventory" => {
                serde_json::from_value::<api::WorktreeInventoryArgs>(args.clone()).map(|_| ())
            }
            "worktree.remove" => {
                serde_json::from_value::<api::WorktreeRemoveArgs>(args.clone()).map(|_| ())
            }
            "worktree.cleanup" => {
                serde_json::from_value::<api::WorktreeCleanupArgs>(args.clone()).map(|_| ())
            }
            "project.list" => {
                serde_json::from_value::<api::ProjectListArgs>(args.clone()).map(|_| ())
            }
            "provider.list" => {
                serde_json::from_value::<api::ProviderListArgs>(args.clone()).map(|_| ())
            }
            "provider.diagnose" => {
                serde_json::from_value::<api::ProviderDiagnoseArgs>(args.clone()).map(|_| ())
            }
            "provider.addable_list" => {
                serde_json::from_value::<api::ProviderAddableListArgs>(args.clone()).map(|_| ())
            }
            "terminal.list" => {
                serde_json::from_value::<api::TerminalListArgs>(args.clone()).map(|_| ())
            }
            "terminal.read" => {
                serde_json::from_value::<api::TerminalReadArgs>(args.clone()).map(|_| ())
            }
            "terminal.open" => {
                serde_json::from_value::<api::TerminalOpenArgs>(args.clone()).map(|_| ())
            }
            "terminal.write" => {
                serde_json::from_value::<api::TerminalWriteArgs>(args.clone()).map(|_| ())
            }
            "terminal.clear" | "terminal.restart" | "terminal.close" => {
                serde_json::from_value::<api::TerminalHandleKeyedArgs>(args.clone()).map(|_| ())
            }
            "device.list" => {
                serde_json::from_value::<device_dispatch::DeviceListArgs>(args.clone()).map(|_| ())
            }
            "device.open" => {
                serde_json::from_value::<device_dispatch::DeviceOpenArgs>(args.clone()).map(|_| ())
            }
            "device.screenshot" => {
                serde_json::from_value::<device_dispatch::DeviceScreenshotArgs>(args.clone())
                    .map(|_| ())
            }
            "device.close" => {
                serde_json::from_value::<device_dispatch::DeviceCloseArgs>(args.clone()).map(|_| ())
            }
            "project.read" => {
                serde_json::from_value::<goat2_contracts::ProjectReadInput>(args.clone())
                    .map(|_| ())
            }
            "project.create" => {
                serde_json::from_value::<api::ProjectCreateArgs>(args.clone()).map(|_| ())
            }
            "project.update" => {
                serde_json::from_value::<api::ProjectUpdateArgs>(args.clone()).map(|_| ())
            }
            "thread.read" => {
                serde_json::from_value::<api::ThreadReadArgs>(args.clone()).map(|_| ())
            }
            "thread.turn_diff" => {
                serde_json::from_value::<api::ThreadTurnDiffArgs>(args.clone()).map(|_| ())
            }
            "thread.list" => {
                serde_json::from_value::<api::ThreadListArgs>(args.clone()).map(|_| ())
            }
            "thread.wait" => {
                serde_json::from_value::<api::ThreadWaitArgs>(args.clone()).map(|_| ())
            }
            "thread.replies_inbox" => {
                serde_json::from_value::<api::ThreadRepliesInboxArgs>(args.clone()).map(|_| ())
            }
            "mailbox.register" => {
                serde_json::from_value::<api::MailboxRegisterArgs>(args.clone()).map(|_| ())
            }
            "mailbox.send" => {
                serde_json::from_value::<api::MailboxSendArgs>(args.clone()).map(|_| ())
            }
            "mailbox.read" => {
                serde_json::from_value::<api::MailboxReadArgs>(args.clone()).map(|_| ())
            }
            "mailbox.wait" => {
                serde_json::from_value::<api::MailboxWaitArgs>(args.clone()).map(|_| ())
            }
            "mailbox.close" => {
                serde_json::from_value::<api::MailboxCloseArgs>(args.clone()).map(|_| ())
            }
            "thread.stop" => {
                serde_json::from_value::<api::ThreadStopArgs>(args.clone()).map(|_| ())
            }
            "thread.interrupt" => {
                serde_json::from_value::<api::ThreadInterruptArgs>(args.clone()).map(|_| ())
            }
            "thread.report_result" => {
                serde_json::from_value::<api::ReportResultArgs>(args.clone()).map(|_| ())
            }
            "user.send" => serde_json::from_value::<api::UserSendArgs>(args.clone()).map(|_| ()),
            "request.ask" => {
                serde_json::from_value::<api::RequestAskArgs>(args.clone()).map(|_| ())
            }
            "html.render" => {
                serde_json::from_value::<api::HtmlRenderArgs>(args.clone()).map(|_| ())
            }
            "handoff.create" => {
                serde_json::from_value::<goat2_contracts::RequestSecretInput>(args.clone())
                    .map(|_| ())
            }
            "handoff.withdraw" => {
                serde_json::from_value::<api::HandoffWithdrawArgs>(args.clone()).map(|_| ())
            }
            "operation.read" => {
                serde_json::from_value::<operations::ReadArgs>(args.clone()).map(|_| ())
            }
            "operation.wait" => {
                serde_json::from_value::<operations::WaitArgs>(args.clone()).map(|_| ())
            }
            "operation.cancel" => {
                serde_json::from_value::<operations::CancelArgs>(args.clone()).map(|_| ())
            }
            "queued_run.start" => {
                serde_json::from_value::<api::QueuedRunStartArgs>(args.clone()).map(|_| ())
            }
            "host.status" => {
                serde_json::from_value::<api::HostStatusArgs>(args.clone()).map(|_| ())
            }
            "environment.settings_read" => {
                serde_json::from_value::<api::EnvironmentSettingsReadArgs>(args.clone()).map(|_| ())
            }
            "environment.settings_update" => {
                serde_json::from_value::<api::EnvironmentSettingsUpdateArgs>(args.clone())
                    .map(|_| ())
            }
            "environment.usage" => {
                serde_json::from_value::<api::EnvironmentUsageArgs>(args.clone()).map(|_| ())
            }
            "provider.set_enabled" => {
                serde_json::from_value::<api::ProviderSetEnabledArgs>(args.clone()).map(|_| ())
            }
            "provider.update" => {
                serde_json::from_value::<api::ProviderUpdateArgs>(args.clone()).map(|_| ())
            }
            "provider.set_default" => {
                serde_json::from_value::<api::ProviderSetDefaultArgs>(args.clone()).map(|_| ())
            }
            "provider.check" => {
                serde_json::from_value::<api::ProviderCheckArgs>(args.clone()).map(|_| ())
            }
            "machine.status" => {
                serde_json::from_value::<api::MachineStatusArgs>(args.clone()).map(|_| ())
            }
            "machine.connect" => {
                serde_json::from_value::<api::MachineConnectArgs>(args.clone()).map(|_| ())
            }
            "machine.trust" => {
                serde_json::from_value::<api::MachineTrustArgs>(args.clone()).map(|_| ())
            }
            "machine.forget" => {
                serde_json::from_value::<api::MachineForgetArgs>(args.clone()).map(|_| ())
            }
            "machine.cordon" => {
                serde_json::from_value::<api::MachineCordonArgs>(args.clone()).map(|_| ())
            }
            "machine.uncordon" => {
                serde_json::from_value::<api::MachineUncordonArgs>(args.clone()).map(|_| ())
            }
            "machine.drain" => {
                serde_json::from_value::<api::MachineDrainArgs>(args.clone()).map(|_| ())
            }
            "machine.complete_drain" => {
                serde_json::from_value::<api::MachineCompleteDrainArgs>(args.clone()).map(|_| ())
            }
            "machine.hide" | "machine.unhide" => {
                serde_json::from_value::<api::MachineHideArgs>(args.clone()).map(|_| ())
            }
            "machine.decommission" => {
                serde_json::from_value::<api::MachineDecommissionArgs>(args.clone()).map(|_| ())
            }
            "machine.decommission_status" => {
                serde_json::from_value::<api::MachineDecommissionStatusArgs>(args.clone())
                    .map(|_| ())
            }
            "machine.placement" => {
                serde_json::from_value::<api::MachinePlacementArgs>(args.clone()).map(|_| ())
            }
            "schedule.create" => {
                serde_json::from_value::<schedule::ScheduleCreateArgs>(args.clone()).map(|_| ())
            }
            "schedule.list" => {
                serde_json::from_value::<schedule::ScheduleListArgs>(args.clone()).map(|_| ())
            }
            "schedule.update" => {
                serde_json::from_value::<schedule::ScheduleUpdateArgs>(args.clone()).map(|_| ())
            }
            "schedule.delete" => {
                serde_json::from_value::<schedule::ScheduleDeleteArgs>(args.clone()).map(|_| ())
            }
            "schedule.run" => {
                serde_json::from_value::<schedule::ScheduleRunArgs>(args.clone()).map(|_| ())
            }
            "schedule.delivery_list" => {
                serde_json::from_value::<schedule::ScheduleDeliveryListArgs>(args.clone())
                    .map(|_| ())
            }
            "scheduler.status" => {
                serde_json::from_value::<schedule::SchedulerStatusArgs>(args.clone()).map(|_| ())
            }
            "appearance.theme_read" => {
                serde_json::from_value::<api::AppearanceThemeReadArgs>(args.clone()).map(|_| ())
            }
            "appearance.theme_set" => {
                serde_json::from_value::<goat2_contracts::AppearanceThemeSetInput>(args.clone())
                    .map(|_| ())
            }
            "machine.color_set" => {
                serde_json::from_value::<goat2_contracts::MachineColorSetInput>(args.clone())
                    .map(|_| ())
            }
            _ if part5_ops::is_part5_path(path) => {
                if let Err(message) = part5_ops::validate(path, &args) {
                    return invalid_args(e, &args, message);
                }
                Ok(())
            }
            _ if artifacts::handles(path) => {
                if let Some(Err(message)) = artifacts::validate(path, &args) {
                    return invalid_args(e, &args, message);
                }
                Ok(())
            }
            _ if pending_request::handles(path) => {
                if let Some(Err(message)) = pending_request::validate(path, &args) {
                    return invalid_args(e, &args, message);
                }
                Ok(())
            }
            _ => control_extended::validate(path, &args)
                .or_else(|| extra_dispatch::validate(path, &args))
                .unwrap_or(Ok(())),
        };
        if let Err(err) = valid {
            let message = if path == "screen.run" {
                "invalid screen run arguments".into()
            } else if path == "code.run" {
                "invalid code run arguments".into()
            } else {
                api::with_model_shape_hint(path, &args, err.to_string())
            };
            return invalid_args(e, &args, message);
        }
        if path == "provider.diagnose"
            && ["instanceId", "driver", "cwd", "host"].iter().any(|key| {
                args.get(*key)
                    .is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
            })
        {
            return invalid(e, "Invalid provider diagnosis selector".into());
        }
        if path == "provider.diagnose" {
            for key in ["instanceId", "driver"] {
                if args
                    .get(key)
                    .and_then(Value::as_str)
                    .is_some_and(|v| !crate::providers::valid_instance_id(v))
                {
                    return invalid(e, "Invalid provider selector".into());
                }
            }
            if args
                .get("host")
                .and_then(Value::as_str)
                .is_some_and(|host| {
                    host.len() > 64
                        || !host
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphanumeric)
                        || !host
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
                })
            {
                return invalid(e, "Invalid host alias".into());
            }
        }
        if path == "provider.list"
            && args.get("search").is_some_and(|search| {
                search.as_str().is_none_or(|s| {
                    let trimmed = s.trim();
                    trimmed.is_empty() || trimmed.encode_utf16().count() > 200
                })
            })
        {
            return invalid(e, "Invalid provider search".into());
        }
        if path == "workspace.search" {
            let a: api::WorkspaceSearchArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if !a.valid() {
                return invalid(e, "Invalid workspace search".into());
            }
        }
        if path == "workspace.write" {
            let a: api::WorkspaceWriteArgs = serde_json::from_value(args.clone()).expect("decoded");
            if !a.valid()
                || a.client_request_id.is_empty()
                || a.contents.len() > 32768
                || a.path.len() > 4096
                || a.path.trim().is_empty()
                || !workspace_path::valid_agent_relative_path(&a.path, false)
            {
                return invalid(e, "Invalid workspace write".into());
            }
        }
        if path == "workspace.read" {
            let a: api::WorkspaceReadArgs = serde_json::from_value(args.clone()).expect("decoded");
            if a.path.len() > 4096
                || a.path.trim().is_empty()
                || !workspace_path::valid_agent_relative_path(&a.path, false)
                || a.max_bytes.is_some_and(|n| !(1..=32768).contains(&n))
                || a.offset.is_some_and(|n| n > 9_007_199_254_740_991)
            {
                return invalid(e, "Invalid workspace path or page range".into());
            }
        }
        if path == "workspace.list" {
            let a: api::WorkspaceListArgs = serde_json::from_value(args.clone()).expect("decoded");
            if a.path.as_ref().is_some_and(|p| {
                p.len() > 4096 || !workspace_path::valid_agent_relative_path(p, true)
            }) || a.limit.is_some_and(|n| !(1..=200).contains(&n))
                || a.cursor.as_ref().is_some_and(|c| c.len() > 8192)
            {
                return invalid(e, "Invalid workspace path or page range".into());
            }
        }
        // v1's Schema length and integer checks, before any key is reserved.
        if path == "html.render"
            && let Err(message) = serde_json::from_value::<api::HtmlRenderArgs>(args.clone())
                .map_err(|err| err.to_string())
                .and_then(|a| a.check())
        {
            return invalid(e, message);
        }
        if path.starts_with("operation.") {
            if !args
                .get("operationId")
                .and_then(Value::as_str)
                .is_some_and(operations::valid_id)
            {
                return invalid(e, "operationId must contain 1..=4096 bytes".into());
            }
            if path == "operation.wait"
                && args.get("timeoutMs").is_some_and(|timeout| {
                    timeout.as_u64().is_none_or(|n| !(1..=300_000).contains(&n))
                })
            {
                return invalid(e, "timeoutMs must be between 1 and 300000".into());
            }
            if path == "operation.cancel"
                && args
                    .get("clientRequestId")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
            {
                return invalid(e, "clientRequestId is required".into());
            }
        }
        if (path == "thread.organize"
            || path == "thread.resend"
            || path == "project.create"
            || path == "project.update")
            && args
                .get("clientRequestId")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
            return invalid(e, "clientRequestId is required".into());
        }
        // v1 TrimmedNonEmptyString ids (assets.ts:139,149; chatAttachment.ts ChatAttachmentId) and
        // v1's send limits (tools.ts:80-86: message at most 120000, 1..=8 attachments), before any
        // key is reserved or the caller is resolved.
        if matches!(
            path,
            "attachment.prepare_upload" | "attachment.discard" | "thread.send_attachments"
        ) {
            let valid_id = |v: &Value| {
                v.as_str()
                    .is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 256)
            };
            if path != "attachment.discard" && !args.get("clientRequestId").is_some_and(valid_id) {
                return invalid(e, "clientRequestId is required".into());
            }
            if path == "attachment.discard" && !args.get("attachmentId").is_some_and(valid_id) {
                return invalid(e, "attachmentId must be 1 to 256 characters".into());
            }
            if path == "thread.send_attachments" {
                let a: api::ThreadSendAttachmentsArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                let text =
                    |s: &str, max: usize| !s.trim().is_empty() && s.encode_utf16().count() <= max;
                if a.thread_id.as_ref().is_some_and(|t| !text(t.as_str(), 256))
                    || a.message
                        .as_ref()
                        .is_some_and(|m| m.encode_utf16().count() > 120_000)
                    || !(1..=8).contains(&a.attachments.len())
                    || a.attachments.iter().any(|x| {
                        !text(&x.id, 256) || !text(&x.name, 255) || !text(&x.mime_type, 100)
                    })
                {
                    return invalid(e, "invalid attachment send arguments".into());
                }
            }
        }
        if matches!(path, "thread.fork" | "thread.merge_back") {
            let valid_id = |name: &str| {
                args.get(name).is_none_or(|v| {
                    v.as_str()
                        .is_some_and(|id| !id.trim().is_empty() && id.encode_utf16().count() <= 256)
                })
            };
            if ![
                "threadId",
                "sourceThreadId",
                "targetThreadId",
                "runId",
                "clientRequestId",
            ]
            .into_iter()
            .all(valid_id)
                || args
                    .get("title")
                    // v1 TrimmedNonEmptyString (toolkits/thread/tools.ts:187): a blank title is refused.
                    .is_some_and(|v| {
                        v.as_str().is_none_or(|title| {
                            title.trim().is_empty() || title.chars().count() > 200
                        })
                    })
                || args.get("workspace").is_some_and(Value::is_null)
            {
                return invalid(e, "invalid fork or merge arguments".into());
            }
        }
        if path == "worktree.remove" {
            let decoded: api::WorktreeRemoveArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if decoded.client_request_id.trim().is_empty()
                || decoded.path.is_some() == decoded.thread_id.is_some()
                || decoded
                    .path
                    .as_ref()
                    .is_some_and(|v| v.trim().is_empty() || !std::path::Path::new(v).is_absolute())
                || decoded
                    .thread_id
                    .as_ref()
                    .is_some_and(|v| v.trim().is_empty())
            {
                return invalid(e, "provide a key and exactly one target".into());
            }
        }
        if path == "worktree.cleanup" {
            let decoded: api::WorktreeCleanupArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if decoded.client_request_id.trim().is_empty() {
                return invalid(e, "clientRequestId is required".into());
            }
        }
        if path == "worktree.list"
            && args
                .get("limit")
                .and_then(Value::as_u64)
                .is_some_and(|n| !(1..=200).contains(&n))
        {
            return invalid(e, "limit must be between 1 and 200".into());
        }
        if matches!(path, "worktree.inventory" | "worktree.cleanup")
            && args.get("repo").is_some_and(|value| {
                value
                    .as_str()
                    .is_none_or(|p| p.trim().is_empty() || !std::path::Path::new(p).is_absolute())
            })
        {
            return invalid(e, "repo must be an absolute path".into());
        }
        if matches!(
            path,
            "terminal.read"
                | "terminal.open"
                | "terminal.write"
                | "terminal.clear"
                | "terminal.restart"
                | "terminal.close"
        ) {
            let valid_handle = |s: &str| !s.is_empty() && s.len() <= 16_384;
            if matches!(
                path,
                "terminal.read"
                    | "terminal.write"
                    | "terminal.clear"
                    | "terminal.restart"
                    | "terminal.close"
            ) && args
                .get("handle")
                .and_then(Value::as_str)
                .is_none_or(|h| !valid_handle(h))
            {
                return invalid(e, "handle must be 1 to 16384 bytes".into());
            }
            if path == "terminal.read" {
                if args
                    .get("cursor")
                    .is_some_and(|v| v.as_str().is_none_or(|c| !valid_handle(c)))
                {
                    return invalid(e, "cursor must be 1 to 16384 bytes".into());
                }
                if args
                    .get("maxBytes")
                    .is_some_and(|v| v.as_u64().is_none_or(|n| !(1..=32_768).contains(&n)))
                {
                    return invalid(e, "maxBytes must be an integer between 1 and 32768".into());
                }
            }
            if matches!(
                path,
                "terminal.open"
                    | "terminal.write"
                    | "terminal.clear"
                    | "terminal.restart"
                    | "terminal.close"
            ) && args
                .get("clientRequestId")
                .and_then(Value::as_str)
                .is_none_or(|id| id.trim().is_empty() || id.encode_utf16().count() > 256)
            {
                return invalid(e, "clientRequestId is required".into());
            }
            if path == "terminal.write"
                && args
                    .get("data")
                    .and_then(Value::as_str)
                    .is_none_or(|d| d.is_empty() || d.len() > 16_384)
            {
                return invalid(e, "data must be between 1 byte and 16 KiB".into());
            }
        }
        // Validate control-plane arguments before resolving the caller, authorizing, or
        // reserving a key so disallowed settings never trigger approval popups or burn keys.
        let valid_control_key =
            |id: &str| !id.trim().is_empty() && id.encode_utf16().count() <= 256;
        if matches!(
            path,
            "ssh.host_prepare" | "ssh.host_add" | "ssh.host_forget"
        ) && args
            .get("clientRequestId")
            .and_then(Value::as_str)
            .is_none_or(|id| !valid_control_key(id))
        {
            return invalid(e, "clientRequestId is required".into());
        }
        if matches!(
            path,
            "environment.settings_read"
                | "environment.settings_update"
                | "provider.list"
                | "provider.diagnose"
                | "provider.addable_list"
                | "provider.set_enabled"
                | "provider.update"
                | "provider.set_default"
                | "provider.check"
        ) && let Some(host_val) = args.get("host")
            && host_val.as_str().is_none_or(|h| {
                let t = h.trim();
                t.is_empty() || t.encode_utf16().count() > 256 || t.chars().any(char::is_control)
            })
        {
            return invalid(
                e,
                "host must be a non-empty machine identifier (1 to 256 characters)".into(),
            );
        }
        match path {
            "environment.settings_read" => {
                let decoded: api::EnvironmentSettingsReadArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Some(keys) = &decoded.keys
                    && let Err(err) = crate::control::settings::validate_read_keys(keys)
                {
                    return (*err).into();
                }
            }
            "environment.settings_update" => {
                let decoded: api::EnvironmentSettingsUpdateArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if let Err(err) = crate::control::settings::validate_patch(&decoded.patch) {
                    return (*err).into();
                }
            }
            "provider.set_enabled" => {
                let decoded: api::ProviderSetEnabledArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                    return invalid(e, "invalid instanceId".into());
                }
            }
            "provider.update" => {
                let decoded: api::ProviderUpdateArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                    return invalid(e, "invalid instanceId".into());
                }
                if decoded.enabled.is_none() && decoded.code_mode.is_none() {
                    return invalid(
                        e,
                        "at least one of enabled or codeMode must be provided".into(),
                    );
                }
            }
            "provider.set_default" => {
                let decoded: api::ProviderSetDefaultArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                    return invalid(e, "invalid instanceId".into());
                }
                if decoded
                    .model
                    .as_deref()
                    .is_some_and(|m| m.trim().is_empty())
                {
                    return invalid(e, "model must not be blank".into());
                }
            }
            "provider.check" => {
                let decoded: api::ProviderCheckArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if decoded
                    .instance_id
                    .as_deref()
                    .is_some_and(|id| !crate::control::provider::validate_instance_id(id))
                {
                    return invalid(e, "invalid instanceId".into());
                }
            }
            "machine.status" => {
                let decoded: api::MachineStatusArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if decoded
                    .node_id
                    .as_deref()
                    .is_some_and(|id| !crate::control::machine::validate_device_id(id))
                {
                    return invalid(e, "invalid nodeId".into());
                }
            }
            "machine.connect" => {
                let decoded: api::MachineConnectArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.node_id) {
                    return invalid(e, "invalid nodeId".into());
                }
                if decoded
                    .interest
                    .as_deref()
                    .is_some_and(|i| crate::control::machine::parse_interest(i).is_none())
                {
                    return invalid(e, "invalid interest".into());
                }
            }
            "machine.trust" => {
                let decoded: api::MachineTrustArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_pen_node_id(&decoded.pen_node_id) {
                    return invalid(e, "invalid penNodeId".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.device_id) {
                    return invalid(e, "invalid deviceId".into());
                }
            }
            "machine.forget" => {
                let decoded: api::MachineForgetArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.node_id) {
                    return invalid(e, "invalid nodeId".into());
                }
            }
            "machine.cordon" => {
                let decoded: api::MachineCordonArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if let Err(message) =
                    drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
                {
                    return invalid(e, message);
                }
            }
            "machine.uncordon" => {
                let decoded: api::MachineUncordonArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if let Err(message) =
                    drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
                {
                    return invalid(e, message);
                }
            }
            "machine.drain" => {
                let decoded: api::MachineDrainArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if let Err(message) =
                    drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
                {
                    return invalid(e, message);
                }
            }
            "machine.complete_drain" => {
                let decoded: api::MachineCompleteDrainArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if let Err(message) =
                    drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
                {
                    return invalid(e, message);
                }
            }
            "machine.hide" | "machine.unhide" => {
                let decoded: api::MachineHideArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.node_id) {
                    return invalid(e, "invalid nodeId".into());
                }
            }
            "machine.decommission" => {
                let decoded: api::MachineDecommissionArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if let Err(message) =
                    drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
                {
                    return invalid(e, message);
                }
                if decoded.abort && decoded.dry_run {
                    return invalid(e, "pass abort or dryRun, not both".into());
                }
                if decoded.confirm.as_deref().is_some_and(|c| {
                    c.is_empty() || c.chars().count() > 256 || c.chars().any(char::is_control)
                }) {
                    return invalid(e, "confirm must name the machine".into());
                }
            }
            "machine.decommission_status" => {
                let decoded: api::MachineDecommissionStatusArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if (decoded.node_id.is_some() || decoded.host.is_some())
                    && let Err(message) =
                        drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
                {
                    return invalid(e, message);
                }
            }
            "machine.placement" => {
                let decoded: api::MachinePlacementArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                for (field, val) in [
                    ("platform", decoded.platform.as_deref()),
                    (
                        "providerInstanceId",
                        decoded.provider_instance_id.as_deref(),
                    ),
                    ("driver", decoded.driver.as_deref()),
                ] {
                    if val.is_some_and(|s| s.trim().is_empty()) {
                        return invalid(e, format!("{field} must not be blank"));
                    }
                }
            }
            "schedule.create" => {
                let decoded: schedule::ScheduleCreateArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_create(&decoded) {
                    return invalid(e, message);
                }
                if decoded.fresh_session == Some(true) {
                    return Unshipped::FreshSession.surface();
                }
                if decoded.schedule.kind == schedule::ScheduleTriggerKind::Webhook {
                    return Unshipped::WebhookSchedule.surface();
                }
            }
            "schedule.list" => {
                let decoded: schedule::ScheduleListArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_list(&decoded) {
                    return invalid(e, message);
                }
            }
            "schedule.update" => {
                let decoded: schedule::ScheduleUpdateArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_update(&decoded) {
                    return invalid(e, message);
                }
                if decoded.fresh_session == Some(true) {
                    return Unshipped::FreshSession.surface();
                }
                if decoded
                    .schedule
                    .as_ref()
                    .is_some_and(|s| s.kind == schedule::ScheduleTriggerKind::Webhook)
                {
                    return Unshipped::WebhookSchedule.surface();
                }
            }
            "schedule.delete" => {
                let decoded: schedule::ScheduleDeleteArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_delete(&decoded) {
                    return invalid(e, message);
                }
            }
            "schedule.run" => {
                let decoded: schedule::ScheduleRunArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_run(&decoded) {
                    return invalid(e, message);
                }
            }
            "schedule.delivery_list" => {
                let decoded: schedule::ScheduleDeliveryListArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_delivery_list(&decoded) {
                    return invalid(e, message);
                }
            }
            "appearance.theme_set" => {
                let decoded: goat2_contracts::AppearanceThemeSetInput =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
            }
            "machine.color_set" => {
                let decoded: goat2_contracts::MachineColorSetInput =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
            }
            _ => {
                if let Some(err) = device_dispatch::prevalidate(path, &args, e) {
                    return err;
                }
                if let Some(err) = control_extended::prevalidate(path, &args, e) {
                    return err;
                }
            }
        }
        let caller = match resolved_caller {
            Some(c) => c,
            None => match self.host.caller(&grant).await {
                Ok(c) => c,
                Err(err) => return err.into(),
            },
        };
        // Two Plan detectors: the card-level one (`is_plan_mode`) also drives child Plan
        // inheritance, so the child-delegation paths (which refuse escalation with
        // `interaction_mode_escalation_denied`) pass only for it. Ask/report paths pass for
        // either; every other non-read path is fenced for either detector (the broader
        // host-authoritative `caller_in_plan_mode` -- unknown runtime mode, provider launch
        // args -- is not known to inheritance at all).
        let plan_card = self.host.is_plan_mode(&caller).await;
        if plan_card && !plan_mode_allows_path(path, e) {
            return crate::core::plan_mode_read_only_error(path);
        }
        let plan_delegation = plan_card
            && matches!(
                path,
                "thread.start" | "task.create" | "thread.launch" | "thread.fork"
            );
        if !plan_delegation
            && path != "code.run"
            && path != "surface.call"
            && !PLAN_MODE_ASK_REPORT_PATHS.contains(&path)
            && (e["effect"].as_str() != Some("read") || path == "html.preview")
            && (plan_card || self.host.caller_in_plan_mode(&caller).await)
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "plan_mode_read_only",
                format!(
                    "Tool '{path}' is blocked because this thread is in Plan mode (read-only)."
                ),
                false,
            );
        }
        // The Pool's main bot changes nothing unless this machine holds the Pool's brain: one
        // chokepoint for every non-read tool, so a new write tool is fenced without its own call.
        if brain_fenced_path(path, e)
            && let Err(refused) = self.host.brain_fence(&caller, path).await
        {
            return refused;
        }
        if path == "code.run" {
            if let Some(reason) = self.host.sandbox_gate_reason() {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "code_mode_unavailable",
                    format!("Code Mode (goat_run) is unavailable: {reason}"),
                    false,
                );
            }
            let exposed = self.host.resolve_code_mode_exposed(&grant).await;
            if !exposed {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "code_mode_disabled",
                    "Code Mode (goat_run) is not enabled for this provider session.",
                    false,
                );
            }
            let request: goat2_contracts::CodeRunRequest =
                serde_json::from_value(args).expect("decoded");
            return code_run::execute_code_run(self, breaker, grant, &caller, request).await;
        }
        // Bound to the engine when its process started; never taken from the caller's arguments.
        let screen_capable = grant.screen_capable;
        let code_mode_exposed = if path == "surface.describe" {
            self.host.resolve_code_mode_exposed(&grant).await
        } else {
            false
        };
        if path == "workspace.write" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_workspace_write(&caller, &decoded).await {
                return error.into();
            }
        }
        if matches!(
            path,
            "terminal.open"
                | "terminal.write"
                | "terminal.clear"
                | "terminal.restart"
                | "terminal.close"
        ) {
            let handle = args.get("handle").and_then(Value::as_str);
            if let Err(result) = self
                .host
                .authorize_terminal_operate(&caller, path, handle)
                .await
            {
                return result;
            }
        }
        if matches!(path, "appearance.theme_set" | "machine.color_set")
            && let Err(result) = self
                .host
                .precheck_appearance_write(&caller, path, &args)
                .await
        {
            return result;
        }
        if control_extended::is_write_path(path)
            && let Err(result) = self
                .host
                .precheck_control_extended_write(&caller, path, &args)
                .await
        {
            return result;
        }
        // storage.clean deletes only what a person approved for this exact call: the items are
        // checked against the latest scan, then the person is asked, before the key is reserved.
        // Items the scan no longer offers ask nobody here; the key then replays an earlier outcome,
        // or the handler (which checks and asks again before any deletion) refuses them.
        if path == "storage.clean" {
            let decoded = match serde_json::from_value::<api::StorageCleanArgs>(args.clone()) {
                Ok(decoded) => decoded,
                Err(err) => return invalid(e, err.to_string()),
            };
            if let Err(message) = decoded.check() {
                return invalid(e, message);
            }
            match storage_ops::approval_target(self.host.as_ref(), &decoded).await {
                Ok(None) => {}
                Ok(Some(target)) => {
                    if let Err(result) = self
                        .host
                        .authorize_control_write(&caller, path, Some(&target))
                        .await
                    {
                        return result;
                    }
                }
                Err(_) => {}
            }
        }
        if matches!(
            path,
            "environment.settings_update"
                | "provider.set_enabled"
                | "provider.update"
                | "provider.set_default"
                | "provider.check"
                | "machine.connect"
                | "machine.trust"
                | "machine.forget"
                | "machine.cordon"
                | "machine.uncordon"
                | "machine.drain"
                | "machine.complete_drain"
                | "machine.hide"
                | "machine.unhide"
                | "appearance.theme_set"
                | "machine.color_set"
        ) || control_extended::is_write_path(path)
        {
            let target = if path == "machine.trust" {
                let decoded: api::MachineTrustArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                Some(format!("{}:{}", decoded.pen_node_id, decoded.device_id))
            } else if matches!(
                path,
                "environment.settings_update"
                    | "provider.set_enabled"
                    | "provider.update"
                    | "provider.set_default"
                    | "provider.check"
            ) {
                args.get("host")
                    .and_then(Value::as_str)
                    .map(|host| format!("mcp_host:{host}"))
            } else {
                control_extended::write_gate_target(path, &args)
            };
            if let Err(result) = self
                .host
                .authorize_control_write(&caller, path, target.as_deref())
                .await
            {
                return result;
            }
        }
        if extra_dispatch::is_approval_gated_write_path(path)
            && let Err(result) = self.host.authorize_extra_write(&caller, path, &args).await
        {
            return result;
        }
        if matches!(
            path,
            "schedule.create" | "schedule.update" | "schedule.delete" | "schedule.run"
        ) {
            let (target_task_id, mutates_execution) = match path {
                "schedule.update" => {
                    let decoded: schedule::ScheduleUpdateArgs =
                        serde_json::from_value(args.clone()).expect("decoded");
                    let mutates = decoded.prompt.is_some()
                        || decoded.schedule.is_some()
                        || decoded.bind_to_current_thread.is_some()
                        || decoded.enabled == Some(true);
                    (Some(decoded.scheduled_task_id), mutates)
                }
                "schedule.delete" => {
                    let decoded: schedule::ScheduleDeleteArgs =
                        serde_json::from_value(args.clone()).expect("decoded");
                    (Some(decoded.scheduled_task_id), true)
                }
                "schedule.run" => {
                    let decoded: schedule::ScheduleRunArgs =
                        serde_json::from_value(args.clone()).expect("decoded");
                    (Some(decoded.task_id), true)
                }
                _ => (None, true),
            };
            // With host the task may live on another machine, which checks it there; a host naming
            // this machine reaches the local handler, which runs this gate again with the task id.
            let target_task_id = target_task_id.filter(|_| args.get("host").is_none());
            let machine = args.get("host").and_then(Value::as_str).map(str::to_owned);
            let gate = self.host.authorize_schedule_write(
                &caller,
                path,
                target_task_id.as_deref(),
                mutates_execution,
            );
            // A person asked to approve the write sees the machine it names.
            let gated = goat2_host_ports::remote_symmetry::with_schedule_machine(machine, gate);
            if let Err(result) = gated.await {
                return result;
            }
        }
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
                return invalid(e, "invalid fork arguments".into());
            }
            if source_id.is_some_and(|id| id.trim().is_empty() || id.encode_utf16().count() > 256) {
                return invalid(e, "invalid fork arguments".into());
            }
            if matches!(
                decoded.source_point,
                api::MergeBackSourcePoint::Checkpoint { .. }
            ) {
                return Unshipped::CheckpointFork.surface();
            }
            if let Err(error) = self.host.authorize_thread_fork(&caller, &decoded).await {
                return error.into();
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
                return invalid(e, "invalid merge arguments".into());
            }
            if matches!(
                decoded.source_point,
                api::MergeBackSourcePoint::Checkpoint { .. }
            ) {
                return Unshipped::CheckpointMergeBack.surface();
            }
            if let Err(error) = self
                .host
                .authorize_thread_merge_back(&caller, &decoded)
                .await
            {
                return error.into();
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
                return invalid(e, "invalid queued start arguments".into());
            }
            if let Err(error) = self
                .host
                .authorize_queued_run_start(&caller, &decoded)
                .await
            {
                return error.into();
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
                return invalid(e, "invalid interrupt arguments".into());
            }
            if decoded.stop_cascade && decoded.run_id.is_some() {
                return invalid(e, api::STOP_CASCADE_WITH_RUN_ID.into());
            }
            if let Err(error) = self
                .host
                .authorize_thread_interrupt(&caller, &decoded)
                .await
            {
                return error.into();
            }
        }
        if path == "thread.organize" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_thread_organize(&caller, &decoded).await {
                return error.into();
            }
        }
        if path == "thread.resend" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_thread_resend(&caller, &decoded).await {
                return error.into();
            }
        }
        if path == "worktree.cleanup" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self
                .host
                .authorize_worktree_cleanup(&caller, &decoded)
                .await
            {
                return error.into();
            }
        }
        if path == "worktree.remove" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_worktree_remove(&caller, &decoded).await {
                return error.into();
            }
        }
        if path == "project.create" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_project_create(&caller, &decoded).await {
                return error.into();
            }
        }
        if path == "project.update" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_project_update(&caller, &decoded).await {
                return error.into();
            }
        }
        if part5_ops::is_part5_path(path)
            && let Err(error) = self.host.authorize_part5(&caller, path, &args).await
        {
            return error.into();
        }
        if path == "attachment.prepare_upload" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self
                .host
                .authorize_attachment_prepare_upload(&caller, &decoded)
                .await
            {
                return error.into();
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
                return Unshipped::CrossThreadAttachment.surface();
            }
            if let Err(error) = self
                .host
                .authorize_thread_send_attachments(&caller, &decoded)
                .await
            {
                return error.into();
            }
        }
        if path == "thread.report_result" && caller.kind != goat2_contracts::ThreadKind::Worker {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "worker_only",
                "Only worker threads can report results",
                false,
            );
        }
        // Validate and authorize remote-dispatch paths before reserving any idempotency key (P1-2).
        if path == "thread.launch" {
            let decoded: api::ThreadLaunchArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_thread_launch(&caller, &decoded) {
                return err;
            }
        }
        if path == "task.create" {
            let decoded: api::TaskCreateArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_task_create(&caller, &decoded) {
                return err;
            }
        }
        if path == "thread.send" {
            let decoded: api::ThreadSendArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_thread_send(&decoded) {
                return err;
            }
        }
        if path == "origin.report" {
            let decoded: api::OriginReportArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_origin_report(&decoded) {
                return err;
            }
        }
        if path == "surface.call" {
            let (nested_path, nested_args) = match resolve_call_args(&args) {
                Ok(resolved) => resolved,
                Err(message) => return invalid(e, message),
            };
            if is_meta_path(&nested_path) {
                return invalid(
                    e,
                    "This tool cannot run inside goat_call. Call it directly.".into(),
                );
            }
            return Box::pin(self.call(breaker, grant, &nested_path, nested_args)).await;
        }
        // thread.start clamps its wait in the host (C5-41); thread.wait refuses above 60 s.
        if path == "thread.wait"
            && args
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 60000)
        {
            return invalid(e, "timeoutMs exceeds 60000".into());
        }
        // thread.send {waitForReply} waits at most 60 s too (lane goat2_mcp_reply_delivery S1).
        if path == "thread.send"
            && args
                .get("waitTimeoutMs")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 60000)
        {
            return invalid(e, "waitTimeoutMs exceeds 60000".into());
        }
        if path == "request.ask"
            && args.get("kind") == Some(&json!("decision"))
            && args
                .get("options")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
        {
            return invalid(e, "decision requires options".into());
        }
        if e.get("operation").is_some() {
            // The generic operation registry is in-memory and cannot atomically admit an
            // operation handle with a domain's own durable key settlement. Keep this
            // combination closed until a durable producer supplies that integration.
            if self.host.settles_own_key(path) {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "self_settling_operation_unavailable",
                    "Self-settling operation producers are not available",
                    false,
                );
            }
            if !matches!(self.keys(), Keys::Durable(_)) {
                return storage_failed();
            }
            if let Err(error) = self.operations.ready().await {
                return error;
            }
        }
        if path == "device.open"
            && let Err(result) = self.host.authorize_device_open(&caller).await
        {
            return result;
        }
        // A wait's key lives with its active row, and becomes reusable after it fires or is
        // cancelled. Generic MCP receipts outlive that row and would replay a stale wait.
        if path != "bot.wait_until"
            && e["idempotency"] == "key"
            && let Some(id) = args.get("clientRequestId").and_then(Value::as_str)
        {
            // S3: every answer to a keyed send, a replayed one included, passes the reply inbox (a
            // replay never reaches thread_send, so the watch a restart dropped is made again there).
            let inbox_caller = (path == "thread.send").then(|| caller.clone());
            let key = keys::key_for(caller.thread_id.as_str(), path, id);
            let result: SurfaceResult = async {
                let mut map = self.reservations.lock().await;
                if let Some((old, rx)) = map.get(&key) {
                    if old != &args {
                        return SurfaceResult::err(
                            ErrorCode::Conflict,
                            "idempotency_mismatch",
                            "Key already used with different arguments",
                            false,
                        );
                    }
                    let mut rx = rx.clone();
                    drop(map);
                    loop {
                        if let Some(result) = rx.borrow().clone() {
                            return result;
                        }
                        if rx.changed().await.is_err() {
                            return SurfaceResult::err(
                                ErrorCode::UnknownOutcome,
                                "outcome_unknown",
                                "The original call did not complete",
                                false,
                            );
                        }
                    }
                }
                // Not running in this start. The map entry goes in first (callers with this key now
                // wait on it); the store lookup, the reservation, the call and its settlement all run
                // in one detached task, so a caller that goes away can never leave a reserved key
                // behind without its call (review r3 P2).
                let (tx, mut rx) = watch::channel(None);
                map.insert(key.clone(), (args.clone(), rx.clone()));
                drop(map);
                let svc = self.clone();
                let breaker = breaker.clone();
                let path = path.to_owned();
                let active_code_cell = code_run::current_active_code_cell();
                let run_keyed = async move {
                    // An earlier start may have kept this key's outcome.
                    // One store for the whole call: the reservation and the settlement.
                    let keys = svc.keys();
                    let early = match &keys {
                        Keys::Memory => None,
                        Keys::Unavailable => Some(storage_failed()),
                        Keys::Durable(store) => {
                            let (reserve_store, k, a) = (store.clone(), key.clone(), args.clone());
                            match tokio::task::spawn_blocking(move || {
                                reserve_store.reserve(&k, &a, now_ms())
                            })
                            .await
                            {
                                Ok(Ok(keys::Found::Reserved)) => None,
                                Ok(Ok(keys::Found::Replay(result))) => Some(*result),
                                Ok(Ok(keys::Found::Mismatch)) => Some(idempotency_mismatch()),
                                Ok(Ok(keys::Found::Unknown)) => Some(outcome_unknown()),
                                // v1 storage_failed: the key could not be recorded, so nothing ran.
                                Ok(Err(_)) | Err(_) => Some(storage_failed()),
                            }
                        }
                    };
                    if let Some(answer) = early {
                        // Nothing ran in this start: the answer is the store's (or a refusal).
                        svc.reservations.lock().await.remove(&key);
                        tx.send_replace(Some(answer));
                        return;
                    }
                    let held_args = args.clone();
                    let settled = Arc::new(tokio::sync::Notify::new());
                    let (mut result, operation) = svc
                        .execute(
                            &breaker,
                            caller,
                            screen_capable,
                            code_mode_exposed,
                            &path,
                            args,
                            e,
                            Some(settled.clone()),
                        )
                        .await;
                    redact_surface_result_client_tokens(&mut result);
                    remote_mcp_policy::redact_surface_result_remote_tokens(&mut result);
                    let settle = if let Some(mut operation) = operation {
                        // Publish the accepted handle immediately; keep the durable reservation and
                        // the in-process replay until the work supplies a final observation.
                        tx.send_replace(Some(result.clone()));
                        loop {
                            if let Some(settle) = operation.borrow_and_update().settle {
                                break settle;
                            }
                            if operation.changed().await.is_err() {
                                break Settle::Unknown;
                            }
                        }
                    } else {
                        if path == "worktree.remove"
                            && matches!(&result, SurfaceResult::Error { error } if matches!(error.reason.as_str(), "busy" | "main_checkout" | "project_folder" | "unsaved_work" | "default_branch" | "in_use" | "not_a_worktree" | "not_available" | "no_active_run" | "not_allowed" | "thread_not_found"))
                        {
                            Settle::Release
                        } else {
                            settlement(&result)
                        }
                    };
                    let release = settle == Settle::Release;
                    // A domain that settles its own key does so in its own transaction with its
                    // record: it admitted its accepted answer (replayed by the store while this start
                    // runs), completed, released or marked it unknown. The router writes nothing and
                    // keeps nothing in memory: a retry reads the store, so a later settlement is never
                    // shadowed by an answer held here (P5-M review).
                    if let (true, Keys::Durable(store)) = (svc.host.settles_own_key(&path), &keys) {
                        // A call refused before the domain took the key (bad arguments, an early
                        // error) leaves this start's row running: the router settles that one as
                        // any other call; a row the domain admitted or settled is left alone
                        // (review P2).
                        let (store, k, r) = (store.clone(), key.clone(), result.clone());
                        let written = tokio::task::spawn_blocking(move || {
                            store.with_db(|db| {
                                let tx = db.transaction()?;
                                let untouched = store
                                    .state_in(&tx, &k)?
                                    .is_some_and(|row| row.this_boot && row.state == "running");
                                if untouched {
                                    match settle {
                                        Settle::Release => store.release_in(&tx, &k)?,
                                        Settle::Complete => store.complete_in(&tx, &k, &r, now_ms())?,
                                        Settle::Unknown => store.unknown_in(&tx, &k)?,
                                    }
                                }
                                tx.commit()
                            })
                        })
                        .await;
                        // Unconfirmed (the store could not be read or written): nobody hears an
                        // answer the store may not back, every waiter gets outcome_unknown, and the
                        // key keeps whatever row it has, so nothing reruns (P5-M review).
                        let answer = if matches!(written, Ok(Ok(()))) {
                            result
                        } else {
                            tracing::warn!(%path, "a keyed MCP outcome could not be confirmed");
                            outcome_unknown()
                        };
                        svc.reservations.lock().await.remove(&key);
                        tx.send_replace(Some(answer));
                        return;
                    }
                    // Settled durably before anyone hears the outcome, so a retry after a restart
                    // replays what this call did. If that write fails, the caller still gets the
                    // outcome (as v1, ToolAdmission.ts settle: logged, receipt abandoned) and the
                    // row stays running, which a later start reads as outcome_unknown.
                    let kept = match &keys {
                        Keys::Durable(store) => {
                            let (store, k, r) = (store.clone(), key.clone(), result.clone());
                            let written = tokio::task::spawn_blocking(move || match settle {
                                Settle::Release => store.release(&k),
                                Settle::Complete => store.complete(&k, &r, now_ms()),
                                Settle::Unknown => store.unknown(&k),
                            })
                            .await;
                            let written = matches!(written, Ok(Ok(())));
                            if !written {
                                tracing::warn!(%path, "a keyed MCP outcome was not recorded");
                            }
                            written
                        }
                        Keys::Memory | Keys::Unavailable => false,
                    };
                    // Released keys go; a kept outcome is served by the store from now on (memory
                    // stays bounded); otherwise the map keeps replaying it for this start.
                    if release || kept {
                        svc.reservations.lock().await.remove(&key);
                    } else if settle == Settle::Unknown {
                        // Not kept durably (memory-only, or the write failed): later retries in this
                        // start read outcome_unknown as a durable store would answer, while the
                        // callers waiting now hear the outcome (review P2).
                        let (_, unknown) = watch::channel(Some(outcome_unknown()));
                        svc.reservations
                            .lock()
                            .await
                            .insert(key.clone(), (held_args, unknown));
                    }
                    settled.notify_one();
                    if tx.borrow().is_none() {
                        tx.send_replace(Some(result));
                    }
                };
                let run_keyed = scope_spawned_caller_context(run_keyed);
                if let Some(ctx) = active_code_cell {
                    tokio::spawn(code_run::ACTIVE_CODE_CELL_CALL.scope(ctx, run_keyed));
                } else {
                    tokio::spawn(run_keyed);
                }
                loop {
                    if let Some(result) = rx.borrow().clone() {
                        return result;
                    }
                    if rx.changed().await.is_err() {
                        return SurfaceResult::err(
                            ErrorCode::UnknownOutcome,
                            "outcome_unknown",
                            "The original call did not complete",
                            false,
                        );
                    }
                }
            }
            .await;
            return match inbox_caller {
                Some(caller) => self.host.refresh_send_inbox(&caller, result).await,
                None => result,
            };
        }
        self.execute(
            breaker,
            caller,
            screen_capable,
            code_mode_exposed,
            path,
            args,
            e,
            None,
        )
        .await
        .0
    }
}
/// The machine a `machine.{cordon,uncordon,drain,complete_drain}` call names (#4438): `nodeId` and/or
/// `host`, at least one; the handler resolves `host` and checks the two name the same machine.
fn drain_target_args(node_id: Option<&str>, host: Option<&str>) -> Result<(), String> {
    if node_id.is_none() && host.is_none() {
        return Err("pass nodeId or host".into());
    }
    if let Some(id) = node_id
        && !crate::control::machine::validate_device_id(id)
    {
        return Err("invalid nodeId".into());
    }
    if let Some(host) = host {
        let trimmed = host.trim();
        if trimmed.is_empty()
            || trimmed.encode_utf16().count() > 256
            || trimmed.chars().any(char::is_control)
        {
            return Err("host must be a non-empty machine identifier".into());
        }
    }
    Ok(())
}
