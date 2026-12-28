//! What a dead or a slow spare costs the person who opens a thread of another machine. In memory, on a paused clock.
use super::*;
use crate::mcp::remote_dispatch::{OpenedPeerStream, PeerDialer, RemoteDialError};
use crate::ws::peer::{MESH_MIN_PROTOCOL, MESH_PROTOCOL, peer_io};
use goat2_contracts::{HostFrame, MeshHello};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Mutex;
use tokio::time::Instant;

/// How a stream's owner behaves after its hello.
#[derive(Debug, Clone, Copy)]
enum Owner {
    /// The path is gone: the stream stays open and carries nothing more.
    Dead,
    /// Its stream ends as soon as something is asked.
    Ends,
    /// Answers a subscription after this long, and WebSocket pings at once.
    Answers(Duration),
    /// Answers after this long and reads nothing until then, so no ping is answered either.
    Deaf(Duration),
}

/// Dials the listed owners in turn, then none; each dial takes [DIAL].
struct Dialer {
    owners: Mutex<VecDeque<Owner>>,
}

const DIAL: Duration = Duration::from_secs(1);

#[async_trait::async_trait]
impl PeerDialer for Dialer {
    fn resolve_ui_device(&self, _: &str) -> Option<String> {
        Some("node-b".into())
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let owner = self.owners.lock().unwrap().pop_front();
        // discipline-allow: test-fixed-sleep the clock is paused, so no real time passes
        tokio::time::sleep(DIAL).await;
        let owner = owner.ok_or_else(|| RemoteDialError::Unreachable("gone".into()))?;
        let (client, server) = tokio::io::duplex(1 << 16);
        tokio::spawn(serve(owner, server));
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "node-b".into(),
            peer_name: "B".into(),
            expect_device: Some(host.to_owned()),
        })
    }
}

async fn serve(owner: Owner, stream: tokio::io::DuplexStream) {
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    let hello = HostFrame::MeshHello {
        hello: MeshHello {
            protocol_version: MESH_PROTOCOL,
            min_protocol_version: MESH_MIN_PROTOCOL,
            capabilities: vec![MESH_CAP_UI_THREAD_VIEW.into()],
            host_version: "test".into(),
        },
        machine: machine(),
    };
    let hello = serde_json::to_string(&hello).unwrap();
    ws.send(Message::Text(hello.into())).await.unwrap();
    let answer = json!({"type":"thread_caught_up","subId":"s","threadId":"t","cursor":{"epoch":"e","seq":1}});
    let mut due = None;
    match owner {
        Owner::Dead => return std::future::pending().await,
        Owner::Ends => {
            let _ = ws.next().await;
            return;
        }
        Owner::Deaf(wait) => {
            // discipline-allow: test-fixed-sleep the clock is paused, so no real time passes
            tokio::time::sleep(DIAL + wait).await;
            let _ = ws.send(Message::Text(answer.to_string().into())).await;
        }
        Owner::Answers(wait) => loop {
            tokio::select! {
                message = ws.next() => match message {
                    Some(Ok(Message::Text(text))) if text.contains("subscribe_thread") => due = Some(Instant::now() + wait),
                    Some(Ok(_)) => {}
                    _ => return,
                },
                () = tokio::time::sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                    due = None;
                    let _ = ws.send(Message::Text(answer.to_string().into())).await;
                }
            }
        },
    }
    while let Some(Ok(_)) = ws.next().await {}
}

fn machine() -> MachineRef {
    serde_json::from_value(json!({"nodeId":"device-b","name":"B"})).unwrap()
}

