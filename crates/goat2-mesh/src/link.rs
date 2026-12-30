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

use crate::cards::{CardChange, MachineCards, ReplayReason};
use crate::connect::{DialGate, DialRank, retry_delay, short_drop_delay};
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

/// While a connected link runs through a relay, it tries this often (plus up to [UPGRADE_JITTER]) to move onto a
/// direct path to its machine (PERF-P1-08): a link that fell back to a relay while a LAN or Tailnet path was briefly
/// gone moves back once the path returns, without a disconnect.
pub const DIRECT_UPGRADE_INTERVAL: Duration = Duration::from_secs(60);

/// A random extra wait before each upgrade attempt, so links that connected together do not try together.
pub const UPGRADE_JITTER: Duration = Duration::from_secs(5);

/// Each open of an upgrade attempt (the direct-only open, then the primary-relay open, each with its subscription) that
/// has not answered after this long is given up; the relayed connection runs on meanwhile and afterwards.
pub const UPGRADE_TIMEOUT: Duration = Duration::from_secs(10);

/// A link that stayed up this long worked: what went wrong before it no longer counts. A link that
/// opens and drops at once is not a success, or a machine that takes every dial and serves none
/// would be dialed forever at the pace of a first retry.
const LINK_STABLE: Duration = Duration::from_secs(30);

/// At least this long between two full replays that only fill freed places. On a machine over the
/// card cap each removed or finished card can ask for one, and a bulk delete asked back to back.
const REFILL_SPACING: Duration = Duration::from_secs(5);

/// A card frame of the remote host's own cards (its `subscribe_cards` without `includeRemote`).
#[derive(Debug, Clone, PartialEq)]
pub enum SourceFrame {
    BotsChanged,
    Changed(Box<ThreadCard>),
    Removed {
        thread_id: ThreadId,
        card_seq: u64,
    },
    /// `cards_reset`: the remote's store answered with another epoch; its cards follow.
    Reset(Epoch),
    /// `group_rollups`: the remote's exact counts per group.
    Rollups(Box<crate::rollups::RollupFrame>),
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
/// `Sync`: a connected link's pump holds the source by reference while an upgrade attempt runs beside the connection.
pub trait CardSource: Send + Sync + 'static {
    type Conn: CardConn;
    fn link_status_changed(&self, _status: MachineLinkStatus) {}
    /// Connect and subscribe from `after` (the remote's own cursor; none: from the start).
    fn open(
        &mut self,
        after: Option<(Epoch, u64)>,
    ) -> impl Future<Output = Result<Self::Conn, LinkError>> + Send;

    /// Opens a candidate connection over a direct path only, subscribed from `after`, for a link whose connection runs
    /// through a relay ([CardConn::relayed]). The candidate is not the link's connection and changes nothing in the
    /// link's state until [CardSource::commit_upgrade] takes it; dropping it uncommitted (an attempt cancelled, or the
    /// projection moved on) changes nothing either. None when no direct path answers, or the source cannot tell (the
    /// default): its links never move.
    fn open_direct(&self, _after: (Epoch, u64)) -> impl Future<Output = Option<Self::Conn>> + Send {
        std::future::ready(None)
    }

    /// Opens a candidate connection on the dialing node's primary relay only, subscribed from `after`, for a link whose
    /// connection runs on another relay (`current_relay`, [CardConn::relay]): a link that fell onto a slow fallback
    /// relay while the primary blinked moves back once the primary carries it again. Like [CardSource::open_direct]
    /// the candidate changes nothing until [CardSource::commit_upgrade] takes it. None when the link already runs on
    /// the primary, the primary does not answer, or the source cannot tell (the default).
    fn open_primary_relay(
        &self,
        _after: (Epoch, u64),
        _current_relay: String,
    ) -> impl Future<Output = Option<Self::Conn>> + Send {
        std::future::ready(None)
    }

    /// Makes `candidate`, from [CardSource::open_direct], the link's connection; the relayed one is dropped right
    /// after. False when the link moved on meanwhile: the candidate is then dropped and the relayed connection stays.
    fn commit_upgrade(&self, _candidate: &mut Self::Conn) -> bool {
        true
    }

    /// Notifies the source when a dial fails or times out (including [OPEN_TIMEOUT] cancellation
    /// after a planned replay kept the previous connection marked connected).
    fn on_open_failed(&self, _error: &LinkError, _was_replacing: bool) {}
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

