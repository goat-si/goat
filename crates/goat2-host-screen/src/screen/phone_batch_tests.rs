//! G-11 unit and integration tests for bounded atomic `phone_batch` execution.

use std::sync::Arc;
use std::time::Duration;

use goat2_phone::{
    BoundingBox, ElementRef, Goat2PhoneAdapter, MockPhoneDriver, ObservedElement, SnapshotId,
};
use serde_json::json;

use crate::screen::phone_port::{
    AllowAllPhonePolicy, AppLimits, Effect, Goat2PhoneEngine, PhoneBinding, PhoneCallCtx,
    PhoneEngine, PhoneMethod,
};

const DEVICE: &str = "mock-ios-01";

fn element(ref_id: &str, role: &str, label: &str, is_secure: bool) -> ObservedElement {
    ObservedElement {
        element_ref: ElementRef::new(SnapshotId::new("s").unwrap(), ref_id).unwrap(),
        role: role.to_owned(),
        label: label.to_owned(),
        value: None,
        bounds: BoundingBox {
            x: 10.0,
            y: 10.0,
            width: 100.0,
            height: 40.0,
        },
        enabled: true,
        is_secure,
    }
}

async fn setup(
    unlocked: bool,
) -> (
    Goat2PhoneEngine,
    Arc<Goat2PhoneAdapter>,
    Arc<MockPhoneDriver>,
    u64,
) {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(!unlocked);
    let adapter = Arc::new(adapter);
    let lease = adapter
        .claim_control(DEVICE, "batch-host-test")
        .await
        .unwrap();
    let engine =
        Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), Arc::new(AllowAllPhonePolicy));
    (engine, adapter, driver, lease.control_epoch)
}

fn ctx(epoch: u64) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-batch"),
        run_id: goat2_contracts::RunId::new("run-batch"),
        turn_id: "turn-batch".into(),
        cell_id: "cell-batch".into(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: DEVICE.to_owned(),
            control_epoch: Some(epoch),
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    }
}

