//! Client side of an exclusive, fenced lease in the control record.
//!
//! A channel connection (Slack, Discord, Telegram, ...) may be driven by one machine at a time.
//! [`LeaseCoordinator`] acquires, renews, releases and verifies that lease and remembers the highest
//! fence it has seen, so an old holder can never pass verification again. A platform supplies only
//! its [`LeasePlatform`]: key prefix, error label, TTL and the state type its callers read.
//!
//! [`InMemoryLeaseBackend`] fences within one process. Its owner seeds the highest persisted fence
//! with [`LeaseBackend::seed_min_fence`], so fences keep rising across restarts. [`LeaseBackend`] is
//! also the seam for a replicated [`crate::ControlNode`] backend.

use std::collections::BTreeMap;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use crate::state::{Command, ControlEntry, ControlState, Lease, Response};

/// How a platform's lease is named in [`LeaseError`] texts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeaseLabel {
    /// The lease itself, for example `discord lease`.
    pub lease: &'static str,
    /// Its fencing token, for example `discord lease fence`.
    pub fence: &'static str,
}

/// Errors from lease operations or fence verification.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LeaseError {
    #[error("{} is currently held by {holder} (fence {current_fence})", .label.lease)]
    HeldByOther {
        label: LeaseLabel,
        holder: String,
        current_fence: u64,
        expires_at_ms: u64,
    },
    #[error("stale {} {expected} (current: {current:?})", .label.fence)]
    StaleFence {
        label: LeaseLabel,
        expected: u64,
        current: Option<u64>,
    },
    #[error("{} {lease_seq} expired at {expires_at_ms} (now {now_ms})", .label.fence)]
    Expired {
        label: LeaseLabel,
        lease_seq: u64,
        expires_at_ms: u64,
        now_ms: u64,
    },
    #[error("{} is not held", .label.lease)]
    NotHeld { label: LeaseLabel },
    #[error("{} holder mismatch: expected {expected}, actual {actual}", .label.lease)]
    WrongHolder {
        label: LeaseLabel,
        expected: String,
        actual: String,
    },
    /// Built by backends, which serve every platform and so carry no label.
    #[error("lease backend error: {0}")]
    Backend(String),
}

/// Applies lease commands to a control record and reads it back.
pub trait LeaseBackend: Send + Sync {
    fn apply_command(&self, now_ms: u64, cmd: Command) -> Result<Response, LeaseError>;
    fn current_lease(&self, key: &str) -> Result<Option<Lease>, LeaseError>;
    fn clock_ms(&self) -> Result<u64, LeaseError>;
    /// Makes every later acquisition receive a fence above `min_fence`, the highest one persisted
    /// before a restart. Backends with durable Raft indices may keep the default no-op.
    fn seed_min_fence(&self, _min_fence: u64) {}
}

struct InMemoryState {
    next_index: u64,
    state: ControlState,
}

/// Deterministic single-node [`LeaseBackend`] backed directly by [`ControlState`].
pub struct InMemoryLeaseBackend {
    inner: Mutex<InMemoryState>,
}

impl Default for InMemoryLeaseBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryLeaseBackend {
    pub fn new() -> Self {
        Self::starting_at(1)
    }

    /// The first issued control index, and so the first fence, is `min_next_index.max(1)`.
    pub fn starting_at(min_next_index: u64) -> Self {
        Self {
            inner: Mutex::new(InMemoryState {
                next_index: min_next_index.max(1),
                state: ControlState::default(),
            }),
        }
    }
}

impl LeaseBackend for InMemoryLeaseBackend {
    fn apply_command(&self, now_ms: u64, cmd: Command) -> Result<Response, LeaseError> {
        let mut guard = lock(&self.inner);
        let index = guard.next_index;
        guard.next_index = index.saturating_add(1);
        Ok(guard.state.apply(index, &ControlEntry::new(now_ms, &cmd)))
    }

    fn current_lease(&self, key: &str) -> Result<Option<Lease>, LeaseError> {
        Ok(lock(&self.inner).state.leases.get(key).cloned())
    }

