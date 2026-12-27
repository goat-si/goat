//! GOAT2_POOL=1 blocker 1 (C4): `remote_dispatch` carries the Pool brain fence of the main bot
//! and the receiving machine checks it again before anything runs. Two hosts share one real
//! control record (as two machines of one Pool); the receiver answers over a real `/mesh/rpc`
//! WebSocket through [handle_peer_rpc].
use crate::HostMcp as _;
use goat2_host_bot::bot::HostBots as _;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{BotRole, HostFrame, MachineRef, MeshHello, RunId, ThreadId, ThreadKind};
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::api::Caller;
use crate::api::McpHost;
use crate::api::ReportDeliveryMode;
use crate::api::SurfaceResult;
use crate::api::ThreadWaitArgs;
use crate::core::Host;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::ws::peer::MESH_CAP_REMOTE_DISPATCH;
use crate::ws::peer::MESH_CAP_REMOTE_DISPATCH_INTERACTION;
use crate::ws::peer::MESH_CAP_REMOTE_DISPATCH_LINEAGE;
use crate::ws::peer::Peer;
use async_trait::async_trait;
use goat2_host_bot::bot::pool::PoolRole;
use goat2_host_bot::bot::pool::{self, LocalMain};
use goat2_host_bot::bot::pool_brain::{
    BrainCtx, BrainPermit, HeldBrain, NodeBrain, held, keep_once, set_held, set_permit,
};
use serde_json::json;
use std::path::Path;

const SENDER: &str = "m-solo";
const RECEIVER: &str = "m-b";

