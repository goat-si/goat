//! Pen 2 `PathRace` candidate deduplication, head-start scheduling, `RelayWinnerCache`,
//! pure race-decision state machine, MagicDNS Quad100 tailnet-only validation, and
//! identity/epoch-bound direct-address caches (`pen/internal/pathrace/pathrace.go`,
//! `pen/internal/magicdns/resolve.go`, `pen/mobile/direct_addrs.go`).

use crate::pen::wire::{close_code, is_allowed_qr_direct_ip, relay_key};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;
use std::time::Duration;

pub const DEFAULT_DIRECT_HEAD_START_MS: u64 = 100;
pub const DEFAULT_PRIMARY_HEAD_START_MS: u64 = 150;
pub const DEFAULT_FALLBACK_HEAD_START_MS: u64 = 250;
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
    let ip = addr.ip();
    if is_allowed_qr_direct_ip(ip) {
        return Some(addr);
    }
    if allow_loopback && ip.is_loopback() {
        return Some(addr);
    }
    None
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
    let mut is_direct = HashSet::new();
    let mut out = Vec::new();
    for u in direct {
        if is_direct.insert(u.clone()) {
            out.push(RaceCandidate {
                url: u.clone(),
                kind: CandidateKind::Direct,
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
    for (idx, u) in saved_relays.iter().enumerate() {
        out.push(RaceCandidate {
            url: u.clone(),
            kind: if idx == 0 {
                CandidateKind::PrimaryRelay
            } else {
                CandidateKind::SecondaryRelay
            },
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

/// Process-lifetime bounded cache of nodes whose last race with direct candidates was won by a relay
/// (`pen/internal/pathrace/pathrace.go:122-176`).
#[derive(Debug, Default)]
pub struct RelayWinnerCache {
    inner: Mutex<RelayWinnerInner>,
}

#[derive(Debug, Default)]
struct RelayWinnerInner {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl RelayWinnerCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn relay_won_last(&self, node_id: &str) -> bool {
        self.inner
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .set
            .contains(node_id)
    }

    pub fn note_winner(&self, node_id: &str, relay_won: bool) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if !relay_won {
            if guard.set.remove(node_id) {
                guard.order.retain(|id| id != node_id);
            }
            return;
        }
        if guard.set.contains(node_id) {
            return;
        }
        while guard.set.len() >= MAX_RELAY_WINNERS {
            if let Some(evicted) = guard.order.pop_front() {
                guard.set.remove(&evicted);
            } else {
                break;
            }
        }
        guard.set.insert(node_id.to_owned());
        guard.order.push_back(node_id.to_owned());
    }

    pub fn forget_node(&self, node_id: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.set.remove(node_id) {
            guard.order.retain(|id| id != node_id);
        }
    }

    pub fn forget_all(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        guard.set.clear();
        guard.order.clear();
    }
}

/// Identity- and epoch-bound direct-address cache (`pen/mobile/direct_addrs.go:403-515`).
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
    entries: HashMap<(String, [u8; 32]), BTreeSet<String>>,
}

impl DirectAddrCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn current_epoch(&self, node_id: &str) -> (u64, u64) {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        (g.global_epoch, g.node_epochs.get(node_id).copied().unwrap_or(0))
    }

    pub fn store_if_current(
        &self,
        node_id: &str,
        noise_pub: [u8; 32],
        expected_epochs: (u64, u64),
        addrs: Vec<String>,
        allow_loopback: bool,
    ) -> bool {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let cur_node_epoch = g.node_epochs.get(node_id).copied().unwrap_or(0);
        if g.global_epoch != expected_epochs.0 || cur_node_epoch != expected_epochs.1 {
            return false;
        }
        let validated: BTreeSet<String> = addrs
            .into_iter()
            .filter_map(|a| validate_direct_socket_addr(&a, allow_loopback).map(|s| s.to_string()))
            .take(16)
            .collect();
        g.entries.insert((node_id.to_owned(), noise_pub), validated);
        true
    }

    pub fn get(&self, node_id: &str, noise_pub: [u8; 32]) -> Vec<String> {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.entries
            .get(&(node_id.to_owned(), noise_pub))
            .map(|s| s.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn forget_node(&self, node_id: &str) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let e = g.node_epochs.entry(node_id.to_owned()).or_insert(0);
        *e = e.saturating_add(1);
        g.entries.retain(|(id, _), _| id != node_id);
    }

    pub fn clear_all(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.global_epoch = g.global_epoch.saturating_add(1);
        g.node_epochs.clear();
        g.entries.clear();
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
