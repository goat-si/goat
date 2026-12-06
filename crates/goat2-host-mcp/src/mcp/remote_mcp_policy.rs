//! Remote External MCP (`mcp.trygoat.ai`) 3-level scope policy gate and bounded JSON-RPC 2.0
//! dispatcher (`#363` / Lane M5-B).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::api::{self, ErrorCode, McpGrant, McpHost, SurfaceResult};
use crate::auth::{
    ACTIVE_OUTSIDE_CLIENT, ACTIVE_REMOTE_MCP, RemoteExternalMcp, RemoteMcpScope,
    redact_remote_mcp_tokens,
};

use super::{
    HISTORY_READ_CONCURRENCY_LIMIT, ListenSessionTracker, Service, circuit_breaker,
    describe_with_proposals, entry, invalid, is_meta_path, keys, listed_tools,
    mcp_result_max_bytes, operations, outbound, redact_surface_result_client_tokens, registry,
    resolve_call_args, tool_result_with_policy, uses_write_receipt_cap,
};

/// Maximum JSON-RPC request body accepted from `mcp.trygoat.ai` (`#363`: `<= 256 KiB`).
pub const REMOTE_MCP_MAX_REQUEST_BYTES: usize = 256 * 1024;
/// Maximum JSON-RPC response body returned to `mcp.trygoat.ai` (`#363`: `<= 8 MiB`).
pub const REMOTE_MCP_MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// Strict JSON-RPC 2.0 method allowlist permitted over Remote MCP (`#363`).
pub const REMOTE_MCP_ALLOWED_METHODS: &[&str] = &[
    "initialize",
    "notifications/initialized",
    "ping",
    "tools/list",
    "tools/call",
];

/// Returns `true` if `path` is a permanent local-only control-plane operation that MUST be
/// structurally hard-blocked across ALL 3 Remote MCP scopes (including `mcp:full`).
pub fn is_local_only_control_plane(path: &str, effect: Option<&str>) -> bool {
    if path.starts_with("account.")
        || path.starts_with("auth.")
        || path.starts_with("token.")
        || path.starts_with("client_token.")
        || path.starts_with("remote_mcp.")
        || path.starts_with("secret.")
        || path.starts_with("handoff.")
        || path.starts_with("remote_update.")
    {
        return true;
    }

    if path.starts_with("mcp_server.")
        && effect != Some("read")
        && !matches!(path, "mcp_server.list" | "mcp_server.status")
    {
        return true;
    }

    matches!(
        path,
        "machine.connect"
            | "machine.trust"
            | "machine.forget"
            | "machine.cordon"
            | "machine.uncordon"
            | "machine.drain"
            | "machine.complete_drain"
            | "machine.color_set"
            | "ssh.host_add"
            | "ssh.host_forget"
            | "ssh.host_prepare"
            | "ssh.thread_launch"
            | "environment.settings_update"
            | "appearance.theme_set"
            | "provider.set_enabled"
            | "provider.update"
            | "provider.set_default"
            | "provider.check"
            | "skill.set_enabled"
            | "bot.create"
            | "bot.update"
            | "bot.propose"
            | "project.create"
            | "project.update"
            | "project.delete"
            | "project.clone"
    )
}

fn is_strictly_thread_only_for_remote(path: &str) -> bool {
    matches!(
        path,
        "origin.report"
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
            | "thread.diff"
            | "thread.send_attachments"
            | "terminal.list"
            | "terminal.read"
            | "terminal.open"
            | "terminal.write"
            | "terminal.clear"
            | "terminal.restart"
            | "terminal.close"
            | "user.send"
            | "request.ask"
            | "decision.request"
            | "decision.list"
            | "decision.read"
            | "decision.answer"
            | "decision.escalate"
            | "computer_use.request"
            | "computer_use.update"
            | "screen.run"
            | "code.run"
            | "html.preview"
            | "html.list"
            | "html.render"
            | "bot.notes_read"
            | "bot.notes_change"
            | "bot.proposals"
            | "review_findings.record"
            | "review_findings.export"
            | "pull_request.watch"
            | "pull_request.unwatch"
            | "pull_request.link"
            | "worktree.handoff"
            | "worktree.status"
            | "queue.promote_to_steer"
            | "queue.edit"
            | "queue.cancel"
            | "queue.reorder"
            | "queue.resume"
            | "queued_run.start"
            | "operation.read"
            | "operation.wait"
            | "operation.cancel"
            | "attachment.prepare_upload"
            | "attachment.pending_list"
            | "attachment.discard"
    )
}

