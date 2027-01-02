//! Single-flight auth-session-epoch-fenced token fetch coalescing and shared per-issuer HTTP 429
//! backoff for MCP OAuth and managed connectors.
//!
//! Invariants:
//! - Concurrent callers for the same `(server_or_connector, account, scope)` share ONE detached
//!   in-flight fetch task so dropping a caller never aborts a rotating refresh token exchange and
//!   transient failures (429/5xx) do not trigger a thundering herd.
//! - Every flight is fenced by `(account_epoch, target_epoch)`. Signing out or switching accounts
//!   bumps the epoch immediately and evicts active entries so late stale results are discarded and
//!   subsequent callers start a fresh flight under the new epoch.
//! - Per-issuer 429 backoff respects `Retry-After` (delta-seconds or HTTP-date, clamped to
//!   `1s..=300s`) with exponential fallback (`2s..=60s`), bounded to 256 issuers, using
//!   `tokio::time::Instant` for deterministic virtual-clock testing.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

/// Canonical `(server_or_connector, account)` isolation key for token flights and auth epochs.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TokenFlightKey {
    pub target: String,
    pub account: String,
}

impl TokenFlightKey {
    pub fn new(target: impl Into<String>, account: Option<&str>) -> Self {
        let acct = account
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        Self {
            target: target.into(),
            account: acct.to_owned(),
        }
    }
}

/// Snapshot of the `(account_epoch, target_epoch)` fence captured before starting or joining a
/// token fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthSessionEpoch {
    pub account_epoch: u64,
    pub target_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FlightMapKey {
    target: String,
    account: String,
    scope: String,
}

struct InFlightEntry<T, E> {
    flight_id: u64,
    epochs: AuthSessionEpoch,
    tx: watch::Sender<Option<Result<T, E>>>,
}

struct CoalescerInner<T, E> {
    account_epochs: HashMap<TokenFlightKey, u64>,
    target_epochs: HashMap<String, u64>,
    in_flight: HashMap<FlightMapKey, InFlightEntry<T, E>>,
}

impl<T, E> Default for CoalescerInner<T, E> {
    fn default() -> Self {
        Self {
            account_epochs: HashMap::new(),
            target_epochs: HashMap::new(),
            in_flight: HashMap::new(),
        }
    }
}

/// Single-flight coalescer per `(server_or_connector, account, scope)` fenced by auth-session
/// epochs.
///
/// The internal `std::sync::Mutex` is a leaf lock and is NEVER held across `.await`.
pub struct TokenFlightCoalescer<T, E> {
    next_flight_id: AtomicU64,
    inner: Arc<Mutex<CoalescerInner<T, E>>>,
}

impl<T, E> Default for TokenFlightCoalescer<T, E> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, E> TokenFlightCoalescer<T, E> {
    pub fn new() -> Self {
        Self {
            next_flight_id: AtomicU64::new(1),
            inner: Arc::new(Mutex::new(CoalescerInner::default())),
        }
    }

    /// Reads the current `(account_epoch, target_epoch)` for `key`.
    pub fn epoch_of(&self, key: &TokenFlightKey) -> AuthSessionEpoch {
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        Self::epoch_of_locked(&inner, key)
    }

    fn epoch_of_locked(inner: &CoalescerInner<T, E>, key: &TokenFlightKey) -> AuthSessionEpoch {
        AuthSessionEpoch {
            account_epoch: inner.account_epochs.get(key).copied().unwrap_or(0),
            target_epoch: inner.target_epochs.get(&key.target).copied().unwrap_or(0),
        }
    }

    /// Returns `true` when `captured` still matches the live auth-session epoch for `key`.
    pub fn is_epoch_current(&self, key: &TokenFlightKey, captured: AuthSessionEpoch) -> bool {
        self.epoch_of(key) == captured
    }

    /// Bumps the account-level auth-session epoch (e.g. account sign-out, new sign-in, or account
    /// switch) and evicts any in-flight fetch for that `(target, account)` so newer callers do not
    /// join a stale-epoch flight.
    pub fn bump_account_epoch(&self, key: &TokenFlightKey) -> u64 {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let epoch = inner.account_epochs.entry(key.clone()).or_default();
        *epoch = epoch.wrapping_add(1);
        let next = *epoch;
        inner
            .in_flight
            .retain(|k, _| !(k.target == key.target && k.account == key.account));
        next
    }

