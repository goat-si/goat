//! Read-only thread subscriptions forwarded over authenticated, bound Pen peers.
use super::peer_open::{CapableStream, OpenRefusal, open_capable};
use super::remote_thread_promote::{
    CATCH_UP_WAIT, Candidate, CandidateEvent, CatchingUp, MAX_BUFFERED_BYTES, MAX_BUFFERED_FRAMES,
    Promoter, SessionBinding, adopt_epoch, drop_seen_lines, relayed,
};
use super::{Tx, WsHost, error, send, warm_thread};
use crate::mcp::remote_dispatch::PeerDialer;
use crate::ws::peer::{
    MESH_CAP_UI_THREAD_CHILD_MACHINES, MESH_CAP_UI_THREAD_FIND,
    MESH_CAP_UI_THREAD_HISTORY_BACKFILL, MESH_CAP_UI_THREAD_VIEW, PEER_THREAD_PATH,
};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, ItemId, MachineRef, ThreadCursor};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

pub(super) fn is_remote(host: &dyn WsHost, machine: Option<&MachineRef>) -> bool {
    machine.is_some_and(|m| {
        host.this_machine()
            .is_none_or(|local| local.node_id != m.node_id)
    })
}

/// `machine` when it names a machine other than this one ([is_remote]): the machine to forward to.
pub(super) fn remote_machine(host: &dyn WsHost, machine: Option<MachineRef>) -> Option<MachineRef> {
    machine.filter(|m| is_remote(host, Some(m)))
}

async fn write(socket: &mut WebSocketStream<crate::ws::peer::PeerIo>, text: String) -> bool {
    matches!(
        tokio::time::timeout(
            Duration::from_secs(10),
            socket.send(Message::Text(text.into()))
        )
        .await,
        Ok(Ok(()))
    )
}

async fn ping(socket: &mut WebSocketStream<crate::ws::peer::PeerIo>) -> bool {
    let sent = socket.send(Message::Ping(Default::default()));
    matches!(
        tokio::time::timeout(Duration::from_secs(10), sent).await,
        Ok(Ok(()))
    )
}

pub(super) async fn forward(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    frame: ClientFrame,
    resync: Option<mpsc::UnboundedReceiver<ItemId>>,
) {
    // A thread subscription is a person viewing the thread: the machines it started children on
    // keep a card link on this host while it is open (the owner links them only on its own host).
    let view = matches!(frame, ClientFrame::SubscribeThread { .. })
        .then(|| host.open_remote_thread_view())
        .flatten();
    // The machines this host could link: the owner answers only with those (at most 64).
    let devices = if view.is_some() {
        host.mesh_bound_devices()
    } else {
        Vec::new()
    };
    if let Some(cards) = host.remote_cards() {
        let thread_id = match &frame {
            ClientFrame::SubscribeThread { thread_id, .. }
            | ClientFrame::ReadPage { thread_id, .. }
            | ClientFrame::HistoryBackfill { thread_id, .. }
            | ClientFrame::FindInThread { thread_id, .. } => thread_id,
            _ => return,
        };
        cards.pin_thread(&machine.node_id, thread_id.clone());
    }
    let Some(dialer) = host.peer_dialer() else {
        let Some((sub, req, ..)) = asked(&frame) else {
            return;
        };
        let message = format!("{} is offline or unreachable", machine.name);
        error(&tx.unbounded(), sub, req, "remote_unreachable", message);
        return;
    };
    forward_through(dialer, tx, machine, frame, resync, view, devices).await;
}

