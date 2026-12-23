//! Bounded, deterministic-clock browser presence lease registry.
//!
//! Tracks active viewer or agent interactive-control presence per `(thread_id, tab_id)` with
//! bounded TTLs, explicit renew/release, and fail-closed conflict refusal when another live
//! lease owns interactive control.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Default TTL applied when callers omit an explicit lease duration.
pub const DEFAULT_PRESENCE_LEASE_TTL: Duration = Duration::from_secs(30);
/// Minimum allowed presence lease TTL.
pub const MIN_PRESENCE_LEASE_TTL: Duration = Duration::from_secs(1);
/// Maximum allowed presence lease TTL.
pub const MAX_PRESENCE_LEASE_TTL: Duration = Duration::from_secs(120);
/// Default upper bound on concurrently tracked live presence leases.
pub const MAX_PRESENCE_LEASES: usize = 4096;

/// Wire refusal reason when a live non-human lease conflicts with a claim or interactive op.
pub const PRESENCE_LEASE_CONFLICT_CODE: &str = "presence_lease_conflict";

/// Role of the session holding interactive presence on a browser tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeaseOwnerKind {
    /// Automated agent session driving a tab.
    Agent,
    /// Local user driving a tab through live view or browser control.
    HumanLocal,
    /// Remote paired viewer driving a tab through live view.
    HumanRemote,
}

impl LeaseOwnerKind {
    /// True when the lease belongs to a human viewer (local or remote).
    pub const fn is_human(self) -> bool {
        matches!(self, Self::HumanLocal | Self::HumanRemote)
    }
}

/// Bounds and defaults for a [`BrowserPresenceLeaseRegistry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PresenceLeaseConfig {
    pub default_ttl: Duration,
    pub min_ttl: Duration,
    pub max_ttl: Duration,
    pub max_entries: usize,
}

impl Default for PresenceLeaseConfig {
    fn default() -> Self {
        Self {
            default_ttl: DEFAULT_PRESENCE_LEASE_TTL,
            min_ttl: MIN_PRESENCE_LEASE_TTL,
            max_ttl: MAX_PRESENCE_LEASE_TTL,
            max_entries: MAX_PRESENCE_LEASES,
        }
    }
}

impl PresenceLeaseConfig {
    fn clamp_ttl(&self, requested: Option<Duration>) -> Duration {
        let floor = self.min_ttl.max(Duration::from_millis(1));
        let ceiling = self.max_ttl.max(floor);
        requested.unwrap_or(self.default_ttl).clamp(floor, ceiling)
    }
}

/// Snapshot of an active browser tab presence lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserPresenceLease {
    pub lease_id: u64,
    pub thread_id: String,
    pub tab_id: String,
    pub holder_id: String,
    pub owner_kind: LeaseOwnerKind,
    pub acquired_at: Instant,
    pub expires_at: Instant,
}

impl BrowserPresenceLease {
    /// True when this lease has not expired at `now` (half-open `[acquired_at, expires_at)`).
    pub fn is_live_at(&self, now: Instant) -> bool {
        now < self.expires_at
    }

    /// Remaining validity duration at `now`, or zero once expired.
    pub fn remaining_at(&self, now: Instant) -> Duration {
        self.expires_at.saturating_duration_since(now)
    }
}

/// Typed, actionable failure returned by [`BrowserPresenceLeaseRegistry`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PresenceLeaseError {
    #[error(
        "tab interactive presence is held by {current_holder_id} ({current_owner:?}) for another {expires_in_ms} ms"
    )]
    Conflict {
        current_holder_id: String,
        current_owner: LeaseOwnerKind,
        expires_in_ms: u64,
    },
    #[error("presence lease not found or already expired")]
    NotFound,
    #[error("caller does not own the active presence lease")]
    NotHolder,
    #[error("presence lease capacity exceeded ({max_entries} live leases)")]
    CapacityExceeded { max_entries: usize },
    #[error("invalid presence lease parameter: {0}")]
    InvalidInput(&'static str),
}

impl PresenceLeaseError {
    /// Wire-level refusal code suitable for `ScreenTabOutcome::Refused`.
    pub const fn wire_code(&self) -> &'static str {
        match self {
            Self::Conflict { current_owner, .. } if current_owner.is_human() => "user_in_control",
            Self::Conflict { .. } => PRESENCE_LEASE_CONFLICT_CODE,
            Self::NotFound => "lease_lost",
            Self::NotHolder => "not_owner",
            Self::CapacityExceeded { .. } => "tab_limit",
            Self::InvalidInput(_) => "params_not_allowed",
        }
    }
}

