//! Bounded native or window-list stability observation after an action.
use super::observe::CELL_RESERVE_MS;
use super::windows::{listing_proves_absent, parse_window_list, window_stability_signature};
use crate::cua::screen_error::{ScreenRunError, fail};
use async_trait::async_trait;
use serde_json::{Map, Value, json};

pub const DEFAULT_SETTLE_QUIET_MS: u64 = 80;
pub const MIN_SETTLE_QUIET_MS: u64 = 50;
pub const MAX_SETTLE_QUIET_MS: u64 = 2_000;
pub const DEFAULT_SETTLE_TIMEOUT_MS: u64 = 1_000;
pub const MIN_SETTLE_TIMEOUT_MS: u64 = 100;
pub const MAX_SETTLE_TIMEOUT_MS: u64 = 5_000;
/// How long a window that never goes quiet is waited for, from its first change.
pub const DEFAULT_NOISY_CEILING_MS: u64 = 600;
pub const MIN_NOISY_CEILING_MS: u64 = 100;
pub const SETTLE_POLL_MS: u64 = 16;
/// The part of a native refusal's reason a reply keeps. The helper lists the failed checks first.
const NATIVE_REASON_MAX_CHARS: usize = 160;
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
    pub noisy_ceiling_ms: u64,
}
impl Default for WindowSettleOptions {
    fn default() -> Self {
        Self {
            quiet_ms: DEFAULT_SETTLE_QUIET_MS,
            timeout_ms: DEFAULT_SETTLE_TIMEOUT_MS,
            noisy_ceiling_ms: DEFAULT_NOISY_CEILING_MS,
        }
    }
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
        // A caller that asks for a longer quiet period than the default ceiling gets all of it.
        let noisy_ceiling_ms = opts
            .and_then(|v| v.get("noisyCeilingMs"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_NOISY_CEILING_MS.max(quiet_ms))
            .clamp(MIN_NOISY_CEILING_MS, timeout_ms);
        Some(Self {
            quiet_ms,
            timeout_ms,
            noisy_ceiling_ms,
        })
    }
}

#[async_trait]
pub trait SettleProbe: Send + Sync {
    /// The driver's own event listeners, or None when they cannot answer. The options' timeout is
    /// already cut to the time the caller has.
    async fn try_native_settle(
        &self,
        pid: u64,
        window_id: u64,
        opts: WindowSettleOptions,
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
    /// The window's browser tab was still loading when it was last asked.
    pub page_loading: bool,
    /// Why the native listeners could not watch the window, when the window list answered instead.
    pub native_reason: Option<String>,
}
impl WindowSettleOutcome {
    pub fn to_json(&self) -> Value {
        let mut value = json!({"settled": self.settled, "outcome": self.outcome, "reason": self.reason, "observed_quiet_ms": self.observed_quiet_ms, "samples": self.samples, "settleMode": self.mode});
        if self.page_loading {
            value["pageLoading"] = json!(true);
        }
        if let Some(reason) = &self.native_reason {
            value["nativeReason"] = json!(reason);
        }
        value
    }