    /// Bumps the target-wide auth-session epoch (e.g. server/connector sign-out or uninstall) and
    /// evicts every active in-flight fetch for `target` across all accounts.
    pub fn bump_target_epoch(&self, target: &str) -> u64 {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let epoch = inner.target_epochs.entry(target.to_owned()).or_default();
        *epoch = epoch.wrapping_add(1);
        let next = *epoch;
        inner.in_flight.retain(|k, _| k.target != target);
        next
    }

    /// Number of currently active in-flight flights (diagnostic / tests).
    pub fn active_flights(&self) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight
            .len()
    }
}

struct FlightCleanupGuard<T, E> {
    inner: Arc<Mutex<CoalescerInner<T, E>>>,
    map_key: FlightMapKey,
    flight_id: u64,
    tx: watch::Sender<Option<Result<T, E>>>,
    fallback_err: Option<E>,
}

impl<T, E> FlightCleanupGuard<T, E> {
    fn complete(mut self, result: Result<T, E>) {
        self.fallback_err = None;
        let _ = self.tx.send(Some(result));
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner
            .in_flight
            .get(&self.map_key)
            .is_some_and(|e| e.flight_id == self.flight_id)
        {
            inner.in_flight.remove(&self.map_key);
        }
    }
}

impl<T, E> Drop for FlightCleanupGuard<T, E> {
    fn drop(&mut self) {
        if let Some(err) = self.fallback_err.take() {
            let _ = self.tx.send(Some(Err(err)));
        }
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner
            .in_flight
            .get(&self.map_key)
            .is_some_and(|e| e.flight_id == self.flight_id)
        {
            inner.in_flight.remove(&self.map_key);
        }
    }
}

impl<T, E> TokenFlightCoalescer<T, E>
where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    /// Coalesces concurrent calls for `(key, scope)` under the same auth-session epoch into a
    /// single detached in-flight task.
    ///
    /// - If another caller is already running a flight for `(key, scope)` with the same epoch,
    ///   this caller awaits its `watch` result without invoking `leader`.
    /// - If the epoch changed while awaiting (sign-out or account switch), the stale result is
    ///   discarded and `stale_err()` is returned.
    /// - Dropping a caller future never cancels the spawned leader task.
    pub async fn coalesce<F, Fut>(
        &self,
        key: TokenFlightKey,
        scope: impl Into<String>,
        stale_err: impl Fn() -> E,
        panic_err: E,
        leader: F,
    ) -> Result<T, E>
    where
        F: FnOnce(AuthSessionEpoch) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, E>> + Send + 'static,
    {
        let map_key = FlightMapKey {
            target: key.target.clone(),
            account: key.account.clone(),
            scope: scope.into(),
        };

        let (captured, mut rx, spawn_leader) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let captured = Self::epoch_of_locked(&inner, &key);
            if let Some(existing) = inner.in_flight.get(&map_key)
                && existing.epochs == captured
            {
                (captured, existing.tx.subscribe(), None)
            } else {
                let flight_id = self.next_flight_id.fetch_add(1, Ordering::Relaxed);
                let (tx, rx) = watch::channel(None);
                inner.in_flight.insert(
                    map_key.clone(),
                    InFlightEntry {
                        flight_id,
                        epochs: captured,
                        tx: tx.clone(),
                    },
                );
                let guard = FlightCleanupGuard {
                    inner: Arc::clone(&self.inner),
                    map_key,
                    flight_id,
                    tx,
                    fallback_err: Some(panic_err.clone()),
                };
                (captured, rx, Some(guard))
            }
        };

        if let Some(guard) = spawn_leader {
            tokio::spawn(async move {
                let outcome = leader(captured).await;
                guard.complete(outcome);
            });
        }

        let waited = rx.wait_for(Option::is_some).await;
        if !self.is_epoch_current(&key, captured) {
            return Err(stale_err());
        }
        match waited {
            Ok(guard) => guard.clone().unwrap_or_else(|| Err(panic_err)),
            Err(_) => Err(panic_err),
        }
    }

    /// Like [`Self::coalesce`], running the leader future inline on the caller's task when no
    /// detached `Arc` handle is available while still coalescing sibling callers onto the same
    /// `watch` channel and fencing by auth-session epoch.
    pub async fn coalesce_inline<F, Fut>(
        &self,
        key: TokenFlightKey,
        scope: impl Into<String>,
        stale_err: impl Fn() -> E,
        panic_err: E,
        leader: F,
    ) -> Result<T, E>
    where
        F: FnOnce(AuthSessionEpoch) -> Fut,
        Fut: Future<Output = Result<T, E>>,
    {
        let map_key = FlightMapKey {
            target: key.target.clone(),
            account: key.account.clone(),
            scope: scope.into(),
        };

        let (captured, mut rx, run_leader) = {
            let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let captured = Self::epoch_of_locked(&inner, &key);
            if let Some(existing) = inner.in_flight.get(&map_key)
                && existing.epochs == captured
            {
                (captured, existing.tx.subscribe(), None)
            } else {
                let flight_id = self.next_flight_id.fetch_add(1, Ordering::Relaxed);
                let (tx, rx) = watch::channel(None);
                inner.in_flight.insert(
                    map_key.clone(),
                    InFlightEntry {
                        flight_id,
                        epochs: captured,
                        tx: tx.clone(),
                    },
                );
                let guard = FlightCleanupGuard {
                    inner: Arc::clone(&self.inner),
                    map_key,
                    flight_id,
                    tx,
                    fallback_err: Some(panic_err.clone()),
                };
                (captured, rx, Some(guard))
            }
        };

        if let Some(guard) = run_leader {
            let outcome = leader(captured).await;
            guard.complete(outcome.clone());
            if !self.is_epoch_current(&key, captured) {
                return Err(stale_err());
            }
            return outcome;
        }

        let waited = rx.wait_for(Option::is_some).await;
        if !self.is_epoch_current(&key, captured) {
            return Err(stale_err());
        }
        match waited {
            Ok(guard) => guard.clone().unwrap_or_else(|| Err(panic_err)),
            Err(_) => Err(panic_err),
        }
    }
}

