//! Bounded native or window-list stability observation after an action.
use super::observe::CELL_RESERVE_MS;
use super::windows::{listing_proves_absent, parse_window_list, window_stability_signature};
use crate::cua::screen_error::{ScreenRunError, fail};
use async_trait::async_trait;
use serde_json::{Map, Value, json};

pub const DEFAULT_SETTLE_QUIET_MS: u64 = 150;
pub const MIN_SETTLE_QUIET_MS: u64 = 50;
pub const MAX_SETTLE_QUIET_MS: u64 = 2_000;
pub const DEFAULT_SETTLE_TIMEOUT_MS: u64 = 1_000;
pub const MIN_SETTLE_TIMEOUT_MS: u64 = 100;
pub const MAX_SETTLE_TIMEOUT_MS: u64 = 5_000;
pub const SETTLE_POLL_MS: u64 = 50;
/// The quiet period and longest wait of the Windows UI Automation listeners.
pub const UIA_SETTLE_QUIET_MS: u64 = 200;
pub const UIA_SETTLE_MAX_MS: u64 = 1_500;

/// Bounds for the driver's UI Automation settle: at least its quiet period, never past its longest
/// wait nor the time the caller has.
pub fn uia_settle_bounds(quiet_ms: u64, timeout_ms: u64) -> (u64, u64) {
    let timeout = timeout_ms.min(UIA_SETTLE_MAX_MS);
    (quiet_ms.max(UIA_SETTLE_QUIET_MS).min(timeout), timeout)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSettleOptions {
    pub quiet_ms: u64,
    pub timeout_ms: u64,
}
impl WindowSettleOptions {
    pub fn from_args(args: &Map<String, Value>) -> Option<Self> {
        let wait = args.get("waitForSettle");
        if args.get("settle") != Some(&Value::Bool(true))
            && wait != Some(&Value::Bool(true))
            && !wait.is_some_and(Value::is_object)
        {
            return None;
        }
        let opts = wait.and_then(Value::as_object);
        let timeout_ms = opts
            .and_then(|v| v.get("timeoutMs"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_SETTLE_TIMEOUT_MS)
            .clamp(MIN_SETTLE_TIMEOUT_MS, MAX_SETTLE_TIMEOUT_MS);
        let quiet_ms = opts
            .and_then(|v| v.get("quietMs"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_SETTLE_QUIET_MS)
            .clamp(MIN_SETTLE_QUIET_MS, MAX_SETTLE_QUIET_MS)
            .min(timeout_ms);
        Some(Self {
            quiet_ms,
            timeout_ms,
        })
    }
}

#[async_trait]
pub trait SettleProbe: Send + Sync {
    async fn try_native_settle(
        &self,
        pid: u64,
        window_id: u64,
        quiet_ms: u64,
        timeout_ms: u64,
        deadline_ms: i64,
    ) -> Option<Result<Value, Box<ScreenRunError>>>;
    async fn list_windows(&self, pid: u64, deadline_ms: i64) -> Result<Value, Box<ScreenRunError>>;
    fn now_ms(&self) -> i64;
    async fn sleep_ms(&self, ms: i64);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowSettleOutcome {
    pub settled: bool,
    pub outcome: &'static str,
    pub reason: &'static str,
    pub observed_quiet_ms: u64,
    pub samples: usize,
    /// How the answer was reached: uia_native (Windows events), native, or bounded_poll.
    pub mode: &'static str,
}
impl WindowSettleOutcome {
    pub fn to_json(&self) -> Value {
        json!({"settled": self.settled, "outcome": self.outcome, "reason": self.reason, "observed_quiet_ms": self.observed_quiet_ms, "samples": self.samples, "settleMode": self.mode})
    }
}
fn outcome(
    outcome: &'static str,
    reason: &'static str,
    quiet: u64,
    samples: usize,
) -> WindowSettleOutcome {
    WindowSettleOutcome {
        settled: outcome == "settled",
        outcome,
        reason,
        observed_quiet_ms: quiet,
        samples,
        mode: "bounded_poll",
    }
}
/// [outcome] as the driver's own event listeners reported it.
fn native_outcome(
    result: &'static str,
    reason: &'static str,
    quiet: u64,
    samples: usize,
) -> WindowSettleOutcome {
    WindowSettleOutcome {
        mode: if cfg!(windows) {
            "uia_native"
        } else {
            "native"
        },
        ..outcome(result, reason, quiet, samples)
    }
}

pub async fn wait_for_window_settle(
    probe: &dyn SettleProbe,
    pid: u64,
    window_id: u64,
    opts: WindowSettleOptions,
    deadline_ms: i64,
) -> Result<WindowSettleOutcome, Box<ScreenRunError>> {
    let timeout_ms = opts
        .timeout_ms
        .clamp(MIN_SETTLE_TIMEOUT_MS, MAX_SETTLE_TIMEOUT_MS);
    let quiet_ms = opts
        .quiet_ms
        .clamp(MIN_SETTLE_QUIET_MS, MAX_SETTLE_QUIET_MS)
        .min(timeout_ms);
    let start = probe.now_ms();
    let end = deadline_ms
        .saturating_sub(CELL_RESERVE_MS)
        .min(start.saturating_add(timeout_ms as i64));
    if end.saturating_sub(start) < quiet_ms as i64 {
        return Ok(outcome("pending", "deadline", 0, 0));
    }
    if let Some(reply) = probe
        .try_native_settle(pid, window_id, quiet_ms, (end - start) as u64, deadline_ms)
        .await
    {
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) if error.code == "unsupported" => {
                json!({"settle":{"outcome":"unsupported"}})
            }
            Err(error) => return Err(error),
        };
        let settle = reply.get("settle").unwrap_or(&reply);
        let result = settle.get("outcome").and_then(Value::as_str);
        if result != Some("unsupported") {
            let quiet = settle
                .get("observed_quiet_ms")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let samples = settle.get("samples").and_then(Value::as_u64).unwrap_or(0) as usize;
            return match result {
                Some("settled") => Ok(native_outcome("settled", "quiet_window", quiet, samples)),
                Some("destroyed") => Ok(native_outcome(
                    "destroyed",
                    if settle.get("reason").and_then(Value::as_str) == Some("window_destroyed") {
                        "window_destroyed"
                    } else {
                        "window_id_not_found"
                    },
                    quiet,
                    samples,
                )),
                Some("pending") => Ok(native_outcome("pending", "deadline", quiet, samples)),
                _ => Err(Box::new(fail(
                    "downstream_failure",
                    "The native settle reply was invalid; observe the window.",
                ))),
            };
        }
    }
    let mut previous = None;
    let mut quiet_since = probe.now_ms();
    let mut samples = 0;
    loop {
        let now = probe.now_ms();
        if now >= end {
            return Ok(outcome(
                "pending",
                "deadline",
                now.saturating_sub(quiet_since) as u64,
                samples,
            ));
        }
        let reply = probe
            .list_windows(pid, end.saturating_add(CELL_RESERVE_MS))
            .await?;
        samples += 1;
        let list = parse_window_list(Some(&reply), pid, None);
        let signature = list
            .as_deref()
            .and_then(|v| window_stability_signature(v, window_id));
        let now = probe.now_ms();
        if list.is_some() && signature.is_none() && listing_proves_absent(Some(&reply), window_id) {
            return Ok(outcome("destroyed", "window_id_not_found", 0, samples));
        }
        if signature.is_some() && signature == previous {
            let quiet = now.saturating_sub(quiet_since) as u64;
            if quiet >= quiet_ms {
                return Ok(outcome("settled", "quiet_window", quiet, samples));
            }
        } else {
            quiet_since = now;
            previous = signature;
        }
        let remaining = end.saturating_sub(probe.now_ms());
        if remaining <= 0 {
            return Ok(outcome(
                "pending",
                "deadline",
                probe.now_ms().saturating_sub(quiet_since) as u64,
                samples,
            ));
        }
        probe.sleep_ms(remaining.min(SETTLE_POLL_MS as i64)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicI64, AtomicUsize, Ordering},
    };
    struct Probe {
        now: AtomicI64,
        calls: AtomicUsize,
        native: Mutex<Option<Result<Value, Box<ScreenRunError>>>>,
        replies: Mutex<Vec<Value>>,
    }
    impl Probe {
        fn new(replies: Vec<Value>) -> Self {
            Self {
                now: AtomicI64::new(0),
                calls: AtomicUsize::new(0),
                native: Mutex::new(None),
                replies: Mutex::new(replies),
            }
        }
    }
    #[async_trait]
    impl SettleProbe for Probe {
        async fn try_native_settle(
            &self,
            _: u64,
            _: u64,
            _: u64,
            _: u64,
            _: i64,
        ) -> Option<Result<Value, Box<ScreenRunError>>> {
            self.native.lock().unwrap().take()
        }
        async fn list_windows(&self, _: u64, _: i64) -> Result<Value, Box<ScreenRunError>> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            let replies = self.replies.lock().unwrap();
            Ok(replies[n.min(replies.len() - 1)].clone())
        }
        fn now_ms(&self) -> i64 {
            self.now.load(Ordering::SeqCst)
        }
        async fn sleep_ms(&self, ms: i64) {
            self.now.fetch_add(ms, Ordering::SeqCst);
        }
    }
    fn opts() -> WindowSettleOptions {
        WindowSettleOptions {
            quiet_ms: 100,
            timeout_ms: 300,
        }
    }
    fn window(title: &str) -> Value {
        json!({"windows":[{"window_id":7,"pid":42,"title":title}]})
    }
    #[test]
    fn uia_bounds_keep_the_quiet_period_inside_the_wait() {
        assert_eq!(uia_settle_bounds(150, 1_000), (200, 1_000));
        assert_eq!(uia_settle_bounds(400, 5_000), (400, 1_500));
        assert_eq!(uia_settle_bounds(2_000, 5_000), (1_500, 1_500));
        assert_eq!(uia_settle_bounds(150, 120), (120, 120));
    }
    #[tokio::test]
    async fn the_reply_says_how_it_settled() {
        let probe = Probe::new(vec![window("a")]);
        let polled = wait_for_window_settle(&probe, 42, 7, opts(), 3000)
            .await
            .unwrap();
        assert_eq!(polled.to_json()["settleMode"], "bounded_poll");
        *probe.native.lock().unwrap() = Some(Ok(json!({"settle":{"outcome":"settled"}})));
        let native = wait_for_window_settle(&probe, 42, 7, opts(), 6000)
            .await
            .unwrap();
        assert_ne!(native.to_json()["settleMode"], "bounded_poll");
    }
    #[test]
    fn options_bound_and_enable() {
        assert_eq!(WindowSettleOptions::from_args(&Map::new()), None);
        let args = json!({"waitForSettle":{"quietMs":9999,"timeoutMs":100}});
        assert_eq!(
            WindowSettleOptions::from_args(args.as_object().unwrap()),
            Some(WindowSettleOptions {
                quiet_ms: 100,
                timeout_ms: 100
            })
        );
    }
    #[tokio::test]
    async fn polling_restarts_quiet_period_and_reports_absence() {
        let probe = Probe::new(vec![window("a"), window("b"), window("b")]);
        let result = wait_for_window_settle(&probe, 42, 7, opts(), 3000)
            .await
            .unwrap();
        assert_eq!(
            (result.outcome, result.observed_quiet_ms, result.samples),
            ("settled", 100, 4)
        );
        let probe = Probe::new(vec![json!({"windows":[]})]);
        assert_eq!(
            wait_for_window_settle(&probe, 42, 7, opts(), 3000)
                .await
                .unwrap()
                .outcome,
            "destroyed"
        );
        let probe = Probe::new(vec![json!({"windows":[], "enumeration_complete":false})]);
        assert_eq!(
            wait_for_window_settle(&probe, 42, 7, opts(), 3000)
                .await
                .unwrap()
                .outcome,
            "pending"
        );
    }
    #[tokio::test]
    async fn native_and_deadline() {
        let probe = Probe::new(vec![window("a")]);
        let pending = wait_for_window_settle(&probe, 42, 7, opts(), 1550)
            .await
            .unwrap();
        assert_eq!(
            (pending.reason, probe.calls.load(Ordering::SeqCst)),
            ("deadline", 0)
        );
        *probe.native.lock().unwrap() = Some(Ok(
            json!({"settle":{"outcome":"settled","observed_quiet_ms":110}}),
        ));
        assert_eq!(
            wait_for_window_settle(&probe, 42, 7, opts(), 3000)
                .await
                .unwrap()
                .observed_quiet_ms,
            110
        );
        *probe.native.lock().unwrap() = Some(Err(Box::new(fail("screen_locked", "stop"))));
        assert_eq!(
            wait_for_window_settle(&probe, 42, 7, opts(), 3000)
                .await
                .unwrap_err()
                .code,
            "screen_locked"
        );
        *probe.native.lock().unwrap() = Some(Ok(json!({"settle":{"outcome":"unsupported"}})));
        assert_eq!(
            wait_for_window_settle(&probe, 42, 7, opts(), 3000)
                .await
                .unwrap()
                .outcome,
            "settled"
        );
    }
}
