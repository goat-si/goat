//! Pre-reservation checks of the remote dispatch MCP paths (moved from goat2-host
//! `mcp/remote_dispatch.rs`, PART_HOT Wave 2 W2-ports): the router runs them before it reserves a
//! `clientRequestId`; the rest of `remote_dispatch` is host side.

use crate::unshipped::Unshipped;
use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{ProjectId, StartMode, ThreadKind, WorkspaceStrategy};

// The /mesh/rpc wire types and the PeerDialer transport abstraction (goat2-host-peer), as at the old path.
pub use goat2_host_peer::rpc::*;

use crate::api::{
    Caller, ErrorCode, OriginReportArgs, ReportDeliveryMode, SurfaceResult, TaskCreateArgs,
    ThreadLaunchArgs, ThreadSendArgs,
};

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
    if args.report_delivery == Some(ReportDeliveryMode::Inbox) {
        return Err(Unshipped::InboxReportDelivery.surface());
    }
    Ok(())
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
    let lead = if worktree {
        "A worktree launch on another host needs cwd or projectId naming a Git repository there."
    } else {
        "thread.launch on another host needs cwd or projectId (a folder or project on that host), or scratch: true for a thread outside any project in that host's default folder."
    };
    Err(SurfaceResult::err(
        ErrorCode::InvalidRequest,
        "remote_target_folder_required",
        format!(
            "{lead} It never falls back to that host's home folder. For coding work pass cwd or projectId with workspaceStrategy: {{type: \"worktree\", baseRef: \"<branch>\"}}."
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
    Ok(())
}

/// Pre-reservation validation for `origin.report`.
#[allow(clippy::result_large_err)]
pub fn precheck_origin_report(args: &OriginReportArgs) -> Result<(), SurfaceResult> {
    let summary = args.summary.trim();
    if summary.is_empty() || summary.encode_utf16().count() > MAX_ORIGIN_REPORT_SUMMARY_UTF16 {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "summary must be 1 to 4000 characters",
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
    }
}
