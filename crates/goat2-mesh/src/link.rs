//! One remote machine's card link (R-D slice S9; PRD perf.md #14 invariants 2-3, lane E's S9 condition: a
//! reconnect resumes from the projection's cursor and never re-snapshots the whole remote).
//!
//! The link owns the machine's [Feed] for as long as the machine is in the mesh. Each attempt waits its jittered
//! delay (v1 retryDelayMs, [crate::connect::retry_delay]), takes a slot of the shared [DialGate] (v1's 4 slots, each
//! held at most 5 s, so a slow open does not hold the queue), opens the machine's card stream from [MachineCards::resume_from] (none: a full replay, after
//! [MachineCards::begin_replay]) and gives the slot back once connected. Frames are applied in windows: the first
//! frame opens a window of [BATCH_WINDOW], everything that arrives in it is applied under ONE hub lock and published
//! as ONE event. The transport is the caller's ([CardSource]): goat2-host speaks the wire to the remote host.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use goat2_contracts::{
    Epoch, MachineLinkPhase, MachineLinkReason, MachineLinkStatus, ThreadCard, ThreadId,
};
use rand::Rng as _;

use crate::cards::{CardChange, MachineCards};
use crate::connect::{DialGate, DialRank, established_reconnect_delay, retry_delay};
use crate::remote::Feed;

/// Frames that arrive within this long of a window's first frame are applied as one batch (PRD perf.md #14
/// invariant 2: one batched diff per 16-50 ms window).
pub const BATCH_WINDOW: Duration = Duration::from_millis(16);

/// At most this many frames in one batch (a window under a flood closes early).
pub const BATCH_MAX_FRAMES: usize = 4096;

/// A dial (open + subscribe) that has not connected after this long fails.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(25);

/// The first dial of a link waits a random 0..this, so a host waking with many remotes does not dial them in lockstep.
pub const FIRST_DIAL_JITTER: Duration = Duration::from_millis(250);

/// Dial attempts kept per link for `/debug/mesh`.
pub const DIAL_HISTORY: usize = 128;

/// A card frame of the remote host's own cards (its `subscribe_cards` without `includeRemote`).
#[derive(Debug, Clone, PartialEq)]
pub enum SourceFrame {
    Changed(Box<ThreadCard>),
    Removed {
        thread_id: ThreadId,
        card_seq: u64,
    },
    /// `cards_reset`: the remote's store answered with another epoch; its cards follow.
    Reset(Epoch),
    /// `cards_caught_up` with the remote's cursor.
    CaughtUp {
        epoch: Epoch,
        card_seq: u64,
    },
}

/// Why a dial failed (reported in the link's history; never the remote's text).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LinkError {
    #[error("the remote could not be reached")]
    Unreachable,
    #[error("the remote refused the connection")]
    Refused,
    #[error("the dial did not connect in time")]
    Timeout,
}

/// The machine's card stream, opened by the host (WebSocket to the remote goat2-host, over Pen or a test URL).
pub trait CardSource: Send + 'static {
    type Conn: CardConn;
    fn link_status_changed(&self, _status: MachineLinkStatus) {}
    /// Connect and subscribe from `after` (the remote's own cursor; none: from the start).
    fn open(
        &mut self,
        after: Option<(Epoch, u64)>,
    ) -> impl Future<Output = Result<Self::Conn, LinkError>> + Send;
}

/// Wakes only an active retry wait; requests outside a wait are discarded.
#[derive(Clone, Default)]
pub struct RetryWake(Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>>);

impl RetryWake {
    pub fn request(&self) -> bool {
        self.0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
            .is_some_and(|tx| tx.send(()).is_ok())
    }

    fn register(&self) -> (RetryWait, tokio::sync::oneshot::Receiver<()>) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        *self.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
        (RetryWait(self.clone()), rx)
    }
}

struct RetryWait(RetryWake);
impl Drop for RetryWait {
    fn drop(&mut self) {
        self.0.0.lock().unwrap_or_else(|p| p.into_inner()).take();
    }
}

pub trait CardConn: Send {
    /// The next card frame; None when the stream ended. Must be cancel safe (a batch window may drop it).
    fn next(&mut self) -> impl Future<Output = Option<SourceFrame>> + Send;
}

/// One dial attempt, times in ms since the Unix epoch (lane D cross-checks them with its accept times).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialRecord {
    pub started_ms: u64,
    pub connected_ms: Option<u64>,
    pub failed_ms: Option<u64>,
    /// The remote cursor this attempt subscribed from (none: a full replay).
    pub cursor: Option<(Epoch, u64)>,
    /// The dial gate's order (one counter for the whole host, [DialGate::tick]): the slot granted, the dial connected
    /// or failed, the slot back (on connect or failure, or by the 5 s hold while the open was still pending). A dial
    /// holds a slot from started_seq up to released_seq, so "at most 4 in flight" can be recounted exactly.
    pub started_seq: u64,
    pub ended_seq: Option<u64>,
    pub released_seq: Option<u64>,
}

