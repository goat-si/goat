//! Worktree and workspace preparation state, checkpoints, the forge coordinator, the pull request
//! watch and sync state, and projects, held once as `Inner.forge` (PART_HOT W4 A8).

use super::*;

/// Forge state, held once as `Inner.forge` (PART_HOT W4 A8). The fields and their eight locks
/// (`workspace_strategies`, `workspace_extras`, `preparations`, `pr_watch_lock`,
/// `pr_sync_policy`, `pr_watch_cache`, `pr_watch_reads`, `pr_watch_flushing`) are private to
/// this module; the rest of the crate goes through the accessors. The lock accessors hand back the
/// guard (or the poisoned result) exactly as `.lock()` did, so every caller keeps its guard scope,
/// its lock order and its poison handling. The fields keep the relative order they had in `Inner`,
/// so they drop in that order.
pub struct ForgeState {
    /// The repository key of each card folder, served on every card ([repository_keys]).
    repository_keys: repository_keys::RepositoryKeys,
    /// The latest storage cleanup report (P5-W, C5-37; worktree/storage.rs).
    storage_cleanup: crate::worktree::storage::StorageCleanup,
    /// The worktree snapshot ledger (worktree/snapshot.rs): one per host, so its lock covers every
    /// writer of `<data dir>/worktree-snapshots.json`.
    worktree_snapshots: crate::worktree::snapshot::SnapshotStore,
    /// The workspace strategy each thread was started with (P5-W), for its preparation task.
    /// Memory only: a card left `preparing` without an entry was interrupted by a host stop.
    workspace_strategies: Mutex<HashMap<ThreadId, goat2_contracts::WorkspaceStrategy>>,
    /// What a start adds to its strategy that the contract does not carry (a fork's pinned
    /// snapshot of uncommitted changes). Memory only, like [Self::workspace_strategies].
    workspace_extras: Mutex<HashMap<ThreadId, crate::worktree::prepare::PrepareExtras>>,
    /// Running workspace preparation tasks (P5-W); shutdown aborts and awaits them, so no git
    /// or setup process outlives the host. An aborted preparation is settled at the next start.
    preparations: Mutex<HashMap<ThreadId, tokio::task::JoinHandle<()>>>,
    worktree_adoption_started: std::sync::atomic::AtomicBool,
    /// Turn checkpoints and the Changes tab's diffs (lane P3-D).
    checkpoints: Arc<crate::checkpoint::CheckpointService>,
    /// Forge, PR, and local Git actions coordinator (lane P3-G).
    host: Arc<crate::forge::host::ForgeHost>,
    pr_watch_lock: tokio::sync::Mutex<()>,
    pr_sync_policy: Mutex<pr_sync::SweepPolicy>,
    pr_watch_cache: Mutex<HashMap<ThreadId, Vec<pr_watch::WatchCardState>>>,
    /// What the pull request watch sweeps last read, kept in memory (pr_watch/reads.rs).
    pr_watch_reads: Mutex<pr_watch::ReadState>,
    /// Threads whose pending pull request watch updates are being sent (one send at a time), and
    /// whether another send was asked for meanwhile (the running one then goes again).
    pr_watch_flushing: Mutex<HashMap<ThreadId, bool>>,
    /// Projects in `<dataDir>/projects.json` (lane P5-P), or why the file could not be opened (it is
    /// then never written; the `projects` feed answers with the reason).
    projects: Result<Arc<crate::projects::Projects>, String>,
    project_clones: Arc<crate::projects::ProjectCloneTracker>,
    /// Project lifecycle scripts (`runOnSettle` dedupe + `runAsCheck` observed check ledger, lane P5-P).
    project_scripts: Arc<crate::projects::ProjectScripts>,
    #[cfg(any(test, feature = "test-support"))]
    adoption_done: Arc<tokio::sync::Notify>,
}

impl ForgeState {
    /// Built where `Host::open` built these fields, with the same expressions, at the place of the
    /// first of them in the `Inner` literal (the only one with work in it, the snapshot ledger, keeps
    /// its place). The services are the ones `Host::open` opened before it built `Inner`;
    /// `pr_watch_cache` is the card state it loaded from the data dir.
    pub(super) fn new(
        data_dir: &std::path::Path,
        checkpoints: Arc<crate::checkpoint::CheckpointService>,
        host: Arc<crate::forge::host::ForgeHost>,
        pr_watch_cache: HashMap<ThreadId, Vec<pr_watch::WatchCardState>>,
        projects: Result<Arc<crate::projects::Projects>, String>,
        project_clones: Arc<crate::projects::ProjectCloneTracker>,
        project_scripts: Arc<crate::projects::ProjectScripts>,
    ) -> Self {
        Self {
            storage_cleanup: Default::default(),
            worktree_snapshots: crate::worktree::snapshot::SnapshotStore::new(data_dir),
            workspace_strategies: Mutex::new(HashMap::new()),
            workspace_extras: Mutex::new(HashMap::new()),
            preparations: Mutex::new(HashMap::new()),
            repository_keys: repository_keys::RepositoryKeys::default(),
            worktree_adoption_started: std::sync::atomic::AtomicBool::new(false),
            checkpoints,
            host,
            pr_watch_lock: tokio::sync::Mutex::new(()),
            pr_sync_policy: Mutex::new(pr_sync::SweepPolicy::default()),
            pr_watch_cache: Mutex::new(pr_watch_cache),
            pr_watch_reads: Mutex::new(pr_watch::ReadState::default()),
            pr_watch_flushing: Mutex::new(HashMap::new()),
            projects,
            project_clones,
            project_scripts,
            #[cfg(any(test, feature = "test-support"))]
            adoption_done: Arc::new(tokio::sync::Notify::new()),
        }
    }

