//! `workflow.run` host handler: H-28 dynamic workflow OS sandbox confinement + SHA-256 TOCTOU
//! verification + 1 MiB input payload & streaming output cap.

use crate::mcp::refusal;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use goat2_host_core::sandbox::workflow_access::{
    WorkflowExtraAccess, evaluate_workflow_asks, resolve_workflow_asks,
};
use goat2_host_core::sandbox::workflow_sandbox::{
    DEFAULT_WORKFLOW_TIMEOUT_MS, WorkflowError, WorkflowNetworkMode, WorkflowResourceLimits,
    WorkflowRunRequest, WorkflowScriptSource, run_sandboxed_workflow,
};
use goat2_host_core::sandbox::{FilesystemAccessDecision, FilesystemAskOutcome, FilesystemAskRule};
use goat2_host_ports::mcp::control_extended::WorkflowRunArgs;
use goat2_host_ports::mcp::provider_lifecycle::workflow_run_gate_target_with;
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

fn resolve_allowlisted_interpreter(name: &str) -> Result<PathBuf, Box<SurfaceResult>> {
    let bin = match name {
        "sh" => "sh",
        "python3" => "python3",
        "node" => "node",
        _ => {
            return Err(Box::new(refusal::invalid_params(
                "interpreter must be 'sh', 'python3', or 'node'",
            )));
        }
    };
    let search_dirs: &[&str] = match bin {
        "sh" => &["/bin", "/usr/bin"],
        "python3" => {
            // Avoid macOS's `/usr/bin` shim for python3, which can prompt to install Xcode CLT.
            if cfg!(target_os = "macos") {
                &["/opt/homebrew/bin", "/usr/local/bin"]
            } else {
                &["/usr/bin", "/usr/local/bin"]
            }
        }
        "node" => &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"],
        _ => &[],
    };
    for dir in search_dirs {
        let candidate = Path::new(dir).join(bin);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(Box::new(refusal::unavailable(
        "workflow_sandbox_required",
        format!("allowlisted interpreter '{name}' was not found on this host"),
    )))
}

fn validate_script_path_syntax(raw: &str) -> Result<PathBuf, Box<SurfaceResult>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(Box::new(refusal::invalid_params(
            "scriptPath must be a valid non-empty path",
        )));
    }
    let raw_path = Path::new(trimmed);
    if raw_path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(Box::new(refusal::denied(
            "workflow_invalid_input",
            "scriptPath must not contain parent-directory traversal ('..')",
        )));
    }
    Ok(raw_path.to_path_buf())
}

/// The decisions about `asks` for a run in the caller's workspace, or why one can never be granted.
fn decide_asks(
    workspace_root: &Path,
    args: &WorkflowRunArgs,
    asks: &[FilesystemAskRule],
) -> Result<Vec<FilesystemAccessDecision>, Box<SurfaceResult>> {
    let write = args.allow_workspace_write.unwrap_or(false);
    let decisions = evaluate_workflow_asks(workspace_root, write, asks)
        .map_err(|err| Box::new(map_workflow_error(err)))?;
    for decision in &decisions {
        if let FilesystemAccessDecision::Deny { path, reason } = decision {
            return Err(Box::new(refusal::denied(
                "filesystem_ask_denied",
                format!("filesystemAsk {path:?}: {reason}"),
            )));
        }
    }
    Ok(decisions)
}

