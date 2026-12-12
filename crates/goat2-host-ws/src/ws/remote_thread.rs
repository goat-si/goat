//! Read-only thread subscriptions forwarded over authenticated, bound Pen peers.
use super::peer_open::{CapableStream, OpenRefusal, open_capable};
use super::{Tx, WsHost, error, send, warm_thread};
use crate::ws::peer::{
    MESH_CAP_UI_THREAD_CHILD_MACHINES, MESH_CAP_UI_THREAD_FIND, MESH_CAP_UI_THREAD_VIEW,
    PEER_THREAD_PATH,
};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, ItemId, MachineRef, ThreadCursor};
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

pub(super) async fn forward(
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    frame: ClientFrame,
    mut resync: Option<mpsc::UnboundedReceiver<ItemId>>,
) {
    let (sub, req, thread, expected_reply) = match &frame {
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
        ClientFrame::FindInThread {
            req_id, thread_id, ..
        } => (
            None,
            Some(req_id.clone()),
            thread_id.to_string(),
            Some("thread_find_matches"),
        ),
        _ => return,
    };
    // A thread subscription is a person viewing the thread: the machines it started children on
    // keep a card link on this host while it is open (the owner links them only on its own host).
    let view = sub
        .is_some()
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
            | ClientFrame::FindInThread { thread_id, .. } => thread_id,
            _ => unreachable!(),
        };
        cards.pin_thread(&machine.node_id, thread_id.clone());
    }
    let fail = |code: &str, message: String| {
        error(&tx.unbounded(), sub.clone(), req.clone(), code, message)
    };
    let offline = || format!("{} is offline or unreachable", machine.name);
    let Some(dialer) = host.peer_dialer() else {
        fail("remote_unreachable", offline());
        return;
    };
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
    // Re-dials of a subscription since its stream last caught up (REDIAL_BACKOFF).
    let mut redials = 0usize;
    // A warm stream first (one round trip to the owner, warm_thread.rs). One that turns out dead before the owner
    // answered is replaced by a fresh stream.
    let mut spare = warm_thread::take(&dialer, &machine).await;
    loop {
        let from_spare = spare.is_some();
        let redialing = redials > 0;
        let opened = match spare.take() {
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
                _ if redialing && redials < REDIAL_BACKOFF.len() => {
                    tokio::time::sleep(REDIAL_BACKOFF[redials]).await;
                    redials += 1;
                    continue;
                }
                _ => {
                    fail("remote_unreachable", offline());
                    return;
                }
            },
        };
        match relay(
            &tx,
            opened,
            &encoded,
            &want,
            &mut resync,
            from_spare,
            view.as_deref(),
            &devices,
            &mut resume,
        )
        .await
        {
            Relayed::Ended => return,
            Relayed::Lost {
                answered: false, ..
            } if from_spare => continue,
            // A subscription the owner was serving lost its stream (a Pen path change, a relay or sleep drop, an
            // idle close): the machine is usually still there, so dial it again and resubscribe after the last line
            // relayed (the owner's own Again::Resume does the same on one stream). Only when every re-dial fails
            // does the viewer hear that the machine is offline.
            Relayed::Lost {
                answered,
                caught_up,
            } if sub.is_some() && (answered || redialing) => {
                if caught_up {
                    redials = 0;
                }
                if redials >= REDIAL_BACKOFF.len() {
                    fail("remote_unreachable", offline());
                    return;
                }
                let Ok(again) = serde_json::to_string(&resume.frame(&frame)) else {
                    fail("remote_unreachable", offline());
                    return;
                };
                encoded = again;
                tokio::time::sleep(REDIAL_BACKOFF[redials]).await;
                redials += 1;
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

#[allow(clippy::too_many_arguments)]
async fn relay(
    tx: &Tx,
    opened: CapableStream,
    encoded: &str,
    want: &Want<'_>,
    resync: &mut Option<mpsc::UnboundedReceiver<ItemId>>,
    from_spare: bool,
    view: Option<&dyn crate::api::RemoteThreadView>,
    devices: &[String],
    resume: &mut Resume,
) -> Relayed {
    let CapableStream {
        mut socket, hello, ..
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
    let lost = |answered, caught_up| Relayed::Lost {
        answered,
        caught_up,
    };
    // Perf-R6d: an owner that advertises zstd on this stream sends large frames compressed once we
    // opt in, before the subscription so its replay is compressed too. An older owner gets nothing.
    let compressed = hello
        .hello
        .capabilities
        .iter()
        .any(|c| c == crate::ws::peer::compression::PEER_WS_ZSTD);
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
    let actual_machine = hello.machine;
    let deadline = tokio::time::sleep(if from_spare {
        SPARE_ANSWER_WAIT
    } else {
        Duration::from_secs(10)
    });
    tokio::pin!(deadline);
    let mut answered = false;
    let mut got_first = false;
    loop {
        tokio::select! {
            _ = &mut deadline => return lost(answered, got_first),
            // Resync requests wait in their channel until the owner answered: a spare that fails first leaves
            // them for the fresh stream.
            requested = async { match resync { Some(rx) => rx.recv().await, None => std::future::pending().await } }, if answered && resync.is_some() => {
                let Some(item_id) = requested else { *resync = None; continue };
                // Only a subscription has a resync channel; a request stream has nothing to resync.
                let Some(sub_id) = want.sub else { continue };
                let message = ClientFrame::ResyncItem { sub_id: sub_id.to_owned(), item_id };
                let Ok(text) = serde_json::to_string(&message) else { continue };
                if !write(&mut socket, text).await { return lost(answered, got_first); }
            }
            incoming = socket.next() => {
                let text = match incoming {
                    Some(Ok(Message::Text(text))) => text.to_string(),
                    // Only an owner we opted in with sends binary; a frame over the cap or not zstd ends the stream.
                    Some(Ok(Message::Binary(bytes))) if compressed => match crate::ws::peer::compression::decode_off_runtime(bytes.to_vec()).await {
                        Ok(text) => text,
                        Err(_) => return lost(answered, got_first),
                    },
                    _ => return lost(answered, got_first),
                };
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
                    if let Some(view) = view {
                        for (machine, at) in child_machines_answer(&value) {
                            view.launched_on(&machine, &at);
                        }
                    }
                    continue;
                }
                let valid = if kind == "error" {
                    value.get("subId").and_then(|v| v.as_str()) == want.sub && value.get("reqId").and_then(|v| v.as_str()) == want.req
                } else if want.req.is_some() {
                    Some(kind.as_str()) == want.expected_reply && value.get("reqId").and_then(|v| v.as_str()) == want.req && value.get("threadId").and_then(|v| v.as_str()) == Some(want.thread)
                } else {
                    matches!(kind.as_str(), "thread_reset" | "thread_event" | "thread_event_batch" | "thread_caught_up" | "thread_usage" | "text_append" | "item_started" | "agent_cursor")
                        && value.get("subId").and_then(|v| v.as_str()) == want.sub && value.get("threadId").and_then(|v| v.as_str()) == Some(want.thread)
                };
                if !valid { return lost(answered, got_first); }
                answered = true;
                // C5-28: payload_too_large leaves the subscription open (the one line is skipped), so it never ends the view.
                let terminal_error = kind == "error" && value.get("code").and_then(|v| v.as_str()) != Some("payload_too_large");
                let done = want.req.is_some() || terminal_error || (kind == "thread_reset" && value.get("reason").and_then(|v| v.as_str()) == Some("thread_missing"));
                if kind != "error" { value["machine"] = serde_json::to_value(&actual_machine).expect("machine serializes"); }
                if let Some(view) = view {
                    for (machine, at) in launched_machines(&value) {
                        view.launched_on(&machine, &at);
                    }
                }
                resume.note(&kind, &value);
                got_first |= kind == "thread_caught_up";
                deadline.as_mut().reset(tokio::time::Instant::now() + Duration::from_secs(if got_first { 75 } else { 10 }));
                // Backpressure the peer rather than dropping a replay or live frame silently.
                tx.wait_drained().await;
                send(&tx.unbounded(), value);
                tx.burst_done();
                if done { return Relayed::Ended; }
                if kind == "thread_caught_up" && ask_children && !asked_children {
                    asked_children = true;
                    let ask = serde_json::json!({"type": "child_machines", "subId": want.sub, "threadId": want.thread, "devices": devices});
                    if !write(&mut socket, ask.to_string()).await { return lost(answered, got_first); }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Resume, launched_machines};
    use goat2_contracts::ClientFrame;
    use serde_json::json;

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
