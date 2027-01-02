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
    resolve_call_args, uses_write_receipt_cap,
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
        || path.starts_with("pen.")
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
            | "provider.use"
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
            | "thread.delete_finished"
    )
}

/// 3-level scope policy gate for Remote External MCP callers (`mcp.trygoat.ai`).
///
/// Enforced on both `Service::call` and `goat_describe` availability checks:
/// - Permanent local-only control-plane paths ALWAYS fail with `local_only_control_plane`,
///   even under `mcp:full` (including `secret.list` and `secret.fetch`).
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
            private_threads: Default::default(),
            #[cfg(test)]
            producer_entry: None,
        };
        Self {
            service,
            breaker: circuit_breaker::McpCircuitBreaker::with_default_config(),
        }
    }

    /// Dispatch a single JSON-RPC 2.0 request envelope received from `mcp.trygoat.ai` under the
    /// verified [`RemoteExternalMcp`] caller scope, recording allowlisted metadata to the
    /// owner-only remote invocation audit log (`<data_dir>/audit/remote-calls.jsonl`).
    pub async fn dispatch_jsonrpc(&self, remote: RemoteExternalMcp, body: &[u8]) -> (u16, Value) {
        let caller_node_id = format!("grant:{}", remote.grant_id);
        let caller_role = remote.scope.as_str().to_owned();
        let (action, target_thread_id, target_project_id) = extract_remote_mcp_audit_meta(body);

        let (status, response) = self.dispatch_jsonrpc_inner(remote, body).await;

        if let Some(data_dir) = self.service.host.data_dir() {
            let (outcome, error_code) = classify_remote_mcp_outcome(status, &response);
            goat2_host_kit::remote_audit::record_remote_audit_best_effort(
                &data_dir,
                goat2_host_kit::remote_audit::RemoteAuditInput {
                    surface: goat2_host_kit::remote_audit::RemoteAuditSurface::RemoteMcp,
                    caller_node_id,
                    caller_role,
                    action,
                    target_thread_id,
                    target_project_id,
                    outcome,
                    error_code,
                },
            );
        }

        (status, response)
    }

    async fn dispatch_jsonrpc_inner(&self, remote: RemoteExternalMcp, body: &[u8]) -> (u16, Value) {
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
                if let Some(name) = obj
                    .get("params")
                    .and_then(|p| p.pointer("/clientInfo/name"))
                    .and_then(Value::as_str)
                {
                    let client = remote.scope.to_client_token_grant(&remote.grant_id);
                    let grant = McpGrant::outside_client(client);
                    self.service
                        .host
                        .record_mcp_initialize(&grant, Some(name), false);
                }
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
        let (tool_name, args) = goat2_host_ports::mcp::goat_apps::one_path(tool_name, args);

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
        let is_scheduler_status = path == Some("scheduler.status")
            || (path == Some("surface.call")
                && resolve_call_args(&args).is_ok_and(|(p, _)| {
                    entry(&p).is_some_and(|e| e["path"] == "scheduler.status")
                }));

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
        if is_scheduler_status {
            outbound::compact_scheduler_status(&mut result, max_bytes);
        }

        let host = self.service.host.as_ref();
        let redact = |value: &mut Value| host.redact_untrusted_value(value);
        match outbound::tool_result_saving(result, max_bytes, is_write, redact, |_| None) {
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

/// Hides every remote client token in the answer of path, except those its own step just made.
pub(super) fn redact_answer_remote_tokens(path: &str, result: &mut SurfaceResult) {
    let made = new_remote_tokens(path, result);
    redact_surface_result_remote_tokens(result);
    if let SurfaceResult::Ok { value, .. } = result {
        for (step, token) in made {
            value["steps"][step]["result"]["fleetRouting"]["token"] = token;
        }
    }
}

/// The token of each remote client a control.run made, by step. Nothing shows it again, so this answer keeps it. A code
/// cell writes its answers to a journal, so there it stays hidden.
fn new_remote_tokens(path: &str, result: &SurfaceResult) -> Vec<(usize, Value)> {
    let SurfaceResult::Ok { value, .. } = result else {
        return Vec::new();
    };
    if path != "control.run" || super::code_run::current_active_code_cell().is_some() {
        return Vec::new();
    }
    let steps = value["steps"].as_array().into_iter().flatten().enumerate();
    steps
        .filter(|(_, step)| step["control"] == "fleet_routing")
        .filter_map(|(at, step)| Some((at, step.pointer("/result/fleetRouting/token")?.clone())))
        .filter(|(_, token)| token.is_string())
        .collect()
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

/// Extract ONLY allowlisted metadata (`action`, optional `threadId`, optional `projectId`) from a
/// Remote MCP JSON-RPC request body; never reads or retains prompt text, secrets, or raw args.
fn extract_remote_mcp_audit_meta(body: &[u8]) -> (String, Option<String>, Option<String>) {
    if body.len() > REMOTE_MCP_MAX_REQUEST_BYTES {
        return ("payload_too_large".to_owned(), None, None);
    }
    let Ok(Value::Object(obj)) = serde_json::from_slice::<Value>(body) else {
        return ("invalid_json".to_owned(), None, None);
    };
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return ("missing_method".to_owned(), None, None);
    };
    if method != "tools/call" {
        let safe_method = goat2_host_kit::remote_audit::sanitize_audit_identifier(method, 64)
            .unwrap_or_else(|| "unknown_method".to_owned());
        return (safe_method, None, None);
    }
    let Some(params) = obj.get("params").and_then(Value::as_object) else {
        return ("tools/call".to_owned(), None, None);
    };
    let tool_name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let args = params.get("arguments");
    let resolved_entry = entry(tool_name).and_then(|e| e["path"].as_str());
    let (resolved_path, effective_args) = if resolved_entry == Some("surface.call")
        && let Some(arg_val) = args
        && let Ok((target_path, target_args)) = resolve_call_args(arg_val)
    {
        let canonical = entry(&target_path)
            .and_then(|e| e["path"].as_str())
            .map(str::to_owned)
            .unwrap_or(target_path);
        (canonical, Some(target_args))
    } else {
        (
            resolved_entry.unwrap_or(tool_name).to_owned(),
            args.cloned(),
        )
    };
    let action = match goat2_host_kit::remote_audit::sanitize_audit_identifier(&resolved_path, 96) {
        Some(path) => format!("tools/call:{path}"),
        None => "tools/call".to_owned(),
    };
    let thread_id = effective_args
        .as_ref()
        .and_then(|v| goat2_host_kit::remote_audit::extract_safe_json_id(v, "threadId"));
    let project_id = effective_args
        .as_ref()
        .and_then(|v| goat2_host_kit::remote_audit::extract_safe_json_id(v, "projectId"));
    (action, thread_id, project_id)
}

/// Classify a Remote MCP JSON-RPC HTTP response accurately, including HTTP 200 `tools/call`
/// responses whose `result.isError == true` encodes a policy denial.
fn classify_remote_mcp_outcome(
    status: u16,
    response: &Value,
) -> (
    goat2_host_kit::remote_audit::RemoteAuditOutcome,
    Option<String>,
) {
    use goat2_host_kit::remote_audit::RemoteAuditOutcome;

    if let Some(err) = response.get("error") {
        let code = err
            .get("code")
            .and_then(Value::as_i64)
            .map(|c| format!("jsonrpc_{c}"));
        let outcome = if status == 401 || status == 403 {
            RemoteAuditOutcome::Denied
        } else if status == 504 {
            RemoteAuditOutcome::Timeout
        } else {
            RemoteAuditOutcome::Error
        };
        return (outcome, code.or_else(|| Some(format!("http_{status}"))));
    }
    if let Some(result) = response.get("result")
        && result.get("isError").and_then(Value::as_bool) == Some(true)
    {
        let structured_err = result
            .get("structuredContent")
            .and_then(|sc| sc.get("error"));
        let err_code_str = structured_err
            .and_then(|e| e.get("code"))
            .and_then(Value::as_str);
        let reason_str = structured_err
            .and_then(|e| e.get("reason"))
            .and_then(Value::as_str);
        let is_denied = err_code_str == Some("permission_denied")
            || matches!(
                reason_str,
                Some(
                    "local_only_control_plane"
                        | "capability_denied"
                        | "approval_required"
                        | "not_allowed"
                        | "permission_denied"
                )
            );
        let outcome = if is_denied {
            RemoteAuditOutcome::Denied
        } else {
            RemoteAuditOutcome::Error
        };
        let label = reason_str
            .or(err_code_str)
            .unwrap_or("tool_error")
            .to_owned();
        return (outcome, Some(label));
    }
    if (200..300).contains(&status) {
        (RemoteAuditOutcome::Ok, None)
    } else if status == 401 || status == 403 {
        (RemoteAuditOutcome::Denied, Some(format!("http_{status}")))
    } else if status == 504 {
        (RemoteAuditOutcome::Timeout, Some("timeout".to_owned()))
    } else {
        (RemoteAuditOutcome::Error, Some(format!("http_{status}")))
    }
}

#[cfg(test)]
#[path = "remote_mcp_policy_tests.rs"]
mod tests;
