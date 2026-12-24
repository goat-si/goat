//! Instant revocations: the event, its normalization, the bounded store (fail-closed when full: a live entry is never
//! evicted), the subscriber fan-out with its resync signal, `POST /revocations/push` and the resumable
//! `GET /revocations/stream` (NDJSON, or SSE when asked).
//!
//! Ports: `pen/internal/relayserver/revocation.go` (`RevocationEvent`, `normalizeRevocationEvent`, `sanitizeReason`,
//! `RevocationStore`, the subscribers, `revokeJWTWithEvent`, `authorizeAdmin`, `authorizeStream`,
//! `handleRevocationPush`, `parseCursorString`, `parseResumeCursor`, `formatStreamCursor`,
//! `handleRevocationStream`).

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use goat2_pen_proto::strictjson::Value;
use tokio::sync::{mpsc, watch};

use super::gojson::{self, Raw};
use super::gostr::trim;
use super::gotime::{GoTime, duration_nanos};
use super::{DEFAULT_REVOCATION_TTL, MAX_REVOCATION_TTL};

/// `CodeRevoked`: the close of a socket whose JWT, subject or node was revoked.
pub const CODE_REVOKED: u16 = 4401;
/// `CodeOwnerConflict`: the close of a socket superseded by, or conflicting with, its account's owner lineage.
pub const CODE_OWNER_CONFLICT: u16 = 4409;
/// `MaxRevocationReasonLen` (runes).
pub const MAX_REVOCATION_REASON_LEN: usize = 128;
/// `MaxRevocationBodyBytes`.
pub const MAX_REVOCATION_BODY_BYTES: usize = 8 << 10;
/// `DefaultRevocationSubBuf`.
pub const DEFAULT_REVOCATION_SUB_BUF: usize = 64;
/// `MaxRevocationSubscribers`.
pub const MAX_REVOCATION_SUBSCRIBERS: usize = 256;

/// Go's revocation errors, with their messages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevocationError {
    /// `ErrEmptyRevocationTarget`.
    EmptyTarget,
    /// `ErrRevocationExpired`.
    Expired,
    /// `ErrRevocationStoreFull`.
    StoreFull,
    /// `ErrTooManyRevocationSubscribers`.
    TooManySubscribers,
    /// `ErrPushErase`: a deleted account's push registrations are gone from memory, but not from the store's files yet.
    PushErase,
}

/// The reason goat-cloud sends when a person deletes their account. Deletion is final, so it also erases the account's
/// push registrations; every other reason keeps them.
pub const REVOCATION_REASON_ACCOUNT_DELETED: &str = "account_deleted";

impl fmt::Display for RevocationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            RevocationError::EmptyTarget => {
                "relayserver: revocation event requires at least one of jti, sub, or nodeId"
            }
            RevocationError::Expired => "relayserver: revocation event is already expired",
            RevocationError::StoreFull => "relayserver: revocation store is full",
            RevocationError::TooManySubscribers => {
                "relayserver: too many revocation stream subscribers"
            }
            RevocationError::PushErase => {
                "relayserver: push registrations are not erased from the store yet"
            }
        })
    }
}

impl std::error::Error for RevocationError {}

/// An instant revocation of a JWT id, an account subject (tokens issued at or before `revoked_at`) and/or a node.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RevocationEvent {
    pub epoch: String,
    pub event_id: u64,
    pub jti: String,
    pub subject: String,
    pub node_id: String,
    pub reason: String,
    pub revoked_at: GoTime,
    pub expires_at: GoTime,
}

const EVENT_FIELDS: &[&str] = &[
    "epoch",
    "eventId",
    "jti",
    "sub",
    "nodeId",
    "reason",
    "revokedAt",
    "expiresAt",
];

impl RevocationEvent {
    /// `json.Unmarshal` into an event.
    pub fn decode(b: &[u8]) -> gojson::Decoded<RevocationEvent> {
        let mut ev = RevocationEvent::default();
        gojson::decode_struct(
            Raw::document(b)?,
            EVENT_FIELDS,
            false,
            &mut ev,
            |e, i, v| match i {
                0 => gojson::set_string(&mut e.epoch, v),
                1 => gojson::set_u64(&mut e.event_id, v),
                2 => gojson::set_string(&mut e.jti, v),
                3 => gojson::set_string(&mut e.subject, v),
                4 => gojson::set_string(&mut e.node_id, v),
                5 => gojson::set_string(&mut e.reason, v),
                6 => gojson::set_time(&mut e.revoked_at, v),
                _ => gojson::set_time(&mut e.expires_at, v),
            },
        )?;
        Ok(ev)
    }

