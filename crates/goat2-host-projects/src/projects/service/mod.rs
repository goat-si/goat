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
//! Keyed calls (a `clientRequestId` with the digest of their arguments, C5-2a) leave a [ProjectReceipt] in
//! the same write as their change, or alone when the change was refused. A retry with the same key, tool,
//! project and arguments returns the stored result or refusal without running again, also after a
//! restart; the same key with anything else is refused (v1 command receipts, ProjectService.ts:276-355,
//! and ToolAdmission keys). Receipts are kept 24 hours, at most [PROJECT_RECEIPTS_MAX], pruned on each write.
//!
//! Calls do blocking file I/O (a stat per claimed root, one small file write per change): async
//! callers run them on a blocking thread.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use chrono::{DateTime, Utc};
use goat2_contracts::{
    KnownProjectReceiptError, PROJECTS_FILE_VERSION, Project, ProjectId, ProjectReceipt,
    ProjectReceiptToolKnown, ProjectText, ProjectsFile, ThreadId,
};

use super::commands::{ProjectCommand, Rejection};
use super::paths::WorkspaceRootError;

mod commit;
mod create;
mod lifecycle;

/// `<dataDir>/projects.json` (defined in goat2-host-worktree, which reads it too).
pub use goat2_host_worktree::projects::PROJECTS_FILE_NAME;
/// A deleted project's row is dropped this long after `deletedAt` (PRD part5/projects.md section 2).
pub const DELETED_PROJECT_RETENTION_DAYS: i64 = 30;
/// A forced delete lists the project's threads again after deleting them, at most this many times,
/// so a thread created meanwhile is deleted too instead of left on a deleted project.
const DELETE_CASCADE_ROUNDS: usize = 3;
/// Receipts older than this are dropped on the next write (C5-2a, ProjectsFile.receipts).
pub const PROJECT_RECEIPT_RETENTION_HOURS: i64 = 24;
/// At most this many receipts are kept, the newest (C5-2a; the reader refuses more).
pub const PROJECT_RECEIPTS_MAX: usize = 200;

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
    /// The change is in `projects.json` and in memory, but syncing its folder failed, so a crash may
    /// still lose it (the thread store reports the same case as an error, fsutil.rs:95). A keyed retry
    /// replays the change if the file kept it, or plans it again if it did not.
    #[error("Project operation '{operation}' was applied but may not survive a crash: {detail}")]
    NotDurable {
        operation: &'static str,
        project_id: Option<ProjectId>,
        detail: String,
    },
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
    /// Delete one thread durably; refused while it runs (PRD part5/projects.md section 4). A thread
    /// that moved out of `project_id` since it was listed is left alone.
    fn delete_thread(&self, project_id: &ProjectId, thread_id: &ThreadId) -> Result<(), String>;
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
            home: goat2_engine_api::home::home_dir(),
            fsync: true,
        }
    }
}

pub struct Projects {
    policies: goat2_host_kit::workspace_policy::WorkspacePolicies,
    options: ProjectsOptions,
    /// The file as stored: rows (deleted ones included) ordered by `createdAt` then id
    /// (ProjectStore.ts:145), and receipts oldest first.
    file: Mutex<ProjectsFile>,
    /// Held for each whole change; reads take only `rows`. Never held across external thread
    /// deletions so `delete` cannot deadlock with concurrent `project.update` or `while_live`.
    ops: Mutex<()>,
    /// Serializes `delete` cascades without blocking `ops` while threads are being deleted.
    /// Lock order: `delete_ops` -> `ops` -> `file`.
    delete_ops: Mutex<()>,
    /// Live projects (deleted ones left out) in stored order, for the `projects` frame (C5-2c): set
    /// when the file is opened and after every change it holds. Each value is the whole list, so a
    /// subscriber that falls behind gets the newest list, which already holds every change it missed
    /// (the same rule as the `providers` feed); no change is lost, intermediate lists may be skipped.
    live: tokio::sync::watch::Sender<Vec<Project>>,
    /// Exclusive lock on `projects.json.lock`, released when this instance drops.
    _owner: OwnerLock,
    /// Set when a change reached the file but its folder sync failed; cleared by the next fully synced
    /// write. While set, a replayed outcome syncs the folder first, so a retry never reports success
    /// for a change a crash could still lose.
    undurable: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    pub fail_dir_sync: std::sync::atomic::AtomicBool,
}

