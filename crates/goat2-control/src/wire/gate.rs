//! Paces the dials to peers that do not answer, for [`super::StreamTransport::gated`].
//!
//! openraft sends a heartbeat and a replication attempt to every member for as long as this node
//! leads, and gives each a deadline shorter than a slow dial. Without a memory every one of them
//! dials a machine that is off, for days, and a dial slower than one deadline never completes.
//! Here a dial runs on its own task, shared by the calls that need it, and after failures the next
//! append or snapshot call is refused as `Unreachable` until a wait ends.
//!
//! Safety. Votes, leadership transfers, proposals and watches never wait and never join a dial an
//! append started. Silence counts from the first failure of a streak, and only an answered request
//! ends a streak. A voter (or a peer whose role is unknown) is not paced before the streak is
//! longer than [`ControlTimings::leaderless_ms`]: the election its silence can cause is due by
//! then. Learners never campaign. A refused call reports no progress to openraft, so it cannot
//! extend the leader's lease.

use std::collections::HashMap;
use std::io;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use futures_util::FutureExt;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::{DEFAULT_STALL, Dialer, Line, LocalRefusal, exchange, run_client_line};
use crate::node::ControlTimings;
use crate::transport::{
    PeerRoles, RaftReply, RaftRequest, RaftResponse, RaftRpc, SnapshotChunkReply, TransportError,
};
use crate::types::NodeId;

/// Longest a dial to a learner may take. Nobody waits for it with an election pending.
const LEARNER_DIAL: Duration = DEFAULT_STALL;
/// Longest wait before a learner is dialled again: adding a machine again has 20 s to catch up.
const LEARNER_WAIT: Duration = Duration::from_secs(15);
/// How long an admission waits for a learner to catch up. A learner silent for less may be
/// joining right now.
const LEARNER_ADMISSION: Duration = Duration::from_secs(20);
/// Time between two reports about a peer that stays unreachable.
pub(super) const REPORT_EVERY: Duration = Duration::from_secs(5 * 60);

/// What the owner of the transport is told about a peer, instead of one line per failed call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerReport {
    pub target: NodeId,
    /// The peer's machine id.
    pub addr: String,
    pub kind: PeerReportKind,
    /// Since the first call of this outage that got no usable answer.
    pub silent_for: Duration,
    /// How many calls failed in this outage: empty appends, or for the kinds about replication
    /// those that carry entries or a snapshot.
    pub failed_calls: u64,
    /// Outages of this kind that ended without a report since the last one.
    pub unreported_outages: u32,
    /// The latest failure (empty at the end of an outage).
    pub error: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerReportKind {
    /// First report of an outage.
    Unreachable,
    /// The same outage, five minutes after the last report.
    StillUnreachable,
    /// The peer answers again after a reported outage.
    Recovered,
    /// The peer answers, but for longer than any failover takes no entry or snapshot reached it.
    NotReplicating,
    StillNotReplicating,
    /// Entries reach the peer again after such a report.
    ReplicatingAgain,
}

impl PeerReportKind {
    /// The same moment of an outage of replication.
    fn of_entries(self) -> Self {
        match self {
            Self::Unreachable => Self::NotReplicating,
            Self::StillUnreachable => Self::StillNotReplicating,
            Self::Recovered => Self::ReplicatingAgain,
            entries => entries,
        }
    }
}

pub(super) type Reporter = Box<dyn Fn(PeerReport) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Voter,
    Learner,
    Unknown,
}

fn role_of(roles: &PeerRoles, id: NodeId) -> Role {
    if roles.voters.contains(&id) {
        Role::Voter
    } else if roles.learners.contains(&id) {
        Role::Learner
    } else {
        Role::Unknown
    }
}

struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A dial in progress. Its task ends with it.
struct Dial {
    id: u64,
    started: Instant,
    epoch: u64,
    /// How it ended: with a line, which is installed first, or why not. Closed without a value when
    /// the dial was replaced.
    ended: watch::Receiver<Option<DialEnd>>,
    _task: AbortOnDrop,
}

