//! Discord REST v10 dynamic per-route bucket + global 50 req/s rate limiter with `429` tracking.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;

use reqwest::header::HeaderMap;
use tokio::time::Instant;

/// Discord global rate limit: 50 requests per second per bot.
pub const DISCORD_GLOBAL_RPS: usize = 50;
/// Sliding window duration for the global 50 req/s cap.
pub const DISCORD_GLOBAL_WINDOW: Duration = Duration::from_secs(1);
/// Default retry-after delay when a 429 lacks an explicit duration.
pub const DISCORD_DEFAULT_RETRY_AFTER_MS: u64 = 1_000;
/// Upper bound on any parsed `Retry-After` / `X-RateLimit-Reset-After` header (5 minutes).
pub const DISCORD_MAX_RETRY_AFTER_MS: u64 = 300_000;

/// Parsed Discord rate-limit headers from a single HTTP response.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscordRateLimitHeaders {
    pub bucket: Option<String>,
    pub limit: Option<u32>,
    pub remaining: Option<u32>,
    pub reset_after_ms: Option<u64>,
    pub retry_after_ms: Option<u64>,
    pub is_global: bool,
}

impl DiscordRateLimitHeaders {
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let get_str = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let bucket = get_str("x-ratelimit-bucket").map(str::to_owned);
        let limit = get_str("x-ratelimit-limit").and_then(|s| s.parse::<u32>().ok());
        let remaining = get_str("x-ratelimit-remaining").and_then(|s| s.parse::<u32>().ok());
        let reset_after_ms = get_str("x-ratelimit-reset-after").and_then(parse_seconds_to_ms);
        let retry_after_ms = get_str("retry-after").and_then(parse_seconds_to_ms);
        let is_global = get_str("x-ratelimit-global")
            .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1");
        Self {
            bucket,
            limit,
            remaining,
            reset_after_ms,
            retry_after_ms,
            is_global,
        }
    }
}

/// Parses a fractional seconds value (e.g. `"1.25"`, `"0.500"`, `"3"`) into milliseconds,
/// capped at [`DISCORD_MAX_RETRY_AFTER_MS`].
pub fn parse_seconds_to_ms(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let seconds: f64 = trimmed.parse().ok()?;
    if !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    let ms = (seconds * 1_000.0).ceil();
    if ms >= DISCORD_MAX_RETRY_AFTER_MS as f64 {
        Some(DISCORD_MAX_RETRY_AFTER_MS)
    } else {
        Some(ms as u64)
    }
}

#[derive(Debug, Clone)]
struct BucketState {
    limit: u32,
    remaining: u32,
    reset_at: Instant,
}

#[derive(Debug)]
struct LimiterState {
    route_to_bucket: HashMap<String, String>,
    buckets: HashMap<String, BucketState>,
    global_window: VecDeque<Instant>,
    global_blocked_until: Option<Instant>,
    global_rps: usize,
    total_429s: u64,
}

/// Snapshot of rate-limiter counters for diagnostics and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscordRateLimiterStats {
    pub tracked_routes: usize,
    pub tracked_buckets: usize,
    pub total_429s: u64,
}

/// Thread-safe dynamic Discord REST rate limiter.
///
/// Enforces:
/// 1. Global 50 requests/second sliding window + global `429` pause.
/// 2. Dynamic `X-RateLimit-Bucket` mapping per route key (`METHOD /path/{major_id}`), honoring
///    `X-RateLimit-Remaining` and `X-RateLimit-Reset-After`.
/// 3. Explicit `429 Too Many Requests` backoff from JSON `retry_after` or HTTP headers.
pub struct DiscordRateLimiter {
    state: Mutex<LimiterState>,
}

impl Default for DiscordRateLimiter {
    fn default() -> Self {
        Self::new()
    }
}

impl DiscordRateLimiter {
    pub fn new() -> Self {
        Self::with_global_rps(DISCORD_GLOBAL_RPS)
    }

