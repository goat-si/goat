use super::*;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use crate::worktree::prepare::{CreatedCheckout, PreparationFailure, Prepared};
use goat2_contracts::{
    PreparationFailureReason, ThreadCreated, ThreadKind, ThreadWorkspace, WorktreePreparation,
};
use std::sync::Arc;

async fn host_with_thread(dir: &std::path::Path, id: &ThreadId) -> Host {
    let (store, _) = LaneAStore::open(dir).unwrap();
    let fixture: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    store
        .create(
            id,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "preparation".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: fixture.engine,
                follow_up_mode: FollowUpMode::Followup,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    host
}

fn preparing_workspace(dir: &std::path::Path) -> ThreadWorkspace {
    let strategy = serde_json::from_value(serde_json::json!({
        "type": "worktree", "baseRef": "main"
    }))
    .unwrap();
    let mut workspace = crate::worktree::prepare::initial_workspace(dir, &strategy);
    workspace.preparation = Some(WorktreePreparation::Preparing);
    workspace
}

/// Puts the actor in a running preparation attempt (generation 1) without starting a task.
async fn begin_attempt(actor: &mpsc::UnboundedSender<Msg>, workspace: ThreadWorkspace) {
    let (tx, rx) = oneshot::channel();
    actor
        .send(Msg::InspectPreparation(Box::new(move |actor| {
            actor
                .append(vec![crate::worktree::wiring::workspace_changed(workspace)])
                .unwrap();
            actor.preparing = true;
            actor.preparation_gen = 1;
            actor.preparation_cancel = Some(tokio::sync::watch::channel(false).0);
            tx.send(()).unwrap();
        })))
        .unwrap();
    rx.await.unwrap();
}

async fn stop(actor: &mpsc::UnboundedSender<Msg>) {
    let (tx, rx) = oneshot::channel();
    actor
        .send(Msg::Stop {
            hold: true,
            fence: None,
            reply: Some(tx),
        })
        .unwrap();
    rx.await.unwrap().unwrap();
}

fn card_workspace(actor: &Actor) -> ThreadWorkspace {
    actor
        .host
        .inner
        .store
        .card(&actor.id)
        .unwrap()
        .workspace
        .unwrap()
}

#[tokio::test]
async fn idle_delete_refuses_inflight_preparation() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("delete-preparing");
    let host = host_with_thread(dir.path(), &id).await;
    let actor = host.actor(&id).unwrap();
    begin_attempt(&actor, preparing_workspace(dir.path())).await;
    let refusal = host
        .delete_idle_thread_maybe_receipt(&id, Default::default())
        .await
        .unwrap_err();
    assert_eq!(refusal.code, Reason::NotAllowed);
    assert!(host.store().card(&id).is_some());
    host.shutdown().await;
}

#[tokio::test(flavor = "current_thread")]
async fn cancelled_attempt_cannot_overwrite_retry() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("preparation-generation");
    let host = host_with_thread(dir.path(), &id).await;
    let actor = host.actor(&id).unwrap();
    begin_attempt(&actor, preparing_workspace(dir.path())).await;
    stop(&actor).await;
    actor
        .send(Msg::Prepared(
            1,
            Err(PreparationFailure {
                error: "stopped".into(),
                can_retry: true,
                reason: PreparationFailureReason::SetupScript,
                log: None,
                created: None,
                setup_script_approval: None,
            }),
        ))
        .unwrap();
    let (retry_tx, retry_rx) = oneshot::channel();
    actor
        .send(Msg::RetryPreparation(false, None, retry_tx))
        .unwrap();
    // The retry runs as generation 2. Its task cannot run before this mailbox yields on the
    // current-thread runtime, so the messages below reach the actor first.
    actor
        .send(Msg::InspectPreparation(Box::new(|actor| {
            assert!(actor.preparation_blocks());
            assert_eq!(actor.preparation_gen, 2);
        })))
        .unwrap();
    let current = CreatedCheckout {
        path: "/new/checkout".into(),
        branch: "new-branch".into(),
    };
    actor
        .send(Msg::PreparationCreated(2, current.clone()))
        .unwrap();
    let stale = CreatedCheckout {
        path: "/old/checkout".into(),
        branch: "old-branch".into(),
    };
    actor
        .send(Msg::PreparationCreated(1, stale.clone()))
        .unwrap();
    let (created_tx, created_rx) = oneshot::channel();
    actor
        .send(Msg::InspectPreparation(Box::new(move |actor| {
            created_tx.send(card_workspace(actor)).unwrap();
        })))
        .unwrap();
    let mut old_workspace = preparing_workspace(dir.path());
    old_workspace.preparation = Some(WorktreePreparation::Ready);
    old_workspace.worktree_path = Some(stale.path);
    old_workspace.branch = Some(stale.branch);
    actor
        .send(Msg::Prepared(
            1,
            Ok(Prepared {
                started_from_origin: false,
                workspace: old_workspace,
            }),
        ))
        .unwrap();
    let (done_tx, done_rx) = oneshot::channel();
    actor
        .send(Msg::InspectPreparation(Box::new(move |actor| {
            let registered = actor
                .host
                .inner
                .forge
                .lock_preparations()
                .unwrap()
                .contains_key(&actor.id);
            done_tx
                .send((
                    card_workspace(actor),
                    actor.preparing,
                    actor.preparation_cancel.is_some(),
                    registered,
                ))
                .unwrap();
        })))
        .unwrap();
    retry_rx.await.unwrap().unwrap();
    let created = created_rx.await.unwrap();
    assert_eq!(created.preparation, Some(WorktreePreparation::Preparing));
    assert_eq!(
        created.worktree_path.as_deref(),
        Some(current.path.as_str())
    );
    assert_eq!(created.branch.as_deref(), Some(current.branch.as_str()));
    // The stale attempt's late success changed nothing: generation 2 still runs.
    let (after_stale, preparing, cancellation, registered) = done_rx.await.unwrap();
    assert_eq!(after_stale, created);
    assert!(preparing && cancellation && registered);
    host.shutdown().await;
}

