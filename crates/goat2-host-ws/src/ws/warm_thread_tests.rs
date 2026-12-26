//! How long a taker waits on the pool when its spare or its dial is stuck. In memory, on a paused clock.
use super::*;
use crate::mcp::remote_dispatch::{OpenedPeerStream, RemoteDialError};
use crate::ws::peer::{MESH_MIN_PROTOCOL, MESH_PROTOCOL, peer_io};
use goat2_contracts::{HostFrame, MeshHello};
use serde_json::{Value, json};
use std::collections::VecDeque;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::sleep;

/// What one dial of the machine comes to.
#[derive(Debug, Clone, Copy)]
enum Dial {
    /// A stream after this long. Its owner reads all the time.
    Takes(Duration),
    /// It never ends.
    Hangs,
    /// A stream after [DIAL]. Its owner pings and then reads nothing until [Machine::reads], so the answer to the ping
    /// does not fit on the way.
    Stuck,
}

const DIAL: Duration = Duration::from_secs(1);
/// When the pool gives a dial up.
const DIAL_LIMIT: Duration = Duration::from_secs(10);
/// What the paused clock may add to a step that waits for nothing.
const AT_ONCE: Duration = Duration::from_millis(50);

/// The pool is shared by all tests of this process and keeps [MAX_WARM] machines: these tests hold one at a time.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Machine {
    dials: Mutex<VecDeque<Dial>>,
    dialed: Mutex<usize>,
    reads: watch::Sender<bool>,
    /// The texts the owner of a [Dial::Stuck] stream read.
    read: mpsc::UnboundedSender<String>,
}

#[async_trait::async_trait]
impl PeerDialer for Machine {
    fn resolve_ui_device(&self, _: &str) -> Option<String> {
        Some("node-b".into())
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        let number = {
            let mut dialed = self.dialed.lock().unwrap();
            *dialed += 1;
            *dialed
        };
        let dial = self.dials.lock().unwrap().pop_front();
        let takes = match dial {
            Some(Dial::Takes(takes)) => takes,
            Some(Dial::Stuck) => DIAL,
            Some(Dial::Hangs) | None => return std::future::pending().await,
        };
        // discipline-allow: test-fixed-sleep the clock is paused, so no real time passes
        sleep(takes).await;
        let (client, server) = tokio::io::duplex(1 << 10);
        let stuck = matches!(dial, Some(Dial::Stuck));
        let stuck = stuck.then(|| (self.reads.subscribe(), self.read.clone()));
        tokio::spawn(serve(server, number, stuck));
        Ok(OpenedPeerStream {
            stream: peer_io(Vec::new(), client),
            peer_node_id: "node-b".into(),
            peer_name: "B".into(),
            expect_device: Some(host.to_owned()),
        })
    }
}

async fn serve(
    stream: tokio::io::DuplexStream,
    number: usize,
    stuck: Option<(watch::Receiver<bool>, mpsc::UnboundedSender<String>)>,
) {
    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
    let hello = HostFrame::MeshHello {
        hello: MeshHello {
            protocol_version: MESH_PROTOCOL,
            min_protocol_version: MESH_MIN_PROTOCOL,
            capabilities: vec![MESH_CAP_UI_THREAD_VIEW.into()],
            host_version: number.to_string(),
        },
        machine: machine(),
    };
    let hello = serde_json::to_string(&hello).unwrap();
    ws.send(Message::Text(hello.into())).await.unwrap();
    let mut read = None;
    if let Some((mut reads, texts)) = stuck {
        let ping = json!({"type": "ping", "at": "x".repeat(1 << 13)}).to_string();
        ws.send(Message::Text(ping.into())).await.unwrap();
        let _ = reads.wait_for(|reads| *reads).await;
        read = Some(texts);
    }
    while let Some(Ok(message)) = ws.next().await {
        if let (Some(read), Message::Text(text)) = (&read, message) {
            let _ = read.send(text.to_string());
        }
    }
}

fn machine() -> MachineRef {
    serde_json::from_value(json!({"nodeId": "device-b", "name": "B"})).unwrap()
}

