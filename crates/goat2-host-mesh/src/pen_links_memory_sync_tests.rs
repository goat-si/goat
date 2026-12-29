//! Outbound memory sync against peers that are up, refuse, fail, flap or are offline: how often each is dialed, what
//! ends a wait, and that everyone still converges. The real sync loop, the real client and the real server session run
//! over an in-memory mesh on the paused clock.

use super::*;
use crate::memory::sync::{
    configure_pen_links_memory, notify_memory_mesh_ready, run_memory_sync_trigger_loop,
};
use crate::memory::{MemoryService, commands};
use crate::ws::peer::{Peer, PeerAccess, PeerRole, peer_io};
use goat2_contracts::MemorySyncPeerState;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::Instant;

const C: &str = "cccccccccccccccccccccccccc";
const E: &str = "eeeeeeeeeeeeeeeeeeeeeeeeee";
/// The node the machine under test runs as.
const ME: &str = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3_600);
/// Longer than the local write debounce and a whole round with a machine that answers.
const SOON: Duration = Duration::from_secs(2);

const DISABLED: &str = "HTTP/1.1 403 Forbidden\r\nx-goat2-memory-sync-reason: disabled\r\ncontent-length: 20\r\n\r\nmemory_sync_disabled";
const PLAIN_403: &str = "HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n";

/// The device id every test node is bound to.
fn device(node: &str) -> String {
    format!("device-{}", &node[..1])
}

/// Lets the paused clock run `d` forward, firing every timer due on the way.
async fn run_for(d: Duration) {
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
    tokio::time::sleep(d).await;
}

/// What answers behind a Pen node. A node with no entry runs no GOAT: Pen reaches it, nothing answers.
#[derive(Clone)]
enum Far {
    /// Answers every memory request with this HTTP response.
    Says(&'static str),
    /// Takes the request and never answers.
    Hangs,
    /// Upgrades the request, says hello and closes: its sync is on, and the round fails.
    AcceptsThenCloses,
    /// A running host: its memory route.
    Host(tokio::sync::mpsc::UnboundedSender<PeerIo>),
}

/// The in-memory mesh: who answers behind each node, which directions are cut, and every memory dial.
#[derive(Default)]
struct Net {
    far: Mutex<HashMap<String, Far>>,
    cut: Mutex<HashSet<(String, String)>>,
    dials: Mutex<Vec<(String, String, Instant)>>,
}

impl Net {
    fn put(&self, node: &str, far: Far) {
        self.far.lock().unwrap().insert(node.to_owned(), far);
    }

    fn dials(&self, from: &str, to: &str) -> usize {
        let dials = self.dials.lock().unwrap();
        dials.iter().filter(|d| d.0 == from && d.1 == to).count()
    }

    fn last_dial(&self, from: &str, to: &str) -> Instant {
        let dials = self.dials.lock().unwrap();
        let mut found = dials.iter().rev().filter(|d| d.0 == from && d.1 == to);
        found.next().expect("a dial").2
    }
}

struct NetTransport {
    from: String,
    net: Arc<Net>,
}

impl PeerTransport for NetTransport {
    fn open(&self, target: ServiceTarget) -> TransportFuture {
        let (from, net) = (self.from.clone(), self.net.clone());
        Box::pin(async move {
            let (client, mut server) = tokio::io::duplex(256 * 1024);
            tokio::spawn(async move {
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    match server.read_u8().await {
                        Ok(byte) => request.push(byte),
                        Err(_) => return,
                    }
                }
                // Only memory dials count: a connecting card link also reads the host status.
                if !request.starts_with(format!("GET {PEER_MEMORY_PATH} ").as_bytes()) {
                    return;
                }
                let to = target.node_id;
                net.dials
                    .lock()
                    .unwrap()
                    .push((from.clone(), to.clone(), Instant::now()));
                if net.cut.lock().unwrap().contains(&(from, to.clone())) {
                    return;
                }
                let far = net.far.lock().unwrap().get(&to).cloned();
                match far {
                    None => {}
                    Some(Far::AcceptsThenCloses) => {
                        let io = peer_io(request, server);
                        let mut ws = tokio_tungstenite::accept_async(io).await.unwrap();
                        let PeerHello { hello, machine } = hello(&device(&to));
                        let text = serde_json::to_string(&HostFrame::MeshHello { hello, machine });
                        let _ = ws.send(Message::Text(text.unwrap().into())).await;
                        let _ = ws.close(None).await;
                    }
                    Some(Far::Hangs) => std::future::pending().await,
                    Some(Far::Says(answer)) => {
                        let _ = server.write_all(answer.as_bytes()).await;
                        let _ = server.shutdown().await;
                    }
                    Some(Far::Host(streams)) => {
                        let _ = streams.send(peer_io(request, server));
                    }
                }
            });
            Ok(peer_io(Vec::new(), client))
        })
    }
}

