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
