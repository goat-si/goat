//! The revocation cache (`revocation.go`): a bounded TTL cache of JWT, subject and node revocations, the token
//! sessions an instant revocation or an owner lineage change closes, the subscribers that hear each stored
//! revocation, and `ApplyRevocation` (op `revoke_jwt`, the relay's push stream).
//!
//! Unexpired entries are never evicted: once the cache is full of them a new key fails closed with
//! [`RevokeError::Full`], while the sessions it names are still closed. A subject-wide revocation refuses tokens issued
//! at or before its time (or with no issue time) and lets later ones through; a JTI or node revocation refuses every
//! match. Admission reads the node set through P2-D's `Signals::member_revoked` ([`super::desk::RevocationSignals`]).
//!
//! Owner: lane P2-H (phones and browsers). Ports `pen/internal/daemon/revocation.go:24-616` (the cache, the token
//! sessions, `ApplyRevocationWithErr` and `kickLiveSessionsByNodeID`'s seam).

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_pen_proto::control::answers::{GoTime, RevocationEvent as EventAnswer, RevocationStats};
use goat2_pen_proto::wire::close_code;
use tokio::sync::mpsc;

use super::lineage::{LineageError, OwnerLineageGuard};
use super::ports::MemberSessions;

/// Cache bounds and defaults (`DefaultMaxRevocationEntries`, `DefaultRevocationTTL`, `MaxRevocationTTL`,
/// `MaxRevocationReasonLen`, `DefaultRevocationSubBuf`).
pub const DEFAULT_MAX_REVOCATION_ENTRIES: usize = 65_536;
pub const DEFAULT_REVOCATION_TTL_NS: i128 = 24 * 3600 * NS;
pub const MAX_REVOCATION_TTL_NS: i128 = 7 * 24 * 3600 * NS;
pub const MAX_REVOCATION_REASON_LEN: usize = 128;
pub const DEFAULT_REVOCATION_SUB_BUF: usize = 64;

const NS: i128 = 1_000_000_000;

/// A clock, as the daemon's `Options::now`.
pub type Now = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// Unix nanoseconds of `t`.
pub fn unix_ns(t: SystemTime) -> i128 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => i128::try_from(d.as_nanos()).unwrap_or(i128::MAX),
        Err(e) => -i128::try_from(e.duration().as_nanos()).unwrap_or(i128::MAX),
    }
}

/// Go's `time.Time` of Unix nanoseconds `ns`, for answers.
pub fn go_time(ns: i128) -> GoTime {
    let secs = i64::try_from(ns.div_euclid(NS)).unwrap_or(i64::MAX);
    let nanos = u32::try_from(ns.rem_euclid(NS)).unwrap_or(0);
    GoTime::from_unix(secs, nanos)
}

/// Why a revocation was not recorded.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RevokeError {
    #[error("daemon: revocation event requires at least one of jti, sub, or nodeId")]
    EmptyTarget,
    #[error("daemon: revocation event is already expired")]
    Expired,
    #[error("daemon: revocation cache is full")]
    Full,
    #[error("daemon: token revoked")]
    Revoked,
    #[error("daemon: revocation stream unavailable")]
    StreamUnavailable,
    #[error("{0}")]
    Lineage(#[from] LineageError),
}

/// A revocation (`RevocationEvent`); a time of `None` is Go's zero time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Event {
    pub epoch: String,
    pub event_id: u64,
    pub jti: String,
    pub subject: String,
    pub node_id: String,
    pub reason: String,
    pub revoked_at: Option<i128>,
    pub expires_at: Option<i128>,
}

impl Event {
    /// The event as op `revoke_jwt` answers it.
    pub fn answer(&self) -> EventAnswer {
        EventAnswer {
            epoch: self.epoch.clone(),
            event_id: self.event_id,
            jti: self.jti.clone(),
            subject: self.subject.clone(),
            node_id: self.node_id.clone(),
            reason: self.reason.clone(),
            revoked_at: self.revoked_at.map_or(GoTime::ZERO, go_time),
            expires_at: self.expires_at.map_or(GoTime::ZERO, go_time),
        }
    }
}

/// `sanitizeRevocationReason`: trimmed, control characters dropped, at most 128 characters.
pub fn sanitize_reason(s: &str) -> String {
    let kept: String = s
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_REVOCATION_REASON_LEN)
        .collect();
    kept.trim().to_owned()
}

