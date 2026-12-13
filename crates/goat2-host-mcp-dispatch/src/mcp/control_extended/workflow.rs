//! `workflow.run` host handler: H-28 dynamic workflow OS sandbox confinement + SHA-256 TOCTOU
//! verification + 1 MiB input payload & streaming output cap.

use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use goat2_host_core::sandbox::workflow_sandbox::{
    DEFAULT_WORKFLOW_TIMEOUT_MS, WorkflowError, WorkflowNetworkMode, WorkflowResourceLimits,
    WorkflowRunRequest, WorkflowScriptSource, run_sandboxed_workflow,
};
use goat2_host_ports::mcp::control_extended::WorkflowRunArgs;
use serde_json::{Value, json};

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

fn invalid_params(msg: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::InvalidRequest,
        "invalid_params",
        msg.into(),
        false,
    )
}

fn resolve_allowlisted_interpreter(name: &str) -> Result<PathBuf, Box<SurfaceResult>> {
    let bin = match name {
        "sh" => "sh",
        "python3" => "python3",
        "node" => "node",
        _ => {
            return Err(Box::new(invalid_params(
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
    Err(Box::new(SurfaceResult::err(
        ErrorCode::Unavailable,
        "workflow_sandbox_required",
        format!("allowlisted interpreter '{name}' was not found on this host"),
        false,
    )))
}

fn resolve_workspace_script_path(
    workspace: &Path,
    raw: &str,
) -> Result<PathBuf, Box<SurfaceResult>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(Box::new(invalid_params(
            "scriptPath must be a valid non-empty path",
        )));
    }
    let raw_path = Path::new(trimmed);
    if raw_path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "workflow_invalid_input",
            "scriptPath must not contain parent-directory traversal ('..')",
            false,
        )));
    }
    let canonical_ws = std::fs::canonicalize(workspace).map_err(|_| {
        Box::new(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "workflow_invalid_input",
            "thread workspace directory does not exist",
            false,
        ))
    })?;
    let candidate = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        canonical_ws.join(raw_path)
    };
    // Reject symlinks BEFORE canonicalizing so symlink escapes fail with workflow_symlink_rejected.
    let meta = std::fs::symlink_metadata(&candidate).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            Box::new(SurfaceResult::err(
                ErrorCode::NotFound,
                "workflow_invalid_input",
                "workflow scriptPath was not found",
                false,
            ))
        } else {
            Box::new(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "workflow_invalid_input",
                format!("unable to inspect scriptPath: {e}"),
                false,
            ))
        }
    })?;
    if meta.file_type().is_symlink() || !meta.file_type().is_file() {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "workflow_symlink_rejected",
            "workflow scriptPath must be a regular non-symlink file",
            false,
        )));
    }
    let canonical_parent = candidate
        .parent()
        .and_then(|p| std::fs::canonicalize(p).ok())
        .ok_or_else(|| Box::new(invalid_params("scriptPath parent directory is invalid")))?;
    if !canonical_parent.starts_with(&canonical_ws) {
        return Err(Box::new(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "workflow_invalid_input",
            "workflow scriptPath must reside inside this thread's workspace",
            false,
        )));
    }
    Ok(candidate)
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
        Err(err) => return invalid_params(err.to_string()),
    };
    let Some(card) = host.store().card(&caller.thread_id) else {
        return SurfaceResult::err(
            ErrorCode::NotFound,
            "thread_not_found",
            "calling thread not found",
            false,
        );
    };
    let workspace_root = PathBuf::from(card.resolved_cwd());
    let interpreter = match resolve_allowlisted_interpreter(&args.interpreter) {
        Ok(p) => p,
        Err(res) => return *res,
    };
    let script = match (&args.script_path, &args.script) {
        (Some(raw_path), None) => {
            let Some(expected_sha256) = args.expected_sha256.clone() else {
                return invalid_params("expectedSha256 is required when running scriptPath");
            };
            let path = match resolve_workspace_script_path(&workspace_root, raw_path) {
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
        _ => return invalid_params("specify exactly one of scriptPath or script"),
    };
    let network = match args.network.as_deref().unwrap_or("deny") {
        "deny" => WorkflowNetworkMode::Deny,
        "loopback_only" => WorkflowNetworkMode::LoopbackOnly,
        _ => return invalid_params("network must be 'deny' or 'loopback_only'"),
    };
    let _fenced =
        match crate::control::gate::fence_and_authorize_write(host, caller, PATH, None).await {
            Ok(guard) => guard,
            Err(res) => return res,
        };

    let req = WorkflowRunRequest {
        interpreter,
        interpreter_args: Vec::new(),
        script,
        payload: args.payload.unwrap_or_else(|| json!({})),
        workspace_root,
        allow_workspace_write: args.allow_workspace_write.unwrap_or(false),
        network,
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
