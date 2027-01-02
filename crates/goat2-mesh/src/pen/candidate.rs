//! Direct P2P / LAN / Tailscale candidate classification, scoring, bounded parallel probe race
//! planning, and structured direct-path failure diagnostics (Issue #7114).
//!
//! Shared across `goat2-mesh` (`pen/invite.rs`, `link.rs`) and `goat2-host-mesh` (`pen_dial.rs`,
//! `pen_links/`). Guarantees that reachable LAN and Tailscale (`100.64.0.0/10`,
//! `fd7a:115c:a1e0::/48`) direct candidates always rank strictly ahead of relay candidates, while
//! exposing low-cardinality failure counters explaining why a peer fell back to relay
//! (`directConnections: 0`).

use std::collections::HashSet;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::{Notify, Semaphore};
use tokio::task::JoinSet;

use super::dial::DirectClass;

/// Default maximum concurrent direct-path probes allowed in one bounded parallel race.
pub const DEFAULT_MAX_PARALLEL_DIRECT: usize = 4;

/// Default direct head-start window before relay fallback candidates enter a race, ensuring
/// direct LAN/Tailscale probes are not starved by relay connections.
pub const DEFAULT_DIRECT_HEAD_START: Duration = Duration::from_millis(250);

/// 100.64.0.0/10: Tailscale's IPv4 range (RFC 6598 shared address space).
pub fn is_tailscale_ipv4(ip: &Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (b & 0xc0) == 64
}

/// fd7a:115c:a1e0::/48: Tailscale's IPv6 range.
pub fn is_tailscale_ipv6(ip: &Ipv6Addr) -> bool {
    let s = ip.segments();
    s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
}

/// Classify a direct IP address into LAN, Tailscale, or Other.
pub fn classify_direct_ip(ip: IpAddr) -> DirectClass {
    let ip = match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    };
    match ip {
        IpAddr::V4(v4) => {
            if is_tailscale_ipv4(&v4) {
                DirectClass::Tailscale
            } else if v4.is_private() || v4.is_link_local() || v4.is_loopback() {
                DirectClass::Lan
            } else {
                DirectClass::Other
            }
        }
        IpAddr::V6(v6) => {
            if is_tailscale_ipv6(&v6) {
                DirectClass::Tailscale
            } else if v6.is_unique_local() || v6.is_unicast_link_local() || v6.is_loopback() {
                DirectClass::Lan
            } else {
                DirectClass::Other
            }
        }
    }
}

/// Whether `addr` is a dialable direct candidate (non-zero port, no unspecified/multicast,
/// no link-local unicast, no IPv6 zone/IPv4-mapped form; loopback only when `allow_loopback`).
pub fn is_dialable_direct_addr(addr: &SocketAddr, allow_loopback: bool) -> bool {
    if addr.port() == 0 {
        return false;
    }
    if let SocketAddr::V6(v6) = addr
        && (v6.scope_id() != 0 || v6.ip().to_ipv4_mapped().is_some())
    {
        return false;
    }
    let ip = addr.ip();
    if ip.is_loopback() {
        return allow_loopback;
    }
    let link_local = match ip {
        IpAddr::V4(v4) => v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_unicast_link_local(),
    };
    !ip.is_unspecified() && !link_local && !ip.is_multicast()
}

/// Ordered candidate tier. Lower enum variant = strictly higher priority.
/// Every direct tier strictly precedes [`CandidateTier::Relay`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CandidateTier {
    /// RFC 1918 / ULA / loopback IPv4 on local network.
    DirectLanV4,
    /// Tailscale `100.64.0.0/10` IPv4.
    DirectTailscaleV4,
    /// Local network IPv6 (`fc00::/7`).
    DirectLanV6,
    /// Tailscale `fd7a:115c:a1e0::/48` IPv6.
    DirectTailscaleV6,
    /// Any other reachable direct socket address (e.g. direct public IP).
    DirectOther,
    /// Relay fallback path (always strictly after direct candidates).
    Relay,
}

