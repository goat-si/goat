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
    {
        return true;
    }

    if path.starts_with("mcp_server.")
        && effect != Some("read")
        && !matches!(path, "mcp_server.list" | "mcp_server.status")
    {
        return true;
    }
    if path.starts_with("mcp.") && (effect != Some("read") || path != "mcp.events") {
        return true;
    }
    if path.starts_with("workflow.") {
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
            | "machine.hide"
            | "machine.unhide"
            | "machine.decommission"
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
            | "provider.add"
            | "provider.remove"
            | "provider.install"
            | "provider.login"
            | "provider.auth_respond"
            | "provider.logout"
            | "skill.set_enabled"
            | "bot.create"
            | "bot.update"
            | "bot.propose"
            | "project.create"
            | "project.update"
            | "project.delete"
            | "project.clone"
            | "thread.delete"
    )
}

/// 3-level scope policy gate for Remote External MCP callers (`mcp.trygoat.ai`).
///
/// Enforced on both `Service::call` and `goat_describe` availability checks:
/// - Permanent local-only control-plane paths ALWAYS fail with `local_only_control_plane`,
///   even under `mcp:full` (including `secret.list`).
/// - Every non-meta tool MUST also pass the canonical fail-closed outside-client allowlist
///   (`check_outside_client_policy`), so unlisted/future catalog tools and non-outside-client
///   paths (`device.*`, `schedule.{create,update,delete,run}`, `workspace.write`,
///   `worktree.{remove,cleanup}`, and strictly thread-bound tools) fail closed across all scopes.
/// - `mcp:read` allows ONLY allowlisted read-only tools (denying `ssh.*` and writes with `capability_denied`).
/// - `mcp:read mcp:act` allows allowlisted reads and fails closed on unapproved writes (`approval_required`).
/// - `mcp:full` allows allowlisted non-blocked tools without manual approval friction.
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

    // 3. Intersect fail-closed with the canonical outside-client allowlist so unknown/future
    //    catalog tools and non-outside-client paths (`device.*`, `schedule.{create,update,delete,run}`,
    //    `workspace.write`, `worktree.{remove,cleanup}`, strictly thread-only tools, and plain
    //    `thread.wait`) can never be exposed over Remote MCP, even under `mcp:full`.
    let client_grant = remote.scope.to_client_token_grant(&remote.grant_id);
    super::check_outside_client_policy(&client_grant, path, entry, args)?;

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
            event_bus: crate::mcp::events::global_mcp_event_bus().clone(),
            exec_approval_gate: Arc::new(crate::mcp::exec_approval_gate::McpExecApprovalGate::new()),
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
                let tools =
                    listed_tools(registry(), goat2_contracts::AgentToolListing::Core, |_| {
                        false
                    });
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
                            Ok(caller) => {
                                let switches = crate::mcp::describe::Switches::resolve(
                                    self.service.host.as_ref(), Some(&caller),
                                )
                                .await;
                                Ok((
                                    describe_with_proposals(
                                        &args,
                                        &caller,
                                        false,
                                        false,
                                        &switches,
                                    ),
                                    false,
                                ))
                            }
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

