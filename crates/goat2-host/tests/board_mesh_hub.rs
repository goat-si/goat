//! Thread boards across machines over Pen 2 (Board W2 C05): `board/1` negotiation, remote board calls
//! and durable push wakes (a lost answer, restarts of either machine, revocation, expiry, an older
//! Hub's generation) between two real hosts whose peer routers talk over loopback, plus an online
//! Fleet Hub move of a bot's busy board (unix: the Hub fixture uses private Unix sockets).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

#[cfg(unix)]
#[path = "board_mesh_hub/hub.rs"]
mod hub;

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_contracts::{
    BoardEventId, BoardEventKind, BoardId, BoardMemberId, BoardMembersInput, BoardPostInput,
    BoardSummary, BoardTrustPartition, BoardWaitInput, BoardWaitResult, BoardWaiterView,
    ClientFrame, LogEvent, MachineRef, ModelSelection, RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host::api::{
    Caller, McpHost, ReportDeliveryMode, SurfaceResult, ThreadLaunchArgs, WsHost as _,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{
    DispatchedThread, OpenedPeerStream, PeerDialer, PeerRpcBody, PeerRpcResponse, RemoteDialError,
    RemoteWorkKind, open_and_handshake_peer_rpc, rpc_round_trip,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use goat2_host_peer::board_wake::{BoardWakeOutbox, DeadReason};
use goat2_host_peer::peer::MESH_CAP_BOARD;
use goat2_host_peer::rpc::{
    BoardPeerAnswer, BoardPeerCall, BoardPushWake, BoardWakeAuthority, BoardWakeCause,
};
use goat2_host_ports::board::{
    BoardCaller, BoardEffectiveWakePolicy, BoardService as _, BoardStore as _,
};
use tokio::sync::mpsc;

const PERSONAL: BoardTrustPartition = BoardTrustPartition::Personal;

struct Node {
    host: Host,
    fake: FakeEngine,
    access: Arc<PeerAccess>,
    streams: mpsc::Sender<(PeerIo, Peer)>,
    server: tokio::task::JoinHandle<()>,
}

impl Node {
    async fn open(node_id: &str, members: &[&str], script: FakeScript, dir: &Path) -> Self {
        let mut opts = HostOptions::new(dir.to_path_buf(), 1, "ui-token".into(), "/tmp".into())
            .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch))
            .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch))
            .with_worktree_runtime(Arc::new(
                goat2_host_worktree_runtime::WorktreeRuntimeDispatch,
            ));
        opts.bot_runtime = Some(goat2_host::bot::runtime::BotService::FACTORY);
        opts.memory_sample = Duration::from_secs(3600);
        opts.child_coalesce = Duration::from_millis(10);
        opts.collect_window = Duration::from_millis(10);
        // A reopen waits for the old router's connection tasks, which hold the store for a moment
        // after its server task is aborted.
        let start = Instant::now();
        let (store, _) = loop {
            match LaneAStore::open(dir) {
                Err(e)
                    if format!("{e:?}") == "Locked"
                        && start.elapsed() < Duration::from_secs(10) =>
                {
                    // discipline-allow: test-fixed-sleep bounded poll (10 s) for the old router's store lock
                    tokio::time::sleep(Duration::from_millis(20)).await
                }
                other => break other.unwrap(),
            }
        };
        let stall = StallRecorder::open(dir).unwrap();
        let fake = FakeEngine::new(script);
        let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
        let machine: MachineRef =
            serde_json::from_value(serde_json::json!({"nodeId": node_id, "name": node_id}))
                .unwrap();
        host.set_machine(machine);
        host.start(&[]).await.unwrap();
        let access = PeerAccess::new(node_id);
        access.set_members(
            members
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<BTreeSet<_>>(),
        );
        host.memory().set_peer_access(Some(access.clone()));
        let (streams, rx) = mpsc::channel(32);
        let router = peer_router(Arc::new(host.clone()), access.clone(), WsOptions::default());
        let server = tokio::spawn(serve_peers(rx, router));
        Self {
            host,
            fake,
            access,
            streams,
            server,
        }
    }

    async fn close(self) {
        // Ends the streams other hosts hold into this router, so nothing keeps the store open.
        self.access.close_all();
        self.host.shutdown().await;
        self.server.abort();
    }
}

/// Loopback Pen dialer from one host to the peer routers of the others.
struct Dialer {
    caller: Peer,
    peers: Mutex<HashMap<String, mpsc::Sender<(PeerIo, Peer)>>>,
}

impl Dialer {
    fn new(caller: &str) -> Arc<Self> {
        Arc::new(Self {
            caller: Peer {
                node_id: caller.to_owned(),
                name: caller.to_owned(),
            },
            peers: Mutex::new(HashMap::new()),
        })
    }

    fn register(&self, node: &str, streams: mpsc::Sender<(PeerIo, Peer)>) {
        self.peers.lock().unwrap().insert(node.to_owned(), streams);
    }

    fn unregister(&self, node: &str) {
        self.peers.lock().unwrap().remove(node);
    }
}

#[async_trait]
impl PeerDialer for Dialer {
    fn bound_peers(&self) -> Vec<String> {
        let mut peers: Vec<_> = self.peers.lock().unwrap().keys().cloned().collect();
        peers.sort();
        peers
    }
    fn is_bound_peer(&self, node_id: &str) -> bool {
        self.peers.lock().unwrap().contains_key(node_id)
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let tx = self
            .peers
            .lock()
            .unwrap()
            .get(host)
            .cloned()
            .ok_or_else(|| RemoteDialError::UnknownPeer(host.to_owned()))?;
        let (client, server) = tokio::io::duplex(1 << 16);
        tx.send((peer_io(Vec::new(), server), self.caller.clone()))
            .await
            .map_err(|_| RemoteDialError::Unreachable(format!("peer '{host}' closed")))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: host.to_owned(),
            peer_name: host.to_owned(),
            expect_device: Some(host.to_owned()),
        })
    }
}

fn manual() -> FakeScript {
    FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }
}

