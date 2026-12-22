//! `checkpoint_restore` and `checkpoint_redo` for the WebSocket (part 2-02 §3.1-3.2): the thread's
//! folder from the store, and both halves of the restore safety gate. The admission half runs when
//! the request arrives (from the cards); the service runs the same gate again under the restore's
//! locks and right before the first write, and adds its own git check of the folder.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use goat2_contracts::{
    CheckpointRestoreAnswer, CheckpointRestoreRefusal, CheckpointRestoreRefusalReason, ThreadCard,
    ThreadEnvMode, ThreadId, WorktreePreparation,
};

use goat2_host_mesh::caller_authority;

use crate::api::WsHost;
use crate::checkpoint::restore_isolation::{
    OtherThreadFolders, RestoreGate, RestoreSubject, check_isolation, refusal,
};
use crate::checkpoint::{
    CheckpointPlanError, CheckpointRestoreApplied, CheckpointService, RestoreCheckpointError,
    stale_plan_refusal,
};

const ACCESS_ENDED: &str = "Access to this thread ended before its files were changed.";
const BUSY_MESSAGE: &str =
    "This thread is still working. Stop it or wait until it is idle before restoring files.";

/// The restoring thread: its own worktree (worktree mode, a path, preparation done) and its folder.
pub fn restore_subject(card: &ThreadCard) -> RestoreSubject {
    let worktree = card
        .workspace
        .as_ref()
        .filter(|w| w.mode == ThreadEnvMode::Worktree)
        .filter(|w| {
            !matches!(
                w.preparation,
                Some(
                    WorktreePreparation::Preparing
                        | WorktreePreparation::Failed
                        | WorktreePreparation::Unknown(_)
                )
            )
        })
        .and_then(|w| w.worktree_path.as_deref())
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from);
    RestoreSubject {
        thread_id: card.id.clone(),
        worktree,
        cwd: PathBuf::from(card.resolved_cwd()),
    }
}

/// Another thread's folders: its worktree, else its workspace root (GOAT 1 counts the project
/// root of a thread without a worktree); while it is live also the folders it runs in. An idle
/// thread without a workspace binding still counts its engine folder when that folder equals or
/// sits inside the worktree (skipping only strict ancestors like `$HOME`). A live thread that
/// names no folder may run anywhere: it gets the root of `near` (fail closed).
pub fn other_folders(card: &ThreadCard, live: bool, near: &Path) -> OtherThreadFolders {
    let mut folders: Vec<PathBuf> = Vec::new();
    let mut descendant_only_folders: Vec<PathBuf> = Vec::new();
    if let Some(w) = &card.workspace {
        match w
            .worktree_path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            Some(path) => folders.push(PathBuf::from(path)),
            None if !w.root.trim().is_empty() => folders.push(PathBuf::from(w.root.trim())),
            None => {}
        }
    }
    if live {
        // resolved_cwd: the worktree, else the workspace root, else the engine's folder.
        if let Some(folder) = card.resolved_cwd_option() {
            folders.push(PathBuf::from(folder));
        }
        if folders.is_empty() {
            folders.extend(near.ancestors().last().map(Path::to_path_buf));
        }
    } else if folders.is_empty()
        && let Some(folder) = card.resolved_cwd_option()
    {
        descendant_only_folders.push(PathBuf::from(folder));
    }
    folders.sort();
    folders.dedup();
    descendant_only_folders.sort();
    descendant_only_folders.dedup();
    OtherThreadFolders {
        thread_id: card.id.clone(),
        folders,
        descendant_only_folders,
    }
}

/// The gate over the store's current cards: the thread is idle and owns an isolated worktree no
/// other thread on this machine shares (archived ones included; other machines' cards skipped).
pub async fn restore_gate(
    host: &dyn WsHost,
    thread_id: &ThreadId,
) -> Result<(), CheckpointRestoreRefusal> {
    let store = host.store();
    let Some(card) = store.card(thread_id) else {
        return Err(refusal(
            CheckpointRestoreRefusalReason::Busy,
            "This thread is no longer available.",
        ));
    };
    if host.card_runtime_busy(&card) {
        return Err(refusal(CheckpointRestoreRefusalReason::Busy, BUSY_MESSAGE));
    }
    let subject = restore_subject(&card);
    let near = subject
        .worktree
        .clone()
        .unwrap_or_else(|| subject.cwd.clone());
    let others: Vec<OtherThreadFolders> = store
        .cards()
        .iter()
        .filter(|c| c.id != *thread_id && c.machine.is_none())
        .map(|c| other_folders(c, host.card_runtime_busy(c), &near))
        .collect();
    check_isolation(&subject, &others).await
}

