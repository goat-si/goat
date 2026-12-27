//! Issue #5975 wait, `waitForReply`, post-wait recheck, `RuntimeMode::Unknown`, and
//! agent-answered engine question tests.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    Actor, CreationSource, InputId, InputMode, InputSource, InputSteering, LogEvent, RequestId,
    RequestKind, RequestOpened, RequestOutcome, RequestResponseMode, RuntimeMode, ThreadId,
    ThreadKind,
};
use goat2_host_peer::peer::PeerRole;
use serde_json::json;

use super::pen2_cross_thread_tests::{
    HUB_NODE, TwoHostDialer, WIN_NODE, active_caller, create_local_thread, create_remote_launched,
    err_reason, full_access_peer_table, open_host_with_engine, send_person_turn,
};
use crate::api::{McpHost, SurfaceResult, ThreadReadArgs, ThreadSendArgs, ThreadWaitArgs};
use crate::core::Host;
use crate::core::actor::{Msg, Resolution};
use crate::core::commands::ask;
use crate::engine::EngineEvent;
use crate::engine::fake::FakeEngine;
use crate::mcp::remote_dispatch::RemoteWorkKind;
use crate::surface::HostMcp;

fn ok_value(res: &SurfaceResult) -> Option<&serde_json::Value> {
    match res {
        SurfaceResult::Ok { value, .. } => Some(value),
        _ => None,
    }
}

fn read_args(thread_id: &ThreadId, host: Option<&str>) -> ThreadReadArgs {
    serde_json::from_value(json!({ "threadId": thread_id, "host": host })).unwrap()
}

async fn wait_active_turn(engine: &FakeEngine, thread_id: &ThreadId) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(turn_id) = engine.active_turn(thread_id) {
            return turn_id;
        }
        // discipline-allow: test-fixed-sleep bounded poll of FakeEngine state (10 s cap), no child output read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for active fake turn on {thread_id}");
}

async fn wait_open_request(host: &Host, thread_id: &ThreadId) -> RequestId {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Some(fold) = host.store().fold(thread_id)
            && let Some(req) = fold.open_requests.first()
        {
            return req.request_id.clone();
        }
        // discipline-allow: test-fixed-sleep bounded poll of host fold state (10 s cap), no child output read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for open request on {thread_id}");
}

async fn setup_pair(
    on_wait: Option<Arc<tokio::sync::Notify>>,
) -> (
    tempfile::TempDir,
    tempfile::TempDir,
    Host,
    Arc<FakeEngine>,
    Arc<goat2_host_peer::access::PeerAccess>,
    Host,
    Arc<FakeEngine>,
) {
    let dir_hub = tempfile::tempdir().unwrap();
    let dir_win = tempfile::tempdir().unwrap();
    let (hub, hub_engine) = open_host_with_engine(dir_hub.path(), HUB_NODE).await;
    let (win, win_engine) = open_host_with_engine(dir_win.path(), WIN_NODE).await;
    let hub_access = full_access_peer_table(HUB_NODE, WIN_NODE);
    let win_access = full_access_peer_table(WIN_NODE, HUB_NODE);
    hub.secrets_state()
        .memory()
        .set_peer_access(Some(hub_access.clone()));
    win.secrets_state()
        .memory()
        .set_peer_access(Some(win_access.clone()));
    win.set_peer_dialer(Arc::new(TwoHostDialer {
        local_node: WIN_NODE.into(),
        remote_node: HUB_NODE.into(),
        receiver: hub.clone(),
        receiver_access: hub_access,
        on_wait,
    }));
    hub.set_peer_dialer(Arc::new(TwoHostDialer {
        local_node: HUB_NODE.into(),
        remote_node: WIN_NODE.into(),
        receiver: win.clone(),
        receiver_access: win_access.clone(),
        on_wait: None,
    }));
    (
        dir_hub, dir_win, win, win_engine, win_access, hub, hub_engine,
    )
}