/// What `/debug/mesh` reports for one link.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkStats {
    pub dials: u64,
    pub connected: bool,
    /// The newest attempts, oldest first ([DIAL_HISTORY] at most).
    pub history: Vec<DialRecord>,
    /// The slot release of the dial still opening: read by [LinkStats::view], so a release by the 5 s hold shows
    /// before the open ends (lane D).
    pending: Option<PendingRelease>,
}

/// The release cell of a dial still holding (or recently holding) its gate slot.
#[derive(Debug, Clone)]
struct PendingRelease(Arc<std::sync::atomic::AtomicU64>);

impl PartialEq for PendingRelease {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for PendingRelease {}

impl LinkStats {
    /// A copy for /debug/mesh: the last dial's releasedSeq filled in as soon as the gate released its slot, also when
    /// that was the 5 s hold while the open is still pending.
    pub fn view(&self) -> LinkStats {
        let mut v = self.clone();
        if let (Some(p), Some(last)) = (&v.pending, v.history.last_mut())
            && last.released_seq.is_none()
        {
            let r = p.0.load(std::sync::atomic::Ordering::Acquire);
            last.released_seq = (r > 0).then_some(r);
        }
        v.pending = None;
        v
    }

    fn push(&mut self, r: DialRecord) {
        if self.history.len() == DIAL_HISTORY {
            self.history.remove(0);
        }
        self.history.push(r);
        self.dials += 1;
    }
    fn last(&mut self) -> &mut DialRecord {
        self.history.last_mut().expect("a dial was recorded")
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Runs the machine's link until the task is dropped (dropping it drops the feed: the machine leaves the mesh).
pub async fn run_link<S: CardSource>(
    feed: Feed,
    source: S,
    gate: DialGate,
    rank: DialRank,
    stats: Arc<Mutex<LinkStats>>,
) {
    run_link_with_wake(
        feed,
        source,
        gate,
        rank,
        stats,
        Arc::new(tokio::sync::Notify::new()),
    )
    .await;
}

/// As [run_link], plus a wakeup handle that interrupts retry backoff to dial immediately (used by
/// `open_machine` / elevated interest without tearing down the feed or losing its card cursor).
pub async fn run_link_with_wake<S: CardSource>(
    feed: Feed,
    source: S,
    gate: DialGate,
    rank: DialRank,
    stats: Arc<Mutex<LinkStats>>,
    wake: Arc<tokio::sync::Notify>,
) {
    run_link_with_retry(feed, source, gate, rank, stats, wake, RetryWake::default()).await
}

/// As [run_link_with_wake], with a per-run explicit retry handle.
pub async fn run_link_with_retry<S: CardSource>(
    mut feed: Feed,
    mut source: S,
    gate: DialGate,
    rank: DialRank,
    stats: Arc<Mutex<LinkStats>>,
    wake: Arc<tokio::sync::Notify>,
    retry: RetryWake,
) {
    // An aborted link (the machine left) settles its last dial and its connected flag (review of de97d66fbab, P2 2).
    let _settle = Settle(stats.clone());
    let mut failures = 0u32;
    let mut established = false;
    let mut first = true;
    let mut immediate = false;
    let mut reason = None;
    source.link_status_changed(MachineLinkStatus {
        phase: MachineLinkPhase::Connecting,
        retry_at: None,
        reason: None,
    });
    loop {
        let wait = if first {
            FIRST_DIAL_JITTER.mul_f64(rand::rng().random::<f64>())
        } else if established && failures == 0 {
            // a link that was up and dropped: bounded jittered first retry (500-2500 ms)
            // so a Hub restart does not trigger a synchronized 125-250 ms thundering herd
            established_reconnect_delay(rand::rng().random())
        } else {
            retry_delay(
                f64::from(failures.saturating_sub(1)),
                rand::rng().random(),
                false,
            )
        };
        let initial = first;
        first = false;
        if !immediate {
            let (_registration, requested) = retry.register();
            if !initial {
                source.link_status_changed(MachineLinkStatus {
                    phase: MachineLinkPhase::Reconnecting,
                    retry_at: Some(now_ms().saturating_add(wait.as_millis() as u64)),
                    reason: reason.clone(),
                });
            }
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = wake.notified() => { failures = 0; }
                _ = requested => { failures = 0; }
            }
        }
        if !initial {
            source.link_status_changed(MachineLinkStatus {
                phase: MachineLinkPhase::Reconnecting,
                retry_at: None,
                reason: reason.clone(),
            });
        }
        // Only the first reconnect after a requested replay skips backoff. If that dial fails,
        // the normal retry delay applies rather than spinning on an unavailable peer.
        immediate = false;
        let slot = gate.admit(rank).await;
        let (started_seq, released) = (slot.granted(), slot.released());
        let after = feed.apply(|p| {
            let after = p.resume_from();
            if after.is_none() {
                p.begin_replay();
            }
            (Vec::new(), after)
        });
        stats
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(DialRecord {
                started_ms: now_ms(),
                connected_ms: None,
                failed_ms: None,
                cursor: after.clone(),
                started_seq,
                ended_seq: None,
                released_seq: None,
            });
        stats.lock().unwrap_or_else(|p| p.into_inner()).pending =
            Some(PendingRelease(released.clone()));
        let opened = tokio::time::timeout(OPEN_TIMEOUT, source.open(after))
            .await
            .unwrap_or(Err(LinkError::Timeout));
        let ended_seq = gate.tick();
        drop(slot);
        {
            let mut s = stats.lock().unwrap_or_else(|p| p.into_inner());
            let last = s.last();
            last.ended_seq = Some(ended_seq);
            last.released_seq =
                Some(released.load(std::sync::atomic::Ordering::Acquire)).filter(|r| *r > 0);
            s.pending = None;
        }
        let mut conn = match opened {
            Ok(conn) => conn,
            Err(error) => {
                reason = Some(match error {
                    LinkError::Unreachable => MachineLinkReason::Unreachable,
                    LinkError::Refused => MachineLinkReason::Refused,
                    LinkError::Timeout => MachineLinkReason::Timeout,
                });
                // a replay staged for this attempt is dropped now (review of de97d66fbab, P3 4)
                feed.apply(|p| {
                    p.disconnected();
                    (Vec::new(), ())
                });
                stats
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .last()
                    .failed_ms = Some(now_ms());
                failures = failures.saturating_add(1);
                established = false;
                feed.set_reachable(false);
                continue;
            }
        };
        {
            let mut s = stats.lock().unwrap_or_else(|p| p.into_inner());
            s.last().connected_ms = Some(now_ms());
            s.connected = true;
        }
        feed.set_reachable(true);
        source.link_status_changed(MachineLinkStatus {
            phase: MachineLinkPhase::Connected,
            retry_at: None,
            reason: None,
        });
        failures = 0;
        established = true;
        immediate = pump(&mut feed, &mut conn).await;
        reason = Some(MachineLinkReason::Disconnected);
        feed.apply(|p| {
            p.disconnected();
            (Vec::new(), ())
        });
        stats.lock().unwrap_or_else(|p| p.into_inner()).connected = false;
        feed.set_reachable(false);
    }
}

struct Settle(Arc<Mutex<LinkStats>>);

impl Drop for Settle {
    fn drop(&mut self) {
        let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
        s.connected = false;
        if let Some(last) = s.history.last_mut()
            && last.connected_ms.is_none()
            && last.failed_ms.is_none()
        {
            last.failed_ms = Some(now_ms());
        }
    }
}

/// Applies the connection's frames in windows until it ends, or until the projection wants a full replay (the
/// link then reconnects without a cursor).
async fn pump<C: CardConn>(feed: &mut Feed, conn: &mut C) -> bool {
    let wake = feed.replay_wake();
    loop {
        let first = tokio::select! {
            frame = conn.next() => match frame { Some(frame) => frame, None => return false },
            _ = wake.notified() => {
                if feed.apply(|p| (Vec::new(), p.needs_replay())) { return true; }
                continue;
            }
        };
        let mut batch = vec![first];
        let until = tokio::time::Instant::now() + BATCH_WINDOW;
        let mut ended = false;
        while batch.len() < BATCH_MAX_FRAMES && tokio::time::Instant::now() < until {
            match tokio::time::timeout_at(until, conn.next()).await {
                Ok(Some(frame)) => batch.push(frame),
                Ok(None) => {
                    ended = true;
                    break;
                }
                Err(_) => break,
            }
        }
        let replay = feed.apply(|p| {
            let mut out = Vec::new();
            for frame in batch {
                out.extend(apply(p, frame));
            }
            (out, p.needs_replay())
        });
        if replay {
            return true;
        }
        if ended {
            return false;
        }
    }
}

fn apply(p: &mut MachineCards, frame: SourceFrame) -> Vec<CardChange> {
    match frame {
        SourceFrame::Changed(card) => p.changed(*card),
        SourceFrame::Removed {
            thread_id,
            card_seq,
        } => p.removed(thread_id, card_seq),
        SourceFrame::Reset(epoch) => {
            p.reset(epoch);
            Vec::new()
        }
        SourceFrame::CaughtUp { epoch, card_seq } => p.caught_up(epoch, card_seq),
    }
}

#[cfg(test)]
#[path = "link_tests.rs"]
mod tests;
