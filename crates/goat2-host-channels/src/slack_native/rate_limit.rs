//! Slack Web API tier rate limiter with HTTP 429 Retry-After handling
//! (`apps/engine-helper/src/slack/rateLimiter.ts`).
//!
//! Each method has a token bucket sized by its Slack tier; `chat.postMessage`, `chat.update` and
//! `chat.delete` add a 1 request/second bucket per channel. Calls in one lane (the channel for the
//! per-channel methods, else the method) run one at a time in arrival order (the lane lock is a
//! fair tokio mutex). A 429 pauses the buckets for Retry-After and retries the same call, keeping
//! its place, up to `max_retries` times. `abort_all` fails every waiting and running call with a
//! shutdown error.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use super::error::SlackError;

pub const DEFAULT_RETRY_AFTER_MS: u64 = 1_000;
pub const MAX_RETRY_AFTER_MS: u64 = 300_000;
pub const DEFAULT_MAX_429_RETRIES: u32 = 3;

/// The rate policy of one Web API method (`SlackMethodRatePolicy`).
#[derive(Debug, Clone, PartialEq)]
pub struct MethodPolicy {
    pub tier: &'static str,
    pub requests_per_minute: f64,
    pub burst: f64,
    pub per_channel_min_interval_ms: Option<u64>,
}

/// `resolveSlackMethodPolicy`: the table of rateLimiter.ts, tier 2 for anything else.
pub fn resolve_method_policy(method: &str) -> MethodPolicy {
    let (tier, per_channel) = match method {
        "chat.postMessage" | "chat.update" | "chat.delete" => ("tier3", Some(1_000)),
        "chat.appendStream" | "users.info" | "files.download" | "files.info" => ("tier4", None),
        "chat.startStream"
        | "chat.stopStream"
        | "agents.sessions.setStatus"
        | "agents.sessions.rename"
        | "assistant.threads.setStatus"
        | "assistant.threads.setSuggestedPrompts"
        | "assistant.threads.setTitle"
        | "reactions.add"
        | "conversations.info"
        | "conversations.history"
        | "conversations.replies" => ("tier3", None),
        "apps.connections.open" => ("tier1", None),
        _ => ("tier2", None),
    };
    let (rpm, burst) = match tier {
        "tier1" => (1.0, 1.0),
        "tier3" => (50.0, 50.0),
        "tier4" => (100.0, 100.0),
        _ => (20.0, 20.0),
    };
    MethodPolicy {
        tier,
        requests_per_minute: rpm,
        burst,
        per_channel_min_interval_ms: per_channel,
    }
}

/// `parseRetryAfterMs`: delta-seconds or an HTTP-date, capped at [MAX_RETRY_AFTER_MS].
pub fn parse_retry_after_ms(header: Option<&str>, default_ms: u64) -> u64 {
    let Some(raw) = header.map(str::trim).filter(|v| !v.is_empty()) else {
        return default_ms;
    };
    let numeric = raw.split_once('.').map_or(
        !raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()),
        |(int, frac)| {
            !int.is_empty()
                && !frac.is_empty()
                && int.bytes().all(|b| b.is_ascii_digit())
                && frac.bytes().all(|b| b.is_ascii_digit())
        },
    );
    if numeric
        && let Ok(seconds) = raw.parse::<f64>()
        && seconds.is_finite()
        && seconds >= 0.0
    {
        let ms = (seconds * 1_000.0).ceil();
        return if ms >= MAX_RETRY_AFTER_MS as f64 {
            MAX_RETRY_AFTER_MS
        } else {
            ms as u64
        };
    }
    if let Ok(date) = chrono::DateTime::parse_from_rfc2822(raw) {
        let delta = date.timestamp_millis() - chrono::Utc::now().timestamp_millis();
        return u64::try_from(delta.max(0))
            .unwrap_or(0)
            .min(MAX_RETRY_AFTER_MS);
    }
    default_ms
}

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    capacity: f64,
    refill_per_ms: f64,
    last_refill: Instant,
    blocked_until: Option<Instant>,
}

impl Bucket {
    fn new(capacity: f64, refill_per_ms: f64) -> Self {
        Self {
            tokens: capacity,
            capacity,
            refill_per_ms,
            last_refill: Instant::now(),
            blocked_until: None,
        }
    }

    fn refill(&mut self, now: Instant) {
        if now <= self.last_refill {
            return;
        }
        let elapsed = now.duration_since(self.last_refill).as_secs_f64() * 1_000.0;
        self.tokens = (self.tokens + elapsed * self.refill_per_ms).min(self.capacity);
        self.last_refill = now;
    }

