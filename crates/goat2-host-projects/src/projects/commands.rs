//! Project commands: v1 `planProjectCommand` (`apps/server/src/orchestration-v2/ProjectCommands.ts:110-235`
//! @ 916b5ccc1b2) folded with `ProjectStoreV2.apply` (`orchestration-v2/ProjectStore.ts:238-290`), so planning a
//! command against the current row yields the next row. Messages and rules are v1's.

use std::collections::HashSet;

use goat2_contracts::{
    KeyedClientRequestId, KnownProjectIcon, ModelSelection, Project, ProjectIcon, ProjectId,
    ProjectScript, ProjectSecrets, ProjectText, ProjectUpdateInput, TaskFolderMember,
    TaskFolderMemberInput, ThreadEnvMode,
};
use unicode_segmentation::UnicodeSegmentation;

/// v1 MAX_SCRIPT_ID_LENGTH (`packages/contracts/src/keybindings.ts:7`).
pub const MAX_SCRIPT_ID_LENGTH: usize = 24;

/// The retry key of a keyed call (C5-2a receipts): the caller's `clientRequestId` and
/// `goat2_contracts::project_args_digest` of the tool input it decoded. The MCP layer computes the
/// digest; a retry replays only when the key, tool, project and digest all match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectKey {
    pub client_request_id: KeyedClientRequestId,
    pub args_digest: String,
}

/// Input of [crate::projects::Projects::create] (v1 ProjectCreateInput / ProjectCreatePayload).
#[derive(Debug, Clone)]
pub struct ProjectCreate {
    pub project_id: ProjectId,
    pub title: ProjectText,
    /// As the caller wrote it; trimmed, `~` expanded and resolved to the real path by the service.
    pub workspace_root: String,
    /// v1 `createWorkspaceRootIfMissing`.
    pub create_workspace_root_if_missing: bool,
    pub scripts: Option<Vec<ProjectScript>>,
    /// A retry with the same key and arguments replays the first outcome.
    pub key: Option<ProjectKey>,
}

/// v1 ProjectMetaUpdateCommand (ProjectCommands.ts:28-42). `None` leaves a field as it is; for the
/// nullable fields `Some(None)` clears it.
#[derive(Debug, Clone)]
pub struct ProjectPatch {
    pub project_id: ProjectId,
    pub title: Option<ProjectText>,
    /// As the caller wrote it; the service normalizes it before planning.
    pub workspace_root: Option<String>,
    pub default_model_selection: Option<Option<ModelSelection>>,
    pub default_thread_env_mode: Option<Option<ThreadEnvMode>>,
    pub auto_pull: Option<bool>,
    pub repository_actions_enabled: Option<bool>,
    pub favicon_path: Option<Option<ProjectText>>,
    pub project_icon: Option<Option<KnownProjectIcon>>,
    pub scripts: Option<Vec<ProjectScript>>,
    pub pinned: Option<bool>,
    pub archived: Option<bool>,
    /// The task folder's members as the caller sent them (P15-PR5); the service resolves them into
    /// [Self::resolved_member_roots] before planning.
    pub member_roots: Option<Vec<TaskFolderMemberInput>>,
    /// Filled by the service from [Self::member_roots] (real paths, ids, primary); callers leave it
    /// `None`.
    pub resolved_member_roots: Option<Vec<TaskFolderMember>>,
    /// The project's secrets; `Some(None)` removes them.
    pub secrets: Option<Option<ProjectSecrets>>,
    /// A retry with the same key and arguments replays the first outcome.
    pub key: Option<ProjectKey>,
}

impl ProjectPatch {
    /// A patch that changes nothing yet.
    pub fn new(project_id: ProjectId) -> Self {
        Self {
            project_id,
            title: None,
            workspace_root: None,
            default_model_selection: None,
            default_thread_env_mode: None,
            auto_pull: None,
            repository_actions_enabled: None,
            favicon_path: None,
            project_icon: None,
            scripts: None,
            pinned: None,
            archived: None,
            member_roots: None,
            resolved_member_roots: None,
            secrets: None,
            key: None,
        }
    }
}

/// The MCP `project.update` arguments (C5-2a ProjectUpdateInput, v1 ProjectUpdatePayload): absent leaves a
/// field, null clears the nullable ones.
impl From<ProjectUpdateInput> for ProjectPatch {
    fn from(input: ProjectUpdateInput) -> Self {
        Self {
            project_id: input.project_id,
            title: input.title,
            workspace_root: input.workspace_root.map(|root| root.as_str().to_owned()),
            default_model_selection: input.default_model_selection,
            default_thread_env_mode: input
                .default_thread_env_mode
                .map(|mode| mode.map(ThreadEnvMode::from)),
            auto_pull: input.auto_pull,
            repository_actions_enabled: input.repository_actions_enabled,
            favicon_path: input.favicon_path,
            project_icon: input.project_icon,
            scripts: input.scripts,
            pinned: input.pinned,
            archived: input.archived,
            member_roots: input.member_roots,
            resolved_member_roots: None,
            secrets: input.secrets,
            key: None,
        }
    }
}