    /// `json.Marshal(ev)`; `None` where Go fails (a time outside years 0 to 9999).
    pub fn to_json(&self) -> Option<Value> {
        let mut m: Vec<(String, Value)> = Vec::new();
        if !self.epoch.is_empty() {
            m.push(("epoch".into(), Value::str(self.epoch.as_str())));
        }
        if self.event_id != 0 {
            m.push(("eventId".into(), Value::int(self.event_id)));
        }
        for (k, v) in [
            ("jti", &self.jti),
            ("sub", &self.subject),
            ("nodeId", &self.node_id),
            ("reason", &self.reason),
        ] {
            if !v.is_empty() {
                m.push((k.into(), Value::str(v.as_str())));
            }
        }
        m.push(("revokedAt".into(), gojson::time(self.revoked_at)?));
        m.push(("expiresAt".into(), gojson::time(self.expires_at)?));
        Some(Value::Object(m))
    }
}

/// `sanitizeReason`: trimmed, control characters dropped, at most 128 runes, trimmed again.
pub fn sanitize_reason(s: &str) -> String {
    let s = trim(s);
    let kept: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_REVOCATION_REASON_LEN)
        .collect();
    trim(&kept).to_owned()
}

/// `normalizeRevocationEvent`: trimmed targets (one required), a revocation time no later than `now`, an expiry
/// that defaults to `now + default_ttl` and never passes `now + max_ttl`, and that must still be ahead.
pub fn normalize_revocation_event(
    mut ev: RevocationEvent,
    now: GoTime,
    default_ttl: Duration,
    max_ttl: Duration,
) -> Result<RevocationEvent, RevocationError> {
    ev.jti = trim(&ev.jti).to_owned();
    ev.subject = trim(&ev.subject).to_owned();
    ev.node_id = trim(&ev.node_id).to_owned();
    ev.reason = sanitize_reason(&ev.reason);
    if ev.jti.is_empty() && ev.subject.is_empty() && ev.node_id.is_empty() {
        return Err(RevocationError::EmptyTarget);
    }
    let max_ttl = if max_ttl.is_zero() {
        MAX_REVOCATION_TTL
    } else {
        max_ttl
    };
    let default_ttl = if default_ttl.is_zero() {
        DEFAULT_REVOCATION_TTL
    } else {
        default_ttl
    }
    .min(max_ttl);
    if ev.revoked_at.is_zero() || ev.revoked_at.after(now) {
        ev.revoked_at = now;
    }
    if ev.expires_at.is_zero() {
        ev.expires_at = now.add_duration(default_ttl);
    }
    let max_exp = now.add_nanos(duration_nanos(max_ttl));
    if ev.expires_at.after(max_exp) {
        ev.expires_at = max_exp;
    }
    if !ev.expires_at.after(now) {
        return Err(RevocationError::Expired);
    }
    Ok(ev)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum RevKind {
    Jti,
    Sub,
    Node,
}

/// A revocation target. Keys and reasons are shared, immutable text, so a snapshot copies handles under the lock.
type RevKey = (RevKind, Arc<str>);

#[derive(Clone, Debug)]
struct RevEntry {
    event_id: u64,
    reason: Arc<str>,
    revoked_at: GoTime,
    expires_at: GoTime,
    seq: u64,
}

#[derive(Debug, Default)]
struct StoreInner {
    entries: HashMap<RevKey, RevEntry>,
    order: BTreeSet<(GoTime, u64, RevKey)>,
    next_seq: u64,
    next_event_id: u64,
    evicted: u64,
    rejected_full: u64,
    recorded: u64,
}

impl StoreInner {
    fn prune(&mut self, now: GoTime) -> usize {
        let mut pruned = 0;
        while let Some((exp, _, _)) = self.order.first() {
            if now.before(*exp) {
                break;
            }
            if let Some((_, _, k)) = self.order.pop_first() {
                self.entries.remove(&k);
            }
            pruned += 1;
        }
        pruned
    }

    fn lookup_live(&mut self, k: &RevKey, now: GoTime) -> Option<RevEntry> {
        let e = self.entries.get(k)?.clone();
        if !now.before(e.expires_at) {
            self.order.remove(&(e.expires_at, e.seq, k.clone()));
            self.entries.remove(k);
            return None;
        }
        Some(e)
    }

    fn upsert(&mut self, k: RevKey, ev: &RevocationEvent) {
        self.next_seq += 1;
        let seq = self.next_seq;
        if let Some(e) = self.entries.get_mut(&k) {
            self.order.remove(&(e.expires_at, e.seq, k.clone()));
            if ev.revoked_at.after(e.revoked_at) {
                e.revoked_at = ev.revoked_at;
            }
            if ev.expires_at.after(e.expires_at) {
                e.expires_at = ev.expires_at;
            }
            e.event_id = ev.event_id;
            if !ev.reason.is_empty() {
                e.reason = Arc::from(ev.reason.as_str());
            }
            e.seq = seq;
            self.order.insert((e.expires_at, seq, k));
            return;
        }
        self.order.insert((ev.expires_at, seq, k.clone()));
        self.entries.insert(
            k,
            RevEntry {
                event_id: ev.event_id,
                reason: Arc::from(ev.reason.as_str()),
                revoked_at: ev.revoked_at,
                expires_at: ev.expires_at,
                seq,
            },
        );
    }
}

/// The bounded revocation store (`RevocationStore`). Process-local: each store has a fresh random stream epoch, so a
/// resuming subscriber sees a restart and catches up from a full snapshot.
#[derive(Debug)]
pub struct RevocationStore {
    epoch: String,
    max_entries: usize,
    default_ttl: Duration,
    max_ttl: Duration,
    inner: Mutex<StoreInner>,
}

fn keys_of(ev: &RevocationEvent) -> Vec<RevKey> {
    let mut keys = Vec::with_capacity(3);
    if !ev.jti.is_empty() {
        keys.push((RevKind::Jti, Arc::from(ev.jti.as_str())));
    }
    if !ev.subject.is_empty() {
        keys.push((RevKind::Sub, Arc::from(ev.subject.as_str())));
    }
    if !ev.node_id.is_empty() {
        keys.push((RevKind::Node, Arc::from(ev.node_id.as_str())));
    }
    keys
}

impl RevocationStore {
    /// `NewRevocationStore`: zero entries means the default, a zero TTL the default, a TTL above the maximum the
    /// maximum.
    pub fn new(max_entries: usize, default_ttl: Duration) -> Self {
        let default_ttl = if default_ttl.is_zero() {
            DEFAULT_REVOCATION_TTL
        } else {
            default_ttl
        }
        .min(MAX_REVOCATION_TTL);
        RevocationStore {
            epoch: hex::encode(rand::random::<[u8; 16]>()),
            max_entries: crate::contract::or_default(max_entries, super::DEFAULT_MAX_REVOCATIONS),
            default_ttl,
            max_ttl: MAX_REVOCATION_TTL,
            inner: Mutex::new(StoreInner::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, StoreInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The stream epoch of this store.
    pub fn epoch(&self) -> &str {
        &self.epoch
    }

    /// The TTL an event without an expiry gets.
    pub fn default_ttl(&self) -> Duration {
        self.default_ttl
    }

    /// The longest TTL an event may have.
    pub fn max_ttl(&self) -> Duration {
        self.max_ttl
    }

    /// `Record`: normalize `ev` and store it under its targets with the next event id. When the new targets would
    /// not fit after pruning expired entries, nothing is stored ([`RevocationError::StoreFull`]).
    pub fn record(
        &self,
        ev: RevocationEvent,
        now: GoTime,
    ) -> Result<RevocationEvent, RevocationError> {
        let mut norm = normalize_revocation_event(ev, now, self.default_ttl, self.max_ttl)?;
        let keys = keys_of(&norm);
        let mut st = self.lock();
        st.prune(now);
        let new_keys = keys.iter().filter(|k| !st.entries.contains_key(*k)).count();
        if new_keys > 0 && st.entries.len() + new_keys > self.max_entries {
            st.rejected_full += 1;
            return Err(RevocationError::StoreFull);
        }
        st.next_event_id += 1;
        norm.epoch.clone_from(&self.epoch);
        norm.event_id = st.next_event_id;
        for k in keys {
            st.upsert(k, &norm);
        }
        st.recorded += 1;
        Ok(norm)
    }

    /// `Prune`: drop every entry expired at `now`; how many went.
    pub fn prune(&self, now: GoTime) -> usize {
        self.lock().prune(now)
    }

    /// `SnapshotSince`: the live events with an id above `after` (a cursor past the latest id counts as 0), merged by
    /// event id and sorted, and the latest id. Where entries of one event carry different reasons Go picks one in map
    /// order; this picks the jti's, then the subject's, then the node's.
    pub fn snapshot_since(&self, after: u64, now: GoTime) -> (Vec<RevocationEvent>, u64) {
        let (hits, latest) = self.matching_since(after, now);
        (self.merge(hits), latest)
    }

    /// The store's part of a snapshot, under its lock: prune, then copy the handles of the entries above the cursor.
    fn matching_since(&self, after: u64, now: GoTime) -> (Vec<(RevKey, RevEntry)>, u64) {
        let mut st = self.lock();
        st.prune(now);
        let latest = st.next_event_id;
        let after = if after > latest { 0 } else { after };
        let hits = st
            .entries
            .iter()
            .filter(|(_, e)| e.event_id > after)
            .map(|(k, e)| (k.clone(), e.clone()))
            .collect();
        (hits, latest)
    }

    /// The rest of a snapshot, with no lock held: sort the matching entries and merge them by event id.
    fn merge(&self, mut hits: Vec<(RevKey, RevEntry)>) -> Vec<RevocationEvent> {
        hits.sort_by(|a, b| a.0.cmp(&b.0));
        let mut by_id: std::collections::BTreeMap<u64, RevocationEvent> = Default::default();
        for (k, e) in hits {
            let ev = by_id.entry(e.event_id).or_insert_with(|| RevocationEvent {
                epoch: self.epoch.clone(),
                event_id: e.event_id,
                reason: e.reason.to_string(),
                revoked_at: e.revoked_at,
                expires_at: e.expires_at,
                ..RevocationEvent::default()
            });
            if e.revoked_at.after(ev.revoked_at) {
                ev.revoked_at = e.revoked_at;
            }
            if e.expires_at.after(ev.expires_at) {
                ev.expires_at = e.expires_at;
            }
            if ev.reason.is_empty() {
                ev.reason = e.reason.to_string();
            }
            let target = match k.0 {
                RevKind::Jti => &mut ev.jti,
                RevKind::Sub => &mut ev.subject,
                RevKind::Node => &mut ev.node_id,
            };
            *target = k.1.to_string();
        }
        by_id.into_values().collect()
    }

    pub fn is_revoked_at(
        &self,
        jti: &str,
        sub: &str,
        node_id: &str,
        iat: GoTime,
        now: GoTime,
    ) -> bool {
        let mut st = self.lock();
        if !jti.is_empty()
            && st
                .lookup_live(&(RevKind::Jti, Arc::from(jti)), now)
                .is_some()
        {
            return true;
        }
        if !sub.is_empty()
            && let Some(e) = st.lookup_live(&(RevKind::Sub, Arc::from(sub)), now)
            && (iat.is_zero() || !iat.after(e.revoked_at))
        {
            return true;
        }
        !node_id.is_empty()
            && st
                .lookup_live(&(RevKind::Node, Arc::from(node_id)), now)
                .is_some()
    }

    /// `IsRevoked`: [`RevocationStore::is_revoked_at`] with an unknown `iat`.
    pub fn is_revoked(&self, jti: &str, sub: &str, node_id: &str, now: GoTime) -> bool {
        self.is_revoked_at(jti, sub, node_id, GoTime::ZERO, now)
    }

    /// `Len`.
    pub fn len(&self) -> usize {
        self.lock().entries.len()
    }

    /// `Evicted` (always 0: live entries are never evicted).
    pub fn evicted(&self) -> u64 {
        self.lock().evicted
    }

    /// `RejectedFull`.
    pub fn rejected_full(&self) -> u64 {
        self.lock().rejected_full
    }

    /// Events recorded so far.
    pub fn recorded(&self) -> u64 {
        self.lock().recorded
    }
}

struct Subscriber {
    tx: mpsc::Sender<RevocationEvent>,
    resync: mpsc::Sender<()>,
    dropped: AtomicU64,
}

#[derive(Default)]
struct Hub {
    subs: HashMap<u64, Subscriber>,
    next: u64,
}

impl Hub {
    fn broadcast(&self, ev: &RevocationEvent) {
        for s in self.subs.values() {
            if s.tx.try_send(ev.clone()).is_err() {
                s.dropped.fetch_add(1, Ordering::Relaxed);
                let _ = s.resync.try_send(());
            }
        }
    }
}

/// The store, its subscribers and the stop signal Close gives the streams (`revStore`, `revSubs`, `revStop`).
pub struct Revocations {
    store: RevocationStore,
    hub: Mutex<Hub>,
    pub(super) stop: watch::Sender<bool>,
}

/// A live subscription; dropping it unsubscribes.
pub struct Subscription {
    rev: Arc<Revocations>,
    id: u64,
    /// The events, in order; slow subscribers lose events rather than block a kick.
    pub events: mpsc::Receiver<RevocationEvent>,
    /// A signal that events were lost: catch up from a full snapshot.
    pub resync: mpsc::Receiver<()>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.rev.hub().subs.remove(&self.id);
    }
}

/// What a resuming stream subscriber starts from.
pub struct Resume {
    pub sub: Subscription,
    pub snapshot: Vec<RevocationEvent>,
    pub latest: u64,
    pub epoch: String,
}

impl Revocations {
    /// A store with the policy's bounds.
    pub fn new(max_entries: usize, default_ttl: Duration) -> Arc<Self> {
        Arc::new(Revocations {
            store: RevocationStore::new(max_entries, default_ttl),
            hub: Mutex::new(Hub::default()),
            stop: watch::channel(false).0,
        })
    }

    fn hub(&self) -> MutexGuard<'_, Hub> {
        self.hub.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `RevocationStore`.
    pub fn store(&self) -> &RevocationStore {
        &self.store
    }

    /// `stopRevocation`: every stream ends (Close).
    pub fn stop(&self) {
        self.stop.send_replace(true);
    }

    fn register(self: &Arc<Self>, hub: &mut Hub, buf: usize) -> Subscription {
        let buf = if buf == 0 {
            DEFAULT_REVOCATION_SUB_BUF
        } else {
            buf
        };
        let (tx, events) = mpsc::channel(buf);
        let (rtx, resync) = mpsc::channel(1);
        hub.next += 1;
        let id = hub.next;
        hub.subs.insert(
            id,
            Subscriber {
                tx,
                resync: rtx,
                dropped: AtomicU64::new(0),
            },
        );
        Subscription {
            rev: Arc::clone(self),
            id,
            events,
            resync,
        }
    }

    /// `SubscribeRevocationsWithResync` (no subscriber cap; zero `buf` means the default).
    pub fn subscribe(self: &Arc<Self>, buf: usize) -> Subscription {
        let mut hub = self.hub();
        self.register(&mut hub, buf)
    }

    /// `subscribeRevocationsWithResync`: under the cap, register and snapshot in one step so no event falls between;
    /// another epoch (a restarted relay) or a stale cursor gets the full snapshot.
    pub fn subscribe_resume(
        self: &Arc<Self>,
        buf: usize,
        after_epoch: &str,
        after_id: u64,
        now: GoTime,
    ) -> Result<Resume, RevocationError> {
        let mut hub = self.hub();
        if hub.subs.len() >= MAX_REVOCATION_SUBSCRIBERS {
            return Err(RevocationError::TooManySubscribers);
        }
        let sub = self.register(&mut hub, buf);
        let epoch = self.store.epoch().to_owned();
        let after = if !after_epoch.is_empty() && after_epoch != epoch {
            0
        } else {
            after_id
        };
        // Registration and the store's part of the snapshot happen under the subscribers' lock, so no event falls
        // between them; sorting and merging wait until it is released.
        let (hits, latest) = self.store.matching_since(after, now);
        drop(hub);
        let snapshot = self.store.merge(hits);
        Ok(Resume {
            sub,
            snapshot,
            latest,
            epoch,
        })
    }

    /// Records `ev` and fans it out under the subscribers' lock, so subscribers see events in id order.
    pub fn record_and_broadcast(
        &self,
        ev: RevocationEvent,
        now: GoTime,
    ) -> Result<RevocationEvent, RevocationError> {
        let hub = self.hub();
        let rec = self.store.record(ev, now)?;
        hub.broadcast(&rec);
        Ok(rec)
    }

    /// Subscribers now.
    pub fn subscribers(&self) -> usize {
        self.hub().subs.len()
    }

    /// Events dropped for the subscriber `sub` so far.
    pub fn dropped(&self, sub: &Subscription) -> u64 {
        self.hub()
            .subs
            .get(&sub.id)
            .map_or(0, |s| s.dropped.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(jti: &str, sub: &str, node: &str) -> RevocationEvent {
        RevocationEvent {
            jti: jti.into(),
            subject: sub.into(),
            node_id: node.into(),
            ..RevocationEvent::default()
        }
    }

    #[test]
    fn normalize_clamps_and_refuses_as_go() {
        let now = GoTime::unix(1_000_000, 0);
        let day = Duration::from_secs(86_400);
        assert_eq!(
            normalize_revocation_event(ev("", " ", ""), now, day, Duration::ZERO),
            Err(RevocationError::EmptyTarget)
        );
        let mut e = ev(" j ", "", "");
        e.revoked_at = GoTime::unix(2_000_000, 0);
        e.expires_at = GoTime::unix(9_000_000, 0);
        e.reason = " a\u{7}b\nc ".into();
        let n = normalize_revocation_event(e, now, day, Duration::ZERO).unwrap();
        assert_eq!(n.jti, "j");
        assert_eq!(n.reason, "abc");
        assert_eq!(n.revoked_at, now);
        assert_eq!(n.expires_at, now.add_duration(MAX_REVOCATION_TTL));
        let mut old = ev("j", "", "");
        old.expires_at = now;
        assert_eq!(
            normalize_revocation_event(old, now, day, Duration::ZERO),
            Err(RevocationError::Expired)
        );
        assert_eq!(sanitize_reason(&"x".repeat(200)).len(), 128);
    }

    #[test]
    fn store_is_fail_closed_and_snapshots_merge_by_event() {
        let st = RevocationStore::new(2, Duration::ZERO);
        let now = GoTime::unix(1_000, 0);
        let a = st.record(ev("j1", "acct", ""), now).unwrap();
        assert_eq!((a.event_id, a.epoch.len()), (1, 32));
        assert_eq!(
            st.record(ev("j2", "", ""), now),
            Err(RevocationError::StoreFull)
        );
        assert_eq!(st.rejected_full(), 1);
        let b = st.record(ev("j1", "", ""), now).unwrap();
        assert_eq!(b.event_id, 2, "a refused record takes no event id");
        let (snap, latest) = st.snapshot_since(0, now);
        assert_eq!(latest, 2);
        assert_eq!(snap.len(), 2);
        assert_eq!((snap[0].event_id, snap[0].subject.as_str()), (1, "acct"));
        assert_eq!((snap[1].event_id, snap[1].jti.as_str()), (2, "j1"));
        assert_eq!(
            st.snapshot_since(99, now).0.len(),
            2,
            "a stale cursor resets"
        );
        assert!(st.is_revoked("j1", "", "", now));
        assert!(st.is_revoked_at("", "acct", "", GoTime::unix(1_000, 0), now));
        assert!(!st.is_revoked_at("", "acct", "", GoTime::unix(1_001, 0), now));
        let later = now.add_duration(Duration::from_secs(25 * 3600));
        assert_eq!(st.prune(later), 2);
        assert_eq!(st.len(), 0);
    }

    #[tokio::test]
    async fn subscribers_get_events_and_resync_when_slow() {
        let rev = Revocations::new(0, Duration::ZERO);
        let now = GoTime::unix(1_000, 0);
        let mut sub = rev.subscribe(1);
        rev.record_and_broadcast(ev("a", "", ""), now).unwrap();
        rev.record_and_broadcast(ev("b", "", ""), now).unwrap();
        assert_eq!(sub.events.recv().await.unwrap().jti, "a");
        assert!(sub.resync.recv().await.is_some());
        assert_eq!(rev.dropped(&sub), 1);
        drop(sub);
        assert_eq!(rev.subscribers(), 0);
    }
}
