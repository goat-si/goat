//! Bootstrap, opening a folder, updates, deletes and the one-time import of `projects.json`.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use chrono::Utc;
use goat2_contracts::{
    PROJECTS_FILE_VERSION, Project, ProjectId, ProjectReceiptTool, ProjectReceiptToolKnown,
    ProjectText, ProjectsFile,
};

use goat2_host_kit::fenced_files::FencedCaller;

use crate::projects::commands::{ProjectCommand, ProjectCreate, ProjectKey, ProjectPatch};

use super::{
    DELETE_CASCADE_ROUNDS, PROJECT_RECEIPT_RETENTION_HOURS, ProjectThreads, Projects,
    ProjectsError, infer_project_title_from_path, live_rows, older_than, random_hex, sort_rows,
};

impl Projects {
    /// ProjectService.bootstrap (ProjectService.ts:531-537): the active project of that folder, or a
    /// new one. `true` when it was created. Lookup and create run under one lock.
    pub fn bootstrap(&self, input: ProjectCreate) -> Result<(Project, bool), ProjectsError> {
        let _op = self.op_lock();
        if let Some(existing) = self.get_by_workspace_root(&input.workspace_root, false)? {
            return Ok((existing, false));
        }
        Ok((self.create_locked(input, None)?.0, true))
    }

    /// The host step of v1's open-workspace activation (C5-15 `open_project_folder`;
    /// `apps/web/src/hooks/useOpenLocalWorkspace.ts:55-86` @ 916b5ccc1b2): the live project of that
    /// folder, unarchived first when it is archived (v1 :80-86), or a new project titled after the folder
    /// ([infer_project_title_from_path]) with no scripts and no auto-created folder (v1 :55-64). `true` when
    /// it was created. Lookup, unarchive and create run under one operations lock.
    ///
    /// Keyed: the key's receipt is consulted before the folder is looked at, so a retry (also after a
    /// restart) replays the first outcome through [Self::replay] (argument check, expiry, durability):
    /// a create receipt for `project_id` is `created: true`, an unarchive receipt is `created: false`,
    /// anything else refuses the reuse. An open that only finds a live project changes nothing and
    /// records nothing; its retry answers the same again.
    pub fn open_folder(
        &self,
        workspace_root: &str,
        project_id: ProjectId,
        key: Option<ProjectKey>,
    ) -> Result<(Project, bool), ProjectsError> {
        let _op = self.op_lock();
        if let Some(key) = &key {
            let seen = {
                let now = Utc::now();
                let retention = chrono::Duration::hours(PROJECT_RECEIPT_RETENTION_HOURS);
                self.lock()
                    .receipts
                    .iter()
                    .rev()
                    .find(|r| {
                        r.client_request_id == key.client_request_id
                            && !older_than(&r.at, now, retention)
                    })
                    .map(|r| (r.tool.clone(), r.project_id.clone()))
            };
            if let Some((tool, receipt_project)) = seen {
                let (known, created) =
                    if tool == ProjectReceiptTool::from(ProjectReceiptToolKnown::Create) {
                        (ProjectReceiptToolKnown::Create, true)
                    } else {
                        (ProjectReceiptToolKnown::Update, false)
                    };
                // A create receipt must be this open's own project; replay refuses any other tool,
                // project or arguments.
                let expected = if created {
                    &project_id
                } else {
                    &receipt_project
                };
                if let Some(replayed) = self.replay(key, known, expected) {
                    return replayed.map(|p| (p, created));
                }
            }
        }
        if let Some(existing) = self.get_by_workspace_root(workspace_root, false)? {
            if existing.archived_at.is_none() {
                // Nothing changes, but a keyed open still records its answer (as an accepted update
                // receipt), written and synced like any change: a retry replays it even after the
                // project was archived or deleted, and the key cannot be reused for other arguments.
                let project = match &key {
                    Some(key) => self.record_unchanged(existing, key)?,
                    None => existing,
                };
                return Ok((project, false));
            }
            let mut patch = ProjectPatch::new(existing.id.clone());
            patch.archived = Some(false);
            let project = self.commit(ProjectCommand::MetaUpdate(Box::new(patch)), key.as_ref())?;
            return Ok((project, false));
        }
        let title =
            ProjectText::parse(&infer_project_title_from_path(workspace_root)).map_err(|_| {
                ProjectsError::Invalid {
                    project_id: project_id.clone(),
                    detail: "Workspace roots must not be empty.".to_owned(),
                }
            })?;
        let (project, _) = self.create_locked(
            ProjectCreate {
                project_id,
                title,
                workspace_root: workspace_root.to_owned(),
                create_workspace_root_if_missing: false,
                scripts: None,
                key,
            },
            None,
        )?;
        // `open_folder` is only reachable from person-authenticated UI `open_project_folder`
        // (never Bot MCP), so newly opened repos with `goat.json` seed their setup-script digest
        // cleanly without bricking worktree creation or overwriting prior approvals.
        self.seed_setup_script_approval_if_unapproved(&project);
        Ok((project, true))
    }