/// One machine that a UI connection shows from now on.
struct Shown {
    machine: Arc<Machine>,
    dialer: Arc<dyn PeerDialer>,
    conn: u64,
    read: mpsc::UnboundedReceiver<String>,
    _alone: tokio::sync::MutexGuard<'static, ()>,
}

impl Shown {
    async fn new(dials: &[Dial]) -> Self {
        let alone = ONE_AT_A_TIME.lock().await;
        let (texts, read) = mpsc::unbounded_channel();
        let machine = Arc::new(Machine {
            dials: Mutex::new(dials.iter().copied().collect()),
            dialed: Mutex::new(0),
            reads: watch::channel(false).0,
            read: texts,
        });
        let dialer: Arc<dyn PeerDialer> = machine.clone();
        // The pool is shared with the other tests of this process, and a connection that closes there lets go of its id.
        let conn = crate::ws::next_live_view_conn_id();
        hold(&dialer, conn, &self::machine(), true);
        Self {
            machine,
            dialer,
            conn,
            read,
            _alone: alone,
        }
    }

    /// Takes from the pool: the number of the dial the stream came from, the stream, and how long it took.
    async fn take(&self) -> (Option<usize>, Option<CapableStream>, Duration) {
        let start = Instant::now();
        let stream = take(&self.dialer, &machine()).await;
        let number = stream
            .as_ref()
            .map(|s| s.hello.hello.host_version.parse().unwrap());
        (number, stream, start.elapsed())
    }

    /// A take that runs beside the test.
    fn taking(&self) -> JoinHandle<bool> {
        let dialer = self.dialer.clone();
        tokio::spawn(async move { take(&dialer, &machine()).await.is_some() })
    }

    fn dialed(&self) -> usize {
        *self.machine.dialed.lock().unwrap()
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        hold(&self.dialer, self.conn, &machine(), false);
    }
}

async fn wait(time: Duration) {
    // discipline-allow: test-fixed-sleep the clock is paused, so no real time passes
    sleep(time).await;
}

/// The path of the spare went away while its keeper answered a ping: the write does not end, and a click got the spare
/// only after the 10 s of that write.
#[tokio::test(start_paused = true)]
async fn a_spare_stuck_in_its_pong_is_handed_out_at_once() {
    let mut shown = Shown::new(&[Dial::Stuck, Dial::Takes(DIAL)]).await;
    wait(DIAL * 2).await;
    let (number, stream, took) = shown.take().await;
    assert_eq!(number, Some(1));
    assert!(took < AT_ONCE, "{took:?}");
    // The owner reads again: it gets the whole pong first, then what the taker sent.
    shown.machine.reads.send_replace(true);
    let mut stream = stream.unwrap();
    let request = Message::Text("request".into());
    stream.socket.send(request).await.unwrap();
    let pong: Value = serde_json::from_str(&shown.read.recv().await.unwrap()).unwrap();
    assert_eq!(pong["type"], "pong");
    assert_eq!(pong["at"].as_str().unwrap().len(), 1 << 13);
    assert_eq!(shown.read.recv().await.unwrap(), "request");
}

#[tokio::test(start_paused = true)]
async fn a_dial_that_hangs_gets_a_second_one_beside_it_two_seconds_after_it_began() {
    let shown = Shown::new(&[Dial::Hangs, Dial::Takes(DIAL)]).await;
    wait(Duration::from_millis(500)).await;
    let (number, _, took) = shown.take().await;
    assert_eq!(number, Some(2));
    assert!(
        took <= Duration::from_millis(1_500) + DIAL + AT_ONCE,
        "{took:?}"
    );
}

/// The open of a thread takes a second time 750 ms after its spare stayed silent (remote_thread.rs). Its own dial then
/// still starts 2 s after the click, which leaves time for it before a phone shows its banner at 4 s.
#[tokio::test(start_paused = true)]
async fn a_silent_spare_and_a_dial_that_hangs_do_not_add_up() {
    let shown = Shown::new(&[Dial::Takes(DIAL), Dial::Hangs, Dial::Takes(DIAL)]).await;
    wait(DIAL * 2).await;
    let click = Instant::now();
    assert_eq!(shown.take().await.0, Some(1));
    wait(Duration::from_millis(750)).await;
    assert_eq!(shown.take().await.0, Some(3));
    let took = click.elapsed();
    assert!(took <= Duration::from_secs(2) + DIAL + AT_ONCE, "{took:?}");
}