pub(super) fn redact_surface_result_remote_tokens(result: &mut SurfaceResult) {
    match result {
        SurfaceResult::Ok { value, meta, .. } => {
            redact_json_remote_tokens(value);
            if let Some(m) = meta {
                redact_json_remote_tokens(m);
            }
        }
        SurfaceResult::Error { error } => {
            if error.message.contains(crate::auth::REMOTE_MCP_TOKEN_PREFIX) {
                error.message = redact_remote_mcp_tokens(&error.message);
            }
            if let Some(details) = &mut error.details {
                redact_json_remote_tokens(details);
            }
        }
        SurfaceResult::NeedsHuman { handoff, next, .. } => {
            if handoff.title.contains(crate::auth::REMOTE_MCP_TOKEN_PREFIX) {
                handoff.title = redact_remote_mcp_tokens(&handoff.title);
            }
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
        Value::String(s) if s.contains(crate::auth::REMOTE_MCP_TOKEN_PREFIX) => {
            *s = redact_remote_mcp_tokens(s);
        }
        Value::Array(items) => {
            for item in items {
                redact_json_remote_tokens(item);
            }
        }
        Value::Object(map) => {
            let any_key_changed = map.keys().any(|key| {
                key.contains(crate::auth::REMOTE_MCP_TOKEN_PREFIX)
                    && redact_remote_mcp_tokens(key) != *key
            });
            if any_key_changed {
                let old = std::mem::take(map);
                for (key, mut entry) in old {
                    redact_json_remote_tokens(&mut entry);
                    let mut redacted_key = if key.contains(crate::auth::REMOTE_MCP_TOKEN_PREFIX) {
                        redact_remote_mcp_tokens(&key)
                    } else {
                        key
                    };
                    if map.contains_key(&redacted_key) {
                        let base = redacted_key;
                        let mut suffix = 2usize;
                        loop {
                            let candidate = format!("{base}#{suffix}");
                            if !map.contains_key(&candidate) {
                                redacted_key = candidate;
                                break;
                            }
                            suffix += 1;
                        }
                    }
                    map.insert(redacted_key, entry);
                }
            } else {
                for val in map.values_mut() {
                    redact_json_remote_tokens(val);
                }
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
            "machine.hide",
            "machine.unhide",
            "machine.decommission",
            "machine.color_set",
            "ssh.host_add",
            "ssh.host_forget",
            "ssh.host_prepare",
            "ssh.thread_launch",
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
            "thread.delete",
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

    #[test]
    fn remote_policy_intersects_outside_client_allowlist_fail_closed() {
        let disallowed_catalog_paths = [
            "device.list",
            "device.open",
            "device.close",
            "device.screenshot",
            "schedule.create",
            "schedule.update",
            "schedule.delete",
            "schedule.run",
            "workspace.write",
            "worktree.remove",
            "worktree.cleanup",
        ];

        for scope in [
            RemoteMcpScope::Read,
            RemoteMcpScope::Act,
            RemoteMcpScope::Full,
        ] {
            let caller = remote(scope);
            for path in disallowed_catalog_paths {
                let entry_val = entry(path).unwrap_or_else(|| panic!("{path} in registry"));
                assert!(
                    check_remote_external_mcp_policy(&caller, path, entry_val, None).is_err(),
                    "{path} must fail closed under Remote MCP scope {scope}"
                );
            }

            // Unknown / future tools must fail closed even when marked effect=read.
            for (fake_path, effect) in [
                ("future.read_tool", "read"),
                ("future.write_tool", "write"),
                ("unknown.unlisted", "destructive"),
            ] {
                let fake_entry = json!({ "path": fake_path, "effect": effect });
                assert!(
                    check_remote_external_mcp_policy(&caller, fake_path, &fake_entry, None)
                        .is_err(),
                    "unknown tool {fake_path} ({effect}) must fail closed under {scope}"
                );
            }
        }

        // Global registry invariant: every tool allowed by Remote MCP under ANY scope must also
        // be allowed by the canonical outside-client policy and must not be local-only control plane.
        for scope in [
            RemoteMcpScope::Read,
            RemoteMcpScope::Act,
            RemoteMcpScope::Full,
        ] {
            let caller = remote(scope);
            let client_grant = scope.to_client_token_grant(&caller.grant_id);
            for reg_entry in registry() {
                let path = reg_entry["path"].as_str().unwrap_or("");
                let effect = reg_entry["effect"].as_str();
                if check_remote_external_mcp_policy(&caller, path, reg_entry, None).is_ok() {
                    assert!(
                        !is_local_only_control_plane(path, effect),
                        "remote policy allowed local-only tool {path} under {scope}"
                    );
                    assert!(
                        super::super::check_outside_client_policy(
                            &client_grant,
                            path,
                            reg_entry,
                            None
                        )
                        .is_ok(),
                        "remote policy allowed non-outside-client tool {path} under {scope}"
                    );
                }
            }
        }

        // Legitimate outside-client tools keep working across read / act / full.
        let legit_reads = [
            "thread.list",
            "thread.read",
            "project.list",
            "mailbox.read",
            "memory.read",
            "workspace.read",
        ];
        for path in legit_reads {
            let e = entry(path).unwrap_or_else(|| panic!("{path} in registry"));
            for scope in [
                RemoteMcpScope::Read,
                RemoteMcpScope::Act,
                RemoteMcpScope::Full,
            ] {
                assert!(
                    check_remote_external_mcp_policy(&remote(scope), path, e, None).is_ok(),
                    "legitimate read {path} must remain allowed under {scope}"
                );
            }
        }
        let legit_writes = [
            "thread.send",
            "thread.organize",
            "mailbox.register",
            "memory.remember",
        ];
        for path in legit_writes {
            let e = entry(path).unwrap_or_else(|| panic!("{path} in registry"));
            assert!(
                check_remote_external_mcp_policy(&remote(RemoteMcpScope::Full), path, e, None)
                    .is_ok(),
                "legitimate write {path} must remain allowed under mcp:full"
            );
        }
    }

    #[test]
    fn redact_json_remote_tokens_scrubs_top_level_nested_and_colliding_object_keys() {
        let prefix = crate::auth::REMOTE_MCP_TOKEN_PREFIX;
        let tok_a = format!("{prefix}grt01.aaaa1111bbbb2222");
        let tok_b = format!("{prefix}grt02.cccc3333dddd4444");
        let tok_c = format!("{prefix}grt03.eeee5555ffff6666");
        let tok_nested = format!("{prefix}grt04.gggg7777hhhh8888");
        let tok_val = format!("{prefix}grt05.iiii9999jjjj0000");

        let mut payload = json!({
            tok_a.clone(): 1,
            tok_b.clone(): 2,
            tok_c.clone(): 3,
            "g2mcp_enabled": true,
            "nested": [
                {
                    tok_nested.clone(): {
                        "secret": format!("Bearer {tok_val}"),
                        "[REDACTED_G2MCP_TOKEN]": "existing",
                        tok_a.clone(): "colliding"
                    }
                }
            ]
        });

        redact_json_remote_tokens(&mut payload);

        let serialized = serde_json::to_string(&payload).expect("serialize");
        for tok in [&tok_a, &tok_b, &tok_c, &tok_nested, &tok_val] {
            assert!(
                !serialized.contains(tok),
                "leaked token in redacted JSON: {serialized}"
            );
        }
        assert_eq!(payload["g2mcp_enabled"], json!(true));
        assert_eq!(payload["[REDACTED_G2MCP_TOKEN]"], json!(1));
        assert_eq!(payload["[REDACTED_G2MCP_TOKEN]#2"], json!(2));
        assert_eq!(payload["[REDACTED_G2MCP_TOKEN]#3"], json!(3));

        let inner = &payload["nested"][0]["[REDACTED_G2MCP_TOKEN]"];
        assert_eq!(inner["secret"], json!("Bearer [REDACTED_G2MCP_TOKEN]"));
        assert_eq!(inner["[REDACTED_G2MCP_TOKEN]"], json!("existing"));
        assert_eq!(inner["[REDACTED_G2MCP_TOKEN]#2"], json!("colliding"));

        // Multi-token object key + all SurfaceResult variants (Ok/Error/NeedsHuman).
        let multi_key = format!("{tok_a}:{tok_b}");
        let mut ok_res = SurfaceResult::Ok {
            value: json!({ multi_key.clone(): tok_c.clone() }),
            meta: Some(json!({ tok_a.clone(): "meta_val" })),
            images: Vec::new(),
        };
        redact_surface_result_remote_tokens(&mut ok_res);
        let ok_json = serde_json::to_string(&ok_res).expect("serialize ok");
        for tok in [&tok_a, &tok_b, &tok_c] {
            assert!(!ok_json.contains(tok), "leaked token in Ok: {ok_json}");
        }
        if let SurfaceResult::Ok { value, meta, .. } = ok_res {
            assert_eq!(
                value["[REDACTED_G2MCP_TOKEN]:[REDACTED_G2MCP_TOKEN]"],
                json!("[REDACTED_G2MCP_TOKEN]")
            );
            assert_eq!(meta.unwrap()["[REDACTED_G2MCP_TOKEN]"], json!("meta_val"));
        }

        let mut err_res = SurfaceResult::Error {
            error: api::SurfaceError {
                code: ErrorCode::Internal,
                reason: "boom".to_owned(),
                message: format!("failed with {tok_a}"),
                retryable: false,
                details: Some(json!({ tok_b.clone(): tok_c.clone() })),
            },
        };
        redact_surface_result_remote_tokens(&mut err_res);
        let err_json = serde_json::to_string(&err_res).expect("serialize err");
        for tok in [&tok_a, &tok_b, &tok_c] {
            assert!(!err_json.contains(tok), "leaked token in Error: {err_json}");
        }

        let mut human_res = SurfaceResult::NeedsHuman {
            handoff: api::Handoff {
                handoff_id: "h1".to_owned(),
                approval: None,
                kind: "approval".to_owned(),
                title: format!("approve {tok_a}"),
                state: "pending".to_owned(),
                expires_at: None,
                target_path: "thread.send".to_owned(),
            },
            next: Some(api::NextCall {
                after: "approval".to_owned(),
                path: "thread.send".to_owned(),
                args: Some(json!({ tok_b.clone(): tok_c.clone() })),
            }),
            cell_abort: None,
        };
        redact_surface_result_remote_tokens(&mut human_res);
        let human_json = serde_json::to_string(&human_res).expect("serialize needs_human");
        for tok in [&tok_a, &tok_b, &tok_c] {
            assert!(
                !human_json.contains(tok),
                "leaked token in NeedsHuman: {human_json}"
            );
        }
    }

    #[tokio::test]
    async fn scope_spawned_caller_context_preserves_remote_and_outside_client_across_spawn() {
        let expected_remote = remote(RemoteMcpScope::Full);
        let expected_client = expected_remote
            .scope
            .to_client_token_grant(&expected_remote.grant_id);

        let (observed_remote, observed_client) = ACTIVE_REMOTE_MCP
            .scope(
                Some(expected_remote.clone()),
                ACTIVE_OUTSIDE_CLIENT.scope(Some(expected_client.clone()), async {
                    let spawned = super::super::scope_spawned_caller_context(async {
                        (
                            crate::auth::active_remote_mcp(),
                            crate::auth::active_outside_client(),
                        )
                    });
                    tokio::spawn(spawned).await.expect("spawned task completed")
                }),
            )
            .await;

        assert_eq!(observed_remote, Some(expected_remote));
        assert_eq!(observed_client, Some(expected_client));
    }
}
