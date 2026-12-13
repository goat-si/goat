//! 3-surface `cell_halted_by` interlock tests (App <-> Tab <-> Phone, G-06):
//! - An unknown desktop app outcome halts subsequent effecting Tab calls (`not_run`), while read-only
//!   Tab calls (`tab_status`) still work.
//! - A tab call failing with `may_have_landed == true` halts subsequent effecting App and Phone
//!   calls (`not_run`) and cannot be lifted by a desktop read.
//! - Successful committed Tab writes and `nothingSent` Tab refusals (`clipboard_paste_blocked`)
//!   NEVER halt the cell.

use super::*;

#[tokio::test]
async fn app_halt_blocks_effecting_tab_and_tab_unknown_error_halts_app_and_phone() {
    use super::super::app_port::{
        AppBinding, AppError, AppMethod, AppReply, Effect, fake::FakeApp,
    };
    use super::super::phone_port::{
        AllowAllPhonePolicy, Goat2PhoneEngine, PhoneBinding, PhoneEngine,
    };
    use super::super::relay::{
        TabPort as _, TabRelay,
        fake::{FakeDesktop, tab},
    };
    use goat2_contracts::screen_relay::{
        ScreenRelayValue, ScreenTabOutcome, ScreenTabRequest, ScreenTabUnknownReason,
    };
    use std::os::unix::fs::PermissionsExt as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Scenario A: App click returns Effect::Unknown -> effecting Tab press_key is blocked (`not_run`),
    // while read-only Tab status still runs.
    let relay = Arc::new(TabRelay::with_credential(
        super::super::relay::new_credential(),
    ));
    relay.set_environment("env".into());
    let thread = "thread-interlock-a";
    let thread_key = relay
        .thread_key(&goat2_contracts::ThreadId::new(thread))
        .unwrap();
    let tab_ref_wire = tab(thread_key.as_str(), "tab-a", 1);
    let tab_clicks = Arc::new(AtomicUsize::new(0));
    let tab_clicks_cb = tab_clicks.clone();
    let _desktop_a = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Click { .. } => {
            tab_clicks_cb.fetch_add(1, Ordering::SeqCst);
            Some(ScreenTabOutcome::Ok {
                tab_ref: None,
                value: ScreenRelayValue::new(json!({"ok": true})),
                truncated: false,
                receipt: None,
            })
        }
        ScreenTabRequest::Status { tab_ref } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref.clone()),
            value: ScreenRelayValue::new(json!({"url": "https://example.com/"})),
            truncated: false,
            receipt: None,
        }),
        _ => None,
    });

    let app_ref = json!({
        "kind": "app", "environmentId": thread, "runId": "run", "turnId": "turn",
        "id": "app-a", "generation": 1
    });
    let bindings = Arc::new(std::sync::Mutex::new(Bindings::default()));
    {
        let mut held = bindings.lock().unwrap();
        held.turn = "turn".into();
        held.mint(
            "app-a".into(),
            app_ref.clone(),
            AppBinding {
                pid: 42,
                window_id: 7,
            },
        );
    }
    let tab_ref = super::super::tabs::seed_tab_for_child_test(
        &bindings,
        thread,
        "run",
        "turn",
        "tab-a",
        tab_ref_wire,
        Some("https://example.com/"),
    );

    let f1 = serde_json::to_string(&json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 1,
        "method": "click", "targetRef": app_ref, "args": [{"targetRef": app_ref, "x": 10, "y": 10}]
    }))
    .unwrap();
    let f2 = serde_json::to_string(&json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 2,
        "method": "click", "targetRef": tab_ref, "args": [{"targetRef": tab_ref, "selector": "#go"}]
    }))
    .unwrap();
    let f3 = serde_json::to_string(&json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 3,
        "method": "tab_status", "targetRef": tab_ref, "args": [{"targetRef": tab_ref}]
    }))
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let path_a = dir.path().join("interlock-a.sh");
    let script_a = format!(
        "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\n\
         printf '%s\\n' '{f1}'\nread r1\n\
         printf '%s\\n' '{f2}'\nread r2\n\
         printf '%s\\n' '{f3}'\nread r3\n\
         printf '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":[%s,%s,%s],\"console\":[]}}\\n' \"$r1\" \"$r2\" \"$r3\"\n"
    );
    std::fs::write(&path_a, script_a).unwrap();
    std::fs::set_permissions(&path_a, std::fs::Permissions::from_mode(0o700)).unwrap();

    let app = Arc::new(FakeApp::new());
    app.push(
        AppMethod::Click,
        Err(AppError::new(
            "unknown_outcome",
            "may have landed",
            Effect::Unknown,
        )),
    );

    static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
    let mut child_a = ScreenChild::spawn(&path_a).await.unwrap();
    child_a.set_browser_policy(Arc::new(
        super::super::browser_policy::AllowAllBrowserPolicy,
    ));
    let tab_port: Arc<dyn super::super::relay::TabPort> = relay;
    let out_a = child_a
        .run_with_engine(
            CellRequest {
                brain_deadline: None,
                run_id: "run",
                turn_id: "turn",
                cell_id: "cell",
                code: "",
                reset: false,
                limits: json!({}),
                wall_ms: 15_000,
                mode: super::super::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: &HINTS,
                upload_roots: &[],
            },
            thread,
            Some(app.clone()),
            Some(tab_port),
            None,
            bindings,
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .expect("cell a completes");

    let vals_a = &out_a.frame["value"];
    assert_eq!(vals_a[0]["error"]["code"], "unknown_outcome");
    assert_eq!(
        vals_a[1]["error"]["code"], "not_run",
        "effecting tab call must be halted after app unknown_outcome: {vals_a}"
    );
    assert!(
        vals_a[2].get("result").is_some(),
        "read-only tab_status must stay allowed while halted: {}",
        vals_a[2]
    );
    assert_eq!(
        tab_clicks.load(Ordering::SeqCst),
        0,
        "halted effecting tab click must never reach relay"
    );

    // Scenario B: Effecting Tab click fails with effect_started=true -> halts subsequent App
    // press_key and Phone tap, even after a full desktop read of the app window.
    let relay_b = Arc::new(TabRelay::with_credential(
        super::super::relay::new_credential(),
    ));
    relay_b.set_environment("env".into());
    let thread_b = "thread-interlock-b";
    let thread_key_b = relay_b
        .thread_key(&goat2_contracts::ThreadId::new(thread_b))
        .unwrap();
    let tab_ref_wire_b = tab(thread_key_b.as_str(), "tab-b", 1);
    let _desktop_b = FakeDesktop::attach(&relay_b, move |req| match req {
        ScreenTabRequest::Click { .. } => Some(ScreenTabOutcome::Unknown {
            reason: ScreenTabUnknownReason::LostChannel,
        }),
        _ => None,
    });

    let app_ref_b = json!({
        "kind": "app", "environmentId": thread_b, "runId": "run", "turnId": "turn",
        "id": "app-b", "generation": 1
    });
    let phone_ref_b = json!({
        "kind": "phone", "environmentId": thread_b, "runId": "run", "turnId": "turn",
        "id": "phone-b", "generation": 1
    });
    let bindings_b = Arc::new(std::sync::Mutex::new(Bindings::default()));
    {
        let mut held = bindings_b.lock().unwrap();
        held.turn = "turn".into();
        held.mint(
            "app-b".into(),
            app_ref_b.clone(),
            AppBinding {
                pid: 42,
                window_id: 7,
            },
        );
        held.mint_phone(
            "phone-b".into(),
            phone_ref_b.clone(),
            PhoneBinding {
                device_id: "mock-ios-01".into(),
                control_epoch: Some(1),
                host: None,
            },
            Some("iPhone".into()),
        );
    }
    let tab_ref_b = super::super::tabs::seed_tab_for_child_test(
        &bindings_b,
        thread_b,
        "run",
        "turn",
        "tab-b",
        tab_ref_wire_b,
        Some("https://example.com/"),
    );

    let b1 = serde_json::to_string(&json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 1,
        "method": "click", "targetRef": tab_ref_b, "args": [{"targetRef": tab_ref_b, "selector": "#submit"}]
    }))
    .unwrap();
    let b2 = serde_json::to_string(&json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 2,
        "method": "get_accessibility_tree", "targetRef": app_ref_b, "args": [{"targetRef": app_ref_b}]
    }))
    .unwrap();
    let b3 = serde_json::to_string(&json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 3,
        "method": "press_key", "targetRef": app_ref_b, "args": [{"targetRef": app_ref_b, "key": "Return"}]
    }))
    .unwrap();
    let b4 = serde_json::to_string(&json!({
        "t": "call", "runId": "run", "turnId": "turn", "cellId": "cell", "callId": 4,
        "method": "phone_tap", "targetRef": phone_ref_b, "args": [{"targetRef": phone_ref_b, "ref": "@e1"}]
    }))
    .unwrap();

    let path_b = dir.path().join("interlock-b.sh");
    let script_b = format!(
        "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\n\
         printf '%s\\n' '{b1}'\nread r1\n\
         printf '%s\\n' '{b2}'\nread r2\n\
         printf '%s\\n' '{b3}'\nread r3\n\
         printf '%s\\n' '{b4}'\nread r4\n\
         printf '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\",\"value\":[%s,%s,%s,%s],\"console\":[]}}\\n' \"$r1\" \"$r2\" \"$r3\" \"$r4\"\n"
    );
    std::fs::write(&path_b, script_b).unwrap();
    std::fs::set_permissions(&path_b, std::fs::Permissions::from_mode(0o700)).unwrap();

    let app_b = Arc::new(FakeApp::new());
    app_b.push(
        AppMethod::GetAccessibilityTree,
        Ok(AppReply {
            value: json!({"observationId": "obs", "elements": [], "indexedText": ""}),
            effect: Effect::NotSent,
            image: None,
        }),
    );
    let phone_engine: Arc<dyn PhoneEngine> = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::new(goat2_phone::Goat2PhoneAdapter::default()),
        Arc::new(AllowAllPhonePolicy),
    ));

    let mut child_b = ScreenChild::spawn(&path_b).await.unwrap();
    child_b.set_browser_policy(Arc::new(
        super::super::browser_policy::AllowAllBrowserPolicy,
    ));
    child_b.set_phone_engine(Some(phone_engine));
    let tab_port_b: Arc<dyn super::super::relay::TabPort> = relay_b;
    let out_b = child_b
        .run_with_engine(
            CellRequest {
                brain_deadline: None,
                run_id: "run",
                turn_id: "turn",
                cell_id: "cell",
                code: "",
                reset: false,
                limits: json!({}),
                wall_ms: 15_000,
                mode: super::super::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: &HINTS,
                upload_roots: &[],
            },
            thread_b,
            Some(app_b.clone()),
            Some(tab_port_b),
            None,
            bindings_b,
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .expect("cell b completes");

    let vals_b = &out_b.frame["value"];
    assert_eq!(vals_b[0]["error"]["code"], "unknown_outcome");
    assert!(
        vals_b[1].get("result").is_some(),
        "read-only desktop read allowed"
    );
    assert_eq!(
        vals_b[2]["error"]["code"], "not_run",
        "desktop read must NOT lift a tab halt; subsequent app press_key stays halted: {vals_b}"
    );
    assert_eq!(
        vals_b[3]["error"]["code"], "not_run",
        "subsequent phone_tap must be halted by tab unknown_outcome: {vals_b}"
    );
    assert_eq!(
        app_b
            .calls()
            .iter()
            .filter(|c| c.method == AppMethod::PressKey)
            .count(),
        0
    );
}
