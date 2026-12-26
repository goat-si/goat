//! P4-09: `thread.interrupt` with `stopCascade: true` stops the whole thread as GOAT 1 does
//! (apps/server/src/mcp/OrchestratorMcpService.ts:3615-3651 @ 916b5ccc1b2): its run ends, its queue
//! stays held and the threads it started stop too, here or, with `host`, on the machine that owns
//! it (`remote_dispatch.cancel/1`). A peer without that capability gets the plain interrupt, and the
//! answer says `stopCascade: false` (ChannelRemoteWorkers.ts:2683-2700 @ 916b5ccc1b2). Waits follow
//! card updates; nothing here sleeps.

use super::*;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{HostFrame, MeshHello, RunOutcome};
use goat2_host::api::ThreadInterruptArgs;
use goat2_host::ws::peer::{
    MESH_CAP_REMOTE_DISPATCH, MESH_CAP_REMOTE_STOP, MESH_CAP_REMOTE_STOP_ANY,
};
use tokio::sync::broadcast::error::RecvError;
use tokio_tungstenite::tungstenite::Message;

fn cascade(
    thread_id: &ThreadId,
    host: Option<&str>,
    run_id: Option<RunId>,
    key: &str,
) -> ThreadInterruptArgs {
    ThreadInterruptArgs {
        thread_id: thread_id.clone(),
        host: host.map(str::to_owned),
        run_id,
        reason: Some("Stop everything".into()),
        stop_cascade: true,
        client_request_id: key.into(),
    }
}

fn outcome(host: &Host, tid: &ThreadId, run: &RunId) -> Option<RunOutcome> {
    host.store()
        .read_after(tid, 0)
        .unwrap_or_default()
        .into_iter()
        .find_map(|line| match line.event {
            LogEvent::RunFinished(f) if &f.run_id == run => Some(f.outcome),
            _ => None,
        })
}

/// Waits (at most 10 s) for `run` on `tid` to end, woken by card updates.
async fn ended(host: &Host, tid: &ThreadId, run: &RunId) -> RunOutcome {
    let mut updates = host.subscribe_card_updates();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(o) = outcome(host, tid, run) {
                return o;
            }
            match updates.recv().await {
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => panic!("card updates closed"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("run {run} never ended on {tid}"))
}

/// Queues a follow-up behind the running turn.
async fn queue_follow_up(host: &Host, tid: &ThreadId, key: &str) {
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
        thread_id: tid.clone(),
        text: "and then this".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
    })
    .await
    .unwrap();
}

async fn start_child(host: &Host, caller: &Caller) -> ThreadId {
    let started = host
        .mcp()
        .thread_start(
            caller,
            goat2_host::api::ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "Help with it".into(),
                ..goat2_host::api::thread_start_input("")
            },
        )
        .await;
    ThreadId::new(
        unwrap_ok(started)["started"]["childThreadId"]
            .as_str()
            .unwrap(),
    )
}

async fn launch_here(host: &Host, coord: &Caller, key: &str) -> ThreadId {
    let launched = unwrap_ok(
        host.mcp()
            .thread_launch(
                coord,
                ThreadLaunchArgs {
                    capabilities: None,
                    title: format!("Local {key}"),
                    host: None,
                    project_id: None,
                    cwd: Some("/tmp".into()),
                    scratch: Some(true),
                    generate_title: None,
                    model_selection: None,
                    runtime_mode: None,
                    interaction_mode: None,
                    workspace_strategy: None,
                    message: Some("Work until stopped".into()),
                    notify_on_completion: Some(false),
                    linked: None,
                    report_delivery: None,
                    client_request_id: Some(key.into()),
                    bot_work_kind: None,
                    attachments: None,
                    parent_thread_id: None,
                    job_id: None,
                    job_key: None,
                    session_key: None,
                    job_title: None,
                    agent: None,
                },
            )
            .await,
    );
    ThreadId::new(launched["threadId"].as_str().unwrap().to_owned())
}

/// A plain interrupt leaves the wait-mode child running; stopCascade stops it with its parent.
#[tokio::test]
async fn a_local_stop_cascade_stops_the_thread_and_the_threads_it_started() {
    let a = make_peer("peer-a", &["peer-a"], manual_script()).await;
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "sc-local",
        "Coord",
        RuntimeMode::FullAccess,
    )
    .await;
    let launched = launch_here(&a.host, &coord, "sc-local-launch").await;
    let worker = wait_for_active_caller(&a.host, &a.fake, &launched).await;
    let child = start_child(&a.host, &worker).await;
    let child_run = wait_for_active_caller(&a.host, &a.fake, &child)
        .await
        .run_id;

    let refused = surface_error(
        a.host
            .mcp()
            .thread_interrupt(
                &coord,
                cascade(&launched, None, Some(worker.run_id.clone()), "sc-run"),
            )
            .await,
    );
    assert_eq!(refused.reason, "invalid_params", "{refused:?}");
    assert!(
        outcome(&a.host, &launched, &worker.run_id).is_none(),
        "nothing was stopped"
    );

    queue_follow_up(&a.host, &launched, "sc-local-after").await;
    let value = unwrap_ok(
        a.host
            .mcp()
            .thread_interrupt(&coord, cascade(&launched, None, None, "sc-local-1"))
            .await,
    );
    assert_eq!(value["stopCascade"], true, "{value}");
    assert_eq!(value["threadId"], launched.as_str());
    assert_eq!(value["runId"], worker.run_id.as_str());
    assert_eq!(value["status"], "interrupt_requested");
    assert_eq!(
        value["childrenStopped"],
        serde_json::json!([child.as_str()])
    );
    assert!(a.host.is_queue_held(&launched), "the queue stays held");
    assert_eq!(
        ended(&a.host, &launched, &worker.run_id).await,
        RunOutcome::Interrupted
    );
    assert_eq!(
        ended(&a.host, &child, &child_run).await,
        RunOutcome::Interrupted
    );
    a.host.shutdown().await;
}