type LeaseKey = (String, String);

#[derive(Debug)]
struct RegistryState {
    next_lease_id: u64,
    leases: HashMap<LeaseKey, BrowserPresenceLease>,
}

impl Default for RegistryState {
    fn default() -> Self {
        Self {
            next_lease_id: 1,
            leases: HashMap::new(),
        }
    }
}

/// Bounded thread-safe registry of per-tab browser presence leases.
#[derive(Debug)]
pub struct BrowserPresenceLeaseRegistry {
    config: PresenceLeaseConfig,
    state: Mutex<RegistryState>,
}

impl Default for BrowserPresenceLeaseRegistry {
    fn default() -> Self {
        Self::new(PresenceLeaseConfig::default())
    }
}

impl BrowserPresenceLeaseRegistry {
    pub fn new(config: PresenceLeaseConfig) -> Self {
        Self {
            config,
            state: Mutex::new(RegistryState::default()),
        }
    }

    pub const fn config(&self) -> PresenceLeaseConfig {
        self.config
    }

    /// Acquires (or idempotently renews for the same `(holder_id, owner_kind)`) an exclusive
    /// presence lease on `(thread_id, tab_id)` at `now`.
    pub fn acquire_at(
        &self,
        thread_id: &str,
        tab_id: &str,
        holder_id: &str,
        owner_kind: LeaseOwnerKind,
        ttl: Option<Duration>,
        now: Instant,
    ) -> Result<BrowserPresenceLease, PresenceLeaseError> {
        validate_key(thread_id, tab_id)?;
        if holder_id.trim().is_empty() {
            return Err(PresenceLeaseError::InvalidInput(
                "holder_id must not be empty",
            ));
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.acquire_locked(
            &mut state,
            (thread_id, tab_id),
            holder_id,
            owner_kind,
            ttl,
            now,
        )
    }

    fn acquire_locked(
        &self,
        state: &mut RegistryState,
        (thread_id, tab_id): (&str, &str),
        holder_id: &str,
        owner_kind: LeaseOwnerKind,
        ttl: Option<Duration>,
        now: Instant,
    ) -> Result<BrowserPresenceLease, PresenceLeaseError> {
        let duration = self.config.clamp_ttl(ttl);
        let key = (thread_id.to_owned(), tab_id.to_owned());

        if let Some(existing) = state.leases.get_mut(&key) {
            if existing.is_live_at(now) {
                if existing.holder_id == holder_id && existing.owner_kind == owner_kind {
                    existing.expires_at = now + duration;
                    return Ok(existing.clone());
                }
                return Err(conflict_error(existing, now));
            }
            state.leases.remove(&key);
        }

        if state.leases.len() >= self.config.max_entries {
            state.leases.retain(|_, lease| lease.is_live_at(now));
            if state.leases.len() >= self.config.max_entries {
                return Err(PresenceLeaseError::CapacityExceeded {
                    max_entries: self.config.max_entries,
                });
            }
        }

        let lease_id = state.next_lease_id;
        state.next_lease_id = state.next_lease_id.saturating_add(1).max(1);
        let lease = BrowserPresenceLease {
            lease_id,
            thread_id: thread_id.to_owned(),
            tab_id: tab_id.to_owned(),
            holder_id: holder_id.to_owned(),
            owner_kind,
            acquired_at: now,
            expires_at: now + duration,
        };
        state.leases.insert(key, lease.clone());
        Ok(lease)
    }

    /// Wall-clock convenience wrapper around [`Self::acquire_at`].
    pub fn acquire(
        &self,
        thread_id: &str,
        tab_id: &str,
        holder_id: &str,
        owner_kind: LeaseOwnerKind,
        ttl: Option<Duration>,
    ) -> Result<BrowserPresenceLease, PresenceLeaseError> {
        self.acquire_at(
            thread_id,
            tab_id,
            holder_id,
            owner_kind,
            ttl,
            Instant::now(),
        )
    }

    /// Acquires (or renews) a person's lease at `now`. A live agent lease gives way at once, because a
    /// person may always take a tab; another person's live lease still conflicts.
    pub fn acquire_for_person_at(
        &self,
        thread_id: &str,
        tab_id: &str,
        holder_id: &str,
        owner_kind: LeaseOwnerKind,
        now: Instant,
    ) -> Result<BrowserPresenceLease, PresenceLeaseError> {
        validate_key(thread_id, tab_id)?;
        if holder_id.trim().is_empty() || !owner_kind.is_human() {
            return Err(PresenceLeaseError::InvalidInput(
                "a person's lease needs a holder_id and a human owner_kind",
            ));
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = (thread_id.to_owned(), tab_id.to_owned());
        if state
            .leases
            .get(&key)
            .is_some_and(|l| l.owner_kind == LeaseOwnerKind::Agent)
        {
            state.leases.remove(&key);
        }
        self.acquire_locked(
            &mut state,
            (thread_id, tab_id),
            holder_id,
            owner_kind,
            None,
            now,
        )
    }

    /// Acquires (or renews) `thread_id`'s agent lease on a tab that several threads can name (a
    /// person's Chrome tab), failing with [PresenceLeaseError::Conflict] while any other thread holds
    /// a live lease on it.
    pub fn acquire_shared_tab_at(
        &self,
        thread_id: &str,
        tab_id: &str,
        ttl: Option<Duration>,
        now: Instant,
    ) -> Result<BrowserPresenceLease, PresenceLeaseError> {
        validate_key(thread_id, tab_id)?;
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(other) = state.leases.values().find(|lease| {
            lease.tab_id == tab_id && lease.thread_id != thread_id && lease.is_live_at(now)
        }) {
            return Err(conflict_error(other, now));
        }
        self.acquire_locked(
            &mut state,
            (thread_id, tab_id),
            thread_id,
            LeaseOwnerKind::Agent,
            ttl,
            now,
        )
    }

    /// Wall-clock convenience wrapper around [`Self::acquire_shared_tab_at`].
    pub fn acquire_shared_tab(
        &self,
        thread_id: &str,
        tab_id: &str,
        ttl: Option<Duration>,
    ) -> Result<BrowserPresenceLease, PresenceLeaseError> {
        self.acquire_shared_tab_at(thread_id, tab_id, ttl, Instant::now())
    }

    /// Ends every agent lease of `thread_id` (its turn ended), so other threads need not wait for them.
    pub fn release_agent_thread(&self, thread_id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.leases.retain(|(thread, _), lease| {
            thread != thread_id || lease.owner_kind != LeaseOwnerKind::Agent
        });
    }

    /// Explicitly renews an unexpired lease owned by `(lease_id, holder_id)` at `now`.
    pub fn renew_at(
        &self,
        thread_id: &str,
        tab_id: &str,
        lease_id: u64,
        holder_id: &str,
        ttl: Option<Duration>,
        now: Instant,
    ) -> Result<BrowserPresenceLease, PresenceLeaseError> {
        validate_key(thread_id, tab_id)?;
        if holder_id.trim().is_empty() {
            return Err(PresenceLeaseError::InvalidInput(
                "holder_id must not be empty",
            ));
        }
        let duration = self.config.clamp_ttl(ttl);
        let key = (thread_id.to_owned(), tab_id.to_owned());
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());

        let Some(existing) = state.leases.get_mut(&key) else {
            return Err(PresenceLeaseError::NotFound);
        };
        if !existing.is_live_at(now) {
            state.leases.remove(&key);
            return Err(PresenceLeaseError::NotFound);
        }
        if existing.lease_id != lease_id || existing.holder_id != holder_id {
            return Err(PresenceLeaseError::NotHolder);
        }
        existing.expires_at = now + duration;
        Ok(existing.clone())
    }

    /// Wall-clock convenience wrapper around [`Self::renew_at`].
    pub fn renew(
        &self,
        thread_id: &str,
        tab_id: &str,
        lease_id: u64,
        holder_id: &str,
        ttl: Option<Duration>,
    ) -> Result<BrowserPresenceLease, PresenceLeaseError> {
        self.renew_at(thread_id, tab_id, lease_id, holder_id, ttl, Instant::now())
    }

    /// Explicitly releases a lease owned by `(lease_id, holder_id)` at `now`.
    ///
    /// Returns `Ok(true)` when a live matching lease was released, `Ok(false)` when no live
    /// lease existed (already released or expired), and `Err(NotHolder)` when another live
    /// holder owns the tab.
    pub fn release_at(
        &self,
        thread_id: &str,
        tab_id: &str,
        lease_id: u64,
        holder_id: &str,
        now: Instant,
    ) -> Result<bool, PresenceLeaseError> {
        validate_key(thread_id, tab_id)?;
        if holder_id.trim().is_empty() {
            return Err(PresenceLeaseError::InvalidInput(
                "holder_id must not be empty",
            ));
        }
        let key = (thread_id.to_owned(), tab_id.to_owned());
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());

        let Some(existing) = state.leases.get(&key) else {
            return Ok(false);
        };
        if !existing.is_live_at(now) {
            state.leases.remove(&key);
            return Ok(false);
        }
        if existing.lease_id != lease_id || existing.holder_id != holder_id {
            return Err(PresenceLeaseError::NotHolder);
        }
        state.leases.remove(&key);
        Ok(true)
    }

