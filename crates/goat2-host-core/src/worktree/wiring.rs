//! The host side of the worktree module: what the thread actor needs to prepare a workspace and
//! record the outcome (P5-W card wiring, C5-2d contracts).

use std::path::{Path, PathBuf};

use goat2_contracts::{EngineConfig, ThreadCard, ThreadId, ThreadWorkspace, WorkspaceStrategy};

use super::prepare::{PreparationFailure, PrepareExtras, PrepareRequest};
use crate::core::HostOptions;

// Moved to goat2-host-worktree (PART_HOT Wave 2 W2-ports): ws, mcp and core read it without the host.
pub use goat2_host_worktree::thread_cwd::{
    WorktreeCwdError, resolve_existing_thread_cwd, resolve_thread_cwd, thread_cwd_candidate,
    thread_cwd_on_card,
};
// Moved to goat2-host-worktree (host-core lines ratchet): saved launches and preparation events, host free.
pub use goat2_host_worktree::stored_launch::{
    ForkAdmission, StoredLaunch, forget_launch, load_launch, prepared_events, record_progress,
    register_snapshot_repository, save_launch, with_created, workspace_changed,
};

/// Reserve a target on its owning host until handoff (including setup and continuation)
/// or switching to an existing checkout finishes. Independent hosts may reuse thread IDs.
pub struct WorkspaceChangeGuard {
    key: (PathBuf, ThreadId),
}

static WORKSPACE_CHANGES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<(PathBuf, ThreadId)>>,
> = std::sync::LazyLock::new(Default::default);

impl WorkspaceChangeGuard {
    pub fn acquire(host: &crate::core::Host, id: &ThreadId) -> Option<Self> {
        let key = (host.options().data_dir.clone(), id.clone());
        let acquired = WORKSPACE_CHANGES
            .lock()
            .expect("workspace changes")
            .insert(key.clone());
        acquired.then(|| Self { key })
    }
}

impl Drop for WorkspaceChangeGuard {
    fn drop(&mut self) {
        WORKSPACE_CHANGES
            .lock()
            .expect("workspace changes")
            .remove(&self.key);
    }
}

/// The engine config a session starts with: its folder is the worktree when the thread has one
/// (`engine.cwd = worktreePath ?? root`, PRD part5/worktree §2).
pub fn engine_in_workspace(card: &ThreadCard) -> EngineConfig {
    let mut engine = card.engine.clone();
    engine.cwd = card.resolved_cwd().to_owned();
    engine
}

/// Stages a new thread's workspace before `host.create`, saving its launch record first so the
/// first published card already carries `Preparing` (never `workspace: None` / project root) and
/// a failed launch save never leaves an orphan root-backed thread behind.
pub(crate) fn stage_initial_workspace(
    host: &crate::core::Host,
    id: &ThreadId,
    root: &Path,
    strategy: WorkspaceStrategy,
) -> crate::store::StoreResult<ThreadWorkspace> {
    if host.inner.store.card(id).is_some() {
        return Err(crate::store::StoreError::ThreadExists(id.to_string()));
    }
    let workspace = super::prepare::initial_workspace(root, &strategy);
    if workspace.preparation.is_some() {
        save_launch(
            &host.inner.opts.data_dir,
            id,
            &StoredLaunch {
                strategy: strategy.clone(),
                extras: PrepareExtras::default(),
                planned_branch: None,
                created: None,
                fork_admission: None,
            },
        )?;
        host.inner
            .forge
            .lock_workspace_strategies()
            .unwrap()
            .insert(id.clone(), strategy);
    }
    Ok(workspace)
}

/// Clears the in-memory strategy staged by [`stage_initial_workspace`] when `host.create` fails.
///
/// The durable `worktree-launch/<id>.json` file is intentionally preserved on disk: the thread
/// store commits `ThreadCreated` to the log before writing its cache, so a cache-write error
/// leaves a committed `Preparing` thread that restart will recover using this saved launch.
pub(crate) fn rollback_staged_workspace(host: &crate::core::Host, id: &ThreadId) {
    host.inner
        .forge
        .lock_workspace_strategies()
        .unwrap()
        .remove(id);
}

