use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use super::*;

/// Answers each tool from its own list, the last one again and again. Every read takes "read_ms".
struct Fake {
    now: AtomicI64,
    read_ms: i64,
    windows: Mutex<VecDeque<Result<Value, &'static str>>>,
    states: Mutex<VecDeque<Result<Value, &'static str>>>,
    seen: Mutex<Vec<(String, Value)>>,
    never: bool,
}

#[async_trait]
impl WaitDriver for Fake {
    async fn request(&self, tool: &str, args: Value) -> Result<Value, Box<ScreenRunError>> {
        self.seen.lock().unwrap().push((tool.to_owned(), args));
        if self.never {
            std::future::pending::<()>().await;
        }
        self.now.fetch_add(self.read_ms, Ordering::Relaxed);
        let answers = match tool {
            "list_windows" => &self.windows,
            "get_window_state" => &self.states,
            other => panic!("a wait asked the driver for {other}"),
        };
        let mut answers = answers.lock().unwrap();
        let answer = if answers.len() > 1 {
            answers.pop_front().unwrap()
        } else {
            answers.front().cloned().expect("an answer")
        };
        match answer {
            Ok(value) => Ok(json!({"result":{"structuredContent":value}})),
            Err(code) => Err(Box::new(fail(code, ""))),
        }
    }
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::Relaxed)
    }
    async fn sleep_ms(&self, ms: i64) {
        self.now.fetch_add(ms, Ordering::Relaxed);
    }
}

fn fake(
    windows: Vec<Result<Value, &'static str>>,
    states: Vec<Result<Value, &'static str>>,
) -> Fake {
    Fake {
        now: AtomicI64::new(0),
        read_ms: 0,
        windows: Mutex::new(windows.into()),
        states: Mutex::new(states.into()),
        seen: Mutex::new(Vec::new()),
        never: false,
    }
}

impl Fake {
    fn reads(&self, tool: &str) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == tool)
            .count()
    }
}

/// A whole read of a window with one button.
fn button(label: &str) -> Result<Value, &'static str> {
    Ok(
        json!({"elements":[{"role":"AXButton","label":label}],"observations":[],"elements_complete":true}),
    )
}