/// `normalizeRevocationEvent` at `now` (Unix ns).
pub fn normalize(
    mut ev: Event,
    now: i128,
    default_ttl: i128,
    max_ttl: i128,
) -> Result<Event, RevokeError> {
    ev.jti = ev.jti.trim().to_owned();
    ev.subject = ev.subject.trim().to_owned();
    ev.node_id = ev.node_id.trim().to_owned();
    ev.reason = sanitize_reason(&ev.reason);
    if ev.jti.is_empty() && ev.subject.is_empty() && ev.node_id.is_empty() {
        return Err(RevokeError::EmptyTarget);
    }
    let max_ttl = if max_ttl <= 0 {
        MAX_REVOCATION_TTL_NS
    } else {
        max_ttl
    };
    let default_ttl = if default_ttl <= 0 {
        DEFAULT_REVOCATION_TTL_NS
    } else {
        default_ttl
    }
    .min(max_ttl);
    ev.revoked_at = Some(ev.revoked_at.map_or(now, |t| t.min(now)));
    let expires = ev
        .expires_at
        .unwrap_or(now + default_ttl)
        .min(now + max_ttl);
    if expires <= now {
        return Err(RevokeError::Expired);
    }
    ev.expires_at = Some(expires);
    Ok(ev)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Key {
    Jti(String),
    Sub(String),
    Node(String),
}

struct Entry {
    revoked_at: i128,
    expires_at: i128,
    seq: u64,
}

#[derive(Default)]
struct CacheState {
    entries: HashMap<Key, Entry>,
    /// (expiry, sequence, key): the next to expire first.
    order: BTreeSet<(i128, u64, Key)>,
    next_seq: u64,
    recorded: u64,
    evicted: u64,
    rejected_full: u64,
    kicked: u64,
}

impl CacheState {
    fn prune(&mut self, now: i128) {
        while let Some((exp, _, _)) = self.order.first() {
            if now < *exp {
                break;
            }
            if let Some((_, _, k)) = self.order.pop_first() {
                self.entries.remove(&k);
            }
        }
    }

    fn live(&mut self, k: &Key, now: i128) -> Option<i128> {
        let e = self.entries.get(k)?;
        if now < e.expires_at {
            return Some(e.revoked_at);
        }
        let (exp, seq) = (e.expires_at, e.seq);
        self.order.remove(&(exp, seq, k.clone()));
        self.entries.remove(k);
        None
    }

    fn upsert(&mut self, k: Key, revoked_at: i128, expires_at: i128) {
        self.next_seq += 1;
        let seq = self.next_seq;
        if let Some(e) = self.entries.get_mut(&k) {
            self.order.remove(&(e.expires_at, e.seq, k.clone()));
            e.revoked_at = e.revoked_at.max(revoked_at);
            e.expires_at = e.expires_at.max(expires_at);
            e.seq = seq;
            self.order.insert((e.expires_at, seq, k));
            return;
        }
        self.order.insert((expires_at, seq, k.clone()));
        self.entries.insert(
            k,
            Entry {
                revoked_at,
                expires_at,
                seq,
            },
        );
    }
}

/// The bounded TTL cache (`RevocationCache`).
pub struct RevocationCache {
    max_entries: usize,
    default_ttl: i128,
    max_ttl: i128,
    now: Now,
    st: Mutex<CacheState>,
}

impl std::fmt::Debug for RevocationCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RevocationCache")
            .field("max_entries", &self.max_entries)
            .finish_non_exhaustive()
    }
}