struct Streams(tokio::sync::mpsc::UnboundedReceiver<PeerIo>);

impl axum::serve::Listener for Streams {
    type Io = PeerIo;
    type Addr = ();

    async fn accept(&mut self) -> (PeerIo, ()) {
        match self.0.recv().await {
            Some(io) => (io, ()),
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> std::io::Result<()> {
        Ok(())
    }
}

/// One machine: its memory, its links and its running sync loop.
struct Host {
    node: String,
    net: Arc<Net>,
    memory: Arc<MemoryService>,
    pen: Arc<PenLinks>,
    access: Arc<PeerAccess>,
    members: Mutex<Vec<SnapshotMember>>,
    writes: AtomicU64,
    sync_loop: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

impl Drop for Host {
    fn drop(&mut self) {
        self.sync_loop.abort();
        self.pen.stop();
        self.memory.shutdown();
    }
}

impl Host {
    fn start(net: &Arc<Net>, node: &str, peers: &[&str], sync_enabled: bool) -> Host {
        let dir = tempfile::tempdir().unwrap();
        let memory =
            MemoryService::open(dir.path().to_path_buf(), device(node), true, sync_enabled)
                .unwrap();
        let bindings = Arc::new(Bindings::in_memory());
        let access = PeerAccess::new(node);
        access.set_members(peers.iter().map(|p| (*p).to_owned()).collect());
        for peer in peers {
            bindings.check_and_bind(&device(peer), peer, T).unwrap();
            access.set_member_role(*peer, PeerRole::Peer);
        }
        let pen = PenLinks::with_transport(
            Arc::new(NetTransport {
                from: node.to_owned(),
                net: net.clone(),
            }),
            node.to_owned(),
            RemoteLinks::new(),
            bindings,
            Arc::new(IdentityAlerts::default()),
            None,
        );
        pen.set_peer_access(access.clone());
        let no_pen = PenNode::locate(
            Some("/nonexistent/pen"),
            Path::new("/"),
            Path::new("/"),
            PenChannel::Dev,
        );
        configure_pen_links_memory(&pen, &no_pen, "mesh", Some(memory.clone()));
        let sync_loop = tokio::spawn(run_memory_sync_trigger_loop(
            memory.clone(),
            Arc::new(Mutex::new(Some(pen.clone()))),
        ));
        let host = Host {
            node: node.to_owned(),
            net: net.clone(),
            memory,
            pen,
            access,
            members: Mutex::new(peers.iter().map(|p| member(p)).collect()),
            writes: AtomicU64::new(0),
            sync_loop,
            _dir: dir,
        };
        host.pen.sync(&host.members.lock().unwrap());
        host
    }

    /// Serves this host's memory route to `caller`, as the peer router does. An `old` host refuses without a reason.
    fn serve(&self, caller: &str, old: bool) {
        let (streams, rx) = tokio::sync::mpsc::unbounded_channel();
        let (memory, access) = (self.memory.clone(), self.access.clone());
        let peer = Arc::new(Peer {
            node_id: caller.to_owned(),
            name: "caller".to_owned(),
        });
        let machine = hello(&device(&self.node)).machine;
        let route = move |ws: axum::extract::ws::WebSocketUpgrade| {
            let (memory, access) = (memory.clone(), access.clone());
            let (peer, machine) = (peer.clone(), machine.clone());
            async move {
                use axum::response::IntoResponse as _;
                let refused = axum::http::StatusCode::FORBIDDEN;
                if !memory.is_sync_enabled() {
                    let reason = [("x-goat2-memory-sync-reason", "disabled")];
                    return if old {
                        refused.into_response()
                    } else {
                        (refused, reason, "memory_sync_disabled").into_response()
                    };
                }
                let members = access.subscribe_members();
                let bound = Some(device(&peer.node_id));
                ws.on_upgrade(move |socket| {
                    crate::memory::peer::serve_peer_memory_connection(
                        socket, memory, access, members, peer, machine, bound,
                    )
                })
            }
        };
        let router = axum::Router::new().route(PEER_MEMORY_PATH, axum::routing::get(route));
        tokio::spawn(async move { axum::serve(Streams(rx), router).await });
        self.net.put(&self.node, Far::Host(streams));
    }

    fn dials(&self, to: &str) -> usize {
        self.net.dials(&self.node, to)
    }

    async fn write(&self, page: &str) {
        let n = self.writes.fetch_add(1, Ordering::Relaxed);
        commands::write_file(
            &self.memory,
            format!("concepts/{page}.md"),
            format!("# {page}\n\nWrite {n} of this test.\n"),
            None,
            Some(true),
        )
        .await
        .unwrap();
    }

    async fn has(&self, page: &str) -> bool {
        let path = format!("concepts/{page}.md");
        self.memory.read_file(path, false).await.is_ok()
    }

    /// Pen reports `node` online or offline, as the Pen service applies a snapshot.
    fn set_online(&self, node: &str, online: bool) {
        if !online {
            self.disconnect(node);
        }
        let mut members = self.members.lock().unwrap();
        let m = members.iter_mut().find(|m| m.node_id == node).unwrap();
        let returned = online && !m.online;
        m.online = online;
        self.pen.sync(&members);
        if returned {
            notify_memory_mesh_ready(Some(self.memory.clone()));
        }
    }

    fn disconnect(&self, node: &str) -> u64 {
        let (link_gen, conn_gen) = {
            let held = self.pen.members.lock().unwrap();
            let m = held.get(node).unwrap();
            (m.link_gen, m.conn_gen)
        };
        self.pen.on_link_disconnected(node, link_gen, conn_gen);
        link_gen
    }

    /// The card link of `node` drops and connects again.
    fn reconnect(&self, node: &str) {
        let link_gen = self.disconnect(node);
        let device = device(node);
        self.pen
            .on_link_connected(node, &device, link_gen, hello(&device))
            .expect("connected");
    }

    fn leave_and_join(&self, node: &str) {
        let members = self.members.lock().unwrap();
        let mut others = members.clone();
        others.retain(|m| m.node_id != node);
        self.pen.sync(&others);
        self.pen.sync(&members);
        notify_memory_mesh_ready(Some(self.memory.clone()));
    }

    async fn person_syncs(&self, node: Option<&str>) {
        commands::sync_now(&self.memory, node.map(device))
            .await
            .unwrap();
    }

    async fn shown(&self, node: &str) -> (MemorySyncPeerState, Option<String>) {
        let status = self.memory.refresh_status_now().await.unwrap();
        let mut rows = status.sync.peers.into_iter();
        let row = rows.find(|p| p.device_id == device(node));
        let row = row.expect("a peer row");
        (row.state, row.last_error)
    }
}

/// A machine whose only peer A answers `answer`.
fn alone_with(answer: &'static str) -> Host {
    let net = Arc::new(Net::default());
    net.put(A, Far::Says(answer));
    Host::start(&net, ME, &[A], true)
}

#[tokio::test(start_paused = true)]
async fn a_machine_with_sync_off_is_dialed_once_through_reconnects_and_writes() {
    let me = alone_with(DISABLED);
    me.write("first").await;
    run_for(SOON).await;
    assert_eq!(me.dials(A), 1);
    for n in 0..50 {
        if n % 5 == 0 {
            me.reconnect(A);
        }
        me.write(&format!("page-{n}")).await;
        run_for(Duration::from_secs(10)).await;
    }
    assert_eq!(me.dials(A), 1, "dials over 10 reconnects and 50 writes");
    let why = "Remote machine has Memory Sync disabled".to_owned();
    assert_eq!(
        me.shown(A).await,
        (MemorySyncPeerState::Disabled, Some(why))
    );
}

#[tokio::test(start_paused = true)]
async fn a_refusing_machine_is_tried_once_an_hour() {
    for answer in [DISABLED, PLAIN_403] {
        let me = alone_with(answer);
        me.write("first").await;
        // The 300 s reconcile is the only trigger here, so a try comes up to 5 minutes after its hour.
        run_for(5 * HOUR + 10 * MINUTE).await;
        let dials = me.dials(A);
        assert!((5..=6).contains(&dials), "{dials} dials for {answer}");
    }
}

#[tokio::test(start_paused = true)]
async fn an_offline_time_does_not_end_the_park_and_the_shown_state_follows() {
    let me = alone_with(DISABLED);
    me.write("first").await;
    run_for(SOON).await;
    let parked = me.shown(A).await;
    let offline = Some("peer is offline".to_owned());
    for n in 0..5 {
        me.set_online(A, false);
        me.write(&format!("page-{n}")).await;
        run_for(MINUTE).await;
        let shown = me.shown(A).await;
        assert_eq!(shown, (MemorySyncPeerState::Idle, offline.clone()));
        me.set_online(A, true);
        run_for(MINUTE).await;
        assert_eq!(me.shown(A).await, parked, "back to why it does not sync");
    }
    assert_eq!(me.dials(A), 1);
}

#[tokio::test(start_paused = true)]
async fn joining_again_our_setting_and_a_person_each_end_the_park() {
    let me = alone_with(DISABLED);
    me.write("first").await;
    let parked_after = async |event: &str, dials: usize| {
        run_for(SOON).await;
        assert_eq!(me.dials(A), dials, "after {event}");
        me.reconnect(A);
        me.write("again").await;
        run_for(MINUTE).await;
        assert_eq!(me.dials(A), dials, "parked again after {event}");
    };
    parked_after("the first refusal", 1).await;
    me.leave_and_join(A);
    parked_after("joining again", 2).await;
    me.memory.update_settings(true, false);
    run_for(SOON).await;
    me.memory.update_settings(true, true);
    parked_after("our setting", 3).await;
    me.person_syncs(Some(A)).await;
    parked_after("Sync now for one", 4).await;
    me.person_syncs(None).await;
    parked_after("Sync now for all", 5).await;
}

/// Machine A refuses us (its sync is off), then turns sync on and opens a session to us.
#[tokio::test(start_paused = true)]
async fn an_inbound_session_ends_the_park_also_for_an_older_version() {
    for old in [false, true] {
        let net = Arc::new(Net::default());
        let me = Host::start(&net, ME, &[A], true);
        let other = Host::start(&net, A, &[ME], false);
        me.serve(A, false);
        other.serve(ME, old);
        for n in 0..5 {
            me.write(&format!("early-{n}")).await;
            // Not a whole minute, so the 300 s reconcile does not add a round to the ones counted below.
            run_for(Duration::from_secs(50)).await;
        }
        assert_eq!(me.dials(A), 1, "parked, old: {old}");
        other.memory.update_settings(true, true);
        run_for(SOON).await;
        assert_eq!(other.dials(ME), 1);
        assert!(other.has("early-4").await, "its own session brought it up");
        me.write("late").await;
        run_for(SOON).await;
        assert!(other.has("late").await, "synced again, old: {old}");
        assert_eq!(me.dials(A), 2, "dialed again, old: {old}");
    }
}

#[tokio::test(start_paused = true)]
async fn two_machines_with_sync_off_converge_in_either_order() {
    for mine_first in [true, false] {
        let net = Arc::new(Net::default());
        let me = Host::start(&net, ME, &[A], false);
        let other = Host::start(&net, A, &[ME], false);
        me.serve(A, false);
        other.serve(ME, false);
        me.write("mine").await;
        other.write("theirs").await;
        run_for(MINUTE).await;
        assert_eq!((me.dials(A), other.dials(ME)), (0, 0), "both off");
        let (first, second) = if mine_first {
            (&me, &other)
        } else {
            (&other, &me)
        };
        first.memory.update_settings(true, true);
        run_for(12 * MINUTE).await;
        assert_eq!(first.dials(&second.node), 1, "one refusal, then parked");
        assert!(!me.has("theirs").await && !other.has("mine").await);
        second.memory.update_settings(true, true);
        run_for(SOON).await;
        assert!(me.has("theirs").await && other.has("mine").await);
        first.write("later").await;
        run_for(SOON).await;
        assert!(second.has("later").await, "mine first: {mine_first}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_machine_that_cannot_reach_us_converges_by_the_hourly_try() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A], true);
    let other = Host::start(&net, A, &[ME], false);
    me.serve(A, false);
    other.serve(ME, false);
    let cut = (A.to_owned(), ME.to_owned());
    net.cut.lock().unwrap().insert(cut);
    me.write("mine").await;
    run_for(12 * MINUTE).await;
    assert_eq!(me.dials(A), 1);
    other.memory.update_settings(true, true);
    run_for(28 * MINUTE).await;
    assert_eq!(me.dials(A), 1);
    assert!(!other.has("mine").await);
    // The hour ends, and the next 300 s reconcile dials.
    run_for(26 * MINUTE).await;
    assert!(other.has("mine").await);
}

#[tokio::test(start_paused = true)]
async fn a_flapping_failing_machine_gets_a_bounded_number_of_dials() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A], true);
    for n in 0..60 {
        me.set_online(A, false);
        run_for(Duration::from_secs(5)).await;
        me.set_online(A, true);
        me.reconnect(A);
        me.write(&format!("page-{n}")).await;
        run_for(Duration::from_secs(5)).await;
    }
    let dials = me.dials(A);
    println!("flapping machine, 10 minutes, 60 flaps: {dials} dials");
    assert!((4..=10).contains(&dials), "{dials} dials in 10 minutes");
}

#[tokio::test(start_paused = true)]
async fn an_offline_machine_is_not_dialed_and_is_dialed_at_once_on_return() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A], true);
    // It fails for a while first, so an ordinary wait of minutes is running when it goes away.
    for _ in 0..9 {
        me.write("first").await;
        run_for(5 * MINUTE).await;
    }
    me.write("last").await;
    run_for(SOON).await;
    me.set_online(A, false);
    let before = me.dials(A);
    for n in 0..50 {
        me.write(&format!("page-{n}")).await;
        run_for(Duration::from_secs(1)).await;
    }
    assert_eq!(me.dials(A), before, "offline");
    let other = Host::start(&net, A, &[ME], true);
    other.serve(ME, false);
    let returned = Instant::now();
    me.set_online(A, true);
    run_for(SOON).await;
    assert_eq!(me.dials(A), before + 1);
    assert_eq!(net.last_dial(ME, A), returned, "at once");
    assert!(other.has("page-49").await);
}

