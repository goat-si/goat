//! P15-9: a remote thread view whose Pen stream runs through a relay moves onto the machine's direct LAN or Tailscale
//! path once the machine's card link runs direct, so a relay outage after the move does not touch the view; and a
//! direct candidate that is not bound to the view's session is never adopted.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    ClientFrame, ItemId, MachineRef, ModelSelection, ThreadId, ThreadKind, TurnItem,
};
use goat2_host::api::{
    BotProfile, CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineEvent;
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{
    DirectPathHint, OpenedPeerStream, PeerDialer, PeerRpcRequest, PeerRpcResponse, RemoteDialError,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{LaneAStore, ThreadStore};
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use goat2_host::ws::{WsOptions, router};
use goat2_mesh::pen::{DirectClass, PathWatch, PenPath};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream};
use tokio::sync::{broadcast, mpsc, watch};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::Message};

type UiSocket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// The owner machine B as its peer router sees it: the real host, plus the binding of A's Pen node. It counts the
/// thread subscriptions it serves and can hold its direct links from one of them on (the overlap of AC1).
struct BoundHost {
    host: Host,
    /// Subscriptions started (`watch_thread`, before their replay reads the store) and replayed (`running_items`,
    /// after it).
    started: watch::Sender<usize>,
    replayed: watch::Sender<usize>,
    /// From the subscription with this number on (0: never), B's direct links hold what B sends.
    hold_from: AtomicUsize,
    direct_hold: Arc<watch::Sender<bool>>,
}

#[async_trait]
impl WsHost for BoundHost {
    fn live_access(&self) -> Option<goat2_host_kit::live_access::LiveAccessFence> {
        WsHost::live_access(&self.host)
    }
    fn ui_token(&self) -> String {
        self.host.ui_token()
    }
    // The product feeds are required WsHost methods (#5771): B's router serves them from the real host.
    fn watch_projects(&self) -> Result<watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        WsHost::watch_projects(&self.host)
    }
    fn watch_project_clones(&self) -> watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        WsHost::watch_project_clones(&self.host)
    }
    fn watch_settings(&self) -> watch::Receiver<goat2_contracts::HostSettings> {
        WsHost::watch_settings(&self.host)
    }
    fn watch_attention(&self) -> watch::Receiver<u64> {
        WsHost::watch_attention(&self.host)
    }
    fn watch_host_status(&self) -> watch::Receiver<u64> {
        WsHost::watch_host_status(&self.host)
    }
    fn store(&self) -> Arc<dyn ThreadStore> {
        self.host.store().clone()
    }
    fn bots(&self) -> Vec<BotProfile> {
        self.host.bots()
    }
    fn watch_artifacts(
        &self,
    ) -> Option<broadcast::Receiver<goat2_host_ports::api::ArtifactUpdate>> {
        self.host.watch_artifacts()
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.host.watch_cards()
    }
    fn watch_thread(&self, id: &ThreadId) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        let mut started = 0;
        self.started.send_modify(|n| {
            *n += 1;
            started = *n;
        });
        if started == self.hold_from.load(Ordering::SeqCst) {
            self.direct_hold.send_replace(true);
        }
        self.host.watch_thread(id)
    }
    fn live_streams(&self, id: &ThreadId, streams: &[u64]) -> HashSet<u64> {
        WsHost::live_streams(&self.host, id, streams)
    }
    fn running_items(&self, id: &ThreadId) -> Vec<Arc<TurnItem>> {
        self.replayed.send_modify(|n| *n += 1);
        self.host.running_items(id)
    }
    fn item_is_running(&self, id: &ThreadId, item: &Arc<TurnItem>) -> bool {
        self.host.item_is_running(id, item)
    }
    async fn command(&self, command: Command) -> CommandReply {
        self.host.command(command).await
    }
    fn this_machine(&self) -> Option<MachineRef> {
        self.host.this_machine()
    }
    fn peer_dialer(&self) -> Option<Arc<dyn PeerDialer>> {
        self.host.peer_dialer()
    }
    async fn reserve_read(
        &self,
        key: &str,
        args: Value,
    ) -> Result<(), goat2_contracts::CommandError> {
        self.host.reserve_read(key, args).await
    }
    fn peer_device_id(&self, node: &str) -> Option<String> {
        (node == "node-a").then(|| "device-a".to_owned())
    }
    async fn handle_peer_rpc(&self, peer: &Peer, request: PeerRpcRequest) -> PeerRpcResponse {
        WsHost::handle_peer_rpc(&self.host, peer, request).await
    }
    async fn handle_peer_rpc_with_access(
        &self,
        peer: &Peer,
        request: PeerRpcRequest,
        access: &Arc<PeerAccess>,
    ) -> PeerRpcResponse {
        WsHost::handle_peer_rpc_with_access(&self.host, peer, request, access).await
    }
}