    /// Wall-clock convenience wrapper around [`Self::release_at`].
    pub fn release(
        &self,
        thread_id: &str,
        tab_id: &str,
        lease_id: u64,
        holder_id: &str,
    ) -> Result<bool, PresenceLeaseError> {
        self.release_at(thread_id, tab_id, lease_id, holder_id, Instant::now())
    }

    /// Passive conflict check before executing interactive control on `(thread_id, tab_id)`.
    ///
    /// Returns `Ok(())` when no lease is active, when the stored lease has expired (`expires_at <= now`),
    /// or when the active lease belongs to `(holder_id, owner_kind)`. Fails closed with
    /// [`PresenceLeaseError::Conflict`] when another live holder owns interactive control.
    pub fn check_interactive_at(
        &self,
        thread_id: &str,
        tab_id: &str,
        holder_id: &str,
        owner_kind: LeaseOwnerKind,
        now: Instant,
    ) -> Result<(), PresenceLeaseError> {
        let key = (thread_id.to_owned(), tab_id.to_owned());
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(existing) = state.leases.get(&key) else {
            return Ok(());
        };
        if !existing.is_live_at(now) {
            state.leases.remove(&key);
            return Ok(());
        }
        if existing.holder_id == holder_id && existing.owner_kind == owner_kind {
            return Ok(());
        }
        Err(conflict_error(existing, now))
    }

