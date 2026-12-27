//! Symmetric remote control between trusted Pen 2 peers (owner directive 2026-12-09, devlog
//! 2026-12-09-symmetric-remote-host-mcp-parity.md): a full peer stops, interrupts and changes the
//! queue of any thread here not above its caller's runtime mode and reads this machine's projects;
//! a worker member reaches only its own launches; an older sender keeps the launcher-only rule; a
//! write is refused in the thread's actor when the thread's mode is above the caller's.

use std::collections::BTreeSet;
use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, HostFrame, InputMode, MachineRef, MeshHello, ThreadKind};
use goat2_host_peer::access::PeerAccess;
use goat2_host_peer::peer::PeerRole;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::api::Caller;
use crate::api::SurfaceResult;
use crate::api::WsHost;
use crate::core::Host;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::mcp::remote_dispatch::remote_queue::handle_remote_projects;
use crate::mcp::remote_dispatch::remote_queue::handle_remote_queue;
use crate::stall::StallRecorder;
use crate::ws::peer::Peer;
use async_trait::async_trait;
use goat2_contracts::RunId;
use goat2_contracts::RuntimeMode;
use goat2_contracts::ThreadId;
use serde_json::Value;
use serde_json::json;
use std::path::Path;

pub(super) const FULL: &str = "m-full";
pub(super) const WORKER: &str = "m-worker";
pub(super) const ORIGIN_THREAD: &str = "thr_remote_caller";

pub(super) struct Bound;

#[async_trait]
impl PeerDialer for Bound {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        Err(RemoteDialError::UnknownPeer("unused".into()))
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == FULL || node_id == WORKER
    }
}

pub(super) async fn open_host(dir: &Path, machine: &str) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let host = Host::open(
        HostOptions::new(dir.to_path_buf(), 1, "t".into(), dir.display().to_string())
            .with_peer_tools(Arc::new(crate::McpDispatch)),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript {
            auto_finish: false,
            ..Default::default()
        })),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.set_machine(MachineRef {
        node_id: machine.into(),
        name: machine.into(),
    });
    host.start(&[]).await.unwrap();
    host
}

pub(super) fn access() -> Arc<PeerAccess> {
    let access = PeerAccess::new("m-here");
    access.set_members(BTreeSet::from([
        "m-here".to_owned(),
        FULL.to_owned(),
        WORKER.to_owned(),
    ]));
    access.set_member_role(WORKER, PeerRole::Worker);
    access
}

pub(super) fn peer(node: &str) -> Peer {
    Peer {
        node_id: node.into(),
        name: node.into(),
    }
}

pub(super) fn thread(host: &Host, id: &str, mode: RuntimeMode) -> ThreadId {
    let card = crate::core::commands::create_thread(
        host,
        Some(ThreadId::new(id.to_owned())),
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: id.into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: crate::core::commands::engine_config(
                &goat2_contracts::ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6.1-terra".into(),
                    options: None,
                },
                mode,
                host.options().data_dir.display().to_string(),
            ),
            project_id: None,
        },
    )
    .unwrap();
    card.id
}

/// A running turn plus two queued follow-ups (the fold's queue: the two); answers their ids.
async fn queued(host: &Host, thread: &ThreadId) -> Vec<String> {
    for (i, text) in ["run", "first queued", "second queued"]
        .into_iter()
        .enumerate()
    {
        WsHost::command(
            host,
            ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: format!("req-{i}"),
                client_request_id: format!("key-{thread}-{i}"),
                thread_id: thread.clone(),
                text: text.to_owned(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            },
        )
        .await
        .unwrap();
        if i == 0 {
            // The first input's run must have started before the follow-ups queue behind it, or
            // the queue would still hold it too (bounded wait, as a loaded machine needs).
            let started = std::time::Instant::now();
            while host
                .store()
                .fold(thread)
                .unwrap()
                .active_run_input_ids
                .is_empty()
            {
                assert!(
                    started.elapsed() < std::time::Duration::from_secs(10),
                    "run started"
                );
                tokio::task::yield_now().await;
            }
        }
    }
    let fold = host.store().fold(thread).unwrap();
    fold.queued_inputs
        .iter()
        .filter(|q| !fold.active_run_input_ids.contains(&q.input_id))
        .map(|q| q.input_id.as_str().to_owned())
        .collect()
}

