//! Port of DesktopWait.ts, DesktopWaitGone.ts and their wait helpers at v1 916b5ccc1b2. The host reads the window
//! itself (window_check.rs says what a read proves).
use super::driver_replies::{driver_error, driver_value};
use super::observe_read::READ_BOUNDS;
use super::window_check::{Check, Expected, ExpectedElement, element_in, window_listed};
use super::window_closure::window_closure;
use super::windows::hidden_window_status;
use crate::cua::screen_error::{ScreenRunError, fail};
use async_trait::async_trait;
use serde_json::{Map, Value, json};

#[async_trait]
pub trait WaitDriver: Send + Sync {
    async fn request(&self, tool: &str, args: Value) -> Result<Value, Box<ScreenRunError>>;
    fn now_ms(&self) -> i64;
    async fn sleep_ms(&self, ms: i64);
}
#[derive(Debug, PartialEq)]
pub struct WaitOutcome {
    pub value: Value,
    pub category: &'static str,
    pub evidence: Vec<String>,
}
fn outcome(value: Value, met: bool, evidence: Vec<String>) -> WaitOutcome {
    WaitOutcome {
        value,
        category: if met { "confirmed" } else { "unverifiable" },
        evidence,
    }
}
const ALLOWED_WAIT_KEYS: &[&str] = &[
    "window",
    "role",
    "name",
    "value",
    "enabled",
    "selected",
    "gone",
    "timeoutMs",
];

fn validate_wait_keys(args: &Map<String, Value>) -> Result<(), Box<ScreenRunError>> {
    for key in args.keys() {
        if !ALLOWED_WAIT_KEYS.contains(&key.as_str()) {
            let mut err = fail(
                "invalid_argument",
                format!(
                    "waitFor does not take '{key}'. Wait for {{role?, name?, value?, enabled?, selected?, gone?}} or {{window}}."
                ),
            );
            err.detail = Some("wait_unsupported_key".into());
            err.public_message = Some(
                "waitFor received an unsupported condition key; nothing was sent. Use {role?, name?, value?, enabled?, selected?, gone?} or {window}.",
            );
            return Err(Box::new(err));
        }
    }
    Ok(())
}

fn is_dead_pid_or_gone_error(error: &ScreenRunError) -> bool {
    error.code == "target_missing"
        || error.detail.as_deref() == Some("window_gone")
        || error.evidence.iter().any(|ev| {
            ev.contains("window_id_not_found") || ev.contains("bounded_resource_outside_manifest")
        })
        || error.next_step.contains("outside the capability manifest")
}

fn expectation(args: &Map<String, Value>) -> Result<Expected, Box<ScreenRunError>> {
    validate_wait_keys(args)?;
    let window = args
        .get("window")
        .and_then(Value::as_str)
        .filter(|s| *s == "exists" || *s == "gone");
    let string = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
    };
    let role = string("role");
    let name = string("name");
    let value = args.get("value").and_then(Value::as_str);
    let enabled = args.get("enabled").and_then(Value::as_bool);
    let selected = args.get("selected").and_then(Value::as_bool);
    if window.is_none()
        && role.is_none()
        && name.is_none()
        && value.is_none_or(|v| crate::cua::js::js_trim(v).is_empty())
        && enabled.is_none()
        && selected.is_none()
    {
        let mut err = fail(
            "invalid_argument",
            "Wait for {role?, name?, value?, enabled?, selected?} or {window}.",
        );
        err.detail = Some("wait_expectation_invalid".into());
        err.public_message =
            Some("Wait for {role?, name?, value?, enabled?, selected?} or {window}.");
        return Err(Box::new(err));
    }
    if let Some(window) = window {
        return Ok(Expected::Window {
            exists: window == "exists",
        });
    }
    Ok(Expected::Element(ExpectedElement {
        role: role.map(str::to_owned),
        label_contains: name.map(str::to_owned),
        value: value.map(str::to_owned),
        enabled,
        selected,
    }))
}