    /// Wall-clock convenience wrapper around [`Self::check_interactive_at`].
    pub fn check_interactive(
        &self,
        thread_id: &str,
        tab_id: &str,
        holder_id: &str,
        owner_kind: LeaseOwnerKind,
    ) -> Result<(), PresenceLeaseError> {
        self.check_interactive_at(thread_id, tab_id, holder_id, owner_kind, Instant::now())
    }

    /// Returns the live presence lease on `(thread_id, tab_id)` at `now`, pruning if expired.
    pub fn active_lease_at(
        &self,
        thread_id: &str,
        tab_id: &str,
        now: Instant,
    ) -> Option<BrowserPresenceLease> {
        let key = (thread_id.to_owned(), tab_id.to_owned());
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let live = state.leases.get(&key).is_some_and(|l| l.is_live_at(now));
        if live {
            state.leases.get(&key).cloned()
        } else {
            state.leases.remove(&key);
            None
        }
    }

    /// Unconditionally removes any lease held for a closed or detached tab.
    pub fn release_tab(&self, thread_id: &str, tab_id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .leases
            .remove(&(thread_id.to_owned(), tab_id.to_owned()));
    }

    /// Removes all tracked leases (e.g. on port shutdown).
    pub fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.leases.clear();
    }

    /// Evicts all leases expired at `now` and returns how many entries were pruned.
    pub fn prune_expired_at(&self, now: Instant) -> usize {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let before = state.leases.len();
        state.leases.retain(|_, lease| lease.is_live_at(now));
        before.saturating_sub(state.leases.len())
    }

    /// Number of currently live (unexpired) leases at `now`.
    pub fn live_count_at(&self, now: Instant) -> usize {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.leases.values().filter(|l| l.is_live_at(now)).count()
    }
}

fn validate_key(thread_id: &str, tab_id: &str) -> Result<(), PresenceLeaseError> {
    if thread_id.trim().is_empty() {
        return Err(PresenceLeaseError::InvalidInput(
            "thread_id must not be empty",
        ));
    }
    if tab_id.trim().is_empty() {
        return Err(PresenceLeaseError::InvalidInput("tab_id must not be empty"));
    }
    Ok(())
}