#[tokio::test(start_paused = true)]
async fn only_a_person_ends_a_wait_for_one_machine_or_for_all() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A, B], true);
    let dials = || (me.dials(A), me.dials(B));
    // Four failures in a row: the next automatic try is 40 s away.
    for wait in [0, 5, 10, 20] {
        run_for(Duration::from_secs(wait)).await;
        me.write("first").await;
        run_for(Duration::from_secs(1)).await;
    }
    assert_eq!(dials(), (4, 4));
    me.write("again").await;
    me.reconnect(A);
    run_for(Duration::from_secs(1)).await;
    let connected = me.dials(A);
    assert!(connected <= 5, "a new connection may try once");
    for _ in 0..5 {
        me.reconnect(A);
        notify_memory_mesh_ready(Some(me.memory.clone()));
        run_for(Duration::from_secs(1)).await;
    }
    assert_eq!(dials(), (connected, 4), "automatic requests wait");
    me.person_syncs(Some(B)).await;
    run_for(Duration::from_secs(1)).await;
    assert_eq!(dials(), (connected, 5), "Sync now for one");
    me.person_syncs(None).await;
    run_for(Duration::from_secs(1)).await;
    assert_eq!(dials(), (connected + 1, 6), "Sync now for all");
}

#[tokio::test(start_paused = true)]
async fn a_person_who_asks_during_the_write_debounce_still_ends_the_wait() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A, B], true);
    me.write("first").await;
    run_for(SOON).await;
    assert_eq!((me.dials(A), me.dials(B)), (1, 1));
    // The write opens the debounce, and the person asks for one machine inside it.
    me.write("again").await;
    run_for(Duration::from_millis(100)).await;
    let asked = Instant::now();
    me.person_syncs(Some(A)).await;
    run_for(Duration::from_secs(1)).await;
    assert_eq!((me.dials(A), me.dials(B)), (2, 1), "only that machine");
    assert_eq!(net.last_dial(ME, A), asked, "at once");
    me.write("more").await;
    run_for(Duration::from_millis(100)).await;
    me.person_syncs(None).await;
    run_for(Duration::from_secs(1)).await;
    assert_eq!((me.dials(A), me.dials(B)), (3, 2), "all");
}

