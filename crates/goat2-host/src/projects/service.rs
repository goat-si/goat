//! The project service: v1 `ProjectService` (`apps/server/src/project/ProjectService.ts` @ 916b5ccc1b2) over the
//! host's `projects.json` (PRD part5/projects.md section 2) instead of v1's SQLite projection
//! (`orchestration-v2/ProjectStore.ts`).
//!
//! Reads come from memory. A change is planned under one lock, written to `projects.json` through a
//! temporary file and a rename, and only then becomes the in-memory state, so a failed write changes
//! nothing. v1 held a lock per project and per workspace root (ProjectService.ts:190-191,323-329); one
//! lock over a file of tens of projects gives the same serialization.
//!
//! Calls do blocking file I/O (a stat per claimed root, one small file write per change): async
//! callers run them on a blocking thread.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::{DateTime, Utc};
use goat2_contracts::{
    PROJECTS_FILE_VERSION, Project, ProjectId, ProjectText, ProjectsFile, ThreadId,
};
use serde::Serialize;

use super::commands::{self, ProjectCommand, ProjectCreate, ProjectPatch, Rejection};
use super::paths::{self, WorkspaceRootError};

/// `<dataDir>/projects.json`.
pub const PROJECTS_FILE_NAME: &str = "projects.json";
/// A deleted project's row is dropped this long after `deletedAt` (PRD part5/projects.md section 2).
pub const DELETED_PROJECT_RETENTION_DAYS: i64 = 30;

/// v1 ProjectServiceError (ProjectService.ts:64-131), plus a `projects.json` this build cannot read.
#[derive(Debug, thiserror::Error)]
pub enum ProjectsError {
    #[error("Project {project_id} was not found.")]
    NotFound { project_id: ProjectId },
    #[error("Workspace {workspace_root} already belongs to project {conflicting_project_id}.")]
    Conflict {
        project_id: ProjectId,
        workspace_root: String,
        conflicting_project_id: ProjectId,
    },
    #[error("Project {project_id} is not empty.")]
    NotEmpty { project_id: ProjectId },
    /// A change the project's rules refuse: the caller's input is wrong, nothing failed.
    #[error("{detail}")]
    Invalid {
        project_id: ProjectId,
        detail: String,
    },
    #[error(transparent)]
    Workspace(#[from] WorkspaceRootError),
    /// The file exists but is not a projects.json this build reads (corrupt, or a newer version). It
    /// is never rewritten.
    #[error("{path} cannot be read: {detail}")]
    Unreadable { path: PathBuf, detail: String },
    #[error("Project operation '{operation}' failed{}: {detail}", project_id.as_ref().map(|p| format!(" for {p}")).unwrap_or_default())]
    Operation {
        operation: &'static str,
        project_id: Option<ProjectId>,
        detail: String,
    },
}

/// The threads of a project, for a project delete (v1 ProjectService.ts:539-621). Implemented over the
/// card index (`projectId` column) and the thread delete rules of thread-actions.
pub trait ProjectThreads {
    /// Every thread of the project that is not deleted, archived ones included, newest first (v1: "a
    /// source deleted while its fork lives keeps the pages that fork shows", ProjectService.ts:600).
    fn thread_ids(&self, project_id: &ProjectId) -> Result<Vec<ThreadId>, String>;
    /// Delete one thread durably; refused while it runs (PRD part5/projects.md section 4).
    fn delete_thread(&self, thread_id: &ThreadId) -> Result<(), String>;
}

#[derive(Debug, Clone)]
pub struct ProjectsOptions {
    /// The `projects.json` path.
    pub path: PathBuf,
    /// For a leading `~` in a workspace root (v1 HostProcess.HomeDirectory).
    pub home: Option<PathBuf>,
    /// Sync the temporary file before the rename and the folder after it.
    pub fsync: bool,
}

impl ProjectsOptions {
    pub fn for_data_dir(data_dir: &Path) -> Self {
        Self {
            path: data_dir.join(PROJECTS_FILE_NAME),
            home: std::env::var_os("HOME").map(PathBuf::from),
            fsync: true,
        }
    }
}

pub struct Projects {
    options: ProjectsOptions,
    /// Every row, deleted ones included, ordered by `createdAt` then id (ProjectStore.ts:145).
    rows: Mutex<Vec<Project>>,
}

fn sort_rows(rows: &mut [Project]) {
    rows.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.as_str().cmp(b.id.as_str()))
    });
}

fn expired(project: &Project, now: DateTime<Utc>) -> bool {
    project
        .deleted_at
        .as_deref()
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .is_some_and(|at| {
            now.signed_duration_since(at) > chrono::Duration::days(DELETED_PROJECT_RETENTION_DAYS)
        })
}

