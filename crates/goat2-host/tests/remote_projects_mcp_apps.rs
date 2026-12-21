//! Remote 9-Surface P1 over a real Pen 2 loopback between two hosts:
//! - `subscribe_projects` naming another machine streams that machine's projects (and their scripts)
//!   (`ui_remote_panels.projects/1`), and an older machine is refused in place with nothing sent;
//! - `mcp_app_request` naming a thread's machine is answered by that machine (`ui_thread_control.mcp_apps/1`),
//!   and an older machine is refused in place with nothing sent.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, MachineRef, ModelSelection, RuntimeMode, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerIo, peer_io, peer_router, serve_peers};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Node {
    dir: tempfile::TempDir,
    host: Host,
    _fake: FakeEngine,
    _access: Arc<PeerAccess>,
    streams: mpsc::Sender<(PeerIo, Peer)>,
    _server: tokio::task::JoinHandle<()>,
}

async fn node(node_id: &str, members: &[&str]) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let mut opts = HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        .with_peer_tools(std::sync::Arc::new(goat2_host_mcp_dispatch::McpDispatch))
        .with_ws_remote(std::sync::Arc::new(goat2_host_ws::WsRemoteDispatch));
    opts.memory_sample = Duration::from_secs(3600);
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = Host::open(opts, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_machine(MachineRef {
        node_id: node_id.into(),
        name: node_id.into(),
    });
    host.start(&[]).await.unwrap();
    let access = PeerAccess::new(node_id);
    access.set_members(
        members
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
    );
    let (streams, rx) = mpsc::channel(32);
    let router = peer_router(Arc::new(host.clone()), access.clone(), WsOptions::default());
    let server = tokio::spawn(serve_peers(rx, router));
    Node {
        dir,
        host,
        _fake: fake,
        _access: access,
        streams,
        _server: server,
    }
}

/// Connects the caller to target peers' real `ws::peer::peer_router` over in-memory streams.
struct Loopback {
    caller: Peer,
    peers: Mutex<HashMap<String, mpsc::Sender<(PeerIo, Peer)>>>,
    dialed: Mutex<Vec<String>>,
}

impl Loopback {
    fn new(caller: &str, targets: &[(&str, &Node)]) -> Arc<Self> {
        Arc::new(Self {
            caller: Peer {
                node_id: caller.into(),
                name: caller.into(),
            },
            peers: Mutex::new(
                targets
                    .iter()
                    .map(|(id, n)| ((*id).to_owned(), n.streams.clone()))
                    .collect(),
            ),
            dialed: Mutex::new(Vec::new()),
        })
    }
}

#[async_trait]
impl PeerDialer for Loopback {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        self.peers
            .lock()
            .unwrap()
            .contains_key(device_id)
            .then(|| device_id.to_owned())
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.dialed.lock().unwrap().push(host.to_owned());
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
            .map_err(|_| RemoteDialError::Unreachable(host.to_owned()))?;
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: host.into(),
            peer_name: host.into(),
            expect_device: None,
        })
    }
}

/// A machine on an older GOAT 2: its hello lists `capabilities` only; `sent` records any request after it.
struct Older {
    capabilities: Vec<&'static str>,
    sent: Arc<AtomicBool>,
}

#[async_trait]
impl PeerDialer for Older {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        Some(device_id.to_owned())
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let (client, server) = tokio::io::duplex(65536);
        let (device, sent) = (host.to_owned(), self.sent.clone());
        let capabilities = self.capabilities.iter().map(|c| (*c).to_owned()).collect();
        tokio::spawn(async move {
            let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
            let hello = goat2_contracts::HostFrame::MeshHello {
                hello: goat2_contracts::MeshHello {
                    protocol_version: 1,
                    min_protocol_version: 1,
                    capabilities,
                    host_version: "old".into(),
                },
                machine: MachineRef {
                    node_id: device,
                    name: "old".into(),
                },
            };
            let _ = ws
                .send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                .await;
            if matches!(ws.next().await, Some(Ok(Message::Text(_)))) {
                sent.store(true, Ordering::SeqCst);
            }
        });
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: host.into(),
            peer_name: host.into(),
            expect_device: None,
        })
    }
}

/// Every capability an up-to-date peer of the previous release advertised for these paths.
const OLDER_CAPS: &[&str] = &[
    "remote_dispatch/1",
    "ui_thread_control/1",
    "ui_thread_control.commands/1",
    "ui_remote_panels/1",
    "ui_remote_panels.add_project/1",
];

