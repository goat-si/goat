//! A cell halted by an input whose effect may have landed lifts the halt only after a fresh read
//! of that same window, delivered whole (clean-room blueprint T3-1): a page or query read, a read
//! of another window, or a read refused for its size does not.

use super::*;

#[tokio::test]
async fn only_a_whole_fresh_read_of_the_same_window_lifts_the_cells_halt() {
    use super::super::app_port::{AppBinding, AppMethod, AppReply, Effect, fake::FakeApp};
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let target = |id: &str| {
        json!({
            "kind": "app", "environmentId": "thread", "runId": "run", "turnId": "turn",
            "id": id, "generation": 1
        })
    };
    let (a, b) = (target("target-a"), target("target-b"));
    let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
    {
        let mut held = bindings.lock().unwrap();
        held.turn = "turn".into();
        held.mint(
            "target-a".into(),
            a.clone(),
            AppBinding {
                pid: 42,
                window_id: 7,
            },
        );
        held.mint(
            "target-b".into(),
            b.clone(),
            AppBinding {
                pid: 42,
                window_id: 8,
            },
        );
    }
    let call = |id: u64, on: &Value, method: &str, args: Value| {
        let mut args = args;
        args["targetRef"] = on.clone();
        serde_json::to_string(&json!({
            "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": id,
            "method": method, "targetRef": on, "args": [args]
        }))
        .unwrap()
    };
    let read = |id: u64, on: &Value, args: Value| call(id, on, "get_accessibility_tree", args);
    let press = |id: u64, on: &Value| call(id, on, "press_key", json!({"key": "Return"}));
    let frames = [
        call(1, &a, "click", json!({"x": 10, "y": 10})),
        press(2, &a),
        read(
            3,
            &a,
            json!({"mode": "query", "query": {"role": "AXButton"}}),
        ),
        press(4, &a),
        read(5, &a, json!({"after": 3})),
        press(6, &a),
        read(7, &b, json!({})),
        press(8, &a),
        read(9, &a, json!({})),
        press(10, &a),
        read(11, &a, json!({})),
        press(12, &a),
    ];
    let mut script = String::from(
        "#!/bin/sh\necho '{\"t\":\"hello\",\"version\":1}'\nread boot\necho '{\"t\":\"ready\",\"version\":1}'\nread cell\n",
    );
    for (i, frame) in frames.iter().enumerate() {
        script.push_str(&format!("printf '%s\\n' '{frame}'\nread r{}\n", i + 1));
    }
    let slots = vec!["%s"; frames.len()].join(",");
    let vars: String = (1..=frames.len()).map(|i| format!(" \"$r{i}\"")).collect();
    script.push_str(&format!(
        "printf '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":[{slots}],\"console\":[]}}\\n'{vars}\n"
    ));
    let path = dir.path().join("halt-recovery.sh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

    let app = Arc::new(FakeApp::new());
    app.push(
        AppMethod::Click,
        Ok(AppReply {
            value: json!({"category": "refused", "result": null, "refusal": {"recoverable": true, "effectStarted": true}}),
            effect: Effect::Unknown,
            image: None,
        }),
    );
    let observation = |extra: &str| AppReply {
        value: json!({"observationId": "obs", "elements": [], "indexedText": extra}),
        effect: Effect::NotSent,
        image: None,
    };
    // query, page, window B, an oversized read of A, then a whole read of A.
    for _ in 0..3 {
        app.push(AppMethod::GetAccessibilityTree, Ok(observation("")));
    }
    app.push(
        AppMethod::GetAccessibilityTree,
        Ok(observation(&"x".repeat(4 * 1024 * 1024))),
    );
    app.push(AppMethod::GetAccessibilityTree, Ok(observation("")));
    app.push(
        AppMethod::PressKey,
        Ok(AppReply {
            value: json!({"category": "confirmed", "result": {"sent": true}, "warnings": [], "evidence": []}),
            effect: Effect::Started,
            image: None,
        }),
    );

    static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
    let request = CellRequest {
        brain_deadline: None,
        run_id: "run",
        turn_id: "turn",
        cell_id: "cell",
        code: "",
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: super::super::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: &HINTS,
        upload_roots: &[],
    };
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let out = child
        .run_with_engine(
            request,
            "thread",
            Some(app.clone()),
            None,
            None,
            bindings,
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .expect("cell completes");
    let value = &out.frame["value"];
    assert_eq!(value[0]["result"]["c"], "refused", "{value}");
    assert_eq!(
        value[1]["error"]["code"], "not_run",
        "halted after a refusal that may still land"
    );
    assert!(value[2].get("result").is_some(), "{}", value[2]);
    assert_eq!(
        value[3]["error"]["code"], "not_run",
        "a query read keeps the halt"
    );
    assert!(value[4].get("result").is_some(), "{}", value[4]);
    assert_eq!(
        value[5]["error"]["code"], "not_run",
        "a page read keeps the halt"
    );
    assert!(value[6].get("result").is_some(), "{}", value[6]);
    assert_eq!(
        value[7]["error"]["code"], "not_run",
        "another window's read keeps the halt"
    );
    assert_eq!(
        value[8]["error"]["code"], "reply_too_large",
        "{}",
        value[8]["error"]
    );
    assert_eq!(
        value[9]["error"]["code"], "not_run",
        "an undelivered read keeps the halt"
    );
    assert!(value[10].get("result").is_some(), "{}", value[10]);
    assert_eq!(
        value[11]["result"]["c"], "confirmed",
        "a whole read of the window lifts it"
    );
    let pressed = app
        .calls()
        .iter()
        .filter(|c| c.method == AppMethod::PressKey)
        .count();
    assert_eq!(
        pressed, 1,
        "only the key after the whole fresh read reached the app"
    );
}

#[test]
fn only_a_whole_window_read_counts_as_fresh() {
    use super::super::app_port::AppMethod;
    use crate::screen::app_port::fresh_window_read;
    assert!(fresh_window_read(
        AppMethod::GetAccessibilityTree,
        &json!({})
    ));
    assert!(fresh_window_read(
        AppMethod::GetAccessibilityTree,
        &json!({"depth": 3})
    ));
    assert!(fresh_window_read(
        AppMethod::GetAccessibilityTree,
        &json!({"mode": "diff", "baseObservationId": "o"})
    ));
    assert!(fresh_window_read(AppMethod::GetWindowState, &json!({})));
    for args in [
        json!({"after": 3}),
        json!({"within": 2, "withinBase": "o"}),
        json!({"mode": "query", "query": {"role": "AXRow"}}),
        json!({"query": {"text": "x"}}),
    ] {
        assert!(
            !fresh_window_read(AppMethod::GetAccessibilityTree, &args),
            "{args}"
        );
    }
    assert!(!fresh_window_read(AppMethod::Screenshot, &json!({})));
    assert!(!fresh_window_read(AppMethod::WaitFor, &json!({})));
}
