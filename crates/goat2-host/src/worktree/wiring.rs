//! The host side of the worktree module: what the thread actor needs to prepare a workspace and
//! record the outcome (P5-W card wiring, C5-2d contracts).

use std::path::{Path, PathBuf};

use goat2_contracts::{
    EngineConfig, ItemCompleted, ItemId, LogEvent, RunId, ThreadCard, ThreadChanged, ThreadId,
    ThreadWorkspace, TurnItem, TurnItemBody, TurnItemStatus, WorkspaceStrategy,
    WorktreePreparation,
};

use super::prepare::{
    CreatedCheckout, PreparationFailure, PrepareExtras, PrepareProgress, PrepareRequest, Prepared,
    strategy_of,
};
use crate::core::HostOptions;

/// Typed error returned when a worktree thread's directory is missing, unreadable, or still being
/// prepared. Callers must never fall back to `workspace.root` or `engine.cwd` when this error is
/// returned.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorktreeCwdError {
    #[error(
        "The worktree for this thread no longer exists ({path}); recreate or restore it from the workspace banner if shown, start in a new worktree, or start a new thread in the project folder."
    )]
    WorktreeMissing { path: String },
    #[error(
        "The worktree for this thread is unreadable ({path}: {detail}); restore access, recreate or restore it from the workspace banner if shown, start in a new worktree, or start a new thread in the project folder."
    )]
    WorktreeUnreadable { path: String, detail: String },
    #[error("The worktree for this thread is still being prepared.")]
    WorktreePreparing,
}

/// Resolve a thread's execution directory on disk with fail-closed worktree semantics.
///
/// When a thread has a worktree (`workspace.worktree_path` or `workspace.mode == Worktree`), that
/// directory must exist and be readable; a missing, unreadable, or still-preparing worktree
/// returns a typed [`WorktreeCwdError`] and never falls back to `workspace.root` or `engine.cwd`.
pub fn resolve_existing_thread_cwd(card: &ThreadCard) -> Result<String, WorktreeCwdError> {
    if let Some(workspace) = &card.workspace {
        if workspace.mode == goat2_contracts::ThreadEnvMode::Worktree {
            if workspace.preparation == Some(WorktreePreparation::Preparing) {
                return Err(WorktreeCwdError::WorktreePreparing);
            }
            if workspace.preparation == Some(WorktreePreparation::Failed) {
                return Err(WorktreeCwdError::WorktreeMissing {
                    path: workspace
                        .worktree_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(workspace.root.as_str())
                        .to_owned(),
                });
            }
        }
        if let Some(wt) = workspace
            .worktree_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return match std::fs::metadata(wt) {
                Ok(meta) if meta.is_dir() => match std::fs::read_dir(wt) {
                    Ok(_) => Ok(wt.to_owned()),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        Err(WorktreeCwdError::WorktreeMissing {
                            path: wt.to_owned(),
                        })
                    }
                    Err(err) => Err(WorktreeCwdError::WorktreeUnreadable {
                        path: wt.to_owned(),
                        detail: err.to_string(),
                    }),
                },
                Ok(_) => Err(WorktreeCwdError::WorktreeUnreadable {
                    path: wt.to_owned(),
                    detail: "path is not a directory".to_owned(),
                }),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    Err(WorktreeCwdError::WorktreeMissing {
                        path: wt.to_owned(),
                    })
                }
                Err(err) => Err(WorktreeCwdError::WorktreeUnreadable {
                    path: wt.to_owned(),
                    detail: err.to_string(),
                }),
            };
        }
        if workspace.mode == goat2_contracts::ThreadEnvMode::Worktree {
            return Err(WorktreeCwdError::WorktreeMissing {
                path: workspace.root.clone(),
            });
        }
    }
    Ok(card.resolved_cwd().to_owned())
}

/// The engine config a session starts with: its folder is the worktree when the thread has one
/// (`engine.cwd = worktreePath ?? root`, PRD part5/worktree §2).
pub fn engine_in_workspace(card: &ThreadCard) -> EngineConfig {
    let mut engine = card.engine.clone();
    engine.cwd = card.resolved_cwd().to_owned();
    engine
}

