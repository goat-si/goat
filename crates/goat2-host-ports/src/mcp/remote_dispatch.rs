//! Pre-reservation checks of the remote dispatch MCP paths (moved from goat2-host
//! `mcp/remote_dispatch.rs`, PART_HOT Wave 2 W2-ports): the router runs them before it reserves a
//! `clientRequestId`; the rest of `remote_dispatch` is host side.

use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{ProjectId, StartMode, ThreadKind, WorkspaceStrategy};

// The /mesh/rpc wire types and the PeerDialer transport abstraction (goat2-host-peer), as at the old path.
pub use goat2_host_peer::rpc::*;

mod auto_host;
pub use auto_host::auto_resolve_dispatched_peer;
mod board_call;
pub use board_call::serve_board_call;
pub mod panel_frames;
mod repo_infer;
pub mod thread_frames;
pub use repo_infer::{
    InferredRemoteRepo, apply_inferred_worktree_strategy, checkout_identity,
    infer_caller_remote_repo, local_task_result, options_to_vec,
    resolve_remote_task_workspace_strategy, sanitize_origin_url_to_https,
    should_infer_remote_launch_repo, should_infer_remote_task_repo,
};
mod snapshot;
use snapshot::reject_snapshot_in_scratch;
pub use snapshot::{check_workspace_snapshot_capability, reject_forwarded_send_input_strategy};
mod state_types;
pub use state_types::{
    MAX_ORGANIZE_RECEIPTS, ORGANIZE_RECEIPT_HOLD_SECS, OrganizeReceipt, PersistedState,
    UiLaunchReceipt, args_fingerprint, manifest_digest,
};

use crate::api::{
    Caller, ErrorCode, OriginReportArgs, SurfaceResult, TaskCreateArgs, ThreadLaunchArgs,
    ThreadSendArgs,
};

#[cfg(test)]
mod origin_report_tests;
#[cfg(test)]
mod inbox_precheck_tests {
    use super::*;
    use goat2_contracts::{RunId, ThreadId};

    #[test]
    fn remote_inbox_launch_passes_precheck() {
        let caller = Caller {
            thread_id: ThreadId::new("launcher"),
            run_id: RunId::new("run"),
            process_generation: 1,
            kind: ThreadKind::User,
        };
        let args: ThreadLaunchArgs = serde_json::from_value(serde_json::json!({
            "title": "child", "host": "peer", "reportDelivery": "inbox"
        }))
        .unwrap();
        assert!(precheck_thread_launch(&caller, &args).is_ok());
    }
}

/// Maximum UTF-16 code units permitted for an `origin.report` summary (v1 `origin.ts`).
pub const MAX_ORIGIN_REPORT_SUMMARY_UTF16: usize = 4_000;

/// A read that reached the machine (its stream opened and answered the handshake) but got no answer
/// before its deadline: that machine is not offline (#5517: provider.list on a headless Mac read
/// "offline or unreachable" while its link was connected and other reads answered). A timeout
/// naming it, so the person waits or retries instead of checking the network.
pub fn unanswered_read(label: &str, waited: std::time::Duration) -> goat2_contracts::CommandError {
    let waited = if waited >= std::time::Duration::from_secs(1) {
        format!("{}s", waited.as_secs())
    } else {
        format!("{}ms", waited.as_millis())
    };
    goat2_contracts::CommandError {
        code: ErrorCode::Timeout,
        reason: "timeout".into(),
        message: format!(
            "{label} is reachable but did not answer within {waited}; it may still be working on it, so try again in a moment"
        ),
        retryable: true,
        details: None,
    }
}

// ------------------------------------------------------------------ Validation helpers

pub fn valid_id_token(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty()
        && s.encode_utf16().count() <= 256
        && !s.chars().any(char::is_control)
        && !s.contains(['\u{2028}', '\u{2029}'])
}