/// Default bounded capacity of tracked issuers in [`IssuerBackoffTable`].
pub const MAX_ISSUER_BACKOFF_ENTRIES: usize = 256;
/// Minimum clamped backoff on HTTP 429 (`Retry-After` or fallback).
pub const MIN_429_BACKOFF: Duration = Duration::from_secs(1);
/// Initial fallback backoff when an HTTP 429 omits `Retry-After`.
pub const DEFAULT_429_BACKOFF: Duration = Duration::from_secs(2);
/// Upper cap for exponential fallback backoff when `Retry-After` is absent.
pub const MAX_FALLBACK_429_BACKOFF: Duration = Duration::from_secs(60);
/// Maximum clamped `Retry-After` duration accepted from an authorization server.
pub const MAX_RETRY_AFTER_BACKOFF: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy)]
struct IssuerBackoffEntry {
    retry_after: Instant,
    recorded_at: Instant,
    consecutive_429s: u32,
}

/// Shared bounded per-issuer HTTP 429 backoff table.
///
/// Keyed by canonical issuer string so all servers and accounts backed by the same authorization
/// server pause together when rate-limited. Uses `tokio::time::Instant` so virtual time in tests
/// advances cleanly without wall-clock sleeps.
#[derive(Debug)]
pub struct IssuerBackoffTable {
    max_entries: usize,
    entries: Mutex<HashMap<String, IssuerBackoffEntry>>,
}

impl Default for IssuerBackoffTable {
    fn default() -> Self {
        Self::new(MAX_ISSUER_BACKOFF_ENTRIES)
    }
}

