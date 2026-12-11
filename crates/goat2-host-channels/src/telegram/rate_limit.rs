//! Telegram outbound rate limiter: per-chat (1 msg/s), per-group (20 msg/min), global
//! (30 msg/s), and `parameters.retry_after` backoff tracking & persistence hooks.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::watch;

/// Telegram documented global broadcast ceiling: 30 messages/second across all chats.
pub const DEFAULT_GLOBAL_MAX_PER_SEC: usize = 30;
/// Telegram documented per-chat ceiling: 1 message/second.
pub const DEFAULT_PER_CHAT_MIN_INTERVAL_MS: u64 = 1_000;
/// Telegram documented per-group ceiling: 20 messages/minute.
pub const DEFAULT_PER_GROUP_MAX_PER_MIN: usize = 20;
/// Maximum `retry_after` duration accepted from Telegram (5 minutes).
pub const MAX_RETRY_AFTER_MS: u64 = 300_000;

const GLOBAL_WINDOW_MS: u64 = 1_000;
const GROUP_WINDOW_MS: u64 = 60_000;

/// Returns `true` when a Telegram `chat_id` refers to a group, supergroup, or channel (`< 0`).
pub fn is_group_chat_id(chat_id: i64) -> bool {
    chat_id < 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TelegramRateLimitConfig {
    pub global_max_per_sec: usize,
    pub per_chat_min_interval_ms: u64,
    pub per_group_max_per_min: usize,
    pub max_retry_after_ms: u64,
}

impl Default for TelegramRateLimitConfig {
    fn default() -> Self {
        Self {
            global_max_per_sec: DEFAULT_GLOBAL_MAX_PER_SEC,
            per_chat_min_interval_ms: DEFAULT_PER_CHAT_MIN_INTERVAL_MS,
            per_group_max_per_min: DEFAULT_PER_GROUP_MAX_PER_MIN,
            max_retry_after_ms: MAX_RETRY_AFTER_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TelegramRateLimitError {
    #[error("telegram rate limiter shut down: {0}")]
    Shutdown(String),
}

#[derive(Debug, Default)]
struct LimiterState {
    global_timestamps_ms: VecDeque<u64>,
    per_chat_last_ms: HashMap<i64, u64>,
    per_group_timestamps_ms: HashMap<i64, VecDeque<u64>>,
    per_chat_retry_after_until_ms: HashMap<i64, u64>,
    global_retry_after_until_ms: Option<u64>,
}

/// Thread-safe Telegram Bot API rate limiter supporting both deterministic clock checks (tests,
/// outbox scheduling) and async paced acquisition.
pub struct TelegramRateLimiter {
    config: TelegramRateLimitConfig,
    state: Mutex<LimiterState>,
    shutdown: watch::Sender<Option<String>>,
}

impl Default for TelegramRateLimiter {
    fn default() -> Self {
        Self::new(TelegramRateLimitConfig::default())
    }
}

impl TelegramRateLimiter {
    pub fn new(config: TelegramRateLimitConfig) -> Self {
        Self {
            config: TelegramRateLimitConfig {
                global_max_per_sec: config.global_max_per_sec.max(1),
                per_chat_min_interval_ms: config.per_chat_min_interval_ms.max(1),
                per_group_max_per_min: config.per_group_max_per_min.max(1),
                max_retry_after_ms: config.max_retry_after_ms.max(1_000),
            },
            state: Mutex::default(),
            shutdown: watch::channel(None).0,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, LimiterState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Cancels all waiting async acquisitions with `reason`.
    pub fn abort_all(&self, reason: &str) {
        self.shutdown.send_modify(|cur| {
            if cur.is_none() {
                *cur = Some(reason.to_owned());
            }
        });
    }

    /// Records a Telegram `parameters.retry_after` response (seconds) and returns the computed
    /// `blocked_until_ms` timestamp so callers can persist it into SQLite/outbox scheduling.
    pub fn record_retry_after(
        &self,
        chat_id: Option<i64>,
        retry_after_secs: u64,
        now_ms: u64,
    ) -> u64 {
        let delay_ms = retry_after_secs
            .saturating_mul(1_000)
            .clamp(1_000, self.config.max_retry_after_ms);
        let until = now_ms.saturating_add(delay_ms);
        let mut st = self.lock();
        match chat_id {
            Some(cid) => {
                let entry = st.per_chat_retry_after_until_ms.entry(cid).or_insert(0);
                if until > *entry {
                    *entry = until;
                }
                *entry
            }
            None => {
                let next = st
                    .global_retry_after_until_ms
                    .map_or(until, |cur| cur.max(until));
                st.global_retry_after_until_ms = Some(next);
                next
            }
        }
    }

    /// Restores a persisted `retry_after` deadline (e.g. across process restarts).
    pub fn restore_retry_after(&self, chat_id: Option<i64>, blocked_until_ms: u64) {
        let mut st = self.lock();
        match chat_id {
            Some(cid) => {
                let entry = st.per_chat_retry_after_until_ms.entry(cid).or_insert(0);
                if blocked_until_ms > *entry {
                    *entry = blocked_until_ms;
                }
            }
            None => {
                st.global_retry_after_until_ms = Some(
                    st.global_retry_after_until_ms
                        .map_or(blocked_until_ms, |cur| cur.max(blocked_until_ms)),
                );
            }
        }
    }

    /// Returns the active `retry_after` deadline for `chat_id` (considering global backoff too).
    pub fn blocked_until_ms(&self, chat_id: i64, now_ms: u64) -> Option<u64> {
        let st = self.lock();
        let global = st.global_retry_after_until_ms.filter(|&t| t > now_ms);
        let per_chat = st
            .per_chat_retry_after_until_ms
            .get(&chat_id)
            .copied()
            .filter(|&t| t > now_ms);
        match (global, per_chat) {
            (Some(g), Some(c)) => Some(g.max(c)),
            (Some(g), None) => Some(g),
            (None, Some(c)) => Some(c),
            (None, None) => None,
        }
    }

    /// Snapshots all unexpired `retry_after` deadlines for durable persistence.
    pub fn snapshot_retry_afters(&self, now_ms: u64) -> (Option<u64>, Vec<(i64, u64)>) {
        let st = self.lock();
        let global = st.global_retry_after_until_ms.filter(|&t| t > now_ms);
        let mut chats: Vec<(i64, u64)> = st
            .per_chat_retry_after_until_ms
            .iter()
            .filter(|(_, until)| **until > now_ms)
            .map(|(&cid, &until)| (cid, until))
            .collect();
        chats.sort_by_key(|(cid, _)| *cid);
        (global, chats)
    }

    /// Computes required wait in ms before sending to `chat_id` without consuming a slot.
    pub fn check_delay_ms(&self, chat_id: i64, is_group: bool, now_ms: u64) -> u64 {
        let mut st = self.lock();
        compute_wait_ms(&self.config, &mut st, chat_id, is_group, now_ms)
    }

    /// Atomically attempts to acquire a send slot at `now_ms`.
    /// Returns `Ok(())` when acquired, or `Err(wait_ms)` when throttled.
    pub fn try_acquire(&self, chat_id: i64, is_group: bool, now_ms: u64) -> Result<(), u64> {
        let mut st = self.lock();
        let wait = compute_wait_ms(&self.config, &mut st, chat_id, is_group, now_ms);
        if wait > 0 {
            return Err(wait);
        }
        st.global_timestamps_ms.push_back(now_ms);
        st.per_chat_last_ms.insert(chat_id, now_ms);
        if is_group {
            st.per_group_timestamps_ms
                .entry(chat_id)
                .or_default()
                .push_back(now_ms);
        }
        Ok(())
    }

    /// Waits asynchronously until a send slot is available for `chat_id` or the limiter shuts down.
    pub async fn acquire_async(
        &self,
        chat_id: i64,
        is_group: bool,
    ) -> Result<(), TelegramRateLimitError> {
        let mut rx = self.shutdown.subscribe();
        loop {
            if let Some(reason) = rx.borrow().clone() {
                return Err(TelegramRateLimitError::Shutdown(reason));
            }
            let now_ms = current_unix_ms();
            match self.try_acquire(chat_id, is_group, now_ms) {
                Ok(()) => return Ok(()),
                Err(wait_ms) => {
                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_millis(wait_ms.max(1))) => {}
                        res = rx.wait_for(Option::is_some) => {
                            let reason = res
                                .ok()
                                .and_then(|v| v.clone())
                                .unwrap_or_else(|| "aborted".into());
                            return Err(TelegramRateLimitError::Shutdown(reason));
                        }
                    }
                }
            }
        }
    }
}

fn compute_wait_ms(
    config: &TelegramRateLimitConfig,
    st: &mut LimiterState,
    chat_id: i64,
    is_group: bool,
    now_ms: u64,
) -> u64 {
    let mut wait = 0u64;

    // 1. Explicit Telegram retry_after deadlines (global + per-chat).
    if let Some(until) = st.global_retry_after_until_ms {
        if until > now_ms {
            wait = wait.max(until - now_ms);
        } else {
            st.global_retry_after_until_ms = None;
        }
    }
    if let Some(&until) = st.per_chat_retry_after_until_ms.get(&chat_id) {
        if until > now_ms {
            wait = wait.max(until - now_ms);
        } else {
            st.per_chat_retry_after_until_ms.remove(&chat_id);
        }
    }

    // 2. Global ceiling: 30 msg / sec.
    let global_cutoff = now_ms.saturating_sub(GLOBAL_WINDOW_MS);
    while st
        .global_timestamps_ms
        .front()
        .is_some_and(|&ts| ts <= global_cutoff)
    {
        st.global_timestamps_ms.pop_front();
    }
    if st.global_timestamps_ms.len() >= config.global_max_per_sec
        && let Some(&oldest) = st.global_timestamps_ms.front()
    {
        let ready_at = oldest.saturating_add(GLOBAL_WINDOW_MS);
        wait = wait.max(ready_at.saturating_sub(now_ms).max(1));
    }

    // 3. Per-chat ceiling: 1 msg / sec.
    if let Some(&last) = st.per_chat_last_ms.get(&chat_id) {
        let ready_at = last.saturating_add(config.per_chat_min_interval_ms);
        if ready_at > now_ms {
            wait = wait.max(ready_at - now_ms);
        }
    }

    // 4. Per-group ceiling: 20 msg / min.
    if is_group {
        let group_cutoff = now_ms.saturating_sub(GROUP_WINDOW_MS);
        let q = st.per_group_timestamps_ms.entry(chat_id).or_default();
        while q.front().is_some_and(|&ts| ts <= group_cutoff) {
            q.pop_front();
        }
        if q.len() >= config.per_group_max_per_min
            && let Some(&oldest) = q.front()
        {
            let ready_at = oldest.saturating_add(GROUP_WINDOW_MS);
            wait = wait.max(ready_at.saturating_sub(now_ms).max(1));
        }
    }

    wait
}

fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u64::MAX as u128) as u64)
}
