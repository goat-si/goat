//! Peer sends and organize receipts on the owning machine (moved with their handlers from goat2-host-core's
//! `remote_dispatch/unit_tests.rs`).

use std::collections::HashMap;

use super::*;

struct BoundTestDialer {
    peer_node_id: String,
}

#[async_trait::async_trait]
impl PeerDialer for BoundTestDialer {
    async fn open_rpc_stream(&self, _host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        Err(RemoteDialError::Unreachable(
            "not used in local peer-handler test".into(),
        ))
    }

    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == self.peer_node_id
    }

    fn bound_peer_identity(&self, node_id: &str) -> Option<(String, String)> {
        (node_id == self.peer_node_id).then(|| (self.peer_node_id.clone(), "Peer A".to_owned()))
    }
}

#[tokio::test]
async fn remote_send_refuses_owned_thread_after_runtime_mode_is_raised_above_ceiling() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        ),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();

    let peer = Peer {
        node_id: "peer-node-a".into(),
        name: "Peer A".into(),
    };
    host.mesh_state()
        .remote_dispatch()
        .set_dialer(Arc::new(BoundTestDialer {
            peer_node_id: peer.node_id.clone(),
        }));

    let caller_thread_id = ThreadId::from("client:tok-remote-1");
    let target = crate::core::commands::create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Remote Launched Thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-test".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .unwrap();

    {
        let mut guard = host
            .mesh_state()
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        guard.persisted.origin_bindings.insert(
            target.id.as_str().to_owned(),
            RemoteOriginBinding {
                thread_id: target.id.clone(),
                origin_peer_node_id: peer.node_id.clone(),
                origin_peer_name: peer.name.clone(),
                origin_thread_id: caller_thread_id.clone(),
                origin_thread_title: None,
                correlation_id: "corr-remote-ceiling".into(),
                notify_on_completion: false,
                report_delivery: Default::default(),
                work_kind: RemoteWorkKind::Launch,
                runtime_mode_ceiling: RuntimeMode::ApprovalRequired,
                next_report_seq: 0,
                report_receipts: HashMap::new(),
                created_at: now_rfc3339(),
                completion_seq: None,
                personal_origin: false,
                inside_origin: false,
            },
        );
    }

    // Before raising mode: send within approval-required ceiling succeeds.
    let ok_send = handle_remote_send(
        &host,
        &peer,
        caller_thread_id.clone(),
        Some(RuntimeMode::ApprovalRequired),
        target.id.clone(),
        "hello within ceiling".into(),
        None,
        Some("rem-send-ok".into()),
        false,
        None,
        AgentFiles::default(),
    )
    .await;
    assert!(
        matches!(ok_send, SurfaceResult::Ok { .. }),
        "expected send within ceiling to succeed: {ok_send:?}"
    );
    let inputs_before = host
        .store()
        .read_after(&target.id, 0)
        .unwrap()
        .into_iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(inputs_before, 1);

    // Raise target thread runtime_mode to FullAccess.
    host.append(
        &target.id,
        vec![LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                runtime_mode: Some(RuntimeMode::FullAccess),
                ..Default::default()
            },
        ))],
    )
    .unwrap();

    // Send with ApprovalRequired caller_runtime_mode is refused.
    let refused_caller = handle_remote_send(
        &host,
        &peer,
        caller_thread_id.clone(),
        Some(RuntimeMode::ApprovalRequired),
        target.id.clone(),
        "must fail caller ceiling".into(),
        None,
        Some("rem-send-refuse-1".into()),
        false,
        None,
        AgentFiles::default(),
    )
    .await;
    match refused_caller {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.reason, "runtime_mode_escalation_denied");
        }
        other => panic!("expected runtime_mode_escalation_denied, got {other:?}"),
    }

    // Even if the caller claims FullAccess, the launch binding's ApprovalRequired ceiling
    // still refuses the send on the owned thread.
    let refused_binding = handle_remote_send(
        &host,
        &peer,
        caller_thread_id,
        Some(RuntimeMode::FullAccess),
        target.id.clone(),
        "must fail binding ceiling".into(),
        None,
        Some("rem-send-refuse-2".into()),
        false,
        None,
        AgentFiles::default(),
    )
    .await;
    match refused_binding {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::PermissionDenied);
            assert_eq!(error.reason, "runtime_mode_escalation_denied");
        }
        other => panic!("expected runtime_mode_escalation_denied, got {other:?}"),
    }

    let inputs_after = host
        .store()
        .read_after(&target.id, 0)
        .unwrap()
        .into_iter()
        .filter(|l| matches!(l.event, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(inputs_after, 1, "refused sends must not admit any input");

    host.shutdown().await;
}

fn organize_test_host(dir: &std::path::Path) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    Host::open(
        crate::core::HostOptions::new(
            dir.to_path_buf(),
            1,
            "ui-token".into(),
            dir.display().to_string(),
        ),
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript::default(),
        )),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

