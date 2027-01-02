//! Synthetic remote hosts for the real-host mesh observer; not a host specification.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{
    Json, Router,
    routing::{get, post},
};
use futures_util::StreamExt;
use goat2_contracts::{CardCursor, ClientFrame, HostFrame, ThreadCard};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::batch::{Batcher, ChurnSchedule};
use super::metrics::{now_ms, rfc3339_ms};
use super::world::{SplitMix64, World};

const MACHINES: usize = 30;

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Remote {
    node_id: String,
    name: String,
    url: String,
    token: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    ready: bool,
    control_url: String,
    remotes: Vec<Remote>,
}

struct Machine {
    world: World,
    batch: Batcher,
    tx: broadcast::Sender<Vec<ThreadCard>>,
    next_connection: u64,
}

struct Core {
    machines: Vec<Machine>,
    events: Vec<Value>,
    connections: std::collections::HashMap<(usize, u64), tokio::sync::oneshot::Sender<()>>,
}

struct Shared {
    core: Mutex<Core>,
    listeners: AtomicUsize,
    churn_running: AtomicBool,
}

struct ChurnGuard(Arc<Shared>);
impl Drop for ChurnGuard {
    fn drop(&mut self) {
        self.0.churn_running.store(false, Ordering::SeqCst);
    }
}

struct ListenerGuard(Arc<Shared>);
impl Drop for ListenerGuard {
    fn drop(&mut self) {
        self.0.listeners.fetch_sub(1, Ordering::SeqCst);
    }
}

#[derive(Clone)]
struct Endpoint {
    shared: Arc<Shared>,
    machine: usize,
    token: String,
}

fn event(core: &mut Core, machine: usize, kind: &str, fields: Value) {
    let mut entry = json!({"at": now_ms(), "nodeId": format!("mesh30-machine-{:02}", machine + 1), "kind": kind});
    if let (Some(dst), Some(src)) = (entry.as_object_mut(), fields.as_object()) {
        dst.extend(src.clone());
    }
    core.events.push(entry);
}

fn clean(mut card: ThreadCard) -> ThreadCard {
    card.machine = None;
    card
}

fn snapshot(
    world: &World,
    after: Option<&CardCursor>,
    sub_id: &str,
) -> (Vec<HostFrame>, CardCursor) {
    // A remote sends a full snapshot for another epoch without sending a reset.
    let valid = after.filter(|c| c.epoch == *world.epoch());
    let floor = valid.map_or(0, |c| c.card_seq);
    let mut cards: Vec<_> = world
        .cards()
        .iter()
        .filter(|c| c.card_seq > floor)
        .cloned()
        .collect();
    cards.sort_by_key(|c| c.card_seq);
    let cursor = CardCursor::local(world.epoch().clone(), world.card_seq());
    let frames = cards
        .into_iter()
        .map(|card| HostFrame::CardChanged {
            sub_id: sub_id.to_owned(),
            card: Box::new(clean(card)),
        })
        .collect();
    (frames, cursor)
}

fn authorized(headers: &HeaderMap, token: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        == Some(token)
}

async fn upgrade(State(ep): State<Endpoint>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    if !authorized(&headers, &ep.token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    ws.on_upgrade(move |socket| connection(socket, ep))
}

async fn send_frame(socket: &mut WebSocket, frame: &HostFrame) -> bool {
    let text = serde_json::to_string(frame).expect("contract frame serializes");
    socket.send(Message::Text(text.into())).await.is_ok()
}

async fn connection(socket: WebSocket, ep: Endpoint) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let id = {
        let mut core = lock(&ep.shared.core);
        let id = core.machines[ep.machine].next_connection;
        core.machines[ep.machine].next_connection += 1;
        core.connections.insert((ep.machine, id), tx);
        event(&mut core, ep.machine, "open", json!({"connectionId": id}));
        id
    };
    tokio::select! {
        _ = rx => {},
        _ = serve_connection(socket, &ep, id) => {},
    }
    let mut core = lock(&ep.shared.core);
    core.connections.remove(&(ep.machine, id));
    event(&mut core, ep.machine, "close", json!({"connectionId": id}));
}

