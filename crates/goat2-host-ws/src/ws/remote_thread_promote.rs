//! P15-9: a remote thread view that runs through a Pen relay moves onto the machine's direct LAN or Tailscale path
//! once its card link runs direct (the [DirectPathHint]), make-before-break, so a relay outage after the move does not
//! touch the view.
//!
//! This is not RFC 9449 DPoP: peer streams carry no bearer token, and Pen's Noise IK handshake to the member's pinned
//! static key proves possession on every path, relayed or direct. What is added here is session continuity: the
//! candidate must come back on a confirmed direct path, from the same Pen node as the running stream and as the
//! device's current binding, with a hello for the same device, the same mesh protocol version and every capability the
//! running stream had ([SessionBinding]). It resumes the subscription at the running cursor while the old stream keeps
//! relaying, and is adopted only after its own catch-up in the epoch it resumed at, which the running stream must still
//! be in ([adopt_epoch]). Anything else drops the candidate and the relayed view runs on; a dropped candidate is tried
//! again with [RETRY_BACKOFF] while the hint stays direct.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use goat2_contracts::{Epoch, MachineRef};
use goat2_mesh::pen::{PathWatch, PenPath};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::{self, Message};

use super::peer_open::{CapableStream, open_direct_capable};
use crate::mcp::remote_dispatch::{DirectPathHint, PeerDialer};
use crate::ws::peer::{MESH_CAP_UI_THREAD_VIEW, PEER_THREAD_PATH};

/// Waits before trying a candidate again, while the machine's hint stays direct (then every 60 s). A new hint epoch
/// starts over at once.
pub(super) const RETRY_BACKOFF: [Duration; 5] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
];
/// A promoted stream that ran this long before the view was back on a relay lets the next move start at once; one that
/// ended sooner counts as a failed move, so a direct stream that keeps dying backs off instead of cycling.
pub(super) const PROMOTED_HELD: Duration = Duration::from_secs(60);
/// From the candidate's dial to its own catch-up.
pub(super) const CATCH_UP_WAIT: Duration = Duration::from_secs(10);
/// What a candidate may hold before its catch-up (a replay that large is a stale cursor, not a path move).
pub(super) const MAX_BUFFERED_FRAMES: usize = 512;
pub(super) const MAX_BUFFERED_BYTES: usize = 8 << 20;

/// True only for a stream whose path line said relay; an unknown path never moves.
pub(super) fn relayed(path: Option<&PathWatch>) -> bool {
    path.is_some_and(|p| matches!(*p.borrow(), Some(PenPath::Relay(_))))
}

/// Why a candidate was not adopted (logged, never shown to the viewer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    NotDirect,
    OtherNode,
    Rebound,
    OtherDevice,
    ProtocolChanged,
    FewerCapabilities,
}

/// What the running stream was bound to; a candidate must match it.
pub(super) struct SessionBinding {
    peer_node_id: String,
    device: String,
    protocol_version: u32,
    capabilities: Vec<String>,
}

impl SessionBinding {
    pub(super) fn of(stream: &CapableStream) -> Self {
        Self {
            peer_node_id: stream.peer_node_id.clone(),
            device: stream.hello.machine.node_id.clone(),
            protocol_version: stream.hello.hello.protocol_version,
            capabilities: stream.hello.hello.capabilities.clone(),
        }
    }

    /// `bound_node` is the device's binding now (the dialer's, read at the check).
    pub(super) fn check(
        &self,
        candidate: &CapableStream,
        bound_node: Option<&str>,
    ) -> Result<(), Refusal> {
        let direct = candidate
            .path
            .as_ref()
            .is_some_and(|p| matches!(*p.borrow(), Some(PenPath::Direct(_))));
        if !direct {
            return Err(Refusal::NotDirect);
        }
        if candidate.peer_node_id != self.peer_node_id {
            return Err(Refusal::OtherNode);
        }
        if bound_node != Some(self.peer_node_id.as_str()) {
            return Err(Refusal::Rebound);
        }
        if candidate.hello.machine.node_id != self.device {
            return Err(Refusal::OtherDevice);
        }
        if candidate.hello.hello.protocol_version != self.protocol_version {
            return Err(Refusal::ProtocolChanged);
        }
        let offered = &candidate.hello.hello.capabilities;
        if !self.capabilities.iter().all(|c| offered.contains(c)) {
            return Err(Refusal::FewerCapabilities);
        }
        Ok(())
    }
}