/// 3-level scope policy gate for Remote External MCP callers (`mcp.trygoat.ai`).
///
/// Enforced on both `Service::call` and `goat_describe` availability checks:
/// - Permanent local-only control-plane paths ALWAYS fail with `local_only_control_plane`,
///   even under `mcp:full`.
/// - `mcp:read` allows ONLY read-only tools (rejecting writes with `capability_denied`).
/// - `mcp:read mcp:act` allows reads and fails closed on unapproved writes (`approval_required`).
/// - `mcp:full` allows all non-blocked, non-thread-only tools without manual approval friction.
#[allow(clippy::result_large_err)]
pub fn check_remote_external_mcp_policy(
    remote: &RemoteExternalMcp,
    path: &str,
    entry: &Value,
    args: Option<&Value>,
) -> Result<(), api::SurfaceError> {
    let effect = entry["effect"].as_str();

    // 1. Permanent Local-Only Control-Plane Hard-Block (ALL 3 levels including `mcp:full`).
    if is_local_only_control_plane(path, effect) {
        return Err(api::SurfaceError::new(
            ErrorCode::PermissionDenied,
            "local_only_control_plane",
            format!(
                "Tool '{path}' is a local-only control-plane operation and is permanently blocked over Remote MCP."
            ),
            false,
        ));
    }

    // 2. Meta discovery/dispatch tools are always callable; `surface.call` re-checks the target.
    if matches!(path, "surface.describe" | "surface.call") {
        return Ok(());
    }

    // 3. Strictly thread-bound tools cannot run without a live GOAT thread context.
    if is_strictly_thread_only_for_remote(path) {
        return Err(api::SurfaceError::new(
            ErrorCode::Unauthenticated,
            "thread_credential_required",
            format!("Tool '{path}' requires a live GOAT thread credential."),
            false,
        ));
    }

    // `thread.wait` from outside a thread only waits for reply delivery.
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
            "thread.wait from outside a GOAT thread waits only for a reply: pass afterSeq, inputId, or returnReply.",
            false,
        ));
    }

    let is_read = effect == Some("read");

    match remote.scope {
        RemoteMcpScope::Read => {
            if path.starts_with("ssh.") {
                return Err(api::SurfaceError::new(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "SSH tools are denied for read-only Remote MCP grants (mcp:read).",
                    false,
                ));
            }
            if !is_read {
                return Err(api::SurfaceError::new(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    format!(
                        "Tool '{path}' mutates state and is denied under read-only Remote MCP scope (mcp:read)."
                    ),
                    false,
                ));
            }
            Ok(())
        }
        RemoteMcpScope::Act => {
            if is_read {
                return Ok(());
            }
            Err(api::SurfaceError::new(
                ErrorCode::PermissionDenied,
                "approval_required",
                format!(
                    "Tool '{path}' requires explicit owner approval under Remote MCP scope (mcp:read mcp:act) and fails closed without an approved action."
                ),
                false,
            ))
        }
        RemoteMcpScope::Full => Ok(()),
    }
}

/// Reusable bounded JSON-RPC 2.0 dispatcher backed by `goat2-host-mcp`'s `Service`.
#[derive(Clone)]
pub struct RemoteMcpDispatcher {
    service: Service,
    breaker: circuit_breaker::McpCircuitBreaker,
}

impl RemoteMcpDispatcher {
    pub fn new(host: Arc<dyn McpHost>) -> Self {
        let own_keys = match host.keys() {
            Some(_) => keys::Keys::Memory,
            None => keys::open_handle(host.data_dir()).0,
        };
        let service = Service {
            host: host.clone(),
            reservations: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            own_keys,
            operations: operations::OperationRegistry::new(host.data_dir()),
            history_reads: Arc::new(tokio::sync::Semaphore::new(HISTORY_READ_CONCURRENCY_LIMIT)),
            listen_sessions: Arc::new(ListenSessionTracker::default()),
            #[cfg(test)]
            producer_entry: None,
        };
        Self {
            service,
            breaker: circuit_breaker::McpCircuitBreaker::with_default_config(),
        }
    }