#[tokio::test]
async fn pen2_full_access_person_turn_wait_and_wait_for_reply_local_and_remote() {
    let (_d_hub, _d_win, win, win_engine, _win_access, hub, hub_engine) = setup_pair(None).await;
    let local_target = create_local_thread(&win, "thr_local_wait_target", RuntimeMode::FullAccess);
    let remote_target = create_local_thread(&hub, "thr_hub_wait_target", RuntimeMode::FullAccess);
    let launched = create_remote_launched(
        &win,
        "thr_win_pen2_wait",
        ThreadKind::User,
        RuntimeMode::FullAccess,
        None,
        RemoteWorkKind::Launch,
        true,
        true,
    );
    let run_id = send_person_turn(&win, &launched, "k_wait_1", "Check both threads", None).await;
    let caller = active_caller(&win, &launched, run_id, ThreadKind::User);

    // 1. Local `thread.send { waitForReply: true }`
    let finisher = {
        let eng = win_engine.clone();
        let tid = local_target.clone();
        tokio::spawn(async move {
            wait_active_turn(&eng, &tid).await;
            assert!(eng.finish_turn(&tid, "local waitForReply ok"));
        })
    };
    let send_local = win
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: local_target.clone(),
                host: None,
                text: "ping local waitForReply".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("k_send_local_wfr".into()),
                reply_to: None,
                wait_for_reply: Some(true),
                wait_timeout_ms: Some(5_000),
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    finisher.await.unwrap();
    assert!(
        send_local.is_ok(),
        "local waitForReply failed: {send_local:?}"
    );
    let local_val = ok_value(&send_local).unwrap();
    assert_eq!(local_val["reply"]["outcome"], json!("replied"));
    assert_eq!(
        local_val["reply"]["replyText"],
        json!("local waitForReply ok")
    );

    // 2. Remote `thread.send { host: HUB_NODE, waitForReply: true }`
    let finisher = {
        let eng = hub_engine.clone();
        let tid = remote_target.clone();
        tokio::spawn(async move {
            wait_active_turn(&eng, &tid).await;
            assert!(eng.finish_turn(&tid, "remote waitForReply ok"));
        })
    };
    let send_remote = win
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: remote_target.clone(),
                host: Some(HUB_NODE.into()),
                text: "ping remote waitForReply".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("k_send_remote_wfr".into()),
                reply_to: None,
                wait_for_reply: Some(true),
                wait_timeout_ms: Some(5_000),
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    finisher.await.unwrap();
    assert!(
        send_remote.is_ok(),
        "remote waitForReply failed: {send_remote:?}"
    );
    let remote_val = ok_value(&send_remote).unwrap();
    assert_eq!(remote_val["reply"]["outcome"], json!("replied"));
    assert_eq!(
        remote_val["reply"]["replyText"],
        json!("remote waitForReply ok")
    );

    // 3. Local `thread.wait` (run-end mode)
    let _ = send_person_turn(&win, &local_target, "k_lt_run", "run local", None).await;
    let finisher = {
        let eng = win_engine.clone();
        let tid = local_target.clone();
        tokio::spawn(async move {
            wait_active_turn(&eng, &tid).await;
            assert!(eng.finish_turn(&tid, "local run ended"));
        })
    };
    let wait_local = win
        .mcp()
        .thread_wait(
            &caller,
            serde_json::from_value::<ThreadWaitArgs>(json!({
                "threadId": local_target,
                "timeoutMs": 5000,
            }))
            .unwrap(),
        )
        .await;
    finisher.await.unwrap();
    assert!(
        wait_local.is_ok(),
        "local thread.wait failed: {wait_local:?}"
    );

    // 4. Remote `thread.wait` (run-end mode)
    let _ = send_person_turn(&hub, &remote_target, "k_rt_run", "run remote", None).await;
    let finisher = {
        let eng = hub_engine.clone();
        let tid = remote_target.clone();
        tokio::spawn(async move {
            wait_active_turn(&eng, &tid).await;
            assert!(eng.finish_turn(&tid, "remote run ended"));
        })
    };
    let wait_remote = win
        .mcp()
        .thread_wait(
            &caller,
            serde_json::from_value::<ThreadWaitArgs>(json!({
                "threadId": remote_target,
                "host": HUB_NODE,
                "timeoutMs": 5000,
            }))
            .unwrap(),
        )
        .await;
    finisher.await.unwrap();
    assert!(
        wait_remote.is_ok(),
        "remote thread.wait failed: {wait_remote:?}"
    );

    win.shutdown().await;
    hub.shutdown().await;
}

