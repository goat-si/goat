//! Shared, fingerprint-first polling for open `subscribe_pull_request` surfaces (RL-C5).
//!
//! Every subscriber of one pull request (desktop, web, phone, a peer host) under one credential
//! identity joins one group: one ForgeService lease, one held detail and at most one read in
//! flight. One task per host polls every group. A pass asks GitHub for the watch fingerprints of
//! the groups it covers in one batched request per credential identity
//! ([`ForgeHost::pull_request_watch_fingerprints`], up to 10 pull requests a request) and reads
//! full detail only for a group that is new or was invalidated (explicit refresh, a write, a
//! push), whose fingerprint changed (state, mergeability, head, check-run counts, comments,
//! reviews, `updatedAt`), or whose last read is 10 minutes old (open pull requests only). Forges
//! without fingerprints, and pull requests GitHub gave no fingerprint for, keep the bounded
//! cadence read (the 60-second read cache bounds it). The task ends with the last subscriber.
//!
//! Cadence follows the held detail: pending checks 15 s, open 60 s, merged or closed 10 min
//! ([`ForgePollCadence`]). A pass also takes every group due within half its own interval, so
//! groups opened at different moments fall into the same batched request.
//!
//! T3 Code @ e4cf750abd: `fc9af1f948` (one status stream per scope, none after the last
//! subscriber), `0ea3c0243f` (paint from data already held), and its watch reactor's
//! fingerprint-before-read (`apps/server/src/orchestration-v2/PullRequestWatchReactor.ts:624`),
//! which T3 does not apply to open detail surfaces (`packages/client-runtime/src/state/pullRequests.ts:1604-1605`).

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use goat2_contracts::{
    PullRequestCheckStatus, PullRequestChecksState, PullRequestDetail, PullRequestState,
};
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::{Notify, broadcast, watch};
use tokio::time::Instant;

use super::{ForgeHost, ForgeHostError, ForgePollCadence, PrSurfaceLease};
use crate::forge::PullRequestRef;
use crate::forge::protocol::{PullRequestWatchFingerprint, WatchFingerprintRead};

/// An open pull request whose fingerprint did not change is read again after this long.
pub const SURFACE_RECONCILE: Duration = Duration::from_secs(10 * 60);
/// A new or invalidated surface reuses a cached read this young (a client's own concurrent
/// `pull_request_get` answers both).
const HELD_READ_GRACE: Duration = Duration::from_secs(10);
/// Floor for a configured interval, so a zero cadence cannot spin the poll task.
const MIN_INTERVAL: Duration = Duration::from_millis(10);
static NEXT_UNSHARED: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct GroupKey {
    /// Opaque credential scope; a surface whose credential could not be read gets its own.
    scope: String,
    cwd: PathBuf,
    host: String,
    repository: String,
    number: NonZeroU32,
}

impl GroupKey {
    fn new(scope: Option<String>, request: &PullRequestRef) -> Self {
        Self {
            scope: scope.unwrap_or_else(|| {
                format!("unshared:{}", NEXT_UNSHARED.fetch_add(1, Ordering::Relaxed))
            }),
            cwd: request.cwd.clone(),
            host: request.host.to_ascii_lowercase(),
            repository: request.repository.to_ascii_lowercase(),
            number: request.number,
        }
    }

