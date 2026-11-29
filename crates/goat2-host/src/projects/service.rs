//! The project service: v1 `ProjectService` (`apps/server/src/project/ProjectService.ts` @ 916b5ccc1b2) over the
//! host's `projects.json` (PRD part5/projects.md section 2) instead of v1's SQLite projection
//! (`orchestration-v2/ProjectStore.ts`).
//!
//! Reads (list, get) come from memory. A change takes the operations lock for all its steps (v1 held a
//! lock per project and per workspace root, ProjectService.ts:190-191,323-329; one lock over a file of
//! tens of projects gives the same serialization), is planned against the rows, written to
//! `projects.json` through a temporary file and a rename, and only then becomes the in-memory state.
//! One instance owns the file: it holds an exclusive lock on `projects.json.lock` while it lives.
//!
//! Calls do blocking file I/O (a stat per claimed root, one small file write per change): async
//! callers run them on a blocking thread.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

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
/// A forced delete lists the project's threads again after deleting them, at most this many times,
/// so a thread created meanwhile is deleted too instead of left on a deleted project.
const DELETE_CASCADE_ROUNDS: usize = 3;

/// v1 ProjectServiceError (ProjectService.ts:64-131), plus a `projects.json` this build cannot read or
/// that another instance holds.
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
    /// Another open instance (in this process or another) owns the file.
    #[error("{path} is already open in another GOAT host")]
    Busy { path: PathBuf },
    #[error("Project operation '{operation}' failed{}: {detail}", project_id.as_ref().map(|p| format!(" for {p}")).unwrap_or_default())]
    Operation {
        operation: &'static str,
        project_id: Option<ProjectId>,
        detail: String,
    },
}

/// The threads of a project, for a project delete (v1 ProjectService.ts:539-621). Implemented over the
/// card index (`projectId` column) and the thread delete rules of thread-actions. Thread creation in a
/// project runs inside [Projects::while_live], so it cannot interleave with that project's delete.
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
    /// Held for each whole change; reads take only `rows`.
    ops: Mutex<()>,
    /// Exclusive lock on `projects.json.lock`, released when this instance drops.
    _owner: fs::File,
    #[cfg(test)]
    pub(crate) fail_dir_sync: std::sync::atomic::AtomicBool,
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

/// How a write failed: before the rename the old file is untouched; after it the new file is in place
/// but its folder entry may not be durable yet.
enum WriteFailure {
    NotWritten(io::Error),
    NotDurable(io::Error),
}

/// Write through a unique temporary file in the same folder, then rename it over `path` (the
/// thread store's card.json rule, `crates/goat2-thread-store/src/fsutil.rs:73-103`).
fn atomic_write(
    path: &Path,
    bytes: &[u8],
    fsync: bool,
    fail_dir_sync: bool,
) -> Result<(), WriteFailure> {
    let not_written = WriteFailure::NotWritten;
    let dir = path
        .parent()
        .ok_or_else(|| not_written(io::Error::other("path without a parent directory")))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| not_written(io::Error::other("path without a UTF-8 file name")))?;
    let tmp = dir.join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        random_hex(8)
    ));
    let staged = (|| {
        fs::create_dir_all(dir)?;
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        if fsync {
            file.sync_all()?;
        }
        drop(file);
        fs::rename(&tmp, path)
    })();
    if let Err(e) = staged {
        let _ = fs::remove_file(&tmp);
        return Err(not_written(e));
    }
    if fail_dir_sync {
        return Err(WriteFailure::NotDurable(io::Error::other(
            "injected folder sync failure",
        )));
    }
    if fsync {
        #[cfg(unix)]
        fs::File::open(dir)
            .and_then(|d| d.sync_all())
            .map_err(WriteFailure::NotDurable)?;
    }
    Ok(())
}

/// [ProjectsFile] borrowed, so a write serializes the rows without copying them.
#[derive(Serialize)]
struct ProjectsFileRef<'a> {
    version: u32,
    projects: &'a [Project],
}

/// Take the exclusive owner lock beside `path`.
fn take_owner_lock(path: &Path) -> Result<fs::File, ProjectsError> {
    let unreadable = |e: io::Error| ProjectsError::Unreadable {
        path: path.to_path_buf(),
        detail: e.to_string(),
    };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(unreadable)?;
    }
    let mut lock_path = path.as_os_str().to_owned();
    lock_path.push(".lock");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(PathBuf::from(lock_path))
        .map_err(unreadable)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => Err(ProjectsError::Busy {
            path: path.to_path_buf(),
        }),
        Err(fs::TryLockError::Error(e)) => Err(unreadable(e)),
    }
}

impl Projects {
    /// Take the file, read `projects.json` (absent = no projects) and drop deleted rows older than
    /// [DELETED_PROJECT_RETENTION_DAYS], rewriting the file when any were dropped.
    pub fn open(options: ProjectsOptions) -> Result<Self, ProjectsError> {
        Self::open_at(options, Utc::now())
    }