fn args(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

async fn wait(driver: &Fake, given: Value, deadline: i64) -> WaitOutcome {
    run_desktop_wait(driver, &args(given), 42, 7, deadline)
        .await
        .unwrap()
}

// DesktopWindowClosure.test.ts:9
#[tokio::test]
async fn terminal_window_closure_failure() {
    for code in ["stopped_by_person", "screen_locked"] {
        let d = fake(vec![Err(code)], vec![]);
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
        ..fake(vec![], vec![])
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
async fn gone_needs_a_whole_read_without_the_element() {
    let gone = args(json!({"gone":true,"name":"Save","timeoutMs":0}));
    let cut = Ok(json!({"elements":[],"observations":[],"elements_complete":false}));
    for (state, met, reason) in [
        (button("Open"), true, None),
        (button("Save"), false, Some("still_present")),
        (cut, false, Some("incomplete_read")),
        (Err("target_missing"), false, Some("incomplete_read")),
    ] {
        let d = fake(vec![], vec![state]);
        let out = wait_for_gone(&d, &gone, 42, 7, 3000).await.unwrap();
        assert_eq!(out.value["met"], met, "{}", out.value);
        assert_eq!(out.value["reason"].as_str(), reason);
        assert_eq!(d.reads("get_window_state"), 1);
    }
}

#[tokio::test]
async fn a_condition_holds_only_when_two_reads_in_a_row_say_so() {
    // There, gone again, then there for good.
    let d = fake(
        vec![],
        vec![button("Go"), button("Wait"), button("Go"), button("Go")],
    );
    let out = wait(&d, json!({"name":"go","timeoutMs":5000}), 20_000).await;
    assert_eq!(
        (out.value["met"].clone(), out.category),
        (json!(true), "confirmed")
    );
    assert_eq!(out.evidence, ["verify_state:satisfied"]);
    assert_eq!(d.reads("get_window_state"), 4);
    let asked = d.seen.lock().unwrap()[0].1.clone();
    assert_eq!(asked["include_screenshot"], false);
    assert_eq!(asked["tree_format"], "elements");

    // One read decides when there is no time to wait.
    let d = fake(vec![], vec![button("Go")]);
    assert_eq!(
        wait(&d, json!({"name":"go","timeoutMs":0}), 20_000)
            .await
            .value["met"],
        true
    );
    assert_eq!(d.reads("get_window_state"), 1);
}

/// app.verify gives the window 60 ms. A window that takes longer than that to read is still asked twice.
#[tokio::test]
async fn a_slow_read_does_not_turn_a_met_condition_into_an_unproven_one() {
    let d = Fake {
        read_ms: 400,
        ..fake(vec![], vec![button("Go")])
    };
    let out = wait(&d, json!({"name":"go","timeoutMs":60}), 20_000).await;
    assert_eq!(out.value["met"], true, "{}", out.value);
    assert_eq!(d.reads("get_window_state"), 2);

    // An unmet one is over with the time.
    let d = Fake {
        read_ms: 400,
        ..fake(vec![], vec![button("Wait")])
    };
    let out = wait(&d, json!({"name":"go","timeoutMs":60}), 20_000).await;
    assert_eq!(out.value, json!({"met":false,"status":"unsatisfied"}));
    assert_eq!(d.reads("get_window_state"), 1);

    // The cell's own time goes first: seen once is not proven.
    let d = Fake {
        read_ms: 2_000,
        ..fake(vec![], vec![button("Go")])
    };
    let out = wait(&d, json!({"name":"go","timeoutMs":60}), 3_700).await;
    assert_eq!(out.value, json!({"met":false,"status":"unknown"}));
    assert_eq!(d.reads("get_window_state"), 1);
}

#[tokio::test]
async fn a_failed_read_proves_nothing_but_a_person_or_a_lost_driver_ends_the_wait() {
    let d = fake(
        vec![],
        vec![Err("driver_refused"), button("Go"), button("Go")],
    );
    assert_eq!(
        wait(&d, json!({"name":"go","timeoutMs":5000}), 20_000)
            .await
            .value["met"],
        true
    );
    for code in [
        "stopped_by_person",
        "screen_locked",
        "screen_paused",
        "user_in_control",
        "unavailable",
        "deadline",
        "screen_capture_disabled",
        "window_not_responding",
    ] {
        let d = fake(vec![], vec![Err(code)]);
        for given in [
            json!({"name":"go","timeoutMs":5000}),
            json!({"name":"go","gone":true,"timeoutMs":5000}),
        ] {
            let error = run_desktop_wait(&d, &args(given), 42, 7, 20_000)
                .await
                .unwrap_err();
            assert_eq!(error.code, code);
        }
    }
}

#[tokio::test]
async fn a_window_wait_only_lists_windows() {
    let listed = || Ok(json!({"windows":[{"window_id":7,"pid":42}]}));
    let closed =
        || Ok(json!({"windows":[],"enumeration_complete":true,"authoritative_window_ids":[]}));
    let d = fake(vec![listed()], vec![]);
    assert_eq!(
        wait(&d, json!({"window":"exists","timeoutMs":60}), 20_000)
            .await
            .value["met"],
        true
    );
    let d = fake(vec![listed(), closed()], vec![]);
    let out = wait(&d, json!({"window":"gone","timeoutMs":5000}), 20_000).await;
    assert_eq!(out.value["closure"], "closed");
    assert_eq!(out.value["met"], true);
    assert_eq!(d.reads("get_window_state"), 0);
}

#[tokio::test]
async fn window_gone_handles_dead_pid_manifest_refusal_via_unfiltered_listing() {
    struct DeadPidDriver;
    #[async_trait]
    impl WaitDriver for DeadPidDriver {
        async fn request(&self, _: &str, args: Value) -> Result<Value, Box<ScreenRunError>> {
            if args.get("pid").is_some() {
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

    let out = run_desktop_wait(
        &DeadPidDriver,
        &args(json!({"window": "gone"})),
        42,
        7,
        20_000,
    )
    .await
    .expect("dead pid window:gone must confirm closure");
    assert_eq!(out.value["met"], true);
    assert_eq!(out.value["closure"], "closed");
    assert_eq!(out.category, "confirmed");
}

#[tokio::test]
async fn wait_for_rejects_unsupported_condition_keys() {
    let d = fake(vec![], vec![button("Go")]);
    let given = args(json!({"role": "AXStaticText", "text": "Ready"}));
    let err = run_desktop_wait(&d, &given, 42, 7, 20_000)
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_argument");
    assert_eq!(err.detail.as_deref(), Some("wait_unsupported_key"));
    assert!(err.public_message.is_some());
    assert_eq!(d.reads("get_window_state"), 0);
}