impl IssuerBackoffTable {
    pub fn new(max_entries: usize) -> Self {
        Self {
            max_entries: max_entries.max(1),
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn key(issuer: &str) -> &str {
        issuer.trim()
    }

    /// Parses an HTTP `Retry-After` header against the current UTC clock.
    pub fn parse_retry_after_now(raw: &str) -> Option<Duration> {
        Self::parse_retry_after(raw, chrono::Utc::now())
    }

    /// Parses an HTTP `Retry-After` header (RFC 9110 delay-seconds or IMF-fixdate) into a clamped
    /// [`Duration`] (`1s..=300s`).
    pub fn parse_retry_after(
        raw: &str,
        now_utc: chrono::DateTime<chrono::Utc>,
    ) -> Option<Duration> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Ok(secs) = trimmed.parse::<u64>() {
            return Some(Duration::from_secs(secs).clamp(MIN_429_BACKOFF, MAX_RETRY_AFTER_BACKOFF));
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(trimmed) {
            let delta = dt
                .with_timezone(&chrono::Utc)
                .signed_duration_since(now_utc);
            let secs = delta.num_seconds().max(0) as u64;
            return Some(Duration::from_secs(secs).clamp(MIN_429_BACKOFF, MAX_RETRY_AFTER_BACKOFF));
        }
        None
    }

    /// Returns the remaining backoff duration if `issuer` is currently rate-limited.
    pub fn remaining(&self, issuer: &str) -> Option<Duration> {
        self.remaining_at(issuer, Instant::now())
    }

    /// Deterministic version of [`Self::remaining`] using caller-supplied `now`.
    pub fn remaining_at(&self, issuer: &str, now: Instant) -> Option<Duration> {
        let key = Self::key(issuer);
        if key.is_empty() {
            return None;
        }
        let entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let entry = *entries.get(key)?;
        if now < entry.retry_after {
            Some(entry.retry_after.saturating_duration_since(now))
        } else {
            None
        }
    }

    /// Records an HTTP 429 from `issuer`, merging with any existing backoff window so callers
    /// sharing the same issuer never shorten an active server-requested cooldown.
    pub fn record_429(&self, issuer: &str, retry_after: Option<Duration>) -> Duration {
        self.record_429_at(issuer, retry_after, Instant::now())
    }

    /// Deterministic version of [`Self::record_429`] using caller-supplied `now`.
    pub fn record_429_at(
        &self,
        issuer: &str,
        retry_after: Option<Duration>,
        now: Instant,
    ) -> Duration {
        let key = Self::key(issuer);
        if key.is_empty() {
            return Duration::ZERO;
        }
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        // Retain consecutive 429 history for a quiet decay window past expiry so repeated 429s
        // after cooldown escalate exponentially instead of resetting to 2 s.
        entries.retain(|_, entry| now < entry.retry_after + MAX_FALLBACK_429_BACKOFF);
        let prev = entries.get(key).copied();
        let next_count = prev
            .map(|e| e.consecutive_429s.saturating_add(1))
            .unwrap_or(1);
        let wait = match retry_after {
            Some(d) => d.clamp(MIN_429_BACKOFF, MAX_RETRY_AFTER_BACKOFF),
            None => {
                let shift = next_count.saturating_sub(1).min(5);
                DEFAULT_429_BACKOFF
                    .saturating_mul(1u32 << shift)
                    .min(MAX_FALLBACK_429_BACKOFF)
            }
        };
        let deadline = now + wait;
        let effective_deadline = prev.map_or(deadline, |e| e.retry_after.max(deadline));
        if !entries.contains_key(key)
            && entries.len() >= self.max_entries
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, entry)| entry.recorded_at)
                .map(|(k, _)| k.clone())
        {
            entries.remove(&oldest);
        }
        entries.insert(
            key.to_owned(),
            IssuerBackoffEntry {
                retry_after: effective_deadline,
                recorded_at: now,
                consecutive_429s: next_count,
            },
        );
        effective_deadline.saturating_duration_since(now)
    }

    /// Clears any active backoff for `issuer` (e.g. after a successful token response or explicit
    /// reconnect).
    pub fn clear(&self, issuer: &str) -> bool {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.remove(Self::key(issuer)).is_some()
    }

    /// Clears `issuer` backoff only when it was recorded strictly before `started_at`, so a late
    /// success from an earlier request never wipes a sibling's newer 429 cooldown.
    pub fn clear_if_recorded_before(&self, issuer: &str, started_at: Instant) -> bool {
        let key = Self::key(issuer);
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if entries
            .get(key)
            .is_some_and(|entry| entry.recorded_at < started_at)
        {
            entries.remove(key);
            return true;
        }
        false
    }