/// The swap barrier: the candidate caught up in the epoch it was resumed at, and the running stream is still in it.
pub(super) fn adopt_epoch(resumed_at: &Epoch, caught_up: &Epoch, running: Option<&Epoch>) -> bool {
    resumed_at == caught_up && running == Some(resumed_at)
}

/// Drops the lines the viewer already got (seq at or below `last`) from a thread frame; false when nothing of it is
/// left. Frames that carry no line are kept whole.
pub(super) fn drop_seen_lines(value: &mut Value, last: u64) -> bool {
    let seq = |line: &Value| line.get("seq").and_then(Value::as_u64);
    match value.get("type").and_then(Value::as_str) {
        Some("thread_event") => value.get("line").and_then(seq).is_none_or(|s| s > last),
        Some("thread_event_batch") => {
            let Some(lines) = value.get_mut("lines").and_then(Value::as_array_mut) else {
                return true;
            };
            lines.retain(|line| seq(line).is_none_or(|s| s > last));
            !lines.is_empty()
        }
        _ => true,
    }
}

/// When the next candidate may open, within one hint epoch.
#[derive(Debug)]
pub(super) struct Backoff {
    attempts: usize,
    next_try: Instant,
    adopted_at: Option<Instant>,
}

impl Backoff {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            attempts: 0,
            next_try: now,
            adopted_at: None,
        }
    }

    /// A candidate was not adopted: wait before the next one.
    pub(super) fn failed(&mut self, now: Instant) {
        let wait = RETRY_BACKOFF[self.attempts.min(RETRY_BACKOFF.len() - 1)];
        self.attempts = self.attempts.saturating_add(1);
        self.next_try = now + wait;
    }

    /// A candidate was adopted; how the move counts is settled once the view is back on a relay.
    pub(super) fn adopted(&mut self, now: Instant) {
        self.adopted_at = Some(now);
    }

    /// The view runs on a relay again (the promoted stream ended and a redial landed on a relay). See [PROMOTED_HELD].
    pub(super) fn back_on_relay(&mut self, now: Instant) {
        match self.adopted_at.take() {
            Some(at) if now.saturating_duration_since(at) >= PROMOTED_HELD => {
                self.attempts = 0;
                self.next_try = now;
            }
            Some(_) => self.failed(now),
            None => {}
        }
    }
}

/// Follows one machine's hint for one subscription and opens its candidates.
pub(super) struct Promoter {
    dialer: Arc<dyn PeerDialer>,
    machine: MachineRef,
    hint: watch::Receiver<DirectPathHint>,
    epoch: Option<u64>,
    backoff: Backoff,
}

impl Promoter {
    /// None when the dialer cannot tell the machine's path (its views never move).
    pub(super) fn new(dialer: Arc<dyn PeerDialer>, machine: MachineRef) -> Option<Self> {
        let hint = dialer.direct_path_hint(&machine.node_id)?;
        Some(Self {
            dialer,
            machine,
            hint,
            epoch: None,
            backoff: Backoff::new(Instant::now()),
        })
    }

    /// Resolves once a candidate should be opened: the hint says direct and this epoch's retry time came. Polled only
    /// while the view runs on a relay. Cancel safe.
    pub(super) async fn due(&mut self) {
        self.backoff.back_on_relay(Instant::now());
        loop {
            let hint = *self.hint.borrow_and_update();
            if hint.direct {
                if self.epoch != Some(hint.epoch) {
                    self.epoch = Some(hint.epoch);
                    self.backoff = Backoff::new(Instant::now());
                }
                if Instant::now() >= self.backoff.next_try {
                    return;
                }
            }
            tokio::select! {
                changed = self.hint.changed() => if changed.is_err() {
                    // The machine's links ended: nothing will say direct again.
                    std::future::pending::<()>().await;
                },
                () = tokio::time::sleep_until(self.backoff.next_try), if hint.direct => {}
            }
        }
    }

    /// A candidate was not adopted: wait before the next one.
    pub(super) fn failed(&mut self) {
        self.backoff.failed(Instant::now());
    }

