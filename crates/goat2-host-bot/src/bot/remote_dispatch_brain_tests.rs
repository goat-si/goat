//! GOAT2_POOL=1 blocker 1 (C4): `remote_dispatch` carries the Pool brain fence of the main bot
//! and the receiving machine checks it again before anything runs. Two hosts share one real
//! control record (as two machines of one Pool); the receiver answers over a real `/mesh/rpc`
//! WebSocket through [handle_peer_rpc].
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{BotRole, HostFrame, MachineRef, MeshHello, RunId, ThreadId, ThreadKind};
use goat2_host_peer::peer::{
    MESH_CAP_REMOTE_DISPATCH, MESH_CAP_REMOTE_DISPATCH_INTERACTION,
    MESH_CAP_REMOTE_DISPATCH_LINEAGE, Peer,
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::api::{Caller, McpHost, ReportDeliveryMode, SurfaceResult, ThreadWaitArgs};
use crate::bot::HostBots as _;
use crate::bot::pool::PoolRole;
use crate::bot::pool::{self, LocalMain};
use crate::bot::pool_brain::{
    BrainCtx, BrainPermit, HeldBrain, NodeBrain, held, keep_once, set_held, set_permit,
};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use goat2_host_core::mcp::remote_dispatch::brain_test_support::*;
use goat2_host_core::mcp::remote_dispatch::*;

const SENDER: &str = "m-solo";
const RECEIVER: &str = "m-b";

async fn open_host(dir: &Path, machine: &str) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), dir.display().to_string());
    opts.bot_runtime = Some(crate::BotService::FACTORY);
    let host = Host::open(
        opts,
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

/// The receiving machine as the sender dials it: a `/mesh/rpc` socket whose hello advertises
/// `caps`, each request answered by [handle_peer_rpc] on `receiver` for the Pen-proved sender.
struct Loop {
    receiver: Host,
    caps: Vec<String>,
    /// Every request frame that reached the receiver, as sent on the wire.
    seen: Arc<Mutex<Vec<Value>>>,
}

#[async_trait]
impl PeerDialer for Loop {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(1 << 16);
        let (receiver, caps, seen) = (self.receiver.clone(), self.caps.clone(), self.seen.clone());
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
                    node_id: RECEIVER.into(),
                    name: RECEIVER.into(),
                },
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            while let Some(Ok(Message::Text(text))) = ws.next().await {
                let raw: Value = serde_json::from_str(&text).unwrap();
                seen.lock().unwrap().push(raw);
                let req: PeerRpcRequest = serde_json::from_str(&text).unwrap();
                let peer = Peer {
                    node_id: SENDER.into(),
                    name: SENDER.into(),
                };
                let resp = handle_peer_rpc(&receiver, &peer, req).await;
                let _ = ws
                    .send(Message::Text(serde_json::to_string(&resp).unwrap().into()))
                    .await;
            }
        });
        Ok(OpenedPeerStream {
            stream: goat2_host_core::ws::peer::peer_io(Vec::new(), client),
            peer_node_id: RECEIVER.into(),
            peer_name: RECEIVER.into(),
            expect_device: Some(RECEIVER.into()),
        })
    }
}

/// The receiver knows the sender as a bound peer (as Pen binds a linked machine).
struct Bound;

struct ClosePeer {
    seen: Arc<Mutex<Vec<PeerRpcBody>>>,
    closed: Arc<std::sync::atomic::AtomicBool>,
    answer_on_close: bool,
}

#[async_trait]
impl PeerDialer for ClosePeer {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        use tokio::io::AsyncWriteExt;
        let (client, server) = tokio::io::duplex(1 << 16);
        let (seen, closed, answer_on_close) =
            (self.seen.clone(), self.closed.clone(), self.answer_on_close);
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities: vec![
                        MESH_CAP_REMOTE_DISPATCH.to_owned(),
                        goat2_host_peer::peer::MESH_CAP_REMOTE_WAIT_REPLY.to_owned(),
                    ],
                    host_version: "test".into(),
                },
                machine: MachineRef {
                    node_id: RECEIVER.into(),
                    name: RECEIVER.into(),
                },
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            let mut request_id = None;
            while let Some(frame) = ws.next().await {
                match frame {
                    Ok(Message::Text(text)) => {
                        let request: PeerRpcRequest = serde_json::from_str(&text).unwrap();
                        request_id = Some(request.req_id);
                        seen.lock().unwrap().push(request.body);
                    }
                    Ok(Message::Close(_)) => {
                        closed.store(true, std::sync::atomic::Ordering::SeqCst);
                        if answer_on_close {
                            // Simulate an answer already in flight when the close was sent.
                            let answer = PeerRpcResponse::ok(
                                request_id.take().unwrap(),
                                json!({"threadId":"remote-thread", "outcome":"replied", "runId":"remote-run", "nextAfterSeq":1}),
                            );
                            let bytes = serde_json::to_vec(&answer).unwrap();
                            let mut frame = vec![0x81];
                            if bytes.len() < 126 {
                                frame.push(bytes.len() as u8);
                            } else {
                                frame.push(126);
                                frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
                            }
                            frame.extend_from_slice(&bytes);
                            frame.extend_from_slice(&[0x88, 0]);
                            let _ = ws.get_mut().write_all(&frame).await;
                        } else {
                            let _ = ws.flush().await;
                        }
                        break;
                    }
                    _ => break,
                }
            }
        });
        Ok(OpenedPeerStream {
            stream: goat2_host_core::ws::peer::peer_io(Vec::new(), client),
            peer_node_id: RECEIVER.into(),
            peer_name: RECEIVER.into(),
            expect_device: Some(RECEIVER.into()),
        })
    }
}