/// Pre-reservation validation & depth check for `thread.launch` (runs in `mcp/mod.rs` before
/// reserving `clientRequestId`).
#[allow(clippy::result_large_err)]
pub fn precheck_thread_launch(
    caller: &Caller,
    args: &ThreadLaunchArgs,
) -> Result<(), SurfaceResult> {
    if caller.kind == ThreadKind::Worker {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "depth_limit",
            "a worker thread cannot launch threads (depth 1)",
            false,
        ));
    }
    let title = args.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "title must be 1 to 200 characters",
            false,
        ));
    }
    if args.host.as_deref().is_some_and(|h| h.trim().is_empty()) {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "host must not be blank",
            false,
        ));
    }
    if args
        .client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        ));
    }
    if args
        .message
        .as_ref()
        .is_some_and(|m| m.encode_utf16().count() > 120_000)
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "message exceeds 120000 UTF-16 code units",
            false,
        ));
    }
    validate_worktree_repo_source_args(
        args.project_id.as_ref(),
        args.cwd.as_deref(),
        args.scratch,
        args.workspace_strategy.as_ref(),
    )?;
    Ok(())
}

/// Validates `repoUrl`/`githubRepo` usage on `WorkspaceStrategy::Worktree`:
/// - Rejects setting both `repoUrl` and `githubRepo`.
/// - Rejects combining `repoUrl`/`githubRepo` with `projectId`, `cwd`, or `scratch: true`.
///
/// Also rejects a snapshot with `scratch: true`, which names no repository.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub fn validate_worktree_repo_source_args(
    project_id: Option<&ProjectId>,
    cwd: Option<&str>,
    scratch: Option<bool>,
    workspace_strategy: Option<&WorkspaceStrategy>,
) -> Result<(), SurfaceResult> {
    let Some(strategy) = workspace_strategy else {
        return Ok(());
    };
    reject_snapshot_in_scratch(strategy, scratch)?;
    let repo_url = match strategy.repo_source_url() {
        Ok(url) => url,
        Err(msg) => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                msg,
                false,
            ));
        }
    };
    if repo_url.is_some()
        && (project_id.is_some()
            || cwd.is_some_and(|c| !c.trim().is_empty())
            || scratch == Some(true))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "repoUrl/githubRepo cannot be combined with projectId, cwd, or scratch: true; omit them to bootstrap a managed repository.",
            false,
        ));
    }
    Ok(())
}

/// Resolves the deterministic managed bare-repo root when `workspace_strategy` carries
/// `repoUrl` or `githubRepo`; returns `Ok(None)` for ordinary launches.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub fn resolve_managed_repo_root(
    data_dir: &std::path::Path,
    workspace_strategy: Option<&WorkspaceStrategy>,
) -> Result<Option<std::path::PathBuf>, SurfaceResult> {
    let url = match workspace_strategy.map(WorkspaceStrategy::repo_source_url) {
        Some(Ok(Some(url))) => url,
        Some(Ok(None)) | None => return Ok(None),
        Some(Err(msg)) => {
            return Err(SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                msg,
                false,
            ));
        }
    };
    goat2_host_worktree::managed_repo::managed_repo_path(data_dir, &url)
        .map(Some)
        .map_err(|err| {
            SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                err.to_string(),
                false,
            )
        })
}

/// Enforces session-caps, repo-bootstrap, and Plan-mode peer capability checks before sending
/// a remote `LaunchThread` RPC frame.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub fn check_remote_launch_peer_capabilities(
    peer_host: &str,
    requires_session_caps: bool,
    supports_session_caps: bool,
    workspace_strategy: Option<&WorkspaceStrategy>,
    supports_remote_repo_bootstrap: bool,
    requests_plan: bool,
    supports_interaction_mode: bool,
) -> Result<(), SurfaceResult> {
    if requires_session_caps && !supports_session_caps {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "The peer cannot enforce a restricted session capability surface.",
            false,
        ));
    }
    check_remote_repo_bootstrap_capability(
        peer_host,
        workspace_strategy,
        supports_remote_repo_bootstrap,
    )?;
    if requests_plan && !supports_interaction_mode {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            format!("Peer '{peer_host}' does not support enforcing Plan mode."),
            false,
        ));
    }
    Ok(())
}