    fn clock_ms(&self) -> Result<u64, LeaseError> {
        Ok(lock(&self.inner).state.clock_ms)
    }

    fn seed_min_fence(&self, min_fence: u64) {
        let mut guard = lock(&self.inner);
        guard.next_index = guard.next_index.max(min_fence.saturating_add(1));
    }
}

/// A lease as the coordinator sees it. [`LeasePlatform::state`] turns it into the platform's type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeaseSnapshot {
    pub connection_id: String,
    pub lease_key: String,
    /// `None` once the lease was released.
    pub holder_machine_id: Option<String>,
    pub lease_seq: u64,
    /// When this coordinator first acquired `lease_seq`, if it did.
    pub acquired_at_ms: Option<u64>,
    pub expires_at_ms: Option<u64>,
    pub active: bool,
}

/// What one channel platform adds to the shared lease client.
pub trait LeasePlatform {
    /// Leases live under `<KEY_PREFIX>/<connection_id>`.
    const KEY_PREFIX: &'static str;
    const LABEL: LeaseLabel;
    const DEFAULT_TTL_MS: u64;
    type State;

    fn state(snapshot: LeaseSnapshot) -> Self::State;
}

/// Canonical control-record key of a platform's lease for `connection_id`.
pub fn lease_key<P: LeasePlatform>(connection_id: &str) -> String {
    format!("{}/{connection_id}", P::KEY_PREFIX)
}

#[derive(Default)]
struct SeenFence {
    highest: u64,
    /// The last fence granted to an acquire here, and when it was first granted.
    acquired: Option<(u64, u64)>,
}

/// Coordinates ownership of `P`'s connection leases and their monotonic `lease_seq` fences.
pub struct LeaseCoordinator<P> {
    backend: Arc<dyn LeaseBackend>,
    default_ttl_ms: u64,
    seen: Mutex<BTreeMap<String, SeenFence>>,
    platform: PhantomData<fn() -> P>,
}

impl<P: LeasePlatform> LeaseCoordinator<P> {
    pub fn new(backend: Arc<dyn LeaseBackend>) -> Self {
        Self::with_ttl(backend, P::DEFAULT_TTL_MS)
    }

    pub fn in_memory() -> Self {
        Self::new(Arc::new(InMemoryLeaseBackend::new()))
    }

    pub fn with_ttl(backend: Arc<dyn LeaseBackend>, default_ttl_ms: u64) -> Self {
        Self {
            backend,
            default_ttl_ms: default_ttl_ms.max(1),
            seen: Mutex::new(BTreeMap::new()),
            platform: PhantomData,
        }
    }

    /// Acquires the connection's lease for `holder_machine_id` with the default TTL.
    pub fn acquire(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        now_ms: u64,
    ) -> Result<P::State, LeaseError> {
        self.acquire_with_ttl(
            connection_id,
            holder_machine_id,
            self.default_ttl_ms,
            now_ms,
        )
    }

