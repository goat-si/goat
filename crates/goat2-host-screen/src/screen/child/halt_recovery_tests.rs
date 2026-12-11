//! A cell halted by an input whose effect may have landed lifts the halt only after a fresh read
//! of the window (clean-room blueprint T3-1): a page or query read does not, a full read does.

use super::*;

#[tokio::test]
async fn a_fresh_window_read_lifts_the_cells_halt_and_a_page_or_query_does_not() {
    use super::super::app_port::{
        AppBinding, AppError, AppMethod, AppReply, Effect, fake::FakeApp,
    };
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let target_ref = json!({
        "kind": "app", "environmentId": "thread", "runId": "run", "turnId": "turn",
        "id": "target-halt-1", "generation": 1
    });
    let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
    {
        let mut b = bindings.lock().unwrap();
        b.turn = "turn".into();
        b.mint(
            "target-halt-1".into(),
            target_ref.clone(),
            AppBinding {
                pid: 42,
                window_id: 7,
            },
        );
    }
    let call = |id: u64, method: &str, args: Value| {
        let mut args = args;
        args["targetRef"] = target_ref.clone();
        serde_json::to_string(&json!({
            "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": id,
            "method": method, "targetRef": target_ref, "args": [args]
        }))
        .unwrap()
    };
    let frames = [
        call(1, "click", json!({"x": 10, "y": 10})),
        call(2, "press_key", json!({"key": "Return"})),
        call(
            3,
            "get_accessibility_tree",
            json!({"mode": "query", "query": {"role": "AXButton"}}),
        ),
        call(4, "press_key", json!({"key": "Return"})),
        call(5, "get_accessibility_tree", json!({"after": 3})),
        call(6, "press_key", json!({"key": "Return"})),
        call(7, "get_accessibility_tree", json!({})),
        call(8, "press_key", json!({"key": "Return"})),
    ];
    let mut script = String::from(
        "#!/bin/sh\necho '{\"t\":\"hello\",\"version\":1}'\nread boot\necho '{\"t\":\"ready\",\"version\":1}'\nread cell\n",
    );
    for (i, frame) in frames.iter().enumerate() {
        script.push_str(&format!("printf '%s\\n' '{frame}'\nread r{}\n", i + 1));
    }
    script.push_str("printf '{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":[%s,%s,%s,%s,%s,%s,%s,%s],\"console\":[]}\\n' \"$r1\" \"$r2\" \"$r3\" \"$r4\" \"$r5\" \"$r6\" \"$r7\" \"$r8\"\n");
    let path = dir.path().join("halt-recovery.sh");
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

    let app = Arc::new(FakeApp::new());
    app.push(
        AppMethod::Click,
        Err(AppError::new(
            "unknown_outcome",
            "may have landed",
            Effect::Unknown,
        )),
    );
    let read = || {
        Ok(AppReply {
            value: json!({"observationId": "obs", "elements": []}),
            effect: Effect::NotSent,
            image: None,
        })
    };
    for _ in 0..3 {
        app.push(AppMethod::GetAccessibilityTree, read());
    }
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
    assert_eq!(value[0]["error"]["code"], "unknown_outcome", "{value}");
    assert_eq!(
        value[1]["error"]["code"], "not_run",
        "halted after the unknown click: {value}"
    );
    assert!(value[2].get("result").is_some(), "{value}");
    assert_eq!(
        value[3]["error"]["code"], "not_run",
        "a query read keeps the halt: {value}"
    );
    assert!(value[4].get("result").is_some(), "{value}");
    assert_eq!(
        value[5]["error"]["code"], "not_run",
        "a page read keeps the halt: {value}"
    );
    assert!(value[6].get("result").is_some(), "{value}");
    assert_eq!(
        value[7]["result"]["c"], "confirmed",
        "a full read lifts the halt: {value}"
    );
    let pressed = app
        .calls()
        .iter()
        .filter(|c| c.method == AppMethod::PressKey)
        .count();
    assert_eq!(
        pressed, 1,
        "only the key after the fresh read reached the app"
    );
}

#[test]
fn only_a_whole_window_read_counts_as_fresh() {
    use super::super::app_port::AppMethod;
    use super::app_call::fresh_window_read;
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