async fn serve_connection(mut socket: WebSocket, ep: &Endpoint, id: u64) {
    let mut subscription: Option<(String, u64, broadcast::Receiver<Vec<ThreadCard>>)> = None;
    loop {
        tokio::select! {
            input = socket.next() => match input {
                Some(Ok(Message::Text(text))) => {
                    let Ok(frame) = serde_json::from_str::<ClientFrame>(&text) else { break; };
                    match frame {
                        ClientFrame::SubscribeCards { sub_id, after, .. } => {
                            let (frames, cursor, rx) = {
                                let mut core = lock(&ep.shared.core);
                                event(&mut core, ep.machine, "subscribe", json!({"after": after, "subId": sub_id, "connectionId": id}));
                                let m = &core.machines[ep.machine];
                                let (frames, cursor) = snapshot(&m.world, after.as_ref(), &sub_id);
                                (frames, cursor, m.tx.subscribe())
                            };
                            let mut ok = true;
                            for frame in &frames { if !send_frame(&mut socket, frame).await { ok = false; break; } }
                            if !ok { break; }
                            let caught = HostFrame::CardsCaughtUp { sub_id: sub_id.clone(), cursor: cursor.clone(), remotes_truncated: vec![], delta: false, event_log_id: None };
                            if !send_frame(&mut socket, &caught).await { break; }
                            event(&mut lock(&ep.shared.core), ep.machine, "caught_up", json!({"cursor": cursor, "subId": sub_id, "connectionId": id}));
                            subscription = Some((sub_id, cursor.card_seq, rx));
                        }
                        ClientFrame::Unsubscribe { sub_id } => {
                            if subscription.as_ref().is_some_and(|s| s.0 == sub_id) { subscription = None; }
                        }
                        ClientFrame::Pong { .. } => {}
                        _ => break,
                    }
                }
                // Axum replies to protocol ping frames automatically.
                Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                _ => break,
            },
            batch = async { match &mut subscription { Some((_, _, rx)) => rx.recv().await, None => std::future::pending().await } } => {
                let Ok(cards) = batch else { break; };
                if let Some((sub, floor, _)) = &subscription {
                    for card in cards.into_iter().filter(|c| c.card_seq > *floor) {
                        if !send_frame(&mut socket, &HostFrame::CardChanged { sub_id: sub.clone(), card: Box::new(clean(card)) }).await {
                            return;
                        }
                    }
                }
            }
        }
    }
}

async fn ready(State(shared): State<Arc<Shared>>) -> Response {
    let listeners = shared.listeners.load(Ordering::SeqCst);
    let churn = shared.churn_running.load(Ordering::SeqCst);
    let ready = listeners == MACHINES && churn;
    (
        if ready {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        Json(json!({"ready": ready, "listeners": listeners, "churn": churn})),
    )
        .into_response()
}
async fn drop_links(State(shared): State<Arc<Shared>>, Json(body): Json<Value>) -> Response {
    if body.get("target").and_then(Value::as_str) != Some("remotes") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error": "expected target remotes"})),
        )
            .into_response();
    }
    let mut core = lock(&shared.core);
    let connections = std::mem::take(&mut core.connections);
    let count = connections.len();
    for ((machine, id), cancel) in connections {
        event(&mut core, machine, "drop", json!({"connectionId": id}));
        let _ = cancel.send(());
    }
    Json(json!({"dropped": count})).into_response()
}

async fn metrics(State(shared): State<Arc<Shared>>) -> Json<Value> {
    let core = lock(&shared.core);
    let cursors: Vec<_> = core
        .machines
        .iter()
        .enumerate()
        .map(|(i, m)| {
            json!({
                "nodeId": format!("mesh30-machine-{:02}", i + 1),
                "cursor": CardCursor::local(m.world.epoch().clone(), m.world.card_seq()),
            })
        })
        .collect();
    Json(json!({"events": core.events, "machines": cursors}))
}

async fn churn(shared: Arc<Shared>, started: tokio::sync::oneshot::Sender<()>) {
    let _guard = ChurnGuard(shared.clone());
    let mut schedule = ChurnSchedule::new(Instant::now(), Duration::from_secs(1), MACHINES);
    shared.churn_running.store(true, Ordering::SeqCst);
    let _ = started.send(());
    loop {
        let next = {
            let core = lock(&shared.core);
            core.machines
                .iter()
                .filter_map(|m| m.batch.deadline())
                .chain(schedule.next_due())
                .min()
                .unwrap()
        };
        tokio::time::sleep_until(tokio::time::Instant::from_std(next)).await;
        let now = Instant::now();
        let stamp = rfc3339_ms(now_ms());
        let mut core = lock(&shared.core);
        for index in schedule.take_due(now) {
            let m = &mut core.machines[index];
            let changed = m.world.churn_machine(index, &stamp);
            m.batch.add(now, changed);
        }
        for m in &mut core.machines {
            if let Some(indexes) = m.batch.take_due(now) {
                let mut cards: Vec<_> = indexes
                    .into_iter()
                    .map(|i| m.world.card(i).clone())
                    .collect();
                cards.sort_by_key(|card| card.card_seq);
                let _ = m.tx.send(cards);
            }
        }
    }
}

