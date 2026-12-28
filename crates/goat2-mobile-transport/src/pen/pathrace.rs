//! Pen 2 `PathRace` candidate deduplication, head-start scheduling, `RelayWinnerCache`,
//! pure race-decision state machine, MagicDNS Quad100 tailnet-only validation, and
//! identity/epoch-bound direct-address caches (`pen/internal/pathrace/pathrace.go`,
//! `pen/internal/magicdns/resolve.go`, the deleted Go phone client's `direct_addrs.go`).

use crate::pen::wire::{close_code, is_allowed_qr_direct_ip, relay_key};
use goat2_pen_proto::relay_roles::{RelayRole, RelayRoles};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_DIRECT_HEAD_START_MS: u64 = 100;
pub const DEFAULT_PRIMARY_HEAD_START_MS: u64 = 150;
pub const DEFAULT_FALLBACK_HEAD_START_MS: u64 = 250;
/// Standby relays' wait for primary relays that neither answer nor fail (the node's `limits.rs` has the same).
pub const STANDBY_PRIMARY_FAILOVER_TIMEOUT: Duration = Duration::from_millis(3500);
pub const MAX_RELAY_WINNERS: usize = 1024;

/// Tailscale Quad100 MagicDNS server (`100.100.100.100:53`).
pub const MAGICDNS_QUAD100_ADDR: SocketAddr =
    SocketAddr::new(IpAddr::V4(Ipv4Addr::new(100, 100, 100, 100)), 53);

/// Returns `true` iff `ip` is strictly inside Tailscale's CGNAT (`100.64.0.0/10`) or ULA
/// (`fd7a:115c:a1e0::/48`) range. Rejects ordinary RFC 1918 LAN addresses (`magicdns/resolve.go`).
pub fn is_tailscale_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, _, _] = v4.octets();
            a == 100 && (64..=127).contains(&b)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// Validate a complete MagicDNS answer from Quad100: rejects the ENTIRE answer if empty or if ANY
/// returned address falls outside Tailscale's ranges (`100.64.0.0/10` or `fd7a:115c:a1e0::/48`).
pub fn validate_magicdns_answer(addrs: &[IpAddr]) -> Option<Vec<IpAddr>> {
    if addrs.is_empty() {
        return None;
    }
    if addrs.iter().all(|&ip| is_tailscale_ip(ip)) {
        Some(addrs.to_vec())
    } else {
        None
    }
}

/// Validate a direct candidate `ip:port` literal. In production (`allow_loopback = false`),
/// only RFC 1918, `100.64.0.0/10`, and `fc00::/7` (non-IPv4-mapped) with port 1..=65535 are allowed.
/// Test harnesses may set `allow_loopback = true` to permit `127.0.0.1` / `::1`.
pub fn validate_direct_socket_addr(raw: &str, allow_loopback: bool) -> Option<SocketAddr> {
    let addr: SocketAddr = raw.parse().ok()?;
    if addr.port() == 0 {
        return None;
    }
    // A zone (scope id) names an interface of one machine, never a route; Go's parseDirectCandidate refuses it too.
    if let SocketAddr::V6(v6) = addr
        && v6.scope_id() != 0
    {
        return None;
    }
    let ip = addr.ip();
    if is_allowed_qr_direct_ip(ip) {
        return Some(addr);
    }
    if allow_loopback && ip.is_loopback() {
        return Some(addr);
    }
    None
}