    /// Window events, not only the window list, showed the window quiet for this long.
    pub fn native_quiet_ms(&self) -> Option<u64> {
        (self.settled && self.mode != "bounded_poll").then_some(self.observed_quiet_ms)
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
        page_loading: false,
        native_reason: None,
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
    let noisy_ceiling_ms = opts
        .noisy_ceiling_ms
        .clamp(MIN_NOISY_CEILING_MS, timeout_ms);
    let start = probe.now_ms();
    let end = deadline_ms
        .saturating_sub(CELL_RESERVE_MS)
        .min(start.saturating_add(timeout_ms as i64));
    // The native listeners refuse a wait shorter than their minimum timeout.
    if end.saturating_sub(start) < quiet_ms.max(MIN_SETTLE_TIMEOUT_MS) as i64 {
        return Ok(outcome("pending", "deadline", 0, 0));
    }
    let available_ms = (end - start) as u64;
    let native_opts = WindowSettleOptions {
        quiet_ms,
        timeout_ms: available_ms,
        noisy_ceiling_ms: noisy_ceiling_ms.min(available_ms),
    };
    let mut native_reason = None;
    if let Some(reply) = probe
        .try_native_settle(pid, window_id, native_opts, deadline_ms)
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
            let reason = settle.get("reason").and_then(Value::as_str);
            let answer = match result {
                Some("settled") if reason == Some("noisy_ceiling") => {
                    native_outcome("settled", "noisy_ceiling", quiet, samples)
                }
                Some("settled") => native_outcome("settled", "quiet_window", quiet, samples),
                Some("destroyed") => native_outcome(
                    "destroyed",
                    if reason == Some("window_destroyed") {
                        "window_destroyed"
                    } else {
                        "window_id_not_found"
                    },
                    quiet,
                    samples,
                ),
                Some("pending") => native_outcome("pending", "deadline", quiet, samples),
                _ => {
                    return Err(Box::new(fail(
                        "downstream_failure",
                        "The native settle reply was invalid; observe the window.",
                    )));
                }
            };
            return Ok(WindowSettleOutcome {
                page_loading: settle.get("page_loading") == Some(&Value::Bool(true)),
                ..answer
            });
        }
        native_reason = Some(
            settle
                .get("reason")
                .and_then(Value::as_str)
                .and_then(|reason| reason.split(",seen:").next())
                .unwrap_or("unsupported")
                .chars()
                .take(NATIVE_REASON_MAX_CHARS)
                .collect::<String>(),
        );
    }
    // The window list shows only that the window is there and keeps its title and place, so after a
    // native refusal it may still find the window quiet but never calls a changing one settled.
    let ceiling_ms = native_reason.is_none().then_some(noisy_ceiling_ms);
    let polled = poll_window_list(probe, pid, window_id, quiet_ms, ceiling_ms, end).await?;
    Ok(WindowSettleOutcome {
        native_reason,
        ..polled
    })
}