/// Opens a thread on a machine whose spare is ready: the first frame the person gets, after how long, and the owners
/// left to dial.
async fn open(owners: &[Owner]) -> (Value, Duration, usize) {
    let fake = Arc::new(Dialer {
        owners: Mutex::new(owners.iter().copied().collect()),
    });
    let dialer: Arc<dyn PeerDialer> = fake.clone();
    // The pool is shared with the other tests of this process, and a connection that closes there lets go of its id.
    let conn = crate::ws::next_live_view_conn_id();
    warm_thread::hold(&dialer, conn, &machine(), true);
    // discipline-allow: test-fixed-sleep the clock is paused, so no real time passes
    tokio::time::sleep(DIAL * 2).await;
    let (queue, mut frames) = mpsc::unbounded_channel();
    let frame: ClientFrame = serde_json::from_value(
        json!({"type":"subscribe_thread","subId":"s","threadId":"t","machine":machine()}),
    )
    .unwrap();
    let suggestions = prompt_suggestion::Relayed::new(
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1,
        &frame,
    );
    let start = Instant::now();
    let forward = tokio::spawn(forward_through(
        dialer.clone(),
        Tx::new(queue, 1 << 20),
        machine(),
        frame,
        None,
        None,
        Vec::new(),
        suggestions,
    ));
    let first = frames.recv().await.unwrap().into_text();
    let took = start.elapsed();
    // Longer than a silent spare would have.
    // discipline-allow: test-fixed-sleep the clock is paused, so no real time passes
    tokio::time::sleep(DIAL * 2).await;
    forward.abort();
    warm_thread::hold(&dialer, conn, &machine(), false);
    let left = fake.owners.lock().unwrap().len();
    (serde_json::from_str(&first).unwrap(), took, left)
}

const NOW: Duration = Duration::ZERO;

/// The banner of a phone comes after 4 s. The next spare is dialed as the dead one is taken, so the open waits for the
/// rest of that dial only.
#[tokio::test(start_paused = true)]
async fn a_dead_spare_costs_one_dial() {
    let (first, took, _) = open(&[Owner::Dead, Owner::Answers(NOW), Owner::Dead]).await;
    assert_eq!(first["type"], "thread_caught_up", "{first}");
    assert!(took <= DIAL + Duration::from_millis(50), "{took:?}");
}

#[tokio::test(start_paused = true)]
async fn a_spare_that_answers_is_not_replaced() {
    let owners = [Owner::Answers(NOW), Owner::Dead, Owner::Dead];
    let (first, took, left) = open(&owners).await;
    assert_eq!(first["type"], "thread_caught_up", "{first}");
    assert!(took < Duration::from_millis(50), "{took:?}");
    assert_eq!(left, 1, "only the next spare was dialed");
}

/// The owner reads a large thread for a while. The spare works, so its answer is waited for.
#[tokio::test(start_paused = true)]
async fn a_slow_owner_that_answers_pings_keeps_the_spare() {
    let slow = Duration::from_secs(4);
    let owners = [Owner::Answers(slow), Owner::Answers(slow), Owner::Dead];
    let (first, took, left) = open(&owners).await;
    assert_eq!(first["type"], "thread_caught_up", "{first}");
    assert!(
        took >= slow && took < slow + Duration::from_millis(50),
        "{took:?}"
    );
    assert_eq!(left, 1, "no stream was dialed for it");
}

/// The replacement does not arrive, and the spare answers after all.
#[tokio::test(start_paused = true)]
async fn a_spare_without_a_replacement_still_has_its_whole_wait() {
    let (first, took, _) = open(&[Owner::Deaf(Duration::from_secs(4))]).await;
    assert_eq!(first["type"], "thread_caught_up", "{first}");
    assert!(took < SPARE_ANSWER_WAIT, "{took:?}");
}

#[tokio::test(start_paused = true)]
async fn a_dead_spare_of_a_machine_that_is_gone_ends_in_unreachable() {
    let (first, took, _) = open(&[Owner::Dead]).await;
    assert_eq!(first["code"], "remote_unreachable", "{first}");
    assert!(
        took <= SPARE_ANSWER_WAIT + DIAL + Duration::from_millis(50),
        "{took:?}"
    );
}

/// The network changed again: the replacement ends before it answered, and one more stream is dialed.
#[tokio::test(start_paused = true)]
async fn a_replacement_that_ends_is_not_the_end_of_the_open() {
    let owners = [Owner::Dead, Owner::Ends, Owner::Dead, Owner::Answers(NOW)];
    let (first, took, _) = open(&owners).await;
    assert_eq!(first["type"], "thread_caught_up", "{first}");
    assert!(took <= DIAL * 2 + Duration::from_millis(50), "{took:?}");
}