impl CandidateTier {
    pub fn is_direct(self) -> bool {
        !matches!(self, Self::Relay)
    }

    pub fn from_direct_addr(addr: SocketAddr) -> Self {
        match addr.ip() {
            IpAddr::V4(v4) if is_tailscale_ipv4(&v4) => Self::DirectTailscaleV4,
            IpAddr::V4(v4) if v4.is_private() || v4.is_loopback() || v4.is_link_local() => {
                Self::DirectLanV4
            }
            IpAddr::V6(v6) if is_tailscale_ipv6(&v6) => Self::DirectTailscaleV6,
            IpAddr::V6(v6)
                if v6.is_unique_local() || v6.is_loopback() || v6.is_unicast_link_local() =>
            {
                Self::DirectLanV6
            }
            _ => Self::DirectOther,
        }
    }
}

/// One dialable endpoint (either direct socket address or relay URL) with optional observed RTT
/// and recent failure penalty.
#[derive(Debug, Clone, PartialEq)]
pub struct DialCandidate {
    pub endpoint: String,
    pub tier: CandidateTier,
    pub ewma_rtt_ms: Option<f64>,
    pub recent_failures: u32,
}

impl DialCandidate {
    /// Parse a direct `ip:port` or `ws://ip:port` address into a direct [`DialCandidate`].
    pub fn direct(raw: &str, allow_loopback: bool) -> Option<Self> {
        let stripped = raw.trim().strip_prefix("ws://").unwrap_or(raw.trim());
        let addr: SocketAddr = stripped.parse().ok()?;
        if addr.to_string() != stripped || !is_dialable_direct_addr(&addr, allow_loopback) {
            return None;
        }
        Some(Self {
            endpoint: format!("ws://{addr}"),
            tier: CandidateTier::from_direct_addr(addr),
            ewma_rtt_ms: None,
            recent_failures: 0,
        })
    }

    /// Construct a relay fallback candidate.
    pub fn relay(url: impl Into<String>) -> Self {
        Self {
            endpoint: url.into(),
            tier: CandidateTier::Relay,
            ewma_rtt_ms: None,
            recent_failures: 0,
        }
    }
}

/// Deduplicates and ranks dial candidates so direct LAN / Tailscale (`100.64.0.0/10`) / direct
/// reachable addresses ALWAYS precede relay endpoints. Within the same tier, fewer recent
/// failures and lower observed EWMA RTT win.
pub fn rank_dial_candidates(candidates: &[DialCandidate]) -> Vec<DialCandidate> {
    let mut seen = HashSet::with_capacity(candidates.len());
    let mut out: Vec<(usize, DialCandidate)> = Vec::with_capacity(candidates.len());
    for (idx, c) in candidates.iter().enumerate() {
        let key = c.endpoint.trim().to_ascii_lowercase();
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        out.push((idx, c.clone()));
    }
    out.sort_by(|(idx_a, a), (idx_b, b)| {
        a.tier
            .cmp(&b.tier)
            .then_with(|| a.recent_failures.cmp(&b.recent_failures))
            .then_with(|| {
                let ra = a.ewma_rtt_ms.unwrap_or(f64::INFINITY);
                let rb = b.ewma_rtt_ms.unwrap_or(f64::INFINITY);
                ra.total_cmp(&rb)
            })
            .then_with(|| idx_a.cmp(idx_b))
    });
    out.into_iter().map(|(_, c)| c).collect()
}

/// Policy for bounded parallel direct-vs-relay probing without starving direct candidates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeRacePolicy {
    /// Maximum number of direct probes launched concurrently in wave 0.
    pub max_parallel_direct: usize,
    /// Head-start granted to direct probes before relay candidates start.
    pub direct_head_start: Duration,
    /// Stagger between subsequent direct waves when there are more direct candidates than
    /// `max_parallel_direct`.
    pub direct_wave_stagger: Duration,
}