async fn promoted_remote_close_case(covered: bool, answer_on_close: bool) {
    let pair = pair(true).await;
    let target = ThreadId::new("remote-thread");
    if covered {
        let dispatched = DispatchedThread {
            correlation_id: "covered".into(),
            origin_thread_id: pair.bot.thread_id.clone(),
            remote_peer_node_id: RECEIVER.into(),
            remote_peer_name: RECEIVER.into(),
            remote_thread_id: Some(target.clone()),
            remote_device_id: None,
            work_kind: RemoteWorkKind::Task,
            notify_on_completion: true,
            report_delivery: ReportDeliveryMode::Wake,
            created_at: crate::util::now_rfc3339(),
        };
        insert_dispatched(
            pair.sender.remote_dispatch_service(),
            "covered".into(),
            dispatched,
        );
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    pair.sender.set_peer_dialer(Arc::new(ClosePeer {
        seen: seen.clone(),
        closed: closed.clone(),
        answer_on_close,
    }));
    let args = ThreadWaitArgs {
        thread_id: target.clone(),
        timeout_ms: Some(10_000),
        host: Some(RECEIVER.into()),
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: Some(0),
        input_id: None,
        return_reply: Some(true),
    };
    let (mut live, _) = pair.sender.test_watch(&pair.bot.thread_id);
    let host = pair.sender.clone();
    let caller = pair.bot.clone();
    let requested_peer = if covered { "renamed-peer" } else { RECEIVER };
    let task = tokio::spawn(async move {
        if answer_on_close {
            let expired = goat2_host_ports::brain_deadline::BrainDeadline {
                until: Instant::now() - Duration::from_secs(1),
                until_wall_ms: 0,
            };
            goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
                .scope(
                    expired,
                    thread_wait_remote(&host, &caller, requested_peer, args),
                )
                .await
        } else {
            thread_wait_remote(&host, &caller, requested_peer, args).await
        }
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !seen
            .lock()
            .unwrap()
            .iter()
            .any(|body| matches!(body, PeerRpcBody::WaitThread { .. }))
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("peer received wait");
    assert_eq!(
        pair.sender.test_promote_inflight_waits(
            &pair.bot.thread_id,
            &pair.bot.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        1
    );
    let SurfaceResult::Ok { value, .. } = tokio::time::timeout(Duration::from_secs(2), task)
        .await
        .expect("bounded close")
        .unwrap()
    else {
        panic!("remote wait failed")
    };
    assert_eq!(value["released"], "promoted_to_background");
    assert_eq!(value["wakesOnCompletion"], covered);
    assert!(closed.load(std::sync::atomic::Ordering::SeqCst));
    if answer_on_close {
        let wake = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                    && let goat2_contracts::LogEvent::InputAccepted(input) = &line.event
                    && matches!(input.from, goat2_contracts::InputSource::System)
                    && input.text.contains("remote-run")
                {
                    break;
                }
            }
        })
        .await;
        assert!(wake.is_ok(), "close-window answer woke caller");
        crate::core::commands::ask(&pair.sender, &pair.bot.thread_id, |tx| {
            crate::core::actor::Msg::CancelWatchWakes(Vec::new(), tx)
        })
        .await
        .unwrap();
        let count = pair.sender.store().read_after(&pair.bot.thread_id, 0).unwrap().iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(input) if matches!(input.from, goat2_contracts::InputSource::System) && input.text.contains("remote-run"))).count();
        assert_eq!(count, 1);
    }
    {
        let calls = seen.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert!(matches!(calls[0], PeerRpcBody::WaitThread { .. }));
    }
    pair.shutdown().await;
}

#[async_trait]
impl PeerDialer for Bound {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        Err(RemoteDialError::UnknownPeer("unused".into()))
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        node_id == SENDER
    }
}

struct Pair {
    sender: Host,
    receiver: Host,
    cp: Arc<crate::control_plane::ControlPlaneHandle>,
    /// A run of the sender's main bot (its session thread).
    bot: Caller,
    seen: Arc<Mutex<Vec<Value>>>,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

impl Pair {
    fn wall_now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    }

