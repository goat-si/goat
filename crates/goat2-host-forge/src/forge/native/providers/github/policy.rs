//! The GitHub request policy, ported from v1 `GitHubRequestPolicy.ts`, `GitHubQuota.ts` and
//! `SourceControlRateLimit.ts` as the helper ran them (no `Interactive` context: the 10% reserve
//! holds unless a call asks for it).
//!
//! Per credential scope (the pinned fingerprint) and host it keeps the last quota GitHub reported
//! for each resource, rate-limit pauses for the host and for each resource with exponential backoff,
//! the last 32 rate-limit refusals and the spend of the current and previous clock hour. Everything
//! here is value-free: no token, path or id, only counts, route templates and times.
//!
//! The shared `ForgeHttpClient` `QuotaGuard` is not used: it fails closed on an answer without
//! quota headers, which GitHub Enterprise Server sends when its rate limiting is off, and refuses a
//! second request while the first is in flight; the helper did neither.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use reqwest::header::HeaderMap;
use serde_json::{Value, json};

const RESERVE_RATIO: f64 = 0.1;
const FALLBACK_COOLDOWN_MS: u64 = 30_000;
const MAX_FALLBACK_COOLDOWN_MS: u64 = 15 * 60_000;
const DECAY_INTERVAL_MS: u64 = 900_000;
const SECONDARY_MINIMUM_COOLDOWN_MS: u64 = 60_000;
const SPEND_HOUR_MS: u64 = 3_600_000;
const SPEND_MAX_OPERATIONS: usize = 64;
const SPEND_MAX_ROUTES: usize = 16;
const MAX_SCOPES: usize = 64;
const MAX_REFUSALS: usize = 32;
/// GitHub's secondary limits penalize concurrent bursts: at most this many requests in flight.
pub(crate) const CONCURRENCY: usize = 8;
/// The resources this provider reads and reports.
pub(crate) const RESOURCES: [&str; 4] = ["core", "graphql", "search", "code_search"];

/// The quota a request spends.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Resource {
    Core,
    Graphql,
    Search,
    CodeSearch,
}

impl Resource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Graphql => "graphql",
            Self::Search => "search",
            Self::CodeSearch => "code_search",
        }
    }
    fn parse(value: &str) -> Option<Self> {
        match value {
            "core" => Some(Self::Core),
            "graphql" => Some(Self::Graphql),
            "search" => Some(Self::Search),
            "code_search" => Some(Self::CodeSearch),
            _ => None,
        }
    }
    /// REST routes under `/search/code` spend `code_search`, other `/search/` routes `search`.
    pub fn for_rest_path(path: &str) -> Self {
        let path = path.split('?').next().unwrap_or_default();
        if path.contains("/search/code/") || path.ends_with("/search/code") {
            Self::CodeSearch
        } else if path.contains("/search/") {
            Self::Search
        } else {
            Self::Core
        }
    }
}

/// One request as the policy sees it.
#[derive(Clone, Debug)]
pub(crate) struct RequestKey {
    pub host: String,
    pub scope: String,
    pub operation: String,
    pub resource: Resource,
    pub allow_reserve: bool,
    /// REST only: [rest_route_template].
    pub route: Option<String>,
}

/// Generations of the host and bucket pause entries seen at admission.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Leases {
    host: u64,
    bucket: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LimitKind {
    Primary,
    Secondary,
}

/// One answer as [Policy::settle] records it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Answer<'a> {
    pub tag: AnswerTag,
    /// HTTP status; 304 for a revalidated read.
    pub status: u16,
    pub headers: &'a HeaderMap,
    /// GitHub's `rateLimit.cost` for a GraphQL query that named it.
    pub graphql_cost: Option<u64>,
}

/// How GitHub answered, classified like v1 `GitHubAnswer`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnswerTag {
    Ok,
    RateLimited(LimitKind),
    Unauthorized,
    NotFound,
    Failed,
}