pub(super) fn reason(result: &SurfaceResult) -> &str {
    match result {
        SurfaceResult::Error { error } => error.reason.as_str(),
        _ => "ok",
    }
}

pub(super) fn caller() -> ThreadId {
    ThreadId::new(ORIGIN_THREAD.to_owned())
}

#[tokio::test]
async fn a_full_peer_stops_and_interrupts_any_thread_under_its_mode_a_worker_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), "m-here").await;
    host.set_peer_dialer(Arc::new(Bound));
    let access = access();
    let low = thread(&host, "thr_low", RuntimeMode::AutoAcceptEdits);
    let high = thread(&host, "thr_high", RuntimeMode::FullAccess);
    let mode = Some(RuntimeMode::AutoAcceptEdits);

    let stop = |node: &'static str, id: ThreadId, mode: Option<RuntimeMode>| {
        let (host, access) = (host.clone(), access.clone());
        async move {
            handle_remote_stop(&host, &peer(node), caller(), id, mode, Some(&access), None).await
        }
    };
    // A full peer reaches a thread it did not launch, under its caller's mode.
    assert_eq!(reason(&stop(FULL, low.clone(), mode.clone()).await), "ok");
    // Above the caller's mode: refused.
    assert_eq!(
        reason(&stop(FULL, high.clone(), mode.clone()).await),
        "runtime_mode_escalation_denied"
    );
    // A worker member reaches only its own launches; an older sender (no mode) only the launcher.
    assert_eq!(
        reason(&stop(WORKER, low.clone(), mode.clone()).await),
        "not_authorized"
    );
    assert_eq!(
        reason(&stop(FULL, low.clone(), None).await),
        "not_authorized"
    );

    let interrupt = |node: &'static str, run: Option<RunId>, mode: Option<RuntimeMode>| {
        let (host, access, low) = (host.clone(), access.clone(), low.clone());
        async move {
            handle_remote_interrupt(
                &host,
                &peer(node),
                caller(),
                low,
                run,
                None,
                None,
                mode,
                Some(&access),
            )
            .await
        }
    };
    // Without runId (the active run) from a new sender; an old-shape frame must name its run.
    assert_eq!(reason(&interrupt(FULL, None, mode.clone()).await), "ok");
    assert_eq!(reason(&interrupt(FULL, None, None).await), "invalid_params");
    assert_eq!(
        reason(&interrupt(WORKER, None, mode.clone()).await),
        "not_authorized"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_full_peer_reads_and_changes_a_queue_under_its_mode_and_never_above_it() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), "m-here").await;
    host.set_peer_dialer(Arc::new(Bound));
    let access = access();
    let low = thread(&host, "thr_qlow", RuntimeMode::AutoAcceptEdits);
    let high = thread(&host, "thr_qhigh", RuntimeMode::FullAccess);
    let low_ids = queued(&host, &low).await;
    let high_ids = queued(&host, &high).await;
    assert_eq!(low_ids.len(), 2, "two queued follow-ups");
    let queue = |node: &'static str, mode: Option<RuntimeMode>, path: &'static str, args: Value| {
        let (host, access) = (host.clone(), access.clone());
        async move {
            handle_remote_queue(
                &host,
                &peer(node),
                caller(),
                mode,
                path.into(),
                args,
                Some(&access),
            )
            .await
        }
    };
    let listed = queue(FULL, None, "queue.list", json!({"threadId": low})).await;
    let SurfaceResult::Ok { value, .. } = &listed else {
        panic!("{listed:?}");
    };
    assert_eq!(value["queuedRuns"].as_array().unwrap().len(), 2, "{value}");
    assert_eq!(
        reason(&queue(WORKER, None, "queue.list", json!({"threadId": low})).await),
        "not_authorized"
    );
    let mode = Some(RuntimeMode::AutoAcceptEdits);
    let cancel = |id: &ThreadId, run: &str| json!({"threadId": id, "queuedRunId": run, "clientRequestId": "c1"});
    assert_eq!(
        reason(
            &queue(
                FULL,
                mode.clone(),
                "queue.cancel",
                cancel(&high, &high_ids[0])
            )
            .await
        ),
        "runtime_mode_escalation_denied"
    );
    assert_eq!(
        reason(
            &queue(
                WORKER,
                mode.clone(),
                "queue.cancel",
                cancel(&low, &low_ids[0])
            )
            .await
        ),
        "not_authorized"
    );
    // host inside the args, a read sent as a write, and a missing threadId are refused.
    let mut with_host = cancel(&low, &low_ids[0]);
    with_host["host"] = json!("m-third");
    assert_eq!(
        reason(&queue(FULL, mode.clone(), "queue.cancel", with_host).await),
        "invalid_params"
    );
    assert_eq!(
        reason(&queue(FULL, mode.clone(), "queue.list", json!({"threadId": low})).await),
        "invalid_params"
    );
    assert_eq!(
        reason(&queue(FULL, None, "queue.list", json!({})).await),
        "invalid_params"
    );
    assert_eq!(
        reason(
            &queue(
                FULL,
                mode.clone(),
                "queue.cancel",
                cancel(&low, &low_ids[0])
            )
            .await
        ),
        "ok"
    );
    let left = host.store().fold(&low).unwrap().queued_inputs;
    assert!(
        left.iter().all(|q| q.input_id.as_str() != low_ids[0]),
        "the cancelled input left the queue"
    );
    assert_eq!(
        host.store().fold(&high).unwrap().queued_inputs.len(),
        2,
        "nothing changed above the caller's mode"
    );
    host.shutdown().await;
}