fn conflict_error(existing: &BrowserPresenceLease, now: Instant) -> PresenceLeaseError {
    let expires_in_ms = u64::try_from(existing.remaining_at(now).as_millis()).unwrap_or(u64::MAX);
    PresenceLeaseError::Conflict {
        current_holder_id: existing.holder_id.clone(),
        current_owner: existing.owner_kind,
        expires_in_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acquire_clamps_ttl_and_expires_deterministically() {
        let reg = BrowserPresenceLeaseRegistry::default();
        let t0 = Instant::now();

        let lease = reg
            .acquire_at(
                "thr_1",
                "tab_1",
                "viewer_a",
                LeaseOwnerKind::HumanLocal,
                Some(Duration::from_secs(999)),
                t0,
            )
            .expect("acquire");
        assert_eq!(lease.lease_id, 1);
        assert_eq!(lease.expires_at, t0 + MAX_PRESENCE_LEASE_TTL);
        assert!(lease.is_live_at(t0 + Duration::from_secs(119)));
        assert!(!lease.is_live_at(t0 + MAX_PRESENCE_LEASE_TTL));

        // Still live one millisecond before expiry.
        let before_expiry = t0 + MAX_PRESENCE_LEASE_TTL - Duration::from_millis(1);
        assert!(
            reg.active_lease_at("thr_1", "tab_1", before_expiry)
                .is_some()
        );
        assert_eq!(reg.live_count_at(before_expiry), 1);

        // Exactly at expiry, the lease is expired and another holder can take over.
        let at_expiry = t0 + MAX_PRESENCE_LEASE_TTL;
        assert!(reg.active_lease_at("thr_1", "tab_1", at_expiry).is_none());
        let next = reg
            .acquire_at(
                "thr_1",
                "tab_1",
                "agent_1",
                LeaseOwnerKind::Agent,
                Some(Duration::from_millis(10)),
                at_expiry,
            )
            .expect("acquire after expiry");
        assert_eq!(next.lease_id, 2);
        assert_eq!(next.expires_at, at_expiry + MIN_PRESENCE_LEASE_TTL);
    }

    #[test]
    fn concurrent_claim_is_refused_until_explicit_release_or_expiry() {
        let reg = BrowserPresenceLeaseRegistry::default();
        let t0 = Instant::now();

        let human = reg
            .acquire_at(
                "thr_1",
                "tab_1",
                "conn_42",
                LeaseOwnerKind::HumanRemote,
                Some(Duration::from_secs(20)),
                t0,
            )
            .expect("human acquire");

        let err = reg
            .acquire_at(
                "thr_1",
                "tab_1",
                "thr_1",
                LeaseOwnerKind::Agent,
                None,
                t0 + Duration::from_secs(5),
            )
            .expect_err("agent must be refused while human lease is live");
        assert_eq!(err.wire_code(), "user_in_control");
        assert!(matches!(
            err,
            PresenceLeaseError::Conflict {
                current_owner: LeaseOwnerKind::HumanRemote,
                expires_in_ms: 15_000,
                ..
            }
        ));

        // Passive interactive check also fails closed for conflicting caller.
        let check_err = reg
            .check_interactive_at(
                "thr_1",
                "tab_1",
                "thr_1",
                LeaseOwnerKind::Agent,
                t0 + Duration::from_secs(5),
            )
            .expect_err("interactive check must fail");
        assert_eq!(check_err.wire_code(), "user_in_control");

        // Non-holder cannot release the live lease.
        assert_eq!(
            reg.release_at(
                "thr_1",
                "tab_1",
                human.lease_id,
                "thr_1",
                t0 + Duration::from_secs(6)
            ),
            Err(PresenceLeaseError::NotHolder)
        );

        // Explicit release by holder succeeds and frees interactive control immediately.
        assert_eq!(
            reg.release_at(
                "thr_1",
                "tab_1",
                human.lease_id,
                "conn_42",
                t0 + Duration::from_secs(6),
            ),
            Ok(true)
        );
        assert_eq!(
            reg.release_at(
                "thr_1",
                "tab_1",
                human.lease_id,
                "conn_42",
                t0 + Duration::from_secs(6),
            ),
            Ok(false)
        );
        assert!(
            reg.check_interactive_at(
                "thr_1",
                "tab_1",
                "thr_1",
                LeaseOwnerKind::Agent,
                t0 + Duration::from_secs(6),
            )
            .is_ok()
        );
    }

    #[test]
    fn renew_extends_deadline_and_rejects_wrong_holder_or_expired() {
        let reg = BrowserPresenceLeaseRegistry::default();
        let t0 = Instant::now();

        let lease = reg
            .acquire_at(
                "thr_2",
                "tab_9",
                "agent_a",
                LeaseOwnerKind::Agent,
                Some(Duration::from_secs(10)),
                t0,
            )
            .expect("acquire");

        // Another agent gets presence_lease_conflict.
        let conflict = reg
            .check_interactive_at(
                "thr_2",
                "tab_9",
                "agent_b",
                LeaseOwnerKind::Agent,
                t0 + Duration::from_secs(2),
            )
            .expect_err("agent_b conflicts with agent_a");
        assert_eq!(conflict.wire_code(), PRESENCE_LEASE_CONFLICT_CODE);

        // Wrong holder or wrong lease_id cannot renew.
        assert_eq!(
            reg.renew_at(
                "thr_2",
                "tab_9",
                lease.lease_id,
                "agent_b",
                None,
                t0 + Duration::from_secs(5)
            ),
            Err(PresenceLeaseError::NotHolder)
        );
        assert_eq!(
            reg.renew_at(
                "thr_2",
                "tab_9",
                lease.lease_id + 1,
                "agent_a",
                None,
                t0 + Duration::from_secs(5)
            ),
            Err(PresenceLeaseError::NotHolder)
        );

        // Valid renew extends TTL from now preserving lease_id.
        let renewed = reg
            .renew_at(
                "thr_2",
                "tab_9",
                lease.lease_id,
                "agent_a",
                Some(Duration::from_secs(15)),
                t0 + Duration::from_secs(8),
            )
            .expect("renew");
        assert_eq!(renewed.lease_id, lease.lease_id);
        assert_eq!(renewed.expires_at, t0 + Duration::from_secs(23));

        // Renew after expiry fails with NotFound.
        assert_eq!(
            reg.renew_at(
                "thr_2",
                "tab_9",
                lease.lease_id,
                "agent_a",
                None,
                t0 + Duration::from_secs(23),
            ),
            Err(PresenceLeaseError::NotFound)
        );
    }

    #[test]
    fn capacity_bounds_prune_expired_and_allow_idempotent_same_holder_renew() {
        let reg = BrowserPresenceLeaseRegistry::new(PresenceLeaseConfig {
            default_ttl: Duration::from_secs(10),
            min_ttl: Duration::from_secs(1),
            max_ttl: Duration::from_secs(60),
            max_entries: 2,
        });
        let t0 = Instant::now();

        let l1 = reg
            .acquire_at(
                "thr",
                "t1",
                "h1",
                LeaseOwnerKind::Agent,
                Some(Duration::from_secs(5)),
                t0,
            )
            .expect("t1");
        let _l2 = reg
            .acquire_at(
                "thr",
                "t2",
                "h2",
                LeaseOwnerKind::Agent,
                Some(Duration::from_secs(20)),
                t0,
            )
            .expect("t2");

        // Idempotent renewal of an existing holder still works at max capacity.
        let l1_again = reg
            .acquire_at(
                "thr",
                "t1",
                "h1",
                LeaseOwnerKind::Agent,
                Some(Duration::from_secs(5)),
                t0 + Duration::from_secs(2),
            )
            .expect("same holder renew at capacity");
        assert_eq!(l1_again.lease_id, l1.lease_id);

        // A third live tab is refused while both leases are unexpired.
        assert_eq!(
            reg.acquire_at(
                "thr",
                "t3",
                "h3",
                LeaseOwnerKind::Agent,
                None,
                t0 + Duration::from_secs(3)
            ),
            Err(PresenceLeaseError::CapacityExceeded { max_entries: 2 })
        );

        // Once t1 expires at t0 + 7s, acquiring t3 prunes t1 and succeeds.
        let l3 = reg
            .acquire_at(
                "thr",
                "t3",
                "h3",
                LeaseOwnerKind::Agent,
                None,
                t0 + Duration::from_secs(7),
            )
            .expect("t3 succeeds after t1 expired");
        assert_eq!(l3.tab_id, "t3");
        assert_eq!(reg.live_count_at(t0 + Duration::from_secs(7)), 2);
    }
}