#[derive(Clone, Copy, Debug)]
struct QuotaEntry {
    limit: u64,
    remaining: u64,
    reset_at_ms: u64,
    restored: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct LimitEntry {
    attempt: u32,
    generation: u64,
    retry_at: u64,
    last_refusal_at: Option<u64>,
}

#[derive(Clone, Debug, Default)]
struct SpendCounts {
    calls: u64,
    graphql_calls: u64,
    graphql_points: u64,
    estimated_calls: u64,
    estimated_points: u64,
    rest_calls: u64,
    not_modified: u64,
    refused: u64,
    held: u64,
    unanswered: u64,
    routes: Vec<(String, u64, u64)>,
}

#[derive(Clone, Debug)]
struct SpendWindow {
    start_ms: u64,
    operations: Vec<(String, SpendCounts)>,
}

#[derive(Clone, Debug, Default)]
struct SpendState {
    current: Option<SpendWindow>,
    previous: Option<SpendWindow>,
}

enum SpendEvent {
    Held,
    Unanswered,
    Refused,
    Graphql(Option<u64>),
    Rest { not_modified: bool },
}

/// A rate-limit refusal as the helper reported it (value-free).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub sequence: u64,
    pub operation: String,
    pub status: u16,
    pub resource: String,
    pub has_retry_after: bool,
    pub has_reset: bool,
    pub kind: &'static str,
    pub attempt: u32,
    pub until: u64,
}

#[derive(Default)]
struct State {
    /// (host, resource, scope) -> last quota.
    quota: HashMap<(String, String, String), QuotaEntry>,
    /// (host, scope, resource or "") -> pause.
    limits: HashMap<(String, String, String), LimitEntry>,
    /// host \0 scope -> refusals, oldest first; insertion order for eviction.
    refusals: HashMap<String, Vec<Refusal>>,
    refusal_order: VecDeque<String>,
    next_refusal: u64,
    spend: HashMap<String, SpendState>,
    spend_order: VecDeque<String>,
}

/// Rate-limited before or by GitHub, with the time to retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Paused {
    pub retry_at: u64,
}

pub(crate) struct Policy {
    state: Mutex<State>,
    pub slots: tokio::sync::Semaphore,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            state: Mutex::new(State::default()),
            slots: tokio::sync::Semaphore::new(CONCURRENCY),
        }
    }
}

impl std::fmt::Debug for Policy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Policy").finish_non_exhaustive()
    }
}

pub(crate) fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|value| value.to_str().ok())
}

fn spend_key(key: &RequestKey) -> String {
    format!("{}\0{}", key.host, key.scope)
}

impl Policy {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Quota reserve, then host and bucket pauses. A refusal counts as `held` spend.
    pub fn admit(&self, key: &RequestKey, now: u64) -> Result<Leases, Paused> {
        let mut state = self.lock();
        let result = (|| {
            let quota_key = (
                key.host.clone(),
                key.resource.as_str().to_owned(),
                key.scope.clone(),
            );
            if let Some(entry) = state.quota.get(&quota_key)
                && entry.reset_at_ms > now
            {
                let floor = if key.allow_reserve {
                    1.0
                } else {
                    entry.limit as f64 * RESERVE_RATIO
                };
                if (entry.remaining as f64) < floor {
                    return Err(Paused {
                        retry_at: entry.reset_at_ms,
                    });
                }
            }
            let host = check(
                &state,
                &(key.host.clone(), key.scope.clone(), String::new()),
                now,
            )?;
            let bucket = check(
                &state,
                &(
                    key.host.clone(),
                    key.scope.clone(),
                    key.resource.as_str().to_owned(),
                ),
                now,
            )?;
            Ok(Leases { host, bucket })
        })();
        if result.is_err() {
            record_spend(&mut state, key, SpendEvent::Held, now);
        }
        result
    }

    /// Sent without an answer: its cost is unknown.
    pub fn unanswered(&self, key: &RequestKey, now: u64) {
        record_spend(&mut self.lock(), key, SpendEvent::Unanswered, now);
    }