/// With host: the owning machine cancels the launched thread and the threads it started there.
#[tokio::test]
async fn a_remote_stop_cascade_stops_the_thread_and_its_threads_on_the_owning_machine() {
    let (a, b, _dialer) = two_peers().await;
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "sc-remote",
        "Coord",
        RuntimeMode::FullAccess,
    )
    .await;
    let (tid, run) = remote_launch_running(&a, &b, &coord, "sc-remote-launch").await;
    let worker = wait_for_active_caller(&b.host, &b.fake, &tid).await;
    let child = start_child(&b.host, &worker).await;
    let child_run = wait_for_active_caller(&b.host, &b.fake, &child)
        .await
        .run_id;

    let refused = surface_error(
        a.host
            .mcp()
            .thread_interrupt(
                &coord,
                cascade(&tid, Some("peer-b"), Some(run.clone()), "sc-r-run"),
            )
            .await,
    );
    assert_eq!(refused.reason, "invalid_params", "{refused:?}");
    assert!(outcome(&b.host, &tid, &run).is_none(), "nothing was sent");

    queue_follow_up(&b.host, &tid, "sc-remote-after").await;
    let value = unwrap_ok(
        a.host
            .mcp()
            .thread_interrupt(&coord, cascade(&tid, Some("peer-b"), None, "sc-remote-1"))
            .await,
    );
    assert_eq!(value["stopCascade"], true, "{value}");
    assert_eq!(value["threadId"], tid.as_str());
    assert_eq!(value["runId"], run.as_str());
    assert_eq!(value["host"], "peer-b");
    assert_eq!(value["status"], "interrupt_requested");
    assert_eq!(
        value["childrenStopped"],
        serde_json::json!([child.as_str()])
    );
    assert!(b.host.is_queue_held(&tid), "the queue stays held there");
    assert_eq!(ended(&b.host, &tid, &run).await, RunOutcome::Interrupted);
    assert_eq!(
        ended(&b.host, &child, &child_run).await,
        RunOutcome::Interrupted
    );
    a.host.shutdown().await;
    b.host.shutdown().await;
}

/// A machine that stops threads but predates remote cancel answers the plain interrupt it gets.
struct NoCancelPeer(Arc<Mutex<Vec<String>>>);

#[async_trait]
impl PeerDialer for NoCancelPeer {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let ops = self.0.clone();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        MESH_CAP_REMOTE_DISPATCH.into(),
                        MESH_CAP_REMOTE_STOP.into(),
                        MESH_CAP_REMOTE_STOP_ANY.into(),
                    ],
                    host_version: "older".into(),
                },
                machine: serde_json::from_value(
                    serde_json::json!({"nodeId":"peer-b", "name":"peer-b"}),
                )
                .unwrap(),
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            while let Some(Ok(Message::Text(raw))) = ws.next().await {
                let frame: serde_json::Value = serde_json::from_str(&raw).unwrap();
                let Some(req_id) = frame["reqId"].as_str() else {
                    continue;
                };
                ops.lock()
                    .unwrap()
                    .push(frame["body"]["op"].as_str().unwrap_or_default().to_owned());
                let resp = goat2_host::mcp::remote_dispatch::PeerRpcResponse {
                    req_id: req_id.to_owned(),
                    ok: true,
                    value: Some(serde_json::json!({
                        "threadId": frame["body"]["threadId"],
                        "runId": "run-older",
                        "status": "interrupted",
                        "stopCascade": false,
                        "childrenStopped": [],
                    })),
                    error: None,
                };
                ws.send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                    .await
                    .unwrap();
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "peer-b".into(),
            peer_name: "peer-b".into(),
            expect_device: Some("peer-b".into()),
        })
    }
}

#[tokio::test]
async fn an_older_peer_gets_the_plain_interrupt_and_the_answer_says_so() {
    let ops = Arc::new(Mutex::new(Vec::new()));
    let a = make_peer("peer-a", &["peer-a", "peer-b"], manual_script()).await;
    a.host.set_peer_dialer(Arc::new(NoCancelPeer(ops.clone())));
    let (_, coord) = create_active_thread(
        &a.host,
        &a.fake,
        "sc-older",
        "Coord",
        RuntimeMode::FullAccess,
    )
    .await;
    let value = unwrap_ok(
        a.host
            .mcp()
            .thread_interrupt(
                &coord,
                cascade(
                    &ThreadId::new("thr_on_b"),
                    Some("peer-b"),
                    None,
                    "sc-older-1",
                ),
            )
            .await,
    );
    assert_eq!(value["stopCascade"], false, "{value}");
    assert_eq!(value["status"], "interrupted");
    assert_eq!(*ops.lock().unwrap(), vec!["interrupt_thread".to_owned()]);
    a.host.shutdown().await;
}
