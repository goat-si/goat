//! A person's touch or typing on a phone yields agent mutations: refused with nothing sent and
//! `retryAfterMs`, then a fresh `phone.observe()` lets the agent continue.

use std::sync::Arc;

use goat2_phone::Goat2PhoneAdapter;
use serde_json::{Value, json};

use super::*;
use crate::screen::child::CellRequest;
use crate::screen::collab::HumanInputKind;
use crate::screen::supervisor::{CellResult, Supervisor};

async fn run(supervisor: &Supervisor, cell_id: &str, code: &str) -> CellResult {
    let request = CellRequest {
        run_id: "run-1",
        turn_id: "turn-1",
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
    };
    supervisor
        .run(supervisor.admit("t-collab").unwrap(), request)
        .await
        .unwrap()
}

const TAP_CELL: &str = r#"
    const phone = await screen.phone('sim-collab');
    try {
        const tap = await phone.tap({ x: 10, y: 20 });
        return { ok: true, verdict: tap.verdict };
    } catch (e) {
        return { ok: false, code: e.code, nothingSent: e.nothingSent, retryAfterMs: e.retryAfterMs ?? null };
    }
"#;

#[tokio::test]
async fn phone_tap_yields_to_a_person_then_resumes_after_a_fresh_observe() {
    let driver = Arc::new(goat2_phone::MockPhoneDriver::new("sim-collab"));
    driver.set_locked(false);
    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(Arc::clone(&driver)));
    let engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(crate::screen::test_support::ensure_helper())
        .with_phone_engine(Some(Arc::clone(&engine) as Arc<dyn PhoneEngine>));
    let claimed = run(
        &supervisor,
        "cell-claim",
        "const phone = await screen.phone('sim-collab'); await phone.claimControl(); return true;",
    )
    .await;
    assert_eq!(claimed.frame["status"], "completed", "{}", claimed.frame);

    let describe = "const phone = await screen.phone('sim-collab'); return (await phone.describe()).collabState;";
    let calm = run(&supervisor, "cell-describe-0", describe).await;
    assert_eq!(calm.frame["value"], json!("CONTINUE"), "{}", calm.frame);

    // The live preview reports the person's tap (device ids differ in case across paths).
    assert!(engine.note_human_input("SIM-COLLAB", HumanInputKind::Tap));
    let busy = run(&supervisor, "cell-describe-1", describe).await;
    assert_eq!(busy.frame["value"], json!("YIELD"), "{}", busy.frame);
    let yielded = run(&supervisor, "cell-yield", TAP_CELL).await;
    let value: &Value = &yielded.frame["value"];
    assert_eq!(value["ok"], json!(false), "{}", yielded.frame);
    assert_eq!(value["code"], json!("human_input_active"));
    assert_eq!(value["nothingSent"], json!(true));
    let retry = value["retryAfterMs"].as_u64().expect("retryAfterMs");
    assert!(retry > 0 && retry <= 750, "retryAfterMs {retry}");
    assert!(
        driver.live_input_events().is_empty(),
        "nothing reached the phone"
    );

    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    let stale = run(&supervisor, "cell-stale", TAP_CELL).await;
    assert_eq!(
        stale.frame["value"]["code"],
        json!("stale_reference"),
        "{}",
        stale.frame
    );
    assert_eq!(stale.frame["value"]["nothingSent"], json!(true));
    assert!(driver.live_input_events().is_empty());

    let observed = run(
        &supervisor,
        "cell-observe",
        "const phone = await screen.phone('sim-collab'); await phone.observe(); return true;",
    )
    .await;
    assert_eq!(observed.frame["status"], "completed", "{}", observed.frame);
    let resumed = run(&supervisor, "cell-resume", TAP_CELL).await;
    assert_eq!(
        resumed.frame["value"]["ok"],
        json!(true),
        "{}",
        resumed.frame
    );
    assert_eq!(
        driver.live_input_events().len(),
        2,
        "touch begin + end after resume"
    );
}

#[tokio::test]
async fn typing_on_the_preview_yields_for_three_seconds_and_other_phones_continue() {
    let driver = Arc::new(goat2_phone::MockPhoneDriver::new("sim-collab"));
    driver.set_locked(false);
    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(Arc::clone(&driver)));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    assert!(engine.note_human_input("sim-collab", HumanInputKind::Typing));
    assert!(!engine.note_human_input("sim-collab", HumanInputKind::Tap));
    let err = engine.require_collab("sim-collab").expect_err("yield");
    assert_eq!(err.code(), "human_input_active");
    assert!(err.nothing_sent());
    assert!(
        err.retry_after_ms()
            .is_some_and(|ms| ms > 2_000 && ms <= 3_000)
    );
    assert!(engine.require_collab("other-phone").is_ok());
}