    /// Milliseconds until this bucket allows one call.
    fn wait_ms(&mut self, now: Instant) -> f64 {
        self.refill(now);
        let mut wait = until_ms(self.blocked_until, now);
        if self.tokens < 1.0 {
            wait = wait.max(((1.0 - self.tokens) / self.refill_per_ms).ceil());
        }
        wait
    }

    fn block(&mut self, until: Instant) {
        self.blocked_until = Some(
            self.blocked_until
                .map_or(until, |current| current.max(until)),
        );
    }
}

fn until_ms(deadline: Option<Instant>, now: Instant) -> f64 {
    deadline.filter(|d| *d > now).map_or(0.0, |d| {
        (d.duration_since(now).as_secs_f64() * 1_000.0).ceil()
    })
}

#[derive(Debug, Default)]
struct LimiterState {
    methods: HashMap<String, Bucket>,
    channels: HashMap<String, Bucket>,
    global_blocked_until: Option<Instant>,
    total_retries: u64,
}

/// What a caller can read about the limiter (`SlackRateLimitQueueStats`, minus the queue length).
#[derive(Debug, Clone, PartialEq)]
pub struct RateLimiterStats {
    pub total_retries: u64,
    pub shutdown: bool,
}

/// The per-connection Web API rate limiter (`SlackRateLimitQueue`).
pub struct RateLimiter {
    state: Mutex<LimiterState>,
    lanes: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    shutdown: watch::Sender<Option<String>>,
    max_retries: u32,
    default_retry_after_ms: u64,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_429_RETRIES, DEFAULT_RETRY_AFTER_MS)
    }
}