impl Default for ProbeRacePolicy {
    fn default() -> Self {
        Self {
            max_parallel_direct: DEFAULT_MAX_PARALLEL_DIRECT,
            direct_head_start: DEFAULT_DIRECT_HEAD_START,
            direct_wave_stagger: Duration::from_millis(75),
        }
    }
}

/// One scheduled probe entry in a [`ProbeRacePlan`].
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledProbe {
    pub candidate: DialCandidate,
    pub delay: Duration,
    pub wave: usize,
}

/// Bounded parallel probe schedule guaranteeing wave-0 direct probes launch immediately and
/// relay probes wait at least `direct_head_start` whenever any direct candidate exists.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeRacePlan {
    pub probes: Vec<ScheduledProbe>,
    pub direct_count: usize,
    pub relay_count: usize,
    pub max_parallel_direct: usize,
}

/// Build a bounded parallel race schedule from raw candidate inputs.
pub fn plan_probe_race(candidates: &[DialCandidate], policy: ProbeRacePolicy) -> ProbeRacePlan {
    let ranked = rank_dial_candidates(candidates);
    let max_parallel = policy.max_parallel_direct.max(1);
    let direct_count = ranked.iter().filter(|c| c.tier.is_direct()).count();
    let relay_count = ranked.len().saturating_sub(direct_count);
    let relay_delay = if direct_count > 0 {
        policy.direct_head_start
    } else {
        Duration::ZERO
    };

    let mut probes = Vec::with_capacity(ranked.len());
    let best_direct_tier = ranked.iter().find(|c| c.tier.is_direct()).map(|c| c.tier);
    let mut direct_seen = 0usize;
    let mut relay_seen = 0usize;
    for candidate in ranked {
        if candidate.tier.is_direct() {
            let wave = direct_seen / max_parallel;
            let tier_step = usize::from(best_direct_tier != Some(candidate.tier));
            let stagger_step = wave.max(tier_step);
            let delay = policy
                .direct_wave_stagger
                .saturating_mul(u32::try_from(stagger_step).unwrap_or(u32::MAX));
            direct_seen += 1;
            probes.push(ScheduledProbe {
                candidate,
                delay,
                wave,
            });
        } else {
            let wave = direct_count.div_ceil(max_parallel) + relay_seen;
            let delay = relay_delay;
            relay_seen += 1;
            probes.push(ScheduledProbe {
                candidate,
                delay,
                wave,
            });
        }
    }

    ProbeRacePlan {
        probes,
        direct_count,
        relay_count,
        max_parallel_direct: max_parallel,
    }
}

