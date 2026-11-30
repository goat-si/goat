//! The UI's project frames on the real host (C5-15 `create_project` / `update_project` / `delete_project` /
//! `open_project_folder`), over [Projects]. Each frame's fields decode into the MCP tool input it lays flat
//! (`ProjectCreateInput` / `ProjectUpdateInput` / `ProjectDeleteInput`), so the frame and the tool share one set
//! of rules and one retry key: the frame's `clientRequestId` with `project_args_digest` of that input.
//!
//! v1 @ 916b5ccc1b2: `apps/server/src/mcp/toolkits/project/handlers.ts:153-215` (create: no default model on
//! create, the project id derived from the command id), `apps/server/src/project/ProjectService.ts:64-103`
//! (the error tags), `apps/web/src/hooks/useOpenLocalWorkspace.ts:55-86` (open).

use std::sync::Arc;

use goat2_contracts::{
    AgentSurfaceErrorCode, KeyedClientRequestId, Project, ProjectCreateInput, ProjectCreateResult,
    ProjectDeleteInput, ProjectId, ProjectOpened, ProjectUpdateInput, ThreadId,
    project_args_digest,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{ProjectCreate, ProjectKey, ProjectPatch, ProjectThreads, Projects, ProjectsError};
use crate::api::CommandError;
use crate::store::ThreadStore;

/// A refusal, boxed (a CommandError is large).
pub type Fail = Box<CommandError>;

/// What a project frame answers with.
#[derive(Debug)]
pub enum FrameAnswer {
    Created(ProjectCreateResult),
    Project(Project),
    Opened(ProjectOpened),
}

/// A decoded project frame, ready to run on a blocking thread (the service writes and syncs a file).
pub enum ProjectFrame {
    Create {
        input: ProjectCreateInput,
        key: ProjectKey,
        project_id: ProjectId,
    },
    Update {
        input: ProjectUpdateInput,
        key: ProjectKey,
    },
    Delete {
        input: ProjectDeleteInput,
        key: ProjectKey,
    },
    Open {
        workspace_root: String,
        key: ProjectKey,
        project_id: ProjectId,
    },
}

fn invalid(message: impl Into<String>) -> Fail {
    Box::new(refusal(
        AgentSurfaceErrorCode::InvalidRequest,
        "project_invalid",
        message,
    ))
}

fn refusal(code: AgentSurfaceErrorCode, reason: &str, message: impl Into<String>) -> CommandError {
    CommandError {
        code,
        reason: reason.to_owned(),
        message: message.into(),
        retryable: false,
        details: None,
    }
}

/// The frame's own fields without `type`, `reqId` and `clientRequestId`, decoded as the tool input.
fn tool_input<T: DeserializeOwned>(frame: &Value) -> Result<T, Fail> {
    let mut fields = frame.as_object().cloned().unwrap_or_default();
    for name in ["type", "reqId", "clientRequestId"] {
        fields.remove(name);
    }
    serde_json::from_value(Value::Object(fields)).map_err(|e| invalid(e.to_string()))
}

fn key_of<T: serde::Serialize>(client_request_id: &str, input: &T) -> Result<ProjectKey, Fail> {
    let client_request_id: KeyedClientRequestId =
        serde_json::from_value(Value::String(client_request_id.to_owned()))
            .map_err(|e| invalid(e.to_string()))?;
    Ok(ProjectKey {
        client_request_id,
        args_digest: project_args_digest(input).map_err(|e| invalid(e.to_string()))?,
    })
}

/// The id a keyed create gives its project: derived from the key, as v1 makes it from the command id
/// (handlers.ts:200-202), so a retry names the same project and replays its receipt.
fn project_id_for(tool: &str, client_request_id: &str) -> ProjectId {
    let digest = Sha256::digest(format!("{tool}\0{client_request_id}").as_bytes());
    let hex: String = digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
    ProjectId::new(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
}

impl ProjectFrame {
    /// Decode a project frame (its JSON as received); anything else is `None`.
    pub fn decode(frame: &Value) -> Option<Result<Self, Fail>> {
        let kind = frame.get("type")?.as_str()?;
        let client_request_id = frame.get("clientRequestId")?.as_str()?.to_owned();
        Some(match kind {
            "create_project" => (|| {
                let input: ProjectCreateInput = tool_input(frame)?;
                let key = key_of(&client_request_id, &input)?;
                Ok(Self::Create {
                    input,
                    key,
                    project_id: project_id_for("create_project", &client_request_id),
                })
            })(),
            "update_project" => (|| {
                let input: ProjectUpdateInput = tool_input(frame)?;
                let key = key_of(&client_request_id, &input)?;
                Ok(Self::Update { input, key })
            })(),
            "delete_project" => (|| {
                let input: ProjectDeleteInput = tool_input(frame)?;
                let key = key_of(&client_request_id, &input)?;
                Ok(Self::Delete { input, key })
            })(),
            "open_project_folder" => (|| {
                let workspace_root = frame
                    .get("workspaceRoot")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("workspaceRoot is required"))?
                    .to_owned();
                let key = key_of(
                    &client_request_id,
                    &serde_json::json!({ "workspaceRoot": workspace_root }),
                )?;
                Ok(Self::Open {
                    workspace_root,
                    key,
                    project_id: project_id_for("open_project_folder", &client_request_id),
                })
            })(),
            _ => return None,
        })
    }

    /// Run it (blocking: the service writes and syncs `projects.json`).
    pub fn run(
        self,
        projects: &Projects,
        threads: &dyn ProjectThreads,
    ) -> Result<FrameAnswer, Fail> {
        match self {
            Self::Create {
                input,
                key,
                project_id,
            } => {
                // v1 handlers.ts:158-199: creating records no default model (only an update does), so one
                // given here would be dropped silently; refuse it instead.
                if input.default_model_selection.is_some() {
                    return Err(invalid(
                        "Creating a project does not set its default model; set defaultModelSelection afterwards with update_project.",
                    ));
                }
                // v1 starts a title-only project in GOAT's own projects folder (ManagedProjectFolders); that
                // folder service is not in this host build yet.
                let Some(workspace_root) = input.workspace_root else {
                    return Err(Box::new(refusal(
                        AgentSurfaceErrorCode::Unavailable,
                        "not_available",
                        "Creating a project from its title alone is not available in this host build yet; choose a folder.",
                    )));
                };
                let project = projects
                    .create(ProjectCreate {
                        project_id,
                        title: input.title,
                        workspace_root: workspace_root.as_str().to_owned(),
                        create_workspace_root_if_missing: input
                            .create_workspace_root_if_missing
                            .unwrap_or(false),
                        scripts: input.scripts,
                        key: Some(key),
                    })
                    .map_err(|e| Box::new(project_error(e)))?;
                Ok(FrameAnswer::Created(ProjectCreateResult {
                    project,
                    commit_error: None,
                }))
            }
            Self::Update { input, key } => {
                let mut patch = ProjectPatch::from(input);
                patch.key = Some(key);
                Ok(FrameAnswer::Project(
                    projects
                        .update(patch)
                        .map_err(|e| Box::new(project_error(e)))?,
                ))
            }
            Self::Delete { input, key } => {
                let force = input.force.unwrap_or(false);
                // A stored outcome for this key comes first (a retry, or a reuse with other arguments).
                if let Some(replayed) = projects.replayed(
                    &key,
                    goat2_contracts::ProjectReceiptToolKnown::Delete,
                    &input.project_id,
                ) {
                    return replayed
                        .map(FrameAnswer::Project)
                        .map_err(|e| Box::new(project_error(e)));
                }
                // This build cannot delete threads (delete_thread is not available yet), so a forced delete
                // of a project that has threads is a missing capability, said before anything is touched.
                // Without force the service's own project_not_empty refusal applies.
                if force
                    && threads
                        .thread_ids(&input.project_id)
                        .is_ok_and(|ids| !ids.is_empty())
                {
                    return Err(Box::new(refusal(
                        AgentSurfaceErrorCode::Unavailable,
                        "not_available",
                        "Deleting a project together with its threads is not available in this host build yet; delete or move its threads first.",
                    )));
                }
                Ok(FrameAnswer::Project(
                    projects
                        .delete(&input.project_id, force, Some(&key), threads)
                        .map_err(|e| match e {
                            // A thread that appeared after the check above reaches the locked cascade,
                            // whose delete_thread cannot delete in this build: still the missing
                            // capability, refused before the project changed.
                            ProjectsError::Operation {
                                operation: "delete-thread",
                                ..
                            } => Box::new(refusal(
                                AgentSurfaceErrorCode::Unavailable,
                                "not_available",
                                "Deleting a project together with its threads is not available in this host build yet; delete or move its threads first.",
                            )),
                            other => Box::new(project_error(other)),
                        })?,
                ))
            }
            Self::Open {
                workspace_root,
                key,
                project_id,
            } => {
                let (project, created) = projects
                    .open_folder(&workspace_root, project_id, Some(key))
                    .map_err(|e| Box::new(project_error(e)))?;
                Ok(FrameAnswer::Opened(ProjectOpened { project, created }))
            }
        }
    }
}

/// The project a new thread starts in (C5-22 `start_thread` projectId; MCP `thread.start` uses the
/// same rule): an unknown or deleted project is not_found / project_not_found (as the project frames
/// answer), an archived one failed_precondition / project_archived (a GOAT 2 reason).
pub fn project_for_new_thread(
    projects: &Projects,
    project_id: &goat2_contracts::ProjectId,
) -> Result<Project, Box<CommandError>> {
    use AgentSurfaceErrorCode as Code;
    match projects.get(project_id, false) {
        None => Err(Box::new(refusal(
            Code::NotFound,
            "project_not_found",
            format!("no project {}", project_id.as_str()),
        ))),
        Some(project) if project.archived_at.is_some() => Err(Box::new(refusal(
            Code::FailedPrecondition,
            "project_archived",
            format!(
                "project {} is archived; unarchive it before starting a thread in it",
                project_id.as_str()
            ),
        ))),
        Some(project) => Ok(project),
    }
}

/// v1 ProjectServiceError tags (ProjectService.ts:64-103) in snake case, as C5-15 documents them;
/// v1 ProjectOperationError (a missing or non-directory folder, a store that cannot be read or written)
/// is unavailable / project_operation.
pub fn project_error(error: ProjectsError) -> CommandError {
    use AgentSurfaceErrorCode as Code;
    let message = error.to_string();
    match error {
        ProjectsError::NotFound { .. } => refusal(Code::NotFound, "project_not_found", message),
        ProjectsError::Conflict { .. } => refusal(Code::Conflict, "project_conflict", message),
        ProjectsError::NotEmpty { .. } => {
            refusal(Code::FailedPrecondition, "project_not_empty", message)
        }
        ProjectsError::Invalid { .. } => *invalid(message),
        // A key reused for another tool, project or arguments.
        ProjectsError::Operation {
            operation: "dispatch-project-command",
            ..
        } => refusal(Code::Conflict, "idempotency_conflict", message),
        ProjectsError::Workspace(_)
        | ProjectsError::Unreadable { .. }
        | ProjectsError::Busy { .. }
        | ProjectsError::NotDurable { .. }
        | ProjectsError::Operation { .. } => {
            refusal(Code::Unavailable, "project_operation", message)
        }
    }
}

/// A project's threads over the host's card index, for `delete_project`.
pub struct StoreThreads(pub Arc<dyn ThreadStore>);

impl ProjectThreads for StoreThreads {
    fn thread_ids(&self, project_id: &ProjectId) -> Result<Vec<ThreadId>, String> {
        let mut cards: Vec<_> = self
            .0
            .cards()
            .into_iter()
            .filter(|c| c.project_id.as_ref() == Some(project_id))
            .collect();
        // Newest first (v1 ProjectService.ts:600).
        cards.sort_by_key(|c| std::cmp::Reverse(c.card_seq));
        Ok(cards.into_iter().map(|c| c.id).collect())
    }

    fn delete_thread(&self, _thread_id: &ThreadId) -> Result<(), String> {
        // Thread deletion (its running-thread refusal and card_removed) is the host's delete_thread
        // command, which this build does not have yet; a forced delete of a project with threads stops here.
        Err("Deleting threads is not available in this host build yet.".to_owned())
    }
}