type DialEnd = Result<(), String>;

/// Which dial a call relies on.
struct Slot {
    index: usize,
    /// The call has to start it, in place of any dial that is there.
    start: bool,
    /// When that dial will be too old to rely on.
    look_again: Option<Instant>,
}

/// Slot of the dial that votes, transfers, proposals and watches share.
const URGENT: usize = 0;
/// Slots of the dials that appends and snapshots share (see [`PeerState::slot`]).
const PACED: std::ops::Range<usize> = 1..3;

struct Streak {
    since: Instant,
    failures: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    /// An append without entries.
    Heartbeat,
    /// An append with entries, or a snapshot.
    Entries,
}

#[derive(Clone, Copy)]
struct Outage {
    since: Instant,
    last_failure: Instant,
    failed_calls: u64,
    reported: bool,
    /// Outages before this one that nobody heard of.
    unreported_before: u32,
}

/// One report to make.
struct Said {
    kind: PeerReportKind,
    outage: Outage,
    silent: Duration,
}

impl Said {
    fn of_entries(self) -> Self {
        Self {
            kind: self.kind.of_entries(),
            ..self
        }
    }
}

/// The outages of one kind of call: each is reported once, then every [`REPORT_EVERY`], then at its
/// end.
#[derive(Default)]
struct Outages {
    outage: Option<Outage>,
    last_report: Option<Instant>,
    unreported: u32,
}

impl Outages {
    /// Calls come every few seconds while this node leads. A failure this long after the last one
    /// follows a time in which nobody called, and starts another outage.
    fn failed(&mut self, now: Instant, blip: Duration, lasting: Duration) {
        if let Some(old) = self.outage.filter(|old| now - old.last_failure > lasting) {
            self.unreported += u32::from(!old.reported && old.last_failure - old.since >= blip);
            self.outage = None;
        }
        let outage = self.outage.get_or_insert(Outage {
            since: now,
            last_failure: now,
            failed_calls: 0,
            reported: false,
            unreported_before: 0,
        });
        outage.failed_calls += 1;
        outage.last_failure = now;
    }

    /// The report that is due after a failure. An outage shorter than `blip` is not worth a line,
    /// and one that follows a report within [`REPORT_EVERY`] only once it is longer than `lasting`: a
    /// peer that comes and goes does not fill the log, and one that went for good is not last heard
    /// of as answering.
    fn due(&mut self, now: Instant, blip: Duration, lasting: Duration) -> Option<Said> {
        let outage = self.outage.as_mut()?;
        let silent = now - outage.since;
        let quiet = self.last_report.is_none_or(|t| now - t >= REPORT_EVERY);
        if silent < blip || !(quiet || (!outage.reported && silent > lasting)) {
            return None;
        }
        let kind = if std::mem::replace(&mut outage.reported, true) {
            PeerReportKind::StillUnreachable
        } else {
            PeerReportKind::Unreachable
        };
        outage.unreported_before = std::mem::take(&mut self.unreported);
        self.last_report = Some(now);
        Some(Said {
            kind,
            outage: *outage,
            silent,
        })
    }

    /// An answer. After a time without calls the outage ended with its last failure.
    fn ended(&mut self, now: Instant, blip: Duration, lasting: Duration) -> Option<Said> {
        let mut outage = self.outage.take()?;
        let idle = now - outage.last_failure > lasting;
        let silent = if idle { outage.last_failure } else { now } - outage.since;
        if !outage.reported {
            self.unreported += u32::from(silent >= blip);
            return None;
        }
        outage.unreported_before = 0;
        Some(Said {
            kind: PeerReportKind::Recovered,
            outage,
            silent,
        })
    }
}

