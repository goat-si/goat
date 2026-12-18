//! Post-auth quotas: token buckets per account key for payload bytes, frames and session admissions, with the
//! entitlement's sustained byte rate (its claim or its tier's default) when that is lower than the relay's. A room
//! holds its account's buckets; an idle entry no room holds, and that never refused anything, is dropped at once,
//! others when a full map is pruned.
//!
//! Ports: `pen/internal/relayserver/quota.go` (all but the `Quota` settings and `effectiveBurst`, which P3-0 put in
//! `accounting/mod.rs`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use super::meter::{RoomBilling, node_billing_key};
use super::{MAX_ACCOUNTS, PRUNE_EVERY, Quota};
use crate::clock::Clock;
use crate::policy::entitlement::{Entitlement, effective_rate};
use crate::policy::gotime::{GoTime, duration_nanos, duration_seconds};

/// Read-only rejection counters of one account (`QuotaStats`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuotaStats {
    pub byte_rejects: u64,
    pub frame_rejects: u64,
    pub session_rejects: u64,
}

impl QuotaStats {
    /// `Total`.
    pub fn total(&self) -> u64 {
        self.byte_rejects + self.frame_rejects + self.session_rejects
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct TokenBucket {
    tokens: f64,
    refilled: GoTime,
}

impl TokenBucket {
    fn refill(&mut self, now: GoTime, rate: f64, burst: f64) {
        if self.refilled.is_zero() {
            (self.tokens, self.refilled) = (burst, now);
            return;
        }
        let d = now.nanos_since(self.refilled);
        if d > 0 {
            self.tokens = burst.min(self.tokens + duration_seconds(d) * rate);
            self.refilled = now;
        }
    }

    fn full(&mut self, now: GoTime, rate: f64, burst: f64) -> bool {
        if rate <= 0.0 {
            return true;
        }
        self.refill(now, rate, burst);
        self.tokens >= burst
    }
}

/// `effectiveBurst(rate, burst, 1)`.
fn burst_of(rate: f64, burst: f64) -> f64 {
    if burst > 0.0 { burst } else { rate.max(1.0) }
}

#[derive(Debug, Default)]
struct QuotaState {
    bytes: TokenBucket,
    frames: TokenBucket,
    sessions: TokenBucket,
    stats: QuotaStats,
    bytes_per_sec: f64,
    burst_bytes: f64,
}

impl QuotaState {
    fn effective(&self, base: Quota) -> Quota {
        let mut q = base;
        if self.bytes_per_sec > 0.0
            && (q.bytes_per_sec <= 0.0 || self.bytes_per_sec < q.bytes_per_sec)
        {
            q.bytes_per_sec = self.bytes_per_sec;
            q.burst_bytes = self.burst_bytes;
        }
        q
    }

    fn idle(&mut self, now: GoTime, base: Quota) -> bool {
        let q = self.effective(base);
        self.bytes.full(
            now,
            q.bytes_per_sec,
            burst_of(q.bytes_per_sec, q.burst_bytes),
        ) && self.frames.full(
            now,
            q.frames_per_sec,
            burst_of(q.frames_per_sec, q.burst_frames),
        ) && self.sessions.full(
            now,
            q.sessions_per_sec,
            burst_of(q.sessions_per_sec, q.burst_sessions),
        )
    }
}

/// One account key's buckets (`quotaAccount`).
#[derive(Debug)]
pub struct QuotaAccount {
    key: String,
    state: Mutex<QuotaState>,
}

impl QuotaAccount {
    fn lock(&self) -> MutexGuard<'_, QuotaState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The account key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// `applyEntitlement`: the entitlement's rate (burst twice it) shapes the byte bucket; none clears it.
    pub fn apply_entitlement(&self, ent: Option<&Entitlement>, now: GoTime, base: Quota) {
        let mut a = self.lock();
        let rate = effective_rate(ent);
        if rate <= 0.0 {
            (a.bytes_per_sec, a.burst_bytes) = (0.0, 0.0);
            return;
        }
        a.bytes_per_sec = rate;
        a.burst_bytes = (2.0 * rate).max(1.0);
        if !a.bytes.refilled.is_zero() {
            let q = a.effective(base);
            let burst = burst_of(q.bytes_per_sec, q.burst_bytes);
            a.bytes.refill(now, q.bytes_per_sec, burst);
            if a.bytes.tokens > burst {
                a.bytes.tokens = burst;
            }
        }
    }

    /// `idle`.
    pub fn idle(&self, now: GoTime, base: Quota) -> bool {
        self.lock().idle(now, base)
    }

    /// `allowSession`.
    pub fn allow_session(&self, now: GoTime, base: Quota) -> bool {
        let mut a = self.lock();
        let q = a.effective(base);
        if q.sessions_per_sec <= 0.0 {
            return true;
        }
        let burst = burst_of(q.sessions_per_sec, q.burst_sessions);
        a.sessions.refill(now, q.sessions_per_sec, burst);
        if a.sessions.tokens < 1.0 {
            a.stats.session_rejects += 1;
            return false;
        }
        a.sessions.tokens -= 1.0;
        true
    }

    /// `allowFrame`: one frame and its payload bytes, taken only when both fit.
    pub fn allow_frame(&self, now: GoTime, payload: usize, base: Quota) -> bool {
        let mut a = self.lock();
        let q = a.effective(base);
        let check_frames = q.frames_per_sec > 0.0;
        let check_bytes = q.bytes_per_sec > 0.0 && payload > 0;
        if !check_frames && !check_bytes {
            return true;
        }
        if check_frames {
            let burst = burst_of(q.frames_per_sec, q.burst_frames);
            a.frames.refill(now, q.frames_per_sec, burst);
            if a.frames.tokens < 1.0 {
                a.stats.frame_rejects += 1;
                return false;
            }
        }
        if check_bytes {
            let burst = burst_of(q.bytes_per_sec, q.burst_bytes);
            a.bytes.refill(now, q.bytes_per_sec, burst);
            if a.bytes.tokens < payload as f64 {
                a.stats.byte_rejects += 1;
                return false;
            }
        }
        if check_frames {
            a.frames.tokens -= 1.0;
        }
        if check_bytes {
            a.bytes.tokens -= payload as f64;
        }
        true
    }

    /// The rejection counters.
    pub fn stats(&self) -> QuotaStats {
        self.lock().stats
    }
}

/// Maps a node id to its quota account key (Go's `Quota.AccountOf`); an empty answer means the room's own.
pub type AccountOf = Arc<dyn Fn(&str) -> String + Send + Sync>;

struct Held {
    acct: Arc<QuotaAccount>,
    refs: usize,
}

#[derive(Default)]
struct BookInner {
    buckets: HashMap<String, Held>,
    pruned: GoTime,
}

/// The relay's quota buckets (`Server.quotaBuckets` under `quotaMu`).
pub struct QuotaBook {
    quota: Quota,
    account_of: Option<AccountOf>,
    clock: Arc<dyn Clock>,
    max_accounts: usize,
    inner: Mutex<BookInner>,
}

impl QuotaBook {
    /// The buckets for `quota`; `max_accounts` zero means [`MAX_ACCOUNTS`].
    pub fn new(
        quota: Quota,
        account_of: Option<AccountOf>,
        clock: Arc<dyn Clock>,
        max_accounts: usize,
    ) -> Self {
        QuotaBook {
            quota,
            account_of,
            clock,
            max_accounts: crate::contract::or_default(max_accounts, MAX_ACCOUNTS),
            inner: Mutex::new(BookInner::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, BookInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn now(&self) -> GoTime {
        GoTime::from_system(self.clock.now())
    }

    /// `quotaEnabled`.
    pub fn enabled(&self) -> bool {
        self.quota.enabled()
    }

    fn mapped(&self, node_id: &str) -> Option<String> {
        self.account_of
            .as_ref()
            .map(|f| f(node_id))
            .filter(|k| !k.is_empty())
    }

    /// `quotaAccountKey`.
    pub fn account_key(&self, node_id: &str) -> String {
        self.mapped(node_id)
            .unwrap_or_else(|| node_billing_key(node_id))
    }

    /// `quotaKeyForRoomLocked`: the mapping, else the room's billing account, else the node's key.
    pub fn room_key(&self, rm: &RoomBilling) -> String {
        if let Some(k) = self.mapped(&rm.node_id) {
            return k;
        }
        if rm.account_id.is_empty() {
            node_billing_key(&rm.node_id)
        } else {
            rm.account_id.clone()
        }
    }

    /// `acquireQuotaKeyLocked`: the key's buckets, held once more. As in Go, a full map is pruned of idle entries no room
    /// holds at most every [`PRUNE_EVERY`], and a new key is added even when the map stays full. Entries outlive their rooms
    /// only while they are refilling or have refused something; [`QuotaBook::prune`] and the next full-map prune drop
    /// the idle ones.
    pub fn acquire(&self, key: &str) -> Arc<QuotaAccount> {
        let now = self.now();
        let mut b = self.lock();
        if let Some(h) = b.buckets.get_mut(key) {
            h.refs += 1;
            return Arc::clone(&h.acct);
        }
        if b.buckets.len() >= self.max_accounts
            && (b.pruned.is_zero() || now.nanos_since(b.pruned) >= duration_nanos(PRUNE_EVERY))
        {
            b.pruned = now;
            let base = self.quota;
            b.buckets
                .retain(|_, h| !(h.refs == 0 && h.acct.idle(now, base)));
        }
        let acct = Arc::new(QuotaAccount {
            key: key.to_owned(),
            state: Mutex::new(QuotaState::default()),
        });
        b.buckets.insert(
            key.to_owned(),
            Held {
                acct: Arc::clone(&acct),
                refs: 1,
            },
        );
        acct
    }

    /// `releaseQuotaLocked`: let go once; an idle entry nobody holds that never refused is dropped.
    pub fn release(&self, acct: &Arc<QuotaAccount>) {
        let now = self.now();
        let mut b = self.lock();
        let Some(h) = b
            .buckets
            .get_mut(&acct.key)
            .filter(|h| Arc::ptr_eq(&h.acct, acct))
        else {
            return;
        };
        h.refs = h.refs.saturating_sub(1);
        if h.refs > 0 {
            return;
        }
        if acct.stats().total() == 0 && acct.idle(now, self.quota) {
            b.buckets.remove(&acct.key);
        }
    }

    /// `bindRoomQuotaLocked`: after the room's account changed, hold its key's buckets and shape them by `ent`.
    pub fn bind_room(&self, rm: &mut RoomBilling, ent: Option<&Entitlement>) {
        if !self.enabled() && effective_rate(ent) <= 0.0 {
            if let Some(q) = rm.quota.take() {
                self.release(&q);
            }
            return;
        }
        let key = self.room_key(rm);
        if let Some(q) = &rm.quota
            && q.key == key
        {
            q.apply_entitlement(ent, self.now(), self.quota);
            return;
        }
        if let Some(q) = rm.quota.take() {
            self.release(&q);
        }
        let q = self.acquire(&key);
        q.apply_entitlement(ent, self.now(), self.quota);
        rm.quota = Some(q);
    }

    /// `room.quotaAcct`: the room's buckets, attached on first use when quotas are on.
    pub fn room_account(&self, rm: &mut RoomBilling) -> Option<Arc<QuotaAccount>> {
        if let Some(q) = &rm.quota {
            return Some(Arc::clone(q));
        }
        if !self.enabled() {
            return None;
        }
        let q = self.acquire(&self.room_key(rm));
        rm.quota = Some(Arc::clone(&q));
        Some(q)
    }

    /// `allowQuotaSession`.
    pub fn allow_session(&self, rm: &mut RoomBilling) -> bool {
        self.room_account(rm)
            .is_none_or(|q| q.allow_session(self.now(), self.quota))
    }

    /// `allowQuotaFrame`.
    pub fn allow_frame(&self, rm: &mut RoomBilling, payload: usize) -> bool {
        self.room_account(rm)
            .is_none_or(|q| q.allow_frame(self.now(), payload, self.quota))
    }

    /// `PruneQuotas`.
    pub fn prune(&self) {
        let now = self.now();
        let base = self.quota;
        self.lock()
            .buckets
            .retain(|_, h| !(h.refs == 0 && h.acct.idle(now, base)));
    }

    /// `QuotaAccounts`.
    pub fn accounts(&self) -> usize {
        self.lock().buckets.len()
    }

    /// `QuotaStats`: by exact key, account id or node id.
    pub fn stats(&self, account: &str) -> QuotaStats {
        let b = self.lock();
        [
            account.to_owned(),
            super::meter::account_billing_key(account),
            node_billing_key(account),
        ]
        .iter()
        .find_map(|k| b.buckets.get(k).map(|h| h.acct.stats()))
        .unwrap_or_default()
    }

    /// `QuotaRejects`.
    pub fn rejects(&self, account: &str) -> u64 {
        self.stats(account).total()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    struct Fixed(SystemTime);
    impl Clock for Fixed {
        fn now(&self) -> SystemTime {
            self.0
        }
    }

    #[test]
    fn frames_and_bytes_are_taken_together_and_rejections_counted() {
        let q = Quota {
            bytes_per_sec: 10.0,
            burst_bytes: 10.0,
            frames_per_sec: 2.0,
            ..Quota::default()
        };
        let book = QuotaBook::new(
            q,
            None,
            Arc::new(Fixed(SystemTime::UNIX_EPOCH + Duration::from_secs(9))),
            0,
        );
        let mut rm = RoomBilling::new(1, "n1");
        assert!(book.allow_frame(&mut rm, 6));
        assert!(!book.allow_frame(&mut rm, 6), "4 bytes left");
        assert!(book.allow_frame(&mut rm, 0), "the second frame token");
        assert!(!book.allow_frame(&mut rm, 0), "frames spent");
        assert_eq!(
            book.stats("n1"),
            QuotaStats {
                byte_rejects: 1,
                frame_rejects: 1,
                session_rejects: 0
            }
        );
        assert!(book.allow_session(&mut rm), "sessions are off");
    }

    #[test]
    fn entitlement_rates_shape_only_when_lower_and_idle_entries_go() {
        let book = QuotaBook::new(
            Quota::default(),
            None,
            Arc::new(Fixed(SystemTime::UNIX_EPOCH)),
            0,
        );
        let mut rm = RoomBilling::new(1, "n1");
        let ent = Entitlement {
            tier: "free".into(),
            ..Entitlement::default()
        };
        book.bind_room(&mut rm, Some(&ent));
        assert_eq!(book.accounts(), 1);
        assert!(book.allow_frame(&mut rm, 4 << 20), "burst is twice 2 MiB/s");
        assert!(!book.allow_frame(&mut rm, 1));
        book.bind_room(&mut rm, None);
        assert!(rm.quota.is_none());
        assert_eq!(book.accounts(), 1, "it refused once, so it stays");
        book.prune();
        assert_eq!(book.accounts(), 1, "not refilled yet");
    }
}