/// How the next direct candidate misbehaves (AC2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Candidate {
    /// A direct stream to B, as Pen's direct-only dial gives it.
    Bound,
    /// No direct path answers.
    Unreachable,
    /// The stream comes from another Pen node.
    OtherNode,
    /// The transport names a relay path for it.
    RelayPath,
    /// The device was bound to another Pen node while the candidate opened.
    Rebound,
}

/// A's view of the mesh: every stream reaches B through either a relay that a test can blackhole (bytes stop both
/// ways, the sockets stay open, as a relay that went silent) or B's direct listener.
struct PromotionDialer {
    streams: mpsc::Sender<(PeerIo, Peer)>,
    hint: watch::Sender<DirectPathHint>,
    relay_cut: watch::Sender<bool>,
    /// While set, direct links hold what B sends (in order) until it is cleared.
    direct_hold: Arc<watch::Sender<bool>>,
    candidate: Mutex<Vec<Candidate>>,
    bound_node: Mutex<String>,
    /// Direct candidates opened so far (tests wait on it).
    direct_dials: watch::Sender<usize>,
    links: Mutex<Vec<tokio::task::AbortHandle>>,
}

/// Copies bytes both ways until either side ends; once `cut` is set it forwards nothing more and keeps both open.
/// While `hold` is set, what B sends waits here, in order, until it is cleared.
async fn pipe(
    mut near: DuplexStream,
    mut far: DuplexStream,
    mut cut: Option<watch::Receiver<bool>>,
    mut hold: Option<watch::Receiver<bool>>,
) {
    let (mut up, mut down) = ([0u8; 16 * 1024], [0u8; 16 * 1024]);
    loop {
        tokio::select! {
            _ = async { match cut.as_mut() { Some(cut) => { let _ = cut.wait_for(|c| *c).await; } None => std::future::pending().await } } => {
                std::future::pending::<()>().await;
            }
            n = near.read(&mut up) => match n {
                Ok(n) if n > 0 => if far.write_all(&up[..n]).await.is_err() { break },
                _ => break,
            },
            n = far.read(&mut down) => match n {
                Ok(n) if n > 0 => {
                    if let Some(hold) = hold.as_mut() {
                        let _ = hold.wait_for(|held| !*held).await;
                    }
                    if near.write_all(&down[..n]).await.is_err() { break }
                }
                _ => break,
            },
        }
    }
}

fn path(path: PenPath) -> PathWatch {
    watch::channel(Some(path)).1
}

impl PromotionDialer {
    /// Waits (bounded) until `n` direct candidates were opened.
    async fn direct_dialed(&self, n: usize, what: &str) {
        let mut dials = self.direct_dials.subscribe();
        tokio::time::timeout(Duration::from_secs(10), dials.wait_for(|d| *d >= n))
            .await
            .unwrap_or_else(|_| panic!("{what}"))
            .unwrap();
    }

    async fn connect(
        &self,
        relayed: bool,
        node: &str,
    ) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, near) = tokio::io::duplex(1 << 16);
        let (far, server) = tokio::io::duplex(1 << 16);
        let cut = relayed.then(|| self.relay_cut.subscribe());
        let hold = (!relayed).then(|| self.direct_hold.subscribe());
        let link = tokio::spawn(pipe(near, far, cut, hold));
        self.links.lock().unwrap().push(link.abort_handle());
        self.streams
            .send((
                peer_io(Vec::new(), server),
                Peer {
                    node_id: "node-a".into(),
                    name: "A".into(),
                },
            ))
            .await
            .map_err(|_| RemoteDialError::Unreachable("peer closed".into()))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: node.into(),
            peer_name: "B".into(),
            expect_device: Some("device-b".into()),
        })
    }

    fn stop(&self) {
        for link in self.links.lock().unwrap().drain(..) {
            link.abort();
        }
    }
}

