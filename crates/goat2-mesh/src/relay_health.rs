//! Health-scored multi-relay selection, EWMA latency tracking, circuit-breaker backoff, and
//! seamless failover state for Pen 2 meshes (Issue #7114).
//!
//! Pure Layer-0 logic with explicit monotonic millisecond timestamps so callers can run
//! deterministic tests without real clocks or background timers. Single-relay configurations
//! take an O(1) fast path while still recording health and failover telemetry.

use std::collections::{BTreeMap, HashSet};

use crate::pen::SnapshotRelay;

/// Operational role of a configured relay endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RelayRole {
    /// Preferred active relay.
    Primary,
    /// Backup relay preferred only when primary relays are unavailable or circuit-broken.
    Standby,
}

/// Observed Pen uplink status for a relay endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RelayUplink {
    Up,
    Connecting,
    Replaced,
    Unknown,
}

impl RelayUplink {
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "up" => Self::Up,
            "connecting" => Self::Connecting,
            "replaced" => Self::Replaced,
            _ => Self::Unknown,
        }
    }

    pub fn is_up(self) -> bool {
        matches!(self, Self::Up)
    }
}

/// Circuit-breaker state of a relay endpoint at a given timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed,
    Open { until_ms: u64 },
    HalfOpen,
}

/// Why a failover away from a relay occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FailoverReason {
    UplinkLost,
    CircuitOpened,
    HighLatency,
    PrimaryRecovered,
}

/// Candidate input fed into [`RelaySelector::rank_candidates`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayCandidate {
    pub url: String,
    pub role: RelayRole,
    pub uplink: RelayUplink,
}

impl RelayCandidate {
    /// Build a candidate from a Pen snapshot relay entry. When Pen reports `uplink == "standby"`
    /// (parked via compiled or runtime role override), effective role resolves to
    /// [`RelayRole::Standby`] regardless of the static compiled role.
    pub fn from_snapshot(relay: &SnapshotRelay, role: RelayRole) -> Self {
        let effective_role = if relay.uplink.trim().eq_ignore_ascii_case("standby") {
            RelayRole::Standby
        } else {
            role
        };
        Self {
            url: relay.url.clone(),
            role: effective_role,
            uplink: RelayUplink::parse(&relay.uplink),
        }
    }
}

/// Tunable parameters for [`RelaySelector`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RelayHealthConfig {
    /// EWMA smoothing factor in `(0.0, 1.0]`.
    pub ewma_alpha: f64,
    /// Consecutive failures before tripping the circuit breaker open.
    pub failure_threshold: u32,
    /// Initial open-circuit backoff duration in milliseconds.
    pub circuit_base_ms: u64,
    /// Upper bound on exponential circuit-breaker backoff in milliseconds.
    pub circuit_max_ms: u64,
    /// Latency penalty (ms) added per consecutive failure while still closed.
    pub failure_penalty_ms: f64,
    /// EWMA latency (ms) above which a relay is considered degraded.
    pub degraded_latency_ms: f64,
    /// Minimum relative score improvement required before proactively switching away from a
    /// healthy active relay (prevents flap on minor RTT jitter).
    pub switch_hysteresis_ratio: f64,
    /// Minimum interval (ms) between proactive latency-driven failovers.
    pub min_switch_interval_ms: u64,
}

impl Default for RelayHealthConfig {
    fn default() -> Self {
        Self {
            ewma_alpha: 0.25,
            failure_threshold: 3,
            circuit_base_ms: 15_000,
            circuit_max_ms: 300_000,
            failure_penalty_ms: 250.0,
            degraded_latency_ms: 800.0,
            switch_hysteresis_ratio: 0.20,
            min_switch_interval_ms: 15_000,
        }
    }
}

/// Canonical relay identity key used across snapshot, path-line, and invite normalization:
/// lowercase, trimmed, trailing slashes stripped, and default `:443` stripped on `https`/`wss`.
pub fn canonical_relay_key(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let lower = trimmed.to_ascii_lowercase();
    let Some((scheme, rest)) = lower.split_once("://") else {
        return lower;
    };
    if matches!(scheme, "https" | "wss") {
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        if let Some(host) = authority.strip_suffix(":443") {
            return format!("{scheme}://{host}{path}");
        }
    }
    lower
}

/// Ranked candidate returned by [`RelaySelector::rank_candidates`].
#[derive(Debug, Clone, PartialEq)]
pub struct RankedRelay {
    pub url: String,
    pub role: RelayRole,
    pub uplink: RelayUplink,
    pub circuit: CircuitState,
    pub ewma_latency_ms: Option<f64>,
    pub score: f64,
}