/// One machine holds the round for its whole 30 s while more requests come in than the trigger channel holds.
#[tokio::test(start_paused = true)]
async fn a_request_by_a_person_survives_a_slow_round_and_many_automatic_requests() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A, B], true);
    net.put(A, Far::Hangs);
    net.put(B, Far::Says(DISABLED));
    me.write("first").await;
    run_for(Duration::from_secs(5)).await;
    assert_eq!((me.dials(A), me.dials(B)), (1, 1));
    me.person_syncs(Some(B)).await;
    for _ in 0..200 {
        notify_memory_mesh_ready(Some(me.memory.clone()));
        run_for(Duration::from_millis(10)).await;
    }
    run_for(Duration::from_secs(30)).await;
    assert_eq!(me.dials(B), 2);
}

#[tokio::test(start_paused = true)]
async fn a_parked_machine_logs_once_when_parked_and_once_when_it_leaves() {
    let logs = SharedLogBuffer::default();
    let _log = tracing::subscriber::set_default(capture_warnings(&logs));
    let lines = |needle: &str| logs.text().lines().filter(|l| l.contains(needle)).count();
    let me = alone_with(DISABLED);
    me.write("first").await;
    run_for(5 * HOUR).await;
    assert!(me.dials(A) >= 4);
    assert_eq!(lines("has Memory Sync disabled"), 1, "parked once");
    me.net.far.lock().unwrap().clear();
    me.person_syncs(Some(A)).await;
    run_for(SOON).await;
    assert_eq!(lines("memory sync tries this machine again"), 1, "left");
}