#[tokio::test(flavor = "current_thread")]
async fn stop_after_async_setup_handoff_keeps_workspace_ready() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("preparation-handoff");
    let host = host_with_thread(dir.path(), &id).await;
    let actor = host.actor(&id).unwrap();
    let workspace = preparing_workspace(dir.path());
    let mut ready = workspace.clone();
    ready.preparation = Some(WorktreePreparation::Ready);
    ready.worktree_path = Some("/checkout".into());
    ready.branch = Some("branch".into());
    begin_attempt(&actor, workspace).await;
    stop(&actor).await;
    actor
        .send(Msg::Prepared(
            1,
            Ok(Prepared {
                workspace: ready,
                started_from_origin: false,
            }),
        ))
        .unwrap();
    let (done_tx, done_rx) = oneshot::channel();
    actor
        .send(Msg::InspectPreparation(Box::new(move |actor| {
            done_tx
                .send((
                    card_workspace(actor).preparation,
                    actor.preparing,
                    actor.held,
                ))
                .unwrap();
        })))
        .unwrap();
    assert_eq!(
        done_rx.await.unwrap(),
        (Some(WorktreePreparation::Ready), false, true)
    );
    host.shutdown().await;
}

/// Records a preparing workspace on the card the way a start stages it (its strategy is
/// known to this process), without queueing any input or starting a preparation.
async fn stage_preparing(host: &Host, actor: &mpsc::UnboundedSender<Msg>, dir: &std::path::Path) {
    let workspace = preparing_workspace(dir);
    let strategy = crate::worktree::prepare::strategy_of(&workspace).unwrap();
    let (tx, rx) = oneshot::channel();
    let staged = workspace.clone();
    actor
        .send(Msg::InspectPreparation(Box::new(move |actor| {
            actor
                .host
                .inner
                .forge
                .lock_workspace_strategies()
                .unwrap()
                .insert(actor.id.clone(), strategy);
            actor
                .append(vec![crate::worktree::wiring::workspace_changed(staged)])
                .unwrap();
            tx.send(()).unwrap();
        })))
        .unwrap();
    rx.await.unwrap();
    let _ = host;
}

/// The card's preparation state once it is no longer `preparing`, polled for up to 10 s.
async fn settled_preparation(host: &Host, id: &ThreadId) -> Option<WorktreePreparation> {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let preparation = host
            .inner
            .store
            .card(id)
            .and_then(|c| c.workspace)
            .and_then(|w| w.preparation);
        if preparation != Some(WorktreePreparation::Preparing)
            || tokio::time::Instant::now() >= deadline
        {
            return preparation;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from core/actor.rs (PART_HOT W3 S1)
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

/// P0-03.3: a preparation task that panics settles as a failed preparation with Retry (it
/// used to leave the card `preparing` and the actor waiting for a result that never came).
#[tokio::test(flavor = "current_thread")]
async fn a_panicking_preparation_settles_failed_with_retry() {
    let dir = tempfile::tempdir().unwrap();
    let id = ThreadId::new("preparation-panic");
    let host = host_with_thread(dir.path(), &id).await;
    let actor = host.actor(&id).unwrap();
    stage_preparing(&host, &actor, dir.path()).await;
    PANIC_PREPARATION.lock().unwrap().insert(id.clone());
    let (tx, rx) = oneshot::channel();
    let workspace = preparing_workspace(dir.path());
    actor
        .send(Msg::InspectPreparation(Box::new(move |actor| {
            actor.start_preparation(&workspace);
            tx.send(()).unwrap();
        })))
        .unwrap();
    rx.await.unwrap();
    let settled = settled_preparation(&host, &id).await;
    assert_eq!(settled, Some(WorktreePreparation::Failed), "{settled:?}");
    let (done_tx, done_rx) = oneshot::channel();
    actor
        .send(Msg::InspectPreparation(Box::new(move |actor| {
            let registered = actor
                .host
                .inner
                .forge
                .lock_preparations()
                .unwrap()
                .contains_key(&actor.id);
            done_tx.send((actor.preparing, registered)).unwrap();
        })))
        .unwrap();
    let (preparing, registered) = done_rx.await.unwrap();
    assert!(!preparing && !registered, "{preparing} {registered}");
    host.shutdown().await;
}