impl RevocationCache {
    /// `NewRevocationCache`: zero bounds take the defaults.
    pub fn new(max_entries: usize, default_ttl_ns: i128, now: Now) -> Self {
        let default_ttl = if default_ttl_ns <= 0 {
            DEFAULT_REVOCATION_TTL_NS
        } else {
            default_ttl_ns.min(MAX_REVOCATION_TTL_NS)
        };
        RevocationCache {
            max_entries: if max_entries == 0 {
                DEFAULT_MAX_REVOCATION_ENTRIES
            } else {
                max_entries
            },
            default_ttl,
            max_ttl: MAX_REVOCATION_TTL_NS,
            now,
            st: Mutex::new(CacheState::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, CacheState> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Now, Unix ns.
    pub fn now_ns(&self) -> i128 {
        unix_ns((self.now)())
    }

    /// `normalizeRevocationEvent` with this cache's bounds.
    pub fn normalize(&self, ev: Event, now: i128) -> Result<Event, RevokeError> {
        normalize(ev, now, self.default_ttl, self.max_ttl)
    }

    /// `AddAt`: records `ev` (normalized at `now`).
    pub fn add_at(&self, ev: Event, now: i128) -> Result<Event, RevokeError> {
        let norm = self.normalize(ev, now)?;
        let mut keys = Vec::with_capacity(3);
        if !norm.jti.is_empty() {
            keys.push(Key::Jti(norm.jti.clone()));
        }
        if !norm.subject.is_empty() {
            keys.push(Key::Sub(norm.subject.clone()));
        }
        if !norm.node_id.is_empty() {
            keys.push(Key::Node(norm.node_id.clone()));
        }
        let mut st = self.lock();
        st.prune(now);
        let new = keys.iter().filter(|k| !st.entries.contains_key(*k)).count();
        if new > 0 && st.entries.len() + new > self.max_entries {
            st.rejected_full += 1;
            return Err(RevokeError::Full);
        }
        let (rev, exp) = (
            norm.revoked_at.unwrap_or(now),
            norm.expires_at.unwrap_or(now),
        );
        for k in keys {
            st.upsert(k, rev, exp);
        }
        st.recorded += 1;
        Ok(norm)
    }

    /// `Add` at the cache's clock.
    pub fn add(&self, ev: Event) -> Result<Event, RevokeError> {
        self.add_at(ev, self.now_ns())
    }

    /// `IsRevokedAt`: `iat` of `None` is an unknown issue time (fails closed for a subject revocation).
    pub fn is_revoked_at(
        &self,
        jti: &str,
        sub: &str,
        node_id: &str,
        iat: Option<i128>,
        now: i128,
    ) -> bool {
        let mut st = self.lock();
        if !jti.is_empty() && st.live(&Key::Jti(jti.to_owned()), now).is_some() {
            return true;
        }
        if !sub.is_empty()
            && let Some(at) = st.live(&Key::Sub(sub.to_owned()), now)
            && iat.is_none_or(|i| i <= at)
        {
            return true;
        }
        !node_id.is_empty() && st.live(&Key::Node(node_id.to_owned()), now).is_some()
    }

    /// `IsRevoked` at the cache's clock.
    pub fn is_revoked(&self, jti: &str, sub: &str, node_id: &str, iat: Option<i128>) -> bool {
        self.is_revoked_at(jti, sub, node_id, iat, self.now_ns())
    }

    /// `Prune`: removes what expired at `now`; how many.
    pub fn prune(&self, now: i128) -> usize {
        let mut st = self.lock();
        let before = st.entries.len();
        st.prune(now);
        before - st.entries.len()
    }

    /// `Len`.
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// Whether the cache holds nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn add_kicked(&self, n: usize) {
        if n > 0 {
            self.lock().kicked += n as u64;
        }
    }

    /// `RejectedFull`.
    pub fn rejected_full(&self) -> u64 {
        self.lock().rejected_full
    }

    /// `Stats`, after pruning (the answer of `revocation_status`).
    pub fn stats(&self) -> RevocationStats {
        let now = self.now_ns();
        let mut st = self.lock();
        st.prune(now);
        RevocationStats {
            entries: i64::try_from(st.entries.len()).unwrap_or(i64::MAX),
            max_entries: i64::try_from(self.max_entries).unwrap_or(i64::MAX),
            total_recorded: st.recorded,
            total_evicted: st.evicted,
            total_rejected_full: st.rejected_full,
            total_kicked: st.kicked,
        }
    }
}

/// Closes a tracked session (`TokenSession.Close`), outside every lock.
pub type CloseToken = Box<dyn FnOnce(u16, &str) + Send>;

/// A session bound to JWT claims and an owner lineage (`TokenSession`).
#[derive(Default)]
pub struct TokenSession {
    pub id: String,
    pub jti: String,
    pub subject: String,
    pub node_id: String,
    /// Issue time, Unix ns (None: unknown).
    pub issued_at: Option<i128>,
    pub account_id: String,
    pub owner_lineage_id: String,
    pub close: Option<CloseToken>,
}

impl std::fmt::Debug for TokenSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenSession")
            .field("id", &self.id)
            .field("node_id", &self.node_id)
            .finish_non_exhaustive()
    }
}