    /// Record GitHub's answer: quota, spend and pauses. A rate-limit answer returns the pause.
    pub fn settle(
        &self,
        key: &RequestKey,
        leases: Leases,
        answer: Answer<'_>,
        now: u64,
    ) -> Result<(), Paused> {
        let Answer {
            tag,
            status,
            headers,
            graphql_cost,
        } = answer;
        let mut state = self.lock();
        observe_quota(&mut state, key, headers);
        let event = match tag {
            AnswerTag::RateLimited(_) => SpendEvent::Refused,
            _ if key.resource == Resource::Graphql => {
                SpendEvent::Graphql(if tag == AnswerTag::Ok {
                    graphql_cost
                } else {
                    None
                })
            }
            _ => SpendEvent::Rest {
                not_modified: tag == AnswerTag::Ok && status == 304,
            },
        };
        record_spend(&mut state, key, event, now);
        let host_key = (key.host.clone(), key.scope.clone(), String::new());
        let bucket_key = (
            key.host.clone(),
            key.scope.clone(),
            key.resource.as_str().to_owned(),
        );
        match tag {
            AnswerTag::RateLimited(kind) => {
                let remaining_zero = header(headers, "x-ratelimit-remaining") == Some("0");
                let primary =
                    kind == LimitKind::Primary || (kind != LimitKind::Secondary && remaining_zero);
                let retry_at = if primary {
                    retry_at_from(headers, now)
                } else {
                    retry_at_from_header(header(headers, "retry-after"), now)
                };
                let reported = header(headers, "x-ratelimit-resource").and_then(Resource::parse);
                let reported_resource = reported.unwrap_or(key.resource);
                let limit_key = if primary {
                    (
                        key.host.clone(),
                        key.scope.clone(),
                        reported_resource.as_str().to_owned(),
                    )
                } else {
                    host_key.clone()
                };
                let lease = if !primary {
                    leases.host
                } else if reported_resource == key.resource {
                    leases.bucket
                } else {
                    state
                        .limits
                        .get(&limit_key)
                        .map_or(0, |entry| entry.generation)
                };
                let minimum = if primary {
                    0
                } else {
                    SECONDARY_MINIMUM_COOLDOWN_MS
                };
                let (attempt, recorded) =
                    record_rate_limit(&mut state, limit_key, lease, retry_at, minimum, now);
                let route_recorded = if primary && reported_resource != key.resource {
                    record_rate_limit(
                        &mut state,
                        bucket_key,
                        leases.bucket,
                        Some(recorded),
                        0,
                        now,
                    )
                    .1
                } else {
                    recorded
                };
                let until = recorded.max(route_recorded);
                let refusal_key = format!("{}\0{}", key.host, key.scope);
                if !state.refusals.contains_key(&refusal_key) {
                    if state.refusals.len() >= MAX_SCOPES
                        && let Some(oldest) = state.refusal_order.pop_front()
                    {
                        state.refusals.remove(&oldest);
                    }
                    state.refusal_order.push_back(refusal_key.clone());
                }
                state.next_refusal += 1;
                let refusal = Refusal {
                    sequence: state.next_refusal,
                    operation: key.operation.clone(),
                    status,
                    resource: reported.map_or("unknown", Resource::as_str).to_owned(),
                    has_retry_after: headers.contains_key("retry-after"),
                    has_reset: headers.contains_key("x-ratelimit-reset"),
                    kind: if primary { "primary" } else { "secondary" },
                    attempt,
                    until,
                };
                let list = state.refusals.entry(refusal_key).or_default();
                list.push(refusal);
                if list.len() > MAX_REFUSALS {
                    let excess = list.len() - MAX_REFUSALS;
                    list.drain(..excess);
                }
                Err(Paused { retry_at: until })
            }
            AnswerTag::Ok => {
                record_success(&mut state, &host_key, leases.host, now);
                record_success(&mut state, &bucket_key, leases.bucket, now);
                Ok(())
            }
            AnswerTag::Unauthorized | AnswerTag::NotFound | AnswerTag::Failed => Ok(()),
        }
    }

    /// The scope's quota buckets: (resource, limit, remaining, reset, restored), sorted by resource.
    pub fn quota_buckets(&self, host: &str, scope: &str) -> Vec<(String, u64, u64, u64, bool)> {
        let state = self.lock();
        let mut buckets: Vec<_> = state
            .quota
            .iter()
            .filter(|((h, r, s), _)| h == host && s == scope && RESOURCES.contains(&r.as_str()))
            .map(|((_, r, _), e)| (r.clone(), e.limit, e.remaining, e.reset_at_ms, e.restored))
            .collect();
        buckets.sort();
        buckets
    }