fn random_hex(bytes: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// Write through a unique temporary file in the same folder, then rename it over `path` (the
/// thread store's card.json rule, `crates/goat2-thread-store/src/fsutil.rs:73-103`).
fn atomic_write(path: &Path, bytes: &[u8], fsync: bool) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("path without a parent directory"))?;
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::other("path without a UTF-8 file name"))?;
    let tmp = dir.join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        random_hex(8)
    ));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        if fsync {
            file.sync_all()?;
        }
        drop(file);
        fs::rename(&tmp, path)?;
        if fsync {
            #[cfg(unix)]
            fs::File::open(dir)?.sync_all()?;
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// [ProjectsFile] borrowed, so a write serializes the rows without copying them.
#[derive(Serialize)]
struct ProjectsFileRef<'a> {
    version: u32,
    projects: &'a [Project],
}

impl Projects {
    /// Read `projects.json` (absent = no projects) and drop deleted rows older than
    /// [DELETED_PROJECT_RETENTION_DAYS], rewriting the file when any were dropped.
    pub fn open(options: ProjectsOptions) -> Result<Self, ProjectsError> {
        Self::open_at(options, Utc::now())
    }

    /// [Projects::open] with the clock fixed, for the retention sweep.
    pub fn open_at(options: ProjectsOptions, now: DateTime<Utc>) -> Result<Self, ProjectsError> {
        let mut rows = match fs::read(&options.path) {
            Ok(bytes) => {
                serde_json::from_slice::<ProjectsFile>(&bytes)
                    .map_err(|e| ProjectsError::Unreadable {
                        path: options.path.clone(),
                        detail: e.to_string(),
                    })?
                    .projects
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                return Err(ProjectsError::Unreadable {
                    path: options.path.clone(),
                    detail: e.to_string(),
                });
            }
        };
        let before = rows.len();
        rows.retain(|p| !expired(p, now));
        sort_rows(&mut rows);
        let this = Self {
            options,
            rows: Mutex::new(Vec::new()),
        };
        if rows.len() != before {
            this.write(&rows, "purge-deleted", None)?;
        }
        *this.lock() = rows;
        Ok(this)
    }