    pub fn with_global_rps(global_rps: usize) -> Self {
        Self {
            state: Mutex::new(LimiterState {
                route_to_bucket: HashMap::new(),
                buckets: HashMap::new(),
                global_window: VecDeque::with_capacity(global_rps.max(1)),
                global_blocked_until: None,
                global_rps: global_rps.max(1),
                total_429s: 0,
            }),
        }
    }

    pub fn stats(&self) -> DiscordRateLimiterStats {
        let guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        DiscordRateLimiterStats {
            tracked_routes: guard.route_to_bucket.len(),
            tracked_buckets: guard.buckets.len(),
            total_429s: guard.total_429s,
        }
    }

    /// Acquires a permit for `route_key`, sleeping if the global 50 req/s window or the route's
    /// dynamic Discord bucket is currently exhausted.
    pub async fn acquire(&self, route_key: &str) {
        loop {
            let now = Instant::now();
            let wait = self.try_acquire_at(route_key, now);
            if wait.is_zero() {
                return;
            }
            tokio::time::sleep(wait).await;
        }
    }

    /// Deterministic non-async permit check/acquisition for unit tests and internal polling.
    ///
    /// Returns [`Duration::ZERO`] if acquired immediately (recording the global slot and
    /// decrementing bucket remaining), or the wait duration before retrying.
    pub fn try_acquire_at(&self, route_key: &str, now: Instant) -> Duration {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let mut wait = Duration::ZERO;

        if let Some(until) = guard.global_blocked_until
            && until > now
        {
            wait = wait.max(until.duration_since(now));
        }

        while let Some(&front) = guard.global_window.front() {
            if now.duration_since(front) >= DISCORD_GLOBAL_WINDOW {
                guard.global_window.pop_front();
            } else {
                break;
            }
        }
        if guard.global_window.len() >= guard.global_rps
            && let Some(&oldest) = guard.global_window.front()
        {
            let window_end = oldest + DISCORD_GLOBAL_WINDOW;
            if window_end > now {
                wait = wait.max(window_end.duration_since(now));
            }
        }

        let bucket_key = guard
            .route_to_bucket
            .get(route_key)
            .cloned()
            .unwrap_or_else(|| format!("route:{route_key}"));
        if let Some(bucket) = guard.buckets.get_mut(&bucket_key) {
            if now >= bucket.reset_at {
                bucket.remaining = bucket.limit.max(1);
            } else if bucket.remaining == 0 {
                wait = wait.max(bucket.reset_at.duration_since(now));
            }
        }

        if !wait.is_zero() {
            return wait;
        }

        guard.global_window.push_back(now);
        if let Some(bucket) = guard.buckets.get_mut(&bucket_key)
            && bucket.remaining > 0
        {
            bucket.remaining -= 1;
        }
        Duration::ZERO
    }

    /// Updates dynamic bucket state from Discord's `X-RateLimit-*` response headers.
    pub fn update_from_headers(&self, route_key: &str, headers: &HeaderMap) {
        let parsed = DiscordRateLimitHeaders::from_headers(headers);
        self.update_parsed_at(route_key, &parsed, Instant::now());
    }