/// The subscription, the request, the thread and the frame that answers the request; None for any other frame.
type Asked = (Option<String>, Option<String>, String, Option<&'static str>);

fn asked(frame: &ClientFrame) -> Option<Asked> {
    Some(match frame {
        ClientFrame::SubscribeThread {
            sub_id, thread_id, ..
        } => (Some(sub_id.clone()), None, thread_id.to_string(), None),
        ClientFrame::ReadPage {
            req_id, thread_id, ..
        } => (
            None,
            Some(req_id.clone()),
            thread_id.to_string(),
            Some("page"),
        ),
        ClientFrame::HistoryBackfill {
            req_id, thread_id, ..
        } => (
            None,
            Some(req_id.clone()),
            thread_id.to_string(),
            Some("history_backfill"),
        ),
        ClientFrame::FindInThread {
            req_id, thread_id, ..
        } => (
            None,
            Some(req_id.clone()),
            thread_id.to_string(),
            Some("thread_find_matches"),
        ),
        _ => return None,
    })
}

/// [forward] once the host said how to reach the machine.
async fn forward_through(
    dialer: Arc<dyn PeerDialer>,
    tx: Tx,
    machine: MachineRef,
    frame: ClientFrame,
    mut resync: Option<mpsc::UnboundedReceiver<ItemId>>,
    view: Option<Box<dyn crate::api::RemoteThreadView>>,
    devices: Vec<String>,
) {
    let Some((sub, req, thread, expected_reply)) = asked(&frame) else {
        return;
    };
    let fail = |code: &str, message: String| {
        error(&tx.unbounded(), sub.clone(), req.clone(), code, message)
    };
    let offline = || format!("{} is offline or unreachable", machine.name);
    let Ok(mut encoded) = serde_json::to_string(&frame) else {
        fail("remote_unreachable", offline());
        return;
    };
    let want = Want {
        sub: sub.as_deref(),
        req: req.as_deref(),
        thread: &thread,
        expected_reply,
    };
    // Where a dropped subscription picks up again: the cursor it subscribed with, moved on by what the owner relayed.
    let mut resume = Resume::new(&frame);
    let mut redials = Redials::default();
    // A warm stream first (one round trip to the owner, warm_thread.rs). One that turns out dead before the owner
    // answered is replaced by a fresh stream.
    let mut spare = warm_thread::take(&dialer, &machine).await;
    let mut replacement = None;
    // P15-9: a subscription follows the machine's direct path (a page request is too short to move).
    let mut promoter = if sub.is_some() {
        Promoter::new(dialer.clone(), machine.clone())
    } else {
        None
    };
    loop {
        let from_spare = spare.is_some();
        let from_pool = from_spare || replacement.is_some();
        let redialing = redials.failed > 0;
        let opened = match spare.take().or_else(|| replacement.take()) {
            Some(opened) => opened,
            // One dial: the thread stream's own hello says whether the owner serves thread views.
            None => match tokio::time::timeout(
                Duration::from_secs(10),
                open_capable(
                    &*dialer,
                    &machine,
                    PEER_THREAD_PATH,
                    MESH_CAP_UI_THREAD_VIEW,
                ),
            )
            .await
            {
                Ok(Ok(opened)) => opened,
                Ok(Err(OpenRefusal::Outdated)) => {
                    fail(
                        "remote_outdated",
                        format!(
                            "{} runs an older GOAT 2; update it to open its threads",
                            machine.name
                        ),
                    );
                    return;
                }
                _ => {
                    let Some(wait) = redialing.then(|| redials.next_wait()).flatten() else {
                        fail("remote_unreachable", offline());
                        return;
                    };
                    tokio::time::sleep(wait).await;
                    continue;
                }
            },
        };
        let up = tokio::time::Instant::now();
        let heard = AtomicBool::new(false);
        let relayed = tokio::select! {
            biased;
            relayed = relay(
                &tx,
                opened,
                &frame,
                &encoded,
                &want,
                &mut resync,
                from_spare,
                &heard,
                view.as_deref(),
                &devices,
                &mut resume,
                promoter.as_mut(),
            ) => relayed,
            // Nothing was relayed from a spare that never spoke, so ending it here loses nothing.
            stream = replace_silent_spare(&dialer, &machine, &heard), if from_spare => {
                tracing::info!(machine = %machine.node_id, "a warm thread stream was silent: a fresh one takes its place");
                replacement = Some(stream);
                continue;
            }
        };
        match relayed {
            Relayed::Ended => return,
            // Each comes once, and then a stream is dialed here.
            Relayed::Lost {
                answered: false, ..
            } if from_pool => continue,
            // A subscription the owner was serving lost its stream (a Pen path change, a relay or sleep drop, an
            // idle close): the machine is usually still there, so dial it again and resubscribe after the last line
            // relayed (the owner's own Again::Resume does the same on one stream). Only when every re-dial fails
            // does the viewer hear that the machine is offline.
            Relayed::Lost {
                answered,
                caught_up,
            } if sub.is_some() && (answered || redialing) => {
                if caught_up {
                    redials.caught_up(up.elapsed());
                }
                let Some(wait) = redials.next_wait() else {
                    fail("remote_unreachable", offline());
                    return;
                };
                let Ok(again) = serde_json::to_string(&resume.frame(&frame)) else {
                    fail("remote_unreachable", offline());
                    return;
                };
                encoded = again;
                tokio::time::sleep(wait).await;
            }
            Relayed::Lost { .. } => {
                fail("remote_unreachable", offline());
                return;
            }
        }
    }
}

/// The waits before each re-dial of a subscription whose stream was lost after the owner answered: a
/// transient drop heals in the first ones; a machine that stays away is reported offline after the last.
pub(super) const REDIAL_BACKOFF: [Duration; 3] = [
    Duration::from_millis(250),
    Duration::from_secs(1),
    Duration::from_secs(3),
];

/// A stream that served this long worked: the short ones before it no longer slow the next re-dial.
const STREAM_STABLE: Duration = Duration::from_secs(30);

/// The re-dials of one subscription.
#[derive(Default)]
struct Redials {
    /// Re-dials since a stream last caught up: past [REDIAL_BACKOFF] the machine is reported offline.
    failed: usize,
    /// Streams in a row that caught up and dropped before [STREAM_STABLE]. They set only the wait: a
    /// machine that answers is never reported offline for them.
    short: u32,
}

impl Redials {
    /// A stream that caught up was lost after `lived`.
    fn caught_up(&mut self, lived: Duration) {
        self.failed = 0;
        self.short = if lived >= STREAM_STABLE {
            0
        } else {
            self.short.saturating_add(1)
        };
    }

    /// The wait before the next re-dial, up to a quarter longer at random so views that dropped together do not
    /// dial together; None when the re-dials are used up.
    fn next_wait(&mut self) -> Option<Duration> {
        let failed = *REDIAL_BACKOFF.get(self.failed)?;
        self.failed += 1;
        let doublings = self.short.saturating_sub(1).min(16);
        let short = REDIAL_BACKOFF[2].min(REDIAL_BACKOFF[0] * 2u32.pow(doublings));
        Some(failed.max(short).mul_f64(rand::random_range(1.0..=1.25)))
    }
}

/// The position a relayed subscription resumes from on a fresh stream.
struct Resume {
    /// The last line the viewer was sent, in the epoch the owner last caught up in; None: subscribe without a
    /// cursor (a fresh view, or one the owner reset).
    cursor: Option<ThreadCursor>,
}

impl Resume {
    fn new(frame: &ClientFrame) -> Self {
        let cursor = match frame {
            ClientFrame::SubscribeThread { after, .. } => after.clone(),
            _ => None,
        };
        Self { cursor }
    }

    /// Moves the resume point past one relayed owner frame.
    fn note(&mut self, kind: &str, frame: &serde_json::Value) {
        match kind {
            "thread_reset" => self.cursor = None,
            "thread_caught_up" => {
                if let Some(cursor) = frame
                    .get("cursor")
                    .and_then(|c| serde_json::from_value::<ThreadCursor>(c.clone()).ok())
                {
                    self.advance(Some(cursor.epoch.clone()), cursor.seq);
                }
            }
            "thread_event" => {
                if let Some(seq) = frame.pointer("/line/seq").and_then(|v| v.as_u64()) {
                    self.advance(None, seq);
                }
            }
            "thread_event_batch" => {
                let seqs = frame.get("lines").and_then(|v| v.as_array());
                for seq in seqs
                    .into_iter()
                    .flatten()
                    .filter_map(|l| l.get("seq")?.as_u64())
                {
                    self.advance(None, seq);
                }
            }
            _ => {}
        }
    }

    /// A line or a caught-up cursor: lines move only a cursor whose epoch is known (they belong to it until the
    /// owner resets); a caught-up cursor names its epoch.
    fn advance(&mut self, epoch: Option<goat2_contracts::Epoch>, seq: u64) {
        match (&mut self.cursor, epoch) {
            (Some(cursor), Some(epoch)) if cursor.epoch != epoch => {
                *cursor = ThreadCursor { epoch, seq };
            }
            (Some(cursor), _) => cursor.seq = cursor.seq.max(seq),
            (None, Some(epoch)) => self.cursor = Some(ThreadCursor { epoch, seq }),
            (None, None) => {}
        }
    }

    /// The subscription again, after the resume point.
    fn frame(&self, original: &ClientFrame) -> ClientFrame {
        let mut frame = original.clone();
        if let ClientFrame::SubscribeThread { after, .. } = &mut frame {
            after.clone_from(&self.cursor);
        }
        frame
    }
}

/// Which owner frames belong to this forward.
struct Want<'a> {
    sub: Option<&'a str>,
    req: Option<&'a str>,
    thread: &'a str,
    expected_reply: Option<&'static str>,
}

