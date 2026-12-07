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
    KnownProjectReceiptError, PROJECTS_FILE_VERSION, Project, ProjectCreateResult, ProjectId,
    ProjectReceipt, ProjectReceiptError, ProjectReceiptStatus, ProjectReceiptStatusKnown,
    ProjectReceiptTool, ProjectReceiptToolKnown, ProjectText, ProjectsFile, ThreadId,
};

use super::commands::{self, ProjectCommand, ProjectCreate, ProjectKey, ProjectPatch, Rejection};
use super::paths::{self, WorkspaceRootError};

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
        let this = Self {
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

    /// The first outcome of a keyed call, if one is recorded: its stored result or refusal when the
    /// tool, project and arguments match, a refusal when they do not (C5-2a; v1 ProjectService.ts:331-354
    /// and ToolAdmission's argument check). Callers hold the operations lock.
    fn replay_result(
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

    fn replay(
        &self,
        key: &ProjectKey,
        tool: ProjectReceiptToolKnown,
        project_id: &ProjectId,
    ) -> Option<Result<Project, ProjectsError>> {
        self.replay_result(key, tool, project_id)
            .map(|res| res.map(|r| r.project))
    }

    fn normalize(&self, raw: &str, create_if_missing: bool) -> Result<String, ProjectsError> {
        Ok(paths::normalize_workspace_root(
            raw,
            self.options.home.as_deref(),
            create_if_missing,
        )?)
    }

    /// The live project that holds `path`: the innermost project whose workspace root is `path` or one
    /// of its folders, else, for a linked git worktree outside every root, the project that holds
    /// its main checkout. None when `path` is not an existing folder or nothing holds it. A thread
    /// launched with an explicit cwd is filed under this project (docs/lanes/MCP-T3.md S6).
    pub fn containing(&self, path: &str) -> Option<Project> {
        let real = self.normalize(path.trim(), false).ok()?;
        let projects = self.list(false);
        let held = |dir: &Path| {
            let dir = dir.to_str()?;
            (projects.iter()).find(|p| paths::same_folder(p.workspace_root.as_str(), dir))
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
    fn commit(
        &self,
        command: ProjectCommand,
        key: Option<&ProjectKey>,
    ) -> Result<Project, ProjectsError> {
        self.commit_with_error(command, key, None)
    }

    fn commit_with_error(
        &self,
        command: ProjectCommand,
        key: Option<&ProjectKey>,
        commit_error: Option<String>,
    ) -> Result<Project, ProjectsError> {
        let project_id = command.project_id().clone();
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
    fn record_unchanged(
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
        let outcome =
            super::named::claim_and_scaffold(&self.named_projects_root(), title.as_str(), git_bin)?;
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
        self.create_locked(input).map(|(project, _)| project)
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
        let _op = self.op_lock();
        self.create_locked(input)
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

    fn create_locked(&self, input: ProjectCreate) -> Result<(Project, bool), ProjectsError> {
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
        let workspace_root =
            self.normalize(raw.as_str(), input.create_workspace_root_if_missing)?;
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

    /// ProjectService.bootstrap (ProjectService.ts:531-537): the active project of that folder, or a
    /// new one. `true` when it was created. Lookup and create run under one lock.
    pub fn bootstrap(&self, input: ProjectCreate) -> Result<(Project, bool), ProjectsError> {
        let _op = self.op_lock();
        if let Some(existing) = self.get_by_workspace_root(&input.workspace_root, false)? {
            return Ok((existing, false));
        }
        Ok((self.create_locked(input)?.0, true))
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
        let (project, _) = self.create_locked(ProjectCreate {
            project_id,
            title,
            workspace_root: workspace_root.to_owned(),
            create_workspace_root_if_missing: false,
            scripts: None,
            key,
        })?;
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
        mut patch: ProjectPatch,
    ) -> Result<(Project, bool), ProjectsError> {
        let _op = self.op_lock();
        let key = patch.key.take();
        if let Some(key) = &key
            && let Some(replayed) =
                self.replay(key, ProjectReceiptToolKnown::Update, &patch.project_id)
        {
            return replayed.map(|project| (project, true));
        }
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
                    .delete_thread(id)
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
                tracing::warn!(%err, "imported projects.json, but folder sync failed");
            }
        }
        self.live.send_replace(live_rows(&staged));
        *file = staged;
        Ok(true)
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