    /// Dispatch a single JSON-RPC 2.0 request envelope received from `mcp.trygoat.ai` under the
    /// verified [`RemoteExternalMcp`] caller scope.
    pub async fn dispatch_jsonrpc(&self, remote: RemoteExternalMcp, body: &[u8]) -> (u16, Value) {
        if body.len() > REMOTE_MCP_MAX_REQUEST_BYTES {
            return (
                413,
                jsonrpc_error(
                    Value::Null,
                    -32600,
                    "Request body exceeds the 256 KiB Remote MCP limit.",
                ),
            );
        }

        let req: Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(_) => {
                return (
                    400,
                    jsonrpc_error(Value::Null, -32700, "Invalid JSON-RPC request body."),
                );
            }
        };

        let Some(obj) = req.as_object() else {
            return (
                400,
                jsonrpc_error(Value::Null, -32600, "JSON-RPC payload must be an object."),
            );
        };

        let id = obj.get("id").cloned().unwrap_or(Value::Null);
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return (
                400,
                jsonrpc_error(id, -32600, "Only JSON-RPC 2.0 requests are supported."),
            );
        }

        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return (
                400,
                jsonrpc_error(id, -32600, "JSON-RPC request is missing a string method."),
            );
        };

        if !REMOTE_MCP_ALLOWED_METHODS.contains(&method) {
            return (
                403,
                jsonrpc_error(
                    id,
                    -32601,
                    format!("Method '{method}' is not allowed over Remote MCP."),
                ),
            );
        }

        let (status, response) = match method {
            "initialize" => {
                let requested_version = obj
                    .get("params")
                    .and_then(|p| p.get("protocolVersion"))
                    .and_then(Value::as_str)
                    .filter(|v| !v.trim().is_empty())
                    .unwrap_or("2025-03-26");
                (
                    200,
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": requested_version,
                            "capabilities": {
                                "tools": {}
                            },
                            "serverInfo": {
                                "name": "goat2-host",
                                "version": env!("CARGO_PKG_VERSION")
                            }
                        }
                    }),
                )
            }
            "notifications/initialized" => (202, json!({})),
            "ping" => (
                200,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {}
                }),
            ),
            "tools/list" => {
                let tools = listed_tools(registry());
                (
                    200,
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": tools
                        }
                    }),
                )
            }
            "tools/call" => {
                self.dispatch_tools_call(remote, id, obj.get("params"))
                    .await
            }
            _ => unreachable!("method allowlist checked above"),
        };

        enforce_response_cap(status, response)
    }

    async fn dispatch_tools_call(
        &self,
        remote: RemoteExternalMcp,
        id: Value,
        params: Option<&Value>,
    ) -> (u16, Value) {
        let Some(params_obj) = params.and_then(Value::as_object) else {
            return (
                400,
                jsonrpc_error(id, -32602, "tools/call requires an object params payload."),
            );
        };
        let Some(tool_name) = params_obj.get("name").and_then(Value::as_str) else {
            return (
                400,
                jsonrpc_error(id, -32602, "tools/call params must include a tool name."),
            );
        };
        let args = params_obj
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));
        if !args.is_object() {
            return (
                400,
                jsonrpc_error(id, -32602, "tools/call arguments must be a JSON object."),
            );
        }

        let client_grant = remote.scope.to_client_token_grant(&remote.grant_id);
        let grant = McpGrant::outside_client(client_grant.clone());
        let max_bytes = mcp_result_max_bytes(grant.driver_kind.as_deref());

        let path = entry(tool_name).and_then(|e| e["path"].as_str());
        let is_turn_diff = path == Some("thread.turn_diff")
            || (path == Some("surface.call")
                && resolve_call_args(&args).is_ok_and(|(p, _)| {
                    entry(&p).is_some_and(|e| e["path"] == "thread.turn_diff")
                }));
        let is_host_status = path == Some("host.status")
            || (path == Some("surface.call")
                && resolve_call_args(&args)
                    .is_ok_and(|(p, _)| entry(&p).is_some_and(|e| e["path"] == "host.status")));

        let dispatched = ACTIVE_REMOTE_MCP
            .scope(
                Some(remote),
                ACTIVE_OUTSIDE_CLIENT.scope(Some(client_grant), async {
                    match path {
                        Some("surface.describe") => match self.service.host.caller(&grant).await {
                            Ok(caller) => Ok((
                                describe_with_proposals(
                                    &args,
                                    &caller,
                                    false,
                                    false,
                                    self.service.host.bot_proposals_enabled(),
                                ),
                                false,
                            )),
                            Err(err) => Ok((err.into(), false)),
                        },
                        Some("surface.call") => match resolve_call_args(&args) {
                            Ok((target_path, target_args)) => {
                                if is_meta_path(&target_path) {
                                    Ok((
                                        invalid(
                                            entry("surface.call")
                                                .expect("registry has surface.call"),
                                            "This tool cannot run inside goat_call. Call it directly."
                                                .into(),
                                        ),
                                        false,
                                    ))
                                } else {
                                    let is_write = uses_write_receipt_cap(entry(&target_path));
                                    let res = self
                                        .service
                                        .call(&self.breaker, grant, &target_path, target_args)
                                        .await;
                                    Ok((res, is_write))
                                }
                            }
                            Err(message) => Ok((
                                invalid(
                                    entry("surface.call").expect("registry has surface.call"),
                                    message,
                                ),
                                false,
                            )),
                        },
                        Some(direct_path) => {
                            let is_write = uses_write_receipt_cap(entry(direct_path));
                            let res = self
                                .service
                                .call(&self.breaker, grant, direct_path, args)
                                .await;
                            Ok((res, is_write))
                        }
                        None => Err(format!("Unknown tool '{tool_name}'.")),
                    }
                }),
            )
            .await;

        let (mut result, is_write) = match dispatched {
            Ok(pair) => pair,
            Err(message) => {
                return (200, jsonrpc_error(id, -32602, message));
            }
        };

        redact_surface_result_client_tokens(&mut result);
        redact_surface_result_remote_tokens(&mut result);
        if is_turn_diff {
            outbound::clip_turn_diff(&mut result, max_bytes);
        }
        if is_host_status {
            outbound::compact_host_status(&mut result, max_bytes);
        }

        match tool_result_with_policy(result, max_bytes, is_write) {
            Ok(call_result) => (
                200,
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": call_result
                }),
            ),
            Err(err) => (
                200,
                jsonrpc_error(id, err.code.0 as i64, err.message.as_ref()),
            ),
        }
    }
}