enum Relayed {
    /// The page arrived, or the owner ended the subscription.
    Ended,
    /// The stream failed; answered: after the owner had sent a frame for this request; caught_up: after the
    /// owner's thread_caught_up on this stream.
    Lost { answered: bool, caught_up: bool },
}

/// A spare whose owner does not answer within this is replaced by a fresh stream (a healthy owner answers in about
/// 0.3 s over the relay).
const SPARE_ANSWER_WAIT: Duration = Duration::from_secs(5);
/// A spare that gave no sign of life for this long after the request may be dead (its path went away and no end
/// said so): a fresh stream is readied beside it. The ping sent with the request tells it from an owner that is
/// only slow to read the thread.
const SPARE_SILENT_WAIT: Duration = Duration::from_millis(750);

/// Resolves with an open stream once a taken spare was silent for [SPARE_SILENT_WAIT] and still is; never when it
/// spoke or nothing else opens. The pool began to dial the next spare when this one was taken, so usually only the
/// rest of that dial is waited for.
async fn replace_silent_spare(
    dialer: &Arc<dyn PeerDialer>,
    machine: &MachineRef,
    heard: &AtomicBool,
) -> CapableStream {
    tokio::time::sleep(SPARE_SILENT_WAIT).await;
    if !heard.load(Ordering::SeqCst) {
        let stream = match warm_thread::take(dialer, machine).await {
            Some(stream) => Some(stream),
            None => tokio::time::timeout(
                Duration::from_secs(10),
                open_capable(
                    &**dialer,
                    machine,
                    PEER_THREAD_PATH,
                    MESH_CAP_UI_THREAD_VIEW,
                ),
            )
            .await
            .ok()
            .and_then(Result::ok),
        };
        if let Some(stream) = stream
            && !heard.load(Ordering::SeqCst)
        {
            return stream;
        }
    }
    std::future::pending().await
}