async fn open_host(dir: &Path, machine: &str) -> Host {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let host = Host::open(
        {
            let mut opts =
                HostOptions::new(dir.to_path_buf(), 1, "t".into(), dir.display().to_string());
            opts.bot_runtime = Some(goat2_host_bot::BotService::FACTORY);
            opts
        },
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
    // Host start with the Pool switch off (GOAT2_POOL=0): these tests turn it on themselves.
    host.bot_services().pool_switch.set(false).unwrap();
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
            stream: crate::ws::peer::peer_io(Vec::new(), client),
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
            stream: crate::ws::peer::peer_io(Vec::new(), client),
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
        pair.sender
            .mesh_state()
            .remote_dispatch()
            .state
            .lock()
            .unwrap()
            .persisted
            .dispatched
            .insert("covered".into(), dispatched);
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
    let (mut live, _) = pair.sender.watch(&pair.bot.thread_id);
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
        pair.sender.promote_inflight_waits(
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

#[tokio::test]
async fn remote_promoted_close_preserves_inflight_answer() {
    promoted_remote_close_case(false, true).await;
}

#[tokio::test]
async fn remote_promoted_uncovered_closes_without_wake_promise() {
    promoted_remote_close_case(false, false).await;
}

#[tokio::test]
async fn remote_promoted_covered_closes_with_wake_promise() {
    promoted_remote_close_case(true, false).await;
}

#[tokio::test]
async fn promoted_local_launch_reply_uses_existing_watcher_once() {
    use crate::core::commands::{NewThread, create_thread};
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path(), SENDER).await;
    let parent = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap()
        .session_thread_id;
    let caller = active(&host, &parent, ThreadKind::Bot);
    let engine = host.store().card(&parent).unwrap().engine;
    let target = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "local launch".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine,
            bot_work_kind: None,
        },
    )
    .unwrap()
    .id;
    let run = RunId::new("local-launch-run");
    host.append(
        &target,
        vec![goat2_contracts::LogEvent::RunStarted(
            goat2_contracts::RunStarted {
                run_id: run.clone(),
                input_ids: Vec::new(),
                generation: 1,
                engine_ref: None,
            },
        )],
    )
    .unwrap();
    host.runtime_update(&target, |rt| rt.busy = true);
    {
        let mut state = host.mesh_state().remote_dispatch().state.lock().unwrap();
        state.persisted.local_launches.insert(
            target.to_string(),
            LocalLaunchBinding {
                thread_id: target.clone(),
                launcher_thread_id: parent.clone(),
                correlation_id: "test-correlation".into(),
                notify_on_completion: true,
                report_delivery: ReportDeliveryMode::Wake,
                next_report_seq: 0,
                report_receipts: Default::default(),
                created_at: crate::util::now_rfc3339(),
                completion_seq: None,
            },
        );
    }
    spawn_local_completion_watcher(
        host.clone(),
        target.clone(),
        parent.clone(),
        "test-correlation".into(),
        true,
        None,
    );
    let (mut live, _) = host.watch(&parent);
    let args = ThreadWaitArgs {
        thread_id: target.clone(),
        timeout_ms: Some(10_000),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: Some(0),
        input_id: None,
        return_reply: Some(true),
    };
    let mut wait = Box::pin(host.mcp().thread_wait(&caller, args));
    assert!(futures_util::poll!(&mut wait).is_pending());
    let args = ThreadWaitArgs {
        thread_id: target.clone(),
        timeout_ms: Some(10_000),
        host: None,
        run_id: None,
        until_delegated_work_settled: None,
        after_seq: None,
        input_id: None,
        return_reply: None,
    };
    let mut outcome_wait = Box::pin(host.mcp().thread_wait(&caller, args));
    assert!(futures_util::poll!(&mut outcome_wait).is_pending());
    assert_eq!(
        host.promote_inflight_waits(
            &parent,
            &caller.run_id,
            goat2_contracts::InputId::new("followup")
        ),
        2
    );
    let SurfaceResult::Ok { value, .. } = wait.await else {
        panic!("wait failed")
    };
    assert_eq!(value["wakesOnCompletion"], true);
    host.append(
        &target,
        vec![goat2_contracts::LogEvent::RunFinished(
            goat2_contracts::RunFinished {
                run_id: run,
                outcome: goat2_contracts::RunOutcome::Completed,
                reason: None,
                stopped_by: None,
                token_usage: None,
                model_unavailable: None,
            },
        )],
    )
    .unwrap();
    let next = async {
        loop {
            if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                && let goat2_contracts::LogEvent::InputAccepted(input) = &line.event
                && input.text.contains(target.as_str())
            {
                break;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(2), next)
        .await
        .expect("completion wake");
    let SurfaceResult::Ok { value, .. } = outcome_wait.await else {
        panic!("outcome wait failed")
    };
    assert_eq!(value["wakesOnCompletion"], true);
    let duplicate = tokio::time::timeout(Duration::from_millis(400), async {
        loop {
            if let Ok(crate::api::ThreadLive::Line(line)) = live.recv().await
                && let goat2_contracts::LogEvent::InputAccepted(input) = &line.event
                && input.text.contains(target.as_str())
            {
                break;
            }
        }
    })
    .await;
    assert!(duplicate.is_err(), "local launch woke the caller twice");
    host.shutdown().await;
}

#[tokio::test]
async fn thread_wait_remote_promotes_without_stopping_remote_thread() {
    promoted_remote_close_case(false, false).await;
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
    assert!(sender.mesh_state().control_plane().set(cp.clone()).is_ok());
    assert!(
        receiver
            .mesh_state()
            .control_plane()
            .set(cp.clone())
            .is_ok()
    );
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
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core mcp/remote_dispatch_brain_tests.rs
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
    host.runtime_table().lock().unwrap().insert(
        thread.clone(),
        crate::core::Runtime {
            active_run: Some(run.clone()),
            session_alive: true,
            process_generation: 1,
            kind: Some(kind.clone()),
            ..crate::core::Runtime::default()
        },
    );
    Caller {
        thread_id: thread.clone(),
        run_id: run,
        process_generation: 1,
        kind,
    }
}

fn launch(title: &str) -> crate::api::ThreadLaunchArgs {
    crate::api::ThreadLaunchArgs {
        parent_thread_id: None,
        job_id: None,
        job_key: None,
        session_key: None,
        job_title: None,
        agent: None,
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
        linked: None,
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

/// Sender and receiver: a valid fence goes out with the launch and the receiver runs it; a stale
/// fence (a sender that still believes its permit, as a delayed dispatch would) is refused by
/// the receiver's own quorum check before any thread exists; a fresh check after the keeper
/// renews runs again; a person's thread carries no fence and is unchanged.
#[tokio::test]
async fn a_pooled_main_bots_dispatch_carries_its_fence_and_the_receiver_checks_it_before_running() {
    let p = pair(true).await;
    let fence = held(&p.sender).unwrap();

    let before = p.receiver_cards();
    let ok = p.sender.mcp().thread_launch(&p.bot, launch("valid")).await;
    assert!(matches!(ok, SurfaceResult::Ok { .. }), "{ok:?}");
    assert_eq!(
        p.receiver_cards(),
        before + 1,
        "the launch ran on the receiver"
    );
    let wire = p.seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(wire["body"]["op"], "launch_thread");
    assert_eq!(wire["brainFence"]["machine"], SENDER);
    assert_eq!(wire["brainFence"]["fence"], fence.fence);
    assert!(
        wire["brainFence"]["botId"]
            .as_str()
            .is_some_and(|b| !b.is_empty())
    );

    // Stale: the sender's own gate reuses a permit it believes good, under a fence the record
    // no longer has. The receiver refuses before anything runs.
    let stale = fence.fence + 1_000;
    set_held(
        &p.sender,
        Some(HeldBrain {
            fence: stale,
            ..fence.clone()
        }),
    );
    set_permit(
        &p.sender,
        &p.bot.thread_id,
        Some(Some(BrainPermit {
            until: Instant::now() + Duration::from_secs(60),
            until_wall_ms: Pair::wall_now() + 60_000,
            fence: stale,
        })),
    );
    let before = p.receiver_cards();
    let refused = p.sender.mcp().thread_launch(&p.bot, launch("stale")).await;
    assert_eq!(reason(&refused), Some("brain_fenced"), "{refused:?}");
    assert_eq!(p.receiver_cards(), before, "nothing ran on the receiver");
    let wire = p.seen.lock().unwrap().last().cloned().unwrap();
    assert_eq!(
        wire["brainFence"]["fence"], stale,
        "the receiver saw it and refused it"
    );

    // The keeper renews: a fresh quorum check, the launch runs again.
    p.renew().await;
    let again = p
        .sender
        .mcp()
        .thread_launch(&p.bot, launch("renewed"))
        .await;
    assert!(matches!(again, SurfaceResult::Ok { .. }), "{again:?}");

    // A person's thread is not gated: no fence on the wire, the launch runs.
    let person = person(&p.sender, p._dirs.0.path().to_str().unwrap());
    let before = p.receiver_cards();
    let plain = p
        .sender
        .mcp()
        .thread_launch(&person, launch("person"))
        .await;
    assert!(matches!(plain, SurfaceResult::Ok { .. }), "{plain:?}");
    assert_eq!(p.receiver_cards(), before + 1);
    let wire = p.seen.lock().unwrap().last().cloned().unwrap();
    assert!(wire.get("brainFence").is_none(), "{wire}");
    p.shutdown().await;
}

/// The receiver alone: a fence of another machine than the Pen-proved sender, a fence it cannot
/// check (the Pool off here) and a stale fence are refused before anything runs; a request
/// without a fence runs as before.
#[tokio::test]
async fn the_receiver_refuses_a_fence_it_cannot_confirm_before_anything_runs() {
    let p = pair(true).await;
    let fence = held(&p.sender).unwrap();
    let request = |n: &str, brain: Option<PeerBrainFence>| PeerRpcRequest {
        req_id: format!("rpc-{n}"),
        body: PeerRpcBody::LaunchThread {
            exchange: None,
            caller_thread_id: p.bot.thread_id.clone(),
            caller_runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
            correlation_id: format!("corr-{n}"),
            work_kind: RemoteWorkKind::Launch,
            title: format!("direct {n}"),
            project_id: None,
            cwd: None,
            scratch: Some(true),
            model_selection: Some(goat2_contracts::ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            fallback_model_selection: None,
            account_selector: None,
            runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
            interaction_mode: None,
            workspace_strategy: None,
            message: None,
            notify_on_completion: false,
            report_delivery: ReportDeliveryMode::None,
            client_request_id: None,
            caller_thread_title: None,
            launched_by: None,
            bot_work_kind: None,
            personal_origin: false,
            inside_origin: false,
            grant: None,
            attachments: Vec::new(),
        },
        brain_fence: brain,
    };
    let claim = |machine: &str, fence: u64| {
        Some(PeerBrainFence {
            bot_id: "goat".into(),
            machine: machine.into(),
            fence,
        })
    };
    let from_sender = Peer {
        node_id: SENDER.into(),
        name: SENDER.into(),
    };
    let error_reason = |r: &PeerRpcResponse| r.error.as_ref().map(|e| e.reason.clone());
    let before = p.receiver_cards();

    let mismatch = handle_peer_rpc(
        &p.receiver,
        &from_sender,
        request("x", claim("m-other", fence.fence)),
    )
    .await;
    assert_eq!(
        error_reason(&mismatch).as_deref(),
        Some("brain_fence_mismatch")
    );
    let stale = handle_peer_rpc(
        &p.receiver,
        &from_sender,
        request("s", claim(SENDER, fence.fence + 7)),
    )
    .await;
    assert_eq!(error_reason(&stale).as_deref(), Some("brain_fenced"));
    assert!(!stale.error.as_ref().unwrap().retryable);
    p.receiver
        .bot_services()
        .pool_on
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let off = handle_peer_rpc(
        &p.receiver,
        &from_sender,
        request("o", claim(SENDER, fence.fence)),
    )
    .await;
    assert_eq!(error_reason(&off).as_deref(), Some("brain_unverified"));
    assert_eq!(p.receiver_cards(), before, "no refused request ran");

    p.receiver
        .bot_services()
        .pool_on
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let live = handle_peer_rpc(
        &p.receiver,
        &from_sender,
        request("l", claim(SENDER, fence.fence)),
    )
    .await;
    assert!(live.ok, "{live:?}");
    let plain = handle_peer_rpc(&p.receiver, &from_sender, request("p", None)).await;
    assert!(plain.ok, "{plain:?}");
    assert_eq!(p.receiver_cards(), before + 2);
    p.shutdown().await;
}

/// Fail closed on the sender: a peer that does not advertise remote_dispatch.brain_fence/1 gets
/// nothing from the Pool's main bot (a person's thread still dispatches there); a main bot that no
/// longer holds the brain sends nothing; an agent write on a stream nobody stamped is refused
/// unsent.
#[tokio::test]
async fn the_pooled_main_bot_sends_nothing_it_cannot_fence() {
    let p = pair(false).await;
    let refused = p
        .sender
        .mcp()
        .thread_launch(&p.bot, launch("old peer"))
        .await;
    assert_eq!(
        reason(&refused),
        Some("brain_fence_unsupported"),
        "{refused:?}"
    );
    assert!(
        p.seen.lock().unwrap().is_empty(),
        "nothing reached the old peer"
    );
    let person = person(&p.sender, p._dirs.0.path().to_str().unwrap());
    let plain = p
        .sender
        .mcp()
        .thread_launch(&person, launch("person"))
        .await;
    assert!(matches!(plain, SurfaceResult::Ok { .. }), "{plain:?}");
    assert_eq!(p.seen.lock().unwrap().len(), 1);

    // No brain held (another machine took it, or none was granted): refused before dialing.
    set_held(&p.sender, None);
    set_permit(&p.sender, &p.bot.thread_id, None);
    let fenced = p
        .sender
        .mcp()
        .thread_launch(&p.bot, launch("not holder"))
        .await;
    assert_eq!(reason(&fenced), Some("brain_fenced"), "{fenced:?}");
    assert_eq!(p.seen.lock().unwrap().len(), 1);

    // A dispatch path that skipped the stamp: refused before the frame is written.
    let mut client = open_and_handshake_peer_rpc(p.sender.mesh_state().remote_dispatch(), RECEIVER)
        .await
        .unwrap();
    let deadline = client.deadline;
    let body = PeerRpcBody::StopThread {
        caller_thread_id: p.bot.thread_id.clone(),
        thread_id: ThreadId::new("thr_any"),
        caller_runtime_mode: None,
    };
    let unstamped = rpc_round_trip(&mut client, body, deadline).await;
    let Err(error) = unstamped else {
        panic!("an unstamped agent write must not be sent: {unstamped:?}");
    };
    assert_eq!(reason(&error), Some("unfenced_dispatch"));
    assert_eq!(p.seen.lock().unwrap().len(), 1, "the frame never left");
    p.shutdown().await;
}

/// Fresh review P1: the receiver runs a fenced request inside the deadline of its own
/// confirmation, across waits and the task a keyed launch spawns: a launch that reaches its
/// effect after that deadline (this machine stalled or slept after confirming) creates nothing,
/// keyed or not; within it, the same launch runs.
#[tokio::test]
async fn a_receiver_write_after_its_confirmation_ran_out_creates_nothing() {
    use goat2_host_ports::brain_deadline::{BrainDeadline, CALL_BRAIN_DEADLINE, wall_now_ms};
    let p = pair(true).await;
    let launch = |n: &str, key: Option<&str>| PeerRpcBody::LaunchThread {
        exchange: None,
        caller_thread_id: p.bot.thread_id.clone(),
        caller_runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
        correlation_id: format!("corr-late-{n}"),
        work_kind: RemoteWorkKind::Launch,
        title: format!("late {n}"),
        project_id: None,
        cwd: None,
        scratch: Some(true),
        model_selection: Some(goat2_contracts::ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        fallback_model_selection: None,
        account_selector: None,
        runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
        interaction_mode: None,
        workspace_strategy: None,
        message: None,
        notify_on_completion: false,
        report_delivery: ReportDeliveryMode::None,
        client_request_id: key.map(str::to_owned),
        caller_thread_title: None,
        launched_by: None,
        bot_work_kind: None,
        personal_origin: false,
        inside_origin: false,
        grant: None,
        attachments: Vec::new(),
    };
    let from_sender = Peer {
        node_id: SENDER.into(),
        name: SENDER.into(),
    };
    let passed = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: wall_now_ms() - 1,
    };
    let before = p.receiver_cards();
    for (n, key) in [("plain", None), ("keyed", Some("late-key"))] {
        let reply = CALL_BRAIN_DEADLINE
            .scope(
                passed,
                handle_peer_rpc_body(
                    &p.receiver,
                    &from_sender,
                    format!("rpc-{n}"),
                    launch(n, key),
                    None,
                ),
            )
            .await;
        assert_eq!(
            reply.error.as_ref().map(|e| e.reason.as_str()),
            Some("brain_fenced"),
            "{n}: {reply:?}"
        );
    }
    assert_eq!(p.receiver_cards(), before, "no thread was created");
    let open = BrainDeadline {
        until: Instant::now() + Duration::from_secs(60),
        until_wall_ms: wall_now_ms() + 60_000,
    };
    let reply = CALL_BRAIN_DEADLINE
        .scope(
            open,
            handle_peer_rpc_body(
                &p.receiver,
                &from_sender,
                "rpc-open".into(),
                launch("open", Some("open-key")),
                None,
            ),
        )
        .await;
    assert!(reply.ok, "{reply:?}");
    assert_eq!(p.receiver_cards(), before + 1);
    p.shutdown().await;
}

/// Desk A train 41b: a remote thread.resend of the Pool's main bot (it resends or drops the held
/// input of a thread on the peer) carries the bot's brain fence, and a peer that cannot check
/// fences gets nothing.
#[tokio::test]
async fn a_pooled_main_bots_remote_resend_carries_its_fence() {
    let args = |key: &str| crate::api::ThreadResendArgs {
        thread_id: ThreadId::new("thr_on_receiver"),
        host: Some(RECEIVER.into()),
        choice: goat2_host_api::ResendChoice::Resend,
        client_request_id: key.into(),
    };
    let p = pair(true).await;
    let fence = held(&p.sender).unwrap();
    // The receiver confirms the fence, then answers for the thread (unknown there): only the
    // frame on the wire matters here.
    let _ = thread_resend_remote(&p.sender, &p.bot, RECEIVER, args("resend-1")).await;
    let wire = p
        .seen
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("the resend was sent");
    assert_eq!(wire["body"]["op"], "resend_thread");
    assert_eq!(wire["brainFence"]["machine"], SENDER);
    assert_eq!(wire["brainFence"]["fence"], fence.fence);
    p.shutdown().await;

    let q = pair(false).await;
    let refused = thread_resend_remote(&q.sender, &q.bot, RECEIVER, args("resend-2")).await;
    assert_eq!(
        reason(&refused),
        Some("brain_fence_unsupported"),
        "{refused:?}"
    );
    assert!(
        q.seen.lock().unwrap().is_empty(),
        "nothing reached the peer"
    );
    q.shutdown().await;
}

#[path = "brain_6312_tests.rs"]
mod issue_6312;