fn matches(s: &TokenSession, ev: &Event) -> bool {
    (!ev.jti.is_empty() && s.jti == ev.jti)
        || (!ev.subject.is_empty()
            && s.subject == ev.subject
            && s.issued_at
                .is_none_or(|i| ev.revoked_at.is_none_or(|r| i <= r)))
        || (!ev.node_id.is_empty() && s.node_id == ev.node_id)
}

#[derive(Default)]
struct Tokens {
    sessions: HashMap<u64, TokenSession>,
    next: u64,
    subs: HashMap<u64, mpsc::Sender<Event>>,
    next_sub: u64,
}

/// The revocation cache with what it closes and tells (the daemon's `revocations`, `tokenSessions`, `revSubs`).
pub struct Revocations {
    pub cache: RevocationCache,
    pub stream: super::revstream::StreamState,
    lineage: Arc<OwnerLineageGuard>,
    members: Arc<dyn MemberSessions>,
    tokens: Mutex<Tokens>,
}

impl std::fmt::Debug for Revocations {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Revocations").finish_non_exhaustive()
    }
}

/// A revocation subscription; dropping it unsubscribes.
pub struct Subscription {
    pub events: mpsc::Receiver<Event>,
    owner: Arc<Revocations>,
    key: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.owner.lock_tokens().subs.remove(&self.key);
    }
}

impl Revocations {
    pub fn new(
        cache: RevocationCache,
        lineage: Arc<OwnerLineageGuard>,
        members: Arc<dyn MemberSessions>,
    ) -> Self {
        Revocations {
            cache,
            stream: super::revstream::StreamState::default(),
            lineage,
            members,
            tokens: Mutex::new(Tokens::default()),
        }
    }

    fn lock_tokens(&self) -> MutexGuard<'_, Tokens> {
        self.tokens.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The owner lineage guard tracked sessions are checked against.
    pub fn lineage(&self) -> &Arc<OwnerLineageGuard> {
        &self.lineage
    }

    /// `CheckTokenRevoked`: fails closed while a watched stream is not synced.
    pub fn check_token(
        &self,
        jti: &str,
        sub: &str,
        node_id: &str,
        iat: Option<i128>,
    ) -> Result<(), RevokeError> {
        if self.stream.watched() && !self.stream.synced() {
            return Err(RevokeError::StreamUnavailable);
        }
        if self.cache.is_revoked(jti, sub, node_id, iat) {
            return Err(RevokeError::Revoked);
        }
        Ok(())
    }

    /// `TrackTokenSession`: registers `s` unless the stream is unsynced, it is revoked, or its owner lineage conflicts
    /// with the canonical one or another tracked session of its account.
    pub fn track(&self, mut s: TokenSession) -> Result<u64, RevokeError> {
        let mut t = self.lock_tokens();
        self.check_token(&s.jti, &s.subject, &s.node_id, s.issued_at)?;
        let acct = if s.account_id.trim().is_empty() {
            s.subject.trim()
        } else {
            s.account_id.trim()
        }
        .to_owned();
        let lin = s.owner_lineage_id.trim().to_owned();
        if !acct.is_empty() && !lin.is_empty() {
            self.lineage.verify_if_present(&acct, &lin)?;
            let split = t.sessions.values().any(|e| {
                let a = if e.account_id.is_empty() {
                    &e.subject
                } else {
                    &e.account_id
                };
                *a == acct && !e.owner_lineage_id.is_empty() && e.owner_lineage_id != lin
            });
            if split {
                return Err(LineageError::SplitBrain.into());
            }
        }
        s.account_id = acct;
        s.owner_lineage_id = lin;
        t.next += 1;
        let id = t.next;
        t.sessions.insert(id, s);
        Ok(id)
    }

    /// `UntrackTokenSession`.
    pub fn untrack(&self, handle: u64) {
        self.lock_tokens().sessions.remove(&handle);
    }

    /// Tracked sessions now.
    pub fn tracked(&self) -> usize {
        self.lock_tokens().sessions.len()
    }

    /// `SubscribeRevocations` (a full subscriber misses events, it never blocks a revocation).
    pub fn subscribe(self: &Arc<Self>, buf: usize) -> Subscription {
        let (tx, rx) = mpsc::channel(if buf == 0 {
            DEFAULT_REVOCATION_SUB_BUF
        } else {
            buf
        });
        let mut t = self.lock_tokens();
        t.next_sub += 1;
        let key = t.next_sub;
        t.subs.insert(key, tx);
        Subscription {
            events: rx,
            owner: Arc::clone(self),
            key,
        }
    }