    /// Active pauses as the helper's `pauseUpdates` names them: reserves under 10%, bucket
    /// backoffs and the host backoff.
    pub fn pauses(&self, host: &str, scope: &str, now: u64) -> Vec<(&'static str, u64)> {
        let mut pauses = Vec::new();
        for (resource, limit, remaining, reset, _) in self.quota_buckets(host, scope) {
            if (remaining as f64) < limit as f64 * RESERVE_RATIO
                && reset > now
                && let Some(mechanism) = mechanism("reserve-", &resource)
            {
                pauses.push((mechanism, reset));
            }
        }
        let state = self.lock();
        for resource in RESOURCES {
            if let Some(entry) =
                state
                    .limits
                    .get(&(host.to_owned(), scope.to_owned(), resource.to_owned()))
                && entry.retry_at > now
                && let Some(mechanism) = mechanism("primary-", resource)
            {
                pauses.push((mechanism, entry.retry_at));
            }
        }
        if let Some(entry) = state
            .limits
            .get(&(host.to_owned(), scope.to_owned(), String::new()))
            && entry.retry_at > now
        {
            pauses.push(("rate-limit-backoff", entry.retry_at));
        }
        pauses
    }

    pub fn refusals(&self, host: &str, scope: &str) -> Vec<Refusal> {
        self.lock()
            .refusals
            .get(&format!("{host}\0{scope}"))
            .cloned()
            .unwrap_or_default()
    }

    /// `quota.spend`: this scope's spend in the previous and current clock hour, oldest first.
    pub fn spend(&self, host: &str, scope: &str, now: u64) -> Value {
        let state = self.lock();
        let start = now / SPEND_HOUR_MS * SPEND_HOUR_MS;
        let Some(spend) = state.spend.get(&format!("{host}\0{scope}")) else {
            return json!({"windows": []});
        };
        let windows: Vec<Value> = [&spend.previous, &spend.current]
            .into_iter()
            .flatten()
            .filter(|w| w.start_ms + SPEND_HOUR_MS >= start && w.start_ms <= start)
            .map(|w| {
                json!({"startMs": w.start_ms, "operations": w.operations.iter().map(|(operation, c)| json!({
                    "operation": operation, "calls": c.calls, "graphqlCalls": c.graphql_calls,
                    "graphqlPoints": c.graphql_points, "estimatedCalls": c.estimated_calls,
                    "estimatedPoints": c.estimated_points, "restCalls": c.rest_calls,
                    "notModified": c.not_modified, "refused": c.refused, "held": c.held,
                    "unanswered": c.unanswered,
                    "routes": c.routes.iter().map(|(route, calls, nm)| json!({"route": route, "calls": calls, "notModified": nm})).collect::<Vec<_>>(),
                })).collect::<Vec<_>>()})
            })
            .collect();
        json!({"windows": windows})
    }
}

fn mechanism(prefix: &str, resource: &str) -> Option<&'static str> {
    Some(match (prefix, resource) {
        ("reserve-", "core") => "reserve-core",
        ("reserve-", "graphql") => "reserve-graphql",
        ("reserve-", "search") => "reserve-search",
        ("reserve-", "code_search") => "reserve-code_search",
        ("primary-", "core") => "primary-core",
        ("primary-", "graphql") => "primary-graphql",
        ("primary-", "search") => "primary-search",
        ("primary-", "code_search") => "primary-code_search",
        _ => return None,
    })
}

fn check(state: &State, key: &(String, String, String), now: u64) -> Result<u64, Paused> {
    match state.limits.get(key) {
        Some(entry) if entry.retry_at > now => Err(Paused {
            retry_at: entry.retry_at,
        }),
        Some(entry) => Ok(entry.generation),
        None => Ok(0),
    }
}

fn fallback_cooldown_ms(attempt: u32) -> u64 {
    let shift = attempt.saturating_sub(1).min(20);
    (FALLBACK_COOLDOWN_MS << shift).min(MAX_FALLBACK_COOLDOWN_MS)
}

