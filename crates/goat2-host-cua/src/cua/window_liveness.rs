//! Whether a window still takes messages, asked before the driver works on it (Windows).
//!
//! UI Automation and most window calls send messages to the window's thread and wait for the answer. An app that hangs
//! never gives one, so the driver would sit in that call, and with it everything else that waits for the driver. A
//! WM_NULL does nothing in any app, so a window that answers one within [PROBE] is alive. A window that is only busy
//! gets [REFUSE_AFTER] to answer. After that, or at once when Windows itself already calls the app hung, the call is
//! refused as [NOT_RESPONDING] and nothing was sent.
//!
//! Only silence refuses. A window that is gone, or one that this user may not send to, is left to the driver, which has
//! its own answers for those. Other systems have no such call and refuse nothing.

use std::time::{Duration, Instant};

use cua_driver_contract::window_id::window_id_from_json;
use serde_json::{Value, json};

/// The refusal's code, for the driver's reply and for the agent.
pub const NOT_RESPONDING: &str = "window_not_responding";
/// How long one WM_NULL waits for its answer.
pub const PROBE: Duration = Duration::from_millis(250);
/// How long a window may stay silent before a call is refused.
pub const REFUSE_AFTER: Duration = Duration::from_secs(2);
/// What is left of a call's time to answer it once the probes are over.
#[cfg(windows)]
const TO_ANSWER: Duration = Duration::from_millis(50);

/// What one probe found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code, reason = "only Windows probes windows"))]
enum Answer {
    Answered,
    /// No answer in time.
    Silent,
    /// No answer, and Windows has seen none for so long that it calls the app hung.
    Hung,
    /// Nothing to go by: no such window, or no right to send to it.
    Unknown,
}

/// Probes until the window answers or stayed silent for "patience". True when it is to be refused.
#[cfg_attr(not(windows), allow(dead_code, reason = "only Windows probes windows"))]
fn stays_silent(patience: Duration, probe: impl Fn(Duration) -> Answer) -> bool {
    let started = Instant::now();
    loop {
        let left = patience.saturating_sub(started.elapsed());
        if left.is_zero() {
            return true;
        }
        let wait = PROBE.min(left);
        let asked = Instant::now();
        match probe(wait) {
            Answer::Answered | Answer::Unknown => return false,
            Answer::Hung => return true,
            // Windows can give up early.
            Answer::Silent => std::thread::sleep(wait.saturating_sub(asked.elapsed())),
        }
    }
}

/// Whether the window's app hangs. It takes up to [REFUSE_AFTER], but never past "deadline", and holds up no other task.
/// Without the time to tell a busy window from a hung one it says no, and the call ends at its deadline anyway.
pub async fn is_hung(window_id: u64, deadline: tokio::time::Instant) -> bool {
    #[cfg(windows)]
    {
        if super::uipi::window_owner_pid(window_id).is_none() {
            return false;
        }
        let until = deadline.into_std();
        // Its turn may come late, when other blocking work fills the threads for it.
        let probing = tokio::task::spawn_blocking(move || {
            let left = until.saturating_duration_since(Instant::now());
            let patience = REFUSE_AFTER.min(left.saturating_sub(TO_ANSWER));
            patience >= PROBE && stays_silent(patience, |wait| win::probe(window_id, wait))
        });
        let hung = tokio::time::timeout_at(deadline, probing).await;
        matches!(hung, Ok(Ok(true)))
    }
    #[cfg(not(windows))]
    {
        let _ = (window_id, deadline);
        false
    }
}

/// The window a driver call works on. Reads name it themselves, most inputs in their "target". None for a call that only
/// reads the driver's own state or its last picture.
pub fn target_of(tool: &str, args: &Value) -> Option<u64> {
    if tool == "zoom" || only_asks_for_the_window(tool, args) {
        return None;
    }
    [args.get("window_id"), args.pointer("/target/window_id")]
        .into_iter()
        .flatten()
        .find_map(window_id_from_json)
}

/// Whether a verify_state only asks if the window exists. An app that hangs while it closes must not end such a wait.
fn only_asks_for_the_window(tool: &str, args: &Value) -> bool {
    let expected = args.get("expect").and_then(Value::as_array);
    tool == "verify_state"
        && expected.is_some_and(|all| {
            !all.is_empty()
                && all.iter().all(|one| {
                    one.as_object()
                        .is_some_and(|fields| fields.keys().all(|key| key == "window"))
                })
        })
}

/// The driver envelope of a refused call.
pub fn refusal() -> Value {
    let message =
        "The app is not responding, so its window cannot be read or used; nothing was sent.";
    json!({
        "status": "not_started",
        "result": {
            "isError": true,
            "content": [{"type": "text", "text": message}],
            "structuredContent": {
                "dispatched": false,
                "effect": "refused",
                "code": NOT_RESPONDING,
                "refused": "targetRefused",
                "message": message,
            },
        },
    })
}

#[cfg(windows)]
mod win {
    use super::{Answer, Duration};

    const WM_NULL: u32 = 0;
    const SMTO_BLOCK: u32 = 0x0001;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;
    const SMTO_ERRORONEXIT: u32 = 0x0020;
    const ERROR_TIMEOUT: i32 = 1460;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendMessageTimeoutW(
            hwnd: isize,
            message: u32,
            wparam: usize,
            lparam: isize,
            flags: u32,
            timeout_ms: u32,
            result: *mut usize,
        ) -> isize;
        fn IsHungAppWindow(hwnd: isize) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetLastError(code: u32);
    }

    pub(super) fn probe(window_id: u64, wait: Duration) -> Answer {
        let Ok(hwnd) = isize::try_from(window_id) else {
            return Answer::Unknown;
        };
        let wait = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX).max(1);
        let flags = SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT;
        let mut result = 0;
        // SAFETY: WM_NULL carries no pointers, "result" is writable, and a stale handle only makes the call fail.
        let answered = unsafe {
            SetLastError(0);
            SendMessageTimeoutW(hwnd, WM_NULL, 0, 0, flags, wait, &mut result)
        };
        if answered != 0 {
            return Answer::Answered;
        }
        let error = std::io::Error::last_os_error().raw_os_error();
        // Windows leaves 0 for some timeouts. The app may also have ended meanwhile.
        if !matches!(error, Some(0 | ERROR_TIMEOUT))
            || crate::cua::uipi::window_owner_pid(window_id).is_none()
        {
            return Answer::Unknown;
        }
        // SAFETY: reads the state of a window handle, and a stale one answers no.
        if unsafe { IsHungAppWindow(hwnd) } != 0 {
            Answer::Hung
        } else {
            Answer::Silent
        }
    }
}

#[cfg(all(test, windows))]
pub(crate) mod test_window;

#[cfg(test)]
#[path = "window_liveness/tests.rs"]
mod tests;
