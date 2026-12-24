//! The saved launch of a worktree preparation and the log events its outcome writes (moved from
//! goat2-host-core `worktree/wiring.rs`, host free; that path re-exports every item).

use std::path::{Path, PathBuf};

use goat2_contracts::{
    ItemCompleted, ItemId, LogEvent, RunId, ThreadChanged, ThreadId, ThreadWorkspace, TurnItem,
    TurnItemBody, TurnItemStatus, WorkspaceStrategy, WorktreePreparation,
};

use super::prepare::{
    CreatedCheckout, PreparationFailure, PrepareExtras, PrepareProgress, PrepareRequest, Prepared,
    strategy_of,
};

/// `thread.changed {workspace}`: the workspace is replaced whole.
pub fn workspace_changed(workspace: ThreadWorkspace) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(ThreadChanged {
        workspace: Some(Some(workspace)),
        ..Default::default()
    }))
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

/// Persist a repository location before publishing a snapshot, so a crash before launch
/// admission cannot make the repository undiscoverable after its source thread is deleted.
pub fn register_snapshot_repository(data_dir: &Path, root: &Path) -> std::io::Result<()> {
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
    data_dir: &Path,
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
        WorkspaceStrategy::Worktree { .. } | WorkspaceStrategy::Snapshot {} => {
            from_card.or_else(|| saved.and_then(|s| s.created.clone()))
        }
        _ => None,
    };
    let planned_branch = match &strategy {
        WorkspaceStrategy::Worktree { .. } | WorkspaceStrategy::Snapshot {} => {
            saved.and_then(|s| s.planned_branch.clone())
        }
        _ => None,
    };
    let root = PathBuf::from(&workspace.root);
    let project_title = super::prepare::project_title_for_root(&root, &workspace.root);
    Ok(PrepareRequest {
        project_title,
        project_root: root,
        strategy,
        default_dir: data_dir.join("worktrees"),
        // Host settings (`worktreesDirectory`) arrive with lane E's settings slice.
        worktrees_directory: String::new(),
        home: goat2_engine_api::home::home_dir(),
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
            let run_id = RunId::new(goat2_host_kit::util::new_id("prep"));
            let item = TurnItem {
                id: ItemId::new(goat2_host_kit::util::new_id("item")),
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