/// Settles on the window's entry in the window list, for a driver without event listeners.
async fn poll_window_list(
    probe: &dyn SettleProbe,
    pid: u64,
    window_id: u64,
    quiet_ms: u64,
    ceiling_ms: Option<u64>,
    end: i64,
) -> Result<WindowSettleOutcome, Box<ScreenRunError>> {
    let mut previous = None;
    let mut first_change_at: Option<i64> = None;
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
            if previous.is_some() {
                first_change_at.get_or_insert(now);
            }
            quiet_since = now;
            previous = signature;
        }
        // Only a listing that shows the window proves there is something to call settled.
        if previous.is_some()
            && let (Some(ceiling), Some(changed)) = (ceiling_ms, first_change_at)
            && now.saturating_sub(changed) >= ceiling as i64
        {
            let quiet = now.saturating_sub(quiet_since) as u64;
            return Ok(outcome("settled", "noisy_ceiling", quiet, samples));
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
        asked: Mutex<Option<WindowSettleOptions>>,
    }
    impl Probe {
        fn new(replies: Vec<Value>) -> Self {
            Self {
                now: AtomicI64::new(0),
                calls: AtomicUsize::new(0),
                native: Mutex::new(None),
                replies: Mutex::new(replies),
                asked: Mutex::new(None),
            }
        }
    }
    #[async_trait]
    impl SettleProbe for Probe {
        async fn try_native_settle(
            &self,
            _: u64,
            _: u64,
            opts: WindowSettleOptions,
            _: i64,
        ) -> Option<Result<Value, Box<ScreenRunError>>> {
            *self.asked.lock().unwrap() = Some(opts);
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
            noisy_ceiling_ms: 300,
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
                timeout_ms: 100,
                noisy_ceiling_ms: 100
            })
        );
        let parse = |wait: Value| {
            let args = json!({ "waitForSettle": wait });
            WindowSettleOptions::from_args(args.as_object().unwrap()).unwrap()
        };
        assert_eq!(parse(json!(true)), WindowSettleOptions::default());
        assert_eq!(
            WindowSettleOptions::default(),
            WindowSettleOptions {
                quiet_ms: 80,
                timeout_ms: 1_000,
                noisy_ceiling_ms: 600
            }
        );
        let ceiling = |wait: Value| parse(wait).noisy_ceiling_ms;
        assert_eq!(ceiling(json!({"noisyCeilingMs": 5})), 100);
        assert_eq!(ceiling(json!({"noisyCeilingMs": 9_000})), 1_000);
        assert_eq!(ceiling(json!({"noisyCeilingMs": 300, "quietMs": 500})), 300);
        assert_eq!(
            ceiling(json!({"quietMs": 900})),
            900,
            "the default ceiling leaves room for a longer quiet period"
        );
    }
    /// A window whose title changes at every read never goes quiet.
    fn restless(reads: usize) -> Vec<Value> {
        (0..reads).map(|n| window(&n.to_string())).collect()
    }
    #[tokio::test]
    async fn a_window_that_never_goes_quiet_settles_at_the_ceiling() {
        let probe = Probe::new(restless(200));
        let settled = wait_for_window_settle(&probe, 42, 7, WindowSettleOptions::default(), 9_000)
            .await
            .unwrap();
        assert_eq!(
            (settled.settled, settled.reason, settled.native_quiet_ms()),
            (true, "noisy_ceiling", None)
        );
        let took = probe.now_ms();
        assert!((600..=650).contains(&took), "took {took} ms");
    }
    #[tokio::test]
    async fn the_ceiling_needs_a_listed_window_and_willing_listeners() {
        // The listing stops proving the window is there after a change.
        let unknown = json!({"windows":[], "enumeration_complete":false});
        let probe = Probe::new(vec![window("a"), window("b"), unknown]);
        let pending = wait_for_window_settle(&probe, 42, 7, WindowSettleOptions::default(), 9_000)
            .await
            .unwrap();
        assert_eq!((pending.outcome, pending.reason), ("pending", "deadline"));
        // The listeners refused the window, which the reply says and the ceiling does not hide.
        let probe = Probe::new(restless(200));
        *probe.native.lock().unwrap() = Some(Ok(json!({"settle":{"outcome":"unsupported",
            "reason":"private_or_unknown_focus:tree_role:AXUnknown,seen:AXGroup:x3"}})));
        let refused = wait_for_window_settle(&probe, 42, 7, WindowSettleOptions::default(), 9_000)
            .await
            .unwrap();
        assert_eq!((refused.settled, refused.outcome), (false, "pending"));
        assert_eq!(
            refused.to_json()["nativeReason"],
            "private_or_unknown_focus:tree_role:AXUnknown"
        );
    }
    #[tokio::test]
    async fn native_reasons_and_bounds_pass_through() {
        let probe = Probe::new(vec![window("a")]);
        *probe.native.lock().unwrap() = Some(Ok(json!({"settle":{"outcome":"settled",
            "reason":"noisy_ceiling","observed_quiet_ms":12,"page_loading":true}})));
        let settled = wait_for_window_settle(&probe, 42, 7, WindowSettleOptions::default(), 9_000)
            .await
            .unwrap();
        assert_eq!((settled.settled, settled.reason), (true, "noisy_ceiling"));
        assert_eq!(settled.native_quiet_ms(), Some(12));
        assert_eq!(settled.to_json()["pageLoading"], true);
        assert_eq!(
            *probe.asked.lock().unwrap(),
            Some(WindowSettleOptions::default())
        );
        // 90 ms left: enough for the quiet period, too short for a native wait.
        *probe.asked.lock().unwrap() = None;
        let short =
            wait_for_window_settle(&probe, 42, 7, WindowSettleOptions::default(), 90 + 1_500)
                .await
                .unwrap();
        assert_eq!((short.outcome, short.samples), ("pending", 0));
        assert_eq!(*probe.asked.lock().unwrap(), None);
    }
    #[tokio::test]
    async fn polling_restarts_quiet_period_and_reports_absence() {
        let probe = Probe::new(vec![window("a"), window("b"), window("b")]);
        let result = wait_for_window_settle(&probe, 42, 7, opts(), 3000)
            .await
            .unwrap();
        assert_eq!(
            (result.outcome, result.observed_quiet_ms, result.samples),
            ("settled", 112, 9)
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