    /// The repository key of each card folder.
    pub(crate) fn repository_keys(&self) -> &repository_keys::RepositoryKeys {
        &self.repository_keys
    }

    /// The latest storage cleanup report.
    pub fn storage_cleanup(&self) -> &crate::worktree::storage::StorageCleanup {
        &self.storage_cleanup
    }

    /// The worktree snapshot ledger.
    pub fn worktree_snapshots(&self) -> &crate::worktree::snapshot::SnapshotStore {
        &self.worktree_snapshots
    }

    /// Locks the workspace strategies; the caller handles a poisoned lock as it did on `.lock()`.
    pub(crate) fn lock_workspace_strategies(
        &self,
    ) -> std::sync::LockResult<
        std::sync::MutexGuard<'_, HashMap<ThreadId, goat2_contracts::WorkspaceStrategy>>,
    > {
        self.workspace_strategies.lock()
    }

    /// Locks the workspace extras; the caller handles a poisoned lock as it did on `.lock()`.
    pub(crate) fn lock_workspace_extras(
        &self,
    ) -> std::sync::LockResult<
        std::sync::MutexGuard<'_, HashMap<ThreadId, crate::worktree::prepare::PrepareExtras>>,
    > {
        self.workspace_extras.lock()
    }

    /// Locks the running preparation tasks; the caller handles a poisoned lock as it did on
    /// `.lock()`.
    pub(crate) fn lock_preparations(
        &self,
    ) -> std::sync::LockResult<
        std::sync::MutexGuard<'_, HashMap<ThreadId, tokio::task::JoinHandle<()>>>,
    > {
        self.preparations.lock()
    }

    /// Set once when the host starts adopting worktrees.
    pub(super) fn worktree_adoption_started(&self) -> &std::sync::atomic::AtomicBool {
        &self.worktree_adoption_started
    }

    /// Turn checkpoints and the Changes tab's diffs.
    pub fn checkpoints(&self) -> &Arc<crate::checkpoint::CheckpointService> {
        &self.checkpoints
    }

    /// The forge, PR and local Git actions coordinator.
    pub(crate) fn host(&self) -> &Arc<crate::forge::host::ForgeHost> {
        &self.host
    }

    /// Waits for the pull request watch lock; the caller's work runs while the guard is held. A
    /// caller holding its run fence takes the fence first (see `core/pr_watch.rs`).
    pub async fn lock_pr_watch(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.pr_watch_lock.lock().await
    }

    /// Takes the pull request watch lock if it is free, as `try_lock()` did.
    pub fn try_lock_pr_watch(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, ()>, tokio::sync::TryLockError> {
        self.pr_watch_lock.try_lock()
    }

    /// Locks the PR sync sweep policy; the caller handles a poisoned lock as it did on `.lock()`.
    pub(crate) fn lock_pr_sync_policy(
        &self,
    ) -> std::sync::LockResult<std::sync::MutexGuard<'_, pr_sync::SweepPolicy>> {
        self.pr_sync_policy.lock()
    }

    /// Locks the pull request watch card states; the caller handles a poisoned lock as it did on
    /// `.lock()`.
    pub(crate) fn lock_pr_watch_cache(
        &self,
    ) -> std::sync::LockResult<
        std::sync::MutexGuard<'_, HashMap<ThreadId, Vec<pr_watch::WatchCardState>>>,
    > {
        self.pr_watch_cache.lock()
    }

    /// Locks what the pull request watch sweeps last read; the caller handles a poisoned lock as it
    /// did on `.lock()`.
    pub(crate) fn lock_pr_watch_reads(
        &self,
    ) -> std::sync::LockResult<std::sync::MutexGuard<'_, pr_watch::ReadState>> {
        self.pr_watch_reads.lock()
    }

    /// Locks the pull request watch flush state; the caller handles a poisoned lock as it did on
    /// `.lock()`.
    pub(crate) fn lock_pr_watch_flushing(
        &self,
    ) -> std::sync::LockResult<std::sync::MutexGuard<'_, HashMap<ThreadId, bool>>> {
        self.pr_watch_flushing.lock()
    }

    /// The projects store, or why `projects.json` could not be opened.
    pub fn projects(&self) -> &Result<Arc<crate::projects::Projects>, String> {
        &self.projects
    }

    /// Project clones in progress.
    pub(crate) fn project_clones(&self) -> &Arc<crate::projects::ProjectCloneTracker> {
        &self.project_clones
    }

    /// Project lifecycle scripts.
    pub fn project_scripts(&self) -> &Arc<crate::projects::ProjectScripts> {
        &self.project_scripts
    }

    /// Notified when worktree adoption at start has finished (tests only).
    #[cfg(any(test, feature = "test-support"))]
    pub fn adoption_done(&self) -> &Arc<tokio::sync::Notify> {
        &self.adoption_done
    }
}