/// The ceiling is checked in the thread's actor, not only before: a write that reaches the actor
/// with a ceiling below the thread's live mode changes nothing (the race the plan audit named).
#[tokio::test]
async fn the_actor_refuses_a_write_above_the_call_ceiling() {
    use goat2_host_ports::remote_symmetry::with_call_ceiling;
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), "m-here").await;
    let high = thread(&host, "thr_raced", RuntimeMode::FullAccess);
    let ids = queued(&host, &high).await;
    let cancel = WsHost::command(
        &host,
        crate::api::Command::CancelQueued {
            machine: None,
            req_id: "r".into(),
            client_request_id: "ceiling-1".into(),
            thread_id: high.clone(),
            input_id: goat2_contracts::InputId::new(ids[0].clone()),
            expected_queue_revision: None,
        },
    );
    let refused = with_call_ceiling(RuntimeMode::AutoAcceptEdits, cancel).await;
    let refused = format!("{refused:?}");
    assert!(
        refused.contains("above the caller's auto-accept-edits mode"),
        "refused by the actor's ceiling check: {refused}"
    );
    let stop =
        with_call_ceiling(RuntimeMode::AutoAcceptEdits, host.stop_thread(&high, false)).await;
    assert_eq!(
        stop.map_err(|r| r.code),
        Err(crate::api::Reason::RuntimeModeEscalationDenied)
    );
    assert_eq!(host.store().fold(&high).unwrap().queued_inputs.len(), 2);
    assert!(
        host.runtime_of(&high)
            .and_then(|rt| rt.active_run)
            .is_some(),
        "the run is still going"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_full_peer_reads_project_summaries_a_worker_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), "m-here").await;
    host.set_peer_dialer(Arc::new(Bound));
    let access = access();
    let read = |node: &'static str, path: &'static str, args: Value| {
        let (host, access) = (host.clone(), access.clone());
        async move {
            handle_remote_projects(
                &host,
                &peer(node),
                caller(),
                path.into(),
                args,
                Some(&access),
            )
            .await
        }
    };
    let listed = read(FULL, "project.list", json!({})).await;
    if host.forge_state().projects().is_ok() {
        assert_eq!(reason(&listed), "ok", "{listed:?}");
    }
    assert_eq!(
        reason(&read(WORKER, "project.list", json!({})).await),
        "not_authorized"
    );
    assert_eq!(
        reason(&read(FULL, "project.list", json!({"host": "m-third"})).await),
        "invalid_params"
    );
    assert_eq!(
        reason(&read(FULL, "project.create", json!({})).await),
        "invalid_params"
    );
    host.shutdown().await;
}