/// Per-relay health snapshot for host diagnostics and fleet telemetry.
#[derive(Debug, Clone, PartialEq)]
pub struct RelayEndpointSnapshot {
    pub key: String,
    pub url: String,
    pub uplink: RelayUplink,
    pub circuit: CircuitState,
    pub ewma_latency_ms: Option<f64>,
    pub samples: u64,
    pub consecutive_failures: u32,
    pub total_failures: u64,
    pub circuit_opens: u64,
    pub recoveries: u64,
}

/// Aggregate multi-relay health and failover telemetry.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RelayFailoverTelemetry {
    pub endpoints: Vec<RelayEndpointSnapshot>,
    pub failovers: u64,
    pub uplink_losses: u64,
    pub circuit_opens: u64,
    pub recoveries: u64,
    pub last_failover_reason: Option<FailoverReason>,
    pub last_failover_from: Option<String>,
    pub last_failover_to: Option<String>,
}

#[derive(Debug, Clone)]
struct EndpointHealth {
    url: String,
    uplink: RelayUplink,
    ewma_latency_ms: Option<f64>,
    samples: u64,
    consecutive_failures: u32,
    total_failures: u64,
    trip_streak: u32,
    open_until_ms: Option<u64>,
    circuit_opens: u64,
    recoveries: u64,
    last_updated_ms: u64,
    /// True once Pen reported this relay with `uplink == "standby"`, preserving standby role
    /// across the 60s make-before-break overlap while it reports `"up"` alongside a recovered primary.
    observed_standby: bool,
}

impl EndpointHealth {
    fn new(url: &str, now_ms: u64) -> Self {
        Self {
            url: url.trim().to_owned(),
            uplink: RelayUplink::Unknown,
            ewma_latency_ms: None,
            samples: 0,
            consecutive_failures: 0,
            total_failures: 0,
            trip_streak: 0,
            open_until_ms: None,
            circuit_opens: 0,
            recoveries: 0,
            last_updated_ms: now_ms,
            observed_standby: false,
        }
    }

    fn circuit_at(&self, now_ms: u64) -> CircuitState {
        match self.open_until_ms {
            None => CircuitState::Closed,
            Some(until_ms) if now_ms < until_ms => CircuitState::Open { until_ms },
            Some(_) => CircuitState::HalfOpen,
        }
    }
}

/// Health-scored multi-relay candidate selector with EWMA latency + exponential circuit-breaker
/// backoff and hysteresis-guarded failover decisions.
#[derive(Debug, Clone)]
pub struct RelaySelector {
    config: RelayHealthConfig,
    endpoints: BTreeMap<String, EndpointHealth>,
    failovers: u64,
    uplink_losses: u64,
    circuit_opens: u64,
    recoveries: u64,
    last_failover_ms: Option<u64>,
    last_failover_reason: Option<FailoverReason>,
    last_failover_from: Option<String>,
    last_failover_to: Option<String>,
}

impl Default for RelaySelector {
    fn default() -> Self {
        Self::new(RelayHealthConfig::default())
    }
}

impl RelaySelector {
    pub fn new(config: RelayHealthConfig) -> Self {
        let mut cfg = config;
        if !cfg.ewma_alpha.is_finite() || cfg.ewma_alpha <= 0.0 || cfg.ewma_alpha > 1.0 {
            cfg.ewma_alpha = RelayHealthConfig::default().ewma_alpha;
        }
        cfg.failure_threshold = cfg.failure_threshold.max(1);
        cfg.circuit_base_ms = cfg.circuit_base_ms.max(1);
        cfg.circuit_max_ms = cfg.circuit_max_ms.max(cfg.circuit_base_ms);
        Self {
            config: cfg,
            endpoints: BTreeMap::new(),
            failovers: 0,
            uplink_losses: 0,
            circuit_opens: 0,
            recoveries: 0,
            last_failover_ms: None,
            last_failover_reason: None,
            last_failover_from: None,
            last_failover_to: None,
        }
    }

    pub fn config(&self) -> RelayHealthConfig {
        self.config
    }

    fn entry_mut(&mut self, url: &str, now_ms: u64) -> &mut EndpointHealth {
        let key = canonical_relay_key(url);
        let entry = self
            .endpoints
            .entry(key)
            .or_insert_with(|| EndpointHealth::new(url, now_ms));
        if entry.url.is_empty() && !url.trim().is_empty() {
            entry.url = url.trim().to_owned();
        }
        entry.last_updated_ms = now_ms;
        entry
    }

