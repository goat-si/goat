//! The race runtime: 100/150/250 ms head starts, relay-winner cache, authenticated refusal.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/pathrace/pathrace.go`.
//!
//! The race opens one session to a node over every path at once and keeps the first whose message 2 verifies: direct
//! candidates first, the caller's relays after the direct head start (at once when every direct candidate failed or a
//! relay won the node's last race), the caller's later relays after the primary head start, fallbacks after the
//! fallback head start or once every caller relay failed, standby relays once every other relay failed or stayed silent
//! for [`STANDBY_PRIMARY_FAILOVER_TIMEOUT`]. Only the winner is confirmed; every other link closes 1000
//! unconfirmed. The handshake itself is the caller's (`start`), so this crate needs no Noise: the node wires it.

use super::dial_memory::DialMemory;
use super::offline_memory::OfflineDial;
use super::plan::{
    FailureTally, HeadStarts, PathKind, RelayWinnerCache, StartFailure, direct_wait, ends_race,
    plan_with_roles,
};
use super::standby::{PrimaryWatch, StandbyTurn};
use super::standby_backoff::StandbyDial;
use crate::clock::{Cancel, SharedClock};
use crate::conn::{BoxConn, LinkError, close_code};
use crate::direct::DIRECT_LABEL;
use crate::limits::{DIAL_MEMORY_HEAD_START, DIAL_RACE_TIMEOUT, STANDBY_PRIMARY_FAILOVER_TIMEOUT};
use crate::socket::{DialOptions, NetEnv, Trace, Tracer, closed_event, dial, dial_direct};
use futures_util::future::BoxFuture;
use goat2_pen_proto::relay_roles::RelayRoles;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A handshake that reached message 2 and waits for its key confirmation (Go `session.Pending`).
pub trait Pending: Send + 'static {
    /// The confirmed session.
    type Secure: Send + 'static;
    /// Sends the key confirmation.
    fn confirm(self) -> BoxFuture<'static, Result<Self::Secure, StartError>>;
    /// Closes the link unconfirmed with `code`.
    fn abort(self, code: u16) -> BoxFuture<'static, ()>;
    /// Closes a confirmed session (the caller gave up after confirming).
    fn close_secure(sec: Self::Secure, code: u16) -> BoxFuture<'static, ()>;
}

/// How a path's handshake ended without a pending session.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StartError {
    /// The link failed (a close code before message 2, or a dial failure).
    #[error("{0}")]
    Link(LinkError),
    /// Message 2 did not verify (Go `session.ErrBadMessage2`).
    #[error("session: message 2 did not verify")]
    BadMessage2,
    /// The node's explained refusal (Go `session.RefusedError`).
    #[error("refused: {0}")]
    Refused(String),
    /// Anything else.
    #[error("{0}")]
    Other(String),
}

impl StartError {
    /// The close code, 4400 for a bad message 2 (the code Go's handshake closes it with), 0 otherwise.
    pub fn code(&self) -> u16 {
        match self {
            Self::Link(e) => e.code(),
            Self::BadMessage2 => close_code::CRYPTO,
            _ => 0,
        }
    }

    fn failure(&self) -> StartFailure {
        match self {
            Self::Link(e) if e.code() != 0 => StartFailure::Closed(e.code()),
            Self::BadMessage2 => StartFailure::BadMessage2,
            Self::Refused(r) => StartFailure::Refused(r.clone()),
            _ => StartFailure::Other,
        }
    }
}

/// Why a race ended without a session.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RaceError {
    /// No path to race.
    #[error("relay: no relays")]
    NoPaths,
    /// A relay's (or the node's) answer: the reported failure of [`FailureTally`], or the refusal that ended the race.
    #[error("{0}")]
    Start(StartError),
    /// A direct winner failed after its handshake; a caller that can still use the relays tries them
    /// (Go `DirectPathError`).
    #[error("direct path: {0}")]
    DirectPath(String),
    /// Only direct candidates ran and all failed (Go `ErrDirectFailed`).
    #[error("no direct path answered")]
    DirectFailed,
    /// The caller gave up.
    #[error("race cancelled")]
    Canceled,
}