/// The error code of a read that might look at pixels while screen capture is off.
pub const SCREEN_CAPTURE_DISABLED: &str = "screen_capture_disabled";

/// Errors that end a wait: a person took over or turned screen capture off, the driver is gone or stuck, or the time is
/// up. Any other failed read only proves nothing.
fn ends_the_wait(error: &ScreenRunError) -> bool {
    matches!(
        error.code,
        "stopped_by_person"
            | "screen_locked"
            | "screen_paused"
            | "user_in_control"
            | "unavailable"
            | "deadline"
            | SCREEN_CAPTURE_DISABLED
            | crate::cua::window_liveness::NOT_RESPONDING
    )
}

/// One read of the window, judged. None when it took longer than "ms".
async fn check(
    driver: &dyn WaitDriver,
    pid: u64,
    window_id: u64,
    expected: &Expected,
    ms: i64,
) -> Option<Result<Check, Box<ScreenRunError>>> {
    let (tool, args) = match expected {
        Expected::Window { .. } => ("list_windows", json!({ "pid": pid })),
        Expected::Element(_) => (
            "get_window_state",
            json!({
                "pid": pid,
                "window_id": window_id,
                "include_accessibility_tree": true,
                "include_screenshot": false,
                "tree_format": "elements",
                "max_elements": READ_BOUNDS[0],
            }),
        ),
    };
    let reply = match timed(driver, tool, args.clone(), ms).await? {
        Ok(reply) => match driver_error(&reply, Some(tool), Some(&args)) {
            Some(error) => Err(Box::new(error)),
            None => Ok(reply),
        },
        Err(error) => Err(error),
    };
    Some(match reply {
        Ok(reply) => Ok(match expected {
            Expected::Window { exists } => {
                window_listed(driver_value(&reply), pid, window_id, *exists)
            }
            Expected::Element(element) => element_in(driver_value(&reply), element),
        }),
        Err(error) if ends_the_wait(&error) => Err(error),
        // The driver knows nothing of the process any more. wait_for_outcome then proves the window closed.
        Err(error)
            if *expected == (Expected::Window { exists: false })
                && is_dead_pid_or_gone_error(&error) =>
        {
            Ok(Check::Satisfied)
        }
        Err(_) => Ok(Check::Unknown),
    })
}

/// How long to wait between two reads.
const POLL_MS: i64 = 100;
/// The least time between a read that met the condition and the one that confirms it.
const CONFIRM_MS: i64 = 20;
/// What a wait leaves of the cell's time.
const RESERVE_MS: i64 = 1750;

/// Reads until the condition holds in two reads in a row, or "timeout" is over. With no timeout one read decides. The
/// confirming read is made even when the time is up meanwhile, because app.verify gives the window only 60 ms.
async fn until_met(
    driver: &dyn WaitDriver,
    pid: u64,
    window_id: u64,
    expected: &Expected,
    timeout: i64,
    deadline: i64,
) -> Result<Check, Box<ScreenRunError>> {
    let end = driver.now_ms() + timeout;
    let mut met_before = false;
    loop {
        let left = (deadline - driver.now_ms() - RESERVE_MS).max(250);
        let Some(read) = check(driver, pid, window_id, expected, left).await else {
            return Ok(Check::Unknown);
        };
        let found = read?;
        let met = found == Check::Satisfied;
        if timeout == 0 || (met && met_before) {
            return Ok(found);
        }
        let now = driver.now_ms();
        if met {
            if now >= deadline - RESERVE_MS {
                // Seen once only.
                return Ok(Check::Unknown);
            }
            driver
                .sleep_ms((end - now).clamp(CONFIRM_MS, POLL_MS))
                .await;
        } else {
            if now >= end {
                return Ok(found);
            }
            driver.sleep_ms(POLL_MS.min(end - now)).await;
        }
        met_before = met;
    }
}