/// The gate the service runs under its locks and right before the first write. For a remote caller
/// (a peer or a phone, [caller_authority]) it also reads that caller's access again.
fn gate_for(host: Arc<dyn WsHost>, thread_id: ThreadId) -> RestoreGate {
    let caller = caller_authority::current();
    Box::new(move || {
        let (host, thread_id, caller) = (Arc::clone(&host), thread_id.clone(), caller.clone());
        Box::pin(async move {
            restore_gate(host.as_ref(), &thread_id).await?;
            if caller.is_some_and(|c| !c.is_allowed()) {
                return Err(refusal(
                    CheckpointRestoreRefusalReason::Unsupported,
                    ACCESS_ENDED,
                ));
            }
            Ok(())
        })
    })
}

/// A restore the service refused because the caller's access ended is an error, never a refusal the
/// person could act on.
fn unless_access_ended(
    result: Result<CheckpointRestoreAnswer, (&'static str, String)>,
) -> Result<CheckpointRestoreAnswer, (&'static str, String)> {
    if matches!(result, Ok(CheckpointRestoreAnswer::Refused { .. }))
        && !caller_authority::still_allowed()
    {
        return Err(("not_allowed", ACCESS_ENDED.into()));
    }
    result
}

/// The `error` frame code and message for a restore that failed (not refused).
fn failure(err: RestoreCheckpointError) -> (&'static str, String) {
    match err {
        RestoreCheckpointError::ThreadGone => ("thread_not_found", "no such thread".into()),
        RestoreCheckpointError::Busy(message) => ("busy", message),
        err @ (RestoreCheckpointError::NotRepository
        | RestoreCheckpointError::MissingCheckpoint(_)
        | RestoreCheckpointError::MissingUndo(_)
        | RestoreCheckpointError::Unsupported(_)) => ("not_available", err.to_string()),
        err @ (RestoreCheckpointError::Git(_) | RestoreCheckpointError::Io(_)) => {
            ("internal", err.to_string())
        }
    }
}

fn answer(
    result: Result<CheckpointRestoreApplied, CheckpointPlanError>,
) -> Result<CheckpointRestoreAnswer, (&'static str, String)> {
    match result {
        Ok(done) => Ok(CheckpointRestoreAnswer::Restored {
            redo_id: done.redo_id,
            plan_hash: done.plan_hash,
            created: done.created,
            modified: done.modified,
            deleted: done.deleted,
        }),
        Err(CheckpointPlanError::Refused(refusal)) => {
            Ok(CheckpointRestoreAnswer::Refused { refusal: *refusal })
        }
        Err(CheckpointPlanError::Failed(err)) => Err(failure(err)),
    }
}

/// The thread's card, local folder and worktree root (the folder a restore may write in).
async fn thread_folder(
    host: &dyn WsHost,
    thread_id: &ThreadId,
) -> Result<(String, String), (&'static str, String)> {
    let card = host
        .store()
        .card(thread_id)
        .ok_or(("thread_not_found", "no such thread".to_owned()))?;
    if card.machine.is_some() {
        return Err((
            "not_available",
            "Checkpoint restore previews run on the machine that owns the thread.".into(),
        ));
    }
    let cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .map_err(crate::checkpoint::cwd_error_code)?;
    let root = card
        .workspace
        .as_ref()
        .and_then(|w| w.worktree_path.as_deref())
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map_or_else(|| cwd.clone(), str::to_owned);
    Ok((cwd, root))
}

/// `checkpoint_restore`: a dry-run plan with the gate's verdict, or the applied restore.
pub async fn serve_checkpoint_restore(
    host: Arc<dyn WsHost>,
    svc: &CheckpointService,
    thread_id: &ThreadId,
    checkpoint_id: &str,
    dry_run: bool,
    expected_plan_hash: Option<&str>,
) -> Result<CheckpointRestoreAnswer, (&'static str, String)> {
    let (cwd, root) = thread_folder(host.as_ref(), thread_id).await?;
    if dry_run {
        return match svc
            .checkpoint_restore_plan(thread_id, &cwd, checkpoint_id)
            .await
        {
            Ok(mut plan) => {
                plan.restore_blocked = restore_gate(host.as_ref(), thread_id).await.err();
                Ok(CheckpointRestoreAnswer::Planned { plan })
            }
            Err(CheckpointPlanError::Refused(refusal)) => {
                Ok(CheckpointRestoreAnswer::Refused { refusal: *refusal })
            }
            Err(CheckpointPlanError::Failed(err)) => Err(failure(err)),
        };
    }
    let Some(expected) = expected_plan_hash else {
        return Err(("bad_frame", "dryRun: false needs expectedPlanHash".into()));
    };
    if let Err(refusal) = restore_gate(host.as_ref(), thread_id).await {
        return Ok(CheckpointRestoreAnswer::Refused { refusal });
    }
    let gate = gate_for(Arc::clone(&host), thread_id.clone());
    unless_access_ended(answer(
        svc.checkpoint_restore_apply(thread_id, (&cwd, &root), checkpoint_id, expected, &gate)
            .await,
    ))
}

/// `checkpoint_redo`: brings back the files the record `redo_id` holds.
pub async fn serve_checkpoint_redo(
    host: Arc<dyn WsHost>,
    svc: &CheckpointService,
    thread_id: &ThreadId,
    redo_id: &str,
) -> Result<CheckpointRestoreAnswer, (&'static str, String)> {
    let (cwd, root) = thread_folder(host.as_ref(), thread_id).await?;
    if let Err(refusal) = restore_gate(host.as_ref(), thread_id).await {
        return Ok(CheckpointRestoreAnswer::Refused { refusal });
    }
    let gate = gate_for(Arc::clone(&host), thread_id.clone());
    unless_access_ended(answer(
        svc.checkpoint_redo(thread_id, (&cwd, &root), redo_id, &gate)
            .await,
    ))
}

/// Checks a file-bearing rewind before the session is retired: the plan hash is present, `turn` is the
/// checkpoint of the rewind parent, the restore gate lets it through and the plan is the one the person
/// saw. `Ok(Some(_))` is the refusal to answer with. [apply_rewind_checkpoint] checks all of it again
/// under the restore's locks.
pub async fn preflight_rewind_checkpoint(
    host: Arc<dyn WsHost>,
    svc: &CheckpointService,
    thread_id: &ThreadId,
    cwd: &str,
    parent_run_id: Option<&goat2_contracts::RunId>,
    turn: u32,
    expected_plan_hash: Option<&str>,
) -> Result<Option<CheckpointRestoreAnswer>, (&'static str, String)> {
    let hash = rewind_plan_hash(turn, expected_plan_hash)?;
    check_rewind_turn(svc, thread_id, cwd, parent_run_id, turn).await?;
    let id = format!("turn:{turn}");
    match serve_checkpoint_restore(host, svc, thread_id, &id, true, None).await? {
        CheckpointRestoreAnswer::Planned { plan } => Ok(plan
            .restore_blocked
            .or_else(|| (plan.plan_hash != hash).then(|| stale_plan_refusal(hash, &plan.plan_hash)))
            .map(|refusal| CheckpointRestoreAnswer::Refused { refusal })),
        refused @ CheckpointRestoreAnswer::Refused { .. } => Ok(Some(refused)),
        _ => Err(("internal", "the restore preview had no plan".into())),
    }
}

fn rewind_plan_hash(
    turn: u32,
    expected_plan_hash: Option<&str>,
) -> Result<&str, (&'static str, String)> {
    crate::core::branch::check_rewind_restore_fields(Some(turn), expected_plan_hash)
        .map_err(|message| ("invalid_request", message.to_owned()))?;
    Ok(expected_plan_hash.unwrap_or_default())
}

async fn check_rewind_turn(
    svc: &CheckpointService,
    thread_id: &ThreadId,
    cwd: &str,
    parent_run_id: Option<&goat2_contracts::RunId>,
    turn: u32,
) -> Result<(), (&'static str, String)> {
    match parent_run_id {
        None if turn != 0 => Err((
            "invalid_request",
            "rewinding before Turn 1 only pairs with turn:0 checkpoint".into(),
        )),
        Some(parent)
            if turn == 0
                || svc.turn_run_id(thread_id, cwd, turn).await.as_ref() != Some(parent) =>
        {
            Err((
                "invalid_request",
                "checkpoint turn does not match the rewind parent turn".into(),
            ))
        }
        _ => Ok(()),
    }
}

/// Validates that `turn` matches `parent_run_id` and applies the previewed checkpoint restore for
/// a file-bearing conversation rewind. Returns `(answer, redo_id_if_restored)`.
pub async fn apply_rewind_checkpoint(
    host: Arc<dyn WsHost>,
    svc: &CheckpointService,
    thread_id: &ThreadId,
    cwd: &str,
    parent_run_id: Option<&goat2_contracts::RunId>,
    turn: u32,
    expected_plan_hash: Option<&str>,
) -> Result<(CheckpointRestoreAnswer, Option<String>), (&'static str, String)> {
    let hash = rewind_plan_hash(turn, expected_plan_hash)?;
    check_rewind_turn(svc, thread_id, cwd, parent_run_id, turn).await?;
    let ans = serve_checkpoint_restore(
        host,
        svc,
        thread_id,
        &format!("turn:{turn}"),
        false,
        Some(hash),
    )
    .await?;
    let redo_id = match &ans {
        CheckpointRestoreAnswer::Restored { redo_id, .. } => Some(redo_id.clone()),
        _ => None,
    };
    Ok((ans, redo_id))
}

/// Reconciles a failed durable log append after workspace files were restored:
/// - Confirmed store refusal (`is_refused_write`): runs compensating `checkpoint_redo` and checks
///   its answer, returning `(fence, passing, message)` so the caller always learns `redoId` if
///   compensation was refused or failed.
/// - Uncertain store error (I/O / fsync / poisoned): does NOT blindly redo files (the log line may
///   have landed on disk), trips the fence, and surfaces `redoId` for manual recovery.
pub async fn compensate_rewind_write_failure(
    host: Arc<dyn WsHost>,
    svc: &CheckpointService,
    thread_id: &ThreadId,
    redo_id: &str,
    store_err: &goat2_host_store::StoreError,
) -> (bool, bool, String) {
    if !store_err.is_refused_write() {
        return (
            true,
            false,
            format!(
                "branch write outcome is uncertain ({store_err}); workspace files were restored (redoId={redo_id}) and left unchanged for manual recovery"
            ),
        );
    }
    match serve_checkpoint_redo(host, svc, thread_id, redo_id).await {
        Ok(CheckpointRestoreAnswer::Restored { .. }) => (
            false,
            true,
            format!("branch write refused ({store_err}); workspace files were restored back"),
        ),
        Ok(CheckpointRestoreAnswer::Refused { refusal, .. }) => (
            true,
            false,
            format!(
                "branch write refused ({store_err}) and automatic file undo was refused ({}); manual recovery redoId={redo_id}",
                refusal.message
            ),
        ),
        Ok(CheckpointRestoreAnswer::Planned { .. }) => (
            true,
            false,
            format!(
                "branch write refused ({store_err}) and automatic file undo returned an unexpected plan; manual recovery redoId={redo_id}"
            ),
        ),
        Err((_, msg)) => (
            true,
            false,
            format!(
                "branch write refused ({store_err}) and automatic file undo failed ({msg}); manual recovery redoId={redo_id}"
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str, json: serde_json::Value) -> ThreadCard {
        let mut value = serde_json::json!({
            "appliedSeq": 1, "botId": null, "cardSeq": 1, "children": { "running": 0, "total": 0 },
            "engine": { "providerInstanceId": "codex", "modelSelection": { "instanceId": "codex", "model": "m" },
                        "runtimeMode": "full-access", "cwd": "" },
            "engineRef": null, "epoch": "e", "followUpMode": "steer", "id": id, "kind": "thread",
            "needsYou": null, "parent": null, "projectId": null, "status": "idle", "title": "t",
            "updatedAt": "2026-12-13T00:00:00Z", "latestAnswerExcerpt": "", "archivedAt": null
        });
        if let Some(obj) = json.as_object() {
            for (k, v) in obj {
                value[k] = v.clone();
            }
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn only_a_ready_worktree_is_the_threads_own_and_idle_others_count_their_worktree_or_root() {
        let ws = |mode: &str, wt: Option<&str>, prep: Option<&str>| serde_json::json!({"workspace": {"mode": mode, "root": "/repo", "worktreePath": wt, "branch": null, "baseRef": null, "managed": true, "preparation": prep}});
        assert_eq!(
            restore_subject(&card("t", ws("worktree", Some("/wt"), Some("ready")))).worktree,
            Some(PathBuf::from("/wt"))
        );
        assert_eq!(
            restore_subject(&card("t", ws("worktree", Some("/wt"), Some("preparing")))).worktree,
            None
        );
        assert_eq!(
            restore_subject(&card("t", ws("local", None, None))).worktree,
            None
        );

        let near = Path::new("/home/me/wt");
        let idle_local = other_folders(&card("o", ws("local", None, None)), false, near);
        assert_eq!(idle_local.folders, vec![PathBuf::from("/repo")]);
        let idle_wt = other_folders(
            &card("o", ws("worktree", Some("/w2"), Some("ready"))),
            false,
            near,
        );
        assert_eq!(
            idle_wt.folders,
            vec![PathBuf::from("/w2")],
            "an idle thread's engine folder does not count"
        );
        let mut bare = card("o", serde_json::json!({}));
        bare.workspace = None;
        bare.engine.cwd = String::new();
        assert!(
            other_folders(&bare, false, near).folders.is_empty(),
            "an idle thread with no folder runs nowhere"
        );
        assert_eq!(
            other_folders(&bare, true, near).folders,
            vec![PathBuf::from("/")],
            "a live one may run anywhere"
        );
        bare.engine.cwd = "/home/me".into();
        assert_eq!(
            other_folders(&bare, true, near).folders,
            vec![PathBuf::from("/home/me")]
        );
        let idle_engine = other_folders(&bare, false, near);
        assert!(idle_engine.folders.is_empty());
        assert_eq!(
            idle_engine.descendant_only_folders,
            vec![PathBuf::from("/home/me")]
        );
    }

    #[tokio::test]
    async fn idle_card_without_workspace_conflicts_inside_worktree_but_not_at_ancestor() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let wt = home.join("worktrees").join("wt1");
        let inside = wt.join("packages").join("app");
        std::fs::create_dir_all(&inside).unwrap();

        let subj = RestoreSubject {
            thread_id: ThreadId::from("owner"),
            worktree: Some(wt.clone()),
            cwd: wt.clone(),
        };
        // Idle card with engine.cwd at an ancestor ($HOME): must NOT block wt1.
        let mut ancestor_card = card("home-thread", serde_json::json!({}));
        ancestor_card.workspace = None;
        ancestor_card.engine.cwd = home.to_string_lossy().into_owned();
        let ok = check_isolation(&subj, &[other_folders(&ancestor_card, false, &wt)]).await;
        assert!(ok.is_ok(), "idle ancestor engine.cwd should not conflict");

        // Idle card with engine.cwd equal to or inside wt1: MUST conflict.
        for folder in [&wt, &inside] {
            let mut worker = card("idle-worker", serde_json::json!({}));
            worker.workspace = None;
            worker.engine.cwd = folder.to_string_lossy().into_owned();
            let err = check_isolation(&subj, &[other_folders(&worker, false, &wt)])
                .await
                .unwrap_err();
            assert_eq!(err.reason, CheckpointRestoreRefusalReason::SharedWorkspace);
            assert_eq!(
                err.conflicting_thread_ids,
                vec![ThreadId::from("idle-worker")]
            );
        }
    }
}