    /// ProjectService.update (ProjectService.ts:482-529). A new root is normalized here; whether it is
    /// a move at all is decided against the current row when the change is planned.
    pub fn update(&self, patch: ProjectPatch) -> Result<Project, ProjectsError> {
        self.update_with_replay(patch).map(|(project, _)| project)
    }

    pub fn update_with_replay(
        &self,
        patch: ProjectPatch,
    ) -> Result<(Project, bool), ProjectsError> {
        self.update_for(patch, None)
    }

    /// [Self::update_with_replay] for an agent, fenced when it runs behind the Vault fence.
    pub fn update_for(
        &self,
        mut patch: ProjectPatch,
        fenced: Option<&FencedCaller>,
    ) -> Result<(Project, bool), ProjectsError> {
        let _op = self.op_lock();
        let key = patch.key.take();
        if let Some(key) = &key
            && let Some(replayed) =
                self.replay(key, ProjectReceiptToolKnown::Update, &patch.project_id)
        {
            return replayed.map(|project| (project, true));
        }
        let Some(current) = self.get(&patch.project_id, false) else {
            return Err(ProjectsError::NotFound {
                project_id: patch.project_id,
            });
        };
        if let Some(raw) = patch.workspace_root.take() {
            let raw = ProjectText::parse(&raw).map_err(|_| ProjectsError::Invalid {
                project_id: patch.project_id.clone(),
                detail: "Workspace roots must not be empty.".to_owned(),
            })?;
            patch.workspace_root = Some(self.normalize_for(raw.as_str(), false, fenced)?);
        }
        // P15-PR5: members resolve against the row under this lock and the root it will have.
        if let Some(inputs) = patch.member_roots.take() {
            let root = (patch.workspace_root.clone())
                .unwrap_or_else(|| current.workspace_root.as_str().to_owned());
            patch.resolved_member_roots = Some(super::super::task_folder::resolve_members(
                &patch.project_id,
                &inputs,
                &current.member_roots,
                &root,
                |raw| {
                    let resolved = self.normalize_for(raw.trim(), false, fenced)?;
                    self.check_registration(&patch.project_id, Path::new(&resolved))?;
                    Ok(resolved)
                },
            )?);
        }
        self.commit(ProjectCommand::MetaUpdate(Box::new(patch)), key.as_ref())
            .map(|project| (project, false))
    }