    /// Whether the machine reports its group rows on this connection. True when not known (the default): the rows it
    /// sent before are then kept.
    fn reports_rollups(&self) -> bool {
        true
    }

    /// True when this connection's session runs through a relay. False when it is direct or not known (the default),
    /// and such a connection never tries to move.
    fn relayed(&self) -> bool {
        false
    }

    /// The URL of the relay this connection runs on, as its path named it; None when it is direct or not known (the
    /// default), and such a connection never tries to move to the primary relay.
    fn relay(&self) -> Option<String> {
        None
    }

    /// Marks this connection as being closed for a planned replay (refill/opened) rather than an
    /// unexpected disconnect, so its `Drop` does not flash the machine offline/unreachable.
    fn mark_replacing(&mut self) {}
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
    /// Attempts to move a relayed connection to a direct path or primary relay, and how many moved it.
    /// They hold no dial gate slot and are not in `history`, which counts the link's own dials.
    pub upgrade_attempts: u64,
    pub upgrades: u64,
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
    /// The dial in progress: the attempt pushes its record before it reads this.
    fn last(&mut self) -> Option<&mut DialRecord> {
        self.history.last_mut()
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
    // Links in a row that opened but did not last LINK_STABLE.
    let mut short_drops = 0u32;
    // The last link ended because its replay was refused, and none has been stable since.
    let mut refused = false;
    let mut last_refill: Option<tokio::time::Instant> = None;
    // Since when the machine has been linked. A link replaced only to refill its cards goes on as the same one.
    let mut up_since: Option<tokio::time::Instant> = None;
    let mut established = false;
    let mut first = true;
    let mut immediate = false;
    let mut planned_replay = false;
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
            // so a Hub restart does not trigger a synchronized 125-250 ms thundering herd; longer
            // when links to this machine keep dropping soon after they open
            short_drop_delay(short_drops, rand::rng().random())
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
                _ = wake.notified() => { failures = 0; short_drops = 0; }
                _ = requested => { failures = 0; short_drops = 0; }
            }
        }
        if !initial && !planned_replay {
            source.link_status_changed(MachineLinkStatus {
                phase: MachineLinkPhase::Reconnecting,
                retry_at: None,
                reason: reason.clone(),
            });
        }
        let was_replacing = planned_replay;
        // Only the first reconnect after a requested replay skips backoff. If that dial fails,
        // the normal retry delay applies rather than spinning on an unavailable peer.
        immediate = false;
        planned_replay = false;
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
            if let Some(last) = s.last() {
                last.ended_seq = Some(ended_seq);
                last.released_seq =
                    Some(released.load(std::sync::atomic::Ordering::Acquire)).filter(|r| *r > 0);
            }
            s.pending = None;
        }
        let mut conn = match opened {
            Ok(conn) => conn,
            Err(error) => {
                source.on_open_failed(&error, was_replacing);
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
                {
                    let mut s = stats.lock().unwrap_or_else(|p| p.into_inner());
                    s.connected = false;
                    if let Some(last) = s.last() {
                        last.failed_ms = Some(now_ms());
                    }
                }
                failures = failures.saturating_add(1);
                established = false;
                up_since = None;
                feed.set_reachable(false);
                continue;
            }
        };
        {
            let mut s = stats.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(last) = s.last() {
                last.connected_ms = Some(now_ms());
            }
            s.connected = true;
        }
        if !conn.reports_rollups() {
            feed.forget_rollups();
        }
        feed.set_reachable(true);
        source.link_status_changed(MachineLinkStatus {
            phase: MachineLinkPhase::Connected,
            retry_at: None,
            reason: None,
        });
        failures = 0;
        established = true;
        let up = *up_since.get_or_insert_with(tokio::time::Instant::now);
        let next_refill = last_refill.map(|at| at + REFILL_SPACING);
        let ended = pump(&mut feed, &mut conn, &source, &stats, next_refill).await;
        let stable = up.elapsed() >= LINK_STABLE;
        if stable {
            short_drops = 0;
            refused = false;
        }
        planned_replay = matches!(ended, Some(ReplayReason::Refill | ReplayReason::Opened));
        if !planned_replay {
            up_since = None;
        }
        immediate = match ended {
            Some(ReplayReason::Refill | ReplayReason::Opened) => {
                last_refill = Some(tokio::time::Instant::now());
                true
            }
            // The replay asked for after a refused one was refused too: wait like a dropped link.
            Some(ReplayReason::Rejected) if !refused => {
                refused = true;
                true
            }
            Some(ReplayReason::Rejected) | None => {
                if !stable {
                    short_drops = short_drops.saturating_add(1);
                }
                false
            }
        };
        feed.apply(|p| {
            p.disconnected();
            (Vec::new(), ())
        });
        if planned_replay {
            conn.mark_replacing();
        } else {
            reason = Some(MachineLinkReason::Disconnected);
            stats.lock().unwrap_or_else(|p| p.into_inner()).connected = false;
            feed.set_reachable(false);
        }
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