/// It serves but cannot open a session to us, so only our own try can find out that its sync is on now.
#[tokio::test(start_paused = true)]
async fn a_parked_machine_that_accepts_a_session_is_tried_again_after_five_seconds() {
    let me = alone_with(DISABLED);
    me.write("first").await;
    run_for(SOON).await;
    me.net.put(A, Far::AcceptsThenCloses);
    run_for(HOUR + 6 * MINUTE).await;
    assert_eq!(me.dials(A), 2, "the hourly try");
    run_for(MINUTE).await;
    me.write("second").await;
    run_for(SOON).await;
    assert_eq!(me.dials(A), 3, "an ordinary wait of 5 s");
}

#[tokio::test(start_paused = true)]
async fn a_failed_hourly_try_is_repeated_soon_and_the_machine_still_shows_its_sync_as_off() {
    let me = alone_with(DISABLED);
    me.write("first").await;
    run_for(SOON).await;
    let parked = me.shown(A).await;
    me.net.far.lock().unwrap().clear();
    run_for(HOUR + 6 * MINUTE).await;
    assert_eq!(me.dials(A), 2, "the hourly try");
    assert_eq!(me.shown(A).await, parked);
    run_for(5 * MINUTE).await;
    assert_eq!(me.dials(A), 3, "after the longest ordinary wait");
    run_for(HOUR).await;
    assert!(me.dials(A) <= 3 + 12, "{} dials", me.dials(A));
    assert_eq!(me.shown(A).await, parked);
}