    /// ProjectService.delete (ProjectService.ts:589-662): a project with threads needs `force`, and its
    /// threads are deleted (newest first, one at a time) before the project, so a failed cascade can be
    /// retried. `delete_ops` serializes concurrent deletes, while `ops` is released around each
    /// `threads.delete_thread` call (avoiding ABBA deadlock with a running thread calling
    /// `project.update` under its run fence) and held continuously across the final empty-threads
    /// check and `commit` (so `while_live` thread creation cannot interleave with project deletion).
    /// The row keeps `deletedAt` until the retention sweep drops it; its folder stays. A keyed retry
    /// of a completed delete returns the deleted project (ProjectService.test.ts:593).
    pub fn delete(
        &self,
        project_id: &ProjectId,
        force: bool,
        key: Option<&ProjectKey>,
        threads: &dyn ProjectThreads,
    ) -> Result<Project, ProjectsError> {
        let _delete_op = self.delete_lock();
        let operation = |operation: &'static str| {
            move |detail: String| ProjectsError::Operation {
                operation,
                project_id: Some(project_id.clone()),
                detail,
            }
        };
        let mut rounds = 0;
        loop {
            let ids_to_delete = {
                let _op = self.op_lock();
                if let Some(key) = key
                    && let Some(replayed) =
                        self.replay(key, ProjectReceiptToolKnown::Delete, project_id)
                {
                    return replayed;
                }
                let Some(existing) = self.get(project_id, true) else {
                    return Err(ProjectsError::NotFound {
                        project_id: project_id.clone(),
                    });
                };
                if existing.deleted_at.is_some() {
                    return self.commit(
                        ProjectCommand::Delete {
                            project_id: project_id.clone(),
                        },
                        key,
                    );
                }
                let ids = threads
                    .thread_ids(project_id)
                    .map_err(operation("list-threads"))?;
                if ids.is_empty() {
                    // `_op` stays held across the empty check and the commit, preserving
                    // atomicity against `Projects::while_live` thread creation.
                    return self.commit(
                        ProjectCommand::Delete {
                            project_id: project_id.clone(),
                        },
                        key,
                    );
                }
                if !force {
                    return Err(ProjectsError::NotEmpty {
                        project_id: project_id.clone(),
                    });
                }
                if rounds == DELETE_CASCADE_ROUNDS {
                    return Err(operation("delete-thread")(
                        "threads kept appearing while the project was being deleted".to_owned(),
                    ));
                }
                rounds += 1;
                ids
            };
            // `ops` is dropped here while deleting threads so running threads calling
            // `project.update` or `start_thread` (`while_live`) never deadlock on `ops`.
            for id in &ids_to_delete {
                threads
                    .delete_thread(project_id, id)
                    .map_err(operation("delete-thread"))?;
            }
        }
    }
    /// Atomically import a batch of freshly re-registered projects into `projects.json` ONLY when
    /// no `projects.json` exists yet on disk and the in-memory store has no rows.
    ///
    /// Holds `self.op_lock()` across the check and atomic no-clobber write (`hard_link`), so a
    /// concurrent MCP/UI `project.create` can never be overwritten or raced.
    /// Returns `Ok(true)` if written and published, `Ok(false)` if `projects.json` already existed.
    pub fn import_if_absent(&self, mut rows: Vec<Project>) -> Result<bool, ProjectsError> {
        let _op = self.op_lock();
        let mut file = self.lock();
        if !file.projects.is_empty() || fs::symlink_metadata(&self.options.path).is_ok() {
            return Ok(false);
        }
        for row in &rows {
            for raw in std::iter::once(row.workspace_root.as_str())
                .chain(row.member_roots.iter().map(|m| m.path.as_str()))
            {
                let root =
                    crate::projects::paths::prospective_root(raw, self.options.home.as_deref())?;
                self.check_registration(&row.id, &root)?;
            }
        }
        sort_rows(&mut rows);
        let staged = ProjectsFile {
            version: PROJECTS_FILE_VERSION,
            projects: rows,
            receipts: Vec::new(),
        };
        let fail = |detail: String| ProjectsError::Operation {
            operation: "import-projects",
            project_id: None,
            detail,
        };
        let mut bytes = serde_json::to_vec_pretty(&staged).map_err(|e| fail(e.to_string()))?;
        bytes.push(b'\n');
        let dir = self
            .options
            .path
            .parent()
            .ok_or_else(|| fail("projects.json has no parent directory".to_owned()))?;
        let name = self
            .options
            .path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| fail("projects.json has no UTF-8 file name".to_owned()))?;
        let tmp = dir.join(format!(
            ".{name}.tmp-{}-{}",
            std::process::id(),
            random_hex(8)
        ));
        let write_new = |dest: &Path| -> io::Result<()> {
            fs::create_dir_all(dir)?;
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut f = opts.open(dest)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                f.set_permissions(fs::Permissions::from_mode(0o600))?;
            }
            let res = (|| -> io::Result<()> {
                f.write_all(&bytes)?;
                if self.options.fsync {
                    f.sync_all()?;
                }
                Ok(())
            })();
            if let Err(err) = res {
                drop(f);
                let _ = fs::remove_file(dest);
                return Err(err);
            }
            Ok(())
        };
        if let Err(err) = write_new(&tmp) {
            let _ = fs::remove_file(&tmp);
            return Err(fail(err.to_string()));
        }
        match fs::hard_link(&tmp, &self.options.path) {
            Ok(()) => {
                let _ = fs::remove_file(&tmp);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&tmp);
                return Ok(false);
            }
            Err(err) => {
                let _ = fs::remove_file(&tmp);
                return Err(fail(err.to_string()));
            }
        }
        if self.options.fsync {
            #[cfg(unix)]
            if let Err(err) = fs::File::open(dir).and_then(|d| d.sync_all()) {
                tracing::warn!(target: "goat2_host_projects::projects::service", %err, "imported projects.json, but folder sync failed");
            }
        }
        self.live.send_replace(live_rows(&staged));
        *file = staged;
        Ok(true)
    }
}