fn sort_rows(rows: &mut [Project]) {
    rows.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.as_str().cmp(b.id.as_str()))
    });
}

fn empty_file() -> ProjectsFile {
    ProjectsFile {
        version: PROJECTS_FILE_VERSION,
        projects: Vec::new(),
        receipts: Vec::new(),
    }
}

fn older_than(at: &str, now: DateTime<Utc>, limit: chrono::Duration) -> bool {
    DateTime::parse_from_rfc3339(at).is_ok_and(|at| now.signed_duration_since(at) > limit)
}

fn expired(project: &Project, now: DateTime<Utc>) -> bool {
    project.deleted_at.as_deref().is_some_and(|at| {
        older_than(
            at,
            now,
            chrono::Duration::days(DELETED_PROJECT_RETENTION_DAYS),
        )
    })
}

fn live_rows(file: &ProjectsFile) -> Vec<Project> {
    file.projects
        .iter()
        .filter(|p| p.deleted_at.is_none())
        .cloned()
        .collect()
}

fn prune_receipts(receipts: &mut Vec<ProjectReceipt>, now: DateTime<Utc>) {
    let limit = chrono::Duration::hours(PROJECT_RECEIPT_RETENTION_HOURS);
    receipts.retain(|r| !older_than(&r.at, now, limit));
    if receipts.len() > PROJECT_RECEIPTS_MAX {
        let extra = receipts.len() - PROJECT_RECEIPTS_MAX;
        receipts.drain(..extra);
    }
}

fn receipt_tool(command: &ProjectCommand) -> ProjectReceiptToolKnown {
    match command {
        ProjectCommand::Create { .. } => ProjectReceiptToolKnown::Create,
        ProjectCommand::MetaUpdate(_) => ProjectReceiptToolKnown::Update,
        ProjectCommand::Delete { .. } => ProjectReceiptToolKnown::Delete,
    }
}

fn receipt_error(rejection: &Rejection) -> KnownProjectReceiptError {
    match rejection {
        Rejection::WorkspaceConflict {
            workspace_root,
            conflicting_project_id,
        } => match ProjectText::parse(workspace_root) {
            Ok(root) => KnownProjectReceiptError::WorkspaceConflict {
                workspace_root: root,
                conflicting_project_id: conflicting_project_id.clone(),
            },
            // Stored roots are absolute paths, never empty; keep the refusal if one ever is.
            Err(_) => KnownProjectReceiptError::Invariant {
                detail: format!(
                    "Active project '{conflicting_project_id}' already exists for workspace root '{workspace_root}'."
                ),
            },
        },
        Rejection::MissingProject => KnownProjectReceiptError::MissingProject,
        Rejection::Invariant { detail } => KnownProjectReceiptError::Invariant {
            detail: detail.clone(),
        },
    }
}

/// v1 commit's mapping from a rejection to the service error (ProjectService.ts:338-353).
fn rejection_error(project_id: &ProjectId, rejection: Rejection) -> ProjectsError {
    match rejection {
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
    }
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

/// Lock files an instance in this process owns. POSIX record locks do not conflict within one process,
/// so a second instance here is refused by this set.
static OWNED: std::sync::LazyLock<Mutex<std::collections::HashSet<PathBuf>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

/// Exclusive ownership of `projects.json.lock`, released on drop. On Unix it is a POSIX record lock
/// (`fcntl F_SETLK`), which a forked child does not inherit: a `flock` stays held by every child forked
/// before its exec, so a reopen right after a drop could be refused while another thread spawns a
/// process. Elsewhere `File::try_lock` (handles are not inherited by default).
struct OwnerLock {
    file: Option<fs::File>,
    key: PathBuf,
}

impl Drop for OwnerLock {
    fn drop(&mut self) {
        // Close (and so unlock) before another instance in this process may take the path.
        drop(self.file.take());
        OWNED
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.key);
    }
}