/// Refuses sending a repo-bootstrapped worktree launch to a peer lacking
/// [`goat2_host_peer::peer::MESH_CAP_REMOTE_REPO_BOOTSTRAP`].
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub fn check_remote_repo_bootstrap_capability(
    peer_host: &str,
    workspace_strategy: Option<&WorkspaceStrategy>,
    supports_remote_repo_bootstrap: bool,
) -> Result<(), SurfaceResult> {
    if workspace_strategy.is_some_and(WorkspaceStrategy::has_repo_source)
        && !supports_remote_repo_bootstrap
    {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Peer '{peer_host}' does not support remote repository bootstrap ({}); update GOAT 2 on that peer or pass cwd/projectId.",
                goat2_host_peer::peer::MESH_CAP_REMOTE_REPO_BOOTSTRAP
            ),
            false,
        ));
    }
    Ok(())
}

/// Validates and resolves the managed bare repo root for `peer_launch` in one call.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub fn validate_and_resolve_peer_launch_repo_root(
    data_dir: &std::path::Path,
    project_id: Option<&ProjectId>,
    cwd: Option<&str>,
    scratch: Option<bool>,
    workspace_strategy: Option<&WorkspaceStrategy>,
) -> Result<Option<std::path::PathBuf>, SurfaceResult> {
    validate_worktree_repo_source_args(project_id, cwd, scratch, workspace_strategy)?;
    resolve_managed_repo_root(data_dir, workspace_strategy)
}

/// Validates and normalizes `workspace_strategy` for a remote `UiStartThread` RPC before sending.
pub fn prepare_ui_remote_repo_strategy(
    workspace_strategy: Option<WorkspaceStrategy>,
    project_id: Option<&ProjectId>,
    cwd: Option<&str>,
    supports_remote_repo_bootstrap: bool,
    supports_workspace_snapshot: bool,
    peer_name: &str,
) -> Result<Option<WorkspaceStrategy>, (crate::api::Reason, String)> {
    if let Err(SurfaceResult::Error { error }) = check_workspace_snapshot_capability(
        peer_name,
        workspace_strategy.as_ref(),
        supports_workspace_snapshot,
    ) {
        return Err((crate::api::Reason::NotAvailable, error.message));
    }
    if !workspace_strategy
        .as_ref()
        .is_some_and(WorkspaceStrategy::has_repo_source)
    {
        return Ok(workspace_strategy);
    }
    if let Err(SurfaceResult::Error { error }) =
        validate_worktree_repo_source_args(project_id, cwd, None, workspace_strategy.as_ref())
    {
        return Err((crate::api::Reason::InvalidRequest, error.message));
    }
    if !supports_remote_repo_bootstrap {
        return Err((
            crate::api::Reason::NotAvailable,
            format!(
                "{peer_name} runs an older GOAT 2 that cannot bootstrap repositories for remote worktrees; update it from Fleet"
            ),
        ));
    }
    Ok(normalize_outbound_workspace_strategy(workspace_strategy))
}

/// Validates and resolves `workspace_strategy` for a local `StartThread` command.
/// Returns `(normalized_strategy, optional_managed_repo_cwd)` or an `InvalidRequest` message.
pub fn resolve_start_thread_repo_strategy(
    data_dir: &std::path::Path,
    workspace_strategy: Option<WorkspaceStrategy>,
    project_id: Option<&ProjectId>,
    cwd: Option<&str>,
    has_side_chat: bool,
) -> Result<(Option<WorkspaceStrategy>, Option<String>), String> {
    if !workspace_strategy
        .as_ref()
        .is_some_and(WorkspaceStrategy::has_repo_source)
    {
        return Ok((workspace_strategy, None));
    }
    if has_side_chat {
        return Err("repoUrl/githubRepo cannot be used with a side chat".into());
    }
    if let Err(SurfaceResult::Error { error }) =
        validate_worktree_repo_source_args(project_id, cwd, None, workspace_strategy.as_ref())
    {
        return Err(error.message);
    }
    let normalized = normalize_outbound_workspace_strategy(workspace_strategy);
    let root = resolve_managed_repo_root(data_dir, normalized.as_ref())
        .map_err(|e| match e {
            SurfaceResult::Error { error } => error.message,
            _ => "invalid repository source".into(),
        })?
        .map(|p| p.to_string_lossy().into_owned());
    Ok((normalized, root))
}