/// Execute a [`ProbeRacePlan`] with bounded direct concurrency (`max_parallel_direct`),
/// direct-before-relay head start (releasing relays early if every direct probe fails), immediate
/// cancellation of all losing/unstarted probes on the first winner, and structured
/// [`DirectFailureDiagnostics`] across all direct attempts.
pub async fn execute_probe_race<T, F, Fut>(
    plan: ProbeRacePlan,
    probe: F,
) -> (Option<(DialCandidate, T)>, DirectFailureDiagnostics)
where
    T: Send + 'static,
    F: Fn(DialCandidate) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<T, DirectFailureReason>> + Send + 'static,
{
    let mut diagnostics = DirectFailureDiagnostics::default();
    if plan.probes.is_empty() {
        return (None, diagnostics);
    }
    let probe = Arc::new(probe);
    let direct_sem = Arc::new(Semaphore::new(plan.max_parallel_direct.max(1)));
    let direct_remaining = Arc::new(AtomicUsize::new(plan.direct_count));
    let direct_done = Arc::new(Notify::new());
    let direct_fail_wake = Arc::new(Notify::new());
    if plan.direct_count == 0 {
        direct_done.notify_waiters();
    }

    let mut set: JoinSet<(DialCandidate, Result<T, DirectFailureReason>)> = JoinSet::new();
    for scheduled in plan.probes {
        let probe = Arc::clone(&probe);
        let direct_sem = Arc::clone(&direct_sem);
        let direct_remaining = Arc::clone(&direct_remaining);
        let direct_done = Arc::clone(&direct_done);
        let direct_fail_wake = Arc::clone(&direct_fail_wake);
        set.spawn(async move {
            let is_direct = scheduled.candidate.tier.is_direct();
            if is_direct {
                if !scheduled.delay.is_zero() {
                    tokio::select! {
                        () = tokio::time::sleep(scheduled.delay) => {}
                        () = direct_fail_wake.notified() => {}
                    }
                }
                let _permit = match direct_sem.acquire_owned().await {
                    Ok(permit) => permit,
                    Err(_) => {
                        return (scheduled.candidate, Err(DirectFailureReason::NodeBusy));
                    }
                };
                let res = probe(scheduled.candidate.clone()).await;
                if res.is_err() {
                    direct_fail_wake.notify_one();
                    if direct_remaining.fetch_sub(1, Ordering::AcqRel) == 1 {
                        direct_done.notify_waiters();
                    }
                }
                (scheduled.candidate, res)
            } else {
                if !scheduled.delay.is_zero() && direct_remaining.load(Ordering::Acquire) > 0 {
                    let notified = direct_done.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if direct_remaining.load(Ordering::Acquire) > 0 {
                        tokio::select! {
                            biased;
                            () = notified => {}
                            () = tokio::time::sleep(scheduled.delay) => {}
                        }
                    }
                }
                let res = probe(scheduled.candidate.clone()).await;
                (scheduled.candidate, res)
            }
        });
    }

    let mut winner: Option<(DialCandidate, T)> = None;
    while let Some(joined) = set.join_next().await {
        let Ok((candidate, outcome)) = joined else {
            continue;
        };
        let is_direct = candidate.tier.is_direct();
        match outcome {
            Ok(value) => {
                if is_direct {
                    diagnostics.record_success();
                }
                winner = Some((candidate, value));
                set.abort_all();
                break;
            }
            Err(reason) => {
                if is_direct {
                    diagnostics.record_failure(reason);
                }
            }
        }
    }
    (winner, diagnostics)
}

/// Outcome of racing a real direct open future against an optional staggered fallback future.
pub struct DirectFallbackRaceOutcome<C> {
    pub winner: Option<C>,
    pub direct_won: bool,
    pub direct_diagnostics: DirectFailureDiagnostics,
}

