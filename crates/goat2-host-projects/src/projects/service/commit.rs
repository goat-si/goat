//! Keyed replay, folder lookups and the commit path every change goes through.

use std::fs;
use std::path::Path;

use chrono::Utc;
use goat2_contracts::{
    KnownProjectReceiptError, PROJECTS_FILE_VERSION, Project, ProjectCreateResult, ProjectId,
    ProjectReceipt, ProjectReceiptError, ProjectReceiptStatus, ProjectReceiptStatusKnown,
    ProjectReceiptTool, ProjectReceiptToolKnown, ProjectsFile,
};

use goat2_host_kit::fenced_files::FencedCaller;

use crate::projects::commands::{self, ProjectCommand, ProjectKey, Rejection};
use crate::projects::paths;

use super::{
    PROJECT_RECEIPT_RETENTION_HOURS, Projects, ProjectsError, live_rows, older_than,
    prune_receipts, receipt_error, receipt_tool, rejection_error, sort_rows,
};

impl Projects {
    pub(super) fn check_registration(
        &self,
        id: &ProjectId,
        root: &Path,
    ) -> Result<(), ProjectsError> {
        let fallback = self
            .options
            .home
            .is_none()
            .then(goat2_engine_api::home::home_dir)
            .flatten();
        if !paths::sensitive(root, self.options.home.as_deref().or(fallback.as_deref())) {
            return Ok(());
        }
        if self.policies.acknowledged(root) {
            tracing::warn!(project_id=%id,root=?root,"Host policy acknowledged a sensitive workspace root");
            return Ok(());
        }
        Err(ProjectsError::Invalid {
            project_id: id.clone(),
            detail: "A sensitive workspace root requires an exact host acknowledgement.".into(),
        })
    }