    /// Synchronize observed Pen snapshot uplinks. Returns canonical URLs whose uplink just
    /// transitioned out of `Up` (or disappeared while previously `Up`).
    pub fn sync_uplinks(&mut self, relays: &[SnapshotRelay], now_ms: u64) -> Vec<String> {
        let mut seen = HashSet::with_capacity(relays.len());
        let mut lost = Vec::new();
        for relay in relays {
            let key = canonical_relay_key(&relay.url);
            if key.is_empty() {
                continue;
            }
            seen.insert(key.clone());
            let next_uplink = RelayUplink::parse(&relay.uplink);
            let entry = self
                .endpoints
                .entry(key)
                .or_insert_with(|| EndpointHealth::new(&relay.url, now_ms));
            let was_up = entry.uplink.is_up();
            entry.url = relay.url.trim().to_owned();
            entry.uplink = next_uplink;
            if relay.uplink.trim().eq_ignore_ascii_case("standby") {
                entry.observed_standby = true;
            }
            entry.last_updated_ms = now_ms;
            if was_up && !next_uplink.is_up() {
                self.uplink_losses = self.uplink_losses.saturating_add(1);
                lost.push(relay.url.clone());
            } else if !was_up && next_uplink.is_up() && entry.open_until_ms.is_some() {
                // Uplink came back up: allow an immediate half-open verification probe.
                entry.open_until_ms = Some(now_ms);
            }
        }
        for (key, entry) in self.endpoints.iter_mut() {
            if !seen.contains(key) {
                entry.observed_standby = false;
                if entry.uplink.is_up() {
                    entry.uplink = RelayUplink::Connecting;
                    entry.last_updated_ms = now_ms;
                    self.uplink_losses = self.uplink_losses.saturating_add(1);
                    lost.push(entry.url.clone());
                }
            }
        }
        lost
    }

    /// Record a successful dial/round-trip over `url` with observed latency in milliseconds.
    /// Non-finite or negative RTT samples are ignored for EWMA updates so bad measurements never
    /// poison a relay's latency score with `0.0`.
    pub fn record_success(&mut self, url: &str, rtt_ms: f64, now_ms: u64) {
        if url.trim().is_empty() {
            return;
        }
        let alpha = self.config.ewma_alpha;
        let valid_sample = (rtt_ms.is_finite() && rtt_ms >= 0.0).then_some(rtt_ms);
        let mut recovered = false;
        {
            let entry = self.entry_mut(url, now_ms);
            if let Some(sample) = valid_sample {
                entry.ewma_latency_ms = Some(match entry.ewma_latency_ms {
                    Some(prev) => alpha * sample + (1.0 - alpha) * prev,
                    None => sample,
                });
                entry.samples = entry.samples.saturating_add(1);
            }
            entry.consecutive_failures = 0;
            entry.trip_streak = 0;
            if entry.open_until_ms.take().is_some() {
                entry.recoveries = entry.recoveries.saturating_add(1);
                recovered = true;
            }
            if entry.uplink == RelayUplink::Unknown {
                entry.uplink = RelayUplink::Up;
            }
        }
        if recovered {
            self.recoveries = self.recoveries.saturating_add(1);
        }
    }

    /// Record a dial/transport failure for `url`, advancing consecutive failures and tripping
    /// the circuit breaker with exponential backoff when the threshold is reached (or when a
    /// half-open recovery probe fails). Returns the resulting [`CircuitState`].
    pub fn record_failure(&mut self, url: &str, now_ms: u64) -> CircuitState {
        if url.trim().is_empty() {
            return CircuitState::Closed;
        }
        let threshold = self.config.failure_threshold;
        let base_ms = self.config.circuit_base_ms;
        let max_ms = self.config.circuit_max_ms;
        let mut opened_now = false;
        let state = {
            let entry = self.entry_mut(url, now_ms);
            let prev_state = entry.circuit_at(now_ms);
            entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
            entry.total_failures = entry.total_failures.saturating_add(1);
            let should_open = matches!(prev_state, CircuitState::HalfOpen)
                || entry.consecutive_failures >= threshold;
            if should_open {
                let shift = entry.trip_streak.min(10);
                let backoff = base_ms.saturating_mul(1u64 << shift).min(max_ms);
                entry.trip_streak = entry.trip_streak.saturating_add(1);
                let until_ms = now_ms.saturating_add(backoff);
                entry.open_until_ms = Some(until_ms);
                if !matches!(prev_state, CircuitState::Open { .. }) {
                    entry.circuit_opens = entry.circuit_opens.saturating_add(1);
                    opened_now = true;
                }
                CircuitState::Open { until_ms }
            } else {
                prev_state
            }
        };
        if opened_now {
            self.circuit_opens = self.circuit_opens.saturating_add(1);
        }
        state
    }