    pub fn path(&self) -> &Path {
        &self.options.path
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Project>> {
        // The rows change only after a successful write, so a panic elsewhere never leaves them half done.
        self.rows.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn write(
        &self,
        rows: &[Project],
        operation: &'static str,
        project_id: Option<&ProjectId>,
    ) -> Result<(), ProjectsError> {
        let fail = |detail: String| ProjectsError::Operation {
            operation,
            project_id: project_id.cloned(),
            detail,
        };
        let mut bytes = serde_json::to_vec_pretty(&ProjectsFileRef {
            version: PROJECTS_FILE_VERSION,
            projects: rows,
        })
        .map_err(|e| fail(e.to_string()))?;
        bytes.push(b'\n');
        atomic_write(&self.options.path, &bytes, self.options.fsync)
            .map_err(|e| fail(e.to_string()))
    }

    /// Active projects (or every row with `include_deleted`), oldest first (ProjectStore.ts:145).
    pub fn list(&self, include_deleted: bool) -> Vec<Project> {
        self.lock()
            .iter()
            .filter(|p| include_deleted || p.deleted_at.is_none())
            .cloned()
            .collect()
    }

    /// ProjectService.getById (ProjectService.ts:369-374).
    pub fn get(&self, project_id: &ProjectId, include_deleted: bool) -> Option<Project> {
        self.lock()
            .iter()
            .find(|p| &p.id == project_id && (include_deleted || p.deleted_at.is_none()))
            .cloned()
    }

    fn normalize(&self, raw: &str, create_if_missing: bool) -> Result<String, ProjectsError> {
        Ok(paths::normalize_workspace_root(
            raw,
            self.options.home.as_deref(),
            create_if_missing,
        )?)
    }

    /// ProjectService.getByWorkspaceRoot (ProjectService.ts:392-410): the root is normalized (it must
    /// exist) and matched as the same folder.
    pub fn get_by_workspace_root(
        &self,
        workspace_root: &str,
        include_deleted: bool,
    ) -> Result<Option<Project>, ProjectsError> {
        let raw = workspace_root.trim();
        let normalized = self.normalize(raw, false)?;
        Ok(self
            .lock()
            .iter()
            .find(|p| {
                (include_deleted || p.deleted_at.is_none())
                    && paths::same_folder(p.workspace_root.as_str(), &normalized)
            })
            .cloned())
    }

    /// Plan and store one command (ProjectService.commit, ProjectService.ts:276-355).
    fn commit(&self, command: ProjectCommand) -> Result<Project, ProjectsError> {
        let project_id = command.project_id().clone();
        let mut rows = self.lock();
        let project = rows.iter().find(|p| p.id == project_id);
        let owner = command.workspace_root().and_then(|root| {
            rows.iter().find(|p| {
                p.deleted_at.is_none() && paths::same_folder(p.workspace_root.as_str(), root)
            })
        });
        let now = crate::util::now_rfc3339();
        let next =
            commands::plan(&command, project, owner, &now).map_err(
                |rejection| match rejection {
                    Rejection::WorkspaceConflict {
                        workspace_root,
                        conflicting_project_id,
                    } => ProjectsError::Conflict {
                        project_id: project_id.clone(),
                        workspace_root,
                        conflicting_project_id,
                    },
                    Rejection::MissingProject => ProjectsError::NotFound {
                        project_id: project_id.clone(),
                    },
                    Rejection::Invariant { detail } => ProjectsError::Invalid {
                        project_id: project_id.clone(),
                        detail,
                    },
                },
            )?;
        let mut staged = rows.clone();
        match staged.iter_mut().find(|p| p.id == project_id) {
            Some(row) => *row = next.clone(),
            None => staged.push(next.clone()),
        }
        sort_rows(&mut staged);
        self.write(&staged, "dispatch-project-command", Some(&project_id))?;
        *rows = staged;
        Ok(next)
    }

    /// ProjectService.create (ProjectService.ts:457-480).
    pub fn create(&self, input: ProjectCreate) -> Result<Project, ProjectsError> {
        let raw =
            ProjectText::parse(&input.workspace_root).map_err(|_| ProjectsError::Invalid {
                project_id: input.project_id.clone(),
                detail: "Workspace roots must not be empty.".to_owned(),
            })?;
        let workspace_root =
            self.normalize(raw.as_str(), input.create_workspace_root_if_missing)?;
        self.commit(ProjectCommand::Create {
            project_id: input.project_id,
            title: input.title,
            workspace_root,
            scripts: input.scripts,
        })
    }

    /// ProjectService.bootstrap (ProjectService.ts:531-537): the active project of that folder, or a
    /// new one. `true` when it was created.
    pub fn bootstrap(&self, input: ProjectCreate) -> Result<(Project, bool), ProjectsError> {
        if let Some(existing) = self.get_by_workspace_root(&input.workspace_root, false)? {
            return Ok((existing, false));
        }
        Ok((self.create(input)?, true))
    }

    /// ProjectService.update (ProjectService.ts:482-529).
    pub fn update(&self, mut patch: ProjectPatch) -> Result<Project, ProjectsError> {
        let Some(existing) = self.get(&patch.project_id, false) else {
            return Err(ProjectsError::NotFound {
                project_id: patch.project_id,
            });
        };
        if let Some(raw) = patch.workspace_root.take() {
            let raw = ProjectText::parse(&raw).map_err(|_| ProjectsError::Invalid {
                project_id: patch.project_id.clone(),
                detail: "Workspace roots must not be empty.".to_owned(),
            })?;
            let normalized = self.normalize(raw.as_str(), false)?;
            if normalized != existing.workspace_root.as_str() {
                patch.workspace_root = Some(normalized);
            }
        }
        self.commit(ProjectCommand::MetaUpdate(patch))
    }

    /// ProjectService.delete (ProjectService.ts:589-662): a project with threads needs `force`, and its
    /// threads are deleted (newest first, one at a time) before the project, so a failed cascade can be
    /// retried. The project row keeps `deletedAt` until the retention sweep drops it; its folder stays.
    pub fn delete(
        &self,
        project_id: &ProjectId,
        force: bool,
        threads: &dyn ProjectThreads,
    ) -> Result<Project, ProjectsError> {
        let Some(existing) = self.get(project_id, true) else {
            return Err(ProjectsError::NotFound {
                project_id: project_id.clone(),
            });
        };
        if existing.deleted_at.is_none() {
            let ids =
                threads
                    .thread_ids(project_id)
                    .map_err(|detail| ProjectsError::Operation {
                        operation: "list-threads",
                        project_id: Some(project_id.clone()),
                        detail,
                    })?;
            if !ids.is_empty() && !force {
                return Err(ProjectsError::NotEmpty {
                    project_id: project_id.clone(),
                });
            }
            for id in &ids {
                threads
                    .delete_thread(id)
                    .map_err(|detail| ProjectsError::Operation {
                        operation: "delete-thread",
                        project_id: Some(project_id.clone()),
                        detail,
                    })?;
            }
        }
        self.commit(ProjectCommand::Delete {
            project_id: project_id.clone(),
        })
    }
}