// ------------------------------------------------------------------ two machines over /mesh/rpc

/// The owning machine as the caller dials it: a `/mesh/rpc` socket advertising `caps`, every request
/// answered by [handle_peer_rpc_with_access] for the Pen-proved caller, whose frames are kept.
pub(super) struct Loop {
    pub(super) receiver: Host,
    pub(super) access: Arc<PeerAccess>,
    pub(super) caps: Vec<String>,
    pub(super) seen: Arc<std::sync::Mutex<Vec<Value>>>,
}

#[async_trait]
impl PeerDialer for Loop {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let (receiver, access, caps, seen) = (
            self.receiver.clone(),
            self.access.clone(),
            self.caps.clone(),
            self.seen.clone(),
        );
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: caps,
                    host_version: "test".into(),
                },
                machine: MachineRef {
                    node_id: "m-here".into(),
                    name: "m-here".into(),
                },
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                seen.lock()
                    .unwrap()
                    .push(serde_json::from_str(&text).unwrap());
                let req: PeerRpcRequest = serde_json::from_str(&text).unwrap();
                let resp =
                    handle_peer_rpc_with_access(&receiver, &peer(FULL), req, Some(&access)).await;
                let _ = ws
                    .send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                    .await;
            }
        });
        Ok(OpenedPeerStream {
            stream: crate::ws::peer::peer_io(Vec::new(), client),
            peer_node_id: "m-here".into(),
            peer_name: "m-here".into(),
            expect_device: Some("m-here".into()),
        })
    }
}