fn redact_surface_result_remote_tokens(result: &mut SurfaceResult) {
    match result {
        SurfaceResult::Ok { value, meta, .. } => {
            redact_json_remote_tokens(value);
            if let Some(m) = meta {
                redact_json_remote_tokens(m);
            }
        }
        SurfaceResult::Error { error } => {
            error.message = redact_remote_mcp_tokens(&error.message);
            if let Some(details) = &mut error.details {
                redact_json_remote_tokens(details);
            }
        }
        SurfaceResult::NeedsHuman { handoff, next, .. } => {
            handoff.title = redact_remote_mcp_tokens(&handoff.title);
            if let Some(next_call) = next
                && let Some(args) = &mut next_call.args
            {
                redact_json_remote_tokens(args);
            }
        }
    }
}

fn redact_json_remote_tokens(value: &mut Value) {
    match value {
        Value::String(s) => *s = redact_remote_mcp_tokens(s),
        Value::Array(items) => {
            for item in items {
                redact_json_remote_tokens(item);
            }
        }
        Value::Object(map) => {
            for val in map.values_mut() {
                redact_json_remote_tokens(val);
            }
        }
        _ => {}
    }
}

fn jsonrpc_error(id: Value, code: i64, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": redact_remote_mcp_tokens(&message.into())
        }
    })
}