fn reason(answer: Box<SurfaceResult>) -> String {
    match *answer {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("expected an error, got {other:?}"),
    }
}

/// Review P2 (round 1): a peer organize key is reserved on disk before the change. While it
/// runs a repeat answers in_progress; a run that ended without recording (cancelled RPC, crash)
/// leaves it pending, which answers unknown_outcome, also after a restart; a recorded success
/// replays; another action under the key is refused.
#[tokio::test]
async fn peer_organize_receipts_are_reserved_before_the_change() {
    let dir = tempfile::tempdir().unwrap();
    let host = organize_test_host(dir.path());
    let thread = ThreadId::from("thr_target");
    let running = reserve_organize_receipt(&host, "k-run", "fp".into()).unwrap();
    let again = reserve_organize_receipt(&host, "k-run", "fp".into())
        .err()
        .unwrap();
    assert_eq!(reason(again), "in_progress");
    // Cancelled mid-change: the pending receipt stays.
    drop(running);
    let lost = reserve_organize_receipt(&host, "k-run", "fp".into())
        .err()
        .unwrap();
    assert_eq!(reason(lost), "unknown_outcome");
    let reopened = RemoteDispatchService::open(Some(dir.path()), None);
    assert!(
        reopened
            .state
            .lock()
            .unwrap()
            .persisted
            .organize_receipts
            .get("k-run")
            .is_some_and(|r| r.response.is_none()),
        "the pending receipt is on disk before the change"
    );
    // A recorded success replays; another action under the key is refused.
    let done = reserve_organize_receipt(&host, "k-done", "fp".into()).unwrap();
    let answer = finish_organize_receipt(
        &host,
        done,
        &thread,
        SurfaceResult::ok(json!({ "sequence": 7 })),
    );
    assert!(matches!(answer, SurfaceResult::Ok { .. }), "{answer:?}");
    let replay = *reserve_organize_receipt(&host, "k-done", "fp".into())
        .err()
        .unwrap();
    let SurfaceResult::Ok { value, .. } = replay else {
        panic!("expected the recorded result, got {replay:?}");
    };
    assert_eq!(value["sequence"], 7);
    assert_eq!(value["threadId"], "thr_target");
    assert_eq!(value["deduplicated"], true);
    let other = reserve_organize_receipt(&host, "k-done", "other".into())
        .err()
        .unwrap();
    assert_eq!(reason(other), "idempotency_mismatch");
    // A refusal drops the reservation: the same call may run again.
    let refused = reserve_organize_receipt(&host, "k-refused", "fp".into()).unwrap();
    finish_organize_receipt(
        &host,
        refused,
        &thread,
        SurfaceResult::err(ErrorCode::PermissionDenied, "not_allowed", "no", false),
    );
    assert!(reserve_organize_receipt(&host, "k-refused", "fp".into()).is_ok());
    host.shutdown().await;
}

/// Review P2 (round 1): a peer that cannot write its receipt store refuses the call before
/// changing anything, and keeps no reservation.
#[tokio::test]
async fn peer_organize_refuses_when_its_receipt_store_cannot_be_written() {
    let dir = tempfile::tempdir().unwrap();
    let host = organize_test_host(dir.path());
    // The temporary file the store writes through is a folder: every write fails.
    std::fs::create_dir_all(dir.path().join("remote-dispatch").join("state.json.tmp")).unwrap();
    let refused = reserve_organize_receipt(&host, "k", "fp".into())
        .err()
        .unwrap();
    assert_eq!(reason(refused), "receipt_store_unavailable");
    assert!(
        host.mesh_state()
            .remote_dispatch()
            .state
            .lock()
            .unwrap()
            .persisted
            .organize_receipts
            .is_empty()
    );
    host.shutdown().await;
}
