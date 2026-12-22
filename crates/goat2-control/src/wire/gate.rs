//! Paces the dials to peers that do not answer, for [`super::StreamTransport::gated`].
//!
//! openraft sends a heartbeat and a replication attempt to every member for as long as this node
//! leads, and gives each a deadline shorter than a slow dial. Without a memory every one of them
//! dials a machine that is off, for days, and a dial slower than one deadline never completes.
//! Here a dial runs on its own task, shared by the calls that need it, and after
//! failures the next append or snapshot call is refused as `Unreachable` until a wait ends.
//!
//! Safety. Votes, leadership transfers, proposals and watches never wait and never join a dial an
//! append started. Silence counts from the first failure of a streak, and only an answered request
//! ends a streak. A voter (or a peer whose role is unknown) is not paced before the streak is
//! longer than [`ControlTimings::leaderless_ms`]: the election its silence can cause is due by
//! then. Learners never campaign. A refused call reports no progress to openraft, so it cannot
//! extend the leader's lease.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::{DEFAULT_STALL, Dialer, Line, LocalRefusal, exchange, run_client_line};
use crate::node::ControlTimings;
use crate::transport::{PeerRoles, RaftReply, RaftRequest, RaftResponse, RaftRpc, TransportError};
use crate::types::NodeId;

/// Longest a dial to a learner may take. Nobody waits for it with an election pending.
const LEARNER_DIAL: Duration = DEFAULT_STALL;
/// Longest wait before a learner is dialled again: adding a machine again has 20 s to catch up.
const LEARNER_WAIT: Duration = Duration::from_secs(15);
/// Time between two reports about a peer that stays unreachable.
pub(super) const REPORT_EVERY: Duration = Duration::from_secs(5 * 60);

/// What the owner of the transport is told about a peer, instead of one line per failed call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerReport {
    pub target: NodeId,
    /// The peer's machine id.
    pub addr: String,
    pub kind: PeerReportKind,
    /// Since the first append or snapshot call of this outage that got no usable answer.
    pub silent_for: Duration,
    /// How many of those calls failed in this outage.
    pub failed_calls: u64,
    /// The latest failure (empty for [`PeerReportKind::Recovered`]).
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
    /// The failure, once there is one. Closed without a value when the dial succeeded (the line is
    /// installed first) or was replaced.
    failed: watch::Receiver<Option<String>>,
    _task: AbortOnDrop,
}

/// Slot of the dial that votes, transfers, proposals and watches share.
const URGENT: usize = 0;
/// Slots of the dials that appends and snapshots share (see [`PeerState::slot`]).
const PACED: std::ops::Range<usize> = 1..3;

struct Streak {
    since: Instant,
    failures: u32,
}