/// Races a real direct-path open future against an optional lazily-constructed fallback open
/// future (e.g. primary relay), granting direct `policy.direct_head_start` (bounded by `timeout`)
/// before starting fallback in parallel. If direct fails fast, fallback starts immediately; as
/// soon as either future succeeds, the losing future is dropped/cancelled immediately.
pub async fn race_direct_and_fallback<C, DirectFut, FallbackFut, MakeFallback>(
    policy: ProbeRacePolicy,
    timeout: Duration,
    direct_fut: DirectFut,
    make_fallback: Option<MakeFallback>,
) -> DirectFallbackRaceOutcome<C>
where
    DirectFut: Future<Output = Result<C, DirectFailureReason>>,
    FallbackFut: Future<Output = Option<C>>,
    MakeFallback: FnOnce() -> FallbackFut,
{
    let mut diagnostics = DirectFailureDiagnostics::default();
    let started = tokio::time::Instant::now();
    let direct_deadline = started + timeout;
    let direct = direct_fut;
    tokio::pin!(direct);

    let Some(make_fallback) = make_fallback else {
        match tokio::time::timeout_at(direct_deadline, direct).await {
            Ok(Ok(conn)) => {
                diagnostics.record_success();
                return DirectFallbackRaceOutcome {
                    winner: Some(conn),
                    direct_won: true,
                    direct_diagnostics: diagnostics,
                };
            }
            Ok(Err(reason)) => diagnostics.record_failure(reason),
            Err(_) => diagnostics.record_failure(DirectFailureReason::Timeout),
        }
        return DirectFallbackRaceOutcome {
            winner: None,
            direct_won: false,
            direct_diagnostics: diagnostics,
        };
    };

    let head_start = policy.direct_head_start.min(timeout);
    let head_start_deadline = started + head_start;
    let mut direct_done = false;
    tokio::select! {
        res = &mut direct => {
            direct_done = true;
            match res {
                Ok(conn) => {
                    diagnostics.record_success();
                    return DirectFallbackRaceOutcome {
                        winner: Some(conn),
                        direct_won: true,
                        direct_diagnostics: diagnostics,
                    };
                }
                Err(reason) => diagnostics.record_failure(reason),
            }
        }
        () = tokio::time::sleep_until(head_start_deadline) => {}
    }

    let fallback = make_fallback();
    tokio::pin!(fallback);
    let fallback_deadline = tokio::time::Instant::now() + timeout;

    if direct_done {
        let winner = tokio::time::timeout_at(fallback_deadline, fallback)
            .await
            .ok()
            .flatten();
        return DirectFallbackRaceOutcome {
            winner,
            direct_won: false,
            direct_diagnostics: diagnostics,
        };
    }

    let mut fallback_done = false;
    loop {
        tokio::select! {
            res = &mut direct, if !direct_done => {
                direct_done = true;
                match res {
                    Ok(conn) => {
                        diagnostics.record_success();
                        return DirectFallbackRaceOutcome {
                            winner: Some(conn),
                            direct_won: true,
                            direct_diagnostics: diagnostics,
                        };
                    }
                    Err(reason) => {
                        diagnostics.record_failure(reason);
                        if fallback_done {
                            break;
                        }
                    }
                }
            }
            () = tokio::time::sleep_until(direct_deadline), if !direct_done => {
                direct_done = true;
                diagnostics.record_failure(DirectFailureReason::Timeout);
                if fallback_done {
                    break;
                }
            }
            res = &mut fallback, if !fallback_done => {
                fallback_done = true;
                if let Some(conn) = res {
                    if !direct_done {
                        diagnostics.record_failure(DirectFailureReason::CancelledByFallback);
                    }
                    return DirectFallbackRaceOutcome {
                        winner: Some(conn),
                        direct_won: false,
                        direct_diagnostics: diagnostics,
                    };
                }
                if direct_done {
                    break;
                }
            }
            () = tokio::time::sleep_until(fallback_deadline), if !fallback_done => {
                fallback_done = true;
                if direct_done {
                    break;
                }
            }
        }
    }

    DirectFallbackRaceOutcome {
        winner: None,
        direct_won: false,
        direct_diagnostics: diagnostics,
    }
}

/// Low-cardinality structured reason explaining why a direct P2P attempt failed or fell back to
/// relay (`directConnections: 0` diagnosis).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DirectFailureReason {
    /// Peer published no dialable direct addresses (`no_direct_path`, e.g. `DirectMode::Off`).
    NoDirectAddress,
    /// Direct dial failed (refused, unreachable, firewall, NAT, or handshake failure).
    DialFailed,
    /// Direct dial or upgrade exceeded its timeout budget.
    Timeout,
    /// Direct dial was still pending when a staggered fallback candidate won and cancelled it.
    CancelledByFallback,
    /// Pen node stream slots were full (`{"t":"busy"}`).
    NodeBusy,
    /// Direct UDS dialing was disabled via `GOAT2_PEN_UDS_DIAL=0`.
    UdsDisabled,
    /// Pen node predates `service.dial.direct` (`unknown op`).
    UnsupportedOp,
    /// Pen control socket was unavailable or hung up before answering.
    SocketUnavailable,
    /// Returned stream did not report a `PenPath::Direct(_)` path.
    NonDirectPath,
    /// Stream opened over direct path, but WebSocket upgrade, hello, or card subscribe failed.
    HelloOrUpgradeFailed,
    /// Direct candidate opened cleanly, but link state moved on before commit.
    CommitRejected,
    /// Identity mismatch or malformed control-socket answer.
    ProtocolError,
}