/// The request comes right after the loop was spawned, before the runtime polled it for the first time.
#[tokio::test(start_paused = true)]
async fn a_request_made_before_the_loop_first_ran_is_answered() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A], true);
    notify_memory_mesh_ready(Some(me.memory.clone()));
    run_for(SOON).await;
    assert_eq!(me.dials(A), 1);
}

/// Pen comes back before GOAT does, so the one early dial fails. GOAT then starts and opens a session to us.
#[tokio::test(start_paused = true)]
async fn an_inbound_session_ends_an_ordinary_wait() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A], true);
    me.serve(A, false);
    for _ in 0..9 {
        me.write("first").await;
        run_for(5 * MINUTE).await;
    }
    me.set_online(A, false);
    run_for(MINUTE).await;
    me.set_online(A, true);
    run_for(Duration::from_secs(20)).await;
    let other = Host::start(&net, A, &[ME], true);
    other.serve(ME, false);
    other.write("started").await;
    run_for(SOON).await;
    assert!(me.has("started").await, "its session reached us");
    me.write("late").await;
    run_for(SOON).await;
    assert!(other.has("late").await);
}

#[tokio::test(start_paused = true)]
async fn a_waiting_machine_that_came_back_shows_its_error_again() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A], true);
    for _ in 0..5 {
        me.write("first").await;
        run_for(MINUTE).await;
    }
    let failed = me.shown(A).await;
    assert_eq!(failed.0, MemorySyncPeerState::Error);
    // The first return is dialed at once. The second one waits.
    for _ in 0..2 {
        me.set_online(A, false);
        me.write("away").await;
        run_for(SOON).await;
        assert_eq!(me.shown(A).await.1.as_deref(), Some("peer is offline"));
        me.set_online(A, true);
        run_for(SOON).await;
        assert_eq!(me.shown(A).await, failed);
    }
}