/// Each machine a relayed `thread_event` / `thread_event_batch` frame's `thread_created` items name
/// (`targetMachine`, a valid [MachineRef]), with the line's time as written (`at`, RFC 3339).
fn launched_machines(frame: &serde_json::Value) -> Vec<(MachineRef, String)> {
    let lines: Vec<&serde_json::Value> = match frame.get("type").and_then(|v| v.as_str()) {
        Some("thread_event") => frame.get("line").into_iter().collect(),
        Some("thread_event_batch") => frame
            .get("lines")
            .and_then(|v| v.as_array())
            .map(|lines| lines.iter().collect())
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    lines
        .into_iter()
        .filter(|line| line.get("type").and_then(|v| v.as_str()) == Some("item.completed"))
        .filter_map(|line| {
            let item = line.get("item")?;
            if item.get("type").and_then(|v| v.as_str()) != Some("thread_created") {
                return None;
            }
            let machine: MachineRef =
                serde_json::from_value(item.get("targetMachine")?.clone()).ok()?;
            let at = line
                .get("at")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_owned();
            Some((machine, at))
        })
        .collect()
}

/// The machines in an owner's `thread_child_machines` answer (at most 64 read: the owner answers
/// only with the machines the ask named), each with its launch time as written; entries that are
/// not a valid [MachineRef] are skipped.
fn child_machines_answer(frame: &serde_json::Value) -> Vec<(MachineRef, String)> {
    frame
        .get("machines")
        .and_then(|v| v.as_array())
        .map(|machines| {
            machines
                .iter()
                .take(64)
                .filter_map(|entry| {
                    let machine: MachineRef =
                        serde_json::from_value(entry.get("machine")?.clone()).ok()?;
                    let at = entry.get("at").and_then(|v| v.as_str()).unwrap_or_default();
                    Some((machine, at.to_owned()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Whether an owner frame belongs to this forward (the same rules for the running stream and a promotion candidate).
fn valid_frame(kind: &str, value: &serde_json::Value, want: &Want<'_>) -> bool {
    if kind == "error" {
        value.get("subId").and_then(|v| v.as_str()) == want.sub
            && value.get("reqId").and_then(|v| v.as_str()) == want.req
    } else if want.req.is_some() {
        Some(kind) == want.expected_reply
            && value.get("reqId").and_then(|v| v.as_str()) == want.req
            && value.get("threadId").and_then(|v| v.as_str()) == Some(want.thread)
    } else {
        matches!(
            kind,
            "thread_reset"
                | "thread_event"
                | "thread_event_batch"
                | "thread_caught_up"
                | "thread_usage"
                | "text_append"
                | "item_started"
                | "agent_cursor"
        ) && value.get("subId").and_then(|v| v.as_str()) == want.sub
            && value.get("threadId").and_then(|v| v.as_str()) == Some(want.thread)
    }
}

/// An owner message as text: a text frame, or a zstd frame from an owner this stream opted in with. None ends the
/// stream (a close, an error, any other frame).
async fn message_text(
    message: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>,
    compressed: bool,
) -> Option<String> {
    match message {
        Some(Ok(Message::Text(text))) => Some(text.to_string()),
        // Only an owner we opted in with sends binary; a frame over the cap or not zstd ends the stream.
        Some(Ok(Message::Binary(bytes))) if compressed => {
            crate::ws::peer::compression::decode_off_runtime(bytes.to_vec())
                .await
                .ok()
        }
        _ => None,
    }
}

fn advertises_zstd(hello: &crate::remote_links::PeerHello) -> bool {
    hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == crate::ws::peer::compression::PEER_WS_ZSTD)
}

/// Sends one valid owner frame to the viewer: the machine named, launches noted, the resume point moved. True when
/// it ends the forward (a page, a terminal error, a missing thread).
#[allow(clippy::too_many_arguments)] // -- deliver carries relay state plus per-stream GenUI gate
async fn deliver(
    tx: &Tx,
    mut value: serde_json::Value,
    kind: &str,
    want: &Want<'_>,
    view: Option<&dyn crate::api::RemoteThreadView>,
    resume: &mut Resume,
    machine: &MachineRef,
    genui_gate: &mut goat2_host_kit::genui_sanitize::RemoteTextAppendGate,
) -> bool {
    if !genui_gate.filter_frame(kind, &mut value) {
        return false;
    }
    // C5-28: payload_too_large leaves the subscription open (the one line is skipped), so it never ends the view.
    let terminal_error =
        kind == "error" && value.get("code").and_then(|v| v.as_str()) != Some("payload_too_large");
    let done = want.req.is_some()
        || terminal_error
        || (kind == "thread_reset"
            && value.get("reason").and_then(|v| v.as_str()) == Some("thread_missing"));
    if kind != "error" {
        super::external_jobs::strip_relayed(&mut value);
        value["machine"] = serde_json::to_value(machine).expect("machine serializes");
    }
    if let Some(view) = view {
        for (machine, at) in launched_machines(&value) {
            view.launched_on(&machine, &at);
        }
    }
    resume.note(kind, &value);
    // Backpressure the peer rather than dropping a replay or live frame silently.
    tx.wait_drained().await;
    send(&tx.unbounded(), value);
    tx.burst_done();
    done
}

/// Item ids resynced on the running stream that a promoted stream asks for again (their answers may have been on the
/// stream it replaced).
const RESYNCS_KEPT: usize = 32;

#[allow(clippy::too_many_arguments)] // -- deliver carries relay state plus per-stream GenUI gate
async fn relay(
    tx: &Tx,
    opened: CapableStream,
    frame: &ClientFrame,
    encoded: &str,
    want: &Want<'_>,
    resync: &mut Option<mpsc::UnboundedReceiver<ItemId>>,
    from_spare: bool,
    // Set once anything arrived on the stream.
    heard: &AtomicBool,
    view: Option<&dyn crate::api::RemoteThreadView>,
    devices: &[String],
    resume: &mut Resume,
    mut promoter: Option<&mut Promoter>,
) -> Relayed {
    let mut binding = SessionBinding::of(&opened);
    let CapableStream {
        mut socket,
        hello,
        mut path,
        ..
    } = opened;
    // Check peer capability on BOTH warm and cold streams before sending FindInThread so older
    // peers get a clean remote_outdated error instead of an uncorrelated bad_frame.
    if want.expected_reply == Some("thread_find_matches")
        && !hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_THREAD_FIND)
    {
        error(
            &tx.unbounded(),
            None,
            want.req.map(str::to_owned),
            "remote_outdated",
            format!(
                "{} runs an older GOAT 2; update it to search full thread history",
                hello.machine.name
            ),
        );
        return Relayed::Ended;
    }
    if want.expected_reply == Some("history_backfill")
        && !hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_THREAD_HISTORY_BACKFILL)
    {
        error(
            &tx.unbounded(),
            None,
            want.req.map(str::to_owned),
            "remote_outdated",
            format!(
                "{} runs an older GOAT 2; update it to backfill replay gaps",
                hello.machine.name
            ),
        );
        return Relayed::Ended;
    }
    let lost = |answered, caught_up| Relayed::Lost {
        answered,
        caught_up,
    };
    // Before the request: the owner's WebSocket layer answers it while the thread is still being read.
    if from_spare && !ping(&mut socket).await {
        return lost(false, false);
    }
    // Perf-R6d: an owner that advertises zstd on this stream sends large frames compressed once we
    // opt in, before the subscription so its replay is compressed too. An older owner gets nothing.
    let mut compressed = advertises_zstd(&hello);
    if compressed && !write(&mut socket, crate::ws::peer::compression::opt_in_message()).await {
        return lost(false, false);
    }
    if !write(&mut socket, encoded.to_owned()).await {
        return lost(false, false);
    }
    // The owner's whole launch list for a viewed thread, asked once per stream after its replay (the
    // replay holds only the last turns, and a resumed subscription replays none of them).
    let ask_children = view.is_some()
        && want.sub.is_some()
        && !devices.is_empty()
        && hello
            .hello
            .capabilities
            .iter()
            .any(|c| c == MESH_CAP_UI_THREAD_CHILD_MACHINES);
    let mut asked_children = false;
    let mut children_answered = false;
    let children_ask = || {
        serde_json::json!({"type": "child_machines", "subId": want.sub, "threadId": want.thread, "devices": devices}).to_string()
    };
    let mut actual_machine = hello.machine;
    let deadline = tokio::time::sleep(if from_spare {
        SPARE_ANSWER_WAIT
    } else {
        Duration::from_secs(10)
    });
    tokio::pin!(deadline);
    let mut answered = false;
    let mut got_first = false;
    // P15-9: a direct candidate catching up beside this stream, and the items resynced on this stream lately.
    let mut candidate = Candidate::Idle;
    let mut resynced: std::collections::VecDeque<ItemId> = std::collections::VecDeque::new();
    // After a move: the last line the replaced stream delivered, in its epoch. The new stream may send the lines the
    // old one delivered while it caught up once more, live; they are dropped (no line twice).
    let mut seen_floor: Option<(goat2_contracts::Epoch, u64)> = None;
    let mut genui_gate = goat2_host_kit::genui_sanitize::RemoteTextAppendGate::new();
    loop {
        tokio::select! {
            _ = &mut deadline => return lost(answered, got_first),
            // Resync requests wait in their channel until the owner answered: a spare that fails first leaves
            // them for the fresh stream, and a candidate catching up gets them once it is the stream.
            requested = async { match resync { Some(rx) => rx.recv().await, None => std::future::pending().await } }, if answered && resync.is_some() && !candidate.catching_up() => {
                let Some(item_id) = requested else { *resync = None; continue };
                // Only a subscription has a resync channel; a request stream has nothing to resync.
                let Some(sub_id) = want.sub else { continue };
                if resynced.len() == RESYNCS_KEPT {
                    resynced.pop_front();
                }
                resynced.push_back(item_id.clone());
                let message = ClientFrame::ResyncItem { sub_id: sub_id.to_owned(), item_id };
                let Ok(text) = serde_json::to_string(&message) else { continue };
                if !write(&mut socket, text).await { return lost(answered, got_first); }
            }
            // P15-9: a caught-up subscription on a relay opens a direct candidate once the machine's card link is direct.
            () = async { match promoter.as_deref_mut() { Some(p) => p.due().await, None => std::future::pending().await } },
                if promoter.is_some() && candidate.is_idle() && want.sub.is_some() && got_first && resume.cursor.is_some() && relayed(path.as_ref()) => {
                if let Some(p) = promoter.as_deref() {
                    candidate = Candidate::Opening(p.open());
                }
            }
            event = candidate.next_event(), if !candidate.is_idle() => {
                let Some(p) = promoter.as_deref_mut() else { candidate = Candidate::Idle; continue };
                match event {
                    CandidateEvent::Opened(Some(mut stream)) => {
                        let checked = binding.check(&stream, p.bound_node().as_deref());
                        let resumed_at = resume.cursor.as_ref().map(|c| c.epoch.clone());
                        let (Ok(()), Some(resumed_at)) = (checked, resumed_at) else {
                            tracing::warn!(machine = %actual_machine.node_id, refusal = ?checked.err(), "a direct thread stream is not bound to this view's session: the relayed stream stays");
                            candidate = Candidate::Idle;
                            p.failed();
                            continue;
                        };
                        let zstd = advertises_zstd(&stream.hello);
                        let sent = match serde_json::to_string(&resume.frame(frame)) {
                            Ok(text) => (!zstd || write(&mut stream.socket, crate::ws::peer::compression::opt_in_message()).await)
                                && write(&mut stream.socket, text).await,
                            Err(_) => false,
                        };
                        if sent {
                            candidate = Candidate::CatchingUp(Box::new(CatchingUp {
                                stream: *stream,
                                compressed: zstd,
                                buffered: Vec::new(),
                                bytes: 0,
                                resumed_at,
                                until: tokio::time::Instant::now() + CATCH_UP_WAIT,
                            }));
                        } else {
                            candidate = Candidate::Idle;
                            p.failed();
                        }
                    }
                    CandidateEvent::Opened(None) | CandidateEvent::TimedOut => {
                        candidate = Candidate::Idle;
                        p.failed();
                    }
                    CandidateEvent::Message(message) => {
                        let Candidate::CatchingUp(c) = &mut candidate else { continue };
                        let parsed = match message_text(message, c.compressed).await {
                            Some(text) => serde_json::from_str::<serde_json::Value>(&text).ok().map(|v| (v, text.len())),
                            None => None,
                        };
                        let Some((value, size)) = parsed else {
                            candidate = Candidate::Idle;
                            p.failed();
                            continue;
                        };
                        let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("").to_owned();
                        if kind == "ping" {
                            let at = value.get("at").and_then(|v| v.as_str()).unwrap_or("");
                            if !write(&mut c.stream.socket, serde_json::json!({"type":"pong", "at":at}).to_string()).await {
                                candidate = Candidate::Idle;
                                p.failed();
                            }
                            continue;
                        }
                        // Before its catch-up a candidate may only replay this subscription: an error or a reset ends it.
                        if kind == "error" || kind == "thread_reset" || !valid_frame(&kind, &value, want) {
                            candidate = Candidate::Idle;
                            p.failed();
                            continue;
                        }
                        if kind != "thread_caught_up" {
                            c.bytes = c.bytes.saturating_add(size);
                            c.buffered.push(value);
                            if c.buffered.len() > MAX_BUFFERED_FRAMES || c.bytes > MAX_BUFFERED_BYTES {
                                candidate = Candidate::Idle;
                                p.failed();
                            }
                            continue;
                        }
                        // The barrier: caught up in the epoch it resumed at, which this stream is still in, and the
                        // device still bound to the candidate's node.
                        let caught_up_in = value.pointer("/cursor/epoch").and_then(|v| v.as_str()).map(goat2_contracts::Epoch::from);
                        let same_epoch = caught_up_in.is_some_and(|e| adopt_epoch(&c.resumed_at, &e, resume.cursor.as_ref().map(|r| &r.epoch)));
                        if !same_epoch || p.bound_node().as_deref() != Some(c.stream.peer_node_id.as_str()) {
                            candidate = Candidate::Idle;
                            p.failed();
                            continue;
                        }
                        let Candidate::CatchingUp(c) = std::mem::replace(&mut candidate, Candidate::Idle) else { continue };
                        let CatchingUp { stream, compressed: zstd, mut buffered, .. } = *c;
                        binding = SessionBinding::of(&stream);
                        // The relayed stream ends here; everything after the last line it delivered comes on the new one.
                        let last = resume.cursor.as_ref().map_or(0, |cursor| cursor.seq);
                        socket = stream.socket;
                        path = stream.path;
                        compressed = zstd;
                        actual_machine = stream.hello.machine;
                        tracing::info!(machine = %actual_machine.node_id, "a relayed thread view moved onto a direct path");
                        buffered.push(value);
                        for mut owner_frame in buffered {
                            if !drop_seen_lines(&mut owner_frame, last) {
                                continue;
                            }
                            let kind = owner_frame.get("type").and_then(|v| v.as_str()).unwrap_or("").to_owned();
                            if deliver(tx, owner_frame, &kind, want, view, resume, &actual_machine, &mut genui_gate).await {
                                return Relayed::Ended;
                            }
                        }
                        seen_floor = resume.cursor.as_ref().map(|cursor| (cursor.epoch.clone(), cursor.seq.max(last)));
                        p.adopted();
                        deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75));
                        for item_id in resynced.iter() {
                            let Some(sub_id) = want.sub else { break };
                            let message = ClientFrame::ResyncItem { sub_id: sub_id.to_owned(), item_id: item_id.clone() };
                            let Ok(text) = serde_json::to_string(&message) else { continue };
                            if !write(&mut socket, text).await { return lost(answered, got_first); }
                        }
                        if asked_children && !children_answered && !write(&mut socket, children_ask()).await {
                            return lost(answered, got_first);
                        }
                    }
                }
            }
            incoming = socket.next() => {
                if matches!(incoming, Some(Ok(_))) { heard.store(true, Ordering::SeqCst); }
                if matches!(incoming, Some(Ok(Message::Ping(_) | Message::Pong(_)))) { continue; }
                let Some(text) = message_text(incoming, compressed).await else { return lost(answered, got_first) };
                let Ok(mut value) = serde_json::from_str::<serde_json::Value>(&text) else { return lost(answered, got_first) };
                let kind = value.get("type").and_then(|v| v.as_str()).unwrap_or("").to_owned();
                if kind == "ping" {
                    let at = value.get("at").and_then(|v| v.as_str()).unwrap_or("");
                    if !write(&mut socket, serde_json::json!({"type":"pong", "at":at}).to_string()).await { return lost(answered, got_first); }
                    if got_first { deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(75)); }
                    continue;
                }
                if kind == "thread_child_machines" {
                    // Peer-only answer to our child_machines ask: never forwarded to the UI.
                    if !asked_children || value.get("subId").and_then(|v| v.as_str()) != want.sub || value.get("threadId").and_then(|v| v.as_str()) != Some(want.thread) { return lost(answered, got_first); }
                    children_answered = true;
                    if let Some(view) = view {
                        for (machine, at) in child_machines_answer(&value) {
                            view.launched_on(&machine, &at);
                        }
                    }
                    continue;
                }
                if !valid_frame(&kind, &value, want) { return lost(answered, got_first); }
                answered = true;
                got_first |= kind == "thread_caught_up";
                deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(if got_first { 75 } else { 10 }));
                let floor = seen_floor.as_ref().filter(|(epoch, _)| resume.cursor.as_ref().is_some_and(|c| &c.epoch == epoch)).map(|(_, seen)| *seen);
                match floor {
                    None => seen_floor = None,
                    Some(seen) if !drop_seen_lines(&mut value, seen) => continue,
                    Some(_) => {}
                }
                if deliver(tx, value, &kind, want, view, resume, &actual_machine, &mut genui_gate).await { return Relayed::Ended; }
                if kind == "thread_caught_up" && ask_children && !asked_children {
                    asked_children = true;
                    if !write(&mut socket, children_ask()).await { return lost(answered, got_first); }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "remote_thread_spare_tests.rs"]
mod spare_tests;

#[cfg(test)]
mod tests {
    use super::{Redials, Resume, STREAM_STABLE, launched_machines};
    use goat2_contracts::ClientFrame;
    use serde_json::json;
    use std::time::Duration;

    fn subscribe(after: serde_json::Value) -> ClientFrame {
        serde_json::from_value(
            json!({"type": "subscribe_thread", "subId": "s", "threadId": "t", "after": after}),
        )
        .unwrap()
    }

    fn after(resume: &Resume, original: &ClientFrame) -> serde_json::Value {
        serde_json::to_value(resume.frame(original)).unwrap()["after"].clone()
    }

    #[test]
    fn streams_that_drop_soon_after_catching_up_are_redialed_ever_more_slowly() {
        let within = |wait: Option<Duration>, millis: u64| {
            let (wait, base) = (wait.expect("a re-dial"), Duration::from_millis(millis));
            assert!(
                wait >= base && wait <= base.mul_f64(1.25),
                "{wait:?} for {base:?}"
            );
        };
        let mut redials = Redials::default();
        for millis in [250, 500, 1_000, 2_000, 3_000, 3_000] {
            redials.caught_up(Duration::from_millis(100));
            within(redials.next_wait(), millis);
        }
        // The machine still has all its re-dials before it is reported offline.
        within(redials.next_wait(), 3_000);
        within(redials.next_wait(), 3_000);
        assert_eq!(redials.next_wait(), None);
        // A stream that served for a while starts over.
        redials.caught_up(STREAM_STABLE);
        for millis in [250, 1_000, 3_000] {
            within(redials.next_wait(), millis);
        }
        assert_eq!(redials.next_wait(), None);
    }

    #[test]
    fn a_lost_subscription_resumes_after_the_last_line_relayed_in_the_owner_s_epoch() {
        // A fresh view: no cursor until the owner caught up; replay lines before that name no epoch.
        let fresh = subscribe(json!(null));
        let mut resume = Resume::new(&fresh);
        resume.note("thread_event", &json!({"line": {"seq": 4}}));
        assert_eq!(after(&resume, &fresh), json!(null));
        resume.note(
            "thread_caught_up",
            &json!({"cursor": {"epoch": "e1", "seq": 4}}),
        );
        resume.note("thread_event", &json!({"line": {"seq": 5}}));
        resume.note(
            "thread_event_batch",
            &json!({"lines": [{"seq": 7}, {"seq": 6}]}),
        );
        // Frames that carry no line leave it where it is.
        resume.note("text_append", &json!({"offset": 0, "text": "x"}));
        assert_eq!(after(&resume, &fresh), json!({"epoch": "e1", "seq": 7}));
        // A reset starts over without a cursor; the next catch-up names the new epoch.
        resume.note("thread_reset", &json!({}));
        assert_eq!(after(&resume, &fresh), json!(null));
        resume.note(
            "thread_caught_up",
            &json!({"cursor": {"epoch": "e2", "seq": 2}}),
        );
        assert_eq!(after(&resume, &fresh), json!({"epoch": "e2", "seq": 2}));

        // A view that subscribed with a cursor keeps it and moves on from it.
        let kept = subscribe(json!({"epoch": "e1", "seq": 10}));
        let mut resume = Resume::new(&kept);
        assert_eq!(after(&resume, &kept), json!({"epoch": "e1", "seq": 10}));
        resume.note("thread_event", &json!({"line": {"seq": 11}}));
        assert_eq!(after(&resume, &kept), json!({"epoch": "e1", "seq": 11}));
    }

    fn created(machine: serde_json::Value) -> serde_json::Value {
        json!({"type": "item.completed", "at": "2026-12-05T01:00:00Z", "item": {"type": "thread_created", "targetThreadId": "t", "targetMachine": machine}})
    }

    #[test]
    fn reads_the_launched_machines_of_relayed_thread_events_only() {
        let c = json!({"nodeId": "device-c", "name": "cc-02"});
        let one = json!({"type": "thread_event", "line": created(c.clone())});
        let found = launched_machines(&one);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0.node_id, "device-c");
        assert_eq!(found[0].1, "2026-12-05T01:00:00Z");
        let batch = json!({"type": "thread_event_batch", "lines": [
            created(c.clone()),
            {"type": "item.completed", "item": {"type": "assistant_message"}},
            created(json!({"nodeId": "bad id with spaces", "name": "x"})),
            {"type": "thread.changed"},
            created(json!({"nodeId": "device-d", "name": "cc-08"})),
        ]});
        let nodes: Vec<String> = launched_machines(&batch)
            .into_iter()
            .map(|(m, _)| m.node_id)
            .collect();
        assert_eq!(nodes, ["device-c", "device-d"]);
        // A local launch's item names no machine; other frames carry no lines.
        assert!(launched_machines(&json!({"type": "thread_event", "line": {"type": "item.completed", "item": {"type": "thread_created"}}})).is_empty());
        assert!(
            launched_machines(&json!({"type": "thread_caught_up", "line": created(c)})).is_empty()
        );
    }
}