/// Records a new thread's workspace before its first input, so the actor prepares it before the
/// first run (`start_thread`, MCP `thread.start`, a fork). The strategy is kept first: a card
/// seen `preparing` without one was interrupted by a host stop.
pub fn record_workspace(
    host: &crate::core::Host,
    card: &ThreadCard,
    strategy: WorkspaceStrategy,
) -> crate::store::StoreResult<()> {
    record_workspace_with(host, card, strategy, PrepareExtras::default())
}

/// [`record_workspace`] with what the contract's strategy does not carry ([`PrepareExtras`]).
pub(crate) fn record_workspace_with(
    host: &crate::core::Host,
    card: &ThreadCard,
    strategy: WorkspaceStrategy,
    extras: PrepareExtras,
) -> crate::store::StoreResult<()> {
    let workspace =
        super::prepare::initial_workspace(std::path::Path::new(&card.engine.cwd), &strategy);
    if workspace.preparation.is_some() {
        let fork_admission = if card.forked_from.is_some() {
            load_launch(&host.inner.opts.data_dir, &card.id)
                .map_err(std::io::Error::other)?
                .and_then(|launch| launch.fork_admission)
        } else {
            None
        };
        // Saved before the card says `preparing`: a start whose launch cannot be kept fails.
        save_launch(
            &host.inner.opts.data_dir,
            &card.id,
            &StoredLaunch {
                strategy: strategy.clone(),
                extras: extras.clone(),
                planned_branch: None,
                created: None,
                fork_admission,
            },
        )?;
        if extras != PrepareExtras::default() {
            host.inner
                .forge
                .lock_workspace_extras()
                .unwrap()
                .insert(card.id.clone(), extras);
        }
        host.inner
            .forge
            .lock_workspace_strategies()
            .unwrap()
            .insert(card.id.clone(), strategy);
    }
    host.append(&card.id, vec![workspace_changed(workspace)])?;
    Ok(())
}

/// Keep interrupted admissions available for retry for a day. Startup removes only expired,
/// cardless fork admissions whose snapshot still has the object the admission published.
pub async fn cleanup_orphan_forks(host: &crate::core::Host) {
    if let Some(rt) = &host.inner.opts.worktree_runtime {
        rt.cleanup_orphan_forks(host).await;
    }
}

/// [goat2_host_worktree::stored_launch::request] with this host's data folder.
pub fn request(
    opts: &HostOptions,
    workspace: &ThreadWorkspace,
    strategy: Option<WorkspaceStrategy>,
    extras: PrepareExtras,
    saved: Option<&StoredLaunch>,
) -> Result<PrepareRequest, PreparationFailure> {
    goat2_host_worktree::stored_launch::request(&opts.data_dir, workspace, strategy, extras, saved)
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::{
        collections::HashMap,
        path::PathBuf,
        sync::{Arc, LazyLock, Mutex},
    };
    pub struct Pause {
        pub ready: tokio::sync::Notify,
        pub release: tokio::sync::Notify,
    }
    pub static PAUSES: LazyLock<Mutex<HashMap<PathBuf, Arc<Pause>>>> =
        LazyLock::new(Default::default);
    pub static CLAIM_PAUSES: LazyLock<Mutex<HashMap<PathBuf, Arc<Pause>>>> =
        LazyLock::new(Default::default);
    pub static GIT_DEADLINES: LazyLock<Mutex<HashMap<PathBuf, std::time::Duration>>> =
        LazyLock::new(Default::default);
    pub static CLAIM_WAIT_READY: LazyLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Notify>>>> =
        LazyLock::new(Default::default);
    /// Git commands the snapshot ref cleanup started, by folder and operation. Tests use their
    /// own temporary folders as keys, so parallel tests do not see each other's runs.
    pub static GIT_RUNS: LazyLock<Mutex<HashMap<(PathBuf, &'static str), usize>>> =
        LazyLock::new(Default::default);

    pub fn note_git(root: &std::path::Path, operation: &'static str) {
        *GIT_RUNS
            .lock()
            .unwrap()
            .entry((root.to_path_buf(), operation))
            .or_default() += 1;
    }
}