fn enforce_response_cap(status: u16, response: Value) -> (u16, Value) {
    let encoded_len = serde_json::to_vec(&response)
        .map(|b| b.len())
        .unwrap_or(REMOTE_MCP_MAX_RESPONSE_BYTES + 1);
    if encoded_len > REMOTE_MCP_MAX_RESPONSE_BYTES {
        let id = response.get("id").cloned().unwrap_or(Value::Null);
        return (
            502,
            jsonrpc_error(
                id,
                -32603,
                "Response payload exceeded the 8 MiB Remote MCP limit.",
            ),
        );
    }
    (status, response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn remote(scope: RemoteMcpScope) -> RemoteExternalMcp {
        RemoteExternalMcp {
            grant_id: "grt_test_01".to_owned(),
            scope,
        }
    }

    #[test]
    fn permanent_local_only_control_plane_hard_blocked_even_for_mcp_full() {
        let blocked_paths = [
            "account.status",
            "account.logout",
            "auth.create_token",
            "token.revoke",
            "remote_mcp.settings",
            "secret.list",
            "secret.read",
            "handoff.create",
            "machine.connect",
            "machine.trust",
            "machine.forget",
            "machine.cordon",
            "machine.uncordon",
            "machine.drain",
            "machine.complete_drain",
            "machine.color_set",
            "ssh.host_add",
            "ssh.host_forget",
            "ssh.host_prepare",
            "ssh.thread_launch",
            "remote_update.apply_staged_restart",
            "environment.settings_update",
            "appearance.theme_set",
            "provider.set_enabled",
            "provider.update",
            "provider.set_default",
            "provider.check",
            "skill.set_enabled",
            "bot.create",
            "bot.update",
            "project.create",
            "project.update",
            "project.delete",
            "project.clone",
            "mcp_server.add",
        ];

        for scope in [
            RemoteMcpScope::Read,
            RemoteMcpScope::Act,
            RemoteMcpScope::Full,
        ] {
            let caller = remote(scope);
            for path in blocked_paths {
                let entry_val = entry(path)
                    .cloned()
                    .unwrap_or_else(|| json!({"path": path, "effect": "write"}));
                let err = check_remote_external_mcp_policy(&caller, path, &entry_val, None)
                    .expect_err(&format!("{path} must be blocked for {scope}"));
                assert_eq!(err.code, ErrorCode::PermissionDenied);
                assert_eq!(
                    err.reason, "local_only_control_plane",
                    "path {path} under {scope} returned unexpected reason {}",
                    err.reason
                );
            }
        }
    }

    #[test]
    fn scope_levels_gate_reads_and_writes_correctly() {
        let read_entry = entry("thread.list").expect("thread.list in registry");
        let write_entry = entry("thread.send").expect("thread.send in registry");
        let mem_write = entry("memory.remember").expect("memory.remember in registry");

        // mcp:read allows reads, blocks writes with capability_denied
        let read_caller = remote(RemoteMcpScope::Read);
        assert!(
            check_remote_external_mcp_policy(&read_caller, "thread.list", read_entry, None).is_ok()
        );
        let err = check_remote_external_mcp_policy(&read_caller, "thread.send", write_entry, None)
            .expect_err("mcp:read must deny thread.send");
        assert_eq!(err.code, ErrorCode::PermissionDenied);
        assert_eq!(err.reason, "capability_denied");

        // mcp:read mcp:act allows reads, fails closed on unapproved writes with approval_required
        let act_caller = remote(RemoteMcpScope::Act);
        assert!(
            check_remote_external_mcp_policy(&act_caller, "thread.list", read_entry, None).is_ok()
        );
        let err = check_remote_external_mcp_policy(&act_caller, "thread.send", write_entry, None)
            .expect_err("mcp:read mcp:act must fail closed on unapproved write");
        assert_eq!(err.code, ErrorCode::PermissionDenied);
        assert_eq!(err.reason, "approval_required");

        // mcp:full allows non-blocked reads and writes without approval friction
        let full_caller = remote(RemoteMcpScope::Full);
        assert!(
            check_remote_external_mcp_policy(&full_caller, "thread.list", read_entry, None).is_ok()
        );
        assert!(
            check_remote_external_mcp_policy(&full_caller, "thread.send", write_entry, None)
                .is_ok()
        );
        assert!(
            check_remote_external_mcp_policy(&full_caller, "memory.remember", mem_write, None)
                .is_ok()
        );
    }

    #[test]
    fn ssh_read_denied_under_mcp_read_but_allowed_under_act_and_full() {
        let ssh_list = entry("ssh.host_list").expect("ssh.host_list in registry");
        let err = check_remote_external_mcp_policy(
            &remote(RemoteMcpScope::Read),
            "ssh.host_list",
            ssh_list,
            None,
        )
        .expect_err("ssh.host_list denied for mcp:read");
        assert_eq!(err.reason, "capability_denied");

        assert!(
            check_remote_external_mcp_policy(
                &remote(RemoteMcpScope::Act),
                "ssh.host_list",
                ssh_list,
                None,
            )
            .is_ok()
        );
        assert!(
            check_remote_external_mcp_policy(
                &remote(RemoteMcpScope::Full),
                "ssh.host_list",
                ssh_list,
                None,
            )
            .is_ok()
        );
    }
}