#[async_trait]
impl PeerDialer for PromotionDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        (device_id == "device-b").then(|| self.bound_node.lock().unwrap().clone())
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.open_rpc_stream_with_path(host)
            .await
            .map(|(opened, _)| opened)
    }
    async fn open_rpc_stream_with_path(
        &self,
        host: &str,
    ) -> Result<(OpenedPeerStream, Option<PathWatch>), RemoteDialError> {
        if host != "device-b" {
            return Err(RemoteDialError::UnknownPeer(host.to_owned()));
        }
        let opened = self.connect(true, "node-b").await?;
        Ok((
            opened,
            Some(path(PenPath::Relay(Some("https://relay.test".into())))),
        ))
    }
    async fn open_rpc_stream_direct(&self, host: &str) -> Option<(OpenedPeerStream, PathWatch)> {
        if host != "device-b" {
            return None;
        }
        let candidate = {
            let mut queue = self.candidate.lock().unwrap();
            if queue.len() > 1 {
                queue.remove(0)
            } else {
                queue.first().copied().unwrap_or(Candidate::Bound)
            }
        };
        self.direct_dials.send_modify(|n| *n += 1);
        let direct = path(PenPath::Direct(DirectClass::Lan));
        match candidate {
            Candidate::Bound => Some((self.connect(false, "node-b").await.ok()?, direct)),
            Candidate::Unreachable => None,
            Candidate::OtherNode => Some((self.connect(false, "node-x").await.ok()?, direct)),
            Candidate::RelayPath => Some((
                self.connect(false, "node-b").await.ok()?,
                path(PenPath::Relay(Some("https://relay.test".into()))),
            )),
            Candidate::Rebound => {
                let opened = self.connect(false, "node-b").await.ok()?;
                *self.bound_node.lock().unwrap() = "node-z".into();
                Some((opened, direct))
            }
        }
    }
    fn direct_path_hint(&self, host: &str) -> Option<watch::Receiver<DirectPathHint>> {
        (host == "device-b").then(|| self.hint.subscribe())
    }
}

struct TestHost {
    host: Host,
    fake: FakeEngine,
    _dir: tempfile::TempDir,
}

async fn test_host(device: &str) -> TestHost {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    let store = LaneAStore::open(&path).unwrap().0;
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_machine(serde_json::from_value(json!({"nodeId": device, "name": device})).unwrap());
    host.start(&[]).await.unwrap();
    TestHost {
        host,
        fake,
        _dir: dir,
    }
}

struct Mesh {
    a: TestHost,
    b: TestHost,
    bound: Arc<BoundHost>,
    dialer: Arc<PromotionDialer>,
    peer_server: tokio::task::JoinHandle<()>,
    ui_server: tokio::task::JoinHandle<()>,
    url: String,
}

impl Mesh {
    async fn new(candidates: Vec<Candidate>) -> Self {
        let a = test_host("device-a").await;
        let b = test_host("device-b").await;
        let direct_hold = Arc::new(watch::channel(false).0);
        let bound = Arc::new(BoundHost {
            host: b.host.clone(),
            started: watch::channel(0).0,
            replayed: watch::channel(0).0,
            hold_from: AtomicUsize::new(0),
            direct_hold: direct_hold.clone(),
        });
        let access = PeerAccess::new("node-b");
        access.set_members(
            ["node-a".to_string(), "node-b".to_string()]
                .into_iter()
                .collect::<BTreeSet<_>>(),
        );
        let (streams, rx) = mpsc::channel(32);
        let peer_server = tokio::spawn(serve_peers(
            rx,
            peer_router(bound.clone(), access, WsOptions::default()),
        ));
        let dialer = Arc::new(PromotionDialer {
            streams,
            hint: watch::channel(DirectPathHint::default()).0,
            relay_cut: watch::channel(false).0,
            direct_hold,
            candidate: Mutex::new(candidates),
            bound_node: Mutex::new("node-b".into()),
            direct_dials: watch::channel(0).0,
            links: Mutex::default(),
        });
        a.host.set_peer_dialer(dialer.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let app = router(Arc::new(a.host.clone()) as Arc<dyn WsHost>);
        let ui_server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            a,
            b,
            bound,
            dialer,
            peer_server,
            ui_server,
            url,
        }
    }

