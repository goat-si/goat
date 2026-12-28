//! Creating projects (named, verified, keyed and published) and the setup script approvals.

use std::fs;
use std::path::Path;

use goat2_contracts::{
    Project, ProjectCreateResult, ProjectId, ProjectReceiptToolKnown, ProjectText,
};

use goat2_host_kit::fenced_files::FencedCaller;

use crate::projects::commands::{self, ProjectCommand, ProjectCreate, ProjectKey};
use crate::projects::paths;

use super::{Projects, ProjectsError};

impl Projects {
    /// Create a title-only project in `<dataDir>/projects/<slug>` (v1 `ManagedProjectFolders.createNamedProject`,
    /// `ManagedProjectFolders.ts:527-565` @ 916b5ccc1b2): claims a free folder, scaffolds a Git repo
    /// with README and SVG icon, attempts an initial commit, and registers the project.
    pub fn create_named(
        &self,
        project_id: ProjectId,
        title: ProjectText,
        key: Option<ProjectKey>,
    ) -> Result<ProjectCreateResult, ProjectsError> {
        self.create_named_with_git(project_id, title, key, None)
    }

    /// [Self::create_named] with an explicit `git` executable (for tests).
    pub fn create_named_with_git(
        &self,
        project_id: ProjectId,
        title: ProjectText,
        key: Option<ProjectKey>,
        git_bin: Option<&Path>,
    ) -> Result<ProjectCreateResult, ProjectsError> {
        // Replay before touching disk so retries never claim a second folder.
        if let Some(key) = &key {
            let _op = self.op_lock();
            if let Some(replayed) =
                self.replay_result(key, ProjectReceiptToolKnown::Create, &project_id)
            {
                return replayed;
            }
        }
        let outcome = crate::projects::named::claim_and_scaffold(
            &self.named_projects_root(),
            title.as_str(),
            git_bin,
        )?;
        let raw_root = outcome.workspace_root.display().to_string();
        let remove_if_unowned = || {
            let unowned = self
                .get_by_workspace_root(&raw_root, false)
                .ok()
                .flatten()
                .is_none();
            if unowned {
                let _ = fs::remove_dir_all(&outcome.workspace_root);
            }
        };

        let _op = self.op_lock();
        if let Some(key) = &key
            && let Some(replayed) =
                self.replay_result(key, ProjectReceiptToolKnown::Create, &project_id)
        {
            remove_if_unowned();
            return replayed;
        }
        let workspace_root = match self.normalize(&raw_root, false) {
            Ok(root) => root,
            Err(err) => {
                remove_if_unowned();
                return Err(err);
            }
        };
        match self.commit_with_error(
            ProjectCommand::Create {
                project_id,
                title,
                workspace_root,
                scripts: None,
            },
            key.as_ref(),
            outcome.commit_error.clone(),
        ) {
            Ok(project) => Ok(ProjectCreateResult {
                project,
                commit_error: outcome.commit_error,
            }),
            Err(err) => {
                // Keep the folder if the project was registered (NotDurable) or another project owns it (Conflict).
                if !matches!(
                    err,
                    ProjectsError::Conflict { .. } | ProjectsError::NotDurable { .. }
                ) {
                    remove_if_unowned();
                }
                Err(err)
            }
        }
    }

    /// ProjectService.create (ProjectService.ts:457-480).
    /// A keyed retry replays the first outcome before the folder is looked at again.
    pub fn create(&self, input: ProjectCreate) -> Result<Project, ProjectsError> {
        let _op = self.op_lock();
        self.create_locked(input, None).map(|(project, _)| project)
    }

    /// Register a project whose `workspace_root` was already canonically verified by handle
    /// (e.g., immediately after atomic clone publication), committing without re-canonicalizing
    /// the pathname via `self.normalize`.
    pub fn create_verified(&self, input: ProjectCreate) -> Result<Project, ProjectsError> {
        let _op = self.op_lock();
        if let Some(key) = &input.key
            && let Some(replayed) =
                self.replay(key, ProjectReceiptToolKnown::Create, &input.project_id)
        {
            return replayed;
        }
        let workspace_root = match ProjectText::parse(&input.workspace_root) {
            Ok(root) => root.as_str().to_owned(),
            Err(_) => {
                return Err(ProjectsError::Invalid {
                    project_id: input.project_id.clone(),
                    detail: "Workspace roots must not be empty.".to_owned(),
                });
            }
        };
        self.commit(
            ProjectCommand::Create {
                project_id: input.project_id,
                title: input.title,
                workspace_root,
                scripts: input.scripts,
            },
            input.key.as_ref(),
        )
    }