    pub fn acquire_with_ttl(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<P::State, LeaseError> {
        let key = lease_key::<P>(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseAcquire {
                key: key.clone(),
                holder: holder_machine_id.to_owned(),
                ttl_ms: ttl_ms.max(1),
            },
        )?;
        match resp {
            Response::LeaseGranted {
                fence,
                expires_at_ms,
            } => {
                let acquired_at_ms = self.record_acquired(connection_id, fence, now_ms);
                Ok(P::state(LeaseSnapshot {
                    connection_id: connection_id.to_owned(),
                    lease_key: key,
                    holder_machine_id: Some(holder_machine_id.to_owned()),
                    lease_seq: fence,
                    acquired_at_ms: Some(acquired_at_ms),
                    expires_at_ms: Some(expires_at_ms),
                    active: true,
                }))
            }
            Response::LeaseHeld {
                holder,
                fence,
                expires_at_ms,
            } => {
                self.record_highest(connection_id, fence);
                Err(LeaseError::HeldByOther {
                    label: P::LABEL,
                    holder,
                    current_fence: fence,
                    expires_at_ms,
                })
            }
            other => Err(unexpected("LeaseAcquire", &other)),
        }
    }

    /// Renews the lease held by `holder_machine_id` at `lease_seq` with the default TTL.
    pub fn renew(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<P::State, LeaseError> {
        self.refuse_below_highest(connection_id, lease_seq)?;
        let key = lease_key::<P>(connection_id);
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseRenew {
                key: key.clone(),
                holder: holder_machine_id.to_owned(),
                fence: lease_seq,
                ttl_ms: self.default_ttl_ms,
            },
        )?;
        match resp {
            Response::LeaseGranted {
                fence,
                expires_at_ms,
            } => {
                self.record_highest(connection_id, fence);
                Ok(P::state(LeaseSnapshot {
                    connection_id: connection_id.to_owned(),
                    lease_key: key,
                    holder_machine_id: Some(holder_machine_id.to_owned()),
                    lease_seq: fence,
                    acquired_at_ms: Some(self.acquired_at(connection_id, fence).unwrap_or(now_ms)),
                    expires_at_ms: Some(expires_at_ms),
                    active: true,
                }))
            }
            Response::StaleFence { current } => {
                self.record_current(connection_id, current);
                Err(stale::<P>(
                    lease_seq,
                    current.or_else(|| self.highest_fence(connection_id)),
                ))
            }
            other => Err(unexpected("LeaseRenew", &other)),
        }
    }

    /// Releases the lease held by `holder_machine_id` at `lease_seq`.
    ///
    /// The highest seen fence is kept, so the released token never passes verification again.
    pub fn release(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<(), LeaseError> {
        let resp = self.backend.apply_command(
            now_ms,
            Command::LeaseRelease {
                key: lease_key::<P>(connection_id),
                holder: holder_machine_id.to_owned(),
                fence: lease_seq,
            },
        )?;
        match resp {
            Response::LeaseReleased => {
                self.record_highest(connection_id, lease_seq);
                Ok(())
            }
            Response::StaleFence { current } => {
                self.record_current(connection_id, current);
                Err(stale::<P>(lease_seq, current))
            }
            other => Err(unexpected("LeaseRelease", &other)),
        }
    }

    /// Strict fence check for inbound events and outbound replies.
    ///
    /// Refuses fence 0, a fence below the highest seen, a missing or released lease, another
    /// holder, and a lease expired at the later of the control clock and `now_ms`.
    pub fn verify_fence(
        &self,
        connection_id: &str,
        holder_machine_id: &str,
        lease_seq: u64,
        now_ms: u64,
    ) -> Result<(), LeaseError> {
        if lease_seq == 0 {
            return Err(stale::<P>(0, self.highest_fence(connection_id)));
        }
        self.refuse_below_highest(connection_id, lease_seq)?;

        let Some(lease) = self.backend.current_lease(&lease_key::<P>(connection_id))? else {
            return Err(match self.highest_fence(connection_id) {
                Some(highest) => stale::<P>(lease_seq, Some(highest)),
                None => LeaseError::NotHeld { label: P::LABEL },
            });
        };
        self.record_highest(connection_id, lease.fence);
        if lease.fence != lease_seq {
            return Err(stale::<P>(lease_seq, Some(lease.fence)));
        }
        if lease.holder != holder_machine_id {
            return Err(LeaseError::WrongHolder {
                label: P::LABEL,
                expected: holder_machine_id.to_owned(),
                actual: lease.holder,
            });
        }
        let effective_now = self.backend.clock_ms()?.max(now_ms);
        if effective_now >= lease.expires_at_ms {
            return Err(LeaseError::Expired {
                label: P::LABEL,
                lease_seq,
                expires_at_ms: lease.expires_at_ms,
                now_ms: effective_now,
            });
        }
        Ok(())
    }

    /// The lease in the control record, or `None` when there is none (never held, or released).
    pub fn current_state(
        &self,
        connection_id: &str,
        now_ms: u64,
    ) -> Result<Option<P::State>, LeaseError> {
        let effective_now = self.backend.clock_ms()?.max(now_ms);
        let key = lease_key::<P>(connection_id);
        let Some(lease) = self.backend.current_lease(&key)? else {
            return Ok(None);
        };
        self.record_highest(connection_id, lease.fence);
        Ok(Some(P::state(LeaseSnapshot {
            connection_id: connection_id.to_owned(),
            lease_key: key,
            holder_machine_id: Some(lease.holder),
            lease_seq: lease.fence,
            acquired_at_ms: self.acquired_at(connection_id, lease.fence),
            expires_at_ms: Some(lease.expires_at_ms),
            active: effective_now < lease.expires_at_ms,
        })))
    }

    /// Like [`Self::current_state`], but a released lease is reported as inactive, without a holder,
    /// at the highest fence seen.
    pub fn state(&self, connection_id: &str, now_ms: u64) -> Result<Option<P::State>, LeaseError> {
        if let Some(current) = self.current_state(connection_id, now_ms)? {
            return Ok(Some(current));
        }
        Ok(self.highest_fence(connection_id).map(|highest| {
            P::state(LeaseSnapshot {
                connection_id: connection_id.to_owned(),
                lease_key: lease_key::<P>(connection_id),
                holder_machine_id: None,
                lease_seq: highest,
                acquired_at_ms: None,
                expires_at_ms: None,
                active: false,
            })
        }))
    }

    /// Highest fence seen for `connection_id`.
    pub fn highest_fence(&self, connection_id: &str) -> Option<u64> {
        lock(&self.seen).get(connection_id).map(|s| s.highest)
    }

    fn refuse_below_highest(&self, connection_id: &str, lease_seq: u64) -> Result<(), LeaseError> {
        match self.highest_fence(connection_id) {
            Some(highest) if lease_seq < highest => Err(stale::<P>(lease_seq, Some(highest))),
            _ => Ok(()),
        }
    }

    fn record_highest(&self, connection_id: &str, fence: u64) {
        let mut seen = lock(&self.seen);
        let entry = seen.entry(connection_id.to_owned()).or_default();
        entry.highest = entry.highest.max(fence);
    }

    fn record_current(&self, connection_id: &str, current: Option<u64>) {
        if let Some(fence) = current {
            self.record_highest(connection_id, fence);
        }
    }

    /// Records a grant and returns when `fence` was first acquired: acquiring a live lease again
    /// extends it under the same fence.
    fn record_acquired(&self, connection_id: &str, fence: u64, now_ms: u64) -> u64 {
        let mut seen = lock(&self.seen);
        let entry = seen.entry(connection_id.to_owned()).or_default();
        entry.highest = entry.highest.max(fence);
        match entry.acquired {
            Some((acquired, at)) if acquired == fence => at,
            _ => {
                entry.acquired = Some((fence, now_ms));
                now_ms
            }
        }
    }

    fn acquired_at(&self, connection_id: &str, fence: u64) -> Option<u64> {
        let (acquired, at) = lock(&self.seen).get(connection_id)?.acquired?;
        (acquired == fence).then_some(at)
    }
}

fn stale<P: LeasePlatform>(expected: u64, current: Option<u64>) -> LeaseError {
    LeaseError::StaleFence {
        label: P::LABEL,
        expected,
        current,
    }
}

fn unexpected(command: &str, response: &Response) -> LeaseError {
    LeaseError::Backend(format!(
        "unexpected control response to {command}: {response:?}"
    ))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Probe;

    impl LeasePlatform for Probe {
        const KEY_PREFIX: &'static str = "probe.conn";
        const LABEL: LeaseLabel = LeaseLabel {
            lease: "probe lease",
            fence: "probe lease fence",
        };
        const DEFAULT_TTL_MS: u64 = 100;
        type State = LeaseSnapshot;

        fn state(snapshot: LeaseSnapshot) -> LeaseSnapshot {
            snapshot
        }
    }

    fn stale(expected: u64, current: Option<u64>) -> LeaseError {
        super::stale::<Probe>(expected, current)
    }

    /// Two coordinators over one record stand for two machines.
    fn two_machines() -> (LeaseCoordinator<Probe>, LeaseCoordinator<Probe>) {
        let record = Arc::new(InMemoryLeaseBackend::new());
        (
            LeaseCoordinator::new(record.clone()),
            LeaseCoordinator::new(record),
        )
    }

    #[test]
    fn a_taken_over_lease_never_serves_its_old_holder_again() {
        let (a, b) = two_machines();
        let first = a.acquire("c", "mac-a", 1_000).unwrap();
        assert_eq!(first.lease_key, "probe.conn/c");
        assert_eq!(first.expires_at_ms, Some(1_100));
        assert!(matches!(
            b.acquire("c", "mac-b", 1_099),
            Err(LeaseError::HeldByOther { ref holder, .. }) if holder == "mac-a"
        ));

        let second = b.acquire("c", "mac-b", 1_100).unwrap();
        assert!(second.lease_seq > first.lease_seq);
        let refused = stale(first.lease_seq, Some(second.lease_seq));
        // `a` has not seen the takeover: the record refuses it, and from then on so does `a`.
        assert_eq!(
            a.renew("c", "mac-a", first.lease_seq, 1_101),
            Err(refused.clone())
        );
        assert_eq!(a.highest_fence("c"), Some(second.lease_seq));
        assert_eq!(
            a.verify_fence("c", "mac-a", first.lease_seq, 1_101),
            Err(refused.clone())
        );
        assert_eq!(
            a.release("c", "mac-a", first.lease_seq, 1_101),
            Err(refused)
        );
        b.verify_fence("c", "mac-b", second.lease_seq, 1_101)
            .unwrap();
    }

    #[test]
    fn a_live_token_is_useless_to_another_holder() {
        let (a, b) = two_machines();
        let held = a.acquire("c", "mac-a", 1_000).unwrap();
        let seq = held.lease_seq;
        assert_eq!(
            b.verify_fence("c", "mac-b", seq, 1_001),
            Err(LeaseError::WrongHolder {
                label: Probe::LABEL,
                expected: "mac-b".to_owned(),
                actual: "mac-a".to_owned(),
            })
        );
        assert_eq!(
            b.renew("c", "mac-b", seq, 1_001),
            Err(stale(seq, Some(seq)))
        );
        assert_eq!(
            b.release("c", "mac-b", seq, 1_001),
            Err(stale(seq, Some(seq)))
        );
        // Neither attempt moved the expiry or ended the lease.
        assert_eq!(a.current_state("c", 1_001), Ok(Some(held)));
    }

    #[test]
    fn fence_zero_is_refused_whatever_is_held() {
        let (a, _) = two_machines();
        assert_eq!(a.verify_fence("c", "mac-a", 0, 1), Err(stale(0, None)));
        let seq = a.acquire("c", "mac-a", 1).unwrap().lease_seq;
        assert_eq!(a.verify_fence("c", "mac-a", 0, 1), Err(stale(0, Some(seq))));
    }

    #[test]
    fn expiry_follows_the_later_of_the_control_and_the_caller_clock() {
        let (a, _) = two_machines();
        let seq = a.acquire("c", "mac-a", 1_000).unwrap().lease_seq;
        let expired = |now_ms| {
            Err(LeaseError::Expired {
                label: Probe::LABEL,
                lease_seq: seq,
                expires_at_ms: 1_100,
                now_ms,
            })
        };
        a.verify_fence("c", "mac-a", seq, 1_099).unwrap();
        assert_eq!(a.verify_fence("c", "mac-a", seq, 1_100), expired(1_100));

        // Another connection moves the control clock on; a caller whose clock is behind gains nothing.
        a.acquire("other", "mac-a", 5_000).unwrap();
        assert_eq!(a.verify_fence("c", "mac-a", seq, 1_001), expired(5_000));
        assert!(!a.current_state("c", 1_001).unwrap().unwrap().active);
    }

    #[test]
    fn a_seeded_floor_keeps_fences_rising_after_a_restart() {
        let record = Arc::new(InMemoryLeaseBackend::new());
        record.seed_min_fence(50);
        record.seed_min_fence(7);
        let a = LeaseCoordinator::<Probe>::new(record);
        assert_eq!(a.acquire("c", "mac-a", 1).unwrap().lease_seq, 51);
    }

    #[test]
    fn a_released_fence_stays_dead_and_only_state_reports_it() {
        let (a, _) = two_machines();
        assert_eq!(a.state("c", 1), Ok(None));
        assert_eq!(
            a.verify_fence("c", "mac-a", 1, 1),
            Err(LeaseError::NotHeld {
                label: Probe::LABEL
            })
        );
        let seq = a.acquire("c", "mac-a", 1).unwrap().lease_seq;
        a.release("c", "mac-a", seq, 2).unwrap();

        assert_eq!(
            a.verify_fence("c", "mac-a", seq, 2),
            Err(stale(seq, Some(seq)))
        );
        assert_eq!(
            a.renew("c", "mac-a", seq, 2),
            Err(stale(seq, Some(seq))),
            "the record has no fence to report, so the highest seen one is named"
        );
        assert_eq!(a.current_state("c", 2), Ok(None));
        let released = a.state("c", 2).unwrap().unwrap();
        assert_eq!(
            (
                released.lease_seq,
                released.holder_machine_id,
                released.active
            ),
            (seq, None, false)
        );
        assert!(a.acquire("c", "mac-a", 3).unwrap().lease_seq > seq);
    }

    #[test]
    fn acquire_time_belongs_to_the_fence_it_was_recorded_for() {
        let (a, b) = two_machines();
        let first = a.acquire("c", "mac-a", 1_000).unwrap();
        let again = a.acquire("c", "mac-a", 1_050).unwrap();
        assert_eq!(again.lease_seq, first.lease_seq);
        assert_eq!(again.acquired_at_ms, Some(1_000));
        let renewed = a.renew("c", "mac-a", first.lease_seq, 1_060).unwrap();
        assert_eq!(renewed.acquired_at_ms, Some(1_000));

        // `b` did not acquire this fence, so it does not know when that happened.
        let seen = b.state("c", 1_060).unwrap().unwrap();
        assert_eq!(seen.acquired_at_ms, None);
        let renewed = b.renew("c", "mac-a", first.lease_seq, 1_070).unwrap();
        assert_eq!(renewed.acquired_at_ms, Some(1_070));

        let next = b.acquire("c", "mac-b", 2_000).unwrap();
        assert_eq!(next.acquired_at_ms, Some(2_000));
        assert_eq!(a.state("c", 2_000).unwrap().unwrap().acquired_at_ms, None);
    }

    #[test]
    fn an_unexpected_control_response_is_a_backend_error() {
        struct Confused;
        impl LeaseBackend for Confused {
            fn apply_command(&self, _: u64, _: Command) -> Result<Response, LeaseError> {
                Ok(Response::TermStarted)
            }
            fn current_lease(&self, _: &str) -> Result<Option<Lease>, LeaseError> {
                Ok(None)
            }
            fn clock_ms(&self) -> Result<u64, LeaseError> {
                Ok(0)
            }
        }
        let a = LeaseCoordinator::<Probe>::new(Arc::new(Confused));
        let error = |command| {
            LeaseError::Backend(format!(
                "unexpected control response to {command}: TermStarted"
            ))
        };
        assert_eq!(a.acquire("c", "m", 1), Err(error("LeaseAcquire")));
        assert_eq!(a.renew("c", "m", 1, 1), Err(error("LeaseRenew")));
        assert_eq!(a.release("c", "m", 1, 1), Err(error("LeaseRelease")));
        assert_eq!(a.highest_fence("c"), None);
    }
}