struct Outage {
    since: Instant,
    failed_calls: u64,
    reported: bool,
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
    next_dial: u64,
    dials: [Option<Dial>; 3],
    line_task: Option<AbortOnDrop>,
    outage: Option<Outage>,
    last_report: Option<Instant>,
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
                next_dial: 0,
                dials: [None, None, None],
                line_task: None,
                outage: None,
                last_report: None,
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
        let now = Instant::now();
        let streak = self.streak.get_or_insert(Streak {
            since: now,
            failures: 0,
        });
        streak.failures += 1;
        let wait = match self.role {
            Role::Learner => streak.failures.checked_sub(2).map(|doublings| {
                Duration::from_millis(timings.heartbeat_ms)
                    .saturating_mul(1 << doublings.min(16))
                    .min(LEARNER_WAIT)
            }),
            Role::Voter | Role::Unknown => (now - streak.since
                > Duration::from_millis(timings.leaderless_ms()))
            .then(|| Duration::from_millis(timings.election_min_ms)),
        };
        self.wait_until = wait.map(|wait| now + shortened(wait));
    }

    /// The slot of the dial a call joins, and whether it has to start it.
    ///
    /// Until a voter has been silent for longer than any failover takes, an append does not rely
    /// on a dial older than an append's deadline: after a relay restart that one can hang to its
    /// limit while the relay is back, and the voter would campaign. It starts a second one and
    /// leaves the first to its end, for a path that is only slow.
    fn slot(&self, paced: bool, timings: ControlTimings) -> (usize, bool) {
        let running = |slot: &usize| {
            let dial = self.dials[*slot].as_ref();
            dial.is_some_and(|dial| dial.epoch == self.epoch)
        };
        if !paced {
            return (URGENT, !running(&URGENT));
        }
        let free = PACED.clone().find(|slot| !running(slot));
        let newest = PACED
            .clone()
            .filter(running)
            .filter_map(|slot| Some((self.dials[slot].as_ref()?.started, slot)))
            .max();
        let Some((started, newest)) = newest else {
            return (PACED.start, true);
        };
        let urgent_silence = Duration::from_millis(timings.leaderless_ms());
        let may_campaign = self.role != Role::Learner
            && self
                .streak
                .as_ref()
                .is_none_or(|streak| streak.since.elapsed() <= urgent_silence);
        let deadline = Duration::from_millis(timings.heartbeat_ms * 3 / 4);
        match free {
            Some(free) if may_campaign && started.elapsed() >= deadline => (free, true),
            _ => (newest, false),
        }
    }

    fn dial_limit(&self, timings: ControlTimings) -> Duration {
        match self.role {
            Role::Learner => LEARNER_DIAL,
            Role::Voter | Role::Unknown => Duration::from_millis(timings.election_min_ms),
        }
    }
}

/// Takes up to a quarter off, so that peers lost together are not dialled together for good.
fn shortened(wait: Duration) -> Duration {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let random = RandomState::new().build_hasher().finish() % 1_000;
    wait - wait.mul_f64(random as f64 / 4_000.0)
}

/// The leader's term of a call that may be refused, or `None` for a call that always dials.
fn paced_term(rpc: &RaftRpc) -> Option<u64> {
    match rpc {
        RaftRpc::Append(append) => Some(append.vote.leader_id.term),
        RaftRpc::Snapshot { vote, .. } | RaftRpc::SnapshotChunk { vote, .. } => {
            Some(vote.leader_id.term)
        }
        RaftRpc::Vote(_)
        | RaftRpc::PreVote(_)
        | RaftRpc::TransferLeader(_)
        | RaftRpc::ControlPropose { .. }
        | RaftRpc::ControlWatch { .. } => None,
    }
}