    /// Clears all tracked issuer backoffs.
    pub fn clear_all(&self) {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    /// Number of active entries currently stored.
    pub fn len(&self) -> usize {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Whether no issuers are currently backed off.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[tokio::test]
    async fn single_flight_coalesces_concurrent_callers_and_fences_epoch_bumps() {
        let coalescer: Arc<TokenFlightCoalescer<String, &'static str>> =
            Arc::new(TokenFlightCoalescer::new());
        let key = TokenFlightKey::new("linear", Some("work"));
        let hits = Arc::new(AtomicUsize::new(0));
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());

        let mut tasks = Vec::new();
        for _ in 0..6 {
            let c = Arc::clone(&coalescer);
            let k = key.clone();
            let h = Arc::clone(&hits);
            let e = Arc::clone(&entered);
            let r = Arc::clone(&release);
            tasks.push(tokio::spawn(async move {
                c.coalesce(
                    k,
                    "https://mcp.linear.app",
                    || "stale",
                    "panic",
                    move |_| async move {
                        h.fetch_add(1, Ordering::SeqCst);
                        e.notify_one();
                        r.notified().await;
                        Ok("tok-1".to_owned())
                    },
                )
                .await
            }));
        }

        entered.notified().await;
        // Let sibling tasks enqueue onto the single flight, then release the single leader.
        tokio::task::yield_now().await;
        release.notify_waiters();

        let mut results = Vec::new();
        for t in tasks {
            results.push(t.await.unwrap());
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert!(results.iter().all(|r| r.as_deref() == Ok("tok-1")));
        assert_eq!(coalescer.active_flights(), 0);

        // Epoch fencing: bump epoch while a flight is in progress -> stale result is discarded
        // and a new caller starts a fresh flight under the new epoch.
        let entered2 = Arc::new(tokio::sync::Notify::new());
        let release2 = Arc::new(tokio::sync::Notify::new());
        let c1 = Arc::clone(&coalescer);
        let k1 = key.clone();
        let e2 = Arc::clone(&entered2);
        let r2 = Arc::clone(&release2);
        let stale_task = tokio::spawn(async move {
            c1.coalesce(
                k1,
                "https://mcp.linear.app",
                || "stale",
                "panic",
                move |_| async move {
                    e2.notify_one();
                    r2.notified().await;
                    Ok("tok-stale".to_owned())
                },
            )
            .await
        });

        entered2.notified().await;
        coalescer.bump_account_epoch(&key);

        // New-epoch caller does not join the stale flight.
        let fresh = coalescer
            .coalesce(
                key.clone(),
                "https://mcp.linear.app",
                || "stale",
                "panic",
                |_| async { Ok("tok-fresh".to_owned()) },
            )
            .await;
        assert_eq!(fresh.as_deref(), Ok("tok-fresh"));

        release2.notify_waiters();
        assert_eq!(stale_task.await.unwrap(), Err("stale"));
    }

    #[tokio::test]
    async fn per_issuer_429_backoff_respects_retry_after_and_caps_cleanly() {
        let table = IssuerBackoffTable::new(2);
        let now_utc = chrono::DateTime::parse_from_rfc3339("2027-01-02T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(
            IssuerBackoffTable::parse_retry_after("12", now_utc),
            Some(Duration::from_secs(12))
        );
        assert_eq!(
            IssuerBackoffTable::parse_retry_after("9999", now_utc),
            Some(MAX_RETRY_AFTER_BACKOFF)
        );
        assert_eq!(
            IssuerBackoffTable::parse_retry_after("Sat, 02 Jan 2027 00:00:25 GMT", now_utc),
            Some(Duration::from_secs(25))
        );

        let t0 = Instant::now();
        let wait1 = table.record_429_at("https://auth.example.com", None, t0);
        assert_eq!(wait1, DEFAULT_429_BACKOFF);
        assert!(
            table
                .remaining_at("https://auth.example.com", t0 + Duration::from_secs(1))
                .is_some()
        );
        // Second 429 without Retry-After doubles backoff to 4s.
        let wait2 = table.record_429_at(
            "https://auth.example.com",
            None,
            t0 + Duration::from_secs(1),
        );
        assert_eq!(wait2, Duration::from_secs(4));
        assert!(
            table
                .remaining_at("https://auth.example.com", t0 + Duration::from_secs(6))
                .is_none()
        );
    }
}