    fn names(&self, request: &PullRequestRef) -> bool {
        self.number == request.number
            && self.host.eq_ignore_ascii_case(&request.host)
            && self.repository.eq_ignore_ascii_case(&request.repository)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pace {
    Open,
    ChecksPending,
    /// Merged or closed: slow fingerprints, no reconcile.
    Settled,
}

impl Pace {
    fn of(detail: &PullRequestDetail) -> Self {
        if matches!(
            detail.summary.state,
            PullRequestState::Merged | PullRequestState::Closed
        ) {
            return Self::Settled;
        }
        let pending = detail.summary.checks_state == Some(PullRequestChecksState::Pending)
            || detail.checks.as_ref().is_some_and(|checks| {
                checks
                    .iter()
                    .any(|check| check.status == PullRequestCheckStatus::Pending)
            });
        if pending {
            Self::ChecksPending
        } else {
            Self::Open
        }
    }

    fn interval(self, cadence: ForgePollCadence) -> Duration {
        match self {
            Self::Open => cadence.open_interval,
            Self::ChecksPending => cadence.checks_pending_interval,
            Self::Settled => cadence.merged_interval,
        }
        .max(MIN_INTERVAL)
    }
}

#[derive(Clone, Default)]
struct Held {
    seq: u64,
    latest: Option<Result<PullRequestDetail, ForgeHostError>>,
}

struct Group {
    generation: u64,
    request: PullRequestRef,
    lease: Arc<PrSurfaceLease>,
    subscribers: usize,
    held: watch::Sender<Held>,
    baseline: Option<PullRequestWatchFingerprint>,
    last_read: Option<Instant>,
    pace: Pace,
    next_due: Instant,
    /// New or invalidated: the next pass reads detail.
    urgent: bool,
}

#[derive(Default)]
struct PollState {
    groups: HashMap<GroupKey, Group>,
    running: bool,
    next_generation: u64,
}

/// The host's open pull request surfaces and their one poll task.
#[derive(Default)]
pub(super) struct SurfacePolls {
    state: Arc<Mutex<PollState>>,
    wake: Arc<Notify>,
}

/// One subscriber's view of an open pull request surface. Dropping it leaves the group; the
/// last one out closes the group's lease and stops its polling.
pub struct PrSurfaceSubscription {
    held: watch::Receiver<Held>,
    seen: u64,
    _member: Member,
}

struct Member {
    state: Arc<Mutex<PollState>>,
    wake: Arc<Notify>,
    key: GroupKey,
    generation: u64,
}

impl Drop for Member {
    fn drop(&mut self) {
        let removed = {
            let mut state = self.state.lock().expect("surface polls poisoned");
            match state.groups.get_mut(&self.key) {
                Some(group) if group.generation == self.generation => {
                    group.subscribers -= 1;
                    if group.subscribers == 0 {
                        state.groups.remove(&self.key)
                    } else {
                        None
                    }
                }
                _ => None,
            }
        };
        if let Some(group) = removed {
            // Abort a read only this group waits on; the lease itself drops with the last Arc.
            group.lease.close();
            self.wake.notify_one();
        }
    }
}

impl PrSurfaceSubscription {
    /// The held detail first (when there is one), then each new detail or read error; `None`
    /// once the host stops serving the surface.
    pub async fn next(&mut self) -> Option<Result<PullRequestDetail, ForgeHostError>> {
        loop {
            {
                let held = self.held.borrow_and_update();
                if held.seq != self.seen {
                    self.seen = held.seq;
                    if let Some(latest) = &held.latest {
                        return Some(latest.clone());
                    }
                }
            }
            if self.held.changed().await.is_err() {
                return None;
            }
        }
    }
}

struct Target {
    key: GroupKey,
    generation: u64,
    request: PullRequestRef,
    lease: Arc<PrSurfaceLease>,
    urgent: bool,
    due: bool,
    baseline: Option<PullRequestWatchFingerprint>,
    last_read: Option<Instant>,
    pace: Pace,
}

/// How fresh a detail read must be.
#[derive(Clone, Copy)]
enum Freshness {
    /// Fingerprint changed or reconcile: nothing cached before this pass began.
    Pass,
    /// New or invalidated surface: a cached read up to [`HELD_READ_GRACE`] old will do.
    Held,
    /// No fingerprint: the read cache bounds it, as before.
    Cached,
}

enum Plan {
    Exit,
    Wait(Instant),
    Pass(Vec<Target>),
}

fn plan(state: &Mutex<PollState>, cadence: ForgePollCadence, now: Instant) -> Plan {
    let mut state = state.lock().expect("surface polls poisoned");
    if state.groups.is_empty() {
        state.running = false;
        return Plan::Exit;
    }
    if !state
        .groups
        .values()
        .any(|group| group.urgent || group.next_due <= now)
    {
        let next = state
            .groups
            .values()
            .map(|group| group.next_due)
            .min()
            .unwrap_or(now);
        return Plan::Wait(next);
    }
    let targets = state
        .groups
        .iter_mut()
        .filter(|(_, group)| {
            group.urgent || group.next_due <= now + group.pace.interval(cadence) / 2
        })
        .map(|(key, group)| {
            let target = Target {
                key: key.clone(),
                generation: group.generation,
                request: group.request.clone(),
                lease: group.lease.clone(),
                urgent: group.urgent,
                due: group.next_due <= now,
                baseline: group.baseline.clone(),
                last_read: group.last_read,
                pace: group.pace,
            };
            group.urgent = false;
            target
        })
        .collect();
    Plan::Pass(targets)
}

/// Mark the groups an invalidation names (all on a lagged channel) for a read on the next pass.
fn mark_urgent(state: &Mutex<PollState>, request: Option<&PullRequestRef>) {
    let mut state = state.lock().expect("surface polls poisoned");
    for (key, group) in &mut state.groups {
        if request.is_none_or(|request| key.names(request)) {
            group.urgent = true;
        }
    }
}

/// Apply one invalidation message; false once the host is gone.
fn note(state: &Mutex<PollState>, received: Result<PullRequestRef, RecvError>) -> bool {
    match received {
        Ok(request) => mark_urgent(state, Some(&request)),
        Err(RecvError::Lagged(_)) => mark_urgent(state, None),
        Err(RecvError::Closed) => return false,
    }
    true
}

fn drain(
    state: &Mutex<PollState>,
    invalidations: &mut broadcast::Receiver<PullRequestRef>,
) -> bool {
    loop {
        match invalidations.try_recv() {
            Ok(request) => mark_urgent(state, Some(&request)),
            Err(TryRecvError::Lagged(_)) => mark_urgent(state, None),
            Err(TryRecvError::Empty) => return true,
            Err(TryRecvError::Closed) => return false,
        }
    }
}

fn stop(state: &Mutex<PollState>) {
    state.lock().expect("surface polls poisoned").running = false;
}

async fn run(
    forge: Weak<ForgeHost>,
    state: Arc<Mutex<PollState>>,
    wake: Arc<Notify>,
    mut invalidations: broadcast::Receiver<PullRequestRef>,
) {
    loop {
        if !drain(&state, &mut invalidations) {
            return stop(&state);
        }
        let Some(host) = forge.upgrade() else {
            return stop(&state);
        };
        let cadence = host.poll_cadence();
        match plan(&state, cadence, Instant::now()) {
            Plan::Exit => return,
            Plan::Pass(targets) => host.surface_pass(&state, targets, cadence).await,
            Plan::Wait(until) => {
                drop(host);
                tokio::select! {
                    _ = tokio::time::sleep_until(until) => {}
                    _ = wake.notified() => {}
                    received = invalidations.recv() => {
                        if !note(&state, received) {
                            return stop(&state);
                        }
                    }
                }
            }
        }
    }
}

fn contract_ref(request: &PullRequestRef) -> goat2_contracts::PullRequestRef {
    goat2_contracts::PullRequestRef {
        host: request.host.clone(),
        repository: request.repository.clone(),
        number: request.number,
    }
}

impl ForgeHost {
    /// Subscribe to one pull request surface. A subscriber joining an open group gets the held
    /// detail at once, without a read.
    pub async fn subscribe_pr_surface(
        self: &Arc<Self>,
        request: PullRequestRef,
    ) -> Result<PrSurfaceSubscription, ForgeHostError> {
        let (lease, scope) = self.open_pr_surface_scoped(request.clone()).await?;
        let key = GroupKey::new(scope, &request);
        let polls = &self.surface_polls;
        let mut spare = None;
        let (held, generation, spawn) = {
            let mut guard = polls.state.lock().expect("surface polls poisoned");
            let state = &mut *guard;
            match state.groups.get_mut(&key) {
                Some(group) => {
                    group.subscribers += 1;
                    spare = Some(lease);
                    (group.held.subscribe(), group.generation, None)
                }
                None => {
                    state.next_generation += 1;
                    let generation = state.next_generation;
                    let (sender, held) = watch::channel(Held::default());
                    state.groups.insert(
                        key.clone(),
                        Group {
                            generation,
                            request,
                            lease: Arc::new(lease),
                            subscribers: 1,
                            held: sender,
                            baseline: None,
                            last_read: None,
                            pace: Pace::Open,
                            next_due: Instant::now(),
                            urgent: true,
                        },
                    );
                    let spawn = (!state.running).then(|| self.subscribe_invalidations());
                    state.running = true;
                    (held, generation, spawn)
                }
            }
        };
        drop(spare);
        if let Some(invalidations) = spawn {
            tokio::spawn(run(
                Arc::downgrade(self),
                polls.state.clone(),
                polls.wake.clone(),
                invalidations,
            ));
        }
        polls.wake.notify_one();
        Ok(PrSurfaceSubscription {
            held,
            seen: 0,
            _member: Member {
                state: polls.state.clone(),
                wake: polls.wake.clone(),
                key,
                generation,
            },
        })
    }

    /// One poll pass: one batched fingerprint request per credential identity, then detail
    /// reads for the groups that need one, published to their subscribers.
    async fn surface_pass(
        &self,
        state: &Mutex<PollState>,
        targets: Vec<Target>,
        cadence: ForgePollCadence,
    ) {
        let started = Instant::now();
        let service = self.service.clone();
        let cache_started = service.as_ref().map(|service| service.cache_now());
        let fingerprints = match &service {
            Some(service) if service.is_scoped() => {
                let items: Vec<_> = targets
                    .iter()
                    .map(|target| (target.request.cwd.clone(), contract_ref(&target.request)))
                    .collect();
                Some(self.pull_request_watch_fingerprints(&items).await)
            }
            _ => None,
        };
        let plans: Vec<Option<(Option<PullRequestWatchFingerprint>, Freshness)>> = targets
            .iter()
            .enumerate()
            .map(|(index, target)| {
                let found = match &fingerprints {
                    Some(Ok(reads)) => match reads.get(index) {
                        Some(WatchFingerprintRead::Found(fingerprint)) => Some(fingerprint),
                        _ => None,
                    },
                    _ => None,
                };
                match found {
                    Some(fingerprint) => {
                        let reconcile = target.pace != Pace::Settled
                            && target.last_read.is_none_or(|at| {
                                started.saturating_duration_since(at) >= SURFACE_RECONCILE
                            });
                        if target.urgent {
                            Some((Some(fingerprint.clone()), Freshness::Held))
                        } else if target.baseline.as_ref() != Some(fingerprint) || reconcile {
                            Some((Some(fingerprint.clone()), Freshness::Pass))
                        } else {
                            None
                        }
                    }
                    // A refused batch (rate limit) reads only for a surface just opened.
                    None if matches!(fingerprints, Some(Err(_))) => {
                        target.urgent.then_some((None, Freshness::Cached))
                    }
                    None => (target.urgent || target.due).then_some((None, Freshness::Cached)),
                }
            })
            .collect();
        let live: Vec<bool> = {
            let state = state.lock().expect("surface polls poisoned");
            targets
                .iter()
                .map(|target| {
                    state
                        .groups
                        .get(&target.key)
                        .is_some_and(|group| group.generation == target.generation)
                })
                .collect()
        };
        let reads = futures_util::future::join_all(targets.iter().zip(&plans).zip(&live).map(
            |((target, plan), live)| {
                let service = service.clone();
                async move {
                    let (_, freshness) = plan.as_ref().filter(|_| *live)?;
                    if let (Some(service), Some(at)) = (&service, cache_started) {
                        let cutoff = match freshness {
                            Freshness::Pass => Some(at),
                            Freshness::Held => at.checked_sub(HELD_READ_GRACE),
                            Freshness::Cached => None,
                        };
                        if let Some(cutoff) = cutoff {
                            service.evict_cached_before(&target.request, cutoff);
                        }
                    }
                    Some(target.lease.read_detail().await)
                }
            },
        ))
        .await;
        let finished = Instant::now();
        let mut state = state.lock().expect("surface polls poisoned");
        for ((target, plan), read) in targets.into_iter().zip(plans).zip(reads) {
            let Some(group) = state
                .groups
                .get_mut(&target.key)
                .filter(|group| group.generation == target.generation)
            else {
                continue;
            };
            if let (Some((fingerprint, _)), Some(result)) = (plan, read) {
                if let Ok(detail) = &result {
                    if fingerprint.is_some() {
                        group.baseline = fingerprint;
                    }
                    group.last_read = Some(started);
                    group.pace = Pace::of(detail);
                }
                let unchanged = matches!(
                    (&result, &group.held.borrow().latest),
                    (Ok(new), Some(Ok(old))) if new == old
                );
                if !unchanged {
                    group.held.send_modify(|held| {
                        held.seq += 1;
                        held.latest = Some(result);
                    });
                }
            }
            group.next_due = finished + group.pace.interval(cadence);
        }
    }
}
