//! Closed-schema parameter and nested wire types for `PAR-07` thread/queue operations.

use serde::{Deserialize, Serialize};

use super::UsageQueueError;
use super::wire_common::{
    WireMachineRef, deserialize_present_nonnull, deserialize_present_nullable_string,
    validate_absolute_worktree_path, validate_trimmed_bounded,
};
use super::wire_repo_url::{validate_github_repo_slug, validate_https_repo_url};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireGoalControlAction {
    Resume,
    Pause,
    Clear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WirePersistenceControlAction {
    Pause,
    Resume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireWorkspaceRestoreMode {
    Restore,
    Fresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(super) enum WireWorktreeSubmodules {
    Recursive,
    TopLevel,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WireMachineInterest {
    Focus,
    Visible,
    Summary,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(super) enum WireEngineDriver {
    Codex,
    ClaudeAgent,
    Grok,
    Fx,
    Antigravity,
    Opencode,
    Cursor,
    Muse,
    Pi,
    Omo,
    Mhc,
    AcpRegistry { agent_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum WireWorkspaceStrategy {
    Root {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_nonnull"
        )]
        branch: Option<String>,
    },
    Worktree {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_nonnull"
        )]
        base_ref: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_nonnull"
        )]
        branch: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_nonnull"
        )]
        start_from_origin: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_nonnull"
        )]
        submodules: Option<WireWorktreeSubmodules>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_nonnull"
        )]
        repo_url: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_nonnull"
        )]
        github_repo: Option<String>,
    },
    ExistingWorktree {
        worktree_path: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "deserialize_present_nonnull"
        )]
        branch: Option<String>,
    },
}

impl WireWorkspaceStrategy {
    pub(super) fn validated(self) -> Result<Self, UsageQueueError> {
        match self {
            Self::Root { branch } => Ok(Self::Root {
                branch: branch
                    .map(|b| {
                        validate_trimmed_bounded(&b, "workspaceStrategy.branch", 1, 256, false)
                    })
                    .transpose()?,
            }),
            Self::Worktree {
                base_ref,
                branch,
                start_from_origin,
                submodules,
                repo_url,
                github_repo,
            } => {
                if repo_url.is_some() && github_repo.is_some() {
                    return Err(UsageQueueError::invalid_input(
                        "workspaceStrategy",
                        "repoUrl and githubRepo are mutually exclusive",
                    ));
                }
                Ok(Self::Worktree {
                    base_ref: base_ref
                        .map(|r| {
                            validate_trimmed_bounded(&r, "workspaceStrategy.baseRef", 1, 256, false)
                        })
                        .transpose()?,
                    branch: branch
                        .map(|b| {
                            validate_trimmed_bounded(&b, "workspaceStrategy.branch", 1, 256, false)
                        })
                        .transpose()?,
                    start_from_origin,
                    submodules,
                    repo_url: repo_url
                        .map(|u| validate_https_repo_url(&u, "workspaceStrategy.repoUrl"))
                        .transpose()?,
                    github_repo: github_repo
                        .map(|g| validate_github_repo_slug(&g, "workspaceStrategy.githubRepo"))
                        .transpose()?,
                })
            }
            Self::ExistingWorktree {
                worktree_path,
                branch,
            } => Ok(Self::ExistingWorktree {
                worktree_path: validate_absolute_worktree_path(
                    &worktree_path,
                    "workspaceStrategy.worktreePath",
                )?,
                branch: branch
                    .map(|b| {
                        validate_trimmed_bounded(&b, "workspaceStrategy.branch", 1, 256, false)
                    })
                    .transpose()?,
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(super) enum WireStopAgentTarget {
    Thread {
        thread_id: String,
        expected_run_id: String,
    },
    Native {
        driver: WireEngineDriver,
        subagent_id: String,
        expected_run_id: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct GoalControlParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) action: WireGoalControlAction,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PersistenceControlParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) action: WirePersistenceControlAction,
    pub(super) expected_run_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct MergeBackParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) target_thread_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) run_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RestoreThreadWorkspaceParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) mode: WireWorkspaceRestoreMode,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ChangeThreadWorkspaceParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) workspace_strategy: WireWorkspaceStrategy,
    #[serde(default, deserialize_with = "deserialize_present_nullable_string")]
    pub(super) expected_worktree_path: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_present_nullable_string")]
    pub(super) expected_branch: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ReorderQueuedParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) input_ids: Vec<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) expected_queue_revision: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct PromoteToSteerParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) input_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct StopHeldTurnParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) native_turn_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RevertCheckpointParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) turn: Option<i64>,
    pub(super) restore_files: bool,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) undo: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ApproveWorktreeScriptParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) expected_run_id: String,
    pub(super) expected_digest: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ResyncItemParams {
    pub(super) sub_id: String,
    pub(super) item_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RetryThreadParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) skip_setup: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) expected_run_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct EditQueuedParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) input_id: String,
    pub(super) text: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) expected_queue_revision: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ResumeQueueParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) expected_queue_revision: Option<i64>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct StopAgentsParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) targets: Vec<WireStopAgentTarget>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct GetTurnItemParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) thread_id: String,
    pub(super) item_id: String,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) run_id: Option<String>,
    #[serde(default, deserialize_with = "deserialize_present_nonnull")]
    pub(super) machine: Option<WireMachineRef>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SetMachineInterestParams {
    pub(super) req_id: String,
    pub(super) client_request_id: String,
    pub(super) machine: WireMachineRef,
    pub(super) level: WireMachineInterest,
}