/// A cold relay dial takes 3 s and more on a healthy machine. What it has done by the 2 s mark is not thrown away, with
/// or without a silent spare before it.
#[tokio::test(start_paused = true)]
async fn a_slow_dial_that_arrives_is_used() {
    let slow = Duration::from_millis(3_200);
    let shown = Shown::new(&[Dial::Takes(slow); 6]).await;
    let (number, _, took) = shown.take().await;
    assert_eq!(number, Some(1));
    assert!(took <= slow + AT_ONCE, "{took:?}");
    // The spare after it is ready; it is taken and stays silent.
    wait(slow * 2).await;
    let (dialed, click) = (shown.dialed(), Instant::now());
    let spare = shown.take().await.0;
    assert_eq!(spare, Some(dialed));
    wait(Duration::from_millis(750)).await;
    assert_eq!(shown.take().await.0, Some(dialed + 1));
    let took = click.elapsed();
    assert!(took <= slow + AT_ONCE, "{took:?}");
}

/// The pool's dial goes on when the taker's own was faster, and the next open finds its stream.
#[tokio::test(start_paused = true)]
async fn a_dial_that_lost_the_race_becomes_the_spare() {
    let shown = Shown::new(&[Dial::Takes(DIAL * 4), Dial::Takes(DIAL)]).await;
    let (number, _, took) = shown.take().await;
    assert_eq!(number, Some(2));
    assert!(took <= DIAL * 3 + AT_ONCE, "{took:?}");
    wait(DIAL * 2).await;
    assert_eq!(shown.dialed(), 2);
    let (number, _, took) = shown.take().await;
    assert_eq!(number, Some(1));
    assert!(took < AT_ONCE, "{took:?}");
}

/// The second dial ends with the first one's limit, so a machine that is gone is reported no later than before.
#[tokio::test(start_paused = true)]
async fn two_dials_that_hang_end_together() {
    let shown = Shown::new(&[]).await;
    let (number, _, took) = shown.take().await;
    assert_eq!(number, None);
    assert!(took <= DIAL_LIMIT + AT_ONCE, "{took:?}");
}

/// One dial serves one open. The other one used to wait for its end and dialed only then.
#[tokio::test(start_paused = true)]
async fn a_second_taker_does_not_queue_on_the_dial_of_the_first() {
    let shown = Shown::new(&[Dial::Takes(DIAL)]).await;
    let first = shown.taking();
    wait(Duration::from_millis(100)).await;
    let (number, _, took) = shown.take().await;
    assert_eq!(number, None);
    assert!(took < AT_ONCE, "{took:?}");
    assert!(first.await.unwrap(), "the first one got the stream");
}

/// The person moved on to another thread while the first one was opening.
#[tokio::test(start_paused = true)]
async fn a_taker_that_left_does_not_keep_the_dial_from_the_next() {
    let shown = Shown::new(&[Dial::Takes(DIAL)]).await;
    let left = shown.taking();
    wait(Duration::from_millis(100)).await;
    left.abort();
    assert!(left.await.unwrap_err().is_cancelled());
    let (number, _, took) = shown.take().await;
    assert_eq!(number, Some(1));
    assert!(took <= DIAL, "{took:?}");
}

/// remote_thread.rs relies on it: the dial that replaces a silent spare began when that spare was taken.
#[tokio::test(start_paused = true)]
async fn taking_the_spare_starts_the_next_dial_at_once() {
    let shown = Shown::new(&[Dial::Takes(DIAL), Dial::Takes(DIAL)]).await;
    wait(DIAL * 2).await;
    assert_eq!(shown.dialed(), 1);
    assert_eq!(shown.take().await.0, Some(1));
    let (number, _, took) = shown.take().await;
    assert_eq!(number, Some(2));
    assert!(took <= DIAL + AT_ONCE, "{took:?}");
}