/// `thread.changed {workspace}`: the workspace is replaced whole.
pub fn workspace_changed(workspace: ThreadWorkspace) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(ThreadChanged {
        workspace: Some(Some(workspace)),
        ..Default::default()
    }))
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
            .workspace_strategies
            .lock()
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
    host.inner.workspace_strategies.lock().unwrap().remove(id);
}

/// Records a new thread's workspace before its first input, so the actor prepares it before the
/// first run (`start_thread`, MCP `thread.start`, a fork). The strategy is kept first: a card
/// seen `preparing` without one was interrupted by a host stop.
pub(crate) fn record_workspace(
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
                .workspace_extras
                .lock()
                .unwrap()
                .insert(card.id.clone(), extras);
        }
        host.inner
            .workspace_strategies
            .lock()
            .unwrap()
            .insert(card.id.clone(), strategy);
    }
    host.append(&card.id, vec![workspace_changed(workspace)])?;
    Ok(())
}

/// The launch a thread's preparation was started with, kept on disk until its workspace is
/// ready, so a Retry after a restart prepares what was asked (start from origin, submodules, a
/// fork's snapshot), not defaults, and finds the worktree an interrupted attempt made.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredLaunch {
    pub strategy: WorkspaceStrategy,
    #[serde(default)]
    pub extras: PrepareExtras,
    /// The branch an attempt chose, recorded before git was asked for the worktree.
    #[serde(default)]
    pub planned_branch: Option<String>,
    /// The worktree git made for it.
    #[serde(default)]
    pub created: Option<CreatedCheckout>,
    #[serde(default)]
    pub fork_admission: Option<ForkAdmission>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkAdmission {
    pub created: goat2_contracts::ThreadCreated,
    pub source_root: PathBuf,
    pub snapshot_oid: Option<String>,
}

/// Releases a per-key cleanup claim even if the background task is cancelled during Git.
struct CleanupClaim {
    host: crate::core::Host,
    key: String,
    done: tokio::sync::watch::Sender<bool>,
}

impl Drop for CleanupClaim {
    fn drop(&mut self) {
        self.host
            .inner
            .fork_cleanup_claims
            .lock()
            .expect("fork cleanup claims")
            .remove(&self.key);
        let _ = self.done.send(true);
    }
}