    /// `ApplyRevocationWithErr`: records `ev`, closes every matching tracked session (also when the cache is full) and,
    /// for a node, its live member sessions, and tells the subscribers once it is stored. `on_stored` runs right after
    /// the store (the stream advances its cursor there). Returns the event and how many sessions it closed.
    pub fn apply(
        &self,
        ev: Event,
        on_stored: Option<&dyn Fn()>,
    ) -> (Result<Event, RevokeError>, usize) {
        let now = self.cache.now_ns();
        let mut norm = match self.cache.normalize(ev, now) {
            Ok(n) => n,
            Err(e) => return (Err(e), 0),
        };
        let stored = self.cache.add_at(norm.clone(), now);
        match &stored {
            Ok(rec) => {
                norm = rec.clone();
                if let Some(f) = on_stored {
                    f();
                }
            }
            Err(RevokeError::Full) => {}
            Err(e) => return (Err(e.clone()), 0),
        }
        let doomed: Vec<TokenSession> = {
            let mut t = self.lock_tokens();
            let ids: Vec<u64> = t
                .sessions
                .iter()
                .filter(|(_, s)| matches(s, &norm))
                .map(|(k, _)| *k)
                .collect();
            let doomed = ids.iter().filter_map(|k| t.sessions.remove(k)).collect();
            if stored.is_ok() {
                for tx in t.subs.values() {
                    let _ = tx.try_send(norm.clone());
                }
            }
            doomed
        };
        let mut kicked = doomed.len();
        for s in doomed {
            if let Some(close) = s.close {
                close(close_code::NOT_ADMITTED, &norm.reason);
            }
        }
        if !norm.node_id.is_empty() {
            kicked += self.members.kick(&norm.node_id);
        }
        self.cache.add_kicked(kicked);
        match stored {
            Ok(_) => (Ok(norm), kicked),
            Err(e) => (Err(e), kicked),
        }
    }