/// A cached direct candidate another transport's cache handed over (the deleted Go phone client's
/// `DirectAddrCache.SharedHints`): accepted only in its canonical bare `ip:port` form and only when
/// this transport dials it (`pen/conformance-vectors/06-direct-hint-handoff.json`).
pub fn shared_direct_candidate(raw: &str, allow_loopback: bool) -> Option<SocketAddr> {
    validate_direct_socket_addr(raw, allow_loopback).filter(|addr| addr.to_string() == raw)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateKind {
    Direct,
    PrimaryRelay,
    SecondaryRelay,
    Fallback,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaceCandidate {
    pub url: String,
    pub kind: CandidateKind,
    /// A standby relay waits for every primary relay of the race, whoever named it.
    pub role: RelayRole,
}

/// Deduplicate direct, saved relay, and fallback relay candidates matching `pathrace.OpenPathsFallback`:
/// - Direct candidates deduplicated by exact URL and always come first.
/// - Relays and fallbacks deduplicated by `relay_key` (`RelayOrigin`), never duplicating a direct URL.
/// - Relay-free pairings (`relays` empty) stay strictly relay-free (`fallback` is NOT injected!).
pub fn plan_candidates(
    direct: &[String],
    relays: &[String],
    fallback: &[String],
) -> Vec<RaceCandidate> {
    plan_with_roles(direct, relays, fallback, &RelayRoles::default())
}

/// [plan_candidates] with the standby relays of `roles` told apart. The first relay that is not standby is the
/// [CandidateKind::PrimaryRelay].
pub fn plan_with_roles(
    direct: &[String],
    relays: &[String],
    fallback: &[String],
    roles: &RelayRoles,
) -> Vec<RaceCandidate> {
    let mut is_direct = HashSet::new();
    let mut out = Vec::new();
    for u in direct {
        if is_direct.insert(u.clone()) {
            out.push(RaceCandidate {
                url: u.clone(),
                kind: CandidateKind::Direct,
                role: RelayRole::Primary,
            });
        }
    }
    let mut relay_taken = HashSet::new();
    let mut saved_relays = Vec::new();
    for u in relays {
        if is_direct.contains(u) {
            continue;
        }
        let k = relay_key(u);
        if relay_taken.insert(k) {
            saved_relays.push(u.clone());
        }
    }
    let mut first = true;
    for u in &saved_relays {
        let role = roles.role(u);
        out.push(RaceCandidate {
            url: u.clone(),
            kind: if role == RelayRole::Primary && std::mem::take(&mut first) {
                CandidateKind::PrimaryRelay
            } else {
                CandidateKind::SecondaryRelay
            },
            role,
        });
    }
    // Fallback relays only join when at least one saved relay exists (relay-free stays relay-free).
    if !saved_relays.is_empty() {
        for u in fallback {
            if is_direct.contains(u) {
                continue;
            }
            let k = relay_key(u);
            if relay_taken.insert(k) {
                out.push(RaceCandidate {
                    url: u.clone(),
                    kind: CandidateKind::Fallback,
                    role: roles.role(u),
                });
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RaceSchedule {
    pub direct_start_ms: u64,
    pub primary_relay_start_ms: u64,
    pub secondary_relay_start_ms: u64,
    pub fallback_start_ms: u64,
}

/// Compute nominal staggered dial start times matching `pen/internal/pathrace/pathrace.go:249-393`.
pub fn compute_schedule(
    relay_won_last: bool,
    has_direct: bool,
    relay_count: usize,
    has_fallback: bool,
) -> RaceSchedule {
    let head_start = if has_direct && !relay_won_last {
        DEFAULT_DIRECT_HEAD_START_MS
    } else {
        0
    };
    let primary_start = head_start;
    let secondary_start = if relay_count > 1 {
        head_start + DEFAULT_PRIMARY_HEAD_START_MS
    } else {
        head_start
    };
    let fallback_start = if has_fallback && relay_count > 0 {
        head_start + DEFAULT_FALLBACK_HEAD_START_MS
    } else {
        0
    };
    RaceSchedule {
        direct_start_ms: 0,
        primary_relay_start_ms: primary_start,
        secondary_relay_start_ms: secondary_start,
        fallback_start_ms: fallback_start,
    }
}

/// The process's network path generation: [forget_paths] moves it, and every [RelayWinnerCache] forgets its winners the
/// next time it is read after a move.
static PATH_GENERATION: AtomicU64 = AtomicU64::new(0);

/// The current network path generation.
pub fn path_generation() -> u64 {
    PATH_GENERATION.load(Ordering::Acquire)
}

/// After a network path change (a VPN or Tailscale coming up, Wi-Fi to cellular): every relay winner of the process and
/// every resolved MagicDNS name is forgotten, so the next dial to every node gives its direct candidates their head start
/// again and resolves names on the new path (the deleted Go phone client's `ForgetRelayWinners`, which cleared
/// `pathrace`'s process set and `magicNames`). Rust keeps one winner set per service; the generation reaches them all.
pub fn forget_paths() {
    PATH_GENERATION.fetch_add(1, Ordering::AcqRel);
    crate::pen::magicnames::magic_names().clear();
}

/// Bounded cache of nodes whose last race with direct candidates was won by a relay
/// (`pen/internal/pathrace/pathrace.go:122-176`). Emptied by [Self::forget_all] and by every [forget_paths].
#[derive(Debug, Default, Clone)]
pub struct RelayWinnerCache {
    inner: Arc<Mutex<RelayWinnerInner>>,
}

#[derive(Debug, Default)]
struct RelayWinnerInner {
    set: HashSet<String>,
    order: VecDeque<String>,
    /// The path generation these winners belong to.
    generation: u64,
}

impl RelayWinnerInner {
    fn note(&mut self, node_id: &str, relay_won: bool) {
        if !relay_won {
            if self.set.remove(node_id) {
                self.order.retain(|id| id != node_id);
            }
            return;
        }
        if self.set.contains(node_id) {
            return;
        }
        while self.set.len() >= MAX_RELAY_WINNERS {
            if let Some(evicted) = self.order.pop_front() {
                self.set.remove(&evicted);
            } else {
                break;
            }
        }
        self.set.insert(node_id.to_owned());
        self.order.push_back(node_id.to_owned());
    }

    /// Drops winners of an earlier network path.
    fn on_current_path(&mut self) -> &mut Self {
        let now = path_generation();
        if self.generation != now {
            self.set.clear();
            self.order.clear();
            self.generation = now;
        }
        self
    }
}

impl RelayWinnerCache {
    pub fn new() -> Self {
        let cache = Self::default();
        cache.lock().generation = path_generation();
        cache
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RelayWinnerInner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn relay_won_last(&self, node_id: &str) -> bool {
        self.lock().on_current_path().set.contains(node_id)
    }

    pub fn note_winner(&self, node_id: &str, relay_won: bool) {
        self.lock().on_current_path().note(node_id, relay_won);
    }

    /// [Self::note_winner] for a race that started under the network path `generation`, checked under the cache's lock: a
    /// race of an earlier path never records its winner into the new path's set, nor erases a newer winner. A forget that
    /// moves the generation after this write drops it with the rest at the next read.
    pub fn note_winner_at(&self, node_id: &str, relay_won: bool, generation: u64) {
        let mut lock = self.lock();
        let inner = lock.on_current_path();
        if inner.generation == generation {
            inner.note(node_id, relay_won);
        }
    }

    pub fn forget_node(&self, node_id: &str) {
        let mut lock = self.lock();
        let guard = lock.on_current_path();
        if guard.set.remove(node_id) {
            guard.order.retain(|id| id != node_id);
        }
    }

    pub fn forget_all(&self) {
        let mut guard = self.lock();
        guard.set.clear();
        guard.order.clear();
    }

    /// Returns a detached read-only snapshot so background refresh races reuse relay-winner
    /// history without ever mutating the live cache after a concurrent roaming/unpair `forget`.
    pub fn snapshot(&self) -> Self {
        let mut lock = self.lock();
        let guard = lock.on_current_path();
        Self {
            inner: Arc::new(Mutex::new(RelayWinnerInner {
                set: guard.set.clone(),
                order: guard.order.clone(),
                generation: guard.generation,
            })),
        }
    }
}

/// Identity- and epoch-bound direct-address cache (ported from the deleted Go phone client's `direct_addrs.go`).
/// Keyed by `(node_id, noise_pub)` with a monotonic unpair/clear epoch so stale async writes after
/// unpairing a machine are silently dropped.
#[derive(Debug, Default)]
pub struct DirectAddrCache {
    inner: Mutex<DirectAddrCacheInner>,
}

#[derive(Debug, Default)]
struct DirectAddrCacheInner {
    global_epoch: u64,
    node_epochs: HashMap<String, u64>,
    entries: HashMap<String, AddressEntry>,
    last_ask: HashMap<String, Instant>,
}

#[derive(Debug)]
struct AddressEntry {
    key: [u8; 32],
    at: Instant,
    relays_at: Instant,
    direct: Vec<String>,
    relays: Vec<String>,
}

const CACHE_NODES: usize = 256;
const ASK_GAP: Duration = Duration::from_secs(30);
const REFRESH_AGE: Duration = Duration::from_secs(86400);
const CACHE_TTL: Duration = Duration::from_secs(7 * 86400);

impl DirectAddrCacheInner {
    fn epoch(&self, node: &str) -> (u64, u64) {
        (
            self.global_epoch,
            self.node_epochs.get(node).copied().unwrap_or(0),
        )
    }
}

impl DirectAddrCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current_epoch(&self, node: &str) -> (u64, u64) {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .epoch(node)
    }

    // A concurrent lookup may publish a newer answer while this race is running.
    // Only discard candidates that actually participated in the lost race.
    pub(crate) fn drop_raced(
        &self,
        node: &str,
        key: [u8; 32],
        started: Instant,
        urls: &[String],
        generation: u64,
    ) {
        let Ok(mut g) = self.inner.lock() else { return };
        // A race of an earlier network path drops nothing (checked under the lock every write here takes).
        if path_generation() != generation {
            return;
        }
        if let Some(entry) = g.entries.get_mut(node)
            && entry.key == key
            && entry.at <= started
            && entry.direct.iter().any(|a| {
                a.parse()
                    .is_ok_and(|addr| urls.contains(&direct_ws_url(addr, node)))
            })
        {
            entry.direct.clear();
            if entry.relays.is_empty() {
                g.entries.remove(node);
            }
        }
    }

    // Each ask has a 10s deadline, shorter than the per-node minimum gap.
    pub(crate) fn begin_refresh(
        &self,
        node: &str,
        key: [u8; 32],
        epoch: (u64, u64),
        direct: bool,
        generation: u64,
    ) -> bool {
        let Ok(mut g) = self.inner.lock() else {
            return false;
        };
        if g.epoch(node) != epoch || path_generation() != generation {
            return false;
        }
        if direct
            && g.entries
                .get(node)
                .is_some_and(|e| e.key == key && e.at.elapsed() < REFRESH_AGE)
        {
            return false;
        }
        g.last_ask.retain(|_, t| t.elapsed() < ASK_GAP);
        if g.last_ask.len() >= 4 * CACHE_NODES || g.last_ask.contains_key(node) {
            return false;
        }
        g.last_ask.insert(node.to_owned(), Instant::now());
        true
    }

    pub(crate) fn store_if_current(
        &self,
        node: &str,
        key: [u8; 32],
        epoch: (u64, u64),
        direct: Vec<String>,
        relays: Vec<String>,
        generation: u64,
    ) -> bool {
        let Ok(mut g) = self.inner.lock() else {
            return false;
        };
        if g.epoch(node) != epoch || path_generation() != generation {
            return false;
        }
        let old = g.entries.remove(node);
        let now = Instant::now();
        let (relays, relays_at) = match old {
            Some(e) if relays.is_empty() && e.key == key && e.relays_at.elapsed() < CACHE_TTL => {
                (e.relays, e.relays_at)
            }
            _ => (relays, now),
        };
        if direct.is_empty() && relays.is_empty() {
            return true;
        }
        if g.entries.len() >= CACHE_NODES
            && let Some(oldest) = g
                .entries
                .iter()
                .min_by_key(|(_, e)| e.at)
                .map(|(k, _)| k.clone())
        {
            g.entries.remove(&oldest);
        }
        g.entries.insert(
            node.to_owned(),
            AddressEntry {
                key,
                at: now,
                relays_at,
                direct,
                relays,
            },
        );
        true
    }

    pub fn hints(&self, node: &str, key: [u8; 32]) -> (Vec<String>, Vec<String>) {
        let Ok(g) = self.inner.lock() else {
            return Default::default();
        };
        g.entries
            .get(node)
            .filter(|e| e.key == key && e.at.elapsed() < CACHE_TTL)
            .map(|e| {
                let relays = if e.relays_at.elapsed() < CACHE_TTL {
                    e.relays.clone()
                } else {
                    Vec::new()
                };
                (e.direct.clone(), relays)
            })
            .unwrap_or_default()
    }

    pub fn forget_node(&self, node: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if g.node_epochs.len() >= 4 * CACHE_NODES {
            g.global_epoch = g.global_epoch.wrapping_add(1);
            g.node_epochs.clear();
        }
        let e = g.node_epochs.entry(node.to_owned()).or_insert(0);
        *e = e.wrapping_add(1);
        g.entries.remove(node);
        g.last_ask.remove(node);
    }

    pub fn clear_all(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.global_epoch = g.global_epoch.wrapping_add(1);
        g.node_epochs.clear();
        g.entries.clear();
        g.last_ask.clear();
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    #[test]
    fn direct_cache_retains_256_nodes_and_evicts_one_at_capacity() {
        let cache = DirectAddrCache::new();
        let key = [42; 32];
        let count = || {
            (0..257)
                .filter(|n| !cache.hints(&n.to_string(), key).0.is_empty())
                .count()
        };
        for i in 0..=256 {
            let id = i.to_string();
            assert!(cache.store_if_current(
                &id,
                key,
                cache.current_epoch(&id),
                vec!["10.0.0.2:42".into()],
                vec![],
                path_generation(),
            ));
            if i == 255 {
                assert_eq!(count(), 256);
            }
        }
        assert_eq!(count(), 256);
        assert_eq!(cache.hints("256", key).0, ["10.0.0.2:42"]);
    }

    #[test]
    fn refresh_shares_winner_history_and_forgets() {
        let dial = RelayWinnerCache::new();
        let refresh = dial.clone();
        dial.note_winner("node", true);
        assert!(refresh.relay_won_last("node"));
        dial.forget_node("node");
        assert!(!refresh.relay_won_last("node"));
    }

    #[test]
    fn a_late_relay_win_keeps_newer_unraced_addresses() {
        let cache = DirectAddrCache::new();
        let key = [7; 32];
        let epoch = cache.current_epoch("n");
        let address = "10.0.0.2:42".to_owned();
        assert!(cache.begin_refresh("n", key, epoch, false, path_generation()));
        assert!(cache.store_if_current(
            "n",
            key,
            epoch,
            vec![address.clone()],
            vec![],
            path_generation()
        ));
        assert!(!cache.begin_refresh("n", key, epoch, false, path_generation()));
        cache.drop_raced(
            "n",
            key,
            Instant::now(),
            &["ws://10.0.0.1:42/v1/client/n".into()],
            path_generation(),
        );
        assert_eq!(cache.hints("n", key).0, [address]);
        cache.drop_raced(
            "n",
            key,
            Instant::now(),
            &["ws://10.0.0.2:42/v1/client/n".into()],
            path_generation(),
        );
        assert!(cache.hints("n", key).0.is_empty());
    }

    #[test]
    fn an_address_only_answer_preserves_learned_relays_for_the_same_key() {
        let cache = DirectAddrCache::new();
        let epoch = cache.current_epoch("n");
        let relay = "https://relay.example".to_owned();
        let update = |key| {
            cache.store_if_current(
                "n",
                key,
                epoch,
                vec!["10.0.0.2:42".into()],
                vec![],
                path_generation(),
            )
        };
        assert!(cache.store_if_current(
            "n",
            [7; 32],
            epoch,
            vec![],
            vec![relay.clone()],
            path_generation()
        ));
        let relay_time = || {
            cache
                .inner
                .lock()
                .expect("cache")
                .entries
                .get("n")
                .expect("entry")
                .relays_at
        };
        let initial = relay_time();
        assert!(update([7; 32]));
        assert_eq!(relay_time(), initial);
        assert_eq!(cache.hints("n", [7; 32]).1, [relay]);
        assert!(update([8; 32]));
        assert!(cache.hints("n", [8; 32]).1.is_empty());
    }

    #[test]
    fn unpair_and_reset_fence_delayed_answers() {
        let cache = DirectAddrCache::new();
        let key = [7; 32];
        let put = |epoch| {
            cache.store_if_current(
                "n",
                key,
                epoch,
                vec!["10.0.0.1:42".into()],
                vec![],
                path_generation(),
            )
        };
        let first = cache.current_epoch("n");
        assert!(cache.begin_refresh("n", key, first, false, path_generation()));
        assert!(!cache.begin_refresh("n", key, first, false, path_generation()));
        cache.forget_node("n");
        assert!(!put(first));
        let second = cache.current_epoch("n");
        assert!(put(second));
        assert!(cache.hints("n", [8; 32]).0.is_empty());
        assert_eq!(cache.hints("n", key).0.len(), 1);
        cache.clear_all();
        assert!(!put(second));
        assert!(cache.hints("n", key).0.is_empty());
    }
}

/// Pure deterministic race transition events & evaluator matching `pathrace.OpenPathsFallback`
/// (verified against `pen/conformance-vectors/04-pathrace-selection.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RaceEvent {
    DirectWin,
    RelayWin,
    DirectClose { code: u16 },
    RelayClose { code: u16 },
    ExplainedRefusal { on_direct: bool, reason: String },
    BadMessage2,
    DirectConfirmFail,
    CancelBeforeConfirm,
    CancelAfterConfirm,
    ForgetNode,
    ForgetAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RaceOutcome {
    Continue,
    Direct,
    Relay,
    Refused,
    RetryRelayOnly,
    Canceled,
}

/// Reports whether a relay close code is the node's own refusal (`4401` or far-side `4400`, never `ErrBadMessage2`).
pub fn is_node_refusal_code(code: u16, is_bad_message2: bool) -> bool {
    !is_bad_message2 && (code == close_code::NOT_ADMITTED || code == close_code::CRYPTO)
}

/// Evaluate a deterministic sequence of race events and return `(outcome, relay_won_last, aborted_immediately)`.
pub fn evaluate_race_events(
    initial_relay_won_last: bool,
    events: &[RaceEvent],
) -> (RaceOutcome, bool, bool) {
    let mut relay_won_last = initial_relay_won_last;
    let mut outcome = RaceOutcome::Continue;
    let mut aborted = false;

    for ev in events {
        match ev {
            RaceEvent::ForgetNode | RaceEvent::ForgetAll => {
                relay_won_last = false;
            }
            RaceEvent::DirectWin => {
                relay_won_last = false;
                outcome = RaceOutcome::Direct;
            }
            RaceEvent::RelayWin => {
                relay_won_last = true;
                outcome = RaceOutcome::Relay;
            }
            RaceEvent::DirectClose { .. } => {
                // Unauthenticated close on a direct path NEVER aborts the race.
            }
            RaceEvent::RelayClose { code } => {
                if is_node_refusal_code(*code, false) {
                    outcome = RaceOutcome::Refused;
                    aborted = true;
                    break;
                }
            }
            RaceEvent::ExplainedRefusal { .. } => {
                // Verified message 2 refusal aborts the race on ANY path (including direct).
                outcome = RaceOutcome::Refused;
                aborted = true;
                break;
            }
            RaceEvent::BadMessage2 => {
                // Relay may have forged message 2; race continues.
            }
            RaceEvent::DirectConfirmFail => {
                outcome = RaceOutcome::RetryRelayOnly;
            }
            RaceEvent::CancelBeforeConfirm | RaceEvent::CancelAfterConfirm => {
                // Cancellation never mutates relay_won_last.
                outcome = RaceOutcome::Canceled;
                aborted = true;
                break;
            }
        }
    }
    (outcome, relay_won_last, aborted)
}

/// Helper to build a direct WebSocket URL `ws://<validated_ip:port>/v1/client/<nodeId>`.
pub fn direct_ws_url(addr: SocketAddr, node_id: &str) -> String {
    format!("ws://{addr}/v1/client/{node_id}")
}

/// Default head-start durations as `std::time::Duration`.
pub const fn direct_head_start() -> Duration {
    Duration::from_millis(DEFAULT_DIRECT_HEAD_START_MS)
}
pub const fn primary_head_start() -> Duration {
    Duration::from_millis(DEFAULT_PRIMARY_HEAD_START_MS)
}
pub const fn fallback_head_start() -> Duration {
    Duration::from_millis(DEFAULT_FALLBACK_HEAD_START_MS)
}

/// Keep unused `BTreeMap` / `Ipv6Addr` imports clean if needed later.
#[allow(dead_code)]
fn _type_anchor(_: Option<BTreeMap<String, Ipv6Addr>>) {}
