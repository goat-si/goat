//! The circuit-breaker guard around MCP calls: target keys, trip rules and guarded runs;
//! moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

#[derive(Clone)]
pub(super) struct CircuitGuardedService {
    pub(super) inner: Service,
    pub(super) breaker: circuit_breaker::McpCircuitBreaker,
}

fn sanitize_circuit_target(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn is_local_host_alias(target: &str) -> bool {
    matches!(target, "local" | "localhost" | "self" | "127.0.0.1" | "::1")
}

fn extract_remote_host_target(args: &Value) -> Option<String> {
    let raw = args
        .get("host")
        .and_then(Value::as_str)
        .or_else(|| {
            args.get("target")
                .and_then(|t| t.get("host"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            args.get("machine")
                .and_then(|m| m.get("nodeId").or_else(|| m.get("name")))
                .and_then(Value::as_str)
        })?;
    let target = sanitize_circuit_target(raw)?;
    if is_local_host_alias(&target) {
        return None;
    }
    Some(target)
}

/// Derive a deterministic `(provider, tool)` circuit key ONLY for remote / external-routed MCP
/// calls, returning `None` for all local GOAT MCP tools (`screen.run`, local `thread.*`,
/// local `task.*`, `memory.*`, `workspace.*`, `worktree.*`, `operation.*`, `surface.*`, etc.).
///
/// Target identifiers are strictly normalized and bounded so malformed caller arguments cannot
/// pollute the circuit breaker table.
pub(crate) fn circuit_key_for_call(
    path: &str,
    args: &Value,
) -> Option<circuit_breaker::CircuitKey> {
    // Remote-host-routable paths: guarded ONLY when routing to an explicit remote host target.
    if matches!(
        path,
        "thread.launch"
            | "thread.read"
            | "thread.send"
            | "thread.status"
            | "thread.list"
            | "thread.search"
            | "thread.wait"
            | "thread.unwatch"
            | "thread.interrupt"
            | "thread.stop"
            | "thread.organize"
            | "thread.set_model"
            | "thread.resend"
            | "task.create"
            | "task.read"
            | "task.cancel"
            | "artifact.pull"
            | "artifact.push"
            | "host.status"
            | "host.diagnostics"
            | "environment.usage"
            | "environment.settings_read"
            | "environment.settings_update"
            | "provider.list"
            | "provider.diagnose"
            | "provider.addable_list"
            | "provider.set_enabled"
            | "provider.update"
            | "provider.set_default"
            | "provider.use"
            | "provider.add"
            | "provider.remove"
            | "provider.install"
            | "provider.login"
            | "provider.auth_respond"
            | "provider.logout"
    ) {
        let remote = extract_remote_host_target(args)?;
        return Some(circuit_breaker::CircuitKey::new(
            format!("remote:{remote}"),
            path,
        ));
    }

    // Remote SSH commands targeting an external host.
    if matches!(
        path,
        "ssh.thread_launch" | "ssh.host_status" | "ssh.host_prepare" | "ssh.host_add"
    ) {
        let target = args
            .get("host")
            .and_then(Value::as_str)
            .and_then(sanitize_circuit_target)
            .filter(|t| !is_local_host_alias(t))?;
        return Some(circuit_breaker::CircuitKey::new(
            format!("ssh:{target}"),
            path,
        ));
    }

    // External cloud machine operations: guard only when scoped to a specific target.
    if path.starts_with("cloud_machine.") {
        let target = args
            .get("host")
            .or_else(|| args.get("machineId"))
            .or_else(|| args.get("name"))
            .and_then(Value::as_str)
            .and_then(sanitize_circuit_target)?;
        return Some(circuit_breaker::CircuitKey::new(
            format!("cloud:{target}"),
            path,
        ));
    }

    // Remote peer connection attempts.
    if path == "machine.connect" {
        let target = args
            .get("nodeId")
            .and_then(Value::as_str)
            .and_then(sanitize_circuit_target)?;
        return Some(circuit_breaker::CircuitKey::new(
            format!("machine:{target}"),
            path,
        ));
    }

    // External provider health/catalog check: isolate remote targets by host (+ optional instanceId),
    // and guard local checks only when scoped to a specific instanceId.
    if path == "provider.check" {
        let instance = args
            .get("instanceId")
            .and_then(Value::as_str)
            .and_then(sanitize_circuit_target);
        if let Some(remote) = extract_remote_host_target(args) {
            let key = match instance {
                Some(inst) => format!("remote:{remote}:{inst}"),
                None => format!("remote:{remote}"),
            };
            return Some(circuit_breaker::CircuitKey::new(key, path));
        }
        let target = instance?;
        return Some(circuit_breaker::CircuitKey::new(target, path));
    }

    // All other paths are local host operations and must never be circuit-broken.
    None
}

/// Returns `true` ONLY when an MCP failure represents a genuine downstream transport,
/// connectivity, crash, or external-provider outage that should trip the circuit breaker.
///
/// Caller/domain errors, local timeouts (`timeout`, `wait_timeout`), script execution errors
/// (`PreviewAutomationExecutionError`), storage errors (`storage_failed`), and orchestration
/// errors NEVER trip the circuit breaker.
pub(crate) fn should_trip_circuit(result: &SurfaceResult) -> bool {
    let SurfaceResult::Error { error } = result else {
        return false;
    };
    matches!(
        error.reason.as_str(),
        "peer_unreachable"
            | "host_unreachable"
            | "host_unavailable"
            | "remote_host_unreachable"
            | "remote_hosts_unavailable"
            | "provider_unavailable"
            | "providers_unavailable"
            | "fleet_unavailable"
            | "transport_error"
            | "transfer_failed"
            | "coordinator_closed"
            | "unreachable"
            | "startup_failed"
            | "ssh_failed"
            | "catalog_sync_failed"
            | "fetch_failed"
            | "remote_init_failed"
    )
}

/// Counts a refused input against the thread's streak and says so once it repeats. The input was checked
/// again for this call, so a call that has become valid always goes through and ends the streak.
pub(super) fn check_input_loop(
    breaker: &circuit_breaker::McpCircuitBreaker,
    thread: &goat2_contracts::ThreadId,
    path: &str,
    args: &Value,
    refused: Option<SurfaceResult>,
) -> Option<SurfaceResult> {
    let loops = breaker.input_loops();
    let Some(SurfaceResult::Error { mut error }) = refused else {
        loops.input_accepted(thread.as_str());
        return refused;
    };
    if let Some(blocked) = loops.input_failed(thread.as_str(), path, args, &error.message) {
        error.message = blocked;
        error.retryable = false;
    }
    Some(SurfaceResult::Error { error })
}

pub(super) fn circuit_open_result(err: circuit_breaker::CircuitOpenError) -> SurfaceResult {
    let mut surface = api::SurfaceError::new(
        ErrorCode::Unavailable,
        circuit_breaker::CIRCUIT_OPEN_ERROR_CODE,
        err.to_string(),
        true,
    );
    surface.details = Some(err.to_json_value());
    surface.into()
}

pub(super) fn settle_circuit_permit(
    permit: circuit_breaker::CircuitPermit,
    result: &SurfaceResult,
) {
    match result {
        SurfaceResult::Ok { .. } | SurfaceResult::NeedsHuman { .. } => {
            permit.record_success();
        }
        SurfaceResult::Error { .. } if should_trip_circuit(result) => {
            permit.record_failure();
        }
        SurfaceResult::Error { .. } => {
            // Caller or domain refusal (InvalidRequest, PermissionDenied, NotFound, Conflict,
            // etc.): never count against downstream health and release any half-open probe slot
            // neutrally without re-opening the circuit for another cooldown.
            permit.release_neutral();
        }
    }
}

pub(super) async fn run_guarded_call<F, Fut>(
    breaker: &circuit_breaker::McpCircuitBreaker,
    path: &str,
    args: &Value,
    call: F,
) -> SurfaceResult
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = SurfaceResult>,
{
    let permit = if let Some(key) = circuit_key_for_call(path, args) {
        match breaker.acquire(key) {
            Ok(permit) => Some(permit),
            Err(open_err) => return circuit_open_result(open_err),
        }
    } else {
        None
    };
    let result = call().await;
    if let Some(permit) = permit {
        settle_circuit_permit(permit, &result);
    }
    result
}