async fn timed(
    driver: &dyn WaitDriver,
    tool: &str,
    args: Value,
    ms: i64,
) -> Option<Result<Value, Box<ScreenRunError>>> {
    tokio::time::timeout(
        std::time::Duration::from_millis(ms.max(1) as u64),
        driver.request(tool, args),
    )
    .await
    .ok()
}
/// v1 waitForOutcome, including the bounded authoritative window listing.
pub async fn wait_for_outcome(
    driver: &dyn WaitDriver,
    status: &str,
    gone: bool,
    pid: u64,
    window_id: u64,
    deadline: i64,
) -> Result<WaitOutcome, Box<ScreenRunError>> {
    let met = status == "satisfied";
    let mut evidence = vec![format!("verify_state:{status}")];
    if !gone || !met {
        return Ok(outcome(json!({"met":met,"status":status}), met, evidence));
    }
    let remain = deadline - driver.now_ms() - 1500;
    let mut closure = "unproven";
    if remain >= 250 {
        let mut fallback_unfiltered = false;
        match timed(driver, "list_windows", json!({"pid":pid}), remain).await {
            Some(Ok(reply)) => {
                if let Some(error) =
                    driver_error(&reply, Some("list_windows"), Some(&json!({"pid":pid})))
                {
                    if matches!(error.code, "stopped_by_person" | "screen_locked") {
                        return Err(Box::new(error));
                    }
                    if is_dead_pid_or_gone_error(&error) {
                        fallback_unfiltered = true;
                    }
                } else {
                    closure = window_closure(driver_value(&reply), pid as i64, window_id).as_str();
                }
            }
            Some(Err(e)) if matches!(e.code, "stopped_by_person" | "screen_locked") => {
                return Err(e);
            }
            Some(Err(e)) if is_dead_pid_or_gone_error(&e) => {
                fallback_unfiltered = true;
            }
            _ => {}
        }
        if fallback_unfiltered {
            let fallback_remain = deadline - driver.now_ms() - 1500;
            if fallback_remain >= 100 {
                match timed(driver, "list_windows", json!({}), fallback_remain).await {
                    Some(Ok(reply)) => {
                        if let Some(error) =
                            driver_error(&reply, Some("list_windows"), Some(&json!({})))
                        {
                            if matches!(error.code, "stopped_by_person" | "screen_locked") {
                                return Err(Box::new(error));
                            }
                        } else {
                            closure = window_closure(driver_value(&reply), pid as i64, window_id)
                                .as_str();
                        }
                    }
                    Some(Err(e)) if matches!(e.code, "stopped_by_person" | "screen_locked") => {
                        return Err(e);
                    }
                    _ => {}
                }
            }
        }
    }
    evidence.push(format!("window_closure:{closure}"));
    Ok(outcome(
        json!({"met":closure == "closed","status":status,"closure":closure}),
        closure == "closed",
        evidence,
    ))
}
/// v1 waitForGone and pollDesktopWait; hidden uses the same polling loop.
pub async fn wait_for_gone(
    driver: &dyn WaitDriver,
    args: &Map<String, Value>,
    pid: u64,
    window_id: u64,
    deadline: i64,
) -> Result<WaitOutcome, Box<ScreenRunError>> {
    validate_wait_keys(args)?;
    if args.get("gone") != Some(&json!(true))
        || !(args.get("role").is_some_and(Value::is_string)
            || args.get("name").is_some_and(Value::is_string))
        || ["value", "window", "enabled", "selected"]
            .iter()
            .any(|k| args.contains_key(*k))
    {
        let mut err = fail(
            "invalid_argument",
            "Use gone: true with role or name (name also matches values).",
        );
        err.detail = Some("wait_gone_invalid".into());
        err.public_message = Some("Use gone: true with role or name (name also matches values).");
        return Err(Box::new(err));
    }
    let mut fields = Map::new();
    for k in ["role", "name"] {
        if let Some(v) = args.get(k) {
            fields.insert(k.into(), v.clone());
        }
    }
    let expected = expectation(&fields).map_err(|_| {
        Box::new(fail(
            "invalid_argument",
            "Use gone: true with role or name (name also matches values).",
        ))
    })?;
    poll(driver, args, pid, window_id, deadline, Some(expected)).await
}
async fn poll(
    driver: &dyn WaitDriver,
    args: &Map<String, Value>,
    pid: u64,
    window_id: u64,
    deadline: i64,
    expected: Option<Expected>,
) -> Result<WaitOutcome, Box<ScreenRunError>> {
    let start = driver.now_ms();
    let requested = args
        .get("timeoutMs")
        .and_then(Value::as_f64)
        .unwrap_or(10000.0)
        .max(0.0) as i64;
    let cap = requested
        .min(10000)
        .min(deadline - start - RESERVE_MS)
        .max(0);
    let end = start + cap;
    let mut result = if expected.is_some() {
        json!({"met":false,"reason":"incomplete_read"})
    } else {
        json!({"met":false,"status":"unsatisfied"})
    };
    let mut sample = 0;
    loop {
        let now = driver.now_ms();
        if sample > 0 && now >= end {
            break;
        }
        let ms = if cap == 0 { 250 } else { (end - now).max(1) };
        let read = match &expected {
            Some(expected) => check(driver, pid, window_id, expected, ms)
                .await
                .map(|found| {
                    found.map(|found| match found {
                        Check::Unsatisfied => json!({"met":true}),
                        Check::Satisfied => json!({"met":false,"reason":"still_present"}),
                        Check::Unknown => json!({"met":false,"reason":"incomplete_read"}),
                    })
                }),
            None => timed(driver, "list_windows", json!({"pid":pid}), ms)
                .await
                .map(|list| {
                    list.map(|list| {
                        let hidden = hidden_window_status(driver_value(&list), pid, window_id);
                        let status = if hidden.met {
                            "satisfied"
                        } else {
                            "unsatisfied"
                        };
                        let mut found = json!({"met":hidden.met,"status":status});
                        if let Some(space) = hidden.on_current_space {
                            found["on_current_space"] = json!(space);
                        }
                        found
                    })
                }),
        };
        result = match read {
            None => break,
            Some(Err(e)) if e.code == "deadline" && (sample > 0 || requested < 250) => break,
            Some(Err(e)) => return Err(e),
            Some(Ok(found)) => found,
        };
        if result["met"] == true || cap == 0 {
            break;
        }
        let after = driver.now_ms();
        if after >= end {
            break;
        }
        driver.sleep_ms(POLL_MS.min(end - after)).await;
        sample += 1;
    }
    let met = result["met"] == true;
    let evidence = if expected.is_some() {
        if met {
            vec!["verify_state: no matching element in a complete read".into()]
        } else {
            vec![]
        }
    } else {
        vec![format!(
            "window_hidden:{}",
            result["status"].as_str().unwrap_or("unsatisfied")
        )]
    };
    Ok(outcome(result, met, evidence))
}
/// v1 runDesktopWait.
pub async fn run_desktop_wait(
    driver: &dyn WaitDriver,
    args: &Map<String, Value>,
    pid: u64,
    window_id: u64,
    deadline: i64,
) -> Result<WaitOutcome, Box<ScreenRunError>> {
    validate_wait_keys(args)?;
    if args.contains_key("gone") {
        return wait_for_gone(driver, args, pid, window_id, deadline).await;
    }
    if args.get("window").and_then(Value::as_str) == Some("hidden") {
        return poll(driver, args, pid, window_id, deadline, None).await;
    }
    let expected = expectation(args)?;
    let requested = args
        .get("timeoutMs")
        .and_then(Value::as_f64)
        .unwrap_or(10000.0);
    let timeout = requested
        .min(10000.0)
        .min((deadline - driver.now_ms() - 3500) as f64)
        .max(0.0)
        .round() as i64;
    let gone = expected == (Expected::Window { exists: false });
    let found = until_met(driver, pid, window_id, &expected, timeout, deadline).await?;
    wait_for_outcome(driver, found.as_str(), gone, pid, window_id, deadline).await
}

#[cfg(test)]
#[path = "wait_tests.rs"]
mod tests;