/// v1 ProjectCommand (ProjectCommands.ts:19-50), with workspace roots already normalized.
#[derive(Debug, Clone)]
pub enum ProjectCommand {
    Create {
        project_id: ProjectId,
        title: ProjectText,
        workspace_root: String,
        scripts: Option<Vec<ProjectScript>>,
    },
    MetaUpdate(Box<ProjectPatch>),
    Delete {
        project_id: ProjectId,
    },
}

impl ProjectCommand {
    pub fn project_id(&self) -> &ProjectId {
        match self {
            Self::Create { project_id, .. } | Self::Delete { project_id } => project_id,
            Self::MetaUpdate(patch) => &patch.project_id,
        }
    }

    pub fn command_type(&self) -> &'static str {
        match self {
            Self::Create { .. } => "project.create",
            Self::MetaUpdate(_) => "project.meta.update",
            Self::Delete { .. } => "project.delete",
        }
    }

    /// The root this command claims, if any (v1 `workspaceRoot` of the command).
    pub fn workspace_root(&self) -> Option<&str> {
        match self {
            Self::Create { workspace_root, .. } => Some(workspace_root),
            Self::MetaUpdate(patch) => patch.workspace_root.as_deref(),
            Self::Delete { .. } => None,
        }
    }
}

/// v1 ProjectCommandRejection (ProjectCommands.ts:52-93).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    /// ProjectCommandInvariantError.
    Invariant { detail: String },
    /// ProjectCommandMissingProjectError.
    MissingProject,
    /// ProjectWorkspaceConflictError.
    WorkspaceConflict {
        workspace_root: String,
        conflicting_project_id: ProjectId,
    },
}

/// v1 isScriptRunCommand(`script.<id>.run`) (keybindings.ts:142-150): 1-24 of `[a-z0-9-]`, a letter or
/// digit first.
pub(crate) fn is_valid_script_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= MAX_SCRIPT_ID_LENGTH
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Resolved task folder members are checked once more here, against the row as it is under the
/// planning lock: one primary member at the (next) root, unique ids, and member scripts with valid
/// ids (an id the member already had may stay, as for project scripts).
fn check_members(
    project: &Project,
    members: &[TaskFolderMember],
    root: &str,
) -> Result<(), String> {
    if members.is_empty() {
        return Ok(());
    }
    let primaries: Vec<_> = members.iter().filter(|m| m.primary).collect();
    if primaries.len() != 1 || primaries[0].path != root {
        return Err(
            "A task folder has exactly one primary member, at its workspace root.".to_owned(),
        );
    }
    let mut ids = HashSet::new();
    for member in members {
        if !ids.insert(member.id.as_str()) {
            return Err(format!("The member id {} is used twice.", member.id));
        }
        let before = project.member_roots.iter().find(|m| m.id == member.id);
        let existing: HashSet<&str> = (before
            .and_then(|m| m.scripts.as_ref())
            .into_iter()
            .flatten())
        .map(|s| s.id.as_str())
        .collect();
        for script in member.scripts.iter().flatten() {
            let id = script.id.as_str();
            if !existing.contains(id) && !is_valid_script_id(id) {
                return Err(format!(
                    "Script IDs must be 1-{MAX_SCRIPT_ID_LENGTH} lowercase letters, digits or hyphens, starting with a letter or digit (member {}).",
                    member.id
                ));
            }
        }
    }
    Ok(())
}