pub(super) fn precheck_workflow_run(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<(), Box<SurfaceResult>> {
    let decoded: WorkflowRunArgs = serde_json::from_value(args.clone())
        .map_err(|err| Box::new(refusal::invalid_params(err.to_string())))?;
    let Some(card) = host.store().card(&caller.thread_id) else {
        return Err(Box::new(refusal::not_found(
            "thread_not_found",
            "calling thread not found",
        )));
    };
    let _ = resolve_allowlisted_interpreter(&decoded.interpreter)?;
    match (&decoded.script_path, &decoded.script) {
        (Some(raw_path), None) => {
            if decoded
                .expected_sha256
                .as_deref()
                .is_none_or(|s| s.trim().is_empty())
            {
                return Err(Box::new(refusal::invalid_params(
                    "expectedSha256 is required when running scriptPath",
                )));
            }
            let _ = validate_script_path_syntax(raw_path)?;
        }
        (None, Some(script)) if !script.is_empty() => {}
        _ => {
            return Err(Box::new(refusal::invalid_params(
                "specify exactly one of scriptPath or script",
            )));
        }
    }
    if let Some(ref net) = decoded.network
        && !matches!(net.as_str(), "deny" | "loopback_only")
    {
        return Err(Box::new(refusal::invalid_params(
            "network must be 'deny' or 'loopback_only'",
        )));
    }
    if decoded
        .allow_local_ports
        .as_ref()
        .is_some_and(|ports| !ports.is_empty())
        && decoded.network.as_deref() != Some("loopback_only")
    {
        return Err(Box::new(refusal::invalid_params(
            "allowLocalPorts needs network 'loopback_only'",
        )));
    }
    // Refused here, before anyone is asked about a path that can never be granted.
    let asks = resolve_workflow_asks(decoded.filesystem_ask.as_deref().unwrap_or_default());
    decide_asks(Path::new(card.resolved_cwd()), &decoded, &asks)?;
    Ok(())
}

fn map_workflow_error(err: WorkflowError) -> SurfaceResult {
    let code = match &err {
        WorkflowError::InvalidInput(_) | WorkflowError::PayloadTooLarge { .. } => {
            ErrorCode::InvalidRequest
        }
        WorkflowError::SymlinkRejected(_)
        | WorkflowError::ScriptHashMismatch { .. }
        | WorkflowError::ToctouDetected(_)
        | WorkflowError::SandboxRequired(_) => ErrorCode::PermissionDenied,
        WorkflowError::OutputLimitExceeded { .. } => ErrorCode::ResourceExhausted,
        WorkflowError::TimedOut { .. } => ErrorCode::Timeout,
        WorkflowError::Io(_) => ErrorCode::Internal,
    };
    SurfaceResult::err(code, err.code(), err.to_string(), false)
}

pub(super) async fn handle_workflow_run(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    const PATH: &str = "workflow.run";
    let args: WorkflowRunArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return refusal::invalid_params(err.to_string()),
    };
    let Some(card) = host.store().card(&caller.thread_id) else {
        return refusal::not_found("thread_not_found", "calling thread not found");
    };
    let workspace_root = PathBuf::from(card.resolved_cwd());
    let interpreter = match resolve_allowlisted_interpreter(&args.interpreter) {
        Ok(p) => p,
        Err(res) => return *res,
    };
    let script = match (&args.script_path, &args.script) {
        (Some(raw_path), None) => {
            let Some(expected_sha256) = args.expected_sha256.clone() else {
                return refusal::invalid_params(
                    "expectedSha256 is required when running scriptPath",
                );
            };
            let path = match validate_script_path_syntax(raw_path) {
                Ok(p) => p,
                Err(res) => return *res,
            };
            WorkflowScriptSource::File {
                path,
                expected_sha256,
            }
        }
        (None, Some(content)) => {
            let ext = match args.interpreter.as_str() {
                "python3" => Some("py".to_owned()),
                "node" => Some("mjs".to_owned()),
                _ => Some("sh".to_owned()),
            };
            WorkflowScriptSource::Inline {
                content: content.clone(),
                expected_sha256: args.expected_sha256.clone(),
                extension: ext,
            }
        }
        _ => return refusal::invalid_params("specify exactly one of scriptPath or script"),
    };
    let network = match args.network.as_deref().unwrap_or("deny") {
        "deny" => WorkflowNetworkMode::Deny,
        "loopback_only" => WorkflowNetworkMode::LoopbackOnly,
        _ => return refusal::invalid_params("network must be 'deny' or 'loopback_only'"),
    };
    // Exact bound approval target (dedicated `workflow.run` scope, allow_session = false).
    // Script resolution and `openat(..., O_NOFOLLOW)` happen AFTER authorization inside
    // `run_sandboxed_workflow`, closing pre-approval TOCTOU and intermediate-symlink windows.
    let asks = resolve_workflow_asks(args.filesystem_ask.as_deref().unwrap_or_default());
    let gate_target = workflow_run_gate_target_with(&args, &asks);
    let _fenced = match crate::control::gate::fence_and_authorize_write(
        host,
        caller,
        PATH,
        Some(&gate_target),
    )
    .await
    {
        Ok(guard) => guard,
        Err(res) => return res,
    };

    // With any ask the gate above passes only on a person's approval of these resolved paths.
    let decisions = match decide_asks(&workspace_root, &args, &asks) {
        Ok(decisions) => decisions,
        Err(res) => return *res,
    };
    let filesystem = match crate::control::exec_approval::global_control_exec_policy_gate()
        .grant_filesystem_asks(decisions, FilesystemAskOutcome::ApprovedByPerson)
    {
        Ok(grants) => grants,
        Err(err) => {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                err.code(),
                err.to_string(),
                false,
            );
        }
    };

    if args.allow_workspace_write.unwrap_or(false) || !filesystem.is_empty() {
        crate::core::mcp_ops::pre_program_checkpoint::snapshot_before_tool(
            host,
            caller,
            "workflow.run",
            std::slice::from_ref(&workspace_root),
        )
        .await;
        if let Some(refusal) = crate::bot::pool_brain::call_deadline_refusal() {
            return refusal;
        }
    }

    let req = WorkflowRunRequest {
        interpreter,
        interpreter_args: Vec::new(),
        script,
        payload: args.payload.unwrap_or_else(|| json!({})),
        workspace_root,
        allow_workspace_write: args.allow_workspace_write.unwrap_or(false),
        network,
        extra_access: WorkflowExtraAccess {
            allow_local_ports: args.allow_local_ports.unwrap_or_default(),
            filesystem,
        },
        timeout: Duration::from_millis(args.timeout_ms.unwrap_or(DEFAULT_WORKFLOW_TIMEOUT_MS)),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: None,
        env_overrides: Vec::new(),
    };
    match run_sandboxed_workflow(&req).await {
        Ok(result) => {
            let mut out = json!(result);
            crate::control::redact_host_value(host, &mut out);
            SurfaceResult::ok(out)
        }
        Err(err) => map_workflow_error(err),
    }
}