    /// A candidate was adopted (see [Backoff::back_on_relay] for the next move).
    pub(super) fn adopted(&mut self) {
        self.backoff.adopted(Instant::now());
    }

    /// The device's binding now.
    pub(super) fn bound_node(&self) -> Option<String> {
        super::warm_thread::bound_node(&*self.dialer, &self.machine)
    }

    pub(super) fn open(&self) -> Pin<Box<dyn Future<Output = Option<CapableStream>> + Send>> {
        let dialer = self.dialer.clone();
        let machine = self.machine.clone();
        Box::pin(async move {
            tokio::time::timeout(
                CATCH_UP_WAIT,
                open_direct_capable(
                    &*dialer,
                    &machine,
                    PEER_THREAD_PATH,
                    MESH_CAP_UI_THREAD_VIEW,
                ),
            )
            .await
            .ok()
            .flatten()
        })
    }
}

/// A candidate catching up beside the running stream.
pub(super) struct CatchingUp {
    pub(super) stream: CapableStream,
    pub(super) compressed: bool,
    pub(super) buffered: Vec<Value>,
    pub(super) bytes: usize,
    pub(super) resumed_at: Epoch,
    pub(super) until: Instant,
}

pub(super) enum Candidate {
    Idle,
    Opening(Pin<Box<dyn Future<Output = Option<CapableStream>> + Send>>),
    CatchingUp(Box<CatchingUp>),
}

pub(super) enum CandidateEvent {
    Opened(Option<Box<CapableStream>>),
    Message(Option<Result<Message, tungstenite::Error>>),
    TimedOut,
}

impl Candidate {
    pub(super) fn is_idle(&self) -> bool {
        matches!(self, Self::Idle)
    }

    pub(super) fn catching_up(&self) -> bool {
        matches!(self, Self::CatchingUp(_))
    }