pub(super) fn active(host: &Host, thread: &ThreadId) -> Caller {
    let run = RunId::new(format!("run-{thread}"));
    host.runtime_table().lock().unwrap().insert(
        thread.clone(),
        crate::core::Runtime {
            active_run: Some(run.clone()),
            session_alive: true,
            process_generation: 1,
            kind: Some(ThreadKind::User),
            ..crate::core::Runtime::default()
        },
    );
    Caller {
        thread_id: thread.clone(),
        run_id: run,
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

#[tokio::test]
async fn queue_and_stop_with_host_reach_a_thread_another_machine_did_not_launch() {
    let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let caller_host = open_host(dir_a.path(), FULL).await;
    let owner = open_host(dir_b.path(), "m-here").await;
    owner.set_peer_dialer(Arc::new(Bound));
    let target = thread(&owner, "thr_target", RuntimeMode::AutoAcceptEdits);
    let ids = queued(&owner, &target).await;
    let me = thread(&caller_host, ORIGIN_THREAD, RuntimeMode::FullAccess);
    let caller = active(&caller_host, &me);
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let all = goat2_host_peer::peer::MESH_CAPABILITIES
        .iter()
        .map(|c| (*c).to_owned())
        .collect::<Vec<_>>();
    caller_host.set_peer_dialer(Arc::new(Loop {
        receiver: owner.clone(),
        access: access(),
        caps: all.clone(),
        seen: seen.clone(),
    }));
    let listed = queue_remote(
        &caller_host,
        &caller,
        "m-here",
        "queue.list",
        json!({"threadId": target}),
        false,
    )
    .await;
    let SurfaceResult::Ok { value, .. } = &listed else {
        panic!("{listed:?}");
    };
    assert_eq!(value["host"], "m-here");
    assert_eq!(value["queuedRuns"].as_array().unwrap().len(), 2, "{value}");
    let cancelled = queue_remote(
        &caller_host,
        &caller,
        "m-here",
        "queue.cancel",
        json!({"threadId": target, "queuedRunId": ids[1], "clientRequestId": "k1"}),
        true,
    )
    .await;
    assert_eq!(reason(&cancelled), "ok", "{cancelled:?}");
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|f| f["body"]["op"] == "queue_write"
                && f["body"]["callerRuntimeMode"] == "full-access"),
        "the write carried the caller's mode"
    );
    let stopped = thread_stop_remote(&caller_host, &caller, "m-here", target.clone()).await;
    assert_eq!(reason(&stopped), "ok", "{stopped:?}");

    // An owning machine without the new capabilities: nothing new is sent.
    let older: Vec<String> = all
        .into_iter()
        .filter(|c| {
            c != goat2_host_peer::peer::MESH_CAP_REMOTE_QUEUE
                && c != goat2_host_peer::peer::MESH_CAP_REMOTE_STOP_ANY
        })
        .collect();
    let seen_old = Arc::new(std::sync::Mutex::new(Vec::new()));
    caller_host.set_peer_dialer(Arc::new(Loop {
        receiver: owner.clone(),
        access: access(),
        caps: older,
        seen: seen_old.clone(),
    }));
    let outdated = queue_remote(
        &caller_host,
        &caller,
        "m-here",
        "queue.list",
        json!({"threadId": target}),
        false,
    )
    .await;
    assert_eq!(reason(&outdated), "remote_outdated");
    let args = crate::api::ThreadInterruptArgs {
        thread_id: target.clone(),
        host: Some("m-here".into()),
        run_id: None,
        reason: None,
        stop_cascade: false,
        client_request_id: "i1".into(),
    };
    let outdated = thread_interrupt_remote(&caller_host, &caller, "m-here", args).await;
    assert_eq!(reason(&outdated), "remote_outdated");
    // An older owner keeps the launcher-only stop: the frame goes out without a mode and is refused.
    let refused = thread_stop_remote(&caller_host, &caller, "m-here", target.clone()).await;
    assert_eq!(reason(&refused), "not_authorized");
    let frames = seen_old.lock().unwrap().clone();
    assert!(
        frames
            .iter()
            .all(|f| f["body"]["op"] == "stop_thread"
                && f["body"].get("callerRuntimeMode").is_none()),
        "only an old-shape stop was sent: {frames:?}"
    );
    caller_host.shutdown().await;
    owner.shutdown().await;
}

/// C-Gate r1 P1: the mode a stop or queue write carries is checked again right before it leaves
/// (after the handshake): a caller whose mode changed, or whose run ended, sends nothing.
#[tokio::test]
async fn a_write_that_carries_a_stale_mode_or_an_ended_run_is_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), "m-here").await;
    let me = thread(&host, ORIGIN_THREAD, RuntimeMode::FullAccess);
    let caller = active(&host, &me);
    let recheck = |mode: RuntimeMode| {
        let (host, caller) = (host.clone(), caller.clone());
        async move { remote_queue::recheck_caller(&host, &caller, &mode).await }
    };
    assert!(recheck(RuntimeMode::FullAccess).await.is_ok());
    let stale = recheck(RuntimeMode::AutoAcceptEdits).await.unwrap_err();
    assert_eq!(reason(&stale), "caller_changed");
    host.runtime_table().lock().unwrap().remove(&me);
    assert_ne!(
        reason(&recheck(RuntimeMode::FullAccess).await.unwrap_err()),
        "ok"
    );
    host.shutdown().await;
}