impl DirectFailureReason {
    /// Stable snake_case diagnostic label for logs and JSON telemetry.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoDirectAddress => "no_direct_path",
            Self::DialFailed => "direct_dial_failed",
            Self::Timeout => "direct_timeout",
            Self::CancelledByFallback => "cancelled_by_fallback",
            Self::NodeBusy => "node_busy",
            Self::UdsDisabled => "uds_disabled",
            Self::UnsupportedOp => "unsupported_op",
            Self::SocketUnavailable => "socket_unavailable",
            Self::NonDirectPath => "non_direct_path",
            Self::HelloOrUpgradeFailed => "hello_or_upgrade_failed",
            Self::CommitRejected => "commit_rejected",
            Self::ProtocolError => "protocol_error",
        }
    }
}

/// Structured counters explaining direct-path outcomes and why a peer remained on relay.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirectFailureDiagnostics {
    pub attempts: u64,
    pub successes: u64,
    pub no_direct_address: u64,
    pub dial_failed: u64,
    pub timeout: u64,
    pub cancelled_by_fallback: u64,
    pub node_busy: u64,
    pub uds_disabled: u64,
    pub unsupported_op: u64,
    pub socket_unavailable: u64,
    pub non_direct_path: u64,
    pub hello_or_upgrade_failed: u64,
    pub commit_rejected: u64,
    pub protocol_error: u64,
    pub last_failure: Option<DirectFailureReason>,
}

impl DirectFailureDiagnostics {
    pub fn record_success(&mut self) {
        self.attempts = self.attempts.saturating_add(1);
        self.successes = self.successes.saturating_add(1);
    }

    pub fn record_failure(&mut self, reason: DirectFailureReason) {
        self.attempts = self.attempts.saturating_add(1);
        self.last_failure = Some(reason);
        match reason {
            DirectFailureReason::NoDirectAddress => {
                self.no_direct_address = self.no_direct_address.saturating_add(1);
            }
            DirectFailureReason::DialFailed => {
                self.dial_failed = self.dial_failed.saturating_add(1);
            }
            DirectFailureReason::Timeout => {
                self.timeout = self.timeout.saturating_add(1);
            }
            DirectFailureReason::CancelledByFallback => {
                self.cancelled_by_fallback = self.cancelled_by_fallback.saturating_add(1);
            }
            DirectFailureReason::NodeBusy => {
                self.node_busy = self.node_busy.saturating_add(1);
            }
            DirectFailureReason::UdsDisabled => {
                self.uds_disabled = self.uds_disabled.saturating_add(1);
            }
            DirectFailureReason::UnsupportedOp => {
                self.unsupported_op = self.unsupported_op.saturating_add(1);
            }
            DirectFailureReason::SocketUnavailable => {
                self.socket_unavailable = self.socket_unavailable.saturating_add(1);
            }
            DirectFailureReason::NonDirectPath => {
                self.non_direct_path = self.non_direct_path.saturating_add(1);
            }
            DirectFailureReason::HelloOrUpgradeFailed => {
                self.hello_or_upgrade_failed = self.hello_or_upgrade_failed.saturating_add(1);
            }
            DirectFailureReason::CommitRejected => {
                self.commit_rejected = self.commit_rejected.saturating_add(1);
            }
            DirectFailureReason::ProtocolError => {
                self.protocol_error = self.protocol_error.saturating_add(1);
            }
        }
    }

    pub fn total_failures(&self) -> u64 {
        self.attempts.saturating_sub(self.successes)
    }

    /// Direct-path hit rate in `[0.0, 1.0]`, or `None` when no direct attempts occurred.
    pub fn hit_rate(&self) -> Option<f64> {
        (self.attempts > 0).then(|| self.successes as f64 / self.attempts as f64)
    }