    /// Deterministic version of [`Self::update_from_headers`] using an explicit `now`.
    pub fn update_parsed_at(
        &self,
        route_key: &str,
        parsed: &DiscordRateLimitHeaders,
        now: Instant,
    ) {
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if parsed.is_global
            && let Some(ms) = parsed.retry_after_ms.or(parsed.reset_after_ms)
        {
            let until = now + Duration::from_millis(ms.min(DISCORD_MAX_RETRY_AFTER_MS));
            guard.global_blocked_until = Some(
                guard
                    .global_blocked_until
                    .map_or(until, |cur| cur.max(until)),
            );
        }

        let bucket_key = if let Some(ref bucket_id) = parsed.bucket {
            // Scope bucket by major route prefix if desired; Discord bucket IDs are already
            // route-template scoped, while major params (channel_id/guild_id) partition buckets.
            let scoped = format!("{bucket_id}::{}", major_param_scope(route_key));
            guard
                .route_to_bucket
                .insert(route_key.to_owned(), scoped.clone());
            scoped
        } else {
            guard
                .route_to_bucket
                .get(route_key)
                .cloned()
                .unwrap_or_else(|| format!("route:{route_key}"))
        };

        if parsed.remaining.is_some() || parsed.reset_after_ms.is_some() || parsed.limit.is_some() {
            let reset_after = parsed
                .reset_after_ms
                .unwrap_or(0)
                .min(DISCORD_MAX_RETRY_AFTER_MS);
            let reset_at = now + Duration::from_millis(reset_after);
            let entry = guard.buckets.entry(bucket_key).or_insert(BucketState {
                limit: parsed.limit.unwrap_or(1).max(1),
                remaining: parsed.remaining.unwrap_or(1),
                reset_at,
            });
            if let Some(limit) = parsed.limit {
                entry.limit = limit.max(1);
            }
            if let Some(rem) = parsed.remaining {
                entry.remaining = rem;
            }
            if parsed.reset_after_ms.is_some() {
                entry.reset_at = reset_at;
            }
        }
    }

    /// Records a `429 Too Many Requests` response for `route_key`.
    pub fn record_429(
        &self,
        route_key: &str,
        headers: &HeaderMap,
        body_retry_after_ms: Option<u64>,
        body_is_global: bool,
    ) -> u64 {
        let parsed = DiscordRateLimitHeaders::from_headers(headers);
        let retry_ms = body_retry_after_ms
            .or(parsed.retry_after_ms)
            .or(parsed.reset_after_ms)
            .unwrap_or(DISCORD_DEFAULT_RETRY_AFTER_MS)
            .min(DISCORD_MAX_RETRY_AFTER_MS);
        let is_global = body_is_global || parsed.is_global;
        self.record_429_at(route_key, &parsed, retry_ms, is_global, Instant::now());
        retry_ms
    }

    /// Deterministic version of [`Self::record_429`] using an explicit `now`.
    pub fn record_429_at(
        &self,
        route_key: &str,
        parsed: &DiscordRateLimitHeaders,
        retry_after_ms: u64,
        is_global: bool,
        now: Instant,
    ) {
        let clamped = retry_after_ms.min(DISCORD_MAX_RETRY_AFTER_MS);
        let until = now + Duration::from_millis(clamped);
        let mut guard = self.state.lock().unwrap_or_else(|p| p.into_inner());
        guard.total_429s = guard.total_429s.saturating_add(1);

        if is_global {
            guard.global_blocked_until = Some(
                guard
                    .global_blocked_until
                    .map_or(until, |cur| cur.max(until)),
            );
            return;
        }

        let bucket_key = if let Some(ref bucket_id) = parsed.bucket {
            let scoped = format!("{bucket_id}::{}", major_param_scope(route_key));
            guard
                .route_to_bucket
                .insert(route_key.to_owned(), scoped.clone());
            scoped
        } else {
            guard
                .route_to_bucket
                .get(route_key)
                .cloned()
                .unwrap_or_else(|| format!("route:{route_key}"))
        };

        let entry = guard.buckets.entry(bucket_key).or_insert(BucketState {
            limit: parsed.limit.unwrap_or(1).max(1),
            remaining: 0,
            reset_at: until,
        });
        entry.remaining = 0;
        entry.reset_at = entry.reset_at.max(until);
    }
}

/// Extracts Discord's major parameter (`channels/{id}`, `guilds/{id}`, `webhooks/{id}/{token}`)
/// from a route key so distinct channels/guilds don't collide on the same bucket hash.
fn major_param_scope(route_key: &str) -> &str {
    let path = route_key.split_once(' ').map_or(route_key, |(_, p)| p);
    let mut segments = path.trim_start_matches('/').split('/');
    match (segments.next(), segments.next()) {
        (Some("channels" | "guilds" | "webhooks"), Some(id)) if !id.is_empty() => id,
        _ => "global",
    }
}