    /// The first outcome of a keyed call, if one is recorded: its stored result or refusal when the
    /// tool, project and arguments match, a refusal when they do not (C5-2a; v1 ProjectService.ts:331-354
    /// and ToolAdmission's argument check). Callers hold the operations lock.
    pub(super) fn replay_result(
        &self,
        key: &ProjectKey,
        tool: ProjectReceiptToolKnown,
        project_id: &ProjectId,
    ) -> Option<Result<ProjectCreateResult, ProjectsError>> {
        let now = Utc::now();
        let retention = chrono::Duration::hours(PROJECT_RECEIPT_RETENTION_HOURS);
        let file = self.lock();
        // An expired receipt no longer counts, even before a write prunes it.
        let receipt = file.receipts.iter().rev().find(|r| {
            r.client_request_id == key.client_request_id && !older_than(&r.at, now, retention)
        })?;
        let refused = |detail: String| ProjectsError::Operation {
            operation: "dispatch-project-command",
            project_id: Some(project_id.clone()),
            detail,
        };
        if receipt.tool != ProjectReceiptTool::from(tool) || &receipt.project_id != project_id {
            return Some(Err(refused(format!(
                "Command {} was already used by {} for {}.",
                key.client_request_id.as_str(),
                receipt.tool.as_str(),
                receipt.project_id
            ))));
        }
        if receipt.args_digest != key.args_digest {
            return Some(Err(refused(format!(
                "Command {} was already used with other arguments.",
                key.client_request_id.as_str()
            ))));
        }
        // A stored outcome whose write was not synced yet: sync now, or keep saying it is not durable.
        if self.undurable.load(std::sync::atomic::Ordering::SeqCst) {
            if let Err(detail) = self.sync_folder() {
                return Some(Err(ProjectsError::NotDurable {
                    operation: "dispatch-project-command",
                    project_id: Some(project_id.clone()),
                    detail,
                }));
            }
            self.undurable
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
        if receipt.status == ProjectReceiptStatus::from(ProjectReceiptStatusKnown::Accepted) {
            return Some(match &receipt.result {
                Some(result) => Ok(result.clone()),
                None => Err(refused(
                    "The accepted command has no stored result.".to_owned(),
                )),
            });
        }
        let rejection = match &receipt.error {
            Some(ProjectReceiptError::Known(KnownProjectReceiptError::WorkspaceConflict {
                workspace_root,
                conflicting_project_id,
            })) => Rejection::WorkspaceConflict {
                workspace_root: workspace_root.as_str().to_owned(),
                conflicting_project_id: conflicting_project_id.clone(),
            },
            Some(ProjectReceiptError::Known(KnownProjectReceiptError::MissingProject)) => {
                Rejection::MissingProject
            }
            Some(ProjectReceiptError::Known(KnownProjectReceiptError::Invariant { detail })) => {
                Rejection::Invariant {
                    detail: detail.clone(),
                }
            }
            _ => {
                return Some(Err(refused(
                    "The command was previously rejected.".to_owned(),
                )));
            }
        };
        Some(Err(rejection_error(project_id, rejection)))
    }

    pub(super) fn replay(
        &self,
        key: &ProjectKey,
        tool: ProjectReceiptToolKnown,
        project_id: &ProjectId,
    ) -> Option<Result<Project, ProjectsError>> {
        self.replay_result(key, tool, project_id)
            .map(|res| res.map(|r| r.project))
    }

    pub(super) fn normalize(
        &self,
        raw: &str,
        create_if_missing: bool,
    ) -> Result<String, ProjectsError> {
        self.normalize_for(raw, create_if_missing, None)
    }

    pub(super) fn normalize_for(
        &self,
        raw: &str,
        create_if_missing: bool,
        fenced: Option<&FencedCaller>,
    ) -> Result<String, ProjectsError> {
        Ok(paths::normalize_workspace_root_for(
            raw,
            self.options.home.as_deref(),
            create_if_missing,
            fenced,
        )?)
    }

    /// The live project that holds `path`: the innermost project whose workspace root or task folder
    /// member (P15-PR5) is `path` or one of its folders, else, for a linked git worktree outside every
    /// root, the project that holds its main checkout. None when `path` is not an existing folder or
    /// nothing holds it. A thread launched with an explicit cwd is filed under this project
    /// (docs/lanes/MCP-T3.md S6).
    pub fn containing(&self, path: &str) -> Option<Project> {
        let real = self.normalize(path.trim(), false).ok()?;
        let projects = self.list(false);
        let held = |dir: &Path| {
            let dir = dir.to_str()?;
            (projects.iter())
                .find(|p| paths::same_folder(p.workspace_root.as_str(), dir))
                .or_else(|| {
                    (projects.iter())
                        .find(|p| (p.member_roots.iter()).any(|m| paths::same_folder(&m.path, dir)))
                })
        };
        if let Some(project) = Path::new(&real).ancestors().find_map(held) {
            return Some(project.clone());
        }
        // A linked worktree's `.git` file names `<main>/.git/worktrees/<name>` (relative to the
        // file's folder if relative), and that folder's `gitdir` file names this `.git` file back.
        let git_file = Path::new(&real)
            .ancestors()
            .map(|d| d.join(".git"))
            .find(|g| g.is_file())?;
        let pointer = fs::read_to_string(&git_file).ok()?;
        let git_dir = git_file
            .parent()?
            .join(pointer.trim().strip_prefix("gitdir:")?.trim());
        let git_dir = fs::canonicalize(git_dir).ok()?;
        let back = fs::read_to_string(git_dir.join("gitdir")).ok()?;
        let linked = git_dir.parent()?.file_name()? == "worktrees"
            && git_dir.parent()?.parent()?.file_name()? == ".git"
            && fs::canonicalize(git_dir.join(back.trim())).ok()?
                == fs::canonicalize(&git_file).ok()?;
        let main = git_dir.parent()?.parent()?.parent()?;
        linked
            .then(|| main.ancestors().find_map(held).cloned())
            .flatten()
    }

    /// The project a new thread is filed under (docs/lanes/MCP-T3.md S6): an explicit project, else the
    /// one that holds `cwd` ([Self::containing]); `Err` names both when the explicit project is not the
    /// one that holds `cwd`. `Ok(None)`: no project chosen, so the caller decides (no cwd) or none.
    pub fn place(
        &self,
        explicit: Option<ProjectId>,
        cwd: Option<&str>,
    ) -> Result<Option<ProjectId>, String> {
        let holder = cwd.and_then(|cwd| self.containing(cwd));
        match (explicit, holder) {
            (Some(pid), holder) if cwd.is_some() && holder.as_ref().is_none_or(|h| h.id != pid) => {
                let owner = holder.map_or("no registered project".to_owned(), |h| {
                    format!("project {} ({})", h.id.as_str(), h.title.as_str())
                });
                Err(format!(
                    "projectId {} does not hold cwd {}: that folder belongs to {owner}. Pass a cwd inside the project, the projectId that holds it, or only one of them.",
                    pid.as_str(),
                    cwd.unwrap_or_default(),
                ))
            }
            (Some(pid), _) => Ok(Some(pid)),
            (None, holder) => Ok(holder.map(|p| p.id)),
        }
    }

    /// ProjectService.getByWorkspaceRoot (ProjectService.ts:392-410): the root is normalized as v1 does
    /// (it must exist, so this stats it and resolves its real path) and matched as the same folder.
    pub fn get_by_workspace_root(
        &self,
        workspace_root: &str,
        include_deleted: bool,
    ) -> Result<Option<Project>, ProjectsError> {
        let raw = workspace_root.trim();
        let normalized = self.normalize(raw, false)?;
        Ok(self
            .lock()
            .projects
            .iter()
            .find(|p| {
                (include_deleted || p.deleted_at.is_none())
                    && paths::same_folder(p.workspace_root.as_str(), &normalized)
            })
            .cloned())
    }

    /// Plan and store one command (ProjectService.commit, ProjectService.ts:276-355). With a key, the
    /// outcome is recorded in the same write: an accepted change with its receipt, a refusal alone; an
    /// unkeyed refusal writes nothing. Callers hold the operations lock.
    pub(super) fn commit(
        &self,
        command: ProjectCommand,
        key: Option<&ProjectKey>,
    ) -> Result<Project, ProjectsError> {
        self.commit_with_error(command, key, None)
    }

    pub(super) fn commit_with_error(
        &self,
        command: ProjectCommand,
        key: Option<&ProjectKey>,
        commit_error: Option<String>,
    ) -> Result<Project, ProjectsError> {
        let project_id = command.project_id().clone();
        if let Some(root) = command.workspace_root() {
            self.check_registration(&project_id, Path::new(root))?;
        }
        let mut file = self.lock();
        let project = file.projects.iter().find(|p| p.id == project_id);
        let owner = command.workspace_root().and_then(|root| {
            file.projects.iter().find(|p| {
                p.deleted_at.is_none() && paths::same_folder(p.workspace_root.as_str(), root)
            })
        });
        let now = Utc::now();
        let at = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let planned = commands::plan(&command, project, owner, &at);
        if key.is_none() && planned.is_err() {
            return planned.map_err(|rejection| rejection_error(&project_id, rejection));
        }
        let mut staged = ProjectsFile {
            version: PROJECTS_FILE_VERSION,
            projects: file.projects.clone(),
            receipts: file.receipts.clone(),
        };
        if let Ok(next) = &planned {
            match staged.projects.iter_mut().find(|p| p.id == project_id) {
                Some(row) => *row = next.clone(),
                None => staged.projects.push(next.clone()),
            }
            sort_rows(&mut staged.projects);
        }
        if let Some(key) = key {
            let (status, result, error) = match &planned {
                Ok(next) => (
                    ProjectReceiptStatusKnown::Accepted,
                    Some(ProjectCreateResult {
                        project: next.clone(),
                        commit_error,
                    }),
                    None,
                ),
                Err(rejection) => (
                    ProjectReceiptStatusKnown::Rejected,
                    None,
                    Some(ProjectReceiptError::Known(receipt_error(rejection))),
                ),
            };
            staged.receipts.push(ProjectReceipt {
                client_request_id: key.client_request_id.clone(),
                tool: receipt_tool(&command).into(),
                project_id: project_id.clone(),
                args_digest: key.args_digest.clone(),
                at: at.clone(),
                status: status.into(),
                result,
                error,
            });
        }
        prune_receipts(&mut staged.receipts, now);
        let not_durable = self.write(&staged, "dispatch-project-command", Some(&project_id))?;
        if planned.is_ok() {
            self.live.send_replace(live_rows(&staged));
        }
        *file = staged;
        if let Some(detail) = not_durable {
            self.undurable
                .store(true, std::sync::atomic::Ordering::SeqCst);
            return Err(ProjectsError::NotDurable {
                operation: "dispatch-project-command",
                project_id: Some(project_id),
                detail,
            });
        }
        planned.map_err(|rejection| rejection_error(&project_id, rejection))
    }

    /// Record an accepted receipt for a keyed call that changed nothing (an open of a live project), in
    /// one atomic write of projects.json, synced like a change. Callers hold the operations lock.
    pub(super) fn record_unchanged(
        &self,
        project: Project,
        key: &ProjectKey,
    ) -> Result<Project, ProjectsError> {
        let mut file = self.lock();
        let now = Utc::now();
        let mut staged = ProjectsFile {
            version: PROJECTS_FILE_VERSION,
            projects: file.projects.clone(),
            receipts: file.receipts.clone(),
        };
        staged.receipts.push(ProjectReceipt {
            client_request_id: key.client_request_id.clone(),
            tool: ProjectReceiptToolKnown::Update.into(),
            project_id: project.id.clone(),
            args_digest: key.args_digest.clone(),
            at: now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            status: ProjectReceiptStatusKnown::Accepted.into(),
            result: Some(ProjectCreateResult {
                project: project.clone(),
                commit_error: None,
            }),
            error: None,
        });
        prune_receipts(&mut staged.receipts, now);
        let not_durable = self.write(&staged, "dispatch-project-command", Some(&project.id))?;
        *file = staged;
        if let Some(detail) = not_durable {
            self.undurable
                .store(true, std::sync::atomic::Ordering::SeqCst);
            return Err(ProjectsError::NotDurable {
                operation: "dispatch-project-command",
                project_id: Some(project.id),
                detail,
            });
        }
        Ok(project)
    }

    /// Store the repository identity read for a live project (P1:281), when it still has the root it was read
    /// for and the identity changed. No receipt and no `updatedAt`: the host derives it (v1 enriched projects with
    /// it on read, ProjectEnrichmentService.ts). Ok(true) when the row changed.
    pub fn set_repository_identity(
        &self,
        project_id: &ProjectId,
        workspace_root: &str,
        identity: Option<goat2_contracts::RepositoryIdentity>,
    ) -> Result<bool, ProjectsError> {
        let _op = self.op_lock();
        let mut file = self.lock();
        let Some(index) = file.projects.iter().position(|p| {
            &p.id == project_id
                && p.deleted_at.is_none()
                && p.workspace_root.as_str() == workspace_root
        }) else {
            return Ok(false);
        };
        if file.projects[index].repository_identity == identity {
            return Ok(false);
        }
        let mut staged = ProjectsFile {
            version: PROJECTS_FILE_VERSION,
            projects: file.projects.clone(),
            receipts: file.receipts.clone(),
        };
        staged.projects[index].repository_identity = identity;
        let not_durable = self.write(&staged, "set-repository-identity", Some(project_id))?;
        self.live.send_replace(live_rows(&staged));
        *file = staged;
        if let Some(detail) = not_durable {
            self.undurable
                .store(true, std::sync::atomic::Ordering::SeqCst);
            return Err(ProjectsError::NotDurable {
                operation: "set-repository-identity",
                project_id: Some(project_id.clone()),
                detail,
            });
        }
        Ok(true)
    }

    /// The replay of a keyed call, if its key has an unexpired receipt (see [Self::replay]), under the
    /// operations lock. For callers that must answer a stored outcome before their own checks.
    pub fn replayed(
        &self,
        key: &ProjectKey,
        tool: ProjectReceiptToolKnown,
        project_id: &ProjectId,
    ) -> Option<Result<Project, ProjectsError>> {
        let _op = self.op_lock();
        self.replay(key, tool, project_id)
    }

    /// The replay of a keyed `create` call, preserving `commitError` for title-only creations.
    pub fn replayed_create(
        &self,
        key: &ProjectKey,
        project_id: &ProjectId,
    ) -> Option<Result<ProjectCreateResult, ProjectsError>> {
        let _op = self.op_lock();
        self.replay_result(key, ProjectReceiptToolKnown::Create, project_id)
    }
}