/// Nothing asks for a round while it is away.
#[tokio::test(start_paused = true)]
async fn a_short_offline_time_without_a_round_still_dials_at_once_on_return() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A], true);
    me.write("first").await;
    run_for(Duration::from_secs(1)).await;
    me.set_online(A, false);
    run_for(Duration::from_secs(1)).await;
    let returned = Instant::now();
    me.set_online(A, true);
    run_for(Duration::from_secs(1)).await;
    assert_eq!(me.dials(A), 2);
    assert_eq!(net.last_dial(ME, A), returned);
}

/// It reaches us and keeps opening sessions, and nothing answers when we dial it.
#[tokio::test(start_paused = true)]
async fn a_machine_that_only_reaches_us_gets_a_bounded_number_of_dials() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A], true);
    me.serve(A, false);
    let other = Host::start(&net, A, &[ME], true);
    for n in 0..60 {
        other.write(&format!("theirs-{n}")).await;
        run_for(Duration::from_secs(5)).await;
        assert!(me.has(&format!("theirs-{n}")).await, "its session {n}");
        me.write(&format!("mine-{n}")).await;
        run_for(Duration::from_secs(5)).await;
    }
    let dials = me.dials(A);
    println!("machine that only reaches us, 10 minutes, 60 sessions: {dials} dials");
    assert!((4..=12).contains(&dials), "{dials} dials in 10 minutes");
}

#[tokio::test(start_paused = true)]
async fn a_machine_that_goes_offline_during_our_dial_is_dialed_at_once_on_return() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A], true);
    // Five failures in a row, then a try that hangs for its whole 30 s.
    for wait in [0, 5, 10, 20, 40] {
        run_for(Duration::from_secs(wait)).await;
        me.write("first").await;
        run_for(Duration::from_secs(1)).await;
    }
    run_for(Duration::from_secs(80)).await;
    net.put(A, Far::Hangs);
    me.write("hangs").await;
    run_for(Duration::from_secs(5)).await;
    assert_eq!(me.dials(A), 6);
    me.set_online(A, false);
    run_for(Duration::from_secs(30)).await;
    let returned = Instant::now();
    me.set_online(A, true);
    run_for(SOON).await;
    assert_eq!(me.dials(A), 7);
    assert_eq!(net.last_dial(ME, A), returned);
}

/// Half an hour with a machine that is up, one with sync off, one offline and one that flaps without answering.
#[tokio::test(start_paused = true)]
async fn half_an_hour_in_a_mixed_mesh_keeps_the_healthy_machine_in_sync() {
    let net = Arc::new(Net::default());
    let me = Host::start(&net, ME, &[A, B, C, E], true);
    let healthy = Host::start(&net, A, &[ME], true);
    healthy.serve(ME, false);
    net.put(B, Far::Says(DISABLED));
    me.set_online(C, false);
    let mut synced = 0;
    for n in 0..60 {
        me.set_online(E, false);
        me.reconnect(B);
        run_for(Duration::from_secs(15)).await;
        me.set_online(E, true);
        me.reconnect(E);
        let page = format!("page-{n}");
        me.write(&page).await;
        run_for(SOON).await;
        synced += usize::from(healthy.has(&page).await);
        run_for(Duration::from_secs(13)).await;
    }
    let [up, off, offline, flapping] = [A, B, C, E].map(|node| me.dials(node));
    println!(
        "30 minutes, 60 writes: dials up {up}, sync off {off}, offline {offline}, flapping {flapping}; {synced} writes synced"
    );
    assert_eq!(synced, 60, "every write reached the healthy machine");
    assert_eq!((off, offline), (1, 0));
    assert!(flapping <= 18, "flapping: {flapping} dials");
}