    pub fn create_with_replay(
        &self,
        input: ProjectCreate,
    ) -> Result<(Project, bool), ProjectsError> {
        self.create_for(input, None)
    }

    /// [Self::create_with_replay] for an agent, fenced when it runs behind the Vault fence.
    pub fn create_for(
        &self,
        input: ProjectCreate,
        fenced: Option<&FencedCaller>,
    ) -> Result<(Project, bool), ProjectsError> {
        let _op = self.op_lock();
        self.create_locked(input, fenced)
    }

    /// Register a newly cloned project while atomically publishing its staged clone directory ONLY
    /// after idempotency replay and project-plan pre-checks succeed against the LIVE publish path.
    ///
    /// `stage_op` is invoked at most twice under `self.op_lock()`:
    /// - `stage_op(None)` resolves and verifies the live publish path BEFORE conflict planning;
    /// - `stage_op(Some(expected_path))` publishes ONLY after replay and plan checks succeed.
    ///
    /// If replay, live-path verification, validation, or plan checks reject, `stage_op(Some(_))`
    /// is never called so the destination is never touched and the caller can safely discard only
    /// its private staging directory.
    pub fn create_with_publish<F, E>(
        &self,
        input: ProjectCreate,
        mut stage_op: F,
    ) -> Result<Result<Project, ProjectsError>, E>
    where
        F: FnMut(Option<&std::path::Path>) -> Result<std::path::PathBuf, E>,
    {
        let _op = self.op_lock();
        if let Some(key) = &input.key
            && let Some(replayed) =
                self.replay(key, ProjectReceiptToolKnown::Create, &input.project_id)
        {
            return Ok(replayed);
        }
        let target_path = stage_op(None)?;
        if let Err(error) = self.check_registration(&input.project_id, &target_path) {
            return Ok(Err(error));
        }
        let target_str = target_path.to_string_lossy();
        let raw = match ProjectText::parse(&target_str) {
            Ok(raw) => raw,
            Err(_) => {
                return Ok(Err(ProjectsError::Invalid {
                    project_id: input.project_id.clone(),
                    detail: "Workspace roots must not be empty.".to_owned(),
                }));
            }
        };
        let planned_rejection = {
            let file = self.lock();
            let project = file.projects.iter().find(|p| p.id == input.project_id);
            let owner = file.projects.iter().find(|p| {
                p.deleted_at.is_none()
                    && paths::same_folder(p.workspace_root.as_str(), raw.as_str())
            });
            let preview = ProjectCommand::Create {
                project_id: input.project_id.clone(),
                title: input.title.clone(),
                workspace_root: raw.as_str().to_owned(),
                scripts: input.scripts.clone(),
            };
            commands::plan(&preview, project, owner, "1970-01-01T00:00:00.000Z").is_err()
        };
        if planned_rejection {
            return Ok(self.commit(
                ProjectCommand::Create {
                    project_id: input.project_id,
                    title: input.title,
                    workspace_root: raw.as_str().to_owned(),
                    scripts: input.scripts,
                },
                input.key.as_ref(),
            ));
        }
        let published_path = stage_op(Some(&target_path))?;
        // Stored and returned in its plain form on Windows (canonicalize-verbatim-path); the kernel and policy checks
        // above ran on the canonical path.
        let published_str = goat2_engine_api::verbatim::plain_path(&published_path)
            .to_string_lossy()
            .into_owned();
        // `published_path` was already verified by kernel fd realpath + inode + policy inside
        // `stage_op(Some(&target_path))`; commit it directly without re-canonicalizing the
        // pathname (which could follow a post-publish symlink swap).
        let workspace_root = match ProjectText::parse(&published_str) {
            Ok(root) => root.as_str().to_owned(),
            Err(_) => {
                return Ok(Err(ProjectsError::Invalid {
                    project_id: input.project_id.clone(),
                    detail: "Workspace roots must not be empty.".to_owned(),
                }));
            }
        };
        Ok(self.commit(
            ProjectCommand::Create {
                project_id: input.project_id,
                title: input.title,
                workspace_root,
                scripts: input.scripts,
            },
            input.key.as_ref(),
        ))
    }

    pub(super) fn create_locked(
        &self,
        input: ProjectCreate,
        fenced: Option<&FencedCaller>,
    ) -> Result<(Project, bool), ProjectsError> {
        if let Some(key) = &input.key
            && let Some(replayed) =
                self.replay(key, ProjectReceiptToolKnown::Create, &input.project_id)
        {
            return replayed.map(|project| (project, true));
        }
        let raw =
            ProjectText::parse(&input.workspace_root).map_err(|_| ProjectsError::Invalid {
                project_id: input.project_id.clone(),
                detail: "Workspace roots must not be empty.".to_owned(),
            })?;
        if input.create_workspace_root_if_missing {
            let target = paths::prospective_root(raw.as_str(), self.options.home.as_deref())?;
            self.check_registration(&input.project_id, &target)?;
        }
        let workspace_root =
            self.normalize_for(raw.as_str(), input.create_workspace_root_if_missing, fenced)?;
        self.commit(
            ProjectCommand::Create {
                project_id: input.project_id,
                title: input.title,
                workspace_root,
                scripts: input.scripts,
            },
            input.key.as_ref(),
        )
        .map(|project| (project, false))
    }