#[tokio::test]
async fn batch_preflight_rejects_empty_oversized_stop_false_and_forbidden_methods_before_step_zero()
{
    let (engine, _adapter, driver, epoch) = setup(true).await;

    // Empty steps
    let err = engine
        .call(ctx(epoch), PhoneMethod::PhoneBatch, json!({ "steps": [] }))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_argument");
    assert_eq!(err.effect(), Effect::NotSent);

    // > 16 steps
    let steps_17: Vec<_> = (0..17)
        .map(|_| json!({"method": "press", "args": {"button": "home"}}))
        .collect();
    let err = engine
        .call(
            ctx(epoch),
            PhoneMethod::PhoneBatch,
            json!({ "steps": steps_17 }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_argument");
    assert_eq!(err.effect(), Effect::NotSent);

    // stopOnFailure: false is structurally forbidden
    let err = engine
        .call(
            ctx(epoch),
            PhoneMethod::PhoneBatch,
            json!({
                "stopOnFailure": false,
                "steps": [{"method": "press", "args": {"button": "home"}}]
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_argument");
    assert_eq!(err.effect(), Effect::NotSent);

    // Forbidden methods (secrets, auth, control, nested batch) reject the whole batch before step 0!
    for forbidden in [
        "fill_secret",
        "fill_login",
        "wait_auth",
        "batch",
        "bind",
        "claim_control",
        "release_control",
        "release_hid",
        "emergency_stop",
    ] {
        let err = engine
            .call(
                ctx(epoch),
                PhoneMethod::PhoneBatch,
                json!({
                    "steps": [
                        {"method": "press", "args": {"button": "home"}},
                        {"method": forbidden, "args": {}}
                    ]
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(err.code(), "invalid_argument", "method {forbidden}");
        assert_eq!(err.effect(), Effect::NotSent);
    }

    assert!(
        driver.tapped_refs().is_empty(),
        "no step may execute when preflight validation fails"
    );
}

#[tokio::test]
async fn batch_executes_bounded_steps_and_returns_per_step_receipts() {
    let (engine, _adapter, driver, epoch) = setup(true).await;
    driver.set_foreground_bundle(Some("com.apple.Preferences".into()));
    driver.set_custom_elements(Some(vec![
        element("@e1", "button", "Wi-Fi", false),
        element("@e2", "textfield", "Search", false),
    ]));

    let reply = engine
        .call(
            ctx(epoch),
            PhoneMethod::PhoneBatch,
            json!({
                "expectedForegroundBundle": "com.apple.Preferences",
                "steps": [
                    {"method": "observe", "args": {}},
                    {"method": "tap", "args": {"ref": "@e1"}},
                    {"method": "observe", "args": {}},
                    {"method": "type", "args": {"ref": "@e2", "text": "hello"}}
                ]
            }),
        )
        .await
        .expect("valid batch with in-batch observe refresh should succeed");

    assert_eq!(reply.effect, Effect::Started);
    assert_eq!(reply.value["halted"], json!(false));
    assert_eq!(reply.value["completedSteps"], json!(4));
    assert_eq!(reply.value["totalSteps"], json!(4));
    assert_eq!(reply.value["finalVerdict"], json!("confirmed"));
    let steps = reply.value["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 4);
    assert_eq!(steps[0]["method"], "observe");
    assert_eq!(steps[1]["method"], "tap");
    assert_eq!(steps[2]["method"], "observe");
    assert_eq!(steps[3]["method"], "type");
    assert_eq!(driver.tapped_refs(), vec!["@e1"]);
}

#[tokio::test]
async fn batch_halts_immediately_on_stale_snapshot_after_mutating_step() {
    let (engine, _adapter, driver, epoch) = setup(true).await;
    driver.set_custom_elements(Some(vec![
        element("@e1", "button", "First", false),
        element("@e2", "button", "Second", false),
    ]));

    // Step 0 observes; step 1 mutates (@e1 tap); step 2 tries @e2 WITHOUT re-observing -> MUST halt!
    let reply = engine
        .call(
            ctx(epoch),
            PhoneMethod::PhoneBatch,
            json!({
                "steps": [
                    {"method": "observe", "args": {}},
                    {"method": "tap", "args": {"ref": "@e1"}},
                    {"method": "tap", "args": {"ref": "@e2"}}
                ]
            }),
        )
        .await
        .expect("refused step returns structured batch receipt");

    assert_eq!(reply.effect, Effect::Started);
    assert_eq!(reply.value["halted"], json!(true));
    assert_eq!(reply.value["haltReason"], json!("stale_snapshot"));
    assert_eq!(reply.value["haltedAtStep"], json!(2));
    assert_eq!(reply.value["completedSteps"], json!(2));
    assert_eq!(reply.value["finalVerdict"], json!("refused"));
    assert_eq!(reply.value["refusal"]["code"], json!("stale_snapshot"));
    let steps = reply.value["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[2]["verdict"], json!("refused"));
    assert_eq!(steps[2]["code"], json!("stale_snapshot"));
    assert_eq!(
        driver.tapped_refs(),
        vec!["@e1"],
        "step 2 @e2 tap must NOT execute after step 1 retired snapshot"
    );
}

#[tokio::test]
async fn batch_halts_immediately_on_taint_abort_and_never_runs_remaining_steps() {
    let (engine, _adapter, driver, epoch) = setup(true).await;
    driver.set_custom_elements(Some(vec![
        element("@e1", "button", "Pay", false),
        element("@e2", "button", "Confirm", false),
    ]));

    // Observe first so @e1 resolves.
    engine
        .call(ctx(epoch), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("initial observe");

    // Inject unknown/tainting outcome on the next mutating action (step 0).
    driver.arm_unknown_fault();

    let reply = engine
        .call(
            ctx(epoch),
            PhoneMethod::PhoneBatch,
            json!({
                "steps": [
                    {"method": "tap", "args": {"ref": "@e1"}},
                    {"method": "press", "args": {"button": "home"}},
                    {"method": "tap", "args": {"x": 20, "y": 20}}
                ]
            }),
        )
        .await
        .expect("taint abort returns Effect::Unknown reply with receipts");

    assert_eq!(
        reply.effect,
        Effect::Unknown,
        "unknown/tainting step must propagate Effect::Unknown for cell taint_abort"
    );
    assert_eq!(reply.value["halted"], json!(true));
    assert_eq!(reply.value["haltReason"], json!("taint_abort"));
    assert_eq!(reply.value["haltedAtStep"], json!(0));
    assert_eq!(reply.value["finalVerdict"], json!("unverifiable"));
    let steps = reply.value["steps"].as_array().unwrap();
    assert_eq!(
        steps.len(),
        1,
        "steps 1 and 2 must NOT run after taint_abort"
    );
    assert_eq!(steps[0]["verdict"], json!("unverifiable"));
    assert!(
        driver.live_input_events().is_empty(),
        "step 2 coordinate tap must NEVER execute after step 0 tainted the session"
    );
}

#[tokio::test]
async fn batch_halts_immediately_on_guard_refusal_without_swallowing_refusal() {
    let (engine, _adapter, driver, epoch) = setup(true).await;
    // @e1 is a secure password field: PhoneCommand::Fill must refuse policy_denied!
    driver.set_custom_elements(Some(vec![
        element("@e1", "textfield", "Password", true),
        element("@e2", "button", "Submit", false),
    ]));

    let reply = engine
        .call(
            ctx(epoch),
            PhoneMethod::PhoneBatch,
            json!({
                "steps": [
                    {"method": "observe", "args": {}},
                    {"method": "type", "args": {"ref": "@e1", "text": "nope"}},
                    {"method": "tap", "args": {"ref": "@e2"}}
                ]
            }),
        )
        .await
        .expect("guard refusal returns structured receipt without swallowing");

    assert_eq!(reply.effect, Effect::NotSent);
    assert_eq!(reply.value["halted"], json!(true));
    assert_eq!(reply.value["haltedAtStep"], json!(1));
    assert_eq!(reply.value["finalVerdict"], json!("refused"));
    assert_eq!(
        reply.value["refusal"]["code"],
        json!("secure_field_requires_fill_secret")
    );
    let steps = reply.value["steps"].as_array().unwrap();
    assert_eq!(
        steps.len(),
        2,
        "step 2 must NOT execute after step 1 refusal"
    );
    assert_eq!(steps[1]["verdict"], json!("refused"));
    assert_eq!(steps[1]["code"], json!("secure_field_requires_fill_secret"));
    assert!(driver.tapped_refs().is_empty());
}

#[tokio::test]
async fn batch_halts_immediately_on_unexpected_app_switch() {
    let (engine, _adapter, driver, epoch) = setup(true).await;
    driver.set_foreground_bundle(Some("com.bank.SensitiveApp".into()));
    driver.set_custom_elements(Some(vec![element("@e1", "button", "Transfer", false)]));

    // Caller expected com.apple.Preferences, but live observation sees com.bank.SensitiveApp!
    let reply = engine
        .call(
            ctx(epoch),
            PhoneMethod::PhoneBatch,
            json!({
                "expectedForegroundBundle": "com.apple.Preferences",
                "steps": [
                    {"method": "observe", "args": {}},
                    {"method": "tap", "args": {"ref": "@e1"}}
                ]
            }),
        )
        .await
        .expect("app_switched returns structured halt receipt");

    assert_eq!(reply.effect, Effect::NotSent);
    assert_eq!(reply.value["halted"], json!(true));
    assert_eq!(reply.value["haltReason"], json!("app_switched"));
    assert_eq!(reply.value["finalVerdict"], json!("refused"));
    assert_eq!(reply.value["refusal"]["code"], json!("app_switched"));
    assert!(
        driver.tapped_refs().is_empty(),
        "tap in switched app must NEVER execute"
    );
}

#[tokio::test]
async fn screen_cell_phone_batch_resolves_obs_ref_and_charges_call_budget() {
    use crate::screen::child::CellRequest;
    use crate::screen::supervisor::Supervisor;

    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    driver.set_foreground_bundle(Some("com.apple.Preferences".into()));
    driver.set_custom_elements(Some(vec![element("@e1", "button", "Wi-Fi", false)]));
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::new(adapter),
        Arc::new(AllowAllPhonePolicy),
    ));

    let supervisor = Supervisor::new(crate::screen::test_support::ensure_helper())
        .with_phone_engine(Some(phone_engine));
    async fn run_code(
        sup: &Supervisor,
        code: &str,
        cell_id: &str,
    ) -> crate::screen::supervisor::CellResult {
        sup.run(
            sup.admit("t-cell-batch").unwrap(),
            CellRequest {
                run_id: "run-cell-batch",
                turn_id: "turn-cell-batch",
                cell_id,
                code,
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: crate::screen::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: crate::screen::ScreenBindingHints::empty(),
                upload_roots: &[],
                brain_deadline: None,
            },
        )
        .await
        .unwrap()
    }

    // 1. JS `phone.batch` resolves `obs.ref(1)` handles cleanly and returns per-step receipts.
    let ok = run_code(
        &supervisor,
        r#"
            const phone = await screen.phone();
            await phone.claimControl();
            const obs = await phone.observe();
            const res = await phone.batch([
                { method: 'tap', target: obs.ref(1) },
                { method: 'observe' },
            ], { expectedForegroundBundle: 'com.apple.Preferences' });
            return {
                halted: res.halted,
                completedSteps: res.completedSteps,
                methods: res.steps.map((s) => s.method),
            };
        "#,
        "cell-batch-ok",
    )
    .await;
    assert_eq!(ok.frame["status"], "completed", "{}", ok.frame);
    assert_eq!(
        ok.frame["value"],
        json!({
            "halted": false,
            "completedSteps": 2,
            "methods": ["tap", "observe"]
        })
    );
    assert_eq!(driver.tapped_refs(), vec!["@e1"]);

    // 2. CallBudget charges all N steps of each batch: 4 * 16 = 64 + bind/claim > 64 -> call_limit!
    let over = run_code(
        &supervisor,
        r#"
            const phone = await screen.phone();
            await phone.claimControl();
            const batch16 = Array.from({ length: 16 }, () => ({ method: 'observe' }));
            await phone.batch(batch16);
            await phone.batch(batch16);
            await phone.batch(batch16);
            try {
                await phone.batch(batch16);
                return { caught: false };
            } catch (e) {
                return { caught: true, code: e.code, nothingSent: e.nothingSent };
            }
        "#,
        "cell-batch-budget",
    )
    .await;
    assert_eq!(over.frame["status"], "completed", "{}", over.frame);
    assert_eq!(
        over.frame["value"],
        json!({ "caught": true, "code": "call_limit", "nothingSent": true })
    );
}

#[tokio::test]
async fn screen_cell_phone_batch_taint_abort_pierces_try_catch_with_sanitized_summary() {
    use crate::screen::child::CellRequest;
    use crate::screen::supervisor::Supervisor;

    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    driver.set_custom_elements(Some(vec![element(
        "@e1",
        "button",
        "SECRET_LABEL_DO_NOT_LEAK",
        false,
    )]));
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::new(adapter),
        Arc::new(AllowAllPhonePolicy),
    ));

    let supervisor = Supervisor::new(crate::screen::test_support::ensure_helper())
        .with_phone_engine(Some(phone_engine));
    // Warm up bind + claim + observe in cell 1, then arm unknown fault before cell 2 batch!
    let prep = supervisor
        .run(
            supervisor.admit("t-cell-taint").unwrap(),
            CellRequest {
                run_id: "run-cell-taint",
                turn_id: "turn-cell-taint",
                cell_id: "cell-prep",
                code: r#"
                    const phone = await screen.phone();
                    await phone.claimControl();
                    const obs = await phone.observe();
                    return { snap: obs.snapshotId };
                "#,
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: crate::screen::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: crate::screen::ScreenBindingHints::empty(),
                upload_roots: &[],
                brain_deadline: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(prep.frame["status"], "completed", "{}", prep.frame);

    driver.arm_unknown_fault();
    let aborted = supervisor
        .run(
            supervisor.admit("t-cell-taint").unwrap(),
            CellRequest {
                run_id: "run-cell-taint",
                turn_id: "turn-cell-taint",
                cell_id: "cell-taint",
                code: r#"
                    const phone = await screen.phone();
                    try {
                        await phone.batch([
                            { method: 'tap', args: { ref: '@e1' } },
                            { method: 'press', args: { button: 'home' } },
                        ]);
                        return 'swallowed';
                    } catch (e) {
                        return 'caught:' + e.code;
                    }
                "#,
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: crate::screen::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: crate::screen::ScreenBindingHints::empty(),
                upload_roots: &[],
                brain_deadline: None,
            },
        )
        .await
        .unwrap();

    assert_eq!(aborted.frame["status"], "aborted", "{}", aborted.frame);
    assert_eq!(
        aborted.frame["abortReason"], "taint_abort",
        "{}",
        aborted.frame
    );
    assert_eq!(aborted.frame["poisoned"], json!(true), "{}", aborted.frame);
    let summary = &aborted.frame["error"]["batchSummary"];
    assert_eq!(summary["halted"], json!(true), "{}", aborted.frame);
    assert_eq!(summary["haltedAtStep"], json!(0), "{}", aborted.frame);
    assert_eq!(summary["steps"].as_array().unwrap().len(), 1);
    assert_eq!(summary["steps"][0]["method"], json!("tap"));
    assert_eq!(summary["steps"][0]["verdict"], json!("unverifiable"));
    assert!(
        !aborted
            .frame
            .to_string()
            .contains("SECRET_LABEL_DO_NOT_LEAK"),
        "taint_abort error must never leak element labels or PII: {}",
        aborted.frame
    );
}

#[tokio::test]
async fn screen_cell_phone_batch_with_observe_screenshot_attaches_top_level_image_ref() {
    use crate::screen::child::CellRequest;
    use crate::screen::supervisor::Supervisor;

    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    driver.set_foreground_bundle(Some("com.apple.Preferences".into()));
    driver.set_custom_elements(Some(vec![element("@e1", "button", "Wi-Fi", false)]));
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::new(adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(crate::screen::test_support::ensure_helper())
        .with_phone_engine(Some(phone_engine));

    let res = supervisor
        .run(
            supervisor.admit("t-cell-batch-img").unwrap(),
            CellRequest {
                run_id: "run-cell-batch-img",
                turn_id: "turn-cell-batch-img",
                cell_id: "cell-batch-img",
                code: r#"
                    const phone = await screen.phone();
                    const out = await phone.batch([
                        { method: 'observe', args: { screenshot: true } },
                    ]);
                    return {
                        halted: out.halted,
                        completedSteps: out.completedSteps,
                        hasTopImageRef: typeof out.imageRef === 'string' && out.imageRef.length > 0,
                        stepImageRef: out.steps[0].value.imageRef,
                        topImageRef: out.imageRef,
                    };
                "#,
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: crate::screen::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: crate::screen::ScreenBindingHints::empty(),
                upload_roots: &[],
                brain_deadline: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(res.frame["value"]["halted"], json!(false));
    assert_eq!(res.frame["value"]["completedSteps"], json!(1));
    assert_eq!(
        res.frame["value"]["topImageRef"], res.frame["value"]["stepImageRef"],
        "top-level imageRef must match in-batch observe screenshot imageRef without invalid_image error: {}",
        res.frame
    );
}
#[tokio::test]
async fn screen_cell_asserts_keep_refs_and_a_final_observation_gives_new_ones() {
    use crate::screen::child::CellRequest;
    use crate::screen::supervisor::Supervisor;

    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    driver.set_foreground_bundle(Some("com.apple.Preferences".into()));
    driver.set_custom_elements(Some(vec![element("@e1", "button", "Wi-Fi", false)]));
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::new(adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(crate::screen::test_support::ensure_helper())
        .with_phone_engine(Some(phone_engine));

    let res = supervisor
        .run(
            supervisor.admit("t-cell-fast").unwrap(),
            CellRequest {
                run_id: "run-cell-fast",
                turn_id: "turn-cell-fast",
                cell_id: "cell-fast",
                code: r#"
                    const phone = await screen.phone();
                    await phone.claimControl();
                    const obs = await phone.observe();
                    const held = obs.ref(1);
                    await phone.assert({ text: 'Wi-Fi', foregroundBundle: 'com.apple.Preferences' });
                    let miss;
                    try { await phone.assert({ text: 'Bluetooth' }); }
                    catch (e) { miss = { code: e.code, nothingSent: e.nothingSent }; }
                    await phone.tap(held);
                    const run = await phone.batch([
                        { method: 'waitFor', args: { text: 'Wi-Fi', timeoutMs: 2000 } },
                        { method: 'assert', args: { label: 'Wi-Fi' } },
                        { method: 'sleep', args: { ms: 10 } },
                    ], { finalObserve: true });
                    await phone.tap(run.finalObservation.ref(1));
                    return {
                        miss,
                        halted: run.halted,
                        methods: run.steps.map((s) => s.method),
                    };
                "#,
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: crate::screen::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: crate::screen::ScreenBindingHints::empty(),
                upload_roots: &[],
                brain_deadline: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!({
            "miss": { "code": "assertion_failed", "nothingSent": true },
            "halted": false,
            "methods": ["wait_for", "assert", "sleep"],
        }),
        "{}",
        res.frame
    );
    assert_eq!(driver.tapped_refs(), vec!["@e1", "@e1"]);
}