/// Rejects `repoUrl`/`githubRepo` on `send_input` (must be supplied on `start_thread`).
pub fn reject_send_input_repo_source(strategy: &WorkspaceStrategy) -> Result<(), &'static str> {
    if strategy.has_repo_source() {
        return Err(
            "repoUrl/githubRepo must be provided when starting the thread, not on send_input.",
        );
    }
    Ok(())
}

/// Returns the durable managed bare repo root if `strategy` has a valid repo source OR `fallback`
/// lies inside a verified managed bare repository or linked checkout (P1-5), else `fallback`.
pub fn managed_or_fallback_root(
    data_dir: &std::path::Path,
    strategy: &WorkspaceStrategy,
    fallback: &std::path::Path,
) -> std::path::PathBuf {
    resolve_managed_repo_root(data_dir, Some(strategy))
        .ok()
        .flatten()
        .or_else(|| goat2_host_worktree::managed_repo::managed_common_bare_root(data_dir, fallback))
        .unwrap_or_else(|| fallback.to_path_buf())
}

/// Normalizes an outbound `WorkspaceStrategy` for older Pen 2 peers that require `baseRef` on
/// non-bootstrapped worktree launches when `startFromOrigin` is not explicitly `true`.
pub fn normalize_outbound_workspace_strategy(
    workspace_strategy: Option<WorkspaceStrategy>,
) -> Option<WorkspaceStrategy> {
    workspace_strategy.map(|strategy| match strategy {
        WorkspaceStrategy::Worktree {
            base_ref: None,
            branch,
            start_from_origin,
            submodules,
            repo_url: None,
            github_repo: None,
        } if start_from_origin != Some(true) => WorkspaceStrategy::Worktree {
            base_ref: goat2_contracts::GitRefName::parse("HEAD"),
            branch,
            start_from_origin,
            submodules,
            repo_url: None,
            github_repo: None,
        },
        other => other,
    })
}

/// A `thread.launch` on another host must say where its thread works: `cwd`, `projectId`, an
/// existing worktree's path, or `scratch: true` (that host's default folder, outside any project).
/// Without one the peer used its default folder (its home), and an agent filed nine top-level
/// threads in a remote `$HOME` (2026-12-10). A new worktree also needs a repository, and
/// `scratch` drops `projectId` on the peer, so with `scratch` only `cwd` places one. Checked by
/// the origin before sending and again by the peer, for origins that predate the check.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub fn require_remote_launch_folder(
    project_id: Option<&ProjectId>,
    cwd: Option<&str>,
    scratch: Option<bool>,
    workspace_strategy: Option<&WorkspaceStrategy>,
) -> Result<(), SurfaceResult> {
    validate_worktree_repo_source_args(project_id, cwd, scratch, workspace_strategy)?;
    if workspace_strategy.is_some_and(WorkspaceStrategy::has_repo_source) {
        return Ok(());
    }
    let scratch = scratch == Some(true);
    let existing = matches!(
        workspace_strategy,
        Some(WorkspaceStrategy::ExistingWorktree { worktree_path, .. })
            if !worktree_path.trim().is_empty()
    );
    if (project_id.is_some() && !scratch) || cwd.is_some_and(|c| !c.trim().is_empty()) || existing {
        return Ok(());
    }
    let worktree = matches!(workspace_strategy, Some(WorkspaceStrategy::Worktree { .. }));
    if scratch && !worktree {
        return Ok(());
    }
    let lead = if matches!(workspace_strategy, Some(WorkspaceStrategy::Snapshot {})) {
        "A snapshot on another host needs cwd or projectId naming a Git repository there."
    } else if worktree {
        "A worktree launch on another host could not infer a public Git origin remote from the caller's workspace; pass workspaceStrategy with githubRepo or repoUrl, or cwd or projectId naming a Git repository there."
    } else {
        "thread.launch on another host needs cwd or projectId (a folder or project on that host), workspaceStrategy with githubRepo/repoUrl, or scratch: true for a thread outside any project in that host's default folder."
    };
    Err(SurfaceResult::err(
        ErrorCode::InvalidRequest,
        "remote_target_folder_required",
        format!(
            "{lead} It never falls back to that host's home folder. For coding work pass cwd or projectId with workspaceStrategy: {{type: \"worktree\"}} (or repoUrl/githubRepo to auto-bootstrap a managed repo)."
        ),
        false,
    ))
}