    /// Synchronizes SHA-256 setup script approvals for a person-configured project.
    ///
    /// Synchronizes setup-script SHA-256 approvals when a person explicitly saves project scripts.
    ///
    /// Must ONLY be called from person-authenticated UI paths (`core/commands.rs`), never from
    /// agent/bot MCP paths (`core/mcp_ops.rs`), so agents cannot self-approve their own scripts.
    pub fn sync_setup_script_approval(&self, project: &Project) {
        let Some(data_dir) = self.options.path.parent() else {
            return;
        };
        if let Err(err) = crate::worktree::setup_script::sync_project_setup_script_approval(
            data_dir,
            Path::new(project.workspace_root.as_str()),
            &project.scripts,
        ) {
            tracing::warn!(
                target: "goat2_host_projects::projects::service",
                project_id = %project.id,
                %err,
                "could not persist SHA-256 approval for project setup script"
            );
        }
    }

    /// Seeds setup-script SHA-256 approval (resolving `project.scripts` or `goat.json`) for a
    /// newly created/opened project only if no setup-script approval already exists for its root.
    ///
    /// Must ONLY be called from person-authenticated UI paths (`core/commands.rs` /
    /// `Projects::open_folder`), never from agent/bot MCP paths (`core/mcp_ops.rs`).
    pub fn seed_setup_script_approval_if_unapproved(&self, project: &Project) {
        if project.scripts.is_empty() && project.repository_actions_enabled == Some(false) {
            return;
        }
        let Some(data_dir) = self.options.path.parent() else {
            return;
        };
        if let Err(err) =
            crate::worktree::setup_script::seed_project_setup_script_approval_if_unapproved(
                data_dir,
                Path::new(project.workspace_root.as_str()),
                &project.scripts,
            )
        {
            tracing::warn!(
                target: "goat2_host_projects::projects::service",
                project_id = %project.id,
                %err,
                "could not seed SHA-256 approval for project setup script"
            );
        }
    }

    /// Explicitly approves a setup script for a live project and persists its SHA-256 digest to
    /// `<data_dir>/approved-setup-scripts.json`.
    ///
    /// When `script` is `None`, resolves the project's effective setup script via the unified
    /// [`crate::worktree::setup_script::resolve_setup_script`] helper (`project.scripts` with
    /// `goat.json` / `t3.json` fallback inside `worktree` or `project.workspace_root`).
    pub fn approve_setup_script(
        &self,
        project_id: &ProjectId,
        worktree: Option<&Path>,
        script: Option<&crate::worktree::setup_script::ProjectScriptSpec>,
    ) -> Result<String, ProjectsError> {
        let _op = self.op_lock();
        let project = self
            .get(project_id, false)
            .ok_or_else(|| ProjectsError::NotFound {
                project_id: project_id.clone(),
            })?;
        let data_dir = self
            .options
            .path
            .parent()
            .ok_or_else(|| ProjectsError::Operation {
                operation: "approve-setup-script",
                project_id: Some(project_id.clone()),
                detail: "projects.json has no parent directory".to_owned(),
            })?;
        let project_root = Path::new(project.workspace_root.as_str());
        let wt = worktree.unwrap_or(project_root);
        if project.scripts.is_empty() && project.repository_actions_enabled == Some(false) {
            return Err(ProjectsError::Invalid {
                project_id: project_id.clone(),
                detail: "Repository actions are disabled for this project.".to_owned(),
            });
        }
        let resolved;
        let spec = match script {
            Some(spec) => spec,
            None => {
                resolved =
                    crate::worktree::setup_script::resolve_setup_script(&project.scripts, wt)
                        .ok_or_else(|| ProjectsError::Invalid {
                            project_id: project_id.clone(),
                            detail: "Project has no runOnWorktreeCreate setup script to approve."
                                .to_owned(),
                        })?;
                &resolved
            }
        };
        crate::worktree::setup_script::replace_project_setup_script_approval(
            data_dir,
            project_root,
            wt,
            spec,
        )
        .map_err(|err| ProjectsError::Operation {
            operation: "approve-setup-script",
            project_id: Some(project_id.clone()),
            detail: err.to_string(),
        })
    }
}
