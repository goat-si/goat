//! What a `workflow.run` may use besides its workspace: named loopback ports and paths a person approved.

use std::path::Path;

use goat2_sandbox::{
    ApprovalDecision, FilesystemAskGrant, FilesystemAskRule, SandboxError, SandboxPolicy,
    evaluate_filesystem_access,
};

use crate::workflow_sandbox::{WorkflowError, default_workflow_read_paths};

/// Most paths one run may ask for: a person reads every one of them on the approval card.
pub const MAX_WORKFLOW_ASKS: usize = 16;

/// Access added to one run's sandbox policy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowExtraAccess {
    /// Loopback TCP ports. Empty with `loopback_only` means every loopback port.
    pub allow_local_ports: Vec<u16>,
    /// Paths a person approved for this run.
    pub filesystem: Vec<FilesystemAskGrant>,
}

/// `asks` with each path as it resolves now, which is what the card shows and the approval binds. A
/// path that cannot be resolved stays as given and is refused by [evaluate_workflow_asks].
pub fn resolve_workflow_asks(asks: &[FilesystemAskRule]) -> Vec<FilesystemAskRule> {
    asks.iter()
        .map(|ask| FilesystemAskRule {
            path: std::fs::canonicalize(&ask.path).unwrap_or_else(|_| ask.path.clone()),
            ..ask.clone()
        })
        .collect()
}

/// Decide each ask against what a run in `workspace_root` has anyway.
pub fn evaluate_workflow_asks(
    workspace_root: &Path,
    allow_workspace_write: bool,
    asks: &[FilesystemAskRule],
) -> Result<Vec<ApprovalDecision>, WorkflowError> {
    if asks.len() > MAX_WORKFLOW_ASKS {
        return Err(WorkflowError::InvalidInput(format!(
            "filesystemAsk takes at most {MAX_WORKFLOW_ASKS} paths"
        )));
    }
    let mut read_paths = default_workflow_read_paths();
    read_paths.push(workspace_root.to_path_buf());
    let policy = SandboxPolicy {
        read_paths,
        write_paths: allow_workspace_write
            .then(|| workspace_root.to_path_buf())
            .into_iter()
            .collect(),
        ..SandboxPolicy::default()
    };
    asks.iter()
        .map(|ask| {
            let policy = SandboxPolicy {
                filesystem_ask: vec![ask.clone()],
                ..policy.clone()
            };
            match evaluate_filesystem_access(&policy, &ask.path, ask.access) {
                // It resolves elsewhere since [resolve_workflow_asks]: not what the person sees.
                Ok(ApprovalDecision::Ask { requested_path, .. }) if requested_path != ask.path => {
                    Ok(ApprovalDecision::Deny {
                        path: ask.path.clone(),
                        reason: "the path now resolves somewhere else".to_owned(),
                    })
                }
                Ok(decision) => Ok(decision),
                // The policy refuses the rule itself: no approval may open this path.
                Err(SandboxError::InvalidPath {
                    field: "filesystem_ask",
                    reason,
                    ..
                }) => Ok(ApprovalDecision::Deny {
                    path: ask.path.clone(),
                    reason: reason.to_owned(),
                }),
                Err(err) => Err(WorkflowError::SandboxRequired(err.to_string())),
            }
        })
        .collect()
}