async fn ui(host: &Host) -> (Ws, tokio::task::JoinHandle<()>) {
    let app = goat2_host::ws::router(Arc::new(host.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let (ws, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?token=ui-token"))
            .await
            .unwrap();
    (ws, server)
}

async fn send(ws: &mut Ws, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

/// The next frame for `sub_id` that `accept` takes (others are skipped), within 20 seconds.
async fn next_for(ws: &mut Ws, sub_id: &str, accept: impl Fn(&Value) -> bool) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .expect("frame in time")
            .unwrap()
            .unwrap();
        if let Message::Text(text) = msg {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["subId"] == sub_id && accept(&value) {
                return value;
            }
        }
    }
}

fn studio() -> Value {
    json!({"nodeId": "peer-b", "name": "Studio"})
}

fn studio_ref() -> MachineRef {
    serde_json::from_value(studio()).unwrap()
}

async fn create_project(host: &Host, dir: &std::path::Path, name: &str, command: &str) -> String {
    let frame: ClientFrame = serde_json::from_value(json!({
        "type": "create_project", "reqId": "r", "clientRequestId": format!("create-{name}"), "title": name,
        "workspaceRoot": dir.join(name).to_string_lossy(), "createWorkspaceRootIfMissing": true,
        "scripts": [{"id": "dev", "name": "Dev", "command": command, "icon": "play", "runOnWorktreeCreate": false}]
    }))
    .unwrap();
    let value = host.command(frame).await.expect("project created");
    value.project_created.unwrap().project.id.to_string()
}

fn project_ids(frame: &Value) -> Vec<String> {
    frame["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn a_remote_projects_feed_streams_the_owner_s_projects_and_their_scripts() {
    let a = node("peer-a", &["peer-b"]).await;
    let b = node("peer-b", &["peer-a"]).await;
    a.host
        .set_peer_dialer(Loopback::new("peer-a", &[("peer-b", &b)]));
    let first = create_project(&b.host, b.dir.path(), "api", "pnpm dev").await;
    let (mut ws, _server) = ui(&a.host).await;

    send(
        &mut ws,
        json!({"type": "subscribe_projects", "subId": "remote", "machine": studio()}),
    )
    .await;
    let frame = next_for(&mut ws, "remote", |v| {
        v["type"] == "projects" || v["type"] == "error"
    })
    .await;
    assert_eq!(frame["type"], "projects", "{frame}");
    assert_eq!(
        project_ids(&frame),
        vec![first.clone()],
        "only peer-b's projects: {frame}"
    );
    assert_eq!(
        frame["projects"][0]["scripts"][0]["command"], "pnpm dev",
        "{frame}"
    );
    assert!(
        a.host.watch_projects().unwrap().borrow().is_empty(),
        "nothing is added here"
    );

    // The same socket's local feed is still this host's own (empty) list.
    send(
        &mut ws,
        json!({"type": "subscribe_projects", "subId": "local"}),
    )
    .await;
    let local = next_for(&mut ws, "local", |v| v["type"] == "projects").await;
    assert!(project_ids(&local).is_empty(), "{local}");

    // A change on the owner reaches the remote feed.
    let second = create_project(&b.host, b.dir.path(), "web", "pnpm web").await;
    let updated = next_for(&mut ws, "remote", |v| {
        v["type"] == "projects" && project_ids(v).len() == 2
    })
    .await;
    assert!(project_ids(&updated).contains(&second), "{updated}");

    // Naming this machine is the local feed.
    send(&mut ws, json!({"type": "subscribe_projects", "subId": "self", "machine": {"nodeId": "peer-a", "name": "A"}})).await;
    let own = next_for(&mut ws, "self", |v| v["type"] == "projects").await;
    assert!(project_ids(&own).is_empty(), "{own}");
}

#[tokio::test]
async fn a_remote_projects_feed_on_an_older_machine_is_refused_before_anything_is_sent() {
    let a = node("peer-a", &[]).await;
    let sent = Arc::new(AtomicBool::new(false));
    a.host.set_peer_dialer(Arc::new(Older {
        capabilities: OLDER_CAPS.to_vec(),
        sent: sent.clone(),
    }));
    let (mut ws, _server) = ui(&a.host).await;
    send(
        &mut ws,
        json!({"type": "subscribe_projects", "subId": "remote", "machine": studio()}),
    )
    .await;
    let frame = next_for(&mut ws, "remote", |v| {
        v["type"] == "error" || v["type"] == "projects"
    })
    .await;
    assert_eq!(frame["type"], "error", "{frame}");
    assert_eq!(frame["code"], "remote_outdated", "{frame}");
    assert!(
        frame["message"].as_str().unwrap().contains("Studio"),
        "{frame}"
    );
    assert!(
        !sent.load(Ordering::SeqCst),
        "nothing reaches an older machine"
    );
}

fn start_local() -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        attachments: None,
        context_records: None,
        machine: None,
        req_id: "r".into(),
        client_request_id: "start".into(),
        kind: ThreadKind::User,
        title: None,
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: None,
        text: Some("hello".into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
    }
}

fn app_request(thread_id: &str, key: &str, machine: Option<MachineRef>) -> ClientFrame {
    let mut frame = json!({"type": "mcp_app_request", "reqId": "r", "clientRequestId": key, "threadId": thread_id,
        "itemId": "item-1", "request": {"op": "tool_info", "name": "show"}});
    if let Some(machine) = machine {
        frame["machine"] = serde_json::to_value(machine).unwrap();
    }
    serde_json::from_value(frame).unwrap()
}

#[tokio::test]
async fn a_remote_thread_s_app_request_is_answered_by_its_own_machine() {
    let a = node("peer-a", &["peer-b"]).await;
    let b = node("peer-b", &["peer-a"]).await;
    let dialer = Loopback::new("peer-a", &[("peer-b", &b)]);
    a.host.set_peer_dialer(dialer.clone());
    let thread = b
        .host
        .command(start_local())
        .await
        .unwrap()
        .thread_id
        .unwrap()
        .to_string();

    // On the owner itself: an honest refusal (no app backend yet), never "not a command frame".
    let local = b
        .host
        .command(app_request(&thread, "own", None))
        .await
        .unwrap_err();
    assert_eq!(local.reason, "not_available", "{local:?}");

    // peer-a does not have the thread: without machine it is not found here.
    let here = a
        .host
        .command(app_request(&thread, "here", None))
        .await
        .unwrap_err();
    assert_eq!(here.reason, "thread_not_found", "{here:?}");

    // With machine it reaches peer-b, which answers for its own thread.
    let there = a
        .host
        .command(app_request(&thread, "there", Some(studio_ref())))
        .await
        .unwrap_err();
    assert_eq!(there.reason, local.reason, "{there:?}");
    assert_eq!(there.message, local.message, "{there:?}");
    assert_eq!(dialer.dialed.lock().unwrap().as_slice(), ["peer-b"]);

    // The owner checks the thread is its own.
    let missing = a
        .host
        .command(app_request("thr_missing", "missing", Some(studio_ref())))
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "thread_not_found", "{missing:?}");

    // The UI socket takes the same route.
    let (mut ws, _server) = ui(&a.host).await;
    ws.send(Message::Text(
        serde_json::to_string(&app_request(&thread, "ws", Some(studio_ref())))
            .unwrap()
            .into(),
    ))
    .await
    .unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let reply = loop {
        let msg = tokio::time::timeout_at(deadline, ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let Message::Text(text) = msg {
            let value: Value = serde_json::from_str(&text).unwrap();
            if value["type"] == "command_result" && value["reqId"] == "r" {
                break value;
            }
        }
    };
    assert_eq!(reply["ok"], false, "{reply}");
    assert_eq!(reply["error"]["reason"], "not_available", "{reply}");
}

#[tokio::test]
async fn a_remote_app_request_to_an_older_machine_is_refused_before_anything_is_sent() {
    let a = node("peer-a", &[]).await;
    let sent = Arc::new(AtomicBool::new(false));
    a.host.set_peer_dialer(Arc::new(Older {
        capabilities: OLDER_CAPS.to_vec(),
        sent: sent.clone(),
    }));
    let err = a
        .host
        .command(app_request("thr_remote", "old", Some(studio_ref())))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "remote_outdated", "{err:?}");
    assert!(err.message.contains("Studio"), "{}", err.message);
    assert!(
        !sent.load(Ordering::SeqCst),
        "nothing reaches an older machine"
    );
}