    /// Mark an uplink loss for `url` (e.g. from `retire_links_on_lost_relays`) and open a short
    /// circuit-breaker cooldown so other healthy relays are selected immediately.
    pub fn record_uplink_lost(&mut self, url: &str, now_ms: u64) {
        if url.trim().is_empty() {
            return;
        }
        let base_ms = self.config.circuit_base_ms;
        let mut opened_now = false;
        {
            let entry = self.entry_mut(url, now_ms);
            let was_open = matches!(entry.circuit_at(now_ms), CircuitState::Open { .. });
            entry.uplink = RelayUplink::Connecting;
            let until_ms = now_ms.saturating_add(base_ms);
            entry.open_until_ms = Some(entry.open_until_ms.map_or(until_ms, |u| u.max(until_ms)));
            if !was_open {
                entry.circuit_opens = entry.circuit_opens.saturating_add(1);
                opened_now = true;
            }
        }
        self.uplink_losses = self.uplink_losses.saturating_add(1);
        if opened_now {
            self.circuit_opens = self.circuit_opens.saturating_add(1);
        }
    }

    /// Record a failover event for telemetry and hysteresis pacing.
    pub fn record_failover(
        &mut self,
        from_url: &str,
        to_url: Option<&str>,
        reason: FailoverReason,
        now_ms: u64,
    ) {
        self.failovers = self.failovers.saturating_add(1);
        self.last_failover_ms = Some(now_ms);
        self.last_failover_reason = Some(reason);
        self.last_failover_from = Some(from_url.to_owned());
        self.last_failover_to = to_url.map(str::to_owned);
    }

    /// Inspect current circuit state of `url` at `now_ms`.
    pub fn circuit_state(&self, url: &str, now_ms: u64) -> CircuitState {
        self.endpoints
            .get(&canonical_relay_key(url))
            .map_or(CircuitState::Closed, |e| e.circuit_at(now_ms))
    }

    /// Inspect current EWMA latency (ms) of `url`, if observed.
    pub fn ewma_latency_ms(&self, url: &str) -> Option<f64> {
        self.endpoints
            .get(&canonical_relay_key(url))
            .and_then(|e| e.ewma_latency_ms)
    }

