//! Port of DesktopWait.ts, DesktopWaitGone.ts and their wait helpers at v1 916b5ccc1b2.
use super::driver_replies::{driver_error, driver_value};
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

fn verify_state_payload(pid: u64, window_id: u64, expected: Value, timeout_ms: u64) -> Value {
    let mut payload = json!({
        "pid": pid,
        "window_id": window_id,
        "expect": [expected],
        "timeout_ms": timeout_ms,
    });
    if timeout_ms == 0
        && let Some(map) = payload.as_object_mut()
    {
        map.insert("stable_samples".into(), json!(1u64));
    }
    payload
}

fn is_dead_pid_or_gone_error(error: &ScreenRunError) -> bool {
    error.code == "target_missing"
        || error.detail.as_deref() == Some("window_gone")
        || error.evidence.iter().any(|ev| {
            ev.contains("window_id_not_found") || ev.contains("bounded_resource_outside_manifest")
        })
        || error.next_step.contains("outside the capability manifest")
}

fn expectation(args: &Map<String, Value>) -> Result<Value, Box<ScreenRunError>> {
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
        return Ok(json!({"window":{"exists":window == "exists"}}));
    }
    let mut selector = Map::new();
    if let Some(v) = role {
        selector.insert("role".into(), json!(v));
    }
    if let Some(v) = name {
        selector.insert("label_contains".into(), json!(v));
    }
    let mut element = Map::new();
    element.insert("selector".into(), json!(selector));
    element.insert("exists".into(), json!(true));
    if let Some(v) = value {
        element.insert("value_equals".into(), json!(v));
    }
    if let Some(v) = enabled {
        element.insert("enabled".into(), json!(v));
    }
    if let Some(v) = selected {
        element.insert("selected".into(), json!(v));
    }
    Ok(json!({"element":element}))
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
    expected: Option<Value>,
) -> Result<WaitOutcome, Box<ScreenRunError>> {
    let start = driver.now_ms();
    let requested = args
        .get("timeoutMs")
        .and_then(Value::as_f64)
        .unwrap_or(10000.0)
        .max(0.0) as i64;
    let cap = requested.min(10000).min(deadline - start - 1750).max(0);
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
        let (tool, params) = if let Some(ref exp) = expected {
            (
                "verify_state",
                verify_state_payload(pid, window_id, exp.clone(), 0),
            )
        } else {
            ("list_windows", json!({"pid":pid}))
        };
        let reply = match timed(
            driver,
            tool,
            params,
            if cap == 0 { 250 } else { (end - now).max(1) },
        )
        .await
        {
            None => break,
            Some(Err(e)) if e.code == "deadline" && (sample > 0 || requested < 250) => break,
            Some(Err(e)) => return Err(e),
            Some(Ok(v)) => v,
        };
        let val = driver_value(&reply);
        if expected.is_some() {
            result = match val.and_then(|v| v.get("status")).and_then(Value::as_str) {
                Some("unsatisfied") => json!({"met":true}),
                Some("satisfied") => json!({"met":false,"reason":"still_present"}),
                _ => json!({"met":false,"reason":"incomplete_read"}),
            };
        } else {
            let hidden = hidden_window_status(val, pid, window_id);
            result =
                json!({"met":hidden.met,"status":if hidden.met {"satisfied"} else {"unsatisfied"}});
            if let Some(space) = hidden.on_current_space {
                result["on_current_space"] = json!(space);
            }
        }
        if result["met"] == true || cap == 0 {
            break;
        }
        let after = driver.now_ms();
        if after >= end {
            break;
        }
        driver.sleep_ms(100.min(end - after)).await;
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
    let timeout: u64 = requested
        .min(10000.0)
        .min((deadline - driver.now_ms() - 3500) as f64)
        .max(0.0)
        .round() as u64;
    let is_window_gone = args.get("window").and_then(Value::as_str) == Some("gone");
    let reply = match driver
        .request(
            "verify_state",
            verify_state_payload(pid, window_id, expected, timeout),
        )
        .await
    {
        Ok(reply) => reply,
        Err(err) if is_window_gone && is_dead_pid_or_gone_error(&err) => {
            return wait_for_outcome(driver, "satisfied", true, pid, window_id, deadline).await;
        }
        Err(err) => return Err(err),
    };
    let status = driver_value(&reply)
        .and_then(|v| v.get("status"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown");
    wait_for_outcome(driver, status, is_window_gone, pid, window_id, deadline).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};
    struct Fake {
        now: AtomicI64,
        reply: Value,
        error: Option<&'static str>,
        never: bool,
    }
    #[async_trait]
    impl WaitDriver for Fake {
        async fn request(&self, _: &str, _: Value) -> Result<Value, Box<ScreenRunError>> {
            if self.never {
                std::future::pending::<()>().await;
            }
            if let Some(code) = self.error {
                return Err(Box::new(fail(code, "")));
            }
            Ok(self.reply.clone())
        }
        fn now_ms(&self) -> i64 {
            self.now.load(Ordering::Relaxed)
        }
        async fn sleep_ms(&self, ms: i64) {
            self.now.fetch_add(ms, Ordering::Relaxed);
        }
    }
    fn fake(value: Value) -> Fake {
        Fake {
            now: AtomicI64::new(0),
            reply: json!({"result":{"structuredContent":value}}),
            error: None,
            never: false,
        }
    }
    // DesktopWindowClosure.test.ts:9
    #[tokio::test]
    async fn terminal_window_closure_failure() {
        for code in ["stopped_by_person", "screen_locked"] {
            let d = Fake {
                error: Some(code),
                ..fake(json!({}))
            };
            assert_eq!(
                wait_for_outcome(&d, "satisfied", true, 42, 7, 3000)
                    .await
                    .unwrap_err()
                    .code,
                code
            );
        }
    }
    // DesktopWindowClosure.test.ts:79: exhausted cell reserve leaves closure unproven.
    #[tokio::test]
    async fn closure_without_time_is_unproven() {
        let d = Fake {
            never: true,
            ..fake(json!({}))
        };
        let out = wait_for_outcome(&d, "satisfied", true, 42, 7, 3000)
            .await
            .unwrap();
        assert_eq!(
            out.value,
            json!({"met":false,"status":"satisfied","closure":"unproven"})
        );
        assert_eq!(out.category, "unverifiable");
        assert_eq!(
            out.evidence,
            vec!["verify_state:satisfied", "window_closure:unproven"]
        );
    }
    #[tokio::test]
    async fn gone_requires_complete_unsatisfied_read() {
        let args = json!({"gone":true,"name":"Save","timeoutMs":0})
            .as_object()
            .unwrap()
            .clone();
        for (status, met) in [
            ("unsatisfied", true),
            ("satisfied", false),
            ("unknown", false),
        ] {
            let out = wait_for_gone(&fake(json!({"status":status})), &args, 42, 7, 3000)
                .await
                .unwrap();
            assert_eq!(out.value["met"], met);
        }
    }

    #[tokio::test]
    async fn wait_for_serializes_integer_timeout_ms_and_deserializes_into_driver_contract() {
        struct Capture {
            seen: std::sync::Mutex<Vec<(String, Value)>>,
        }
        #[async_trait]
        impl WaitDriver for Capture {
            async fn request(&self, tool: &str, args: Value) -> Result<Value, Box<ScreenRunError>> {
                self.seen.lock().unwrap().push((tool.to_owned(), args));
                Ok(json!({"result": {"structuredContent": {"status": "satisfied"}}}))
            }
            fn now_ms(&self) -> i64 {
                0
            }
            async fn sleep_ms(&self, _ms: i64) {}
        }

        // Standard timeout (integer u64, NEVER float 10000.0)
        let cap = Capture {
            seen: std::sync::Mutex::new(Vec::new()),
        };
        let args = json!({"role": "AXStaticText", "value": "12", "timeoutMs": 5000})
            .as_object()
            .unwrap()
            .clone();
        let out = run_desktop_wait(&cap, &args, 42, 7, 20_000)
            .await
            .expect("wait ok");
        assert_eq!(out.value["met"], true);
        {
            let calls = cap.seen.lock().unwrap();
            assert_eq!(calls[0].0, "verify_state");
            let raw_timeout = &calls[0].1["timeout_ms"];
            assert!(
                raw_timeout.is_u64(),
                "timeout_ms must serialize as integer u64, got: {raw_timeout:?}"
            );
            let parsed: cua_driver_contract::VerifyStateInput =
                serde_json::from_value(calls[0].1.clone())
                    .expect("payload must deserialize into cua_driver_contract::VerifyStateInput");
            assert_eq!(parsed.timeout_ms, Some(5000));
            assert_eq!(parsed.stable_samples, None);
        }

        // timeout_ms == 0 must also include stable_samples: 1 and deserialize cleanly
        let cap_zero = Capture {
            seen: std::sync::Mutex::new(Vec::new()),
        };
        let args_zero = json!({"role": "AXStaticText", "timeoutMs": 0})
            .as_object()
            .unwrap()
            .clone();
        run_desktop_wait(&cap_zero, &args_zero, 42, 7, 20_000)
            .await
            .expect("zero timeout wait ok");
        let calls_zero = cap_zero.seen.lock().unwrap();
        let parsed_zero: cua_driver_contract::VerifyStateInput =
            serde_json::from_value(calls_zero[0].1.clone())
                .expect("zero timeout payload must deserialize into VerifyStateInput");
        assert_eq!(parsed_zero.timeout_ms, Some(0));
        assert_eq!(parsed_zero.stable_samples, Some(1));
    }

    #[tokio::test]
    async fn window_gone_handles_dead_pid_manifest_refusal_via_unfiltered_listing() {
        struct DeadPidDriver;
        #[async_trait]
        impl WaitDriver for DeadPidDriver {
            async fn request(&self, tool: &str, args: Value) -> Result<Value, Box<ScreenRunError>> {
                if tool == "verify_state" {
                    let mut err = fail("unsupported", "pid 42 is outside the capability manifest");
                    err.evidence
                        .push("driver:code=bounded_resource_outside_manifest".into());
                    return Err(Box::new(err));
                }
                if tool == "list_windows" && args.get("pid").is_some() {
                    return Ok(json!({
                        "result": {
                            "isError": true,
                            "structuredContent": {
                                "status": "refused",
                                "refusal": {"code": "bounded_resource_outside_manifest"}
                            }
                        }
                    }));
                }
                // Unfiltered list_windows returns windows of other apps, proving pid 42's window 7 is closed.
                Ok(json!({
                    "result": {
                        "structuredContent": {
                            "enumeration_complete": true,
                            "authoritative_window_ids": [99],
                            "windows": [{"window_id": 99, "pid": 100}]
                        }
                    }
                }))
            }
            fn now_ms(&self) -> i64 {
                0
            }
            async fn sleep_ms(&self, _ms: i64) {}
        }

        let args = json!({"window": "gone"}).as_object().unwrap().clone();
        let out = run_desktop_wait(&DeadPidDriver, &args, 42, 7, 20_000)
            .await
            .expect("dead pid window:gone must confirm closure");
        assert_eq!(out.value["met"], true);
        assert_eq!(out.value["closure"], "closed");
        assert_eq!(out.category, "confirmed");
    }

    #[tokio::test]
    async fn wait_for_rejects_unsupported_condition_keys() {
        let args = json!({"role": "AXStaticText", "text": "Ready"})
            .as_object()
            .unwrap()
            .clone();
        let err = run_desktop_wait(&fake(json!({"status": "satisfied"})), &args, 42, 7, 20_000)
            .await
            .unwrap_err();
        assert_eq!(err.code, "invalid_argument");
        assert_eq!(err.detail.as_deref(), Some("wait_unsupported_key"));
        assert!(err.public_message.is_some());
    }
}
