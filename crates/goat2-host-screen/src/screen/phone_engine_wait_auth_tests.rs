//! Host-level tests for `phone.waitAuth` through [`Goat2PhoneEngine::call`] on the in-process mock.

use std::sync::Arc;
use std::time::Duration;

use goat2_phone::{
    CommandTarget, CommandVerdict, Goat2PhoneAdapter, MockPhoneDriver, PhoneCommand,
};
use serde_json::json;

use crate::screen::phone_port::{
    AllowAllPhonePolicy, AppLimits, Effect, Goat2PhoneEngine, PhoneBinding, PhoneCallCtx,
    PhoneEngine, PhoneMethod,
};

const DEVICE: &str = "mock-ios-01";

async fn setup(
    locked: bool,
) -> (
    Arc<Goat2PhoneEngine>,
    Arc<Goat2PhoneAdapter>,
    Arc<MockPhoneDriver>,
    u64,
) {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(locked);
    let adapter = Arc::new(adapter);
    let lease = adapter.claim_control(DEVICE, "auth-test").await.unwrap();
    let engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    (engine, adapter, driver, lease.control_epoch)
}

fn ctx(epoch: u64, budget: Duration) -> PhoneCallCtx {
    PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-auth"),
        run_id: goat2_contracts::RunId::new("run-auth"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: DEVICE.to_owned(),
            control_epoch: Some(epoch),
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + budget,
        secret_requests: None,
    }
}

async fn home_verdict(adapter: &Goat2PhoneAdapter, epoch: u64) -> (CommandVerdict, Option<String>) {
    let receipt = adapter
        .act(
            CommandTarget::with_epoch(DEVICE, epoch),
            PhoneCommand::Button {
                button: "home".to_owned(),
            },
        )
        .await;
    (receipt.verdict, receipt.error_code)
}

#[test]
fn wait_auth_is_a_wired_effecting_method() {
    assert_eq!(
        PhoneMethod::from_wire("phone_wait_auth"),
        Some(PhoneMethod::PhoneWaitAuth)
    );
    assert!(PhoneMethod::PhoneWaitAuth.is_effecting());
}

#[tokio::test(start_paused = true)]
async fn resumes_only_after_the_phone_goes_from_locked_to_unlocked() {
    let (engine, adapter, driver, epoch) = setup(true).await;
    let call = {
        let engine = Arc::clone(&engine);
        tokio::spawn(async move {
            engine
                .call(
                    ctx(epoch, Duration::from_secs(60)),
                    PhoneMethod::PhoneWaitAuth,
                    json!({ "reason": "Unlock with Face ID", "timeoutMs": 30_000 }),
                )
                .await
        })
    };
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!call.is_finished(), "still locked: the handoff stays open");
    let pending = adapter.pending_wait_auth(DEVICE).await.unwrap();
    assert!(
        pending.is_some(),
        "the handoff is open while the person authenticates"
    );
    assert_eq!(
        home_verdict(&adapter, epoch).await.1.as_deref(),
        Some("wait_auth_pending"),
        "input is refused while the person authenticates"
    );
    driver.set_locked(false);
    let reply = call.await.unwrap().expect("resumes once unlocked");
    assert_eq!(reply.value["authenticated"], json!(true));
    assert_eq!(reply.value["deviceId"], json!(DEVICE));
    assert!(reply.value.get("resumeToken").is_none() && !reply.value.to_string().contains("wrt_"));
    assert_eq!(reply.effect, Effect::Started);
    assert!(adapter.pending_wait_auth(DEVICE).await.unwrap().is_none());
    assert_eq!(
        home_verdict(&adapter, epoch).await.0,
        CommandVerdict::Confirmed
    );
}

#[tokio::test(start_paused = true)]
async fn a_phone_that_never_locks_is_unverified_and_the_handoff_closes() {
    let (engine, adapter, _driver, epoch) = setup(false).await;
    let err = engine
        .call(
            ctx(epoch, Duration::from_secs(60)),
            PhoneMethod::PhoneWaitAuth,
            json!({ "reason": "Approve the sign-in", "timeoutMs": 3_000 }),
        )
        .await
        .expect_err("an unlocked phone proves no authentication");
    assert_eq!(err.code(), "wait_auth_unverified");
    assert!(err.nothing_sent());
    assert!(adapter.pending_wait_auth(DEVICE).await.unwrap().is_none());
    assert_eq!(
        home_verdict(&adapter, epoch).await.0,
        CommandVerdict::Confirmed
    );
}

#[tokio::test(start_paused = true)]
async fn a_phone_still_locked_at_the_deadline_times_out_and_the_handoff_closes() {
    let (engine, adapter, _driver, epoch) = setup(true).await;
    let err = engine
        .call(
            ctx(epoch, Duration::from_secs(60)),
            PhoneMethod::PhoneWaitAuth,
            json!({ "reason": "Enter the passcode", "timeoutMs": 2_000 }),
        )
        .await
        .expect_err("still locked");
    assert_eq!(err.code(), "wait_auth_timeout");
    assert!(err.nothing_sent());
    assert!(adapter.pending_wait_auth(DEVICE).await.unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn a_cancelled_call_withdraws_its_handoff() {
    let (engine, adapter, _driver, epoch) = setup(true).await;
    let call = {
        let engine = Arc::clone(&engine);
        tokio::spawn(async move {
            engine
                .call(
                    ctx(epoch, Duration::from_secs(60)),
                    PhoneMethod::PhoneWaitAuth,
                    json!({ "reason": "Unlock", "timeoutMs": 30_000 }),
                )
                .await
        })
    };
    // discipline-allow: test-fixed-sleep start_paused virtual clock; no real child or wall time
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(adapter.pending_wait_auth(DEVICE).await.unwrap().is_some());
    call.abort();
    let _ = call.await;
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    assert!(adapter.pending_wait_auth(DEVICE).await.unwrap().is_none());
}

#[tokio::test(start_paused = true)]
async fn refuses_bad_arguments_and_a_second_handoff_before_sending() {
    let (engine, adapter, _driver, epoch) = setup(true).await;
    for args in [
        json!({}),
        json!({ "reason": "  " }),
        json!({ "reason": "a\nb" }),
        json!({ "reason": "x".repeat(201) }),
        json!({ "reason": "ok", "timeoutMs": 999 }),
        json!({ "reason": "ok", "timeoutMs": 120_001 }),
    ] {
        let err = engine
            .call(
                ctx(epoch, Duration::from_secs(60)),
                PhoneMethod::PhoneWaitAuth,
                args.clone(),
            )
            .await
            .expect_err("invalid");
        assert_eq!(err.code(), "invalid_argument", "{args}");
        assert!(err.nothing_sent());
    }
    assert!(adapter.pending_wait_auth(DEVICE).await.unwrap().is_none());
    let issue = adapter
        .begin_wait_auth_for(CommandTarget::with_epoch(DEVICE, epoch), "other", 30_000)
        .await
        .unwrap();
    let err = engine
        .call(
            ctx(epoch, Duration::from_secs(60)),
            PhoneMethod::PhoneWaitAuth,
            json!({ "reason": "Unlock" }),
        )
        .await
        .expect_err("one handoff at a time");
    assert_eq!(err.code(), "wait_auth_pending");
    assert_eq!(
        adapter
            .pending_wait_auth(DEVICE)
            .await
            .unwrap()
            .map(|c| c.challenge_id),
        Some(issue.challenge.challenge_id)
    );
}