    /// Rank relay candidates in selection order.
    ///
    /// - **Single-relay fast path**: `<= 1` candidate returns immediately without composite
    ///   sorting overhead.
    /// - **Multi-relay HA**: deduplicates by canonical relay key, places healthy `Up` primaries
    ///   ahead of half-open primaries, healthy `Up` standbys ahead of down/open primaries, and
    ///   falls back to earliest-expiry open relays if every relay is circuit-broken so callers
    ///   never deadlock on an empty list.
    pub fn rank_candidates(&self, candidates: &[RelayCandidate], now_ms: u64) -> Vec<RankedRelay> {
        if candidates.is_empty() {
            return Vec::new();
        }
        if candidates.len() == 1 {
            let c = &candidates[0];
            let (circuit, ewma, uplink) = self.effective_state(c, now_ms);
            let role = self.effective_role(c);
            return vec![RankedRelay {
                url: c.url.clone(),
                role,
                uplink,
                circuit,
                ewma_latency_ms: ewma,
                score: ewma.unwrap_or(0.0),
            }];
        }

        let mut seen = HashSet::with_capacity(candidates.len());
        let mut ranked: Vec<(u8, u64, RelayRole, f64, usize, RankedRelay)> =
            Vec::with_capacity(candidates.len());
        for (idx, c) in candidates.iter().enumerate() {
            let key = canonical_relay_key(&c.url);
            if key.is_empty() || !seen.insert(key.clone()) {
                continue;
            }
            let entry = self.endpoints.get(&key);
            let (circuit, ewma, uplink) = self.effective_state(c, now_ms);
            let role = self.effective_role(c);
            let failures = entry.map_or(0, |e| e.consecutive_failures);
            let tier = selection_tier(role, uplink, circuit, ewma, self.config.degraded_latency_ms);
            let score =
                ewma.unwrap_or(100.0) + f64::from(failures) * self.config.failure_penalty_ms;
            let open_until = match circuit {
                CircuitState::Open { until_ms } => until_ms,
                _ => 0,
            };
            ranked.push((
                tier,
                open_until,
                role,
                score,
                idx,
                RankedRelay {
                    url: c.url.clone(),
                    role,
                    uplink,
                    circuit,
                    ewma_latency_ms: ewma,
                    score,
                },
            ));
        }

        ranked.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.total_cmp(&b.3))
                .then_with(|| a.4.cmp(&b.4))
        });
        ranked
            .into_iter()
            .map(|(_, _, _, _, _, item)| item)
            .collect()
    }

    /// Decide whether a link currently pinned on `current_relay` should seamlessly fail over to
    /// a better candidate in `candidates`. Applies hysteresis for latency-only differences so
    /// minor RTT jitter never triggers detach/reattach flapping.
    pub fn should_failover(
        &self,
        current_relay: &str,
        candidates: &[RelayCandidate],
        now_ms: u64,
    ) -> Option<(String, FailoverReason)> {
        let ranked = self.rank_candidates(candidates, now_ms);
        let best = ranked.first()?;
        let cur_key = canonical_relay_key(current_relay);
        if canonical_relay_key(&best.url) == cur_key {
            return None;
        }
        let cur = ranked
            .iter()
            .find(|r| canonical_relay_key(&r.url) == cur_key);
        let Some(cur) = cur else {
            return Some((best.url.clone(), FailoverReason::UplinkLost));
        };
        if !cur.uplink.is_up() && best.uplink.is_up() {
            return Some((best.url.clone(), FailoverReason::UplinkLost));
        }
        if matches!(cur.circuit, CircuitState::Open { .. })
            && !matches!(best.circuit, CircuitState::Open { .. })
        {
            return Some((best.url.clone(), FailoverReason::CircuitOpened));
        }
        if cur.role == RelayRole::Standby
            && best.role == RelayRole::Primary
            && best.uplink.is_up()
            && matches!(best.circuit, CircuitState::Closed | CircuitState::HalfOpen)
        {
            return Some((best.url.clone(), FailoverReason::PrimaryRecovered));
        }
        // Proactive latency failover requires hysteresis + cooldown.
        if let Some(last_ms) = self.last_failover_ms
            && now_ms.saturating_sub(last_ms) < self.config.min_switch_interval_ms
        {
            return None;
        }
        if let (Some(cur_rtt), Some(best_rtt)) = (cur.ewma_latency_ms, best.ewma_latency_ms)
            && cur_rtt >= self.config.degraded_latency_ms
            && best_rtt <= cur_rtt * (1.0 - self.config.switch_hysteresis_ratio)
        {
            return Some((best.url.clone(), FailoverReason::HighLatency));
        }
        None
    }

    /// Effective role of `candidate`, preserving `Standby` from explicit config or prior
    /// observed `"standby"` uplink state across make-before-break `"up"` overlap windows.
    pub fn effective_role(&self, candidate: &RelayCandidate) -> RelayRole {
        if candidate.role == RelayRole::Standby {
            return RelayRole::Standby;
        }
        if self
            .endpoints
            .get(&canonical_relay_key(&candidate.url))
            .is_some_and(|e| e.observed_standby)
        {
            return RelayRole::Standby;
        }
        RelayRole::Primary
    }

    /// The node's effective configured primary relay, matching Pen's `Core::primary_relay`:
    /// first candidate whose effective role is `Primary`, else the first candidate.
    pub fn configured_primary<'a>(
        &self,
        candidates: &'a [RelayCandidate],
    ) -> Option<&'a RelayCandidate> {
        candidates
            .iter()
            .find(|c| self.effective_role(c) == RelayRole::Primary)
            .or_else(|| candidates.first())
    }

    /// Whether a link on `current_relay` may probe the effective primary ([`Self::configured_primary`]):
    /// allowed whenever the primary differs from `current_relay`, is `Up`, and is not `Open`.
    pub fn should_probe_primary(
        &self,
        current_relay: &str,
        candidates: &[RelayCandidate],
        now_ms: u64,
    ) -> bool {
        let Some(primary) = self.configured_primary(candidates) else {
            return false;
        };
        let primary_key = canonical_relay_key(&primary.url);
        let cur_key = canonical_relay_key(current_relay);
        if primary_key.is_empty() || primary_key == cur_key {
            return false;
        }
        let (circuit, _, uplink) = self.effective_state(primary, now_ms);
        uplink.is_up() && !matches!(circuit, CircuitState::Open { .. })
    }

    /// Clear a previously learned `observed_standby` hint for `url` when authoritative role
    /// configuration promotes `url` back to `Primary` (including removal of the last override).
    pub fn clear_observed_standby(&mut self, url: &str) {
        if let Some(entry) = self.endpoints.get_mut(&canonical_relay_key(url)) {
            entry.observed_standby = false;
        }
    }

    /// Snapshot all tracked relay endpoints and failover counters.
    pub fn telemetry(&self, now_ms: u64) -> RelayFailoverTelemetry {
        let endpoints = self
            .endpoints
            .iter()
            .map(|(key, e)| RelayEndpointSnapshot {
                key: key.clone(),
                url: e.url.clone(),
                uplink: e.uplink,
                circuit: e.circuit_at(now_ms),
                ewma_latency_ms: e.ewma_latency_ms,
                samples: e.samples,
                consecutive_failures: e.consecutive_failures,
                total_failures: e.total_failures,
                circuit_opens: e.circuit_opens,
                recoveries: e.recoveries,
            })
            .collect();
        RelayFailoverTelemetry {
            endpoints,
            failovers: self.failovers,
            uplink_losses: self.uplink_losses,
            circuit_opens: self.circuit_opens,
            recoveries: self.recoveries,
            last_failover_reason: self.last_failover_reason,
            last_failover_from: self.last_failover_from.clone(),
            last_failover_to: self.last_failover_to.clone(),
        }
    }

    fn effective_state(
        &self,
        candidate: &RelayCandidate,
        now_ms: u64,
    ) -> (CircuitState, Option<f64>, RelayUplink) {
        let entry = self.endpoints.get(&canonical_relay_key(&candidate.url));
        let circuit = entry.map_or(CircuitState::Closed, |e| e.circuit_at(now_ms));
        let ewma = entry.and_then(|e| e.ewma_latency_ms);
        let uplink = match candidate.uplink {
            RelayUplink::Unknown => entry.map_or(RelayUplink::Unknown, |e| e.uplink),
            explicit => explicit,
        };
        (circuit, ewma, uplink)
    }
}