/// Try the exclusive lock: `Ok(false)` when another process holds it.
#[cfg(unix)]
fn lock_exclusive(file: &fs::File) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    // SAFETY: a zeroed `flock` is a valid value; the fields set below describe a write lock on the
    // whole file, and `fcntl` only reads it.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    lock.l_whence = libc::SEEK_SET as _;
    // SAFETY: the descriptor is open for the call and `lock` outlives it.
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETLK, &lock) };
    if rc == 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(code) if code == libc::EAGAIN || code == libc::EACCES => Ok(false),
        _ => Err(e),
    }
}

#[cfg(not(unix))]
fn lock_exclusive(file: &fs::File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(fs::TryLockError::WouldBlock) => Ok(false),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Take the exclusive owner lock beside `path`.
fn take_owner_lock(path: &Path) -> Result<OwnerLock, ProjectsError> {
    let unreadable = |e: io::Error| ProjectsError::Unreadable {
        path: path.to_path_buf(),
        detail: e.to_string(),
    };
    let busy = || ProjectsError::Busy {
        path: path.to_path_buf(),
    };
    let dir = path
        .parent()
        .ok_or_else(|| unreadable(io::Error::other("path without a parent directory")))?;
    fs::create_dir_all(dir).map_err(unreadable)?;
    let name = path
        .file_name()
        .ok_or_else(|| unreadable(io::Error::other("path without a file name")))?;
    let mut lock_name = name.to_owned();
    lock_name.push(".lock");
    let key = fs::canonicalize(dir).map_err(unreadable)?.join(&lock_name);
    if !OWNED
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(key.clone())
    {
        return Err(busy());
    }
    // From here the key is ours: dropping the guard gives it back on every early return.
    let mut guard = OwnerLock { file: None, key };
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(&lock_name))
        .map_err(unreadable)?;
    if !lock_exclusive(&file).map_err(unreadable)? {
        return Err(busy());
    }
    guard.file = Some(file);
    Ok(guard)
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
        let mut file = match fs::read(&options.path) {
            Ok(bytes) => serde_json::from_slice::<ProjectsFile>(&bytes).map_err(|e| {
                ProjectsError::Unreadable {
                    path: options.path.clone(),
                    detail: e.to_string(),
                }
            })?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => empty_file(),
            Err(e) => {
                return Err(ProjectsError::Unreadable {
                    path: options.path.clone(),
                    detail: e.to_string(),
                });
            }
        };
        let before = file.projects.len();
        file.projects.retain(|p| !expired(p, now));
        sort_rows(&mut file.projects);
        let data = options
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let policies =
            goat2_host_kit::workspace_policy::WorkspacePolicies::load(data).map_err(|e| {
                ProjectsError::Unreadable {
                    path: data.join("workspace-policy.json"),
                    detail: e.to_string(),
                }
            })?;
        let this = Self {
            policies,
            options,
            file: Mutex::new(empty_file()),
            ops: Mutex::new(()),
            delete_ops: Mutex::new(()),
            live: tokio::sync::watch::channel(Vec::new()).0,
            _owner: owner,
            // A receipt read from disk may belong to a write whose folder sync never happened (it failed
            // before a restart, or the process died between rename and sync), so the first replay after
            // open syncs the folder; the next fully synced write clears this too.
            undurable: std::sync::atomic::AtomicBool::new(true),
            #[cfg(test)]
            fail_dir_sync: std::sync::atomic::AtomicBool::new(false),
        };
        if file.projects.len() != before {
            prune_receipts(&mut file.receipts, now);
            // The sweep is housekeeping: if rewriting projects.json fails (e.g. a read-only
            // folder), keep the file open with the expired rows pruned in memory and retry on the
            // next write.
            if let Err(err) = this.write(&file, "purge-deleted", None) {
                tracing::warn!(
                    path = %this.options.path.display(),
                    %err,
                    "housekeeping purge of expired deleted projects could not be written"
                );
            }
        }
        this.live.send_replace(live_rows(&file));
        *this.lock() = file;
        Ok(this)
    }

    /// The live projects now and after every change (the `projects` frame, C5-2c).
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<Vec<Project>> {
        self.live.subscribe()
    }

    pub fn path(&self) -> &Path {
        &self.options.path
    }

    /// Folder where title-only projects are created (`<dataDir>/projects`, v1 `ManagedProjectFolders.ts:449`).
    pub fn named_projects_root(&self) -> PathBuf {
        self.options
            .path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(super::named::NAMED_PROJECTS_DIR_NAME)
    }

    fn lock(&self) -> MutexGuard<'_, ProjectsFile> {
        // The rows change only after the file holds them, so a panic elsewhere never leaves them half done.
        self.file.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn op_lock(&self) -> MutexGuard<'_, ()> {
        self.ops.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn delete_lock(&self) -> MutexGuard<'_, ()> {
        self.delete_ops.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Sync the folder of `projects.json`, as the write does after its rename.
    fn sync_folder(&self) -> Result<(), String> {
        #[cfg(test)]
        if self.fail_dir_sync.load(std::sync::atomic::Ordering::SeqCst) {
            return Err("injected folder sync failure".to_owned());
        }
        if !self.options.fsync {
            return Ok(());
        }
        #[cfg(unix)]
        if let Some(dir) = self.options.path.parent() {
            fs::File::open(dir)
                .and_then(|d| d.sync_all())
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Write the rows. A failure before the rename leaves the old file and returns an error. Once the
    /// rename is done the file holds the new rows: the caller takes them into memory, keeping memory
    /// equal to disk, and a failing folder sync after it comes back as `Ok(Some(reason))` so the caller
    /// can report the change as applied but not durable.
    fn write(
        &self,
        file: &ProjectsFile,
        operation: &'static str,
        project_id: Option<&ProjectId>,
    ) -> Result<Option<String>, ProjectsError> {
        let fail = |detail: String| ProjectsError::Operation {
            operation,
            project_id: project_id.cloned(),
            detail,
        };
        let mut bytes = serde_json::to_vec_pretty(file).map_err(|e| fail(e.to_string()))?;
        bytes.push(b'\n');
        #[cfg(test)]
        let fail_dir_sync = self.fail_dir_sync.load(std::sync::atomic::Ordering::SeqCst);
        #[cfg(not(test))]
        let fail_dir_sync = false;
        let _policy_guard = crate::worktree::setup_script::REPOSITORY_ACTION_POLICY_LOCK
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        match atomic_write(
            &self.options.path,
            &bytes,
            self.options.fsync,
            fail_dir_sync,
        ) {
            Ok(()) => {
                // The folder entry is synced now, which also persists any earlier undurable rename.
                self.undurable
                    .store(false, std::sync::atomic::Ordering::SeqCst);
                Ok(None)
            }
            Err(WriteFailure::NotWritten(e)) => Err(fail(e.to_string())),
            Err(WriteFailure::NotDurable(e)) => {
                tracing::warn!(
                    operation,
                    path = %self.options.path.display(),
                    error = %e,
                    "projects.json was replaced but its folder could not be synced"
                );
                Ok(Some(e.to_string()))
            }
        }
    }

    /// Active projects (or every row with `include_deleted`), oldest first (ProjectStore.ts:145).
    pub fn list(&self, include_deleted: bool) -> Vec<Project> {
        self.lock()
            .projects
            .iter()
            .filter(|p| include_deleted || p.deleted_at.is_none())
            .cloned()
            .collect()
    }

    /// ProjectService.getById (ProjectService.ts:369-374).
    pub fn get(&self, project_id: &ProjectId, include_deleted: bool) -> Option<Project> {
        self.lock()
            .projects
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

    /// The stored receipts, oldest first.
    pub fn receipts(&self) -> Vec<ProjectReceipt> {
        self.lock().receipts.clone()
    }
}

/// v1 inferProjectTitleFromPath (packages/client-runtime/src/state/projects.ts:149-157 @ 916b5ccc1b2): the
/// last non-empty path segment (`/` or `\` separated) of the trimmed path, or the whole path when it has none.
pub fn infer_project_title_from_path(value: &str) -> String {
    let trimmed = value.trim();
    trimmed
        .split(['/', '\\'])
        .rfind(|s| !s.is_empty())
        .unwrap_or(trimmed)
        .to_owned()
}