impl RateLimiter {
    pub fn new(max_retries: u32, default_retry_after_ms: u64) -> Self {
        Self {
            state: Mutex::default(),
            lanes: Mutex::default(),
            shutdown: watch::channel(None).0,
            max_retries,
            default_retry_after_ms,
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, LimiterState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn stats(&self) -> RateLimiterStats {
        RateLimiterStats {
            total_retries: self.state().total_retries,
            shutdown: self.shutdown_reason().is_some(),
        }
    }

    pub fn shutdown_reason(&self) -> Option<String> {
        self.shutdown.borrow().clone()
    }

    fn shutdown_error(&self) -> SlackError {
        SlackError::shutdown(&self.shutdown_reason().unwrap_or_else(|| "aborted".into()))
    }

    /// Pauses every lane for `duration` (a workspace-wide backoff).
    pub fn pause_global(&self, duration: Duration) {
        let until = Instant::now() + duration;
        let mut state = self.state();
        state.global_blocked_until = Some(
            state
                .global_blocked_until
                .map_or(until, |current| current.max(until)),
        );
    }

    /// Fails every waiting and running call with a shutdown error. Idempotent: the first reason
    /// stays.
    pub fn abort_all(&self, reason: &str) {
        self.shutdown.send_modify(|current| {
            if current.is_none() {
                *current = Some(reason.to_owned());
            }
        });
    }

    fn lane(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut lanes = self.lanes.lock().unwrap_or_else(|p| p.into_inner());
        lanes.entry(key.to_owned()).or_default().clone()
    }

    fn release_lane(&self, key: &str, lane: Arc<tokio::sync::Mutex<()>>) {
        let mut lanes = self.lanes.lock().unwrap_or_else(|p| p.into_inner());
        // Only the map and this caller hold it: nobody waits in this lane any more.
        if Arc::strong_count(&lane) <= 2 {
            lanes.remove(key);
        }
    }

    /// Runs `attempt` (called with the 1-based attempt number) under the method's buckets, in
    /// order within its lane, retrying a 429 after its Retry-After.
    pub async fn run<T, F, Fut>(
        &self,
        method: &str,
        channel_id: Option<&str>,
        mut attempt: F,
    ) -> Result<T, SlackError>
    where
        F: FnMut(u32) -> Fut,
        Fut: Future<Output = Result<T, SlackError>>,
    {
        if self.shutdown_reason().is_some() {
            return Err(self.shutdown_error());
        }
        let policy = resolve_method_policy(method);
        let channel = channel_id.filter(|c| !c.is_empty());
        let lane_key = match (policy.per_channel_min_interval_ms, channel) {
            (Some(_), Some(channel)) => format!("channel:{channel}"),
            _ => format!("method:{method}"),
        };
        let lane = self.lane(&lane_key);
        let result = self
            .run_in_lane(&lane, method, channel, &policy, &mut attempt)
            .await;
        self.release_lane(&lane_key, lane);
        result
    }

    async fn run_in_lane<T, F, Fut>(
        &self,
        lane: &tokio::sync::Mutex<()>,
        method: &str,
        channel: Option<&str>,
        policy: &MethodPolicy,
        attempt: &mut F,
    ) -> Result<T, SlackError>
    where
        F: FnMut(u32) -> Fut,
        Fut: Future<Output = Result<T, SlackError>>,
    {
        let mut shutdown = self.shutdown.subscribe();
        let _turn = tokio::select! {
            turn = lane.lock() => turn,
            () = until_shutdown(&mut shutdown) => return Err(self.shutdown_error()),
        };
        let mut tries = 0u32;
        loop {
            self.wait_for_slot(method, channel, policy, &mut shutdown)
                .await?;
            tries += 1;
            let outcome = tokio::select! {
                outcome = attempt(tries) => outcome,
                () = until_shutdown(&mut shutdown) => return Err(self.shutdown_error()),
            };
            let error = match outcome {
                Ok(value) => return Ok(value),
                Err(_) if self.shutdown_reason().is_some() => return Err(self.shutdown_error()),
                Err(error) => error,
            };
            let SlackError::RateLimited {
                retry_after_header,
                retry_after_ms,
                is_global,
                ..
            } = &error
            else {
                return Err(error);
            };
            let wait_ms = match retry_after_ms {
                Some(ms) => (*ms).min(MAX_RETRY_AFTER_MS),
                None => {
                    parse_retry_after_ms(retry_after_header.as_deref(), self.default_retry_after_ms)
                }
            };
            self.block(method, channel, policy, wait_ms, *is_global);
            if tries <= self.max_retries {
                self.state().total_retries += 1;
                continue;
            }
            return Err(SlackError::RetriesExhausted {
                method: method.to_owned(),
                attempts: tries,
                retry_after_ms: wait_ms,
            });
        }
    }

    fn block(
        &self,
        method: &str,
        channel: Option<&str>,
        policy: &MethodPolicy,
        wait_ms: u64,
        global: bool,
    ) {
        let until = Instant::now() + Duration::from_millis(wait_ms);
        let mut state = self.state();
        method_bucket(&mut state, method, policy).block(until);
        if let (Some(interval), Some(channel)) = (policy.per_channel_min_interval_ms, channel) {
            channel_bucket(&mut state, channel, interval).block(until);
        }
        if global {
            state.global_blocked_until = Some(
                state
                    .global_blocked_until
                    .map_or(until, |current| current.max(until)),
            );
        }
    }

    async fn wait_for_slot(
        &self,
        method: &str,
        channel: Option<&str>,
        policy: &MethodPolicy,
        shutdown: &mut watch::Receiver<Option<String>>,
    ) -> Result<(), SlackError> {
        loop {
            if self.shutdown_reason().is_some() {
                return Err(self.shutdown_error());
            }
            let wait_ms = {
                let mut state = self.state();
                let now = Instant::now();
                let global = until_ms(state.global_blocked_until, now);
                let mut wait = global.max(method_bucket(&mut state, method, policy).wait_ms(now));
                if let (Some(interval), Some(channel)) =
                    (policy.per_channel_min_interval_ms, channel)
                {
                    wait = wait.max(channel_bucket(&mut state, channel, interval).wait_ms(now));
                }
                if wait <= 0.0 {
                    let bucket = method_bucket(&mut state, method, policy);
                    bucket.tokens = (bucket.tokens - 1.0).max(0.0);
                    if let (Some(interval), Some(channel)) =
                        (policy.per_channel_min_interval_ms, channel)
                    {
                        let bucket = channel_bucket(&mut state, channel, interval);
                        bucket.tokens = (bucket.tokens - 1.0).max(0.0);
                    }
                    return Ok(());
                }
                wait
            };
            tokio::select! {
                () = tokio::time::sleep(Duration::from_millis(wait_ms as u64)) => {}
                () = until_shutdown(shutdown) => return Err(self.shutdown_error()),
            }
        }
    }
}

fn method_bucket<'a>(
    state: &'a mut LimiterState,
    method: &str,
    policy: &MethodPolicy,
) -> &'a mut Bucket {
    state
        .methods
        .entry(method.to_owned())
        .or_insert_with(|| Bucket::new(policy.burst, policy.requests_per_minute / 60_000.0))
}

fn channel_bucket<'a>(
    state: &'a mut LimiterState,
    channel: &str,
    interval_ms: u64,
) -> &'a mut Bucket {
    state
        .channels
        .entry(channel.to_owned())
        .or_insert_with(|| Bucket::new(1.0, 1.0 / interval_ms.max(1) as f64))
}

/// Resolves once the limiter is shut down.
async fn until_shutdown(rx: &mut watch::Receiver<Option<String>>) {
    // The sender lives as long as the limiter that is awaiting this: an error cannot happen
    // while it runs, and if it did the call stops (fail closed).
    let _ = rx.wait_for(Option::is_some).await;
}

#[cfg(test)]
#[path = "rate_limit_tests.rs"]
mod tests;