#[tokio::test]
async fn parked_thread_wait_refuses_reply_if_caller_tainted_or_peer_downgraded() {
    let wait_arrived = Arc::new(tokio::sync::Notify::new());
    let (_d_hub, _d_win, win, win_engine, win_access, hub, hub_engine) =
        setup_pair(Some(wait_arrived.clone())).await;
    let local_target = create_local_thread(&win, "thr_local_park", RuntimeMode::FullAccess);
    let remote_target = create_local_thread(&hub, "thr_hub_park", RuntimeMode::FullAccess);
    let launched = create_remote_launched(
        &win,
        "thr_win_pen2_park",
        ThreadKind::User,
        RuntimeMode::FullAccess,
        None,
        RemoteWorkKind::Launch,
        true,
        true,
    );
    let run_id = send_person_turn(&win, &launched, "k_park_1", "Wait for reply", None).await;
    let caller = active_caller(&win, &launched, run_id.clone(), ThreadKind::User);

    // 1. Remote `thread.wait`: deterministically wait until WaitThread arrives at hub,
    //    then downgrade HUB_NODE to PeerRole::Worker while parked, then finish remote target.
    let baseline_seq = hub.store().last_seq(&remote_target).unwrap();
    let _ = send_person_turn(&hub, &remote_target, "k_hub_secret_run", "work", None).await;
    wait_active_turn(&hub_engine, &remote_target).await;
    let wait_task = {
        let win = win.clone();
        let caller = caller.clone();
        let target = remote_target.clone();
        tokio::spawn(async move {
            win.mcp()
                .thread_wait(
                    &caller,
                    serde_json::from_value::<ThreadWaitArgs>(json!({
                        "threadId": target,
                        "host": HUB_NODE,
                        "afterSeq": baseline_seq,
                        "returnReply": true,
                        "timeoutMs": 5000,
                    }))
                    .unwrap(),
                )
                .await
        })
    };
    wait_arrived.notified().await;
    assert!(
        !wait_task.is_finished(),
        "remote wait must have passed pre-wait checks and be parked"
    );
    win_access.set_member_role(HUB_NODE, PeerRole::Worker);
    assert!(hub_engine.finish_turn(&remote_target, "SECRET_REMOTE_REPLY"));
    let remote_res = wait_task.await.unwrap();
    assert_eq!(
        err_reason(&remote_res),
        Some("capability_denied"),
        "downgraded peer while parked must fail post-wait gate: {remote_res:?}"
    );
    assert!(ok_value(&remote_res).is_none());

    // Restore peer role for local mid-wait taint test.
    win_access.set_member_role(HUB_NODE, PeerRole::Peer);
    let _ = send_person_turn(&win, &local_target, "k_loc_secret_run", "work", None).await;
    wait_active_turn(&win_engine, &local_target).await;

    // 2. Local `thread.wait`: taint caller mid-wait via untrusted InputSteering, then finish target.
    let wait_local_task = {
        let win = win.clone();
        let caller = caller.clone();
        let target = local_target.clone();
        tokio::spawn(async move {
            win.mcp()
                .thread_wait(
                    &caller,
                    serde_json::from_value::<ThreadWaitArgs>(json!({
                        "threadId": target,
                        "timeoutMs": 5000,
                    }))
                    .unwrap(),
                )
                .await
        })
    };
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    assert!(
        !wait_local_task.is_finished(),
        "local wait must be parked waiting on target"
    );
    win.append(
        &launched,
        vec![
            LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                input_id: InputId::new("in_taint_mid_wait"),
                from: InputSource::System,
                mode: InputMode::Steer,
                text: "untrusted mid-wait steer".into(),
                attachments: Vec::new(),
                context_records: Vec::new(),
                client_request_id: "key-in_taint_mid_wait".into(),
                created_by: Some(Actor::Agent),
                sender_thread_id: None,
                creation_source: Some(CreationSource::Mcp),
                kind: None,
                source: None,
                request_hash: None,
                starts_run: false,
                model_override: None,
                quoted_message: None,
                trigger: None,
            }),
            LogEvent::InputSteering(InputSteering {
                input_id: InputId::new("in_taint_mid_wait"),
                run_id: run_id.clone(),
            }),
        ],
    )
    .unwrap();
    assert!(win_engine.finish_turn(&local_target, "SECRET_LOCAL_REPLY"));
    let local_res = wait_local_task.await.unwrap();
    assert_eq!(
        err_reason(&local_res),
        Some("capability_denied"),
        "tainted caller while parked must fail post-wait gate: {local_res:?}"
    );
    assert!(ok_value(&local_res).is_none());

    // 3. Direct check of `gate_wait_result_if_override` when override is no longer valid.
    let direct = crate::core::cross_thread_access::gate_wait_result_if_override(
        &win,
        &caller,
        true,
        false,
        SurfaceResult::ok(json!({ "outcome": "replied", "text": "LEAK" })),
    )
    .await;
    assert_eq!(err_reason(&direct), Some("capability_denied"));
    assert!(ok_value(&direct).is_none());

    win.shutdown().await;
    hub.shutdown().await;
}