/// Persist a repository location before publishing a snapshot, so a crash before launch
/// admission cannot make the repository undiscoverable after its source thread is deleted.
pub(crate) fn register_snapshot_repository(data_dir: &Path, root: &Path) -> std::io::Result<()> {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let root = std::fs::canonicalize(root)?;
    let bytes = serde_json::to_vec(&root)?;
    let digest = Sha256::digest(&bytes);
    let name: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let dir = data_dir.join("fork-snapshot-repositories");
    let new_dir = !dir.exists();
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    if new_dir {
        std::fs::File::open(data_dir)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = new_dir;
    let final_path = dir.join(format!("{name}.json"));
    match std::fs::read(&final_path) {
        Ok(existing) if existing == bytes => return Ok(()),
        Ok(_) => {
            return Err(std::io::Error::other(
                "snapshot repository record does not match",
            ));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let tmp = dir.join(format!("{name}.{}.partial", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, &final_path)?;
        #[cfg(unix)]
        std::fs::File::open(&dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

// Background cleanup holds no command lock during Git; only a fork with the same key waits on
// its claim. A skipped orphan is left for a later startup. Loaded shutdown-test runs took
// 7–12 s without identifying the wait, so allow more time for these calls.
const ORPHAN_GIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(30);

fn orphan_git_deadline(data_dir: &Path) -> std::time::Duration {
    #[cfg(test)]
    if let Some(deadline) = test_hooks::GIT_DEADLINES.lock().unwrap().get(data_dir) {
        return *deadline;
    }
    let _ = data_dir;
    ORPHAN_GIT_DEADLINE
}

/// Keep interrupted admissions available for retry for a day. Startup removes only expired,
/// cardless fork admissions whose snapshot still has the object the admission published.
pub async fn cleanup_orphan_forks(host: &crate::core::Host) {
    use sha2::{Digest, Sha256};
    #[cfg(test)]
    {
        let pause = test_hooks::PAUSES
            .lock()
            .unwrap()
            .remove(&host.inner.opts.data_dir);
        if let Some(pause) = pause {
            pause.ready.notify_one();
            pause.release.notified().await;
        }
    }
    let dir = host.inner.opts.data_dir.join("worktree-launch");
    let entries: Vec<_> = match std::fs::read_dir(&dir) {
        Ok(entries) => entries.flatten().collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => {
            tracing::warn!("cannot read saved worktree launches: {e}");
            tracing::info!(cleaned = 0, skipped = 1, "fork snapshot cleanup finished");
            return;
        }
    };
    let (mut cleaned, mut seen) = (0usize, 0usize);
    for entry in entries {
        seen += 1;
        let name = entry.file_name();
        let Some(name) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        if !name.starts_with("thr_fork_") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let old = metadata
            .modified()
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= std::time::Duration::from_secs(24 * 60 * 60));
        if !old {
            continue;
        }
        let id = ThreadId::new(name);
        let Ok(launch_bytes) = std::fs::read(entry.path()) else {
            continue;
        };
        let Ok(launch) = serde_json::from_slice::<StoredLaunch>(&launch_bytes) else {
            continue;
        };
        let Some(admission) = launch.fork_admission.clone() else {
            continue;
        };
        let Some(key) = admission.created.client_request_id.as_deref() else {
            continue;
        };
        let digest = Sha256::digest(key.as_bytes());
        let expected: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        if name != format!("thr_fork_{}", &expected[..24]) {
            continue;
        }
        // Only admission checks and claim insertion hold the command lock; all file and Git
        // operations happen outside it. A same-key fork waits on this claim.
        let admission_guard = host.inner.command_lock.lock("fork_cleanup").await;
        if !matches!(host.inner.store.card_checked(&id), Ok(None))
            || host
                .inner
                .in_flight
                .lock()
                .expect("in flight")
                .contains_key(key)
        {
            continue;
        }
        let claim = {
            let mut claims = host
                .inner
                .fork_cleanup_claims
                .lock()
                .expect("fork cleanup claims");
            if claims.contains_key(key) {
                continue;
            }
            let (done, receiver) = tokio::sync::watch::channel(false);
            claims.insert(key.to_owned(), receiver);
            CleanupClaim {
                host: host.clone(),
                key: key.to_owned(),
                done,
            }
        };
        drop(admission_guard);
        let unchanged = std::fs::read(entry.path()).is_ok_and(|bytes| bytes == launch_bytes);
        let still_old = entry
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= std::time::Duration::from_secs(24 * 60 * 60));
        if !unchanged || !still_old {
            continue;
        }
        match (
            launch.extras.carry_snapshot.as_deref(),
            admission.snapshot_oid.as_deref(),
        ) {
            (Some(reference), Some(oid))
                if reference
                    .strip_prefix("refs/goat/snapshots/fork-")
                    .and_then(|s| uuid::Uuid::parse_str(s).ok())
                    .is_some()
                    && matches!(oid.len(), 40 | 64)
                    && oid.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                let git = super::git::Git::default();
                let others = referenced_snapshots(&host.inner.opts.data_dir, Some(&entry.path()));
                if !matches!(others, Ok(ref refs) if !refs.contains(reference)) {
                    continue;
                }
                let inspect_args = repository_git_args(
                    &admission.source_root,
                    &["rev-parse", "--verify", "--end-of-options", reference],
                );
                #[cfg(test)]
                {
                    let pause = test_hooks::CLAIM_PAUSES
                        .lock()
                        .unwrap()
                        .remove(&host.inner.opts.data_dir);
                    if let Some(pause) = pause {
                        pause.ready.notify_one();
                        pause.release.notified().await;
                    }
                }
                let actual = git
                    .run(
                        "fork snapshot inspection",
                        &admission.source_root,
                        &inspect_args,
                        super::git::GitOptions {
                            timeout: Some(orphan_git_deadline(&host.inner.opts.data_dir)),
                            ..Default::default()
                        },
                    )
                    .await;
                match actual {
                    Err(e) => {
                        tracing::warn!(reason = ?e.reason, exit_code = ?e.exit_code, "skipping orphan fork cleanup: snapshot inspection failed");
                        continue;
                    }
                    Ok(output) if output.stdout.trim() != oid => {
                        tracing::warn!("skipping orphan fork cleanup: snapshot oid mismatch");
                        continue;
                    }
                    Ok(_) => {}
                }
                if let Err(e) = std::fs::remove_file(entry.path()) {
                    tracing::warn!("cannot remove orphan fork launch: {e}");
                    continue;
                }
                let delete_args = repository_git_args(
                    &admission.source_root,
                    &["update-ref", "-d", reference, oid],
                );
                if let Err(e) = git
                    .run(
                        "fork snapshot cleanup",
                        &admission.source_root,
                        &delete_args,
                        super::git::GitOptions {
                            timeout: Some(orphan_git_deadline(&host.inner.opts.data_dir)),
                            ..Default::default()
                        },
                    )
                    .await
                {
                    tracing::warn!(reason = ?e.reason, exit_code = ?e.exit_code, "cannot clean orphan fork snapshot");
                    continue;
                }
                cleaned += 1;
            }
            (None, None) => {
                if let Err(e) = std::fs::remove_file(entry.path()) {
                    tracing::warn!("cannot remove orphan fork launch: {e}");
                } else {
                    cleaned += 1;
                }
            }
            _ => continue,
        }
        drop(claim);
    }
    let (ref_cleaned, ref_skipped) = cleanup_unreferenced_refs(host).await;
    tracing::info!(
        cleaned = cleaned + ref_cleaned,
        skipped = seen - cleaned + ref_skipped,
        "fork snapshot cleanup finished"
    );
}

/// Read every launch before deleting an unreferenced ref. An unreadable or incomplete launch
/// makes ownership uncertain, so the sweep refuses to delete any refs on that pass.
fn referenced_snapshots(
    data_dir: &Path,
    except: Option<&Path>,
) -> std::io::Result<std::collections::HashSet<String>> {
    let mut refs = std::collections::HashSet::new();
    let entries = match std::fs::read_dir(data_dir.join("worktree-launch")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(refs),
        Err(e) => return Err(e),
    };
    for entry in entries {
        let entry = entry?;
        if except == Some(entry.path().as_path()) {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.ends_with(".json") && !name.ends_with(".json.partial") {
            continue;
        }
        let bytes = std::fs::read(entry.path())?;
        let launch: StoredLaunch = serde_json::from_slice(&bytes)?;
        if let Some(reference) = launch.extras.carry_snapshot {
            refs.insert(reference);
        }
    }
    Ok(refs)
}

async fn cleanup_unreferenced_refs(host: &crate::core::Host) -> (usize, usize) {
    use sha2::{Digest, Sha256};
    let mut roots = std::collections::HashSet::new();
    let (mut cleaned, mut skipped) = (0, 0);
    match std::fs::read_dir(host.inner.opts.data_dir.join("fork-snapshot-repositories")) {
        Ok(entries) => {
            for entry in entries {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(_) => {
                        skipped += 1;
                        tracing::warn!("cannot inspect a fork snapshot repository record");
                        continue;
                    }
                };
                let name = entry.file_name();
                let Some(name) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
                    continue;
                };
                let Ok(bytes) = std::fs::read(entry.path()) else {
                    skipped += 1;
                    tracing::warn!("cannot read a fork snapshot repository record");
                    continue;
                };
                let digest = Sha256::digest(&bytes);
                let expected: String = digest.iter().map(|b| format!("{b:02x}")).collect();
                if name != expected {
                    skipped += 1;
                    tracing::warn!("invalid fork snapshot repository record");
                    continue;
                }
                match serde_json::from_slice::<PathBuf>(&bytes) {
                    Ok(root) if root.is_absolute() => {
                        roots.insert(root);
                    }
                    _ => {
                        skipped += 1;
                        tracing::warn!("invalid fork snapshot repository record");
                    }
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            skipped += 1;
            tracing::warn!("cannot read fork snapshot repositories: {e}");
        }
    }
    for card in host.inner.store.cards() {
        roots.insert(PathBuf::from(card.engine.cwd));
        if let Some(workspace) = card.workspace {
            roots.insert(PathBuf::from(workspace.root));
            if let Some(path) = workspace.worktree_path {
                roots.insert(PathBuf::from(path));
            }
        }
    }
    if let Ok(projects) = &host.inner.projects {
        for project in projects.list(true) {
            roots.insert(PathBuf::from(project.workspace_root.as_str()));
        }
    }
    let git = super::git::Git::default();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for root in roots {
        let scan_args = repository_git_args(
            &root,
            &[
                "for-each-ref",
                "--format=%(refname)%09%(objectname)%09%(committerdate:unix)",
                "refs/goat/snapshots/",
            ],
        );
        let listing = git
            .run(
                "fork snapshot scan",
                &root,
                &scan_args,
                super::git::GitOptions {
                    timeout: Some(orphan_git_deadline(&host.inner.opts.data_dir)),
                    ..Default::default()
                },
            )
            .await;
        let listing = match listing {
            Ok(listing) => listing,
            Err(e) => {
                tracing::warn!(reason = ?e.reason, exit_code = ?e.exit_code, "skipping fork snapshot scan");
                skipped += 1;
                continue;
            }
        };
        if let Err(e) = super::git::complete("fork snapshot scan", &root, &listing) {
            tracing::warn!(reason = ?e.reason, exit_code = ?e.exit_code, "skipping incomplete fork snapshot scan");
            skipped += 1;
            continue;
        }
        for line in listing.stdout.lines() {
            let parts: Vec<_> = line.split('\t').collect();
            if parts.len() != 3 {
                skipped += 1;
                continue;
            }
            let (reference, oid) = (parts[0], parts[1]);
            let valid = reference
                .strip_prefix("refs/goat/snapshots/fork-")
                .and_then(|s| uuid::Uuid::parse_str(s).ok())
                .is_some()
                && matches!(oid.len(), 40 | 64)
                && oid.bytes().all(|b| b.is_ascii_hexdigit())
                && parts[2]
                    .parse::<u64>()
                    .is_ok_and(|time| now.saturating_sub(time) >= 24 * 60 * 60 && time <= now);
            if !valid {
                skipped += 1;
                continue;
            }
            let _admission = host.inner.command_lock.lock("fork_cleanup").await;
            if !host.inner.in_flight.lock().expect("in flight").is_empty() {
                skipped += 1;
                continue;
            }
            if !host
                .inner
                .fork_cleanup_claims
                .lock()
                .expect("fork cleanup claims")
                .is_empty()
            {
                skipped += 1;
                continue;
            }
            if !crate::dev_import::snapshot_ref_unreferenced_across_homes(
                &host.inner.opts.data_dir,
                host.inner.opts.dev_data_dir.as_deref(),
                reference,
                |dir| referenced_snapshots(dir, None),
            ) {
                skipped += 1;
                continue;
            }
            drop(_admission);
            let delete_args = repository_git_args(&root, &["update-ref", "-d", reference, oid]);
            match git
                .run(
                    "fork snapshot cleanup",
                    &root,
                    &delete_args,
                    super::git::GitOptions {
                        timeout: Some(orphan_git_deadline(&host.inner.opts.data_dir)),
                        ..Default::default()
                    },
                )
                .await
            {
                Ok(_) => cleaned += 1,
                Err(e) => {
                    tracing::warn!(reason = ?e.reason, exit_code = ?e.exit_code, "cannot clean unreferenced fork snapshot");
                    skipped += 1;
                }
            }
        }
    }
    (cleaned, skipped)
}

/// Git's `safe.bareRepository=explicit` requires an explicit git-dir when scanning a common
/// Git directory. Worktree paths from older records continue to use normal discovery.
fn repository_git_args(root: &Path, args: &[&str]) -> Vec<String> {
    let mut result = Vec::new();
    if root.join("HEAD").is_file() && root.join("objects").is_dir() {
        result.push("--git-dir=.".into());
    }
    result.extend(args.iter().map(|arg| (*arg).to_owned()));
    result
}

fn launch_file(data_dir: &Path, id: &ThreadId) -> PathBuf {
    // Thread ids are already 1-128 of A-Z a-z 0-9 . _ - (store rule); map anything else anyway.
    let name: String = id
        .as_str()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    data_dir
        .join("worktree-launch")
        .join(format!("{name}.json"))
}

/// Writes the launch durably (synced temp file, renamed over the old one).
pub fn save_launch(data_dir: &Path, id: &ThreadId, launch: &StoredLaunch) -> std::io::Result<()> {
    use std::io::Write;
    let path = launch_file(data_dir, id);
    let dir = path.parent().expect("launch file has a folder");
    let new_dir = !dir.exists();
    std::fs::create_dir_all(dir)?;
    // A new folder's own entry is durable only once its parent is synced.
    #[cfg(unix)]
    if new_dir && let Some(parent) = dir.parent() {
        std::fs::File::open(parent)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = new_dir;
    let tmp = path.with_extension("json.partial");
    let mut file = std::fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec(launch)?)?;
    file.sync_all()?;
    std::fs::rename(&tmp, &path)?;
    // The rename is durable only once the folder is synced (Unix; Windows has no folder sync).
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

/// The saved launch: `Ok(None)` when there is none, an error when it cannot be read.
pub fn load_launch(data_dir: &Path, id: &ThreadId) -> Result<Option<StoredLaunch>, String> {
    let path = launch_file(data_dir, id);
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Records a running preparation's progress in its saved launch.
pub fn record_progress(
    data_dir: &Path,
    id: &ThreadId,
    progress: &PrepareProgress,
) -> std::io::Result<()> {
    let mut launch = load_launch(data_dir, id)
        .map_err(std::io::Error::other)?
        .ok_or_else(|| std::io::Error::other("the thread's saved worktree launch is missing"))?;
    match progress {
        PrepareProgress::Planned { branch } => launch.planned_branch = Some(branch.clone()),
        PrepareProgress::Created(created) => {
            launch.planned_branch = Some(created.branch.clone());
            launch.created = Some(created.clone());
        }
        PrepareProgress::SnapshotConsumed { reference, oid } => {
            let recorded_oid = launch.extras.carry_snapshot_oid.as_ref().or_else(|| {
                launch
                    .fork_admission
                    .as_ref()
                    .and_then(|a| a.snapshot_oid.as_ref())
            });
            if launch.created.is_none()
                || launch.extras.carry_snapshot.as_ref() != Some(reference)
                || recorded_oid != Some(oid)
            {
                return Err(std::io::Error::other(
                    "snapshot consumption does not match the recorded checkout",
                ));
            }
            launch.extras.carry_snapshot = None;
            launch.extras.carry_snapshot_oid = None;
            if let Some(admission) = &mut launch.fork_admission {
                admission.snapshot_oid = None;
            }
        }
    }
    save_launch(data_dir, id, &launch)
}

/// Drops the saved launch once the ready workspace is in the log.
pub fn forget_launch(data_dir: &Path, id: &ThreadId) {
    let _ = std::fs::remove_file(launch_file(data_dir, id));
}

/// The preparation request for a thread's stored workspace. The strategy kept at
/// `start_thread` (in memory, else its saved launch) is used; a thread without a saved launch
/// (started before launches were saved) is prepared from the card's fields.
pub fn request(
    opts: &HostOptions,
    workspace: &ThreadWorkspace,
    strategy: Option<WorkspaceStrategy>,
    mut extras: PrepareExtras,
    saved: Option<&StoredLaunch>,
) -> Result<PrepareRequest, PreparationFailure> {
    if let Some(saved) = saved {
        let skip_setup = extras.skip_setup;
        extras = saved.extras.clone();
        extras.skip_setup = skip_setup;
    }
    if extras.carry_snapshot.is_some() && extras.carry_snapshot_oid.is_none() {
        extras.carry_snapshot_oid = saved
            .and_then(|s| s.fork_admission.as_ref())
            .and_then(|a| a.snapshot_oid.clone());
    }
    let strategy = strategy.or_else(|| strategy_of(workspace)).ok_or_else(|| PreparationFailure {
        error: "This thread's workspace cannot be prepared again: its worktree settings are not known."
            .into(),
        can_retry: false,
        reason: goat2_contracts::PreparationFailureReason::InvalidInput,
        log: None,
        created: None,
        setup_script_approval: None,
    })?;
    // A worktree an earlier attempt made (on the card, or in the saved launch when the card
    // update did not land): a Retry continues there.
    let from_card = match workspace {
        ThreadWorkspace {
            worktree_path: Some(path),
            branch: Some(branch),
            base_ref: Some(_),
            ..
        } => Some(CreatedCheckout {
            path: path.clone(),
            branch: branch.clone(),
        }),
        _ => None,
    };
    let resume = match &strategy {
        WorkspaceStrategy::Worktree { .. } => {
            from_card.or_else(|| saved.and_then(|s| s.created.clone()))
        }
        _ => None,
    };
    let planned_branch = match &strategy {
        WorkspaceStrategy::Worktree { .. } => saved.and_then(|s| s.planned_branch.clone()),
        _ => None,
    };
    let root = PathBuf::from(&workspace.root);
    let project_title = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| workspace.root.clone());
    Ok(PrepareRequest {
        project_title,
        project_root: root,
        strategy,
        default_dir: opts.data_dir.join("worktrees"),
        // Host settings (`worktreesDirectory`) arrive with lane E's settings slice.
        worktrees_directory: String::new(),
        home: std::env::var_os("HOME").map(PathBuf::from),
        shell: super::setup_script::default_shell(),
        extras,
        resume,
        planned_branch,
    })
}

/// The workspace with the worktree a running preparation just made, still `preparing`.
pub fn with_created(mut workspace: ThreadWorkspace, created: &CreatedCheckout) -> ThreadWorkspace {
    workspace.worktree_path = Some(created.path.clone());
    workspace.branch = Some(created.branch.clone());
    workspace
}

/// The log events of a finished preparation: the ready workspace, or the failure item (kind
/// `workspace_preparation`, under its own run id with no `run.started`: nothing was sent) and the
/// workspace marked failed.
pub fn prepared_events(
    thread_id: &ThreadId,
    previous: Option<ThreadWorkspace>,
    result: Result<Prepared, PreparationFailure>,
) -> Vec<LogEvent> {
    match result {
        Ok(prepared) => vec![workspace_changed(prepared.workspace)],
        Err(failure) => {
            let failure_created = failure.created.clone();
            let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
            let run_id = RunId::new(crate::util::new_id("prep"));
            let item = TurnItem {
                id: ItemId::new(crate::util::new_id("item")),
                thread_id: thread_id.clone(),
                run_id: Some(run_id.clone()),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 0,
                status: TurnItemStatus::Failed,
                title: Some("Workspace preparation failed".into()),
                started_at: None,
                completed_at: Some(now.clone()),
                updated_at: now,
                body: TurnItemBody::WorkspacePreparation {
                    error: failure.error,
                    can_retry: failure.can_retry,
                    log: failure.log,
                    reason: Some(failure.reason),
                    setup_script_approval: failure.setup_script_approval.map(|details| *details),
                },
            };
            let mut events = vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id,
                item,
                engine_locator: None,
                blob: None,
            }))];
            if let Some(mut workspace) = previous {
                if let Some(created) = &failure_created {
                    workspace = with_created(workspace, created);
                }
                workspace.preparation = Some(WorktreePreparation::Failed);
                events.push(workspace_changed(workspace));
            }
            events
        }
    }
}

#[cfg(test)]
pub(crate) mod test_hooks {
    use std::{
        collections::HashMap,
        path::PathBuf,
        sync::{Arc, LazyLock, Mutex},
    };
    pub(crate) struct Pause {
        pub ready: tokio::sync::Notify,
        pub release: tokio::sync::Notify,
    }
    pub(crate) static PAUSES: LazyLock<Mutex<HashMap<PathBuf, Arc<Pause>>>> =
        LazyLock::new(Default::default);
    pub(crate) static CLAIM_PAUSES: LazyLock<Mutex<HashMap<PathBuf, Arc<Pause>>>> =
        LazyLock::new(Default::default);
    pub(crate) static GIT_DEADLINES: LazyLock<Mutex<HashMap<PathBuf, std::time::Duration>>> =
        LazyLock::new(Default::default);
    pub(crate) static CLAIM_WAIT_READY: LazyLock<
        Mutex<HashMap<PathBuf, Arc<tokio::sync::Notify>>>,
    > = LazyLock::new(Default::default);
}
