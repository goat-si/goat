use super::super::*;
use crate::api::WsHost;
use crate::core::Host;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use goat2_contracts::{
    FollowUpMode, InputKind, InputMode, InputSource, LogEvent, MergeBackSource, ThreadId,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

#[tokio::test]
async fn merge_back_input_persists_metadata_and_keeps_stop_hold() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let id = ThreadId::new("merge-back-actor");
    let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    store
        .create(
            &id,
            goat2_contracts::ThreadCreated {
                kind: goat2_contracts::ThreadKind::User,
                title: "merge target".into(),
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
                engine: card.engine,
                follow_up_mode: FollowUpMode::Followup,
            },
        )
        .unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    let host = Host::open(
        options,
        store.clone(),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let actor = host.actor(&id).unwrap();
    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::Stop {
            hold: true,
            reply: Some(reply),
        })
        .unwrap();
    received.await.unwrap().unwrap();
    let source = MergeBackSource {
        thread_id: ThreadId::new("merge-source"),
        epoch: goat2_contracts::Epoch::new("123e4567-e89b-42d3-a456-426614174000"),
        seq: 42,
        run_id: None,
    };
    let hash = "a".repeat(64);
    let boundary = store.recovery_boundary(&id).unwrap();
    store
        .append(
            &id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    archived_at: Some(Some("2026-11-29T00:00:00Z".into())),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let before = store.read_after(&id, 0).unwrap().len();
    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "merged result".into(),
                attachments: vec![],
                mode: Some(InputMode::Followup),
                client_request_id: "archived-merge-input".into(),
                kind: Some(InputKind::MergeBack),
                source: Some(source.clone()),
                request_hash: Some(hash.clone()),
                target_boundary: Some(boundary.clone()),
            },
            reply,
        ))
        .unwrap();
    assert!(received.await.unwrap().is_err());
    assert_eq!(store.read_after(&id, 0).unwrap().len(), before);
    store
        .append(
            &id,
            vec![LogEvent::ThreadChanged(Box::new(
                goat2_contracts::ThreadChanged {
                    archived_at: Some(None),
                    ..Default::default()
                },
            ))],
        )
        .unwrap();
    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "merged result".into(),
                attachments: vec![],
                mode: Some(InputMode::Followup),
                client_request_id: "merge-input".into(),
                kind: Some(InputKind::MergeBack),
                source: Some(source.clone()),
                request_hash: Some(hash.clone()),
                target_boundary: Some(boundary),
            },
            reply,
        ))
        .unwrap();
    received.await.unwrap().unwrap();
    let lines = store.read_after(&id, 0).unwrap();
    let accepted = lines
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::InputAccepted(input) if input.client_request_id == "merge-input" => {
                Some(input)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(accepted.kind, Some(InputKind::MergeBack));
    assert_eq!(accepted.source, Some(source));
    assert_eq!(accepted.request_hash.as_deref(), Some(hash.as_str()));
    assert_eq!(accepted.from, InputSource::System);
    assert_eq!(accepted.mode, InputMode::Followup);
    assert!(!accepted.starts_run);
    assert_eq!(store.fold(&id).unwrap().queued_inputs.len(), 1);
    assert!(fake.turn_attempts().is_empty());

    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::Input(
            NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text: "normal send".into(),
                attachments: vec![],
                mode: Some(InputMode::Followup),
                client_request_id: "normal-input".into(),
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
            },
            reply,
        ))
        .unwrap();
    received.await.unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fake.turn_attempts().iter().any(|(thread, _)| thread == &id) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("ordinary system input releases the Stop hold");
    host.shutdown().await;
}

#[tokio::test]
async fn fork_guard_cancellation_after_mailbox_insertion_releases_same_hold() {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let source = goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Codex,
        id: "source".into(),
    };
    let task = tokio::spawn(acquire_fork_head(tx, source, 7));
    let (id, reply) = match rx.recv().await.unwrap() {
        Msg::AcquireForkHead {
            id,
            expected_seq,
            reply,
            ..
        } => {
            assert_eq!(expected_seq, 7);
            (id, reply)
        }
        other => panic!("expected acquire, got {other:?}"),
    };
    let mut holds = std::collections::HashSet::new();
    assert!(holds.insert(id.clone()));
    task.abort();
    assert!(task.await.err().unwrap().is_cancelled());
    assert!(reply.send(Ok(())).is_err());
    match rx.recv().await.unwrap() {
        Msg::ReleaseForkHead { id: released } => {
            assert_eq!(released, id);
            assert!(holds.remove(&released));
        }
        other => panic!("expected release, got {other:?}"),
    }
    assert!(holds.is_empty());
}

#[tokio::test]
async fn fork_head_failed_reply_releases_real_actor_hold() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let source = ThreadId::new("fork-failed-reply-source");
    let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let engine_ref = goat2_contracts::EngineRef {
        driver: goat2_contracts::EngineDriver::Codex,
        id: "fork-failed-reply-native".into(),
    };
    store
        .create(
            &source,
            goat2_contracts::ThreadCreated {
                kind: goat2_contracts::ThreadKind::User,
                title: "source".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: Some(engine_ref),
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
            },
        )
        .unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    let host = Host::open(
        options,
        store,
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let actor = host.actor(&source).unwrap();
    let expected_engine_ref = host.store().card(&source).unwrap().engine_ref.unwrap();
    let expected_seq = host.store().last_seq(&source).unwrap();

    // Establish that these exact source values pass the actor's acquisition checks.
    let (reply, received) = oneshot::channel();
    actor
        .send(Msg::AcquireForkHead {
            id: "control-hold".into(),
            expected_engine_ref: expected_engine_ref.clone(),
            expected_seq,
            reply,
        })
        .unwrap();
    received.await.unwrap().unwrap();
    actor
        .send(Msg::ReleaseForkHead {
            id: "control-hold".into(),
        })
        .unwrap();

    let (reply, received) = oneshot::channel();
    drop(received);
    actor
        .send(Msg::AcquireForkHead {
            id: "failed-reply-hold".into(),
            expected_engine_ref,
            expected_seq,
            reply,
        })
        .unwrap();
    host.command(goat2_contracts::ClientFrame::SendInput {
        req_id: "fork-failed-reply-req".into(),
        client_request_id: "fork-failed-reply-input".into(),
        thread_id: source.clone(),
        text: "start after failed reply".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !fake.turn_attempts().iter().any(|(id, _)| id == &source) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("source must start after failed acquisition reply");
    host.shutdown().await;
}