    /// `kickTokenSessionsByLineage`: closes (4409) the tracked sessions of `account_sub` whose lineage `doomed` picks.
    pub fn kick_lineage(
        &self,
        account_sub: &str,
        doomed: impl Fn(&str) -> bool,
        reason: &str,
    ) -> usize {
        let gone: Vec<TokenSession> = {
            let mut t = self.lock_tokens();
            let ids: Vec<u64> = t
                .sessions
                .iter()
                .filter(|(_, s)| {
                    let a = if s.account_id.is_empty() {
                        &s.subject
                    } else {
                        &s.account_id
                    };
                    a == account_sub && doomed(&s.owner_lineage_id)
                })
                .map(|(k, _)| *k)
                .collect();
            ids.iter().filter_map(|k| t.sessions.remove(k)).collect()
        };
        let n = gone.len();
        for s in gone {
            if let Some(close) = s.close {
                close(close_code::REPLACED, reason);
            }
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicI64, Ordering};

    use super::*;
    use crate::clients::ports::NoMemberSessions;

    fn clock(at: &Arc<AtomicI64>) -> Now {
        let at = Arc::clone(at);
        Arc::new(move || {
            UNIX_EPOCH + std::time::Duration::from_secs(at.load(Ordering::SeqCst) as u64)
        })
    }

    fn ev(jti: &str, sub: &str, node: &str) -> Event {
        Event {
            jti: jti.into(),
            subject: sub.into(),
            node_id: node.into(),
            ..Event::default()
        }
    }

    const T0: i64 = 1_700_000_000;

    /// `revocation_test.go`: defaults, clamps, the empty and expired refusals, and the reason's sanitizing.
    #[test]
    fn normalize_matches_go() {
        let now = i128::from(T0) * NS;
        assert_eq!(
            normalize(ev("", " ", ""), now, 0, 0),
            Err(RevokeError::EmptyTarget)
        );
        let n = normalize(ev(" j ", "", ""), now, 0, 0).unwrap();
        assert_eq!(n.jti, "j");
        assert_eq!(n.revoked_at, Some(now));
        assert_eq!(n.expires_at, Some(now + DEFAULT_REVOCATION_TTL_NS));
        let mut far = ev("j", "", "");
        far.revoked_at = Some(now + NS);
        far.expires_at = Some(now + 30 * 24 * 3600 * NS);
        let n = normalize(far, now, 0, 0).unwrap();
        assert_eq!(n.revoked_at, Some(now), "a future revocation time is now");
        assert_eq!(n.expires_at, Some(now + MAX_REVOCATION_TTL_NS));
        let mut past = ev("j", "", "");
        past.expires_at = Some(now);
        assert_eq!(normalize(past, now, 0, 0), Err(RevokeError::Expired));
        let long: String = "x".repeat(200);
        assert_eq!(
            sanitize_reason(&format!(" a\nb\u{7}c{long}"))
                .chars()
                .count(),
            128
        );
        assert_eq!(sanitize_reason(" a\r\nb "), "ab");
    }

    /// Subject revocations refuse tokens issued at or before them and unknown issue times; JTI and node refuse all.
    #[test]
    fn subject_jti_and_node_matching() {
        let at = Arc::new(AtomicI64::new(T0));
        let c = RevocationCache::new(0, 0, clock(&at));
        c.add(ev("", "sub", "")).unwrap();
        let t = i128::from(T0) * NS;
        assert!(c.is_revoked("", "sub", "", None));
        assert!(c.is_revoked("", "sub", "", Some(t)));
        assert!(!c.is_revoked("", "sub", "", Some(t + 1)));
        c.add(ev("j1", "", "n1")).unwrap();
        assert!(c.is_revoked("j1", "", "", Some(t + 10 * NS)));
        assert!(c.is_revoked("", "", "n1", None));
        assert!(!c.is_revoked("j2", "other", "n2", None));
        at.store(T0 + 25 * 3600, Ordering::SeqCst);
        assert!(
            !c.is_revoked("j1", "", "n1", None),
            "expired after the default 24 h"
        );
        assert_eq!(c.stats().entries, 0);
    }

    /// A cache full of unexpired entries refuses a new key but still updates a known one.
    #[test]
    fn full_cache_fails_closed() {
        let at = Arc::new(AtomicI64::new(T0));
        let c = RevocationCache::new(2, 0, clock(&at));
        c.add(ev("a", "", "")).unwrap();
        c.add(ev("b", "", "")).unwrap();
        assert_eq!(c.add(ev("c", "", "")), Err(RevokeError::Full));
        assert!(
            c.add(ev("a", "", "")).is_ok(),
            "an existing key is no new entry"
        );
        let s = c.stats();
        assert_eq!(
            (s.entries, s.total_recorded, s.total_rejected_full),
            (2, 3, 1)
        );
    }

    /// Apply closes matching tracked sessions even when the cache is full, and tells subscribers only stored events.
    #[test]
    fn apply_kicks_and_notifies() {
        let at = Arc::new(AtomicI64::new(T0));
        let r = Arc::new(Revocations::new(
            RevocationCache::new(1, 0, clock(&at)),
            Arc::new(OwnerLineageGuard::new(clock(&at))),
            Arc::new(NoMemberSessions),
        ));
        let closed = Arc::new(Mutex::new(Vec::new()));
        let track = |jti: &str| {
            let c = Arc::clone(&closed);
            r.track(TokenSession {
                jti: jti.into(),
                close: Some(Box::new(move |code, why| {
                    c.lock().unwrap().push((code, why.to_owned()))
                })),
                ..TokenSession::default()
            })
            .unwrap()
        };
        track("a");
        track("b");
        let mut sub = r.subscribe(4);
        let (res, kicked) = r.apply(
            Event {
                reason: "gone".into(),
                ..ev("a", "", "")
            },
            None,
        );
        assert_eq!((res.unwrap().jti, kicked), ("a".to_owned(), 1));
        assert_eq!(sub.events.try_recv().unwrap().jti, "a");
        let (res, kicked) = r.apply(ev("b", "", ""), None);
        assert_eq!((res, kicked), (Err(RevokeError::Full), 1));
        assert!(
            sub.events.try_recv().is_err(),
            "an unstored event is not announced"
        );
        assert_eq!(
            *closed.lock().unwrap(),
            vec![(4401, "gone".to_owned()), (4401, String::new())]
        );
        assert_eq!(r.cache.stats().total_kicked, 2);
        assert!(matches!(
            r.track(TokenSession {
                jti: "a".into(),
                ..TokenSession::default()
            }),
            Err(RevokeError::Revoked)
        ));
    }
}