pub async fn start() -> std::io::Result<Ready> {
    let mut listeners = Vec::with_capacity(MACHINES);
    for _ in 0..MACHINES {
        listeners.push(tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?);
    }
    let control = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let control_url = format!("http://{}", control.local_addr()?);
    let stamp = rfc3339_ms(now_ms());
    let machines = (0..MACHINES)
        .map(|i| Machine {
            world: World::for_machine(i, &stamp),
            batch: Batcher::new(Duration::from_millis(16)),
            tx: broadcast::channel(1024).0,
            next_connection: 0,
        })
        .collect();
    let shared = Arc::new(Shared {
        core: Mutex::new(Core {
            machines,
            events: vec![],
            connections: std::collections::HashMap::new(),
        }),
        listeners: AtomicUsize::new(MACHINES),
        churn_running: AtomicBool::new(false),
    });
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
        ^ u64::from(std::process::id());
    let mut rng = SplitMix64::new(seed);
    let mut remotes = Vec::with_capacity(MACHINES);
    for (i, listener) in listeners.into_iter().enumerate() {
        let remote = Remote {
            node_id: format!("mesh30-machine-{:02}", i + 1),
            name: format!("Machine {:02}", i + 1),
            url: format!("ws://{}/ws", listener.local_addr()?),
            token: rng.uuid(),
        };
        let ep = Endpoint {
            shared: shared.clone(),
            machine: i,
            token: remote.token.clone(),
        };
        let app = Router::new().route("/ws", get(upgrade)).with_state(ep);
        let guard = ListenerGuard(shared.clone());
        tokio::spawn(async move {
            let _guard = guard;
            if let Err(error) = axum::serve(listener, app).await {
                eprintln!("remote listener failed: {error}");
            }
        });
        remotes.push(remote);
    }
    let app = Router::new()
        .route("/ready", get(ready))
        .route("/metrics", get(metrics))
        .route("/drop", post(drop_links))
        .with_state(shared.clone());
    tokio::spawn(async move {
        if let Err(error) = axum::serve(control, app).await {
            eprintln!("control listener failed: {error}");
        }
    });
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(churn(shared, tx));
    rx.await.map_err(std::io::Error::other)?;
    Ok(Ready {
        ready: true,
        control_url,
        remotes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::Epoch;

    const NOW: &str = "2026-11-29T12:00:00.000Z";

    #[test]
    fn per_machine_snapshot_and_resume() {
        let mut epochs = std::collections::HashSet::new();
        for i in 0..MACHINES {
            let mut world = World::for_machine(i, NOW);
            assert!(epochs.insert(world.epoch().to_string()));
            let (full, cursor) = snapshot(&world, None, "sub");
            assert_eq!(full.len(), if i < 10 { 334 } else { 333 });
            assert!(full.iter().all(
                |f| matches!(f, HostFrame::CardChanged { card, .. } if card.machine.is_none())
            ));
            let changed = world.churn_machine(i, NOW);
            let expected: std::collections::HashSet<_> = changed
                .iter()
                .map(|&index| world.card(index).id.clone())
                .collect();
            let (frames, current) = snapshot(&world, Some(&cursor), "sub");
            let got: std::collections::HashSet<_> = frames
                .into_iter()
                .map(|f| match f {
                    HostFrame::CardChanged { card, .. } => card.id.clone(),
                    _ => panic!("unexpected frame"),
                })
                .collect();
            assert_eq!(got, expected);
            assert!(current.card_seq > cursor.card_seq);
            let foreign = CardCursor::local(Epoch::new("other"), u64::MAX);
            assert_eq!(snapshot(&world, Some(&foreign), "sub").0.len(), full.len());
        }
    }

    #[test]
    fn bearer_auth_rejects_wrong_or_missing_token() {
        let mut headers = HeaderMap::new();
        assert!(!authorized(&headers, "secret"));
        headers.insert(header::AUTHORIZATION, "Bearer wrong".parse().unwrap());
        assert!(!authorized(&headers, "secret"));
        headers.insert(header::AUTHORIZATION, "Bearer secret".parse().unwrap());
        assert!(authorized(&headers, "secret"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn socket_refuses_wrong_token_and_sends_caught_up() {
        let ready = start().await.unwrap();
        let remote = ready.remotes[0].clone();
        tokio::task::spawn_blocking(move || {
            use tungstenite::client::IntoClientRequest;
            let mut request = remote.url.as_str().into_client_request().unwrap();
            request.headers_mut().insert("Authorization", "Bearer wrong".parse().unwrap());
            assert!(matches!(tungstenite::connect(request), Err(tungstenite::Error::Http(r)) if r.status() == 401));
            let mut request = remote.url.as_str().into_client_request().unwrap();
            request.headers_mut().insert("Authorization", format!("Bearer {}", remote.token).parse().unwrap());
            let (mut socket, _) = tungstenite::connect(request).unwrap();
            if let tungstenite::stream::MaybeTlsStream::Plain(stream) = socket.get_mut() {
                stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            }
            let frame = ClientFrame::SubscribeCards { sub_id: "sub".into(), after: None, include_remote: None, options: None, project_page: None, event_log_id: None };
            socket.send(tungstenite::Message::text(serde_json::to_string(&frame).unwrap())).unwrap();
            let mut count = 0;
            loop {
                let text = socket.read().unwrap().into_text().unwrap();
                match serde_json::from_str::<HostFrame>(&text).unwrap() {
                    HostFrame::CardChanged { card, .. } => { assert!(card.machine.is_none()); count += 1; }
                    HostFrame::CardsCaughtUp { .. } => break,
                    other => panic!("unexpected frame: {other:?}"),
                }
            }
            assert_eq!(count, 334);
        }).await.unwrap();
    }
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn drop_cuts_connection_and_listener_accepts_resume() {
        use std::io::{Read, Write};
        use tungstenite::client::IntoClientRequest;
        let ready = start().await.unwrap();
        let remote = ready.remotes[0].clone();
        tokio::task::spawn_blocking(move || {
            let connect = || {
                let mut request = remote.url.as_str().into_client_request().unwrap();
                request.headers_mut().insert("Authorization", format!("Bearer {}", remote.token).parse().unwrap());
                let (mut socket, _) = tungstenite::connect(request).unwrap();
                if let tungstenite::stream::MaybeTlsStream::Plain(stream) = socket.get_mut() {
                    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                }
                socket
            };
            let mut socket = connect();
            let sub = |after| ClientFrame::SubscribeCards { sub_id: "sub".into(), after, include_remote: None, options: None, project_page: None, event_log_id: None };
            socket.send(tungstenite::Message::text(serde_json::to_string(&sub(None)).unwrap())).unwrap();
            let cursor = loop {
                let frame: HostFrame = serde_json::from_str(&socket.read().unwrap().into_text().unwrap()).unwrap();
                if let HostFrame::CardsCaughtUp { cursor, .. } = frame { break cursor; }
            };
            let addr = ready.control_url.strip_prefix("http://").unwrap();
            let mut http = std::net::TcpStream::connect(addr).unwrap();
            let body = r#"{"target":"remotes"}"#;
            write!(http, "POST /drop HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            let mut response = String::new(); http.read_to_string(&mut response).unwrap();
            assert!(response.starts_with("HTTP/1.1 200"), "{response}");
            if let tungstenite::stream::MaybeTlsStream::Plain(stream) = socket.get_mut() { stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap(); }
            loop { match socket.read() {
                Err(tungstenite::Error::Protocol(tungstenite::error::ProtocolError::ResetWithoutClosingHandshake)) => break,
                Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::ConnectionReset) => break,
                Err(e) => panic!("expected abrupt TCP drop: {e}"),
                Ok(tungstenite::Message::Close(_)) => panic!("unexpected close frame"),
                Ok(_) => {}
            } }
            let mut next = connect();
            next.send(tungstenite::Message::text(serde_json::to_string(&sub(Some(cursor.clone()))).unwrap())).unwrap();
            loop {
                let frame: HostFrame = serde_json::from_str(&next.read().unwrap().into_text().unwrap()).unwrap();
                if matches!(frame, HostFrame::CardsCaughtUp { .. }) { break; }
            }
            let mut http = std::net::TcpStream::connect(addr).unwrap();
            write!(http, "GET /metrics HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").unwrap();
            let mut response = String::new(); http.read_to_string(&mut response).unwrap();
            let body = response.split_once("\r\n\r\n").unwrap().1;
            let metrics: Value = serde_json::from_str(body).unwrap();
            let events = metrics["events"].as_array().unwrap();
            let drop_index = events.iter().position(|e| e["kind"] == "drop" && e["nodeId"] == remote.node_id).unwrap();
            assert!(events[drop_index+1..].iter().any(|e| e["kind"] == "subscribe" && e["nodeId"] == remote.node_id && e["after"] == json!(cursor)));
            let drop_id = events[drop_index]["connectionId"].as_u64().unwrap();
            let original = events.iter().find(|e| e["kind"] == "caught_up" && e["nodeId"] == remote.node_id).unwrap();
            assert_eq!(original["connectionId"], json!(drop_id));
            let next = events[drop_index+1..].iter().find(|e| e["kind"] == "open" && e["nodeId"] == remote.node_id).unwrap();
            let next_id = next["connectionId"].as_u64().unwrap();
            assert_eq!(next_id, drop_id + 1);
            assert!(events[drop_index+1..].iter().any(|e| e["kind"] == "subscribe" && e["nodeId"] == remote.node_id && e["connectionId"] == next_id && e["after"] == json!(cursor)));
        }).await.unwrap();
    }
}