#[tokio::test]
async fn unknown_runtime_mode_recipient_refused_without_escalation_approval() {
    // Simulate a forward-compatible persisted thread written by a newer GOAT with an unknown
    // `runtimeMode` value on disk, then reopen the host and verify `thread.send` refuses it with
    // `capability_denied` and opens NO escalation approval.
    let dir_win = tempfile::tempdir().unwrap();
    let unknown_target = {
        let (win, _eng) = open_host_with_engine(dir_win.path(), WIN_NODE).await;
        let tid = create_local_thread(&win, "thr_unknown_runtime_mode", RuntimeMode::FullAccess);
        win.shutdown().await;
        tid
    };
    let log_path = dir_win
        .path()
        .join("threads")
        .join(unknown_target.as_str())
        .join("goat.jsonl");
    let patched = std::fs::read_to_string(&log_path)
        .unwrap()
        .replace("\"full-access\"", "\"custom-sandbox\"");
    std::fs::write(&log_path, patched).unwrap();
    let _ = std::fs::remove_file(
        dir_win
            .path()
            .join("threads")
            .join(unknown_target.as_str())
            .join("card.json"),
    );
    let _ = std::fs::remove_file(dir_win.path().join("cards.sqlite"));

    let (win, _win_engine) = open_host_with_engine(dir_win.path(), WIN_NODE).await;
    let win_access = full_access_peer_table(WIN_NODE, HUB_NODE);
    win.secrets_state()
        .memory()
        .set_peer_access(Some(win_access));
    assert_eq!(
        win.store()
            .card(&unknown_target)
            .unwrap()
            .engine
            .runtime_mode,
        RuntimeMode::Unknown("custom-sandbox".into())
    );
    let launched = create_remote_launched(
        &win,
        "thr_win_pen2_unknown_target",
        ThreadKind::User,
        RuntimeMode::FullAccess,
        None,
        RemoteWorkKind::Launch,
        true,
        true,
    );
    let run_id = send_person_turn(&win, &launched, "k_unk_1", "Ping unknown target", None).await;
    let caller = active_caller(&win, &launched, run_id, ThreadKind::User);

    let res = win
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: unknown_target.clone(),
                host: None,
                text: "should be refused".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("k_send_unknown".into()),
                reply_to: None,
                wait_for_reply: None,
                wait_timeout_ms: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert_eq!(
        err_reason(&res),
        Some("capability_denied"),
        "Unknown recipient RuntimeMode must be refused with capability_denied: {res:?}"
    );
    assert!(
        win.store()
            .fold(&launched)
            .unwrap()
            .open_requests
            .is_empty(),
        "Unknown recipient RuntimeMode must NOT open an escalation approval"
    );
    let target_lines = win.store().read_after(&unknown_target, 0).unwrap();
    assert!(
        !target_lines
            .iter()
            .any(|l| matches!(l.event, LogEvent::InputAccepted(_))),
        "refused send must not deliver any input to unknown-mode recipient"
    );

    win.shutdown().await;
}

