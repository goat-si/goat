//! What a `workspaceStrategy: {type: "snapshot"}` start is refused for before anything is made or sent.

use super::reject_send_input_repo_source;
use crate::api::{ErrorCode, SurfaceResult};
use goat2_contracts::WorkspaceStrategy;

/// A snapshot copies a repository folder and `scratch: true` names none.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub(super) fn reject_snapshot_in_scratch(
    strategy: &WorkspaceStrategy,
    scratch: Option<bool>,
) -> Result<(), SurfaceResult> {
    if matches!(strategy, WorkspaceStrategy::Snapshot {}) && scratch == Some(true) {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "A snapshot copies a repository folder and cannot be combined with scratch: true; pass cwd or projectId.",
            false,
        ));
    }
    Ok(())
}

/// Refuses sending a snapshot launch to a peer lacking
/// [`goat2_host_peer::peer::MESH_CAP_WORKSPACE_SNAPSHOT`], which could not read it.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub fn check_workspace_snapshot_capability(
    peer_host: &str,
    workspace_strategy: Option<&WorkspaceStrategy>,
    supports_workspace_snapshot: bool,
) -> Result<(), SurfaceResult> {
    if matches!(workspace_strategy, Some(WorkspaceStrategy::Snapshot {}))
        && !supports_workspace_snapshot
    {
        return Err(SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "remote_outdated",
            format!(
                "Peer '{peer_host}' does not support snapshot workspaces ({}); update GOAT 2 on that peer or use workspaceStrategy type \"worktree\".",
                goat2_host_peer::peer::MESH_CAP_WORKSPACE_SNAPSHOT
            ),
            false,
        ));
    }
    Ok(())
}

/// [reject_send_input_repo_source] for a send another machine runs. The peer may predate snapshots,
/// and a send has no capability answer to check first.
pub fn reject_forwarded_send_input_strategy(
    strategy: &WorkspaceStrategy,
) -> Result<(), &'static str> {
    if matches!(strategy, WorkspaceStrategy::Snapshot {}) {
        return Err("A snapshot on another machine must be chosen when starting the thread.");
    }
    reject_send_input_repo_source(strategy)
}

#[cfg(test)]
mod tests {
    use super::super::{prepare_ui_remote_repo_strategy, require_remote_launch_folder};
    use super::*;
    use goat2_contracts::ProjectId;

    fn strategy(json: &str) -> WorkspaceStrategy {
        serde_json::from_str(json).unwrap()
    }

    fn refusal(result: Result<(), SurfaceResult>) -> Option<(String, String)> {
        match result {
            Ok(()) => None,
            Err(SurfaceResult::Error { error }) => Some((error.reason, error.message)),
            Err(other) => panic!("{other:?}"),
        }
    }

    /// A snapshot copies a repository folder: it needs one, and `scratch` names none.
    #[test]
    fn a_snapshot_launch_needs_a_folder_and_no_scratch() {
        let project = ProjectId::new("proj_1");
        let snapshot: WorkspaceStrategy = serde_json::from_str(r#"{"type":"snapshot"}"#).unwrap();
        let check = |p, c, s| refusal(require_remote_launch_folder(p, c, s, Some(&snapshot)));
        assert_eq!(check(None, Some("/srv/app"), None), None);
        assert_eq!(check(Some(&project), None, None), None);
        let (reason, message) = check(None, None, None).unwrap();
        assert_eq!(reason, "remote_target_folder_required");
        assert!(message.contains("snapshot"), "{message}");
        for cwd in [None, Some("/srv/app")] {
            let (reason, message) = check(None, cwd, Some(true)).unwrap();
            assert_eq!(reason, "invalid_params");
            assert!(message.contains("scratch"), "{message}");
        }
    }

    #[test]
    fn a_peer_that_predates_snapshots_is_never_sent_one() {
        let snapshot = strategy(r#"{"type":"snapshot"}"#);
        let worktree = strategy(r#"{"type":"worktree","baseRef":"main"}"#);
        let check =
            |s, supported| refusal(check_workspace_snapshot_capability("cc-01", s, supported));
        let (reason, message) = check(Some(&snapshot), false).unwrap();
        assert_eq!(reason, "remote_outdated");
        assert!(message.contains("cc-01"), "{message}");
        assert_eq!(check(Some(&snapshot), true), None);
        assert_eq!(check(Some(&worktree), false), None);
        assert_eq!(check(None, false), None);
        assert!(
            goat2_host_peer::peer::MESH_CAPABILITIES
                .contains(&goat2_host_peer::peer::MESH_CAP_WORKSPACE_SNAPSHOT)
        );

        // A person's start on another machine takes the same check.
        let ui = |supported| {
            prepare_ui_remote_repo_strategy(
                Some(snapshot.clone()),
                None,
                Some("/srv/app"),
                true,
                supported,
                "cc-01",
            )
        };
        assert!(ui(false).is_err());
        assert_eq!(ui(true).unwrap(), Some(snapshot.clone()));
        // A forwarded send has no capability answer to check.
        assert!(reject_forwarded_send_input_strategy(&snapshot).is_err());
        assert!(reject_forwarded_send_input_strategy(&worktree).is_ok());
    }
}