/// Pre-reservation validation & depth check for `task.create`.
#[allow(clippy::result_large_err)]
pub fn precheck_task_create(caller: &Caller, args: &TaskCreateArgs) -> Result<(), SurfaceResult> {
    if args.mode == Some(StartMode::Wait)
        && crate::mcp::code_run::current_active_code_cell().is_some()
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "wait_forbidden",
            "mode 'wait' is forbidden for task.create inside an active goat_run code cell; use mode 'async' and let GOAT wake you.",
            false,
        ));
    }
    if caller.kind == ThreadKind::Worker {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "depth_limit",
            "a worker thread cannot start children (depth 1)",
            false,
        ));
    }
    if args.task.trim().is_empty() {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "task is empty",
            false,
        ));
    }
    if args.task.len() > BLOB_THRESHOLD_BYTES {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "task is larger than 64 KB",
            false,
        ));
    }
    if args
        .client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        ));
    }
    let target_host = args.target.as_ref().and_then(|t| t.host.as_deref());
    if args.host.as_deref().is_some_and(|h| h.trim().is_empty())
        || target_host.is_some_and(|h| h.trim().is_empty())
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "host must not be blank",
            false,
        ));
    }
    if let (Some(a), Some(b)) = (args.host.as_deref(), target_host)
        && a.trim() != b.trim()
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "Conflicting host and target.host values",
            false,
        ));
    }
    if let (Some(host_str), Some(machine)) = (
        args.host.as_deref().or(target_host).map(str::trim),
        args.machine.as_ref(),
    ) && host_str != machine.node_id
        && host_str != machine.name
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "Conflicting host and machine values",
            false,
        ));
    }
    validate_worktree_repo_source_args(
        None,
        args.cwd.as_deref(),
        None,
        args.workspace_strategy.as_ref(),
    )?;
    Ok(())
}

/// Pre-reservation validation for `thread.send`.
#[allow(clippy::result_large_err)]
pub fn precheck_thread_send(args: &ThreadSendArgs) -> Result<(), SurfaceResult> {
    if args.host.as_deref().is_some_and(|h| h.trim().is_empty()) {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "host must not be blank",
            false,
        ));
    }
    let has_attachments = args
        .attachments
        .as_ref()
        .is_some_and(|a| a.iter().any(|p| !p.trim().is_empty()));
    if args.text.trim().is_empty() && !has_attachments {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "text must not be empty unless attachments are provided",
            false,
        ));
    }
    if args.text.len() > BLOB_THRESHOLD_BYTES {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "text is larger than 64 KB",
            false,
        ));
    }
    if args
        .client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        ));
    }
    if matches!(args.mode, Some(goat2_contracts::InputMode::Unknown(_))) {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "mode must be one of steer, followup, collect or interrupt",
            false,
        ));
    }
    Ok(())
}

/// Pre-reservation validation for `origin.report`.
#[allow(clippy::result_large_err)]
pub fn precheck_origin_report(args: &OriginReportArgs) -> Result<(), SurfaceResult> {
    let summary = args.summary.trim();
    let summary_len = summary.encode_utf16().count();
    if summary.is_empty() || summary_len > MAX_ORIGIN_REPORT_SUMMARY_UTF16 {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            format!(
                "summary must be 1 to {MAX_ORIGIN_REPORT_SUMMARY_UTF16} characters (got {summary_len})"
            ),
            false,
        ));
    }
    if args
        .client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        ));
    }
    Ok(())
}