/// Plan `command` against the stored row (`project`, deleted rows included) and the active project that
/// holds the command's workspace root (`workspace_owner`); the result is the row to store.
pub fn plan(
    command: &ProjectCommand,
    project: Option<&Project>,
    workspace_owner: Option<&Project>,
    now: &str,
) -> Result<Project, Rejection> {
    let invariant = |detail: String| Err(Rejection::Invariant { detail });
    let active = project.filter(|p| p.deleted_at.is_none());
    let require_workspace_available = |workspace_root: &str| match workspace_owner {
        Some(owner) if &owner.id != command.project_id() => Err(Rejection::WorkspaceConflict {
            workspace_root: workspace_root.to_owned(),
            conflicting_project_id: owner.id.clone(),
        }),
        _ => Ok(()),
    };
    let root_text = |root: &str| {
        ProjectText::parse(root).map_err(|_| Rejection::Invariant {
            detail: "Workspace roots must not be empty.".to_owned(),
        })
    };

    match command {
        ProjectCommand::Create {
            project_id,
            title,
            workspace_root,
            scripts,
        } => {
            if project.is_some() {
                return invariant(format!(
                    "Project '{project_id}' already exists and cannot be created twice."
                ));
            }
            require_workspace_available(workspace_root)?;
            // project.created payload (ProjectCommands.ts:155-169) applied as ProjectStore.ts:241-259.
            Ok(Project {
                id: project_id.clone(),
                title: title.clone(),
                has_custom_title: None,
                workspace_root: root_text(workspace_root)?,
                repository_identity: None,
                favicon_path: None,
                project_icon: None,
                default_model_selection: None,
                default_thread_env_mode: None,
                // v1 ProjectStore.ts:249 stores autoPull false, and Project carries it (ProjectService.ts:204).
                auto_pull: Some(false),
                repository_actions_enabled: None,
                scripts: scripts.clone().unwrap_or_default(),
                member_roots: Vec::new(),
                secrets: None,
                pinned_at: None,
                archived_at: None,
                created_at: now.to_owned(),
                updated_at: now.to_owned(),
                deleted_at: None,
            })
        }

        ProjectCommand::MetaUpdate(patch) => {
            let Some(project) = active else {
                return Err(Rejection::MissingProject);
            };
            if let Some(Some(KnownProjectIcon::Monogram { text, .. })) = &patch.project_icon
                && text.as_str().graphemes(true).count() > 2
            {
                return invariant(
                    "Project monograms must contain at most two characters.".to_owned(),
                );
            }
            if let Some(scripts) = &patch.scripts {
                // Allow editing or removing persisted invalid script ids, while rejecting new invalid ids.
                let existing: HashSet<&str> =
                    project.scripts.iter().map(|s| s.id.as_str()).collect();
                for script in scripts {
                    let id = script.id.as_str();
                    if !existing.contains(id) && !is_valid_script_id(id) {
                        return invariant(format!(
                            "Script IDs must be 1-{MAX_SCRIPT_ID_LENGTH} lowercase letters, digits or hyphens, starting with a letter or digit (got {} characters).",
                            id.encode_utf16().count()
                        ));
                    }
                }
            }
            // Compared with the row as it is under the planning lock: the current root is no move
            // (v1 drops it, ProjectService.ts:508), any other root must be free.
            let new_root = patch
                .workspace_root
                .as_deref()
                .filter(|root| *root != project.workspace_root.as_str());
            if let Some(root) = new_root {
                require_workspace_available(root)?;
            }
            if patch.member_roots.is_some() && patch.resolved_member_roots.is_none() {
                return invariant(
                    "Task folder members must be resolved by the projects service.".to_owned(),
                );
            }
            // A task folder's primary member is its root: moving the root needs the members too.
            if new_root.is_some()
                && !project.member_roots.is_empty()
                && patch.resolved_member_roots.is_none()
            {
                return invariant(
                    "This project is a task folder with several member folders; send memberRoots together with the new workspaceRoot.".to_owned(),
                );
            }
            let mut next = project.clone();
            if let Some(title) = &patch.title {
                // A title given by a person or agent is custom from now on (ProjectStore.ts:273, 189-194).
                next.title = title.clone();
                next.has_custom_title = Some(true);
            }
            if let Some(root) = new_root {
                next.workspace_root = root_text(root)?;
                // The identity was read for the old root; the host reads the new one (P1:281).
                next.repository_identity = None;
            }
            if let Some(selection) = &patch.default_model_selection {
                next.default_model_selection = selection.clone();
            }
            if let Some(mode) = &patch.default_thread_env_mode {
                next.default_thread_env_mode = mode.clone();
            }
            if let Some(auto_pull) = patch.auto_pull {
                next.auto_pull = Some(auto_pull);
            }
            if let Some(enabled) = patch.repository_actions_enabled {
                next.repository_actions_enabled = Some(enabled);
            }
            if let Some(favicon) = &patch.favicon_path {
                next.favicon_path = favicon.clone();
            }
            if let Some(icon) = &patch.project_icon {
                next.project_icon = icon.clone().map(ProjectIcon::Known);
            }
            if let Some(scripts) = &patch.scripts {
                next.scripts = scripts.clone();
            }
            if let Some(members) = &patch.resolved_member_roots {
                check_members(project, members, next.workspace_root.as_str())
                    .map_err(|detail| Rejection::Invariant { detail })?;
                next.member_roots = members.clone();
            }
            if let Some(secrets) = &patch.secrets {
                next.secrets = secrets.clone().filter(|s| !s.is_empty());
            }
            if patch.secrets.is_some() || patch.resolved_member_roots.is_some() {
                super::task_folder::validate_secrets(&next)
                    .map_err(|detail| Rejection::Invariant { detail })?;
            }
            // Repeating a pin or archive keeps the original time.
            if let Some(pinned) = patch.pinned {
                next.pinned_at =
                    pinned.then(|| project.pinned_at.clone().unwrap_or_else(|| now.to_owned()));
            }
            if let Some(archived) = patch.archived {
                next.archived_at = archived.then(|| {
                    project
                        .archived_at
                        .clone()
                        .unwrap_or_else(|| now.to_owned())
                });
            }
            next.updated_at = now.to_owned();
            Ok(next)
        }

        ProjectCommand::Delete { .. } => {
            let Some(project) = active else {
                return Err(Rejection::MissingProject);
            };
            // Thread children are deleted by the service before this commits.
            let mut next = project.clone();
            next.deleted_at = Some(now.to_owned());
            next.updated_at = now.to_owned();
            Ok(next)
        }
    }
}