struct PeerState {
    addr: String,
    role: Role,
    removed: bool,
    /// The leader term of the latest append.
    term: u64,
    /// Grows with every reset: a failure of an older dial or line sets no wait.
    epoch: u64,
    streak: Option<Streak>,
    wait_until: Option<Instant>,
    /// Why the latest dial or line failed.
    last_failure: String,
    /// The latest failure was a dial that ended with a refusal before its limit.
    refuses: bool,
    next_dial: u64,
    dials: [Option<Dial>; 3],
    line_task: Option<AbortOnDrop>,
    contact: Outages,
    copying: Outages,
}

struct Peer {
    line: watch::Sender<Option<Line>>,
    state: Mutex<PeerState>,
}

impl Peer {
    fn new(addr: &str, role: Role) -> Self {
        Self {
            line: watch::Sender::new(None),
            state: Mutex::new(PeerState {
                addr: addr.to_owned(),
                role,
                removed: false,
                term: 0,
                epoch: 0,
                streak: None,
                wait_until: None,
                last_failure: String::new(),
                refuses: false,
                next_dial: 0,
                dials: [None, None, None],
                line_task: None,
                contact: Outages::default(),
                copying: Outages::default(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, PeerState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open_line(&self) -> Option<Line> {
        self.line.borrow().clone().filter(|line| !line.is_closed())
    }

    /// Ends the line and the dials of this peer.
    fn close(&self, state: &mut PeerState) {
        state.reset();
        state.dials = [None, None, None];
        state.line_task = None;
        self.line.send_replace(None);
    }

    /// Puts `stream` in use. The line's task holds no strong reference to the peer: the peer owns
    /// the task.
    fn install<D: Dialer>(
        self: &Arc<Self>,
        state: &mut PeerState,
        stream: D::Stream,
        epoch: u64,
        stall: Duration,
        timings: ControlTimings,
    ) {
        let (tx, rx) = mpsc::channel(64);
        let peer = Arc::downgrade(self);
        let task = tokio::spawn(async move {
            let answered = || {
                if let Some(peer) = peer.upgrade() {
                    peer.lock().answered();
                }
            };
            let all_answered = run_client_line(stream, rx, stall, answered).await;
            if !all_answered && let Some(peer) = peer.upgrade() {
                peer.lock().failed(epoch, "it hung up on a call", timings);
            }
        });
        state.line_task = Some(AbortOnDrop(task.abort_handle()));
        self.line.send_replace(Some(tx));
    }
}

impl PeerState {
    fn reset(&mut self) {
        self.epoch += 1;
        self.answered();
    }

    fn answered(&mut self) {
        self.streak = None;
        self.wait_until = None;
    }

    fn failed(&mut self, epoch: u64, why: &str, timings: ControlTimings) {
        if epoch != self.epoch {
            return;
        }
        why.clone_into(&mut self.last_failure);
        self.refuses = false;
        let now = Instant::now();
        let streak = self.streak.get_or_insert(Streak {
            since: now,
            failures: 0,
        });
        streak.failures += 1;
        let silent = now - streak.since;
        let election = Duration::from_millis(timings.election_min_ms);
        let wait = match self.role {
            Role::Learner => streak.failures.checked_sub(2).map(|doublings| {
                let longest = if silent < LEARNER_ADMISSION {
                    election
                } else {
                    LEARNER_WAIT
                };
                Duration::from_millis(timings.heartbeat_ms)
                    .saturating_mul(1 << doublings.min(16))
                    .min(longest)
            }),
            Role::Voter | Role::Unknown => {
                (silent > Duration::from_millis(timings.leaderless_ms())).then_some(election)
            }
        };
        self.wait_until = wait.map(|wait| now + shortened(wait));
    }

    /// The dial a call relies on.
    ///
    /// While a voter's silence is shorter than any failover, or a learner may be joining, an append
    /// does not rely on a dial older than an append's deadline: after a relay restart that one can
    /// hang to its limit while the relay is back, and the voter would campaign or the admission run
    /// out. It starts a second one and leaves the first to its end, for a path that is only slow.
    /// With two running (direct timings, where a dial's limit is longer than three heartbeats) it
    /// replaces a voter's newer one, so that the older one still gets its whole time.
    fn slot(&self, paced: bool, timings: ControlTimings) -> Slot {
        let running = |slot: &usize| {
            let dial = self.dials[*slot].as_ref();
            // A task that is gone without a result does not hold its slot.
            dial.is_some_and(|dial| dial.epoch == self.epoch && dial.ended.has_changed().is_ok())
        };
        if !paced {
            return Slot {
                index: URGENT,
                start: !running(&URGENT),
                look_again: None,
            };
        }
        let mut deadline = Duration::from_millis(timings.heartbeat_ms * 3 / 4);
        if self.refuses && self.streak.is_some() {
            // The path answered at once a moment ago, so a dial that takes long hangs.
            deadline = deadline.min(refusal_pause(timings));
        }
        let now = Instant::now();
        let started = |slot: usize| Some((self.dials[slot].as_ref()?.started, slot));
        let newest = PACED.clone().filter(running).filter_map(started).max();
        let Some((started, newest)) = newest else {
            return Slot {
                index: PACED.start,
                start: true,
                look_again: Some(now + deadline),
            };
        };
        let free = PACED.clone().find(|slot| !running(slot));
        let (hurry, next) = match self.role {
            Role::Learner => (LEARNER_ADMISSION, free),
            Role::Voter | Role::Unknown => (
                Duration::from_millis(timings.leaderless_ms()),
                free.or(Some(newest)),
            ),
        };
        let streak = self.streak.as_ref();
        let hurries = streak.is_none_or(|streak| now - streak.since <= hurry);
        let too_old = started + deadline;
        match next {
            Some(index) if hurries && now >= too_old => Slot {
                index,
                start: true,
                look_again: Some(now + deadline),
            },
            _ => Slot {
                index: newest,
                start: false,
                look_again: Some(too_old).filter(|at| hurries && *at > now),
            },
        }
    }

    /// Whether an append to this voter, which just refused a dial, dials once more after
    /// [`refusal_pause`]. Pen goes on refusing for up to 2 s after the voter is back. With the wait for
    /// the next heartbeat on top, a relay restart that ended in time could still cause an election.
    fn dials_again(&self, timings: ControlTimings) -> bool {
        let short = Duration::from_millis(timings.leaderless_ms());
        let streak = self.streak.as_ref();
        self.refuses
            && self.role != Role::Learner
            && streak.is_some_and(|streak| streak.since.elapsed() <= short)
    }

    fn dial_limit(&self, timings: ControlTimings) -> Duration {
        match self.role {
            Role::Learner => LEARNER_DIAL,
            Role::Voter | Role::Unknown => Duration::from_millis(timings.election_min_ms),
        }
    }
}

/// The time between two dials of one append to a voter that refuses them. On direct timings it is
/// longer than an append may take, so there is only one.
fn refusal_pause(timings: ControlTimings) -> Duration {
    Duration::from_millis(timings.election_min_ms / 4)
}

/// Takes up to a quarter off, so that peers lost together are not dialled together for good.
fn shortened(wait: Duration) -> Duration {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let random = RandomState::new().build_hasher().finish() % 1_000;
    wait - wait.mul_f64(random as f64 / 4_000.0)
}

/// The leader's term of a call that may be refused and what it carries, or `None` for a call that
/// always dials.
fn paced(rpc: &RaftRpc) -> Option<(u64, Call)> {
    match rpc {
        RaftRpc::Append(append) if append.entries.is_empty() => {
            Some((append.vote.leader_id.term, Call::Heartbeat))
        }
        RaftRpc::Append(append) => Some((append.vote.leader_id.term, Call::Entries)),
        RaftRpc::Snapshot { vote, .. } | RaftRpc::SnapshotChunk { vote, .. } => {
            Some((vote.leader_id.term, Call::Entries))
        }
        RaftRpc::Vote(_)
        | RaftRpc::PreVote(_)
        | RaftRpc::TransferLeader(_)
        | RaftRpc::ControlPropose { .. }
        | RaftRpc::ControlWatch { .. } => None,
    }
}

/// What a call proves. An accepted snapshot chunk is not a snapshot yet: like a heartbeat, it
/// only shows that the peer answers.
fn delivered(result: &Result<RaftResponse, TransportError>, call: Call) -> Call {
    match result {
        Ok(RaftResponse::Reply(RaftReply::SnapshotChunk(Ok(SnapshotChunkReply::Accepted {
            ..
        })))) => Call::Heartbeat,
        _ => call,
    }
}

/// Why openraft will count this answer as a failed call, if it will.
fn refusal(response: &RaftResponse) -> Option<String> {
    match response {
        RaftResponse::Unauthorized => Some("it does not accept this machine's Raft calls".into()),
        RaftResponse::OtherLineage { .. } => Some("it belongs to another control record".into()),
        RaftResponse::Reply(RaftReply::Append(Err(e))) => Some(e.to_string()),
        RaftResponse::Reply(RaftReply::SnapshotChunk(Err(e))) => Some(e.to_string()),
        RaftResponse::Reply(RaftReply::SnapshotChunk(Ok(SnapshotChunkReply::Rejected {
            reason,
        }))) => Some(format!("it rejected a snapshot chunk: {reason}")),
        RaftResponse::Reply(_) => None,
    }
}

#[derive(Default)]
struct Registry {
    roles: PeerRoles,
    peers: HashMap<NodeId, Arc<Peer>>,
}

pub(super) struct Gate<D: Dialer> {
    dialer: Arc<D>,
    stall: Duration,
    timings: ControlTimings,
    report: Reporter,
    registry: Mutex<Registry>,
}

impl<D: Dialer> Gate<D> {
    pub(super) fn new(
        dialer: Arc<D>,
        stall: Duration,
        timings: ControlTimings,
        report: Reporter,
    ) -> Self {
        Self {
            dialer,
            stall,
            timings,
            report,
            registry: Mutex::default(),
        }
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn peer(&self, target: NodeId, addr: &str) -> Arc<Peer> {
        let mut registry = self.registry();
        let role = role_of(&registry.roles, target);
        let peer = registry
            .peers
            .entry(target)
            .or_insert_with(|| Arc::new(Peer::new(addr, role)))
            .clone();
        drop(registry);
        let mut state = peer.lock();
        if state.addr != addr {
            // The id moved to another machine: nothing known about the old one applies.
            peer.close(&mut state);
            addr.clone_into(&mut state.addr);
        }
        drop(state);
        peer
    }

    pub(super) fn set_peers(&self, roles: &PeerRoles) {
        let mut registry = self.registry();
        registry.roles = roles.clone();
        let is_member = |id: &NodeId| roles.voters.contains(id) || roles.learners.contains(id);
        registry.peers.retain(|id, peer| {
            let mut state = peer.lock();
            if is_member(id) {
                state.role = role_of(roles, *id);
                state.reset();
                return true;
            }
            state.removed = true;
            peer.close(&mut state);
            false
        });
    }

    pub(super) fn retry_now(&self, target: NodeId) {
        let peer = self.registry().peers.get(&target).cloned();
        if let Some(peer) = peer {
            peer.lock().reset();
        }
    }

    pub(super) async fn call(
        &self,
        target: NodeId,
        addr: &str,
        request: RaftRequest,
    ) -> Result<RaftResponse, TransportError> {
        let peer = self.peer(target, addr);
        let Some((term, kind)) = paced(&request.rpc) else {
            let line = self.line(&peer, target, false).await?;
            return exchange(line, request).await;
        };
        {
            let mut state = peer.lock();
            if state.term < term {
                state.term = term;
                state.answered();
            }
        }
        let mut attempt = Attempt {
            gate: self,
            peer: &peer,
            target,
            call: kind,
            started: Instant::now(),
            ended: false,
        };
        let result = match self.line(&peer, target, true).await {
            Ok(line) => exchange(line, request).await,
            Err(e) => Err(e),
        };
        attempt.ended = true;
        let failure = match &result {
            Ok(response) => refusal(response),
            Err(TransportError::Unreachable(why) | TransportError::Network(why)) => {
                Some(why.clone())
            }
        };
        self.note(&peer, target, delivered(&result, kind), failure);
        result
    }

    /// Counts a call the owner of this transport refused before it came here.
    pub(super) fn note_refused(&self, target: NodeId, addr: &str, rpc: &RaftRpc, why: &str) {
        if let Some((_, call)) = paced(rpc) {
            self.note(&self.peer(target, addr), target, call, Some(why.to_owned()));
        }
    }

    /// The open line to the peer, from a dial if there is none.
    async fn line(
        &self,
        peer: &Arc<Peer>,
        target: NodeId,
        paced: bool,
    ) -> Result<Line, TransportError> {
        let mut lines = peer.line.subscribe();
        // A dial this call joined can be older than the peer's return, so its failure is not the
        // last word: the call then dials itself.
        let mut tries = 0;
        while tries < 3 {
            let (mut ended, joined, look_again) = {
                let mut state = peer.lock();
                if let Some(line) = peer.open_line() {
                    return Ok(line);
                }
                if state.removed {
                    return Err(TransportError::Unreachable("no longer a member".into()));
                }
                let now = Instant::now();
                if paced && let Some(until) = state.wait_until.filter(|until| *until > now) {
                    return Err(TransportError::Unreachable(format!(
                        "{} (next dial in {} ms)",
                        state.last_failure,
                        (until - now).as_millis()
                    )));
                }
                let slot = state.slot(paced, self.timings);
                let old = state.dials[slot.index].as_ref();
                match old.map(|dial| (dial.ended.clone(), dial.started, dial.epoch)) {
                    Some((ended, ..)) if !slot.start => (ended, true, slot.look_again),
                    old => {
                        if let Some((_, started, epoch)) = old {
                            // Given up for a newer one, or left from before a reset, which does
                            // not count.
                            let after = (now - started).as_millis();
                            let why = format!("no connection within {after} ms");
                            state.failed(epoch, &why, self.timings);
                        }
                        let ended = self.dial(peer, &mut state, target, slot.index);
                        (ended, false, slot.look_again)
                    }
                }
            };
            let too_old = async {
                match look_again {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let end = tokio::select! {
                biased;
                // Either dial can bring the line up.
                _ = lines.wait_for(|line| line.as_ref().is_some_and(|l| !l.is_closed())) => {
                    Some(Ok(()))
                }
                end = ended.wait_for(Option::is_some) => end.ok().and_then(|end| end.clone()),
                () = too_old => None,
            };
            match end {
                Some(Err(why)) if !joined => {
                    tries += 1;
                    if !paced || tries == 3 || !peer.lock().dials_again(self.timings) {
                        return Err(TransportError::Unreachable(why));
                    }
                    let up = lines.wait_for(|l| l.as_ref().is_some_and(|l| !l.is_closed()));
                    let _ = tokio::time::timeout(refusal_pause(self.timings), up).await;
                }
                Some(_) => tries += 1,
                // The dial got too old or was replaced: another one is running or due.
                None => {}
            }
        }
        Err(TransportError::Unreachable("no line came up".into()))
    }

    fn dial(
        &self,
        peer: &Arc<Peer>,
        state: &mut PeerState,
        target: NodeId,
        slot: usize,
    ) -> watch::Receiver<Option<DialEnd>> {
        let (end, ended) = watch::channel(None);
        state.next_dial += 1;
        let (id, epoch, limit) = (state.next_dial, state.epoch, state.dial_limit(self.timings));
        let (dialer, addr) = (self.dialer.clone(), state.addr.clone());
        let (stall, timings) = (self.stall, self.timings);
        let peer: Weak<Peer> = Arc::downgrade(peer);
        let task = tokio::spawn(async move {
            // A dialer that panics is one more way to fail: its callers must hear of it.
            let dial = AssertUnwindSafe(async { dialer.dial(target, &addr).await }).catch_unwind();
            let dialled = tokio::time::timeout(limit, dial).await;
            let dialled = dialled.map(|dial| {
                dial.unwrap_or_else(|_| Err(io::Error::other("the dial broke off with a panic")))
            });
            let Some(peer) = peer.upgrade() else { return };
            let mut state = peer.lock();
            if state.dials[slot].as_ref().is_none_or(|dial| dial.id != id) {
                return;
            }
            let result = match dialled {
                Ok(Ok(stream)) => {
                    if peer.open_line().is_none() {
                        peer.install::<D>(&mut state, stream, epoch, stall, timings);
                    }
                    Ok(())
                }
                Ok(Err(e)) => {
                    let why = e.to_string();
                    if !LocalRefusal::is(&e) {
                        state.failed(epoch, &why, timings);
                        state.refuses = epoch == state.epoch;
                    }
                    Err(why)
                }
                Err(_) => {
                    let why = format!("no connection within {} ms", limit.as_millis());
                    state.failed(epoch, &why, timings);
                    Err(why)
                }
            };
            end.send_replace(Some(result));
            state.dials[slot] = None;
        });
        state.dials[slot] = Some(Dial {
            id,
            started: Instant::now(),
            epoch,
            ended: ended.clone(),
            _task: AbortOnDrop(task.abort_handle()),
        });
        ended
    }

    /// Hears how an append or snapshot call ended. An empty append tells whether the peer answers,
    /// one that carries entries whether it follows the log: a peer can do the first for ever and
    /// never the second.
    fn note(&self, peer: &Peer, target: NodeId, call: Call, failure: Option<String>) {
        let mut state = peer.lock();
        let now = Instant::now();
        let failover = Duration::from_millis(self.timings.leaderless_ms());
        let PeerState {
            contact, copying, ..
        } = &mut *state;
        let blip = self.half_heartbeat();
        let mut said = Vec::new();
        match (&failure, call) {
            (Some(_), Call::Heartbeat) => {
                contact.failed(now, blip, failover);
                said.extend(contact.due(now, blip, failover));
            }
            (Some(_), Call::Entries) => {
                copying.failed(now, failover, failover);
                // A peer that does not answer at all is reported as that.
                if contact.outage.is_none() {
                    let due = copying.due(now, failover, failover);
                    said.extend(due.map(Said::of_entries));
                }
            }
            (None, _) => {
                if contact.outage.is_some()
                    && let Some(outage) = &mut copying.outage
                {
                    outage.since = now;
                    outage.last_failure = now;
                }
                said.extend(contact.ended(now, blip, failover));
                if call == Call::Entries {
                    let ended = copying.ended(now, failover, failover);
                    said.extend(ended.map(Said::of_entries));
                }
            }
        }
        let addr = state.addr.clone();
        drop(state);
        for Said {
            kind,
            outage,
            silent,
        } in said
        {
            (self.report)(PeerReport {
                target,
                addr: addr.clone(),
                kind,
                silent_for: silent,
                failed_calls: outage.failed_calls,
                unreported_outages: outage.unreported_before,
                error: failure.clone().unwrap_or_default(),
            });
        }
    }

    fn half_heartbeat(&self) -> Duration {
        Duration::from_millis(self.timings.heartbeat_ms / 2)
    }
}

/// Notices a call its caller gave up on. openraft drops a call at its deadline (three quarters of
/// a heartbeat) and also when it stops leading, which says nothing about the peer.
struct Attempt<'a, D: Dialer> {
    gate: &'a Gate<D>,
    peer: &'a Peer,
    target: NodeId,
    call: Call,
    started: Instant,
    ended: bool,
}

impl<D: Dialer> Drop for Attempt<'_, D> {
    fn drop(&mut self) {
        if !self.ended && self.started.elapsed() >= self.gate.half_heartbeat() {
            let late = Some("no answer in time".to_owned());
            self.gate.note(self.peer, self.target, self.call, late);
        }
    }
}