/// Normalize a path string without touching the filesystem (never blocks Tokio on stalled mounts).
fn normalize_path_for_compare(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed.trim_end_matches(['/', '\\']);
    let base = if stripped.is_empty() {
        trimmed
    } else {
        stripped
    };
    if cfg!(windows) {
        base.replace('/', "\\").to_ascii_lowercase()
    } else {
        base.to_owned()
    }
}

/// Whether `cwd` points at the current user's `$HOME` directory (non-blocking string comparison).
pub fn is_home_directory(cwd: &str) -> bool {
    let trimmed = cwd.trim();
    if trimmed.is_empty() {
        return false;
    }
    goat2_engine_api::home::protected_homes()
        .filter_map(|h| h.into_os_string().into_string().ok())
        .any(|h| {
            !h.is_empty() && normalize_path_for_compare(trimmed) == normalize_path_for_compare(&h)
        })
}

/// Human-readable effective `cwd` note for remote task diagnostics, including configured project
/// recommendations when the task landed implicitly in `$HOME` (#5531).
pub fn format_remote_cwd_context(cwd: &str, project_roots: &[String]) -> String {
    let trimmed = cwd.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if is_home_directory(trimmed) {
        let recs: Vec<&str> = project_roots
            .iter()
            .map(String::as_str)
            .map(str::trim)
            .filter(|r| !r.is_empty() && !is_home_directory(r))
            .take(3)
            .collect();
        if recs.is_empty() {
            format!(
                "effective cwd: {trimmed} ($HOME; pass an explicit project cwd if hooks or permissions block $HOME)"
            )
        } else {
            format!(
                "effective cwd: {trimmed} ($HOME; pass an explicit cwd, e.g. {})",
                recs.join(", ")
            )
        }
    } else {
        format!("effective cwd: {trimmed}")
    }
}

/// Warning attached to a remote `task.create` response when `cwd` was omitted and landed in `$HOME`.
pub fn home_cwd_warning(cwd: &str, project_roots: &[String]) -> Option<String> {
    if !is_home_directory(cwd) {
        return None;
    }
    let note = format_remote_cwd_context(cwd, project_roots);
    Some(format!(
        "No cwd was provided; task defaulted to remote home ({note})."
    ))
}

/// Collect non-archived, non-deleted project workspace roots.
pub fn collect_active_project_roots(projects: &[goat2_contracts::Project]) -> Vec<String> {
    projects
        .iter()
        .filter(|p| p.archived_at.is_none() && p.deleted_at.is_none())
        .map(|p| p.workspace_root.as_str().to_owned())
        .collect()
}

/// Scan stored log lines for a run's final assistant message, latest system notice, and item count.
pub fn scan_run_completion_items(
    lines: Vec<goat2_contracts::LogLine>,
    run_id: &goat2_contracts::RunId,
) -> (Option<String>, Option<String>, usize) {
    let (mut answer, mut notice, mut count) = (None, None, 0usize);
    for line in lines.into_iter().rev() {
        if let goat2_contracts::LogEvent::ItemCompleted(item) = line.event
            && item.run_id == *run_id
        {
            count += 1;
            match item.item.body {
                goat2_contracts::TurnItemBody::AssistantMessage { text, .. }
                    if answer.is_none() && !text.trim().is_empty() =>
                {
                    answer = Some(text);
                }
                goat2_contracts::TurnItemBody::SystemNotice { message, .. }
                    if notice.is_none() && !message.trim().is_empty() =>
                {
                    notice = Some(message);
                }
                _ => {}
            }
        }
    }
    (answer, notice, count)
}