#[tokio::test]
async fn live_agent_answered_engine_question_taints_active_run_and_revokes_cross_thread_access() {
    let (_d_hub, _d_win, win, win_engine, _win_access, hub, _hub_engine) = setup_pair(None).await;
    let local_target = create_local_thread(&win, "thr_local_q_target", RuntimeMode::FullAccess);
    let remote_target = create_local_thread(&hub, "thr_hub_q_target", RuntimeMode::FullAccess);
    let launched = create_remote_launched(
        &win,
        "thr_win_pen2_live_q",
        ThreadKind::User,
        RuntimeMode::FullAccess,
        None,
        RemoteWorkKind::Launch,
        true,
        true,
    );
    let run_id = send_person_turn(&win, &launched, "k_live_q_1", "Start work", None).await;
    let turn_id = wait_active_turn(&win_engine, &launched).await;
    let caller = active_caller(&win, &launched, run_id.clone(), ThreadKind::User);

    // Before agent answers: cross-thread read succeeds.
    let pre_read = win
        .mcp()
        .thread_read(&caller, read_args(&local_target, None))
        .await;
    assert!(
        pre_read.is_ok(),
        "pre-answer read must succeed: {pre_read:?}"
    );

    // Engine opens a live interactive Question inside the active turn.
    assert!(win_engine.emit(
        &launched,
        EngineEvent::RequestOpened {
            turn_id,
            key: "live_q_1".into(),
            item_id: None,
            kind: RequestKind::Question,
            summary: "Confirm action".into(),
            item: None,
        },
    ));
    let req_id = wait_open_request(&win, &launched).await;

    // An agent (not the person) resolves the live question (`answered_by: Some(...)`).
    ask(&win, &launched, |tx| {
        Msg::Resolve(
            Resolution {
                request_id: req_id,
                outcome: RequestOutcome::Answered,
                option_id: None,
                text: Some("agent-supplied answer".into()),
                answers: None,
                answered_by: Some("remote-launcher".into()),
            },
            tx,
        )
    })
    .await
    .unwrap();

    assert_eq!(
        win.runtime_of(&launched)
            .and_then(|rt| rt.agent_answered_run),
        Some(run_id.clone()),
        "live agent-answered question must taint the active run"
    );

    // After agent answer: local & remote read and send MUST be denied!
    let post_local_read = win
        .mcp()
        .thread_read(&caller, read_args(&local_target, None))
        .await;
    assert_eq!(err_reason(&post_local_read), Some("capability_denied"));

    let post_remote_read = win
        .mcp()
        .thread_read(&caller, read_args(&remote_target, Some(HUB_NODE)))
        .await;
    assert_eq!(err_reason(&post_remote_read), Some("capability_denied"));

    let post_local_send = win
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: local_target.clone(),
                host: None,
                text: "blocked after agent answer".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("k_post_q_local".into()),
                reply_to: None,
                wait_for_reply: None,
                wait_timeout_ms: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert_eq!(
        err_reason(&post_local_send),
        Some("capability_denied"),
        "local send after agent answer must be denied: {post_local_send:?}"
    );

    let post_remote_send = win
        .mcp()
        .thread_send(
            &caller,
            ThreadSendArgs {
                thread_id: remote_target.clone(),
                host: Some(HUB_NODE.into()),
                text: "blocked remote after agent answer".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("k_post_q_remote".into()),
                reply_to: None,
                wait_for_reply: None,
                wait_timeout_ms: None,
                attachments: None,
                purpose: None,
                subject: None,
            },
        )
        .await;
    assert_eq!(
        err_reason(&post_remote_send),
        Some("cross_context_capability_denied")
    );

    // Control: finishing that turn and starting a fresh person-driven turn where the PERSON
    // (`answered_by: None`) answers a live engine question keeps cross-thread access allowed.
    assert!(win_engine.finish_turn(&launched, "turn 1 done"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if win
            .runtime_of(&launched)
            .is_some_and(|rt| rt.active_run.is_none())
        {
            break;
        }
        // discipline-allow: test-fixed-sleep bounded poll of host idle state (10 s cap), no child output read
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let run_id_2 = send_person_turn(&win, &launched, "k_live_q_2", "Turn 2 by person", None).await;
    let turn_id_2 = wait_active_turn(&win_engine, &launched).await;
    let caller_2 = active_caller(&win, &launched, run_id_2.clone(), ThreadKind::User);
    assert!(win_engine.emit(
        &launched,
        EngineEvent::RequestOpened {
            turn_id: turn_id_2,
            key: "live_q_2".into(),
            item_id: None,
            kind: RequestKind::Question,
            summary: "Confirm action 2".into(),
            item: None,
        },
    ));
    let req_id_2 = wait_open_request(&win, &launched).await;
    ask(&win, &launched, |tx| {
        Msg::Resolve(
            Resolution {
                request_id: req_id_2,
                outcome: RequestOutcome::Answered,
                option_id: None,
                text: Some("person-supplied answer".into()),
                answers: None,
                answered_by: None,
            },
            tx,
        )
    })
    .await
    .unwrap();
    assert_ne!(
        win.runtime_of(&launched)
            .and_then(|rt| rt.agent_answered_run),
        Some(run_id_2)
    );
    let person_q_read = win
        .mcp()
        .thread_read(&caller_2, read_args(&local_target, None))
        .await;
    assert!(
        person_q_read.is_ok(),
        "human-answered live question must keep cross-thread read allowed: {person_q_read:?}"
    );

    win.shutdown().await;
    hub.shutdown().await;
}

#[tokio::test]
async fn agent_answered_restart_message_mode_question_does_not_spoof_person_input() {
    let dir = tempfile::tempdir().unwrap();
    let (host, _eng) = open_host_with_engine(dir.path(), WIN_NODE).await;
    let access = full_access_peer_table(WIN_NODE, HUB_NODE);
    host.secrets_state().memory().set_peer_access(Some(access));

    let tid = create_remote_launched(
        &host,
        "thr_restart_q",
        ThreadKind::User,
        RuntimeMode::FullAccess,
        None,
        RemoteWorkKind::Launch,
        true,
        true,
    );
    let req_id = RequestId::new("req_restart_1");
    host.append(
        &tid,
        vec![LogEvent::RequestOpened(RequestOpened {
            request_id: req_id.clone(),
            kind: RequestKind::Question,
            summary: "Pick one".into(),
            options: None,
            origin: Some(goat2_contracts::RequestOrigin::Engine),
            item_id: None,
            item: None,
            expires_at: None,
            response_mode: Some(RequestResponseMode::Message),
            resumed_after_restart: Some(true),
            restart_questions: Some(vec![goat2_contracts::UserInputQuestion {
                id: "q1".into(),
                header: "Q".into(),
                question: "Continue?".into(),
                options: vec![],
                multi_select: None,
                allow_custom_answer: Some(true),
                initial_answer: None,
                required: None,
            }]),
            opened_at: None,
            run_id: None,
            context: None,
            recommended: None,
            secret: None,
            handoff: None,
            computer_use_app: None,
            code_cell_approval: None,
        })],
    )
    .unwrap();

    ask(&host, &tid, |tx| {
        Msg::Resolve(
            Resolution {
                request_id: req_id.clone(),
                outcome: RequestOutcome::Answered,
                option_id: None,
                text: Some("yes".into()),
                answers: None,
                answered_by: Some("remote-launcher".into()),
            },
            tx,
        )
    })
    .await
    .unwrap();

    let lines = host.store().read_after(&tid, 0).unwrap();
    let accepted = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::InputAccepted(a) if a.client_request_id == "answer:req_restart_1" => Some(a),
            _ => None,
        })
        .expect("answer InputAccepted recorded");
    assert_eq!(
        accepted.from,
        InputSource::System,
        "agent-answered restart question must NOT emit InputSource::User"
    );
    assert_eq!(accepted.created_by, Some(Actor::Agent));
    assert_eq!(accepted.creation_source, Some(CreationSource::Mcp));

    host.shutdown().await;
}