/// A won race.
#[derive(Debug)]
pub struct RaceWin<S> {
    /// The confirmed session.
    pub secure: S,
    /// The path label: the relay URL, or [`DIRECT_LABEL`] for a direct win.
    pub label: String,
    /// The URL that won (the direct candidate's own URL for a direct win).
    pub url: String,
}

/// Opens the race's links.
pub trait PathDialer: Send + Sync + 'static {
    /// A relay session.
    fn dial_relay(
        &self,
        url: String,
        node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>>;
    /// A direct listener session.
    fn dial_direct(
        &self,
        url: String,
        node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>>;
}

/// The network dialer: [`dial`] for relays (with the options' control flag, entitlement and tunnels) and
/// [`dial_direct`] for direct candidates.
pub struct NetDialer {
    /// The environment.
    pub env: NetEnv,
    /// Relay dial options.
    pub opts: DialOptions,
}

impl PathDialer for NetDialer {
    fn dial_relay(
        &self,
        url: String,
        node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        let (env, opts) = (self.env.clone(), self.opts.clone());
        Box::pin(async move { dial(&env, &url, &node_id, &opts).await })
    }

    fn dial_direct(
        &self,
        url: String,
        node_id: String,
    ) -> BoxFuture<'static, Result<BoxConn, LinkError>> {
        let env = self.env.clone();
        Box::pin(async move { dial_direct(&env, &url, &node_id).await })
    }
}

/// The handshake a race runs on each link.
pub type StartFn<P> =
    Arc<dyn Fn(BoxConn) -> BoxFuture<'static, Result<P, StartError>> + Send + Sync>;

/// A race's settings.
#[derive(Clone)]
pub struct Race {
    /// The clock of the head starts and the bound.
    pub clock: SharedClock,
    /// The head starts.
    pub head_starts: HeadStarts,
    /// The relay-winner cache this race reads and updates.
    pub winners: RelayWinnerCache,
    /// Bounded 24h per-(peer_id, network_fingerprint) direct candidate/port memory.
    pub dial_memory: DialMemory,
    /// Active network context fingerprint for [`Self::dial_memory`].
    pub network_fingerprint: String,
    /// Head start given to a live remembered direct candidate over other direct candidates.
    pub dial_memory_head_start: Duration,
    /// The bound of the dials ([`DIAL_RACE_TIMEOUT`]).
    pub timeout: Duration,
    /// This dial's handle into `OfflineMemory`: relays that just answered 4404 for the peer are not dialed again.
    pub offline: Option<Arc<OfflineDial>>,
    /// Which relays are standby.
    pub roles: Arc<RelayRoles>,
    /// This dial's handle into the peer's standby backoff.
    pub standby: Option<Arc<StandbyDial>>,
    /// Sees each stage.
    pub trace: Option<Trace>,
}

impl Race {
    /// A race on `clock` with Go's head starts and its own winner cache.
    pub fn new(clock: SharedClock, winners: RelayWinnerCache) -> Self {
        let dial_memory = DialMemory::new(clock.clone());
        Self {
            clock,
            head_starts: HeadStarts::default(),
            winners,
            dial_memory,
            network_fingerprint: String::new(),
            dial_memory_head_start: DIAL_MEMORY_HEAD_START,
            timeout: DIAL_RACE_TIMEOUT,
            offline: None,
            roles: Arc::default(),
            standby: None,
            trace: None,
        }
    }
}

/// A pending handshake nobody has taken. Dropped (a result the race never reads, a send that failed), it is aborted
/// 1000, as Go's drain aborts every pending it did not confirm (pathrace.go:465-473).
struct Unclaimed<P: Pending>(Option<P>);

impl<P: Pending> Unclaimed<P> {
    fn take(&mut self) -> Option<P> {
        self.0.take()
    }
}

impl<P: Pending> Drop for Unclaimed<P> {
    fn drop(&mut self) {
        if let Some(p) = self.0.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(p.abort(close_code::NORMAL));
        }
    }
}

/// The winner's link until its session is handed over: a race dropped during the confirmation closes it 1000.
struct WinnerLink(Option<BoxConn>);

impl Drop for WinnerLink {
    fn drop(&mut self) {
        if let Some(c) = self.0.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move { c.close(close_code::NORMAL).await });
        }
    }
}