/// Format a remote run completion summary, preferring an assistant message, then an explicit run
/// failure/block reason, then a system notice (e.g. Codex hook block), and including effective
/// `cwd` context on failure or empty output (#5531).
pub fn format_remote_completion_summary(
    finished: &goat2_contracts::RunFinished,
    answer: Option<String>,
    notice: Option<String>,
    item_count: usize,
    excerpt: Option<String>,
    cwd_note: Option<String>,
) -> String {
    if let Some(text) = answer {
        return text;
    }
    let cwd_note = cwd_note.filter(|s| !s.is_empty());
    if let Some(reason) = finished
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return match cwd_note {
            Some(note) => format!("{reason} ({note})"),
            None => reason.to_owned(),
        };
    }
    if let Some(notice) = notice {
        return match cwd_note {
            Some(note) => format!("{notice} ({note})"),
            None => notice,
        };
    }
    if item_count > 0
        && let Some(excerpt) = excerpt.filter(|s| !s.trim().is_empty())
    {
        return excerpt;
    }
    if finished.outcome == goat2_contracts::RunOutcome::Completed && item_count == 0 {
        return match cwd_note {
            Some(note) => format!(
                "Run {} finished ({:?}) with no output ({note}; a provider hook or empty turn may have blocked execution)",
                finished.run_id, finished.outcome
            ),
            None => format!(
                "Run {} finished ({:?}) with no output (a provider hook or empty turn may have blocked execution)",
                finished.run_id, finished.outcome
            ),
        };
    }
    match cwd_note {
        Some(note) => format!(
            "Run {} finished ({:?}) ({note})",
            finished.run_id, finished.outcome
        ),
        None => format!("Run {} finished ({:?})", finished.run_id, finished.outcome),
    }
}