    async fn connect(&self) -> UiSocket {
        tokio_tungstenite::connect_async(format!("{}?token=ui-token", self.url))
            .await
            .unwrap()
            .0
    }

    /// The machine's card link moved onto a direct path.
    fn card_link_direct(&self, epoch: u64) {
        self.dialer.hint.send_replace(DirectPathHint {
            epoch,
            direct: true,
        });
    }

    /// The relay goes silent: no byte either way, no close.
    fn blackhole_relay(&self) {
        self.dialer.relay_cut.send_replace(true);
    }

    /// Waits (bounded) until B's subscription number `n` has read its replay.
    async fn replayed(&self, n: usize, what: &str) {
        let mut replayed = self.bound.replayed.subscribe();
        tokio::time::timeout(Duration::from_secs(10), replayed.wait_for(|r| *r >= n))
            .await
            .unwrap_or_else(|_| panic!("{what}"))
            .unwrap();
    }

    async fn close(self) {
        self.dialer.stop();
        self.a.host.shutdown().await;
        self.b.host.shutdown().await;
        self.peer_server.abort();
        self.ui_server.abort();
    }
}

/// A run on B that stays open, so its text streams live.
async fn running_thread(owner: &TestHost) -> (ThreadId, String) {
    let id = owner
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            attachments: None,
            context_records: None,
            interaction_mode: None,
            machine: None,
            req_id: "start-run".into(),
            client_request_id: "start-run".into(),
            kind: ThreadKind::User,
            title: Some("Streams".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("start work".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let turn = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(turn) = owner.fake.active_turn(&id) {
                return turn;
            }
            // discipline-allow: test-fixed-sleep poll interval of a bounded wait for the fake engine's turn
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the run's turn started");
    (id, turn)
}

fn delta(owner: &TestHost, id: &ThreadId, turn: &str, item: &str, text: &str) {
    assert!(owner.fake.emit(
        id,
        EngineEvent::TextDelta {
            turn_id: turn.to_owned(),
            item_id: ItemId::new(item),
            text: text.to_owned(),
        },
    ));
}

async fn rename(host: &Host, id: &ThreadId, title: &str, key: &str) {
    host.command(ClientFrame::RenameThread {
        machine: None,
        req_id: key.into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
        title: title.into(),
    })
    .await
    .unwrap();
}

async fn send(ws: &mut UiSocket, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

/// The next frame of subscription "s", within `wait`; None when none came.
async fn next_frame(ws: &mut UiSocket, wait: Duration) -> Option<Value> {
    let until = tokio::time::Instant::now() + wait;
    loop {
        let message = tokio::time::timeout_at(until, ws.next()).await.ok()?;
        let Some(Ok(Message::Text(text))) = message else {
            continue;
        };
        let value: Value = serde_json::from_str(&text).unwrap();
        if value["type"] == "ping" {
            send(ws, json!({"type": "pong", "at": value["at"]})).await;
            continue;
        }
        if value["subId"] == "s" {
            return Some(value);
        }
    }
}

/// What the viewer has seen of subscription "s": every line seq once, and each item's text as the client's
/// `appendStream` (packages/goat2-client/src/threadSync.ts) builds it: a replayed offset-0 prefix changes nothing,
/// a gap or a mismatch is a resync.
#[derive(Default)]
struct Viewer {
    lines: BTreeSet<u64>,
    texts: BTreeMap<String, String>,
    caught_up: usize,
}

impl Viewer {
    fn take(&mut self, frame: &Value) {
        assert_ne!(frame["type"], "error", "the view failed: {frame}");
        assert_ne!(frame["type"], "thread_reset", "the view was reset: {frame}");
        let seqs: Vec<u64> = match frame["type"].as_str() {
            Some("thread_event") => frame["line"]["seq"].as_u64().into_iter().collect(),
            Some("thread_event_batch") => frame["lines"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|l| l["seq"].as_u64())
                .collect(),
            _ => Vec::new(),
        };
        for seq in seqs {
            assert!(
                self.lines.insert(seq),
                "line {seq} reached the viewer twice: {frame}"
            );
        }
        if frame["type"] == "thread_caught_up" {
            self.caught_up += 1;
        }
        if frame["type"] == "text_append" {
            let item = frame["itemId"].as_str().unwrap().to_owned();
            let offset = frame["offset"].as_u64().unwrap() as usize;
            let text = frame["text"].as_str().unwrap();
            let held = self.texts.entry(item).or_default();
            if frame["replace"] == true || (offset == 0 && !(held.starts_with(text))) {
                *held = text.to_owned();
            } else {
                assert!(
                    offset <= held.len(),
                    "a text gap the client would resync: {frame} after {held:?}"
                );
                let shared = held.len().min(offset + text.len());
                assert_eq!(
                    &held[offset..shared],
                    &text[..shared - offset],
                    "a text mismatch: {frame}"
                );
                if offset + text.len() > held.len() {
                    held.push_str(&text[held.len() - offset..]);
                }
            }
        }
    }

    /// Reads frames until `done` holds, failing after `wait`.
    async fn until(
        &mut self,
        ws: &mut UiSocket,
        wait: Duration,
        what: &str,
        done: impl Fn(&Viewer) -> bool,
    ) {
        let until = tokio::time::Instant::now() + wait;
        while !done(self) {
            let left = until.saturating_duration_since(tokio::time::Instant::now());
            let Some(frame) = next_frame(ws, left).await else {
                panic!("{what}: nothing more reached the viewer within {wait:?}");
            };
            self.take(&frame);
        }
    }

    /// Reads whatever arrives within `wait`.
    async fn drain(&mut self, ws: &mut UiSocket, wait: Duration) {
        while let Some(frame) = next_frame(ws, wait).await {
            self.take(&frame);
        }
    }
}

fn newest_line(host: &Host, id: &ThreadId) -> u64 {
    host.store().read_after(id, 0).unwrap().last().unwrap().seq
}

fn remote() -> Value {
    json!({"nodeId": "device-b", "name": "device-b"})
}

/// AC1 (RED before the view follows the hint): a relayed view of a streaming run moves onto the direct path once
/// the machine's card link is direct; then the relay goes silent and the view keeps going: the next line and the
/// rest of the text arrive, no line twice, no error, the text as the owner streamed it.
#[tokio::test]
async fn a_relayed_view_moves_to_the_direct_path_and_survives_a_relay_outage() {
    let mesh = Mesh::new(vec![Candidate::Bound]).await;
    let (id, turn) = running_thread(&mesh.b).await;
    let mut ws = mesh.connect().await;
    send(&mut ws, json!({"type": "subscribe_thread", "subId": "s", "threadId": id, "machine": remote(), "after": null})).await;
    let mut viewer = Viewer::default();
    viewer
        .until(&mut ws, Duration::from_secs(10), "catch-up", |v| {
            v.caught_up > 0
        })
        .await;

    delta(&mesh.b, &id, &turn, "answer", "Hello");
    rename(&mesh.b.host, &id, "Before the move", "rename-1").await;
    let first = newest_line(&mesh.b.host, &id);
    viewer
        .until(&mut ws, Duration::from_secs(10), "over the relay", |v| {
            v.lines.contains(&first) && v.texts.get("answer").is_some_and(|t| t == "Hello")
        })
        .await;
    assert_eq!(*mesh.dialer.direct_dials.borrow(), 0);

    // Make before break, with the overlap pinned: from the candidate's subscription on (B's second), B's direct link
    // holds what B sends. The next line and text are written only after the candidate's replay read the store, so
    // the candidate gets them live after its catch-up, while the relayed stream delivers them first. Released, the
    // candidate catches up, is adopted, and then carries that line once more: the move must drop it (no line twice).
    mesh.bound.hold_from.store(2, Ordering::SeqCst);
    mesh.card_link_direct(1);
    mesh.replayed(2, "the direct candidate never subscribed")
        .await;
    assert!(
        *mesh.dialer.direct_hold.borrow(),
        "B's direct link holds the candidate's catch-up"
    );
    assert_eq!(*mesh.dialer.direct_dials.borrow(), 1);
    delta(&mesh.b, &id, &turn, "answer", ",");
    rename(&mesh.b.host, &id, "During the move", "rename-overlap").await;
    let overlap = newest_line(&mesh.b.host, &id);
    viewer
        .until(&mut ws, Duration::from_secs(10), "during the move", |v| {
            v.lines.contains(&overlap) && v.texts.get("answer").is_some_and(|t| t == "Hello,")
        })
        .await;
    mesh.dialer.direct_hold.send_replace(false);
    mesh.blackhole_relay();
    delta(&mesh.b, &id, &turn, "answer", " world");
    rename(&mesh.b.host, &id, "After the relay went silent", "rename-2").await;
    let second = newest_line(&mesh.b.host, &id);
    viewer
        .until(
            &mut ws,
            Duration::from_secs(15),
            "after the relay went silent",
            |v| {
                v.lines.contains(&second)
                    && v.texts.get("answer").is_some_and(|t| t == "Hello, world")
            },
        )
        .await;
    assert!(
        *mesh.dialer.direct_dials.borrow() >= 1,
        "the view moved onto the direct path"
    );

    // It stays live on the direct path.
    delta(&mesh.b, &id, &turn, "answer", "!");
    rename(&mesh.b.host, &id, "Later", "rename-3").await;
    let third = newest_line(&mesh.b.host, &id);
    viewer
        .until(&mut ws, Duration::from_secs(10), "later", |v| {
            v.lines.contains(&third) && v.texts.get("answer").is_some_and(|t| t == "Hello, world!")
        })
        .await;
    viewer.drain(&mut ws, Duration::from_millis(300)).await;
    drop(ws);
    mesh.close().await;
}

/// AC2: candidates that are not bound to the view's session are never adopted: no direct path, another Pen node, a
/// relay path, a device rebound meanwhile. The relayed view keeps delivering every line once, and a later bound
/// candidate (the retry within the same hint epoch) is adopted.
#[tokio::test]
async fn an_unbound_candidate_is_refused_and_a_later_bound_one_is_adopted() {
    for refused in [
        Candidate::Unreachable,
        Candidate::OtherNode,
        Candidate::RelayPath,
        Candidate::Rebound,
    ] {
        let mesh = Mesh::new(vec![refused, Candidate::Bound]).await;
        let id = running_thread(&mesh.b).await.0;
        let mut ws = mesh.connect().await;
        send(&mut ws, json!({"type": "subscribe_thread", "subId": "s", "threadId": id, "machine": remote(), "after": null})).await;
        let mut viewer = Viewer::default();
        viewer
            .until(&mut ws, Duration::from_secs(10), "catch-up", |v| {
                v.caught_up > 0
            })
            .await;

        mesh.card_link_direct(1);
        mesh.dialer
            .direct_dialed(1, &format!("{refused:?}: no candidate was opened"))
            .await;
        // The refused candidate changed nothing: the relayed view runs on.
        rename(&mesh.b.host, &id, "Still relayed", "rename-1").await;
        let line = newest_line(&mesh.b.host, &id);
        viewer
            .until(&mut ws, Duration::from_secs(10), "on the relay", |v| {
                v.lines.contains(&line)
            })
            .await;
        if refused == Candidate::Rebound {
            // A device bound elsewhere stays refused: nothing moves while the binding is not the view's.
            drop(ws);
            mesh.close().await;
            continue;
        }
        // The retry (2 s later, same epoch) is bound: adopted; the relay can go silent.
        mesh.dialer
            .direct_dialed(2, &format!("{refused:?}: no retry"))
            .await;
        mesh.blackhole_relay();
        rename(&mesh.b.host, &id, "Direct", "rename-2").await;
        let line = newest_line(&mesh.b.host, &id);
        viewer
            .until(&mut ws, Duration::from_secs(10), "after the retry", |v| {
                v.lines.contains(&line)
            })
            .await;
        drop(ws);
        mesh.close().await;
    }
}