struct Outcome<P: Pending> {
    url: String,
    pending: Unclaimed<P>,
    err: Option<StartError>,
    handshake: bool,
    refusal: bool,
}

struct Shared {
    decided: Cancel,
    direct_ctx: Cancel,
    st: Mutex<RaceState>,
    direct_failed: Cancel,
    primary_failed: Cancel,
    primary_relay_failed: Cancel,
    remembered_failed: Cancel,
    remembered_direct: Option<String>,
    /// Every relay that is not standby.
    primaries: PrimaryWatch,
    tracer: Arc<Tracer>,
}

struct RaceState {
    decided: bool,
    conns: HashMap<String, BoxConn>,
    direct_left: usize,
    primary_left: usize,
}

impl Shared {
    fn lock(&self) -> std::sync::MutexGuard<'_, RaceState> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn is_decided(&self) -> bool {
        self.lock().decided
    }

    /// Ends the race for every link but `keep`'s; false when it already ended.
    fn decide(&self, st: &mut RaceState, keep: Option<&str>) -> bool {
        if st.decided {
            return false;
        }
        st.decided = true;
        self.decided.cancel();
        self.direct_ctx.cancel();
        for (u, c) in &st.conns {
            if Some(u.as_str()) != keep {
                let (c, u, t) = (c.clone(), u.clone(), self.tracer.clone());
                tokio::spawn(async move {
                    c.close(close_code::NORMAL).await;
                    t.emit("loser closed", &u);
                });
            }
        }
        true
    }

    fn failed(&self, kind: PathKind, url: &str, is_primary_relay: bool, code: u16) {
        if !matches!(kind, PathKind::Direct | PathKind::Standby) {
            self.primaries.failed(code);
        }
        let mut st = self.lock();
        if is_primary_relay {
            self.primary_relay_failed.cancel();
        }
        if self.remembered_direct.as_deref() == Some(url) {
            self.remembered_failed.cancel();
        }
        match kind {
            PathKind::Direct => {
                st.direct_left -= 1;
                if st.direct_left == 0 {
                    self.direct_failed.cancel();
                }
            }
            PathKind::PrimaryRelay | PathKind::SecondaryRelay => {
                st.primary_left -= 1;
                if st.primary_left == 0 {
                    self.primary_failed.cancel();
                }
            }
            PathKind::Fallback | PathKind::Standby => {}
        }
    }
}

/// Cancels the caller token when the race future is dropped mid-race.
struct DropGuard(Option<Cancel>);

impl Drop for DropGuard {
    fn drop(&mut self) {
        if let Some(c) = self.0.take() {
            c.cancel();
        }
    }
}

/// Waits for `d` on `clock` or until any of `stops` ends.
async fn wait_any(clock: &SharedClock, d: Option<Duration>, stops: &[&Cancel]) {
    if stops.iter().any(|c| c.is_cancelled()) {
        return;
    }
    let sleep = async {
        match d {
            Some(d) => clock.sleep(d).await,
            None => std::future::pending::<()>().await,
        }
    };
    let any = futures_util::future::select_all(stops.iter().map(|c| Box::pin(c.cancelled())));
    tokio::select! {
        biased;
        _ = any => {}
        () = sleep => {}
    }
}