/// Upper bound on backoff between repeated failed direct/primary-relay upgrade attempts.
const DIRECT_UPGRADE_MAX_INTERVAL: Duration = Duration::from_secs(600);

/// The wait before the next upgrade attempt: 1x for the first two attempts, then doubles up to
/// [DIRECT_UPGRADE_MAX_INTERVAL] so permanently relayed links do not probe every 60 s forever.
fn upgrade_wait(consecutive_failures: u32) -> Duration {
    let shift = consecutive_failures.saturating_sub(1).min(4);
    let base = DIRECT_UPGRADE_INTERVAL
        .saturating_mul(1u32 << shift)
        .min(DIRECT_UPGRADE_MAX_INTERVAL);
    base + UPGRADE_JITTER.mul_f64(rand::rng().random::<f64>())
}

/// An upgrade attempt in flight: the direct candidate's open, and the cursor it subscribed from.
type Attempt<'a, C> = (
    std::pin::Pin<Box<dyn Future<Output = Option<C>> + Send + 'a>>,
    Epoch,
);

/// Applies the connection's frames in windows until it ends (None), or until the projection wants a full replay
/// (the link then reconnects without a cursor). A replay that only fills freed places waits until `next_refill`,
/// with the connection serving on.
///
/// While the connection runs through a relay it also tries, every [DIRECT_UPGRADE_INTERVAL], to move onto a direct
/// path (PERF-P1-08), or, when none answers and the connection runs on another relay than the dialing node's primary,
/// onto the primary relay. The attempt runs beside the connection, which keeps delivering frames and answering pings,
/// and subscribes from the projection's cursor at that moment. Its candidate replaces the connection only when the
/// projection still resumes under that cursor's epoch (no replay or reset began meanwhile) and the source commits it;
/// frames the old connection delivered after that cursor arrive again on the new one and the per-card fences drop the
/// repeats. Anything else drops the candidate and the relayed connection runs on.
async fn pump<S: CardSource>(
    feed: &mut Feed,
    conn: &mut S::Conn,
    source: &S,
    stats: &Arc<Mutex<LinkStats>>,
    next_refill: Option<tokio::time::Instant>,
) -> Option<ReplayReason> {
    let wake = feed.replay_wake();
    // The replay the projection wants now, unless it has to wait.
    let due = |reason: Option<ReplayReason>| {
        let early = next_refill.is_some_and(|at| tokio::time::Instant::now() < at);
        reason.filter(|reason| *reason != ReplayReason::Refill || !early)
    };
    // A refill is waiting for `next_refill`.
    let mut waiting = false;
    let mut upgrade_failures = 0u32;
    let mut try_at = tokio::time::Instant::now() + upgrade_wait(0);
    let mut attempt: Option<Attempt<'_, S::Conn>> = None;
    loop {
        let first = tokio::select! {
            frame = conn.next() => match frame { Some(frame) => frame, None => return None },
            _ = wake.notified() => {
                let wanted = feed.apply(|p| (Vec::new(), p.replay_reason()));
                if let Some(reason) = due(wanted) { return Some(reason); }
                waiting = wanted.is_some();
                continue;
            }
            _ = tokio::time::sleep_until(next_refill.unwrap_or(try_at)), if waiting => {
                waiting = false;
                if let Some(reason) = feed.apply(|p| (Vec::new(), p.replay_reason())) {
                    return Some(reason);
                }
                continue;
            }
            _ = tokio::time::sleep_until(try_at), if attempt.is_none() => {
                try_at = tokio::time::Instant::now() + upgrade_wait(upgrade_failures);
                if !conn.relayed() {
                    continue;
                }
                let Some(after) = feed.apply(|p| (Vec::new(), p.resume_from())) else {
                    continue;
                };
                stats.lock().unwrap_or_else(|p| p.into_inner()).upgrade_attempts += 1;
                let epoch = after.0.clone();
                let relay = conn.relay();
                // Direct first; the primary relay only when no direct path answered. Each gets its own bound, so a
                // direct candidate that stalls (a blackholed LAN or Tailnet address) never keeps the primary from
                // being asked.
                let open = async move {
                    if let Ok(Some(candidate)) =
                        tokio::time::timeout(UPGRADE_TIMEOUT, source.open_direct(after.clone())).await
                    {
                        return Some(candidate);
                    }
                    let relay = relay?;
                    tokio::time::timeout(UPGRADE_TIMEOUT, source.open_primary_relay(after, relay))
                        .await
                        .ok()
                        .flatten()
                };
                attempt = Some((Box::pin(open), epoch));
                continue;
            }
            candidate = async {
                match attempt.as_mut() {
                    Some((future, epoch)) => Some((future.as_mut().await, epoch.clone())),
                    None => None,
                }
            }, if attempt.is_some() => {
                let Some((candidate, epoch)) = candidate else { continue };
                attempt = None;
                let mut upgraded = false;
                if let Some(mut candidate) = candidate {
                    let same = feed.apply(|p| (Vec::new(), p.resume_from()))
                        .is_some_and(|(now, _)| now == epoch);
                    if same && source.commit_upgrade(&mut candidate) {
                        *conn = candidate;
                        stats.lock().unwrap_or_else(|p| p.into_inner()).upgrades += 1;
                        upgraded = true;
                    }
                }
                upgrade_failures = if upgraded { 0 } else { upgrade_failures.saturating_add(1) };
                try_at = tokio::time::Instant::now() + upgrade_wait(upgrade_failures);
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
        if batch
            .iter()
            .any(|frame| matches!(frame, SourceFrame::BotsChanged))
        {
            feed.bots_changed();
        }
        let mut rollups = Vec::new();
        let wanted = feed.apply(|p| {
            let mut out = Vec::new();
            for frame in batch {
                match frame {
                    SourceFrame::Rollups(frame) => rollups.push(*frame),
                    frame => out.extend(apply(p, frame)),
                }
            }
            (out, p.replay_reason())
        });
        feed.rollups(rollups);
        if let Some(reason) = due(wanted) {
            return Some(reason);
        }
        waiting = wanted.is_some();
        if ended {
            return None;
        }
    }
}

fn apply(p: &mut MachineCards, frame: SourceFrame) -> Vec<CardChange> {
    match frame {
        SourceFrame::BotsChanged | SourceFrame::Rollups(_) => Vec::new(),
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

#[cfg(test)]
#[path = "link_upgrade_tests.rs"]
mod upgrade_tests;

#[cfg(test)]
mod p0_inbox_and_storm_tests {
    use super::*;
    use crate::remote::{RemoteCards, RemoteEvent};
    use goat2_contracts::{MachineRef, NeedsYou, RequestKind, ThreadStatus};
    use std::num::NonZeroUsize;
    use tokio::sync::mpsc;

    const CARD_JSON: &str =
        include_str!("../../goat2-contracts/tests/fixtures/thread_card/example.json");
    const TS: &str = "2026-12-29T00:00:00Z";

    fn make_card(id: &str, seq: u64, at: &str, ask: bool) -> ThreadCard {
        let mut c: ThreadCard = serde_json::from_str(CARD_JSON).unwrap();
        c.id = ThreadId::new(id);
        c.card_seq = seq;
        c.updated_at = at.into();
        c.status = if ask {
            ThreadStatus::NeedsYou
        } else {
            ThreadStatus::Idle
        };
        c.needs_you = ask.then(|| NeedsYou {
            kind: RequestKind::Approval,
            summary: format!("Approve {id}"),
            request_id: Some(goat2_contracts::RequestId::new(format!("req-{id}"))),
        });
        c.needs_you_at = ask.then(|| at.into());
        c.open_asks = u32::from(ask);
        c
    }

    fn peer(node: &str) -> MachineRef {
        MachineRef {
            node_id: node.into(),
            name: node.into(),
        }
    }

    type OpenReply =
        tokio::sync::oneshot::Sender<Result<mpsc::UnboundedReceiver<SourceFrame>, LinkError>>;

    struct ScriptedSource {
        opened: mpsc::UnboundedSender<(Option<(Epoch, u64)>, OpenReply)>,
    }

    struct ChanConn(mpsc::UnboundedReceiver<SourceFrame>);
    impl CardConn for ChanConn {
        async fn next(&mut self) -> Option<SourceFrame> {
            self.0.recv().await
        }
    }

    impl CardSource for ScriptedSource {
        type Conn = ChanConn;
        async fn open(&mut self, after: Option<(Epoch, u64)>) -> Result<ChanConn, LinkError> {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let _ = self.opened.send((after, tx));
            rx.await
                .unwrap_or(Err(LinkError::Unreachable))
                .map(ChanConn)
        }
    }

    #[test]
    fn detached_and_hydrated_peers_retain_remote_inbox_items() {
        let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
        let mut feed = hub.attach(peer("alpha")).unwrap();
        feed.apply(|p| {
            let mut out = p.changed(make_card("thr-a", 1, TS, true));
            out.extend(p.caught_up(Epoch::new("ep-a"), 1));
            (out, ())
        });
        assert_eq!(hub.inbox_snapshot().len(), 1);

        // Policy detach (LRU / Summary / idle / relay rotate) must NOT vanish inbox items.
        assert!(hub.detach("alpha"));
        assert_eq!(
            hub.inbox_snapshot().len(),
            1,
            "detached reachable peer must retain remote inbox items"
        );

        // Reattaching while dialing keeps inbox items visible.
        let mut reattached = hub.attach(peer("alpha")).unwrap();
        assert_eq!(
            hub.inbox_snapshot().len(),
            1,
            "reattaching peer must retain remote inbox items while dialing"
        );

        // Explicit unreachable on an attached link STILL excludes offline peer (B-F08).
        reattached.set_reachable(false);
        assert_eq!(
            hub.inbox_snapshot().len(),
            0,
            "genuinely unreachable attached peer must be excluded (B-F08)"
        );

        // Hydrated detached peer from disk cache surfaces persisted inbox items immediately.
        hub.hydrate_detached(
            peer("beta"),
            Epoch::new("ep-b"),
            1,
            vec![make_card("thr-b", 1, TS, true)],
        )
        .unwrap();
        assert_eq!(
            hub.inbox_snapshot().len(),
            1,
            "hydrated detached peer must expose persisted inbox items"
        );

        // Unlinked peer surfaces Plane-1 live-head inbox items and reconciles detached peers.
        hub.set_unlinked_inbox(
            peer("gamma"),
            vec![Arc::new(make_card("thr-g", 0, TS, true))],
            0,
        );
        assert_eq!(hub.inbox_snapshot().len(), 2);
        hub.set_unlinked_inbox(
            peer("beta"),
            vec![Arc::new(make_card("thr-b2", 0, TS, true))],
            0,
        );
        let snap = hub.inbox_snapshot();
        let beta = snap.iter().find(|m| m.machine.node_id == "beta").unwrap();
        assert_eq!(beta.cards.len(), 1);
        assert_eq!(beta.cards[0].id, ThreadId::new("thr-b2"));
        // Attached unreachable peer `alpha` must NOT resurrect via unlinked inbox fallback.
        hub.set_unlinked_inbox(
            peer("alpha"),
            vec![Arc::new(make_card("thr-a", 0, TS, true))],
            0,
        );
        assert!(
            hub.inbox_snapshot()
                .iter()
                .all(|m| m.machine.node_id != "alpha")
        );

        // C-Gate R1 P1 #1b: clear_unlinked_inbox clears detached inbox_retained (B-F08).
        hub.clear_unlinked_inbox("beta");
        assert!(
            hub.inbox_snapshot()
                .iter()
                .all(|m| m.machine.node_id != "beta")
        );

        // C-Gate R1 P1 #1c: unreachable-then-detached peer recovering via set_unlinked_inbox reappears.
        assert!(hub.detach("alpha"));
        hub.set_unlinked_inbox(
            peer("alpha"),
            vec![Arc::new(make_card("thr-a-rec", 0, TS, true))],
            0,
        );
        assert!(
            hub.inbox_snapshot().iter().any(
                |m| m.machine.node_id == "alpha" && m.cards[0].id == ThreadId::new("thr-a-rec")
            )
        );

        // C-Gate R1 P1 #2: freshly attaching an unlinked peer keeps Plane-1 items visible until synced/failed.
        let mut feed_g = hub.attach(peer("gamma")).unwrap();
        assert!(
            hub.inbox_snapshot()
                .iter()
                .any(|m| m.machine.node_id == "gamma")
        );
        feed_g.set_reachable(false);
        assert!(
            hub.inbox_snapshot()
                .iter()
                .all(|m| m.machine.node_id != "gamma")
        );
    }

    #[tokio::test(start_paused = true)]
    async fn planned_refill_keeps_remote_inbox_visible_until_reconnect_fails() {
        let hub = RemoteCards::new(NonZeroUsize::new(2).unwrap());
        let (opened_tx, mut opened_rx) = mpsc::unbounded_channel();
        let stats = Arc::new(Mutex::new(LinkStats::default()));
        let task = tokio::spawn(run_link(
            hub.attach(peer("m")).unwrap(),
            ScriptedSource { opened: opened_tx },
            DialGate::default(),
            DialRank::Direct,
            stats.clone(),
        ));

        let (_, reply1) = tokio::time::timeout(Duration::from_secs(5), opened_rx.recv())
            .await
            .expect("first open")
            .unwrap();
        let (tx1, rx1) = mpsc::unbounded_channel();
        reply1.send(Ok(rx1)).unwrap();
        let mut events = hub.subscribe();
        for (id, seq, at, ask) in [
            ("ask-1", 1, "2026-12-29T00:00:02Z", true),
            ("hot-1", 2, "2026-12-29T00:00:04Z", false),
            ("hot-2", 3, "2026-12-29T00:00:03Z", false),
            ("cold-1", 4, "2026-12-29T00:00:01Z", false),
        ] {
            tx1.send(SourceFrame::Changed(Box::new(make_card(id, seq, at, ask))))
                .unwrap();
        }
        tx1.send(SourceFrame::CaughtUp {
            epoch: Epoch::new("ep"),
            card_seq: 4,
        })
        .unwrap();
        while !matches!(
            events.recv().await.unwrap(),
            RemoteEvent::Changes { synced: true, .. }
        ) {}
        assert_eq!(hub.inbox_snapshot().len(), 1);
        assert!(hub.counters()[0].omitted >= 1, "at least one omitted card");

        // Removing a held quiet card triggers a planned Refill replay.
        tx1.send(SourceFrame::Removed {
            thread_id: ThreadId::new("hot-1"),
            card_seq: 5,
        })
        .unwrap();
        let (after2, reply2) = tokio::time::timeout(Duration::from_secs(5), opened_rx.recv())
            .await
            .expect("refill open")
            .unwrap();
        assert_eq!(after2, None, "refill replays from scratch");
        assert_eq!(hub.inbox_snapshot().len(), 1);
        assert!(hub.answer_one("m").unwrap().reachable);

        // If the refill open actually FAILS, then the peer becomes unreachable and inbox hides it.
        reply2.send(Err(LinkError::Unreachable)).unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!hub.answer_one("m").unwrap().reachable);
        assert_eq!(hub.inbox_snapshot().len(), 0);
        task.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn failed_upgrade_attempts_back_off_after_second_failure() {
        struct RelayedNone(
            mpsc::UnboundedSender<mpsc::UnboundedSender<SourceFrame>>,
            Arc<Mutex<Vec<tokio::time::Instant>>>,
        );
        struct RConn(mpsc::UnboundedReceiver<SourceFrame>);
        impl CardConn for RConn {
            async fn next(&mut self) -> Option<SourceFrame> {
                self.0.recv().await
            }
            fn relayed(&self) -> bool {
                true
            }
        }
        impl CardSource for RelayedNone {
            type Conn = RConn;
            async fn open(&mut self, _: Option<(Epoch, u64)>) -> Result<RConn, LinkError> {
                let (tx, rx) = mpsc::unbounded_channel();
                let _ = self.0.send(tx);
                Ok(RConn(rx))
            }
            fn open_direct(&self, _: (Epoch, u64)) -> impl Future<Output = Option<RConn>> + Send {
                self.1.lock().unwrap().push(tokio::time::Instant::now());
                std::future::ready(None)
            }
        }
        let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
        let (opened_tx, mut opened_rx) = mpsc::unbounded_channel();
        let attempts = Arc::new(Mutex::new(Vec::new()));
        let task = tokio::spawn(run_link(
            hub.attach(peer("relayed")).unwrap(),
            RelayedNone(opened_tx, attempts.clone()),
            DialGate::default(),
            DialRank::Relayed,
            Arc::new(Mutex::new(LinkStats::default())),
        ));
        let tx = opened_rx.recv().await.unwrap();
        tx.send(SourceFrame::CaughtUp {
            epoch: Epoch::new("e"),
            card_seq: 1,
        })
        .unwrap();
        // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
        tokio::time::sleep(Duration::from_secs(30 * 60)).await;
        let n = attempts.lock().unwrap().len();
        assert!((4..=10).contains(&n), "backed off attempts in 30m: {n}");
        task.abort();
    }
}
