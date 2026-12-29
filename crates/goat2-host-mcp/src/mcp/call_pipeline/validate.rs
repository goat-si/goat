//! Pre-authorization validation of call arguments.

use super::*;

pub(super) fn validate_args(path: &str, args: Value, e: &Value) -> Option<SurfaceResult> {
    if path == "provider.diagnose"
        && ["instanceId", "driver", "cwd", "host"].iter().any(|key| {
            args.get(*key)
                .is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
        })
    {
        return Some(invalid(e, "Invalid provider diagnosis selector".into()));
    }
    if path == "provider.diagnose" {
        for key in ["instanceId", "driver"] {
            if args
                .get(key)
                .and_then(Value::as_str)
                .is_some_and(|v| !crate::providers::valid_instance_id(v))
            {
                return Some(invalid(e, "Invalid provider selector".into()));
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
            return Some(invalid(e, "Invalid host alias".into()));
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
        return Some(invalid(e, "Invalid provider search".into()));
    }
    if path == "repo.map" {
        let a: goat2_host_ports::mcp::repo_map::RepoMapArgs =
            decode_or_invalid!(args.clone(), e, Some);
        if let Err(message) = a.validate() {
            return Some(invalid(e, message));
        }
    }
    if path == "workspace.search" {
        let a: api::WorkspaceSearchArgs = decode_or_invalid!(args.clone(), e, Some);
        if !a.valid() {
            return Some(invalid(e, "Invalid workspace search".into()));
        }
    }
    if path == "workspace.write" {
        let a: api::WorkspaceWriteArgs = decode_or_invalid!(args.clone(), e, Some);
        if !a.valid()
            || a.client_request_id.is_empty()
            || a.contents.len() > 32768
            || a.path.len() > 4096
            || a.path.trim().is_empty()
            || !workspace_path::valid_agent_relative_path(&a.path, false)
        {
            return Some(invalid(e, "Invalid workspace write".into()));
        }
    }
    if path == "workspace.read" {
        let a: api::WorkspaceReadArgs = decode_or_invalid!(args.clone(), e, Some);
        if a.path.len() > 4096
            || a.path.trim().is_empty()
            || !workspace_path::valid_agent_relative_path(&a.path, false)
            || a.max_bytes.is_some_and(|n| !(1..=32768).contains(&n))
            || a.offset.is_some_and(|n| n > 9_007_199_254_740_991)
        {
            return Some(invalid(e, "Invalid workspace path or page range".into()));
        }
    }
    if path == "workspace.list" {
        let a: api::WorkspaceListArgs = decode_or_invalid!(args.clone(), e, Some);
        if a.path
            .as_ref()
            .is_some_and(|p| p.len() > 4096 || !workspace_path::valid_agent_relative_path(p, true))
            || a.limit.is_some_and(|n| !(1..=200).contains(&n))
            || a.cursor.as_ref().is_some_and(|c| c.len() > 8192)
        {
            return Some(invalid(e, "Invalid workspace path or page range".into()));
        }
    }
    // v1's Schema length and integer checks, before any key is reserved.
    if path == "html.render"
        && let Err(message) = serde_json::from_value::<api::HtmlRenderArgs>(args.clone())
            .map_err(|err| err.to_string())
            .and_then(|a| a.check())
    {
        return Some(invalid(e, message));
    }
    if path.starts_with("operation.") {
        if !args
            .get("operationId")
            .and_then(Value::as_str)
            .is_some_and(operations::valid_id)
        {
            return Some(invalid(e, "operationId must contain 1..=4096 bytes".into()));
        }
        if path == "operation.wait"
            && args
                .get("timeoutMs")
                .is_some_and(|timeout| timeout.as_u64().is_none_or(|n| !(1..=300_000).contains(&n)))
        {
            return Some(invalid(e, "timeoutMs must be between 1 and 300000".into()));
        }
        if path == "operation.cancel"
            && args
                .get("clientRequestId")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
            return Some(invalid(e, "clientRequestId is required".into()));
        }
    }
    if path == "thread.set_model"
        && !args.get("clientRequestId").is_some_and(|v| {
            v.as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 256)
        })
    {
        return Some(invalid(e, "clientRequestId is required".into()));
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
        return Some(invalid(e, "clientRequestId is required".into()));
    }
    // v1 TrimmedNonEmptyString ids (assets.ts:139,149; chatAttachment.ts ChatAttachmentId) and
    // v1's send limits (tools.ts:80-86: message at most 120000, 1..=8 attachments), before any
    // key is reserved or the caller is resolved.
    if matches!(
        path,
        "attachment.deliver"
            | "attachment.prepare_upload"
            | "attachment.discard"
            | "thread.send_attachments"
    ) {
        let valid_id = |v: &Value| {
            v.as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 256)
        };
        if path != "attachment.discard" && !args.get("clientRequestId").is_some_and(valid_id) {
            return Some(invalid(e, "clientRequestId is required".into()));
        }
        if path == "attachment.discard" && !args.get("attachmentId").is_some_and(valid_id) {
            return Some(invalid(
                e,
                "attachmentId must be 1 to 256 characters".into(),
            ));
        }
        if path == "attachment.deliver" {
            let a: api::AttachmentDeliverArgs = decode_or_invalid!(args.clone(), e, Some);
            if !(1..=8).contains(&a.paths.len())
                || a.paths
                    .iter()
                    .any(|p| p.trim().is_empty() || p.encode_utf16().count() > 4096)
            {
                return Some(invalid(
                    e,
                    "paths must hold 1 to 8 absolute file paths".into(),
                ));
            }
        }
        if path == "thread.send_attachments" {
            let a: api::ThreadSendAttachmentsArgs = decode_or_invalid!(args.clone(), e, Some);
            let text =
                |s: &str, max: usize| !s.trim().is_empty() && s.encode_utf16().count() <= max;
            if a.thread_id.as_ref().is_some_and(|t| !text(t.as_str(), 256))
                || a.message
                    .as_ref()
                    .is_some_and(|m| m.encode_utf16().count() > 120_000)
                || !(1..=8).contains(&a.attachments.len())
                || a.attachments
                    .iter()
                    .any(|x| !text(&x.id, 256) || !text(&x.name, 255) || !text(&x.mime_type, 100))
            {
                return Some(invalid(e, "invalid attachment send arguments".into()));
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
                    v.as_str()
                        .is_none_or(|title| title.trim().is_empty() || title.chars().count() > 200)
                })
            || args.get("workspace").is_some_and(Value::is_null)
        {
            return Some(invalid(e, "invalid fork or merge arguments".into()));
        }
    }
    if path == "worktree.remove" {
        let decoded: api::WorktreeRemoveArgs = decode_or_invalid!(args.clone(), e, Some);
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
            return Some(invalid(e, "provide a key and exactly one target".into()));
        }
    }
    if path == "worktree.cleanup" {
        let decoded: api::WorktreeCleanupArgs = decode_or_invalid!(args.clone(), e, Some);
        if decoded.client_request_id.trim().is_empty() {
            return Some(invalid(e, "clientRequestId is required".into()));
        }
    }
    if path == "worktree.list"
        && args
            .get("limit")
            .and_then(Value::as_u64)
            .is_some_and(|n| !(1..=200).contains(&n))
    {
        return Some(invalid(e, "limit must be between 1 and 200".into()));
    }
    if matches!(path, "worktree.inventory" | "worktree.cleanup")
        && args.get("repo").is_some_and(|value| {
            value
                .as_str()
                .is_none_or(|p| p.trim().is_empty() || !std::path::Path::new(p).is_absolute())
        })
    {
        return Some(invalid(e, "repo must be an absolute path".into()));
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
            return Some(invalid(e, "handle must be 1 to 16384 bytes".into()));
        }
        if path == "terminal.read" {
            if args
                .get("cursor")
                .is_some_and(|v| v.as_str().is_none_or(|c| !valid_handle(c)))
            {
                return Some(invalid(e, "cursor must be 1 to 16384 bytes".into()));
            }
            if args
                .get("maxBytes")
                .is_some_and(|v| v.as_u64().is_none_or(|n| !(1..=32_768).contains(&n)))
            {
                return Some(invalid(
                    e,
                    "maxBytes must be an integer between 1 and 32768".into(),
                ));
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
            return Some(invalid(e, "clientRequestId is required".into()));
        }
        if path == "terminal.write"
            && args
                .get("data")
                .and_then(Value::as_str)
                .is_none_or(|d| d.is_empty() || d.len() > 16_384)
        {
            return Some(invalid(e, "data must be between 1 byte and 16 KiB".into()));
        }
    }
    // Validate control-plane arguments before resolving the caller, authorizing, or
    // reserving a key so disallowed settings never trigger approval popups or burn keys.
    let valid_control_key = |id: &str| !id.trim().is_empty() && id.encode_utf16().count() <= 256;
    if matches!(
        path,
        "ssh.host_prepare" | "ssh.host_add" | "ssh.host_forget"
    ) && args
        .get("clientRequestId")
        .and_then(Value::as_str)
        .is_none_or(|id| !valid_control_key(id))
    {
        return Some(invalid(e, "clientRequestId is required".into()));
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
            | "provider.use"
            | "provider.check"
            | "provider.add"
            | "provider.remove"
            | "provider.install"
            | "provider.login"
            | "provider.auth_respond"
            | "provider.logout"
    ) && let Some(host_val) = args.get("host")
        && host_val.as_str().is_none_or(|h| {
            let t = h.trim();
            t.is_empty() || t.encode_utf16().count() > 256 || t.chars().any(char::is_control)
        })
    {
        return Some(invalid(
            e,
            "host must be a non-empty machine identifier (1 to 256 characters)".into(),
        ));
    }
    match path {
        "environment.settings_read" => {
            let decoded: api::EnvironmentSettingsReadArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if let Some(keys) = &decoded.keys
                && let Err(err) = crate::control::settings::validate_read_keys(keys)
            {
                return Some((*err).into());
            }
        }
        "environment.settings_update" => {
            let decoded: api::EnvironmentSettingsUpdateArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if let Err(err) = crate::control::settings::validate_patch(&decoded.patch) {
                return Some((*err).into());
            }
        }
        "provider.set_enabled" => {
            let decoded: api::ProviderSetEnabledArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                return Some(invalid(e, "invalid instanceId".into()));
            }
        }
        "provider.update" => {
            let decoded: api::ProviderUpdateArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                return Some(invalid(e, "invalid instanceId".into()));
            }
            if let Some(message) = crate::control::provider::update_fields_error(&decoded) {
                return Some(invalid(e, message));
            }
        }
        "provider.set_default" => {
            let decoded: api::ProviderSetDefaultArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                return Some(invalid(e, "invalid instanceId".into()));
            }
            if decoded
                .model
                .as_deref()
                .is_some_and(|m| m.trim().is_empty())
            {
                return Some(invalid(e, "model must not be blank".into()));
            }
        }
        "provider.use" => {
            let decoded: api::ProviderUseArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                return Some(invalid(e, "invalid instanceId".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.driver) {
                return Some(invalid(e, "invalid driver".into()));
            }
        }
        "provider.list" => {
            let decoded: api::ProviderListArgs = decode_or_invalid!(args.clone(), e, Some);
            if decoded.all_hosts == Some(true) && decoded.host.is_some() {
                return Some(invalid(e, "allHosts cannot be combined with host".into()));
            }
        }
        "provider.check" => {
            let decoded: api::ProviderCheckArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if decoded
                .instance_id
                .as_deref()
                .is_some_and(|id| !crate::control::provider::validate_instance_id(id))
            {
                return Some(invalid(e, "invalid instanceId".into()));
            }
        }
        "provider.add" => {
            let decoded: goat2_host_ports::mcp::provider_lifecycle::ProviderAddArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if decoded
                .instance_id
                .as_deref()
                .is_some_and(|id| !crate::control::provider::validate_instance_id(id))
            {
                return Some(invalid(e, "invalid instanceId".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.driver) {
                return Some(invalid(e, "invalid driver".into()));
            }
            if decoded.driver == "acpRegistry"
                && decoded
                    .acp_agent_id
                    .as_deref()
                    .is_none_or(|a| a.trim().is_empty())
            {
                return Some(invalid(
                    e,
                    "acpAgentId is required for driver acpRegistry".into(),
                ));
            }
            // Every registry agent is its own program, so there is no next account to number.
            if decoded.driver == "acpRegistry" && decoded.instance_id.is_none() {
                return Some(invalid(
                    e,
                    "instanceId is required for driver acpRegistry".into(),
                ));
            }
        }
        "provider.remove" => {
            let decoded: goat2_host_ports::mcp::provider_lifecycle::ProviderRemoveArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                return Some(invalid(e, "invalid instanceId".into()));
            }
        }
        "provider.install" => {
            let decoded: goat2_host_ports::mcp::provider_lifecycle::ProviderInstallArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                return Some(invalid(e, "invalid instanceId".into()));
            }
            let action = decoded.action.as_deref().unwrap_or("start");
            if !matches!(action, "start" | "status" | "cancel" | "update" | "remove") {
                return Some(invalid(e, "invalid action".into()));
            }
            if action == "cancel"
                && decoded
                    .operation_id
                    .as_deref()
                    .is_none_or(|id| id.trim().is_empty())
            {
                return Some(invalid(
                    e,
                    "operationId is required when action is 'cancel'".into(),
                ));
            }
            if decoded.wait_ms.is_some_and(|ms| {
                ms > goat2_host_ports::mcp::provider_lifecycle::MAX_INSTALL_WAIT_MS
            }) {
                return Some(invalid(e, "waitMs must be at most 15000".into()));
            }
        }
        "provider.login" => {
            let decoded: goat2_host_ports::mcp::provider_lifecycle::ProviderLoginArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                return Some(invalid(e, "invalid instanceId".into()));
            }
            let action = decoded.action.as_deref().unwrap_or("start");
            if !matches!(action, "start" | "status" | "cancel") {
                return Some(invalid(e, "invalid action".into()));
            }
            if action == "cancel"
                && decoded
                    .flow_id
                    .as_deref()
                    .is_none_or(|id| id.trim().is_empty())
            {
                return Some(invalid(
                    e,
                    "flowId is required when action is 'cancel'".into(),
                ));
            }
            if let Some(h) = decoded.handoff.as_deref()
                && !matches!(h, "auto" | "browser" | "secret_input" | "aside")
            {
                return Some(invalid(e, "invalid handoff mode".into()));
            }
        }
        "provider.auth_respond" => {
            let decoded: goat2_host_ports::mcp::provider_lifecycle::ProviderAuthRespondArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                return Some(invalid(e, "invalid instanceId".into()));
            }
            if decoded.flow_id.trim().is_empty() {
                return Some(invalid(e, "flowId is required".into()));
            }
            match decoded.response_kind.as_str() {
                "browser_consent" => {
                    if !matches!(
                        decoded.browser_action.as_deref(),
                        Some("accept" | "decline")
                    ) {
                        return Some(invalid(
                            e,
                            "browserAction ('accept' or 'decline') is required for browser_consent"
                                .into(),
                        ));
                    }
                }
                "callback_secret_ref" | "terminal_secret_ref" => {
                    if decoded
                        .secret_ref
                        .as_deref()
                        .is_none_or(|s| s.trim().is_empty())
                    {
                        return Some(invalid(e, "secretRef is required".into()));
                    }
                }
                "secret_ref" => {
                    let has_single = decoded
                        .secret_ref
                        .as_deref()
                        .is_some_and(|s| !s.trim().is_empty());
                    let has_map = decoded.secret_refs.as_ref().is_some_and(|m| !m.is_empty());
                    if !has_single && !has_map {
                        return Some(invalid(
                            e,
                            "secretRef or secretRefs is required for secret_ref".into(),
                        ));
                    }
                }
                _ => return Some(invalid(e, "invalid responseKind".into())),
            }
        }
        "provider.logout" => {
            let decoded: goat2_host_ports::mcp::provider_lifecycle::ProviderLogoutArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                return Some(invalid(e, "invalid instanceId".into()));
            }
        }
        "pen.phone_pairings" => {
            let _decoded: goat2_host_ports::mcp::pen_pairing::PenPhonePairingsArgs =
                decode_or_invalid!(args.clone(), e, Some);
        }
        "pen.pair_machine" => {
            let decoded: goat2_host_ports::mcp::pen_pairing::PenPairMachineArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if let Err(msg) = goat2_host_ports::mcp::pen_pairing::validate_pair_machine(&decoded) {
                return Some(invalid(e, msg.into()));
            }
        }
        "pen.unpair_machine" => {
            let decoded: goat2_host_ports::mcp::pen_pairing::PenUnpairMachineArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if let Err(msg) = goat2_host_ports::mcp::pen_pairing::validate_unpair_machine(&decoded)
            {
                return Some(invalid(e, msg.into()));
            }
        }
        "pen.create_phone_invite" => {
            let decoded: goat2_host_ports::mcp::pen_pairing::PenCreatePhoneInviteArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if let Err(msg) =
                goat2_host_ports::mcp::pen_pairing::validate_create_phone_invite(&decoded)
            {
                return Some(invalid(e, msg.into()));
            }
        }
        "pen.answer_phone_pairing" => {
            let decoded: goat2_host_ports::mcp::pen_pairing::PenAnswerPhonePairingArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if let Err(msg) =
                goat2_host_ports::mcp::pen_pairing::validate_answer_phone_pairing(&decoded)
            {
                return Some(invalid(e, msg.into()));
            }
        }
        "pen.cancel_phone_invite" => {
            let decoded: goat2_host_ports::mcp::pen_pairing::PenCancelPhoneInviteArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if let Err(msg) =
                goat2_host_ports::mcp::pen_pairing::validate_cancel_phone_invite(&decoded)
            {
                return Some(invalid(e, msg.into()));
            }
        }
        "machine.status" => {
            let decoded: api::MachineStatusArgs = decode_or_invalid!(args.clone(), e, Some);
            if decoded
                .node_id
                .as_deref()
                .is_some_and(|id| !crate::control::machine::validate_device_id(id))
            {
                return Some(invalid(e, "invalid nodeId".into()));
            }
        }
        "machine.connect" => {
            let decoded: api::MachineConnectArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::machine::validate_device_id(&decoded.node_id) {
                return Some(invalid(e, "invalid nodeId".into()));
            }
            if decoded
                .interest
                .as_deref()
                .is_some_and(|i| crate::control::machine::parse_interest(i).is_none())
            {
                return Some(invalid(e, "invalid interest".into()));
            }
        }
        "machine.trust" => {
            let decoded: api::MachineTrustArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::machine::validate_pen_node_id(&decoded.pen_node_id) {
                return Some(invalid(e, "invalid penNodeId".into()));
            }
            if !crate::control::machine::validate_device_id(&decoded.device_id) {
                return Some(invalid(e, "invalid deviceId".into()));
            }
        }
        "machine.forget" => {
            let decoded: api::MachineForgetArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::machine::validate_device_id(&decoded.node_id) {
                return Some(invalid(e, "invalid nodeId".into()));
            }
        }
        "machine.cordon" => {
            let decoded: api::MachineCordonArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if let Err(message) =
                drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
            {
                return Some(invalid(e, message));
            }
        }
        "machine.uncordon" => {
            let decoded: api::MachineUncordonArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if let Err(message) =
                drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
            {
                return Some(invalid(e, message));
            }
        }
        "machine.drain" => {
            let decoded: api::MachineDrainArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if let Err(message) =
                drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
            {
                return Some(invalid(e, message));
            }
        }
        "machine.complete_drain" => {
            let decoded: api::MachineCompleteDrainArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if let Err(message) =
                drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
            {
                return Some(invalid(e, message));
            }
        }
        "machine.hide" | "machine.unhide" => {
            let decoded: api::MachineHideArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if !crate::control::machine::validate_device_id(&decoded.node_id) {
                return Some(invalid(e, "invalid nodeId".into()));
            }
        }
        "machine.decommission" => {
            let decoded: api::MachineDecommissionArgs = decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
            if let Err(message) =
                drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
            {
                return Some(invalid(e, message));
            }
            if decoded.abort && decoded.dry_run {
                return Some(invalid(e, "pass abort or dryRun, not both".into()));
            }
            if decoded.confirm.as_deref().is_some_and(|c| {
                c.is_empty() || c.chars().count() > 256 || c.chars().any(char::is_control)
            }) {
                return Some(invalid(e, "confirm must name the machine".into()));
            }
        }
        "machine.decommission_status" => {
            let decoded: api::MachineDecommissionStatusArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if (decoded.node_id.is_some() || decoded.host.is_some())
                && let Err(message) =
                    drain_target_args(decoded.node_id.as_deref(), decoded.host.as_deref())
            {
                return Some(invalid(e, message));
            }
        }
        "machine.placement" => {
            let decoded: api::MachinePlacementArgs = decode_or_invalid!(args.clone(), e, Some);
            for (field, val) in [
                ("platform", decoded.platform.as_deref()),
                (
                    "providerInstanceId",
                    decoded.provider_instance_id.as_deref(),
                ),
                ("driver", decoded.driver.as_deref()),
            ] {
                if val.is_some_and(|s| s.trim().is_empty()) {
                    return Some(invalid(e, format!("{field} must not be blank")));
                }
            }
        }
        "schedule.create" => {
            let decoded: schedule::ScheduleCreateArgs = decode_or_invalid!(args.clone(), e, Some);
            if let Err(message) = schedule::validate_create(&decoded) {
                return Some(invalid(e, message));
            }
        }
        "schedule.list" => {
            let decoded: schedule::ScheduleListArgs = decode_or_invalid!(args.clone(), e, Some);
            if let Err(message) = schedule::validate_list(&decoded) {
                return Some(invalid(e, message));
            }
        }
        "schedule.update" => {
            let decoded: schedule::ScheduleUpdateArgs = decode_or_invalid!(args.clone(), e, Some);
            if let Err(message) = schedule::validate_update(&decoded) {
                return Some(invalid(e, message));
            }
        }
        "schedule.delete" => {
            let decoded: schedule::ScheduleDeleteArgs = decode_or_invalid!(args.clone(), e, Some);
            if let Err(message) = schedule::validate_delete(&decoded) {
                return Some(invalid(e, message));
            }
        }
        "schedule.run" => {
            let decoded: schedule::ScheduleRunArgs = decode_or_invalid!(args.clone(), e, Some);
            if let Err(message) = schedule::validate_run(&decoded) {
                return Some(invalid(e, message));
            }
        }
        "schedule.delivery_list" => {
            let decoded: schedule::ScheduleDeliveryListArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if let Err(message) = schedule::validate_delivery_list(&decoded) {
                return Some(invalid(e, message));
            }
        }
        "schedule.test_filter" => {
            let decoded: schedule::ScheduleTestFilterArgs =
                decode_or_invalid!(args.clone(), e, Some);
            if let Err(message) = schedule::validate_test_filter(&decoded) {
                return Some(invalid(e, message));
            }
        }
        "appearance.theme_set" => {
            let decoded: goat2_contracts::AppearanceThemeSetInput =
                decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
        }
        "machine.color_set" => {
            let decoded: goat2_contracts::MachineColorSetInput =
                decode_or_invalid!(args.clone(), e, Some);
            if !valid_control_key(&decoded.client_request_id) {
                return Some(invalid(e, "clientRequestId is required".into()));
            }
        }
        _ => {
            if let Some(err) = device_dispatch::prevalidate(path, &args, e) {
                return Some(err);
            }
            if let Some(err) = control_extended::prevalidate(path, &args, e) {
                return Some(err);
            }
        }
    }
    None
}