impl Race {
    /// Races `direct` candidates, the caller's `relays` and `fallback` relays for one session to `node_id` (Go
    /// `OpenPathsFallback`). `owner` is the caller's own cancellation, checked again at confirmation.
    #[allow(clippy::too_many_arguments)] // reason: the inputs of Go's OpenPathsFallback plus the dialer and owner
    pub async fn open<P: Pending>(
        &self,
        dialer: Arc<dyn PathDialer>,
        direct: &[String],
        relays: &[String],
        fallback: &[String],
        node_id: &str,
        start: StartFn<P>,
        owner: &Cancel,
    ) -> Result<RaceWin<P::Secure>, RaceError> {
        let (ordered_direct, remembered_direct) =
            self.dial_memory
                .order_candidates(node_id, &self.network_fingerprint, direct);
        let plan = plan_with_roles(&ordered_direct, relays, fallback, &self.roles);
        if plan.is_empty() {
            return Err(RaceError::NoPaths);
        }
        let direct_count = plan.iter().filter(|c| c.kind == PathKind::Direct).count();
        let has_remembered_wait = remembered_direct.is_some()
            && direct_count > 1
            && !self.dial_memory_head_start.is_zero();
        let caller_relays: Vec<&str> = plan
            .iter()
            .filter(|c| c.kind.is_caller_relay())
            .map(|c| c.url.as_str())
            .collect();
        // The caller's first relay is the node's primary only when the caller named more than one.
        let primary_relay = (caller_relays.len() > 1).then(|| caller_relays[0].to_owned());
        let has_primary = !caller_relays.is_empty();
        let head = direct_wait(
            &self.head_starts,
            direct_count > 0,
            self.winners.relay_won_last(node_id),
        );
        let caller = owner.child();
        let mut guard = DropGuard(Some(caller.clone()));
        // Losers finish their dial within the race's bound, then close 1000; direct dials end as soon as it decides.
        let dctx = caller.child();
        {
            let (dctx, clock, bound) = (dctx.clone(), self.clock.clone(), self.timeout);
            tokio::spawn(async move {
                let s = clock.sleep(bound);
                tokio::select! {
                    () = s => dctx.cancel(),
                    () = dctx.cancelled() => {}
                }
            });
        }
        let direct_failed = Cancel::new();
        if direct_count == 0 {
            direct_failed.cancel();
        }
        let shared = Arc::new(Shared {
            decided: Cancel::new(),
            direct_ctx: dctx.child(),
            st: Mutex::new(RaceState {
                decided: false,
                conns: HashMap::new(),
                direct_left: direct_count,
                primary_left: caller_relays.len(),
            }),
            primary_failed: if has_primary {
                Cancel::new()
            } else {
                direct_failed.clone()
            },
            direct_failed,
            primary_relay_failed: Cancel::new(),
            remembered_failed: Cancel::new(),
            remembered_direct: remembered_direct.clone(),
            primaries: PrimaryWatch::new(
                plan.iter()
                    .filter(|c| !matches!(c.kind, PathKind::Direct | PathKind::Standby))
                    .count(),
            ),
            tracer: Tracer::new(self.trace.clone(), &self.clock),
        });
        let absent: std::collections::HashSet<String> = match &self.offline {
            Some(off) => plan
                .iter()
                .filter(|c| c.kind != PathKind::Direct && off.is_offline(&c.url))
                .map(|c| c.url.clone())
                .collect(),
            None => std::collections::HashSet::new(),
        };
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Outcome<P>>(plan.len());
        for cand in plan.clone() {
            let (shared, tx, dialer, start, clock, dctx, caller, offline) = (
                shared.clone(),
                tx.clone(),
                dialer.clone(),
                start.clone(),
                self.clock.clone(),
                dctx.clone(),
                caller.clone(),
                self.offline.clone(),
            );
            let is_absent = absent.contains(&cand.url);
            let (node_id, primary_relay, fallback_wait) = (
                node_id.to_owned(),
                primary_relay.clone(),
                head + self.head_starts.fallback,
            );
            let (dial_memory, net_fp, remembered_dir, dial_mem_head_start) = (
                self.dial_memory.clone(),
                self.network_fingerprint.clone(),
                remembered_direct.clone(),
                self.dial_memory_head_start,
            );
            let (primary_wait, standby) = (self.head_starts.primary, self.standby.clone());
            tokio::spawn(async move {
                let u = cand.url.clone();
                let is_direct = cand.kind == PathKind::Direct;
                let is_primary_relay = primary_relay.as_deref() == Some(u.as_str());
                let lost = |err: StartError| Outcome {
                    url: u.clone(),
                    pending: Unclaimed(None),
                    err: Some(err),
                    handshake: false,
                    refusal: false,
                };
                if !is_direct && is_absent {
                    shared.failed(cand.kind, &u, is_primary_relay, close_code::OFFLINE);
                    shared.tracer.emit("offline-cached", &u);
                    let _ = tx
                        .send(lost(StartError::Link(LinkError::closed(
                            close_code::OFFLINE,
                        ))))
                        .await;
                    return;
                }
                let lost_race = || StartError::Other("another relay answered first".into());
                if cand.kind == PathKind::Direct
                    && has_remembered_wait
                    && remembered_dir.as_deref() != Some(u.as_str())
                {
                    wait_any(
                        &clock,
                        Some(dial_mem_head_start),
                        &[
                            &shared.remembered_failed,
                            &shared.decided,
                            &shared.direct_ctx,
                        ],
                    )
                    .await;
                    if shared.is_decided() {
                        let _ = tx.send(lost(lost_race())).await;
                        return;
                    }
                    if shared.direct_ctx.is_cancelled() {
                        shared.failed(cand.kind, &u, false, 0);
                        let _ = tx
                            .send(lost(StartError::Other("race timed out".into())))
                            .await;
                        return;
                    }
                }
                match cand.kind {
                    PathKind::Fallback => {
                        // Waits for every caller relay to fail without the node's answer, or for the fallback head
                        // start after those relays start without one of them winning. When there are no caller relays
                        // (only direct candidates + fallback), wait at most the direct head start (0 ms after a relay
                        // win) instead of stalling indefinitely behind hanging direct candidates.
                        let wait = if has_primary {
                            Some(fallback_wait)
                        } else if direct_count > 0 && !head.is_zero() {
                            Some(head)
                        } else {
                            None
                        };
                        if wait.is_some() {
                            wait_any(
                                &clock,
                                wait,
                                &[&shared.primary_failed, &shared.decided, &dctx],
                            )
                            .await;
                        }
                        if shared.is_decided() {
                            let _ = tx.send(lost(lost_race())).await;
                            return;
                        }
                        if dctx.is_cancelled() {
                            shared.failed(cand.kind, &u, false, 0);
                            let _ = tx
                                .send(lost(StartError::Other("race timed out".into())))
                                .await;
                            return;
                        }
                        shared.tracer.emit("fallback", &u);
                    }
                    PathKind::PrimaryRelay | PathKind::SecondaryRelay | PathKind::Standby
                        if !head.is_zero() =>
                    {
                        wait_any(
                            &clock,
                            Some(head),
                            &[&shared.direct_failed, &shared.decided, &dctx],
                        )
                        .await;
                        if shared.is_decided() {
                            // A direct path won within its head start: this relay is never dialed.
                            let _ = tx.send(lost(lost_race())).await;
                            return;
                        }
                        if dctx.is_cancelled() {
                            shared.failed(cand.kind, &u, is_primary_relay, 0);
                            let _ = tx
                                .send(lost(StartError::Other("race timed out".into())))
                                .await;
                            return;
                        }
                    }
                    _ => {}
                }
                if cand.kind.is_caller_relay() && primary_relay.as_deref().is_some_and(|p| p != u) {
                    wait_any(
                        &clock,
                        Some(primary_wait),
                        &[&shared.primary_relay_failed, &shared.decided, &dctx],
                    )
                    .await;
                    if shared.is_decided() {
                        let _ = tx.send(lost(lost_race())).await;
                        return;
                    }
                    if dctx.is_cancelled() {
                        shared.failed(cand.kind, &u, false, 0);
                        let _ = tx
                            .send(lost(StartError::Other("race timed out".into())))
                            .await;
                        return;
                    }
                }
                if cand.kind == PathKind::Standby {
                    let turn = shared
                        .primaries
                        .standby_turn(
                            &clock,
                            STANDBY_PRIMARY_FAILOVER_TIMEOUT,
                            [&shared.decided, &dctx],
                            standby.as_deref(),
                        )
                        .await;
                    match turn {
                        StandbyTurn::Dial => shared.tracer.emit("standby", &u),
                        StandbyTurn::Over => {
                            let _ = tx.send(lost(lost_race())).await;
                            return;
                        }
                        StandbyTurn::CoolingDown => {
                            if let Some(off) = &offline {
                                off.assume_offline(&u);
                            }
                            shared.tracer.emit("standby-cooldown", &u);
                            let e = LinkError::closed(close_code::OFFLINE);
                            let _ = tx.send(lost(StartError::Link(e))).await;
                            return;
                        }
                    }
                }
                let relay_ended = |code: u16| {
                    if let Some(off) = &offline {
                        off.ended(&u, code);
                    }
                    if cand.kind == PathKind::Standby
                        && code == close_code::OFFLINE
                        && let Some(s) = &standby
                    {
                        s.offline();
                    }
                };
                let ctx = if is_direct {
                    shared.direct_ctx.clone()
                } else {
                    dctx.clone()
                };
                if shared.is_decided() {
                    let _ = tx.send(lost(lost_race())).await;
                    return;
                }
                if ctx.is_cancelled() {
                    shared.failed(cand.kind, &u, is_primary_relay, 0);
                    shared.tracer.emit("cancelled", &u);
                    let _ = tx
                        .send(lost(StartError::Link(LinkError::Failed(
                            "dial cancelled".into(),
                        ))))
                        .await;
                    return;
                }
                let dial = if is_direct {
                    dialer.dial_direct(u.clone(), node_id.clone())
                } else {
                    dialer.dial_relay(u.clone(), node_id.clone())
                };
                let dialed = tokio::select! {
                    biased;
                    () = ctx.cancelled() => Err(LinkError::Failed("dial cancelled".into())),
                    r = dial => r,
                };
                let c = match dialed {
                    Ok(c) => c,
                    Err(e) => {
                        if !shared.is_decided() && !caller.is_cancelled() {
                            if is_direct {
                                if !dctx.is_cancelled() {
                                    dial_memory.evict_on_failure(&node_id, &net_fp, &u);
                                }
                            } else {
                                relay_ended(e.code());
                            }
                        }
                        shared.failed(cand.kind, &u, is_primary_relay, e.code());
                        shared.tracer.emit(
                            if ctx.is_cancelled() {
                                "cancelled"
                            } else {
                                "failed"
                            },
                            &u,
                        );
                        let _ = tx.send(lost(StartError::Link(e))).await;
                        return;
                    }
                };
                shared.tracer.emit("ws", &u);
                let was_decided = {
                    let mut st = shared.lock();
                    if !st.decided {
                        st.conns.insert(u.clone(), c.clone());
                    }
                    st.decided
                };
                if was_decided {
                    c.close(close_code::NORMAL).await;
                    shared.tracer.emit("loser closed", &u);
                    let _ = tx.send(lost(lost_race())).await;
                    return;
                }
                // A loser's handshake ends with the race: its link is closed 1000 by the decision, and its worker does
                // not wait for a handshake that may never finish. Bound handshakes by the race timeout (`dctx`) too so
                // a silent peer cannot stall the race indefinitely.
                let started = tokio::select! {
                    r = start(c.clone()) => r,
                    () = caller.cancelled() => Err(StartError::Other("race cancelled".into())),
                    () = shared.decided.cancelled() => Err(lost_race()),
                    () = dctx.cancelled() => Err(StartError::Other("race timed out".into())),
                };
                match started {
                    Err(err) => {
                        let refusal = ends_race(cand.kind, &err.failure());
                        let lost_now = {
                            let mut st = shared.lock();
                            st.conns.remove(&u);
                            let lost_now = st.decided;
                            if refusal && !lost_now {
                                shared.decide(&mut st, None);
                            }
                            lost_now
                        };
                        if lost_now {
                            let _ = tx.send(lost(lost_race())).await;
                            return;
                        }
                        if !caller.is_cancelled() {
                            if is_direct {
                                if !dctx.is_cancelled() {
                                    dial_memory.evict_on_failure(&node_id, &net_fp, &u);
                                }
                            } else {
                                relay_ended(err.code());
                            }
                        }
                        shared.failed(cand.kind, &u, is_primary_relay, err.code());
                        let event = if err == StartError::BadMessage2 {
                            "bad answer".to_owned()
                        } else {
                            match &err {
                                StartError::Link(e) => closed_event(e),
                                _ => "failed".to_owned(),
                            }
                        };
                        shared.tracer.emit(&event, &u);
                        c.close(close_code::NORMAL).await;
                        let _ = tx
                            .send(Outcome {
                                url: u.clone(),
                                pending: Unclaimed(None),
                                err: Some(err),
                                handshake: true,
                                refusal,
                            })
                            .await;
                    }
                    Ok(p) => {
                        if !is_direct && let Some(off) = &offline {
                            off.answered(&u);
                        }
                        shared.tracer.emit("answer", &u);
                        let won = {
                            let mut st = shared.lock();
                            shared.decide(&mut st, Some(&u))
                        };
                        if !won {
                            p.abort(close_code::NORMAL).await;
                            shared.tracer.emit("loser closed", &u);
                            let _ = tx.send(lost(lost_race())).await;
                            return;
                        }
                        let _ = tx
                            .send(Outcome {
                                url: u.clone(),
                                pending: Unclaimed(Some(p)),
                                err: None,
                                handshake: false,
                                refusal: false,
                            })
                            .await;
                    }
                }
            });
        }
        drop(tx);
        let kinds: HashMap<String, PathKind> =
            plan.iter().map(|c| (c.url.clone(), c.kind)).collect();
        let total = plan.len();
        let drain =
            move |mut rx: tokio::sync::mpsc::Receiver<Outcome<P>>, left: usize, dctx: Cancel| {
                tokio::spawn(async move {
                    for _ in 0..left {
                        match rx.recv().await {
                            Some(mut r) => {
                                if let Some(p) = r.pending.take() {
                                    p.abort(close_code::NORMAL).await;
                                }
                            }
                            None => break,
                        }
                    }
                    dctx.cancel();
                });
            };
        let mut tally: FailureTally<StartError> = FailureTally::new();
        for i in 0..total {
            let Some(mut r) = rx.recv().await else { break };
            let is_direct = kinds.get(&r.url) == Some(&PathKind::Direct);
            if let Some(p) = r.pending.take() {
                // Owned until the session is handed over: a race dropped from here on still closes the winner.
                let mut winner_link = WinnerLink(shared.lock().conns.get(&r.url).cloned());
                guard.0 = None;
                drain(rx, total - i - 1, dctx.clone());
                shared.tracer.emit("winner", &r.url);
                // A queued answer can win even after cancellation: never confirm a session the caller gave up.
                if owner.is_cancelled() {
                    p.abort(close_code::NORMAL).await;
                    winner_link.0 = None;
                    return Err(RaceError::Canceled);
                }
                let sec = match p.confirm().await {
                    Ok(s) => s,
                    Err(e) => {
                        // Go aborts the pending session (1000) when its confirmation fails (pathrace.go:487-494).
                        let winner = shared.lock().conns.get(&r.url).cloned();
                        if let Some(c) = winner {
                            c.close(close_code::NORMAL).await;
                        }
                        winner_link.0 = None;
                        if is_direct {
                            if !owner.is_cancelled() {
                                self.dial_memory.evict_on_failure(
                                    node_id,
                                    &self.network_fingerprint,
                                    &r.url,
                                );
                            }
                            // Close codes travel outside Noise and a direct socket is plain ws: none is the node's.
                            return Err(RaceError::DirectPath(e.to_string()));
                        }
                        return Err(RaceError::Start(e));
                    }
                };
                shared.tracer.emit("confirmed", &r.url);
                if owner.is_cancelled() {
                    // Confirmation was already on the wire: release it without recording a path.
                    P::close_secure(sec, close_code::NORMAL).await;
                    winner_link.0 = None;
                    return Err(RaceError::Canceled);
                }
                if let Some(s) = &self.standby {
                    s.reached();
                }
                if direct_count > 0 {
                    self.winners.note_winner(node_id, !is_direct);
                }
                if is_direct {
                    self.dial_memory
                        .record(node_id, &self.network_fingerprint, &r.url);
                } else if let Some(ref rem) = remembered_direct {
                    self.dial_memory
                        .evict_on_failure(node_id, &self.network_fingerprint, rem);
                }
                let label = if is_direct {
                    DIRECT_LABEL.to_owned()
                } else {
                    r.url.clone()
                };
                winner_link.0 = None;
                return Ok(RaceWin {
                    secure: sec,
                    label,
                    url: r.url,
                });
            }
            let Some(err) = r.err else { continue };
            if r.refusal {
                guard.0 = None;
                drain(rx, total - i - 1, dctx.clone());
                return Err(RaceError::Start(err));
            }
            if is_direct {
                // A direct candidate's close is unauthenticated: it never becomes the race's answer.
                continue;
            }
            tally.add(err.code(), r.handshake, err);
        }
        dctx.cancel();
        if owner.is_cancelled() {
            return Err(RaceError::Canceled);
        }
        match tally.into_error() {
            Some(e) => Err(RaceError::Start(e)),
            None => Err(RaceError::DirectFailed),
        }
    }
}