/// Name pending provider instance(s) in `"providers are still loading"` / `providers_unavailable`
/// messages (#5526).
pub fn format_providers_loading_message(base: &str, pending: &[String]) -> String {
    if pending.is_empty() {
        base.to_owned()
    } else if let Some(prefix) = base.strip_suffix('.') {
        format!("{prefix} (waiting on: {}).", pending.join(", "))
    } else {
        format!("{base} (waiting on: {})", pending.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(result: Result<(), SurfaceResult>) -> Option<(String, String)> {
        match result {
            Ok(()) => None,
            Err(SurfaceResult::Error { error }) => {
                assert_eq!(error.code, ErrorCode::InvalidRequest);
                Some((error.reason, error.message))
            }
            Err(other) => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_remote_launch_names_its_folder_project_or_scratch() {
        let project = ProjectId::new("proj_1");
        let worktree: WorkspaceStrategy =
            serde_json::from_str(r#"{"type":"worktree","baseRef":"main"}"#).unwrap();
        let existing: WorkspaceStrategy =
            serde_json::from_str(r#"{"type":"existing_worktree","worktreePath":"/srv/wt"}"#)
                .unwrap();
        let check = |p, c, s, w| refusal(require_remote_launch_folder(p, c, s, w));
        // Named folders launch, a worktree included.
        assert_eq!(check(Some(&project), None, None, None), None);
        assert_eq!(check(None, Some("/srv/app"), None, Some(&worktree)), None);
        assert_eq!(
            check(None, Some("/srv/app"), Some(true), Some(&worktree)),
            None
        );
        assert_eq!(check(None, None, None, Some(&existing)), None);
        assert_eq!(check(None, None, Some(true), None), None);
        assert_eq!(check(Some(&project), None, Some(true), None), None);
        // Nothing named: the peer's home folder is never the fallback.
        for (cwd, scratch) in [(None, None), (None, Some(false)), (Some(" "), None)] {
            let (reason, message) = check(None, cwd, scratch, None).unwrap();
            assert_eq!(reason, "remote_target_folder_required");
            assert!(message.contains("scratch: true"), "{message}");
            assert!(message.contains("workspaceStrategy"), "{message}");
        }
        // A new worktree needs a repository; scratch names none and drops projectId on the peer.
        for (project, scratch) in [
            (None, None),
            (None, Some(true)),
            (Some(&project), Some(true)),
        ] {
            let (reason, message) = check(project, None, scratch, Some(&worktree)).unwrap();
            assert_eq!(reason, "remote_target_folder_required");
            assert!(message.contains("Git repository"), "{message}");
        }
        // An existing worktree counts only with a path (a Rust caller can build a blank one).
        let blank = WorkspaceStrategy::ExistingWorktree {
            worktree_path: " ".into(),
            branch: None,
        };
        assert!(check(None, None, None, Some(&blank)).is_some());

        // Repo-bootstrapped worktree launches satisfy remote_launch_folder without cwd/projectId,
        // and refuse being combined with cwd, projectId, or scratch: true.
        let gh_wt: WorkspaceStrategy =
            serde_json::from_str(r#"{"type":"worktree","githubRepo":"goat-si/goat"}"#).unwrap();
        let https_wt: WorkspaceStrategy = serde_json::from_str(
            r#"{"type":"worktree","repoUrl":"https://github.com/goat-si/goat.git"}"#,
        )
        .unwrap();
        assert_eq!(check(None, None, None, Some(&gh_wt)), None);
        assert_eq!(check(None, None, None, Some(&https_wt)), None);
        assert_eq!(check(None, None, Some(false), Some(&gh_wt)), None);
        for (p, c, s) in [
            (Some(&project), None, None),
            (None, Some("/srv/app"), None),
            (None, None, Some(true)),
        ] {
            let (reason, msg) = check(p, c, s, Some(&gh_wt)).unwrap();
            assert_eq!(reason, "invalid_params");
            assert!(msg.contains("cannot be combined"), "{msg}");
        }

        // Capability mismatch produces clear remote_outdated refusal.
        let cap_err = check_remote_repo_bootstrap_capability("cc-01", Some(&gh_wt), false)
            .expect_err("peer without capability must be refused");
        match cap_err {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::FailedPrecondition);
                assert_eq!(error.reason, "remote_outdated");
                assert!(
                    error
                        .message
                        .contains(goat2_host_peer::peer::MESH_CAP_REMOTE_REPO_BOOTSTRAP),
                    "{}",
                    error.message
                );
            }
            other => panic!("unexpected result: {other:?}"),
        }
        assert!(check_remote_repo_bootstrap_capability("cc-01", Some(&gh_wt), true).is_ok());
        assert!(check_remote_repo_bootstrap_capability("cc-01", Some(&worktree), false).is_ok());
    }

    #[test]
    fn remote_completion_summary_surfaces_hook_block_empty_turn_and_effective_cwd() {
        let blocked = goat2_contracts::RunFinished {
            run_id: goat2_contracts::RunId::new("run-1"),
            outcome: goat2_contracts::RunOutcome::Failed,
            reason: Some(
                "Codex hook (userPromptSubmit) blocked the prompt: start the chat in a work folder"
                    .into(),
            ),
            stopped_by: None,
            token_usage: None,
            model_unavailable: None,
        };
        let summary = format_remote_completion_summary(
            &blocked,
            None,
            None,
            1,
            None,
            Some(
                "effective cwd: /Users/example ($HOME; pass an explicit cwd, e.g. /work/app)"
                    .into(),
            ),
        );
        assert!(
            summary.contains("start the chat in a work folder"),
            "{summary}"
        );
        assert!(
            summary.contains("effective cwd: /Users/example"),
            "{summary}"
        );

        let empty_done = goat2_contracts::RunFinished {
            run_id: goat2_contracts::RunId::new("run-2"),
            outcome: goat2_contracts::RunOutcome::Completed,
            reason: None,
            stopped_by: None,
            token_usage: None,
            model_unavailable: None,
        };
        let empty_summary = format_remote_completion_summary(
            &empty_done,
            None,
            None,
            0,
            Some("stale answer from an earlier run".into()),
            Some("effective cwd: /Users/example".into()),
        );
        assert!(empty_summary.contains("with no output"), "{empty_summary}");
        assert!(empty_summary.contains("provider hook"), "{empty_summary}");
        assert!(
            !empty_summary.contains("stale answer"),
            "empty follow-up run must not replay a stale excerpt: {empty_summary}"
        );
        assert!(
            empty_summary.contains("effective cwd: /Users/example"),
            "{empty_summary}"
        );

        assert_eq!(
            format_providers_loading_message("providers are still loading", &["codex".into()]),
            "providers are still loading (waiting on: codex)"
        );
    }
}