    pub fn merge(&mut self, other: &Self) {
        self.attempts = self.attempts.saturating_add(other.attempts);
        self.successes = self.successes.saturating_add(other.successes);
        self.no_direct_address = self
            .no_direct_address
            .saturating_add(other.no_direct_address);
        self.dial_failed = self.dial_failed.saturating_add(other.dial_failed);
        self.timeout = self.timeout.saturating_add(other.timeout);
        self.cancelled_by_fallback = self
            .cancelled_by_fallback
            .saturating_add(other.cancelled_by_fallback);
        self.node_busy = self.node_busy.saturating_add(other.node_busy);
        self.uds_disabled = self.uds_disabled.saturating_add(other.uds_disabled);
        self.unsupported_op = self.unsupported_op.saturating_add(other.unsupported_op);
        self.socket_unavailable = self
            .socket_unavailable
            .saturating_add(other.socket_unavailable);
        self.non_direct_path = self.non_direct_path.saturating_add(other.non_direct_path);
        self.hello_or_upgrade_failed = self
            .hello_or_upgrade_failed
            .saturating_add(other.hello_or_upgrade_failed);
        self.commit_rejected = self.commit_rejected.saturating_add(other.commit_rejected);
        self.protocol_error = self.protocol_error.saturating_add(other.protocol_error);
        if other.last_failure.is_some() {
            self.last_failure = other.last_failure;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_lan_and_tailscale_always_rank_ahead_of_relay() {
        let mut relay = DialCandidate::relay("https://r1.example");
        relay.ewma_rtt_ms = Some(5.0);
        let mut ts_v4 = DialCandidate::direct("100.101.2.3:47021", false).unwrap();
        ts_v4.ewma_rtt_ms = Some(40.0);
        let lan_v4 = DialCandidate::direct("192.168.1.20:47021", false).unwrap();
        let ts_v6 = DialCandidate::direct("[fd7a:115c:a1e0::42]:47021", false).unwrap();
        let public = DialCandidate::direct("203.0.113.10:47021", false).unwrap();

        let ranked = rank_dial_candidates(&[relay, public, ts_v6, ts_v4, lan_v4]);
        let tiers: Vec<CandidateTier> = ranked.iter().map(|c| c.tier).collect();
        assert_eq!(
            tiers,
            vec![
                CandidateTier::DirectLanV4,
                CandidateTier::DirectTailscaleV4,
                CandidateTier::DirectTailscaleV6,
                CandidateTier::DirectOther,
                CandidateTier::Relay,
            ]
        );
    }

    #[test]
    fn bounded_parallel_race_never_starves_direct_probes() {
        let candidates = vec![
            DialCandidate::relay("https://r1.example"),
            DialCandidate::direct("192.168.1.10:47021", false).unwrap(),
            DialCandidate::direct("192.168.1.11:47021", false).unwrap(),
            DialCandidate::direct("100.64.0.1:47021", false).unwrap(),
            DialCandidate::direct("100.127.255.254:47021", false).unwrap(),
            DialCandidate::direct("[fd7a:115c:a1e0::1]:47021", false).unwrap(),
        ];
        let plan = plan_probe_race(
            &candidates,
            ProbeRacePolicy {
                max_parallel_direct: 2,
                direct_head_start: Duration::from_millis(250),
                direct_wave_stagger: Duration::from_millis(50),
            },
        );
        assert_eq!(plan.direct_count, 5);
        assert_eq!(plan.relay_count, 1);
        assert_eq!(plan.probes[0].wave, 0);
        assert_eq!(plan.probes[0].delay, Duration::ZERO);
        assert_eq!(plan.probes[1].wave, 0);
        assert_eq!(plan.probes[1].delay, Duration::ZERO);
        assert_eq!(plan.probes[2].wave, 1);
        assert_eq!(plan.probes[2].delay, Duration::from_millis(50));
        let relay = plan.probes.last().unwrap();
        assert_eq!(relay.candidate.tier, CandidateTier::Relay);
        assert_eq!(relay.delay, Duration::from_millis(250));
    }

    #[test]
    fn direct_failure_diagnostics_counts_and_merges_hit_rate() {
        let mut a = DirectFailureDiagnostics::default();
        a.record_failure(DirectFailureReason::NoDirectAddress);
        a.record_failure(DirectFailureReason::Timeout);
        a.record_success();
        let mut b = DirectFailureDiagnostics::default();
        b.record_success();
        a.merge(&b);
        assert_eq!(a.attempts, 4);
        assert_eq!(a.successes, 2);
        assert_eq!(a.no_direct_address, 1);
        assert_eq!(a.timeout, 1);
        assert_eq!(a.total_failures(), 2);
        assert_eq!(a.hit_rate(), Some(0.5));
        assert_eq!(a.last_failure, Some(DirectFailureReason::Timeout));
    }

    #[tokio::test(start_paused = true)]
    async fn execute_probe_race_bounds_parallelism_cancels_losers_and_wakes_relay_on_direct_fail() {
        let candidates = vec![
            DialCandidate::direct("192.168.1.10:47021", false).unwrap(),
            DialCandidate::direct("192.168.1.11:47021", false).unwrap(),
            DialCandidate::direct("100.64.0.1:47021", false).unwrap(),
            DialCandidate::relay("https://r1.example"),
        ];
        let policy = ProbeRacePolicy {
            max_parallel_direct: 2,
            direct_head_start: Duration::from_secs(5),
            direct_wave_stagger: Duration::from_millis(10),
        };

        // Direct winner cancels relay before head start expires and caps concurrency to 2.
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let relay_started = Arc::new(AtomicUsize::new(0));
        let (in_flight_c, peak_c, relay_c) = (
            Arc::clone(&in_flight),
            Arc::clone(&peak),
            Arc::clone(&relay_started),
        );
        let plan = plan_probe_race(&candidates, policy);
        let (winner, diag) = execute_probe_race(plan, move |cand| {
            let (in_flight, peak, relay_started) = (
                Arc::clone(&in_flight_c),
                Arc::clone(&peak_c),
                Arc::clone(&relay_c),
            );
            async move {
                if !cand.tier.is_direct() {
                    relay_started.fetch_add(1, Ordering::SeqCst);
                    return Ok("relay");
                }
                let cur = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(cur, Ordering::SeqCst);
                tokio::task::yield_now().await;
                tokio::task::yield_now().await;
                in_flight.fetch_sub(1, Ordering::SeqCst);
                if cand.endpoint.contains("192.168.1.10") {
                    Ok("direct-lan")
                } else {
                    Err(DirectFailureReason::DialFailed)
                }
            }
        })
        .await;
        assert_eq!(winner.as_ref().map(|(_, v)| *v), Some("direct-lan"));
        assert!(peak.load(Ordering::SeqCst) <= 2);
        assert_eq!(relay_started.load(Ordering::SeqCst), 0);
        assert_eq!(diag.successes, 1);

        // When all direct probes fail quickly, relay wakes immediately without waiting 5s.
        let plan = plan_probe_race(&candidates, policy);
        let started = tokio::time::Instant::now();
        let (winner, diag) = execute_probe_race(plan, |cand| async move {
            if cand.tier.is_direct() {
                Err(DirectFailureReason::NoDirectAddress)
            } else {
                Ok("relay-fallback")
            }
        })
        .await;
        assert_eq!(winner.as_ref().map(|(_, v)| *v), Some("relay-fallback"));
        assert!(started.elapsed() < Duration::from_secs(1));
        assert_eq!(diag.no_direct_address, 3);

        // An ineligible fallback returning `None` must NOT cancel a still-viable direct open.
        let (fb_done_tx, fb_done_rx) = tokio::sync::oneshot::channel::<()>();
        let outcome = race_direct_and_fallback(
            ProbeRacePolicy::default(),
            Duration::from_secs(10),
            async move {
                let _ = fb_done_rx.await;
                Ok("direct-after-ineligible-fallback")
            },
            Some(move || async move {
                let _ = fb_done_tx.send(());
                None::<&str>
            }),
        )
        .await;
        assert!(outcome.direct_won);
        assert_eq!(outcome.winner, Some("direct-after-ineligible-fallback"));
        assert_eq!(outcome.direct_diagnostics.successes, 1);
        assert_eq!(outcome.direct_diagnostics.cancelled_by_fallback, 0);
    }
}