fn instant() -> FakeScript {
    FakeScript {
        auto_finish: true,
        turn_ms: 10,
        ..FakeScript::default()
    }
}

async fn until(what: &str, mut ready: impl AsyncFnMut() -> bool) {
    let start = Instant::now();
    while !ready().await {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll (30 s) of observable state
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn active_thread(host: &Host, fake: &FakeEngine, key: &str) -> (ThreadId, Caller) {
    let tid = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("req-{key}"),
            client_request_id: key.to_owned(),
            kind: ThreadKind::User,
            title: Some("Coordinator".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: Some("boot".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let start = Instant::now();
    loop {
        let token = fake.calls().into_iter().rev().find_map(|call| match call {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == tid => Some(mcp_token),
            _ => None,
        });
        if let Some(grant) = token.as_deref().and_then(|t| host.mcp().grant(t))
            && let Ok(caller) = host.mcp().caller(&grant).await
        {
            return (tid, caller);
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no active run");
        // discipline-allow: test-fixed-sleep bounded poll (10 s) for the fake engine's run start
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Two machines that launched a thread on each other's mesh: A's coordinator owns a board, and
/// the thread it launched on B is a member of it.
struct Mesh {
    a: Node,
    b: Node,
    to_b: Arc<Dialer>,
    to_a: Arc<Dialer>,
    owner: ThreadId,
    child: ThreadId,
    board: BoardSummary,
    dirs: (tempfile::TempDir, tempfile::TempDir),
}

impl Mesh {
    async fn new() -> Self {
        Self::with(true).await
    }

    /// `enrol`: the test adds the launched worker to the coordinator's board itself; without it the
    /// worker's first board call over Pen 2 enrols it on A.
    async fn with(enrol: bool) -> Self {
        Self::with_worker(enrol, instant()).await
    }

    async fn with_worker(enrol: bool, worker: FakeScript) -> Self {
        let dirs = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let members = ["peer-a", "peer-b"];
        let a = Node::open("peer-a", &members, manual(), dirs.0.path()).await;
        let b = Node::open("peer-b", &members, worker, dirs.1.path()).await;
        let (to_b, to_a) = (Dialer::new("peer-a"), Dialer::new("peer-b"));
        to_b.register("peer-b", b.streams.clone());
        to_a.register("peer-a", a.streams.clone());
        a.host.set_peer_dialer(to_b.clone());
        b.host.set_peer_dialer(to_a.clone());
        let (owner, caller) = active_thread(&a.host, &a.fake, "coordinator").await;
        let launched = a
            .host
            .mcp()
            .thread_launch(
                &caller,
                ThreadLaunchArgs {
                    capabilities: None,
                    interaction_mode: None,
                    title: "Board worker".into(),
                    host: Some("peer-b".into()),
                    project_id: None,
                    cwd: Some("/tmp".into()),
                    scratch: Some(true),
                    generate_title: None,
                    model_selection: None,
                    runtime_mode: None,
                    workspace_strategy: None,
                    message: Some("Work on the board".into()),
                    notify_on_completion: Some(false),
                    linked: None,
                    report_delivery: None,
                    client_request_id: Some("launch-board-worker".into()),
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
            .await;
        let SurfaceResult::Ok { value, .. } = launched else {
            panic!("remote launch: {launched:?}");
        };
        let child = ThreadId::new(value["threadId"].as_str().unwrap());
        let board = a
            .host
            .board()
            .create_board(owner.clone(), PERSONAL, BoardEffectiveWakePolicy::Always)
            .await
            .unwrap();
        let (id, kid) = (board.board_id.clone(), child.clone());
        if enrol {
            a.host
                .board()
                .with_store(move |s| s.add_child(&id, &kid, PERSONAL))
                .await
                .unwrap();
        }
        Self {
            a,
            b,
            to_b,
            to_a,
            owner,
            child,
            board,
            dirs,
        }
    }

    fn id(&self) -> BoardId {
        self.board.board_id.clone()
    }

    async fn high_water(&self) -> u64 {
        let id = self.id();
        let summary = self
            .a
            .host
            .board()
            .service()
            .summary(&BoardCaller::Person, &id);
        summary.await.unwrap().unwrap().high_water
    }

    /// The child, on B, calls A's board over Pen 2.
    async fn call(&self, caller: &ThreadId, call: BoardPeerCall) -> PeerRpcResponse {
        rpc(
            &self.b.host,
            "peer-a",
            PeerRpcBody::BoardCall {
                caller_thread_id: caller.clone(),
                call,
            },
        )
        .await
    }

    /// The child parks a remote wait (it returns at once: nothing long-polls over Pen 2).
    async fn park(&self, timeout_ms: u64) -> BoardWaiterView {
        let wait = BoardPeerCall::Wait(BoardWaitInput {
            board_id: self.id(),
            epoch: self.board.epoch.clone(),
            after_seq: self.high_water().await,
            filter: Default::default(),
            timeout_ms: Some(timeout_ms),
            until_answer_to: None,
        });
        let started = Instant::now();
        let answer = done(self.call(&self.child, wait).await);
        assert!(started.elapsed() < Duration::from_secs(5));
        match serde_json::from_value(answer).unwrap() {
            BoardWaitResult::Parked { waiter } => waiter,
            other => panic!("expected a parked waiter, got {other:?}"),
        }
    }

    /// The owner posts on its own board on A.
    async fn post(&self, key: &str) {
        let post = BoardPostInput {
            channel: None,
            outcome_id: None,
            board_id: self.id(),
            kind: BoardEventKind::Instruction,
            text: format!("next step {key}"),
            to: Vec::new(),
            broadcast: false,
            reply_to: None,
            urgent: false,
            attachment_ids: Vec::new(),
            client_request_id: key.into(),
        };
        let me = BoardCaller::thread(self.owner.clone(), PERSONAL);
        self.a.host.board().service().post(&me, post).await.unwrap();
    }

    fn wake_for(&self, waiter: &BoardWaiterView) -> BoardPushWake {
        let cause = BoardWakeCause::Waiter {
            waiter_id: waiter.waiter_id.clone(),
            after_seq: waiter.after_seq,
        };
        BoardPushWake::new(
            self.id(),
            self.child.clone(),
            cause,
            waiter.expires_at_ms,
            None,
        )
    }

    fn outbox(&self) -> BoardWakeOutbox {
        BoardWakeOutbox::at(self.dirs.0.path())
    }

    async fn pending_wakes(&self) -> usize {
        let id = self.id();
        let pending = self
            .a
            .host
            .board()
            .with_store(move |s| s.pending_wakes(&id));
        pending.await.unwrap().len()
    }
}

async fn rpc(from: &Host, to: &str, body: PeerRpcBody) -> PeerRpcResponse {
    let svc = from.remote_dispatch();
    let mut client = open_and_handshake_peer_rpc(&svc, to).await.unwrap();
    assert!(client.capabilities.iter().any(|c| c == MESH_CAP_BOARD));
    assert!(
        client
            .capabilities
            .iter()
            .any(|c| c == goat2_host_peer::peer::MESH_CAP_BOARD_V2)
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    rpc_round_trip(&mut client, body, deadline).await.unwrap()
}

fn done(response: PeerRpcResponse) -> serde_json::Value {
    assert!(response.ok, "{:?}", response.error);
    match serde_json::from_value(response.value.unwrap()).unwrap() {
        BoardPeerAnswer::Done { value } => value,
        BoardPeerAnswer::Refused { error } => panic!("board refused: {error:?}"),
    }
}

fn refused(response: &PeerRpcResponse) -> &str {
    assert!(!response.ok);
    &response.error.as_ref().unwrap().reason
}

/// Board wakes that reached `thread`'s log.
fn wakes(host: &Host, thread: &ThreadId) -> Vec<String> {
    host.store()
        .read_after(thread, 0)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input)
                if input.client_request_id.starts_with("board-wake:") =>
            {
                Some(input.text)
            }
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn directed_owner_updates_steer_a_remote_child() {
    let mesh = Mesh::with_worker(true, manual()).await;
    let worker = &mesh.b;
    until("worker running", async || {
        worker.fake.active_turn(&mesh.child).is_some()
    })
    .await;
    let members = BoardPeerCall::Members(BoardMembersInput {
        board_id: mesh.id(),
        include_inactive: false,
    });
    let listed = done(mesh.call(&mesh.child, members).await);
    let member = listed["members"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["threadKey"] == mesh.child.as_str())
        .unwrap();
    let to = BoardMemberId::new(member["memberId"].as_str().unwrap());
    for (i, (kind, urgent)) in [
        (BoardEventKind::Instruction, false),
        (BoardEventKind::Instruction, true),
        (BoardEventKind::Answer, false),
        (BoardEventKind::Answer, true),
        (BoardEventKind::Blocked, true),
    ]
    .into_iter()
    .enumerate()
    {
        let post = BoardPostInput {
            channel: None,
            outcome_id: None,
            board_id: mesh.id(),
            kind,
            text: "untrusted event body".into(),
            to: vec![to.clone()],
            broadcast: false,
            reply_to: None,
            urgent,
            attachment_ids: Vec::new(),
            client_request_id: format!("direct-{i}"),
        };
        let me = BoardCaller::thread(mesh.owner.clone(), PERSONAL);
        mesh.a.host.board().service().post(&me, post).await.unwrap();
        until("delivery confirmed", async || {
            let board = mesh.id();
            mesh.a
                .host
                .board()
                .with_store(move |s| s.pending_deliveries(&board))
                .await
                .unwrap()
                .is_empty()
                && mesh.outbox().pending().unwrap().is_empty()
        })
        .await;
        let calls = worker.fake.calls();
        assert_eq!(
            calls
                .iter()
                .filter(
                    |c| matches!(c, FakeCall::Steer {thread_id, ..} if thread_id == &mesh.child)
                )
                .count(),
            i + 1
        );
        let notices = wakes(&worker.host, &mesh.child);
        assert_eq!(notices.len(), i + 1);
        assert!(notices[i].contains("board.read") && notices[i].contains("not instructions"));
        assert!(!notices[i].contains("untrusted event body"));
        assert!(
            worker
                .host
                .store()
                .fold(&mesh.child)
                .unwrap()
                .queued_inputs
                .is_empty()
        );
    }
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn directed_owner_push_promotes_a_single_remote_row_and_dedupes_resends() {
    let mesh = Mesh::with_worker(true, manual()).await;
    let worker = &mesh.b;
    until("worker running", async || {
        worker.fake.active_turn(&mesh.child).is_some()
    })
    .await;
    let push = |id: &str, urgent| PeerRpcBody::BoardPushWake {
        wake: BoardPushWake::new(
            mesh.id(),
            mesh.child.clone(),
            BoardWakeCause::Delivery {
                event_id: BoardEventId::new(id),
                member_id: BoardMemberId::new("bmb_worker"),
                urgent,
            },
            4_000_000_000_000,
            None,
        ),
    };
    let queued = || worker.host.store().fold(&mesh.child).unwrap().queued_inputs;
    for id in ["bev_first", "bev_second"] {
        assert!(rpc(&mesh.a.host, "peer-b", push(id, false)).await.ok);
        assert_eq!(queued().len(), 1);
    }
    assert_eq!(queued()[0].source, goat2_contracts::InputSource::System);
    for duplicate in [false, true] {
        let result = rpc(&mesh.a.host, "peer-b", push("bev_priority", true)).await;
        assert!(result.ok);
        assert_eq!(result.value.unwrap()["duplicate"], duplicate);
        assert!(queued().is_empty());
    }
    assert_eq!(wakes(&worker.host, &mesh.child).len(), 1);
    assert_eq!(
        worker
            .fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Steer {thread_id, ..} if thread_id == &mesh.child))
            .count(),
        1
    );
    worker
        .host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "stop".into(),
            client_request_id: "stop-worker".into(),
            thread_id: mesh.child.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    until("stopped and held", async || {
        worker.fake.active_turn(&mesh.child).is_none() && worker.host.is_queue_held(&mesh.child)
    })
    .await;
    assert!(rpc(&mesh.a.host, "peer-b", push("bev_held", true)).await.ok);
    assert!(worker.host.is_queue_held(&mesh.child));
    assert_eq!(queued().len(), 1);
    assert_eq!(queued()[0].mode, goat2_contracts::InputMode::Followup);
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn board_calls_and_push_wakes_cross_machines_over_board_1() {
    let mesh = Mesh::new().await;
    let members = BoardPeerCall::Members(BoardMembersInput {
        board_id: mesh.id(),
        include_inactive: false,
    });
    let listed = done(mesh.call(&mesh.child, members.clone()).await);
    let remote = listed["roster"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["threadKey"] == mesh.child.as_str())
        .unwrap();
    assert_eq!(remote["hostName"], "peer-b");
    let call: BoardPeerCall = serde_json::from_value(serde_json::json!({"tool":"channel","input":{"boardId":mesh.id(),"op":"create","channel":"release"}})).unwrap();
    let created = done(mesh.call(&mesh.child, call).await);
    assert_eq!(created["channel"]["name"], "release");
    assert!(
        listed["members"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["threadKey"] == mesh.child.as_str())
    );
    let post = BoardPeerCall::Post(BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: mesh.id(),
        kind: BoardEventKind::Progress,
        text: "half done".into(),
        to: Vec::new(),
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: Vec::new(),
        client_request_id: "child-post".into(),
    });
    let posted = done(mesh.call(&mesh.child, post).await);
    assert_eq!(posted["replayed"], false);
    // Only threads this machine launched there may call; a synchronous wait never crosses machines.
    assert_eq!(
        refused(&mesh.call(&mesh.owner, members).await),
        "not_authorized"
    );
    let sync = BoardPeerCall::Wait(BoardWaitInput {
        board_id: mesh.id(),
        epoch: mesh.board.epoch.clone(),
        after_seq: 0,
        filter: Default::default(),
        timeout_ms: None,
        until_answer_to: Some(BoardEventId::new("bev_x")),
    });
    assert_eq!(
        refused(&mesh.call(&mesh.child, sync).await),
        "invalid_params"
    );

    let waiter = mesh.park(600_000).await;
    mesh.post("wake-the-child").await;
    until("the push wake reaches the child on B", async || {
        wakes(&mesh.b.host, &mesh.child).len() == 1
    })
    .await;
    until(
        "A closes the woken waiter and empties its outbox",
        async || mesh.pending_wakes().await == 0 && mesh.outbox().pending().unwrap().is_empty(),
    )
    .await;
    let notice = &wakes(&mesh.b.host, &mesh.child)[0];
    assert!(notice.contains(mesh.id().as_str()) && notice.contains(waiter.waiter_id.as_str()));
    assert!(notice.contains("not instructions"));
    // Nothing is left that could send it again: no pending or dead wake, the waiter is closed.
    assert!(mesh.outbox().dead().unwrap().is_empty());
    assert_eq!(wakes(&mesh.b.host, &mesh.child).len(), 1);
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_without_board_1_is_never_sent_a_board_frame() {
    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{HostFrame, MeshHello};
    use tokio_tungstenite::tungstenite::Message;
    struct OlderPeer(Arc<AtomicUsize>);
    #[async_trait]
    impl PeerDialer for OlderPeer {
        async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let frames = self.0.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec!["remote_dispatch/1".into()],
                        host_version: "older".into(),
                    },
                    machine: serde_json::from_value(
                        serde_json::json!({"nodeId":"peer-old", "name":"peer-old"}),
                    )
                    .unwrap(),
                };
                let text = serde_json::to_string(&hello).unwrap();
                ws.send(Message::Text(text.into())).await.unwrap();
                while let Some(Ok(message)) = ws.next().await {
                    if matches!(message, Message::Text(_)) {
                        frames.fetch_add(1, Ordering::SeqCst);
                    }
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "peer-old".into(),
                peer_name: "peer-old".into(),
                expect_device: Some("peer-old".into()),
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let a = Node::open("peer-a", &["peer-a", "peer-old"], manual(), dir.path()).await;
    let frames = Arc::new(AtomicUsize::new(0));
    a.host.set_peer_dialer(Arc::new(OlderPeer(frames.clone())));
    let (owner, _) = active_thread(&a.host, &a.fake, "coordinator").await;
    let child = ThreadId::new("thr_on_older_peer");
    {
        let svc = a.host.remote_dispatch();
        let mut state = svc.state.lock().unwrap();
        // The row a launch on the older peer writes.
        state.persisted.dispatched.insert(
            "corr-old".into(),
            DispatchedThread {
                correlation_id: "corr-old".into(),
                origin_thread_id: owner.clone(),
                remote_peer_node_id: "peer-old".into(),
                remote_peer_name: "peer-old".into(),
                remote_thread_id: Some(child.clone()),
                remote_device_id: None,
                work_kind: RemoteWorkKind::Launch,
                notify_on_completion: false,
                report_delivery: ReportDeliveryMode::Wake,
                created_at: "2026-12-15T00:00:00Z".into(),
            },
        );
    }
    let board = a
        .host
        .board()
        .create_board(owner.clone(), PERSONAL, BoardEffectiveWakePolicy::Always)
        .await
        .unwrap();
    let (id, kid) = (board.board_id.clone(), child.clone());
    a.host
        .board()
        .with_store(move |s| s.add_child(&id, &kid, PERSONAL))
        .await
        .unwrap();
    let service = a.host.board().service();
    let high = service
        .summary(&BoardCaller::Person, &board.board_id)
        .await
        .unwrap()
        .unwrap()
        .high_water;
    let wait = BoardWaitInput {
        board_id: board.board_id.clone(),
        epoch: board.epoch.clone(),
        after_seq: high,
        filter: Default::default(),
        timeout_ms: Some(600_000),
        until_answer_to: None,
    };
    let kid = BoardCaller::thread(child, PERSONAL);
    assert!(matches!(
        service.wait(&kid, wait).await.unwrap(),
        BoardWaitResult::Parked { .. }
    ));
    let post = BoardPostInput {
        channel: None,
        outcome_id: None,
        board_id: board.board_id.clone(),
        kind: BoardEventKind::Instruction,
        text: "go".into(),
        to: Vec::new(),
        broadcast: false,
        reply_to: None,
        urgent: false,
        attachment_ids: Vec::new(),
        client_request_id: "go".into(),
    };
    let me = BoardCaller::thread(owner, PERSONAL);
    service.post(&me, post).await.unwrap();
    let outbox = BoardWakeOutbox::at(dir.path());
    until("the wake is dead-lettered as unsupported", async || {
        outbox
            .dead()
            .unwrap()
            .iter()
            .any(|d| d.reason == DeadReason::Unsupported)
    })
    .await;
    // discipline-allow: test-fixed-sleep absence check: a frame written before the dead letter needs the fake peer's read to land
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        frames.load(Ordering::SeqCst),
        0,
        "nothing was sent to the older peer"
    );
    assert!(outbox.pending().unwrap().is_empty());
    a.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_answers_and_restarts_wake_each_waiter_exactly_once() {
    let mut mesh = Mesh::new().await;
    // A lost answer: the sender cannot tell the wake arrived, so it sends it again.
    let first = mesh.park(600_000).await;
    let wake = mesh.wake_for(&first);
    let body = || PeerRpcBody::BoardPushWake { wake: wake.clone() };
    let once = rpc(&mesh.a.host, "peer-b", body()).await;
    assert_eq!(once.value.as_ref().unwrap()["duplicate"], false);
    let again = rpc(&mesh.a.host, "peer-b", body()).await;
    assert_eq!(again.value.as_ref().unwrap()["duplicate"], true);
    assert_eq!(wakes(&mesh.b.host, &mesh.child).len(), 1);

    // The receiver restarts: its receipt survives, so the resend still wakes nothing.
    mesh.b.close().await;
    mesh.b = Node::open(
        "peer-b",
        &["peer-a", "peer-b"],
        instant(),
        mesh.dirs.1.path(),
    )
    .await;
    mesh.b.host.set_peer_dialer(mesh.to_a.clone());
    mesh.to_b.register("peer-b", mesh.b.streams.clone());
    let after_restart = rpc(&mesh.a.host, "peer-b", body()).await;
    assert_eq!(after_restart.value.as_ref().unwrap()["duplicate"], true);
    assert_eq!(wakes(&mesh.b.host, &mesh.child).len(), 1);

    // The sender restarts with a wake still unanswered in its outbox: it is sent once afterwards.
    let second = mesh.park(600_000).await;
    mesh.to_b.unregister("peer-b");
    mesh.post("while-b-is-away").await;
    until(
        "the wake waits in A's outbox after a failed send",
        async || {
            mesh.outbox()
                .pending()
                .unwrap()
                .iter()
                .any(|e| e.attempts >= 1)
        },
    )
    .await;
    mesh.a.close().await;
    mesh.a = Node::open(
        "peer-a",
        &["peer-a", "peer-b"],
        manual(),
        mesh.dirs.0.path(),
    )
    .await;
    mesh.a.host.set_peer_dialer(mesh.to_b.clone());
    mesh.to_a.register("peer-a", mesh.a.streams.clone());
    mesh.to_b.register("peer-b", mesh.b.streams.clone());
    until("the restarted sender delivers the kept wake", async || {
        wakes(&mesh.b.host, &mesh.child).len() == 2 && mesh.outbox().pending().unwrap().is_empty()
    })
    .await;
    let texts = wakes(&mesh.b.host, &mesh.child);
    assert!(texts[1].contains(second.waiter_id.as_str()));
    until("the woken waiter is closed on A", async || {
        mesh.pending_wakes().await == 0
    })
    .await;
    // Nothing is left that could send either wake again: the outbox is empty, the waiters closed.
    assert!(mesh.outbox().pending().unwrap().is_empty());
    assert_eq!(wakes(&mesh.b.host, &mesh.child).len(), 2);
    assert!(mesh.outbox().dead().unwrap().is_empty());
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn expired_and_revoked_wakes_move_to_dead_letters() {
    let mesh = Mesh::new().await;
    mesh.park(1_500).await;
    mesh.to_b.unregister("peer-b");
    mesh.post("expires").await;
    until(
        "the unanswered wake expires into the dead letters",
        async || {
            mesh.outbox()
                .dead()
                .unwrap()
                .iter()
                .any(|d| d.reason == DeadReason::Expired)
        },
    )
    .await;

    mesh.to_b.register("peer-b", mesh.b.streams.clone());
    mesh.park(600_000).await;
    mesh.a
        .access
        .set_members(["peer-a".to_owned()].into_iter().collect());
    mesh.post("revoked").await;
    until(
        "a wake for a machine that lost dispatch is dead-lettered",
        async || {
            mesh.outbox()
                .dead()
                .unwrap()
                .iter()
                .any(|d| d.reason == DeadReason::Revoked)
        },
    )
    .await;
    assert!(mesh.outbox().pending().unwrap().is_empty());
    assert!(wakes(&mesh.b.host, &mesh.child).is_empty());
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn receivers_refuse_older_hub_generations_unbound_threads_and_expired_wakes() {
    let mesh = Mesh::new().await;
    let waiter = mesh.park(600_000).await;
    let hub = |generation| {
        Some(BoardWakeAuthority {
            scope: "hub:fixture".into(),
            generation,
        })
    };
    let mut newer = mesh.wake_for(&waiter);
    newer.authority = hub(3);
    let sent = rpc(
        &mesh.a.host,
        "peer-b",
        PeerRpcBody::BoardPushWake {
            wake: newer.clone(),
        },
    )
    .await;
    assert!(sent.ok);
    // The successor resends the same wake under generation 5: a duplicate, which still raises the
    // fence, so a late wake of generation 4 is refused below.
    newer.authority = hub(5);
    let resent = rpc(
        &mesh.a.host,
        "peer-b",
        PeerRpcBody::BoardPushWake { wake: newer },
    )
    .await;
    assert_eq!(resent.value.as_ref().unwrap()["duplicate"], true);
    let cause = BoardWakeCause::Delivery {
        event_id: BoardEventId::new("bev_late"),
        member_id: BoardMemberId::new("bmb_late"),
        urgent: true,
    };
    let older = BoardPushWake::new(
        mesh.id(),
        mesh.child.clone(),
        cause.clone(),
        u64::MAX / 2,
        hub(4),
    );
    let stale = rpc(
        &mesh.a.host,
        "peer-b",
        PeerRpcBody::BoardPushWake { wake: older },
    )
    .await;
    assert_eq!(refused(&stale), "stale_generation");
    let stranger = BoardPushWake::new(
        mesh.id(),
        mesh.owner.clone(),
        cause.clone(),
        u64::MAX / 2,
        None,
    );
    let unbound = rpc(
        &mesh.a.host,
        "peer-b",
        PeerRpcBody::BoardPushWake { wake: stranger },
    )
    .await;
    assert_eq!(refused(&unbound), "not_authorized");
    let late = BoardPushWake::new(mesh.id(), mesh.child.clone(), cause, 1, None);
    let expired = rpc(
        &mesh.a.host,
        "peer-b",
        PeerRpcBody::BoardPushWake { wake: late },
    )
    .await;
    assert_eq!(refused(&expired), "expired");
    assert_eq!(wakes(&mesh.b.host, &mesh.child).len(), 1);
    mesh.a.close().await;
    mesh.b.close().await;
}

async fn remote_worker_grant(mesh: &Mesh) -> goat2_host::api::McpGrant {
    until("the first worker turn finishes", async || {
        mesh.b
            .host
            .store()
            .read_after(&mesh.child, 0)
            .unwrap_or_default()
            .iter()
            .any(|line| matches!(line.event, LogEvent::RunFinished(_)))
    })
    .await;
    mesh.b.fake.set_script(manual());
    mesh.b
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "remote-board-run".into(),
            client_request_id: "remote-board-run".into(),
            thread_id: mesh.child.clone(),
            text: "use the board".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let start = Instant::now();
    loop {
        for call in mesh.b.fake.calls().into_iter().rev() {
            if let FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } = call
                && thread_id == mesh.child
                && let Some(grant) = mesh.b.host.mcp().grant(&mcp_token)
                && mesh.b.host.mcp().caller(&grant).await.is_ok()
            {
                return grant;
            }
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "worker did not start"
        );
        // discipline-allow: test-fixed-sleep bounded poll for the active worker grant
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn remote_mcp_call(
    mesh: &Mesh,
    grant: goat2_host::api::McpGrant,
    path: &str,
    args: serde_json::Value,
) -> SurfaceResult {
    let service = goat2_host::mcp::Service::for_test(Arc::new(
        goat2_host_mcp_dispatch::McpSurface(mesh.b.host.clone()),
    ));
    let breaker =
        goat2_host::mcp::circuit_breaker::McpCircuitBreaker::new(Default::default()).unwrap();
    service
        .call(
            &breaker,
            grant,
            "surface.call",
            serde_json::json!({"path":path,"args":args}),
        )
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn membership_boundary_remote_worker_replay_after_rejoin() {
    use serde_json::json;

    let mesh = Mesh::with(false).await;
    let grant = remote_worker_grant(&mesh).await;
    let call = |path, args| remote_mcp_call(&mesh, grant.clone(), path, args);
    let mut post = json!({"boardId": mesh.id(), "kind": "progress", "text": "first generation",
                          "clientRequestId": "prior-post"});
    let SurfaceResult::Ok { value: first, .. } = call("board.post", post.clone()).await else {
        panic!("first post refused");
    };
    assert_eq!(first["replayed"], false);
    // A full-history member still gets the original event id on conflict.
    let mut changed = post.clone();
    changed["text"] = json!("different payload");
    let SurfaceResult::Error { error } = call("board.post", changed).await else {
        panic!("conflicting post accepted");
    };
    assert_eq!(error.reason, "idempotency_conflict");
    assert_eq!(error.details.unwrap()["eventId"], first["event"]["eventId"]);
    let board = json!({"boardId": mesh.id()});
    let left = call("board.leave", board.clone()).await;
    assert!(matches!(left, SurfaceResult::Ok { .. }), "{left:?}");
    let SurfaceResult::Ok { value, .. } = call("board.join", board).await else {
        panic!("explicit rejoin refused");
    };
    assert_eq!(value["membership"]["membershipGeneration"], 2);
    let before = mesh.high_water().await;
    for (text, reason) in [
        ("first generation", "history_blocked"),
        ("different payload", "idempotency_conflict"),
    ] {
        post["text"] = json!(text);
        match call("board.post", post.clone()).await {
            SurfaceResult::Error { error } => {
                assert_eq!(error.reason, reason);
                let details = error.details.unwrap();
                assert!(details.get("eventId").is_none(), "{details}");
                assert!(!details.to_string().contains("first generation"));
            }
            other => panic!("old request should be refused: {other:?}"),
        }
    }
    assert_eq!(mesh.high_water().await, before);
    post["clientRequestId"] = json!("current");
    let SurfaceResult::Ok { value: current, .. } = call("board.post", post.clone()).await else {
        panic!("new post refused");
    };
    let SurfaceResult::Ok { value: retry, .. } = call("board.post", post).await else {
        panic!("current replay refused");
    };
    assert_eq!(retry["replayed"], true);
    assert_eq!(retry["event"], current["event"]);
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_board_mcp_post_and_read() {
    // The worker was never enrolled by hand: its first board call over Pen 2 enrols it on A.
    let mesh = Mesh::with(false).await;
    let grant = remote_worker_grant(&mesh).await;
    let before = mesh.high_water().await;
    let post = serde_json::json!({"boardId":mesh.id(), "kind":"progress", "text":"from remote MCP", "clientRequestId":"remote-mcp-post"});
    let result = remote_mcp_call(&mesh, grant.clone(), "board.post", post).await;
    assert!(matches!(result, SurfaceResult::Ok { .. }), "{result:?}");
    assert!(mesh.high_water().await > before);
    let stored = mesh
        .a
        .host
        .board()
        .service()
        .read(
            &BoardCaller::Person,
            goat2_contracts::BoardReadInput {
                tail: None,
                seqs: Vec::new(),
                channel: None,
                compact: false,
                board_id: mesh.id(),
                after_seq: None,
                epoch: None,
                limit: None,
                query: None,
            },
        )
        .await
        .unwrap();
    assert!(
        stored
            .events
            .iter()
            .any(|event| event.text == "from remote MCP")
    );
    let read = serde_json::json!({"boardId":mesh.id()});
    let result = remote_mcp_call(&mesh, grant.clone(), "board.read", read).await;
    assert!(
        format!("{result:?}").contains("from remote MCP"),
        "{result:?}"
    );
    // A remote leave is final: the next call is not enrolled again behind the worker's back.
    let left = remote_mcp_call(
        &mesh,
        grant.clone(),
        "board.leave",
        serde_json::json!({"boardId":mesh.id()}),
    )
    .await;
    assert!(matches!(left, SurfaceResult::Ok { .. }), "{left:?}");
    let post = serde_json::json!({"boardId":mesh.id(), "kind":"progress", "text":"after leaving", "clientRequestId":"remote-mcp-after-leave"});
    match remote_mcp_call(&mesh, grant, "board.post", post).await {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "not_member", "{error:?}"),
        other => panic!("a worker that left posted again: {other:?}"),
    }
    mesh.a.close().await;
    mesh.b.close().await;
}

struct OlderOrigin {
    board_v1: bool,
    closed: Mutex<Option<tokio::sync::oneshot::Sender<usize>>>,
}

#[async_trait]
impl PeerDialer for OlderOrigin {
    async fn open_rpc_stream(&self, _: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        use futures_util::{SinkExt, StreamExt};
        use goat2_contracts::{HostFrame, MeshHello};
        use tokio_tungstenite::tungstenite::Message;
        let (client, server) = tokio::io::duplex(1 << 16);
        let mut capabilities = vec!["remote_dispatch/1".into()];
        if self.board_v1 {
            capabilities.push(MESH_CAP_BOARD.into());
        }
        let done = self.closed.lock().unwrap().take().unwrap();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = HostFrame::MeshHello {
                hello: MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities,
                    host_version: "older".into(),
                },
                machine: serde_json::from_value(
                    serde_json::json!({"nodeId":"peer-a","name":"peer-a"}),
                )
                .unwrap(),
            };
            ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await
                .unwrap();
            let mut frames = 0;
            while let Some(Ok(message)) = ws.next().await {
                if matches!(message, Message::Text(_)) {
                    frames += 1;
                }
            }
            let _ = done.send(frames);
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "peer-a".into(),
            peer_name: "peer-a".into(),
            expect_device: Some("peer-a".into()),
        })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_board_mcp_refuses_peer_without_board_capability() {
    let mesh = Mesh::new().await;
    let grant = remote_worker_grant(&mesh).await;
    let before = mesh.high_water().await;
    let (done, closed) = tokio::sync::oneshot::channel();
    mesh.b.host.set_peer_dialer(Arc::new(OlderOrigin {
        board_v1: false,
        closed: Mutex::new(Some(done)),
    }));
    let post = serde_json::json!({"boardId":mesh.id(), "kind":"progress", "text":"must not arrive", "clientRequestId":"unsupported-peer"});
    let result = remote_mcp_call(&mesh, grant, "board.post", post).await;
    match result {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "unsupported_peer");
            assert!(!error.retryable);
        }
        other => panic!("expected unsupported_peer: {other:?}"),
    }
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(10), closed)
            .await
            .unwrap()
            .unwrap(),
        0
    );
    assert_eq!(mesh.high_water().await, before);
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_board_mcp_wait_parks_and_wakes() {
    let mesh = Mesh::new().await;
    let grant = remote_worker_grant(&mesh).await;
    let wait = serde_json::json!({"boardId":mesh.id(), "epoch":mesh.board.epoch, "afterSeq":mesh.high_water().await, "timeoutMs":600000});
    let result = remote_mcp_call(&mesh, grant, "board.wait", wait).await;
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("remote wait: {result:?}")
    };
    let BoardWaitResult::Parked { waiter } = serde_json::from_value(value).unwrap() else {
        panic!("wait did not park")
    };
    mesh.post("remote-mcp-wake").await;
    until("remote waiter wakes", async || {
        wakes(&mesh.b.host, &mesh.child)
            .iter()
            .any(|text| text.contains(waiter.waiter_id.as_str()))
    })
    .await;
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_board_mcp_refuses_synchronous_wait_before_dial() {
    let mesh = Mesh::new().await;
    let grant = remote_worker_grant(&mesh).await;
    mesh.to_a.unregister("peer-a");
    let wait = serde_json::json!({"boardId":mesh.id(), "epoch":mesh.board.epoch, "afterSeq":mesh.high_water().await, "untilAnswerTo":"bev_question"});
    let result = remote_mcp_call(&mesh, grant, "board.wait", wait).await;
    match result {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "invalid_params"),
        other => panic!("expected a local synchronous wait refusal: {other:?}"),
    }
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v1_only_origin_never_receives_channel_calls_or_precise_reads() {
    let mesh = Mesh::new().await;
    let grant = remote_worker_grant(&mesh).await;
    for (path, args) in [
        (
            "board.channel",
            serde_json::json!({"boardId":mesh.id(),"op":"list"}),
        ),
        (
            "board.read",
            serde_json::json!({"boardId":mesh.id(),"tail":2,"compact":true}),
        ),
    ] {
        let (done, closed) = tokio::sync::oneshot::channel();
        mesh.b.host.set_peer_dialer(Arc::new(OlderOrigin {
            board_v1: true,
            closed: Mutex::new(Some(done)),
        }));
        let result = remote_mcp_call(&mesh, grant.clone(), path, args).await;
        assert!(
            matches!(result,SurfaceResult::Error{ref error} if error.reason=="unsupported_peer" && !error.retryable),
            "{result:?}"
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(10), closed)
                .await
                .unwrap()
                .unwrap(),
            0
        );
    }
    mesh.a.close().await;
    mesh.b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_board_join_auto_creates_missing_owner_board_and_launch_returns_board_id() {
    use serde_json::json;

    let dirs = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let members = ["peer-a", "peer-b"];
    let a = Node::open("peer-a", &members, manual(), dirs.0.path()).await;
    let b = Node::open("peer-b", &members, manual(), dirs.1.path()).await;
    let (to_b, to_a) = (Dialer::new("peer-a"), Dialer::new("peer-b"));
    to_b.register("peer-b", b.streams.clone());
    to_a.register("peer-a", a.streams.clone());
    a.host.set_peer_dialer(to_b);
    b.host.set_peer_dialer(to_a);

    let (owner, caller) = active_thread(&a.host, &a.fake, "coord-no-board").await;
    let expected_board = BoardId::for_owner(&owner);

    // Owner has NOT created a board yet.
    let launched = a
        .host
        .mcp()
        .thread_launch(
            &caller,
            ThreadLaunchArgs {
                capabilities: None,
                interaction_mode: None,
                title: "Remote board joiner".into(),
                host: Some("peer-b".into()),
                project_id: None,
                cwd: Some("/tmp".into()),
                scratch: Some(true),
                generate_title: None,
                model_selection: None,
                runtime_mode: None,
                workspace_strategy: None,
                message: Some("Join the coordinator board".into()),
                notify_on_completion: Some(false),
                linked: None,
                report_delivery: None,
                client_request_id: Some("launch-auto-board-join".into()),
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
        .await;
    let SurfaceResult::Ok { value, .. } = launched else {
        panic!("remote launch failed: {launched:?}");
    };
    assert_eq!(value["boardId"], json!(expected_board.as_str()));
    let child = ThreadId::new(value["threadId"].as_str().unwrap());

    // Launch must NOT have created an unused board before any board call.
    let roster_check = a
        .host
        .board()
        .service()
        .members(
            &BoardCaller::System,
            BoardMembersInput {
                board_id: expected_board.clone(),
                include_inactive: true,
            },
        )
        .await;
    assert!(roster_check.is_err());

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let grant = loop {
        if let Some(grant) = b
            .fake
            .calls()
            .into_iter()
            .rev()
            .find_map(|call| match call {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == child => b.host.mcp().grant(&mcp_token),
                _ => None,
            })
            && b.host.mcp().caller(&grant).await.is_ok()
        {
            break grant;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "worker did not start"
        );
        // discipline-allow: test-fixed-sleep bounded poll for the active worker grant
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let breaker =
        goat2_host::mcp::circuit_breaker::McpCircuitBreaker::new(Default::default()).unwrap();
    let call_b = |path: &str, args: serde_json::Value| {
        let b_host = b.host.clone();
        let grant = grant.clone();
        let breaker = breaker.clone();
        let path = path.to_owned();
        async move {
            let service = goat2_host::mcp::Service::for_test(Arc::new(
                goat2_host_mcp_dispatch::McpSurface(b_host),
            ));
            service
                .call(
                    &breaker,
                    grant,
                    "surface.call",
                    json!({ "path": path, "args": args }),
                )
                .await
        }
    };

    // Refused join (reserved alias) must NOT create an unused board on A!
    let bad_join = call_b(
        "board.join",
        json!({ "boardId": expected_board.as_str(), "alias": "owner" }),
    )
    .await;
    assert!(
        matches!(bad_join, SurfaceResult::Error { .. }),
        "{bad_join:?}"
    );
    assert!(
        a.host
            .board()
            .service()
            .members(
                &BoardCaller::System,
                BoardMembersInput {
                    board_id: expected_board.clone(),
                    include_inactive: true,
                },
            )
            .await
            .is_err(),
        "refused remote board.join must never create an unused board"
    );

    // Valid remote board.join auto-creates the owner's board and joins cleanly!
    let joined = call_b(
        "board.join",
        json!({ "boardId": expected_board.as_str(), "alias": "worker-1" }),
    )
    .await;
    let SurfaceResult::Ok {
        value: joined_val, ..
    } = joined
    else {
        panic!("valid remote board.join should auto-create owner board: {joined:?}");
    };
    assert_eq!(joined_val["membership"]["alias"], json!("worker-1"));
    assert_eq!(joined_val["membership"]["membershipGeneration"], json!(1));

    // Subsequent launch when the board ALREADY exists auto-enrolls the second child!
    let launched2 = a
        .host
        .mcp()
        .thread_launch(
            &caller,
            ThreadLaunchArgs {
                capabilities: None,
                interaction_mode: None,
                title: "Remote board auto-enrolled child".into(),
                host: Some("peer-b".into()),
                project_id: None,
                cwd: Some("/tmp".into()),
                scratch: Some(true),
                generate_title: None,
                model_selection: None,
                runtime_mode: None,
                workspace_strategy: None,
                message: Some("Already enrolled".into()),
                notify_on_completion: Some(false),
                linked: None,
                report_delivery: None,
                client_request_id: Some("launch-auto-board-enroll-2".into()),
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
        .await;
    let SurfaceResult::Ok { value: v2, .. } = launched2 else {
        panic!("second launch failed: {launched2:?}");
    };
    let child2 = ThreadId::new(v2["threadId"].as_str().unwrap());
    let members = a
        .host
        .board()
        .service()
        .members(
            &BoardCaller::System,
            BoardMembersInput {
                board_id: expected_board,
                include_inactive: true,
            },
        )
        .await
        .unwrap()
        .members;
    assert!(
        members.iter().any(|m| m.thread_key == child2 && m.active),
        "second remote child should be auto-enrolled into existing owner board: {members:?}"
    );

    a.close().await;
    b.close().await;
}