fn selection_tier(
    role: RelayRole,
    uplink: RelayUplink,
    circuit: CircuitState,
    ewma: Option<f64>,
    degraded_latency_ms: f64,
) -> u8 {
    use {CircuitState as C, RelayRole as R, RelayUplink as U};
    let degraded = ewma.is_some_and(|ms| ms >= degraded_latency_ms);
    match (role, uplink, circuit, degraded) {
        (R::Primary, U::Up, C::Closed, false) => 0,
        (R::Primary, U::Up, C::HalfOpen, _) => 1,
        (R::Standby, U::Up, C::Closed, false) => 2,
        (R::Primary, U::Up, C::Closed, true) => 3,
        (R::Standby, U::Up, C::HalfOpen, _) => 4,
        (R::Standby, U::Up, C::Closed, true) => 5,
        (R::Primary, U::Unknown, C::Closed | C::HalfOpen, _) => 6,
        (R::Standby, U::Unknown, C::Closed | C::HalfOpen, _) => 7,
        (R::Primary, U::Connecting | U::Replaced, C::Closed | C::HalfOpen, _) => 8,
        (R::Standby, U::Connecting | U::Replaced, C::Closed | C::HalfOpen, _) => 9,
        (_, _, C::Open { .. }, _) => 10,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(url: &str, role: RelayRole, uplink: RelayUplink) -> RelayCandidate {
        RelayCandidate {
            url: url.to_owned(),
            role,
            uplink,
        }
    }

    #[test]
    fn single_relay_fast_path_preserves_config() {
        let sel = RelaySelector::default();
        let ranked = sel.rank_candidates(
            &[cand(
                "https://r1.example",
                RelayRole::Primary,
                RelayUplink::Up,
            )],
            1_000,
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].url, "https://r1.example");
        assert_eq!(ranked[0].circuit, CircuitState::Closed);
    }

    #[test]
    fn multi_relay_ranks_by_ewma_latency_and_demotes_open_circuit() {
        let mut sel = RelaySelector::default();
        sel.record_success("https://r1.example", 180.0, 1_000);
        sel.record_success("https://r2.example", 35.0, 1_000);
        let cands = vec![
            cand("https://r1.example", RelayRole::Primary, RelayUplink::Up),
            cand("https://r2.example", RelayRole::Primary, RelayUplink::Up),
            cand("https://sb.example", RelayRole::Standby, RelayUplink::Up),
        ];
        let ranked = sel.rank_candidates(&cands, 1_000);
        assert_eq!(ranked[0].url, "https://r2.example");
        assert_eq!(ranked[1].url, "https://r1.example");
        assert_eq!(ranked[2].url, "https://sb.example");

        // Trip r2's circuit breaker (3 consecutive failures).
        for i in 0..3 {
            sel.record_failure("https://r2.example", 2_000 + i * 100);
        }
        assert!(matches!(
            sel.circuit_state("https://r2.example", 2_500),
            CircuitState::Open { .. }
        ));
        let after_trip = sel.rank_candidates(&cands, 2_500);
        assert_eq!(after_trip[0].url, "https://r1.example");
        assert_eq!(after_trip[1].url, "https://sb.example");
        assert_eq!(after_trip[2].url, "https://r2.example");

        // After cooldown expires, r2 enters HalfOpen and recovers on success.
        assert_eq!(
            sel.circuit_state("https://r2.example", 20_000),
            CircuitState::HalfOpen
        );
        sel.record_success("https://r2.example", 25.0, 20_000);
        assert_eq!(
            sel.circuit_state("https://r2.example", 20_000),
            CircuitState::Closed
        );
        let recovered = sel.rank_candidates(&cands, 20_000);
        assert_eq!(recovered[0].url, "https://r2.example");
        assert_eq!(sel.telemetry(20_000).recoveries, 1);
    }

    #[test]
    fn healthy_standby_outranks_down_primaries_and_all_open_still_picks_earliest() {
        let mut sel = RelaySelector::default();
        let cands = vec![
            cand(
                "https://p1.example",
                RelayRole::Primary,
                RelayUplink::Connecting,
            ),
            cand(
                "https://p2.example",
                RelayRole::Primary,
                RelayUplink::Replaced,
            ),
            cand("https://sb.example", RelayRole::Standby, RelayUplink::Up),
        ];
        let ranked = sel.rank_candidates(&cands, 1_000);
        assert_eq!(ranked[0].url, "https://sb.example");

        // When all relays are open, earliest cooldown expiry wins even when it is a standby.
        for _ in 0..3 {
            sel.record_failure("https://sb.example", 1_000);
        }
        for _ in 0..3 {
            sel.record_failure("https://p1.example", 5_000);
        }
        for _ in 0..3 {
            sel.record_failure("https://p2.example", 6_000);
        }
        let all_open = sel.rank_candidates(&cands, 7_000);
        assert_eq!(all_open.len(), 3);
        assert_eq!(all_open[0].url, "https://sb.example");
        assert_eq!(all_open[1].url, "https://p1.example");
    }

    #[test]
    fn failover_hysteresis_avoids_jitter_flaps_but_switches_on_degradation() {
        let mut sel = RelaySelector::default();
        sel.record_success("https://r1.example", 90.0, 1_000);
        sel.record_success("https://r2.example", 80.0, 1_000);
        let cands = vec![
            cand("https://r1.example", RelayRole::Primary, RelayUplink::Up),
            cand("https://r2.example", RelayRole::Primary, RelayUplink::Up),
        ];
        // Healthy small RTT difference -> stay pinned on r1.
        assert_eq!(
            sel.should_failover("https://r1.example", &cands, 2_000),
            None
        );

        // Severe degradation on r1 (>800ms vs 80ms) -> failover to r2.
        for i in 0..10 {
            sel.record_success("https://r1.example", 1_200.0, 3_000 + i * 100);
        }
        assert_eq!(
            sel.should_failover("https://r1.example", &cands, 5_000),
            Some(("https://r2.example".into(), FailoverReason::HighLatency))
        );
    }

    #[test]
    fn sync_uplinks_normalizes_urls_detects_loss_and_enables_half_open_recovery() {
        let mut sel = RelaySelector::default();
        let snap = |pairs: &[(&str, &str)]| -> Vec<SnapshotRelay> {
            pairs
                .iter()
                .map(|(url, uplink)| SnapshotRelay {
                    url: (*url).to_owned(),
                    uplink: (*uplink).to_owned(),
                })
                .collect()
        };
        assert!(
            sel.sync_uplinks(
                &snap(&[
                    ("https://R1.Example:443/", "up"),
                    ("https://r2.example", "up"),
                ]),
                1_000
            )
            .is_empty()
        );
        // Trip r1 circuit and lose uplink.
        for i in 0..3 {
            sel.record_failure("https://r1.example", 1_100 + i * 100);
        }
        let lost = sel.sync_uplinks(
            &snap(&[
                ("https://r1.example", "connecting"),
                ("https://r2.example", "up"),
            ]),
            2_000,
        );
        assert_eq!(lost, vec!["https://r1.example"]);
        // When r1 returns `up`, open circuit advances immediately to HalfOpen for verification.
        assert!(
            sel.sync_uplinks(
                &snap(&[("https://r1.example", "up"), ("https://r2.example", "up"),]),
                3_000
            )
            .is_empty()
        );
        assert_eq!(
            sel.circuit_state("https://r1.example", 3_000),
            CircuitState::HalfOpen
        );
        // Even while healthy Primary r2 ranks first (should_failover == None), configured primary
        // r1 remains probe-eligible when HalfOpen or Closed+Up (initial come-up or periodic RTT
        // re-verification), and a third HalfOpen relay r3 must NOT authorize probing an Open r1.
        let both_primary = vec![
            cand("https://r1.example", RelayRole::Primary, RelayUplink::Up),
            cand("https://r2.example", RelayRole::Primary, RelayUplink::Up),
        ];
        assert_eq!(
            sel.should_failover("https://r2.example", &both_primary, 3_000),
            None
        );
        assert!(sel.should_probe_primary("https://r2.example", &both_primary, 3_000));
        // Initially-connecting primary turning up (Closed, no prior sample) while r2 is healthy.
        let mut fresh = RelaySelector::default();
        fresh.record_success("https://r2.example", 20.0, 1_000);
        assert!(fresh.should_probe_primary("https://r2.example", &both_primary, 1_100));
        // Half-open third relay r3 must not authorize probing when configured primary r1 is Open.
        for i in 0..3 {
            fresh.record_failure("https://r1.example", 1_200 + i * 10);
            fresh.record_failure("https://r3.example", 1_200 + i * 10);
        }
        fresh.sync_uplinks(
            &snap(&[
                ("https://r1.example", "connecting"),
                ("https://r2.example", "up"),
                ("https://r3.example", "up"),
            ]),
            1_500,
        );
        let three_primary = vec![
            cand("https://r1.example", RelayRole::Primary, RelayUplink::Up),
            cand("https://r2.example", RelayRole::Primary, RelayUplink::Up),
            cand("https://r3.example", RelayRole::Primary, RelayUplink::Up),
        ];
        assert!(!fresh.should_probe_primary("https://r2.example", &three_primary, 1_500));

        // Standby-first list `[S standby/parked, A primary, B current]`: effective primary is A
        // (matching Pen's `Core::primary_relay`), never parked S. Verify A across Up/Closed,
        // HalfOpen, and Open states.
        let standby_first = vec![
            RelayCandidate::from_snapshot(
                &SnapshotRelay {
                    url: "https://s.example".into(),
                    uplink: "standby".into(),
                },
                RelayRole::Primary,
            ),
            cand("https://a.example", RelayRole::Primary, RelayUplink::Up),
            cand("https://b.example", RelayRole::Primary, RelayUplink::Up),
        ];
        let mut sb_sel = RelaySelector::default();
        assert_eq!(
            sb_sel
                .configured_primary(&standby_first)
                .map(|c| c.url.as_str()),
            Some("https://a.example")
        );
        sb_sel.record_success("https://b.example", 20.0, 1_000);
        // 1. A Up + Closed (fresh) -> probe allowed.
        assert!(sb_sel.should_probe_primary("https://b.example", &standby_first, 1_100));
        // 2. A Open (circuit-broken) -> probe suppressed.
        for i in 0..3 {
            sb_sel.record_failure("https://a.example", 1_200 + i * 10);
        }
        assert!(!sb_sel.should_probe_primary("https://b.example", &standby_first, 1_500));
        // 3. A HalfOpen (cooldown expired) -> probe allowed.
        assert!(sb_sel.should_probe_primary("https://b.example", &standby_first, 20_000));
        // 4. Make-before-break 60s overlap & promotion back to Primary on the same `[S, A]` list.
        let mut overlap = RelaySelector::default();
        let (s_url, a_url) = ("https://s.example", "https://a.example");
        overlap.sync_uplinks(&snap(&[(s_url, "standby"), (a_url, "up")]), 1_000);
        overlap.sync_uplinks(&snap(&[(s_url, "up"), (a_url, "connecting")]), 2_000);
        overlap.sync_uplinks(&snap(&[(s_url, "up"), (a_url, "up")]), 3_000);
        let oc = vec![
            cand(s_url, RelayRole::Primary, RelayUplink::Up),
            cand(a_url, RelayRole::Primary, RelayUplink::Up),
        ];
        assert_eq!(
            overlap.configured_primary(&oc).map(|c| c.url.as_str()),
            Some(a_url)
        );
        assert!(overlap.should_probe_primary(s_url, &oc, 3_100));
        assert_eq!(
            overlap.should_failover(s_url, &oc, 3_100),
            Some((a_url.into(), FailoverReason::PrimaryRecovered))
        );
        overlap.clear_observed_standby(s_url);
        assert_eq!(
            overlap.configured_primary(&oc).map(|c| c.url.as_str()),
            Some(s_url)
        );
        assert!(overlap.should_probe_primary(a_url, &oc, 3_200));

        // Invalid RTT samples must not overwrite EWMA with 0.0.
        for (rtt, ts) in [
            (42.0, 3_100),
            (f64::NAN, 3_200),
            (-10.0, 3_300),
            (f64::INFINITY, 3_400),
        ] {
            sel.record_success("https://r2.example", rtt, ts);
        }
        assert_eq!(sel.ewma_latency_ms("https://r2.example"), Some(42.0));
    }
}