/// `SourceControlRateLimit.recordRateLimit` with GitHub's 15-minute decay: (attempt, retryAt).
fn record_rate_limit(
    state: &mut State,
    key: (String, String, String),
    lease: u64,
    retry_at: Option<u64>,
    minimum_cooldown_ms: u64,
    now: u64,
) -> (u32, u64) {
    let previous = state.limits.get(&key).copied();
    if let Some(previous) = previous
        && previous.generation > lease
    {
        if previous.retry_at <= now && retry_at.is_none_or(|r| r <= now) {
            return (previous.attempt, previous.retry_at);
        }
        let retry_at = match retry_at {
            Some(r) if r > previous.retry_at => r,
            _ => previous.retry_at,
        };
        if retry_at != previous.retry_at {
            state.limits.insert(
                key,
                LimitEntry {
                    retry_at,
                    ..previous
                },
            );
        }
        return (previous.attempt, retry_at);
    }
    let decay = previous
        .and_then(|p| p.last_refusal_at)
        .map_or(0, |last| now.saturating_sub(last) / DECAY_INTERVAL_MS);
    let attempt =
        (u64::from(previous.map_or(0, |p| p.attempt)).saturating_sub(decay) + 1).min(6) as u32;
    let proposed = match retry_at {
        Some(r) if r > now => r,
        _ => now + minimum_cooldown_ms.max(fallback_cooldown_ms(attempt)),
    };
    let retry_at = match previous {
        Some(p) if p.retry_at > now => p.retry_at.max(proposed),
        _ => proposed,
    };
    state.limits.insert(
        key,
        LimitEntry {
            attempt,
            generation: previous.map_or(0, |p| p.generation).max(lease) + 1,
            retry_at,
            last_refusal_at: Some(now),
        },
    );
    (attempt, retry_at)
}

fn record_success(state: &mut State, key: &(String, String, String), lease: u64, now: u64) {
    if let Some(previous) = state.limits.get(key).copied()
        && previous.generation == lease
        && previous.retry_at <= now
    {
        state.limits.insert(
            key.clone(),
            LimitEntry {
                attempt: 0,
                generation: previous.generation,
                retry_at: 0,
                last_refusal_at: previous.last_refusal_at,
            },
        );
    }
}

fn observe_quota(state: &mut State, key: &RequestKey, headers: &HeaderMap) {
    let Some(resource) = header(headers, "x-ratelimit-resource")
        .map(str::trim)
        .filter(|r| RESOURCES.contains(r))
    else {
        return;
    };
    let number = |name: &str| {
        header(headers, name)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
    };
    let (Some(limit), Some(remaining), Some(reset)) = (
        number("x-ratelimit-limit"),
        number("x-ratelimit-remaining"),
        number("x-ratelimit-reset"),
    ) else {
        return;
    };
    if limit <= 0.0 || remaining < 0.0 || reset < 0.0 {
        return;
    }
    let entry = QuotaEntry {
        limit: limit as u64,
        remaining: remaining as u64,
        reset_at_ms: (reset * 1000.0) as u64,
        restored: false,
    };
    let map_key = (key.host.clone(), resource.to_owned(), key.scope.clone());
    if let Some(previous) = state.quota.get(&map_key)
        && !previous.restored
        && entry.reset_at_ms < previous.reset_at_ms
    {
        return;
    }
    state.quota.insert(map_key, entry);
}