    /// [Projects::open] with the clock fixed, for the retention sweep.
    pub fn open_at(options: ProjectsOptions, now: DateTime<Utc>) -> Result<Self, ProjectsError> {
        let owner = take_owner_lock(&options.path)?;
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
            ops: Mutex::new(()),
            _owner: owner,
            #[cfg(test)]
            fail_dir_sync: std::sync::atomic::AtomicBool::new(false),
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

    fn lock(&self) -> MutexGuard<'_, Vec<Project>> {
        // The rows change only after the file holds them, so a panic elsewhere never leaves them half done.
        self.rows.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn op_lock(&self) -> MutexGuard<'_, ()> {
        self.ops.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Write the rows. A failure before the rename leaves the old file and returns an error. Once the
    /// rename is done the file holds the new rows, so a failing folder sync after it is logged and the
    /// write counts as done: the caller then takes the rows into memory, keeping memory equal to disk.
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
        #[cfg(test)]
        let fail_dir_sync = self.fail_dir_sync.load(std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(test))]
        let fail_dir_sync = false;
        match atomic_write(
            &self.options.path,
            &bytes,
            self.options.fsync,
            fail_dir_sync,
        ) {
            Ok(()) => Ok(()),
            Err(WriteFailure::NotWritten(e)) => Err(fail(e.to_string())),
            Err(WriteFailure::NotDurable(e)) => {
                tracing::warn!(
                    operation,
                    path = %self.options.path.display(),
                    error = %e,
                    "projects.json was replaced but its folder could not be synced"
                );
                Ok(())
            }
        }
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

    /// Run `f` while the project is live and no other project change runs. Thread creation in a project
    /// goes through here, so it cannot interleave with that project's delete. `f` must not call back
    /// into this instance's changes (they wait for the same lock).
    pub fn while_live<T>(
        &self,
        project_id: &ProjectId,
        f: impl FnOnce(&Project) -> T,
    ) -> Result<T, ProjectsError> {
        let _op = self.op_lock();
        let project = self
            .get(project_id, false)
            .ok_or_else(|| ProjectsError::NotFound {
                project_id: project_id.clone(),
            })?;
        Ok(f(&project))
    }

    fn normalize(&self, raw: &str, create_if_missing: bool) -> Result<String, ProjectsError> {
        Ok(paths::normalize_workspace_root(
            raw,
            self.options.home.as_deref(),
            create_if_missing,
        )?)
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
            .iter()
            .find(|p| {
                (include_deleted || p.deleted_at.is_none())
                    && paths::same_folder(p.workspace_root.as_str(), &normalized)
            })
            .cloned())
    }

    /// Plan and store one command (ProjectService.commit, ProjectService.ts:276-355). Callers hold the
    /// operations lock.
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
        let _op = self.op_lock();
        self.create_locked(input)
    }

    fn create_locked(&self, input: ProjectCreate) -> Result<Project, ProjectsError> {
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
    /// new one. `true` when it was created. Lookup and create run under one lock.
    pub fn bootstrap(&self, input: ProjectCreate) -> Result<(Project, bool), ProjectsError> {
        let _op = self.op_lock();
        if let Some(existing) = self.get_by_workspace_root(&input.workspace_root, false)? {
            return Ok((existing, false));
        }
        Ok((self.create_locked(input)?, true))
    }

    /// ProjectService.update (ProjectService.ts:482-529). A new root is normalized here; whether it is
    /// a move at all is decided against the current row when the change is planned.
    pub fn update(&self, mut patch: ProjectPatch) -> Result<Project, ProjectsError> {
        let _op = self.op_lock();
        if self.get(&patch.project_id, false).is_none() {
            return Err(ProjectsError::NotFound {
                project_id: patch.project_id,
            });
        }
        if let Some(raw) = patch.workspace_root.take() {
            let raw = ProjectText::parse(&raw).map_err(|_| ProjectsError::Invalid {
                project_id: patch.project_id.clone(),
                detail: "Workspace roots must not be empty.".to_owned(),
            })?;
            patch.workspace_root = Some(self.normalize(raw.as_str(), false)?);
        }
        self.commit(ProjectCommand::MetaUpdate(patch))
    }

    /// ProjectService.delete (ProjectService.ts:589-662): a project with threads needs `force`, and its
    /// threads are deleted (newest first, one at a time) before the project, so a failed cascade can be
    /// retried. The whole delete holds the operations lock, and the threads are listed again before the
    /// project is marked deleted. The row keeps `deletedAt` until the retention sweep drops it; its folder
    /// stays.
    pub fn delete(
        &self,
        project_id: &ProjectId,
        force: bool,
        threads: &dyn ProjectThreads,
    ) -> Result<Project, ProjectsError> {
        let _op = self.op_lock();
        let Some(existing) = self.get(project_id, true) else {
            return Err(ProjectsError::NotFound {
                project_id: project_id.clone(),
            });
        };
        if existing.deleted_at.is_none() {
            let operation = |operation: &'static str| {
                move |detail: String| ProjectsError::Operation {
                    operation,
                    project_id: Some(project_id.clone()),
                    detail,
                }
            };
            let mut rounds = 0;
            loop {
                let ids = threads
                    .thread_ids(project_id)
                    .map_err(operation("list-threads"))?;
                if ids.is_empty() {
                    break;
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
                for id in &ids {
                    threads
                        .delete_thread(id)
                        .map_err(operation("delete-thread"))?;
                }
            }
        }
        self.commit(ProjectCommand::Delete {
            project_id: project_id.clone(),
        })
    }
}