    async fn renew(&self) {
        let node = self.cp.node().unwrap();
        let me = BrainCtx {
            machine: SENDER.into(),
            node: node.id(),
            role: PoolRole::Desktop,
        };
        keep_once(
            &self.sender,
            &NodeBrain(node),
            &me,
            Self::wall_now(),
            &Instant::now,
        )
        .await
        .unwrap();
    }

    fn receiver_cards(&self) -> usize {
        self.receiver.store().cards().len()
    }

    async fn shutdown(self) {
        self.sender.shutdown().await;
        self.receiver.shutdown().await;
        self.cp.shutdown().await;
    }
}

/// Both machines with the Pool on, in one record; the sender's main bot holds the brain.
async fn pair(fence_cap: bool) -> Pair {
    let (dir_a, dir_b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let sender = open_host(dir_a.path(), SENDER).await;
    let receiver = open_host(dir_b.path(), RECEIVER).await;
    let cp = crate::control_plane::ControlPlaneHandle::start(
        crate::control_plane::ControlPlaneConfig::standalone(
            dir_a.path().to_path_buf(),
            SENDER.into(),
        ),
    )
    .await
    .unwrap();
    assert!(sender.control_plane_slot().set(cp.clone()).is_ok());
    assert!(receiver.control_plane_slot().set(cp.clone()).is_ok());
    for h in [&sender, &receiver] {
        h.bot_services()
            .pool_on
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
    let node = cp.node().unwrap();
    let join = pool::JoinCtx {
        machine: SENDER.into(),
        node: node.id(),
        label: "solo".into(),
        pooled: false,
    };
    let start = Instant::now();
    while !pool::reconcile(&sender, &pool::NodeRecord(node.clone()), &join)
        .await
        .is_ok_and(|r| r.local_main == LocalMain::Kept)
    {
        assert!(start.elapsed() < Duration::from_secs(20), "join");
        // discipline-allow: test-fixed-sleep poll interval of a bounded wait loop (moved verbatim from goat2-host-core)
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut caps = vec![
        MESH_CAP_REMOTE_DISPATCH.to_owned(),
        MESH_CAP_REMOTE_DISPATCH_INTERACTION.to_owned(),
        MESH_CAP_REMOTE_DISPATCH_LINEAGE.to_owned(),
        goat2_host_peer::peer::MESH_CAP_REMOTE_DISPATCH_SESSION_CAPS.to_owned(),
        goat2_host_peer::peer::MESH_CAP_REMOTE_RESEND.to_owned(),
    ];
    if fence_cap {
        caps.push(goat2_host_peer::peer::MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE.to_owned());
    }
    let seen = Arc::new(Mutex::new(Vec::new()));
    sender.set_peer_dialer(Arc::new(Loop {
        receiver: receiver.clone(),
        caps,
        seen: seen.clone(),
    }));
    receiver.set_peer_dialer(Arc::new(Bound));
    let main = sender
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap();
    let bot = active(&sender, &main.session_thread_id, ThreadKind::Bot);
    let pair = Pair {
        sender,
        receiver,
        cp,
        bot,
        seen,
        _dirs: (dir_a, dir_b),
    };
    pair.renew().await;
    assert!(held(&pair.sender).is_some(), "the sender holds the brain");
    pair
}

/// Makes `thread` an MCP caller with an active run.
fn active(host: &Host, thread: &ThreadId, kind: ThreadKind) -> Caller {
    let run = RunId::new(format!("run-{thread}"));
    host.test_set_runtime(thread.clone(), |rt| {
        rt.active_run = Some(run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
        rt.kind = Some(kind.clone());
    });
    Caller {
        thread_id: thread.clone(),
        run_id: run,
        process_generation: 1,
        kind,
    }
}

fn launch(title: &str) -> crate::api::ThreadLaunchArgs {
    crate::api::ThreadLaunchArgs {
        capabilities: None,
        title: title.into(),
        host: Some(RECEIVER.into()),
        project_id: None,
        cwd: None,
        scratch: Some(true),
        generate_title: None,
        model_selection: None,
        runtime_mode: None,
        workspace_strategy: None,
        message: Some("work".into()),
        notify_on_completion: Some(false),
        report_delivery: None,
        client_request_id: None,
        bot_work_kind: None,
        interaction_mode: None,
        attachments: None,
    }
}

fn reason(result: &SurfaceResult) -> Option<&str> {
    match result {
        SurfaceResult::Error { error } => Some(error.reason.as_str()),
        _ => None,
    }
}

/// A person's thread on the sender (not gated).
fn person(host: &Host, dir_hint: &str) -> Caller {
    let card = crate::core::commands::create_thread(
        host,
        Some(ThreadId::new("thr_person")),
        crate::core::commands::NewThread {
            kind: ThreadKind::User,
            title: "person".into(),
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
                goat2_contracts::RuntimeMode::FullAccess,
                dir_hint.into(),
            ),
            project_id: None,
        },
    )
    .unwrap();
    active(host, &card.id, ThreadKind::User)
}

mod remote_fencing;