fn record_spend(state: &mut State, key: &RequestKey, event: SpendEvent, now: u64) {
    let start = now / SPEND_HOUR_MS * SPEND_HOUR_MS;
    let id = spend_key(key);
    if !state.spend.contains_key(&id) {
        if state.spend.len() >= MAX_SCOPES
            && let Some(oldest) = state.spend_order.pop_front()
        {
            state.spend.remove(&oldest);
        }
        state.spend_order.push_back(id.clone());
    }
    let spend = state.spend.entry(id).or_default();
    match &spend.current {
        None => {
            spend.current = Some(SpendWindow {
                start_ms: start,
                operations: Vec::new(),
            })
        }
        Some(current) if current.start_ms < start => {
            let current = spend.current.take();
            spend.previous = current.filter(|w| w.start_ms + SPEND_HOUR_MS == start);
            spend.current = Some(SpendWindow {
                start_ms: start,
                operations: Vec::new(),
            });
        }
        Some(current) if current.start_ms > start => return,
        Some(_) => {}
    }
    let Some(window) = spend.current.as_mut() else {
        return;
    };
    let label = if window.operations.iter().any(|(o, _)| *o == key.operation)
        || window.operations.len() < SPEND_MAX_OPERATIONS
    {
        key.operation.clone()
    } else {
        "other".to_owned()
    };
    let index = match window.operations.iter().position(|(o, _)| *o == label) {
        Some(index) => index,
        None => {
            window.operations.push((label, SpendCounts::default()));
            window.operations.len() - 1
        }
    };
    let counts = &mut window.operations[index].1;
    counts.calls += 1;
    match event {
        SpendEvent::Held => counts.held += 1,
        SpendEvent::Unanswered => counts.unanswered += 1,
        SpendEvent::Refused => counts.refused += 1,
        SpendEvent::Graphql(None) => {
            counts.estimated_calls += 1;
            counts.estimated_points += 1;
        }
        SpendEvent::Graphql(Some(cost)) => {
            counts.graphql_calls += 1;
            counts.graphql_points += cost;
        }
        SpendEvent::Rest { not_modified } => {
            if not_modified {
                counts.not_modified += 1;
            } else {
                counts.rest_calls += 1;
            }
            if let Some(route) = &key.route {
                let label = if counts.routes.iter().any(|(r, _, _)| r == route)
                    || counts.routes.len() < SPEND_MAX_ROUTES
                {
                    route.clone()
                } else {
                    "other".to_owned()
                };
                match counts.routes.iter_mut().find(|(r, _, _)| *r == label) {
                    Some(entry) => {
                        if not_modified {
                            entry.2 += 1
                        } else {
                            entry.1 += 1
                        }
                    }
                    None => counts.routes.push((
                        label,
                        u64::from(!not_modified),
                        u64::from(not_modified),
                    )),
                }
            }
        }
    }
}

/// `retryAtFromHeader`: seconds from now, or an HTTP date in the future.
pub(crate) fn retry_at_from_header(value: Option<&str>, now: u64) -> Option<u64> {
    let value = value?.trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        let seconds: u64 = value.parse().ok()?;
        return seconds
            .checked_mul(1000)
            .and_then(|ms| ms.checked_add(now))
            .filter(|v| *v <= 9_007_199_254_740_991);
    }
    let parsed = chrono::DateTime::parse_from_rfc2822(value)
        .or_else(|_| chrono::DateTime::parse_from_rfc3339(value))
        .ok()?;
    let at = u64::try_from(parsed.timestamp_millis()).ok()?;
    (at > now).then_some(at)
}

/// `retryAtFrom`: `retry-after`, else `x-ratelimit-reset` when it is in the future.
pub(crate) fn retry_at_from(headers: &HeaderMap, now: u64) -> Option<u64> {
    if let Some(at) = retry_at_from_header(header(headers, "retry-after"), now) {
        return Some(at);
    }
    let reset: f64 = header(headers, "x-ratelimit-reset")?.trim().parse().ok()?;
    let reset = reset * 1000.0;
    (reset.is_finite() && reset > now as f64).then_some(reset as u64)
}

fn names_limit(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("rate limit") || lower.contains("abuse detection mechanism")
}

fn says_exceeded(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("rate limit exceeded") || lower.contains("rate limit already exceeded")
}

/// One GraphQL error's `type` and `message`.
pub(crate) struct GraphqlErrorView<'a> {
    pub kind: Option<&'a str>,
    pub message: Option<&'a str>,
}