/// Why openraft will count this answer as a failed call, if it will.
fn refusal(response: &RaftResponse) -> Option<String> {
    match response {
        RaftResponse::Unauthorized => Some("it does not accept this machine's Raft calls".into()),
        RaftResponse::OtherLineage { .. } => Some("it belongs to another control record".into()),
        RaftResponse::Reply(RaftReply::Append(Err(e))) => Some(e.to_string()),
        RaftResponse::Reply(RaftReply::SnapshotChunk(Err(e))) => Some(e.to_string()),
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
        let Some(term) = paced_term(&request.rpc) else {
            let line = self.line(&peer, target, false).await?;
            return exchange(line, request).await;
        };
        {
            let mut state = peer.lock();
            if state.term != term {
                state.term = term;
                state.answered();
            }
        }
        let mut attempt = Attempt {
            gate: self,
            peer: &peer,
            target,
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
        self.note(&peer, target, failure);
        result
    }

    /// Counts a call the owner of this transport refused before it came here.
    pub(super) fn note_refused(&self, target: NodeId, addr: &str, rpc: &RaftRpc, why: &str) {
        if paced_term(rpc).is_some() {
            self.note(&self.peer(target, addr), target, Some(why.to_owned()));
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
        for _ in 0..3 {
            let (mut failed, joined) = {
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
                let (slot, start) = state.slot(paced, self.timings);
                match &state.dials[slot] {
                    Some(dial) if !start => (dial.failed.clone(), true),
                    _ => (self.dial(peer, &mut state, target, slot), false),
                }
            };
            let error = tokio::select! {
                biased;
                // Either dial can bring the line up.
                _ = lines.wait_for(|line| line.as_ref().is_some_and(|l| !l.is_closed())) => None,
                error = failed.wait_for(Option::is_some) => error.ok().and_then(|e| e.clone()),
            };
            if let Some(error) = error
                && !joined
            {
                return Err(TransportError::Unreachable(error));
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
    ) -> watch::Receiver<Option<String>> {
        let (failure, failed) = watch::channel(None);
        state.next_dial += 1;
        let (id, epoch, limit) = (state.next_dial, state.epoch, state.dial_limit(self.timings));
        let (dialer, addr) = (self.dialer.clone(), state.addr.clone());
        let (stall, timings) = (self.stall, self.timings);
        let peer: Weak<Peer> = Arc::downgrade(peer);
        let task = tokio::spawn(async move {
            let dialled = tokio::time::timeout(limit, dialer.dial(target, &addr)).await;
            let Some(peer) = peer.upgrade() else { return };
            let mut state = peer.lock();
            if state.dials[slot].as_ref().is_none_or(|dial| dial.id != id) {
                return;
            }
            let error = match dialled {
                Ok(Ok(stream)) => {
                    if peer.open_line().is_none() {
                        peer.install::<D>(&mut state, stream, epoch, stall, timings);
                    }
                    None
                }
                Ok(Err(e)) => {
                    let why = e.to_string();
                    if !LocalRefusal::is(&e) {
                        state.failed(epoch, &why, timings);
                    }
                    Some(why)
                }
                Err(_) => {
                    let why = format!("no connection within {} ms", limit.as_millis());
                    state.failed(epoch, &why, timings);
                    Some(why)
                }
            };
            if error.is_some() {
                failure.send_replace(error);
            }
            state.dials[slot] = None;
        });
        state.dials[slot] = Some(Dial {
            id,
            started: Instant::now(),
            epoch,
            failed: failed.clone(),
            _task: AbortOnDrop(task.abort_handle()),
        });
        failed
    }

    /// Keeps the outage of a peer and reports it once, then every [`REPORT_EVERY`], then its end.
    /// A peer that comes and goes is reported at most once in that time too.
    fn note(&self, peer: &Peer, target: NodeId, failure: Option<String>) {
        let mut state = peer.lock();
        let now = Instant::now();
        let (kind, outage, error) = match failure {
            None => match state.outage.take() {
                Some(outage) if outage.reported => {
                    (PeerReportKind::Recovered, outage, String::new())
                }
                _ => return,
            },
            Some(error) => {
                let due = state
                    .last_report
                    .is_none_or(|last| now - last >= REPORT_EVERY);
                let outage = state.outage.get_or_insert(Outage {
                    since: now,
                    failed_calls: 0,
                    reported: false,
                });
                outage.failed_calls += 1;
                // One failed heartbeat is not worth a line; the next one failing too is.
                if !due || now - outage.since < self.half_heartbeat() {
                    return;
                }
                let kind = if std::mem::replace(&mut outage.reported, true) {
                    PeerReportKind::StillUnreachable
                } else {
                    PeerReportKind::Unreachable
                };
                let seen = Outage { ..*outage };
                state.last_report = Some(now);
                (kind, seen, error)
            }
        };
        let report = PeerReport {
            target,
            addr: state.addr.clone(),
            kind,
            silent_for: now - outage.since,
            failed_calls: outage.failed_calls,
            error,
        };
        drop(state);
        (self.report)(report);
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
    started: Instant,
    ended: bool,
}

impl<D: Dialer> Drop for Attempt<'_, D> {
    fn drop(&mut self) {
        if !self.ended && self.started.elapsed() >= self.gate.half_heartbeat() {
            let late = Some("no answer in time".to_owned());
            self.gate.note(self.peer, self.target, late);
        }
    }
}