    /// The candidate's next step. Cancel safe: an open keeps running in its box, and a message is read whole.
    pub(super) async fn next_event(&mut self) -> CandidateEvent {
        match self {
            Self::Idle => std::future::pending().await,
            Self::Opening(open) => CandidateEvent::Opened(open.as_mut().await.map(Box::new)),
            Self::CatchingUp(c) => tokio::select! {
                () = tokio::time::sleep_until(c.until) => CandidateEvent::TimedOut,
                message = c.stream.socket.next() => CandidateEvent::Message(message),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::protocol::Role;

    async fn stream(
        node: &str,
        device: &str,
        protocol: u32,
        capabilities: &[&str],
        path: Option<PenPath>,
    ) -> CapableStream {
        let (near, _far) = tokio::io::duplex(64);
        let socket = WebSocketStream::from_raw_socket(
            goat2_host_peer::peer::peer_io(Vec::new(), near),
            Role::Client,
            None,
        )
        .await;
        CapableStream {
            socket,
            hello: crate::remote_links::PeerHello {
                hello: goat2_contracts::MeshHello {
                    protocol_version: protocol,
                    min_protocol_version: 1,
                    capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
                    host_version: "test".into(),
                },
                machine: serde_json::from_value(json!({"nodeId": device, "name": device})).unwrap(),
            },
            peer_node_id: node.into(),
            path: path.map(|p| watch::channel(Some(p)).1),
        }
    }

    #[tokio::test]
    async fn a_candidate_is_adopted_only_when_bound_to_the_running_session() {
        use goat2_mesh::pen::DirectClass;
        let lan = || Some(PenPath::Direct(DirectClass::Lan));
        let caps = ["ui_thread_view", "zstd"];
        let running = stream("node-b", "device-b", 3, &caps, Some(PenPath::Relay(None))).await;
        let binding = SessionBinding::of(&running);
        let more = ["ui_thread_view", "zstd", "newer"];
        let bound = stream("node-b", "device-b", 3, &more, lan()).await;
        assert_eq!(binding.check(&bound, Some("node-b")), Ok(()));

        let cases = [
            (
                stream("node-b", "device-b", 3, &caps, None).await,
                Some("node-b"),
                Refusal::NotDirect,
            ),
            (
                stream("node-b", "device-b", 3, &caps, Some(PenPath::Relay(None))).await,
                Some("node-b"),
                Refusal::NotDirect,
            ),
            (
                stream("node-x", "device-b", 3, &caps, lan()).await,
                Some("node-b"),
                Refusal::OtherNode,
            ),
            (
                stream("node-b", "device-b", 3, &caps, lan()).await,
                Some("node-z"),
                Refusal::Rebound,
            ),
            (
                stream("node-b", "device-b", 3, &caps, lan()).await,
                None,
                Refusal::Rebound,
            ),
            (
                stream("node-b", "device-c", 3, &caps, lan()).await,
                Some("node-b"),
                Refusal::OtherDevice,
            ),
            (
                stream("node-b", "device-b", 4, &caps, lan()).await,
                Some("node-b"),
                Refusal::ProtocolChanged,
            ),
            (
                stream("node-b", "device-b", 3, &["ui_thread_view"], lan()).await,
                Some("node-b"),
                Refusal::FewerCapabilities,
            ),
        ];
        for (candidate, bound_node, refusal) in cases {
            assert_eq!(binding.check(&candidate, bound_node), Err(refusal));
        }
    }

    #[test]
    fn the_swap_waits_for_one_epoch_on_both_streams() {
        let (e1, e2) = (Epoch::from("e1"), Epoch::from("e2"));
        assert!(adopt_epoch(&e1, &e1, Some(&e1)));
        // The candidate caught up in another epoch (the owner's store was replaced meanwhile).
        assert!(!adopt_epoch(&e1, &e2, Some(&e1)));
        // The running stream reset or caught up in another epoch while the candidate caught up.
        assert!(!adopt_epoch(&e1, &e1, Some(&e2)));
        assert!(!adopt_epoch(&e1, &e1, None));
    }

    #[test]
    fn lines_the_viewer_already_got_are_dropped_from_the_candidate() {
        let mut one = json!({"type": "thread_event", "line": {"seq": 7}});
        assert!(!drop_seen_lines(&mut one, 7));
        let mut newer = json!({"type": "thread_event", "line": {"seq": 8}});
        assert!(drop_seen_lines(&mut newer, 7));
        let mut batch =
            json!({"type": "thread_event_batch", "lines": [{"seq": 6}, {"seq": 8}, {"seq": 9}]});
        assert!(drop_seen_lines(&mut batch, 7));
        assert_eq!(batch["lines"], json!([{"seq": 8}, {"seq": 9}]));
        let mut seen = json!({"type": "thread_event_batch", "lines": [{"seq": 5}, {"seq": 7}]});
        assert!(!drop_seen_lines(&mut seen, 7));
        let mut caught_up =
            json!({"type": "thread_caught_up", "cursor": {"epoch": "e1", "seq": 9}});
        assert!(drop_seen_lines(&mut caught_up, 7));
        let mut text = json!({"type": "text_append", "offset": 0, "text": "x"});
        assert!(drop_seen_lines(&mut text, 7));
    }

    #[test]
    fn a_promoted_stream_that_ends_soon_backs_off_and_one_that_held_starts_over() {
        let s = Duration::from_secs;
        let t0 = Instant::now();
        let mut b = Backoff::new(t0);
        assert_eq!(b.next_try, t0);
        b.failed(t0);
        assert_eq!(b.next_try, t0 + s(2));
        // Adopted, then back on a relay 10 s later: a failed move, the backoff goes on (5 s).
        let t1 = t0 + s(3);
        b.adopted(t1);
        b.back_on_relay(t1 + s(10));
        assert_eq!(b.next_try, t1 + s(10) + s(5));
        // Settled once: polling again on the relay changes nothing.
        b.back_on_relay(t1 + s(11));
        assert_eq!(b.next_try, t1 + s(10) + s(5));
        // Adopted and held a minute: the next move starts at once, and its backoff starts over.
        let t2 = t1 + s(100);
        b.adopted(t2);
        b.back_on_relay(t2 + PROMOTED_HELD);
        assert_eq!(b.next_try, t2 + PROMOTED_HELD);
        b.failed(t2 + PROMOTED_HELD);
        assert_eq!(b.next_try, t2 + PROMOTED_HELD + s(2));
        // Never adopted: being on a relay is no move to settle.
        let before = b.next_try;
        b.back_on_relay(t2 + s(500));
        assert_eq!(b.next_try, before);
    }
}