/// v1 `isRateLimited`.
pub(crate) fn is_rate_limited(
    status: u16,
    headers: &HeaderMap,
    errors: Option<&[GraphqlErrorView<'_>]>,
    body: &str,
) -> bool {
    let remaining_zero = header(headers, "x-ratelimit-remaining") == Some("0");
    status == 429
        || errors.is_some_and(|errors| {
            remaining_zero
                || errors
                    .iter()
                    .any(|e| e.kind == Some("RATE_LIMITED") || e.message.is_some_and(says_exceeded))
        })
        || (status == 403
            && (remaining_zero
                || names_limit(body)
                || errors
                    .unwrap_or_default()
                    .iter()
                    .any(|e| e.message.is_some_and(names_limit))))
}

/// v1 `rateLimitKind`.
pub(crate) fn rate_limit_kind(
    headers: &HeaderMap,
    body: &str,
    errors: Option<&[GraphqlErrorView<'_>]>,
) -> LimitKind {
    let secondary = |text: &str| {
        let lower = text.to_ascii_lowercase();
        lower.contains("secondary rate limit") || lower.contains("abuse detection mechanism")
    };
    let errors = errors.unwrap_or_default();
    if secondary(body) || errors.iter().any(|e| e.message.is_some_and(secondary)) {
        return LimitKind::Secondary;
    }
    if header(headers, "x-ratelimit-remaining") == Some("0")
        || errors
            .iter()
            .any(|e| e.kind == Some("RATE_LIMITED") || e.message.is_some_and(says_exceeded))
    {
        return LimitKind::Primary;
    }
    LimitKind::Secondary
}

const ROUTE_WORDS: &[&str] = &[
    "repos",
    "pulls",
    "issues",
    "comments",
    "reviews",
    "requested_reviewers",
    "commits",
    "check-runs",
    "check-suites",
    "status",
    "statuses",
    "actions",
    "runs",
    "jobs",
    "logs",
    "workflows",
    "dispatches",
    "rerun",
    "rerun-failed-jobs",
    "contents",
    "cancel",
    "approve",
    "pending_deployments",
    "deployments",
    "environments",
    "git",
    "refs",
    "ref",
    "compare",
    "branches",
    "protection",
    "required_status_checks",
    "rules",
    "rulesets",
    "labels",
    "assignees",
    "milestones",
    "merge",
    "files",
    "events",
    "timeline",
    "reactions",
    "user",
    "users",
    "search",
    "code",
    "rate_limit",
    "collaborators",
    "permission",
    "approvals",
    "artifacts",
    "attempts",
    "annotations",
    "update-branch",
    "readme",
    "orgs",
    "installation",
    "installations",
    "app",
    "graphql",
    "dismissals",
    "replies",
    "merges",
    "blobs",
    "trees",
    "tags",
    "releases",
    "hooks",
    "forks",
    "pull",
    "parent",
    "check-run",
    "suites",
    "branch",
];

/// v1 `restRouteTemplate`: `METHOD /route/{template}` with no id, path or branch kept.
pub(crate) fn rest_route_template(method: &str, pathname: &str) -> String {
    let mut segments: Vec<&str> = pathname.split('/').filter(|s| !s.is_empty()).collect();
    if segments.first() == Some(&"api") && segments.get(1) == Some(&"v3") {
        segments.drain(..2);
    }
    let mut out: Vec<&str> = Vec::new();
    let mut index = 0;
    while index < segments.len() && out.len() < 12 {
        let segment = segments[index];
        let previous = out.last().copied();
        if previous == Some("repos") && index + 1 < segments.len() {
            out.extend(["{owner}", "{repo}"]);
            index += 2;
            continue;
        }
        if previous == Some("contents") {
            out.push("{path}");
            break;
        }
        if previous == Some("compare") {
            out.push("{range}");
            break;
        }
        if previous == Some("branches") {
            out.push("{branch}");
            break;
        }
        if matches!(previous, Some("ref" | "refs")) && out.len() >= 2 && out[out.len() - 2] == "git"
        {
            out.push("{ref}");
            break;
        }
        if !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_digit()) {
            out.push("{n}");
        } else if segment.len() == 40 && segment.bytes().all(|b| b.is_ascii_hexdigit()) {
            out.push("{sha}");
        } else if ROUTE_WORDS.contains(&segment) {
            out.push(segment);
        } else {
            out.push("{}");
        }
        index += 1;
    }
    let verb = if matches!(method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
        method
    } else {
        "OTHER"
    };
    format!("{verb} /{}", out.join("/"))
}

/// A helper-safe operation label: `[A-Za-z][A-Za-z0-9_.]{0,63}`, else `unknown`.
pub(crate) fn operation_label(operation: &str) -> String {
    let mut chars = operation.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && operation.len() <= 64
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    if valid {
        operation.to_owned()
    } else {
        "unknown".to_owned()
    }
}
