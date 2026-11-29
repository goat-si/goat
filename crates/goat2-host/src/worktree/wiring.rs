//! The host side of the worktree module: what the thread actor needs to prepare a workspace and
//! record the outcome (P5-W card wiring, C5-2d contracts).

use std::path::PathBuf;

use goat2_contracts::{
    EngineConfig, ItemCompleted, ItemId, LogEvent, RunId, ThreadCard, ThreadChanged, ThreadId,
    ThreadWorkspace, TurnItem, TurnItemBody, TurnItemStatus, WorkspaceStrategy,
    WorktreePreparation,
};

use super::prepare::{PreparationFailure, PrepareExtras, PrepareRequest, Prepared, strategy_of};
use crate::core::HostOptions;

/// The engine config a session starts with: its folder is the worktree when the thread has one
/// (`engine.cwd = worktreePath ?? root`, PRD part5/worktree §2).
pub fn engine_in_workspace(card: &ThreadCard) -> EngineConfig {
    let mut engine = card.engine.clone();
    if let Some(workspace) = &card.workspace {
        engine.cwd = workspace
            .worktree_path
            .clone()
            .unwrap_or_else(|| workspace.root.clone());
    }
    engine
}

/// `thread.changed {workspace}`: the workspace is replaced whole.
pub fn workspace_changed(workspace: ThreadWorkspace) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(ThreadChanged {
        workspace: Some(Some(workspace)),
        ..Default::default()
    }))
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

/// The preparation request for a thread's stored workspace. The strategy kept at
/// `start_thread` is used when there is one; after a restart the card's fields stand for it.
pub fn request(
    opts: &HostOptions,
    workspace: &ThreadWorkspace,
    strategy: Option<WorkspaceStrategy>,
    extras: PrepareExtras,
) -> Result<PrepareRequest, PreparationFailure> {
    let strategy = strategy.or_else(|| strategy_of(workspace)).ok_or_else(|| PreparationFailure {
        error: "This thread's workspace cannot be prepared again: its worktree settings are not known."
            .into(),
        can_retry: false,
        reason: goat2_contracts::PreparationFailureReason::InvalidInput,
        log: None,
    })?;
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
    })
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
                },
            };
            let mut events = vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id,
                item,
                engine_locator: None,
                blob: None,
            }))];
            if let Some(mut workspace) = previous {
                workspace.preparation = Some(WorktreePreparation::Failed);
                events.push(workspace_changed(workspace));
            }
            events
        }
    }
}
