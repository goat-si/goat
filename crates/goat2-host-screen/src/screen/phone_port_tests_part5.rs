use super::*;

#[tokio::test]
async fn unknown_effect_triggers_uncatchable_taint_abort_piercing_try_catch() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let device_id = adapter.default_device_id().await.unwrap();
    let adapter = Arc::new(adapter);
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    let setup = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint",
        "cell-1",
        r#"
            const phone = await screen.phone();
            await phone.claimControl();
            await phone.observe();
            return 'ready';
        "#,
        json!({}),
    )
    .await;
    assert_eq!(setup.frame["status"], "completed", "{}", setup.frame);

    // Arm a one-shot ActionEffect::Unknown fault on the next mutating driver call.
    driver.arm_unknown_fault();

    let tainted = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint",
        "cell-2",
        r#"
            let caught = false;
            try {
                await phone.tap('@e2');
            } catch (e) {
                caught = true;
            }
            // Must never execute because taint_abort pierces try/catch immediately.
            await phone.tap('@e1');
            return { caught };
        "#,
        json!({}),
    )
    .await;

    assert_eq!(tainted.frame["status"], "aborted", "{}", tainted.frame);
    assert_eq!(
        tainted.frame["abortReason"], "taint_abort",
        "{}",
        tainted.frame
    );
    assert!(tainted.poisoned, "tainted cell must poison the child");
    assert!(tainted.unknown_outcome.is_some());
    assert_eq!(
        tainted.frame["hostErrorsMayHaveLanded"], true,
        "{}",
        tainted.frame
    );
    assert!(
        tainted.frame.get("value").is_none(),
        "guest try/catch must not swallow taint_abort: {}",
        tainted.frame
    );
    assert!(
        !tainted.possibly_landed_call_ids.is_empty(),
        "unknown phone action must be recorded as possibly landed"
    );
    assert!(
        driver.tapped_refs().is_empty(),
        "subsequent phone.tap('@e1') must never reach the driver"
    );
    assert!(
        adapter.is_tainted(&device_id).await.unwrap(),
        "underlying phone session must be marked tainted"
    );

    // Next cell BEFORE observe must still refuse with tainted_session.
    let blocked = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint-2",
        "cell-3",
        r#"
            const phone = await screen.phone();
            try {
                await phone.tap('@e2');
                return { ok: true };
            } catch (e) {
                return { ok: false, code: e.code };
            }
        "#,
        json!({}),
    )
    .await;
    assert_eq!(blocked.frame["status"], "completed", "{}", blocked.frame);
    assert_eq!(blocked.frame["value"]["code"], "tainted_session");

    // Observing while locked must NOT clear taint.
    driver.set_locked(true);
    let locked_obs = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint-3",
        "cell-4",
        r#"
            const phone = await screen.phone();
            const obs = await phone.observe();
            return { locked: obs.locked };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        locked_obs.frame["status"], "completed",
        "{}",
        locked_obs.frame
    );
    assert_eq!(locked_obs.frame["value"]["locked"], true);
    assert!(
        adapter.is_tainted(&device_id).await.unwrap(),
        "locked observe must not clear session taint"
    );

    // Clean unlocked observe clears taint and unblocks subsequent mutations (SIM-03).
    driver.set_locked(false);
    let recovered = run_cell(
        &supervisor,
        "t-taint",
        "turn-taint-4",
        "cell-5",
        r#"
            const phone = await screen.phone();
            const obs = await phone.observe();
            const tap = await phone.tap('@e2');
            return { snapshotId: obs.snapshotId, tappedRef: tap.refId };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        recovered.frame["status"], "completed",
        "{}",
        recovered.frame
    );
    assert_eq!(recovered.frame["value"]["tappedRef"], "@e2");
    assert!(
        !adapter.is_tainted(&device_id).await.unwrap(),
        "clean unlocked observe must clear session taint"
    );
    assert_eq!(driver.tapped_refs(), vec!["@e2".to_owned()]);
}

#[tokio::test]
async fn lowering_only_limits_are_enforced_on_screen_phone() {
    let (adapter, _driver) = Goat2PhoneAdapter::with_mock_default();
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::new(adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    // 1. callsPerCell lowered to 2 -> 3rd call (phone.observe) refused with call_limit.
    let call_capped = run_cell(
        &supervisor,
        "t-cap-1",
        "turn-cap",
        "cell-cap-calls",
        r#"
            const phone = await screen.phone();
            await phone.describe();
            let err = null;
            try {
                await phone.observe();
            } catch (e) {
                err = { code: e.code, nothingSent: e.nothingSent };
            }
            return err;
        "#,
        json!({ "callsPerCell": 2 }),
    )
    .await;
    assert_eq!(
        call_capped.frame["status"], "completed",
        "{}",
        call_capped.frame
    );
    assert_eq!(
        call_capped.frame["value"],
        json!({ "code": "call_limit", "nothingSent": true }),
        "{}",
        call_capped.frame
    );

    // 2. returnBytes lowered to 768 -> phone_bind fits, phone.describe() refused with reply_too_large.
    let byte_capped = run_cell(
        &supervisor,
        "t-cap-2",
        "turn-cap",
        "cell-cap-bytes",
        r#"
            const phone = await screen.phone();
            let err = null;
            try {
                await phone.describe();
            } catch (e) {
                err = { code: e.code, nothingSent: e.nothingSent };
            }
            return err;
        "#,
        json!({ "returnBytes": 768 }),
    )
    .await;
    assert_eq!(
        byte_capped.frame["status"], "completed",
        "{}",
        byte_capped.frame
    );
    assert_eq!(
        byte_capped.frame["value"],
        json!({ "code": "reply_too_large", "nothingSent": true }),
        "{}",
        byte_capped.frame
    );
}

#[tokio::test]
async fn default_phone_engine_fails_closed_when_policy_unconfigured() {
    let engine = Goat2PhoneEngine::new_default();
    let thread = goat2_contracts::ThreadId::new("t-unconfigured");
    assert_eq!(
        engine.readiness(&thread).await,
        PhoneReadiness::NotReady {
            code: "phone_access_policy_unconfigured",
            next_step: "Host phone access policy is not configured; nothing was sent.",
        }
    );
    let err = engine
        .call(
            PhoneCallCtx {
                thread,
                run_id: goat2_contracts::RunId::new("run-1"),
                turn_id: "turn-1".into(),
                cell_id: "cell-1".into(),
                call_id: 1,
                binding: None,
                target_ref: None,
                limits: AppLimits::default(),
                deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                secret_requests: None,
                cursor_batch_hook: None,
                upload_roots: Default::default(),
            },
            PhoneMethod::PhoneBind,
            json!({}),
        )
        .await
        .expect_err("unconfigured default engine must refuse phone_bind fail-closed");
    assert_eq!(err.code(), "phone_access_policy_unconfigured");
    assert!(err.nothing_sent());
}

#[tokio::test]
async fn low_level_claim_refuses_preempt_and_owner_and_blocks_cross_thread_takeover_or_release() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let adapter = Arc::new(adapter);
    let device_id = adapter.default_device_id().await.unwrap();
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    // Thread 1 binds and claims control legitimately.
    let t1_claim = run_cell(
        &supervisor,
        "thread-owner-1",
        "turn-1",
        "cell-1",
        r#"
            const phone = await screen.phone();
            const lease = await phone.claimControl();
            return { owner: lease.owner, epoch: lease.controlEpoch };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(t1_claim.frame["status"], "completed", "{}", t1_claim.frame);
    assert_eq!(
        t1_claim.frame["value"]["owner"],
        json!("screen-cell:thread-owner-1"),
        "{}",
        t1_claim.frame
    );
    let owner_epoch = t1_claim.frame["value"]["epoch"].as_u64().unwrap();

    // Thread 2 attempts low-level preempt+spoofed owner, normal claimControl, and releaseControl.
    let t2_attack = run_cell(
        &supervisor,
        "thread-attacker-2",
        "turn-2",
        "cell-2",
        r#"
            const phone = await screen.phone();
            let lowPreemptErr = null;
            try {
                await screen.phone_claim_control({
                    targetRef: phone.targetRef,
                    preempt: true,
                    owner: 'spoof',
                });
            } catch (e) {
                lowPreemptErr = { code: e.code, nothingSent: e.nothingSent };
            }
            let claimErr = null;
            try {
                await phone.claimControl();
            } catch (e) {
                claimErr = { code: e.code, nothingSent: e.nothingSent };
            }
            let releaseErr = null;
            try {
                await phone.releaseControl();
            } catch (e) {
                releaseErr = { code: e.code, nothingSent: e.nothingSent };
            }
            return { lowPreemptErr, claimErr, releaseErr };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        t2_attack.frame["status"], "completed",
        "{}",
        t2_attack.frame
    );
    assert_eq!(
        t2_attack.frame["value"]["lowPreemptErr"],
        json!({ "code": "invalid_argument", "nothingSent": true }),
        "{}",
        t2_attack.frame
    );
    assert_eq!(
        t2_attack.frame["value"]["claimErr"]["nothingSent"],
        json!(true),
        "thread 2 must not steal thread 1's lock: {}",
        t2_attack.frame
    );
    assert_eq!(
        t2_attack.frame["value"]["releaseErr"]["nothingSent"],
        json!(true),
        "thread 2 must not release thread 1's lock: {}",
        t2_attack.frame
    );

    // Verify Thread 1's control lock and epoch are completely untouched.
    let lock = adapter.lock_state(&device_id).await.unwrap();
    assert_eq!(lock.owner.as_deref(), Some("screen-cell:thread-owner-1"));
    assert_eq!(lock.control_epoch, owner_epoch);
    assert!(driver.tapped_refs().is_empty());
}

struct SessionAwareTestPolicy {
    open_sessions: std::sync::Mutex<std::collections::HashSet<String>>,
    reclaimable_owners: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl SessionAwareTestPolicy {
    fn new(open: &[&str], reclaimable: &[&str]) -> Self {
        Self {
            open_sessions: std::sync::Mutex::new(open.iter().map(|s| (*s).to_owned()).collect()),
            reclaimable_owners: std::sync::Mutex::new(
                reclaimable.iter().map(|s| (*s).to_owned()).collect(),
            ),
        }
    }
}

#[async_trait::async_trait]
impl PhoneAccessPolicy for SessionAwareTestPolicy {
    async fn check_readiness(&self, _thread: &goat2_contracts::ThreadId) -> PhoneReadiness {
        PhoneReadiness::Ready
    }

    async fn check_mutation(
        &self,
        _thread: &goat2_contracts::ThreadId,
        _device_id: &str,
    ) -> PhoneAccessDecision {
        PhoneAccessDecision::Allowed
    }

    async fn has_open_session(&self, thread: &goat2_contracts::ThreadId, _device_id: &str) -> bool {
        self.open_sessions.lock().unwrap().contains(thread.as_str())
    }

    async fn can_reclaim_stale_lease(&self, _device_id: &str, owner: &str) -> bool {
        self.reclaimable_owners.lock().unwrap().contains(owner)
    }
}

#[tokio::test]
async fn claim_control_maps_control_lock_denied_distinguishes_device_open_and_reclaims_stale_leases()
 {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let adapter = Arc::new(adapter);
    let device_id = adapter.default_device_id().await.unwrap();

    // Thread A holds the control lease as an active holder.
    let active_lease = adapter
        .claim_control(&device_id, "screen-cell:thread-active")
        .await
        .unwrap();

    async fn call_claim(
        engine: &Goat2PhoneEngine,
        device_id: &str,
        thread: &str,
    ) -> Result<PhoneReply, PhoneError> {
        engine
            .call(
                PhoneCallCtx {
                    thread: goat2_contracts::ThreadId::new(thread),
                    run_id: goat2_contracts::RunId::new("run-claim"),
                    turn_id: "turn-claim".into(),
                    cell_id: "cell-claim".into(),
                    call_id: 1,
                    binding: Some(PhoneBinding {
                        device_id: device_id.to_owned(),
                        control_epoch: None,
                        host: None,
                    }),
                    target_ref: None,
                    limits: AppLimits::default(),
                    deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                    secret_requests: None,
                    cursor_batch_hook: None,
                    upload_roots: Default::default(),
                },
                PhoneMethod::PhoneClaimControl,
                json!({}),
            )
            .await
    }

    // 1. Thread B has NOT called device.open -> control_lock_denied with exact device.open nextStep.
    let policy = Arc::new(SessionAwareTestPolicy::new(
        &["thread-active", "thread-opened"],
        &[],
    ));
    let engine = Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), policy);
    let before_open = call_claim(&engine, &device_id, "thread-not-opened")
        .await
        .unwrap_err();
    assert_eq!(before_open.code(), "control_lock_denied");
    assert!(before_open.nothing_sent());
    assert_eq!(
        before_open.next_step(),
        Some("Call device.open for this device first, then call phone.claimControl().")
    );
    assert_eq!(
        before_open.detail().map(|d| d.as_str()),
        Some("device_session_required")
    );

    // 2. Thread C HAS opened a session, while Thread A is an active holder (not reclaimable):
    // preserves code "control_lock_denied" (NOT "phone_refused"), names device.open and
    // phone.releaseControl(), and NEVER says "Call phone.observe()...".
    let contested = call_claim(&engine, &device_id, "thread-opened")
        .await
        .unwrap_err();
    assert_eq!(contested.code(), "control_lock_denied");
    assert!(contested.nothing_sent());
    let next_step = contested.next_step().unwrap_or_default();
    assert!(
        next_step.contains("device.open") && next_step.contains("phone.releaseControl()"),
        "unexpected nextStep: {next_step}"
    );
    assert!(
        !next_step.contains("Call phone.observe()"),
        "control_lock_denied nextStep must never suggest phone.observe(): {next_step}"
    );
    let still_held = adapter.lock_state(&device_id).await.unwrap();
    assert_eq!(
        still_held.owner.as_deref(),
        Some("screen-cell:thread-active")
    );
    assert_eq!(still_held.control_epoch, active_lease.control_epoch);

    // 3. Releasing thread-active's lease via PhoneEngine::release_thread_control only drops its
    // own lease (never another thread's).
    engine
        .release_thread_control(&device_id, "thread-other")
        .await;
    assert_eq!(
        adapter
            .lock_state(&device_id)
            .await
            .unwrap()
            .owner
            .as_deref(),
        Some("screen-cell:thread-active")
    );
    engine
        .release_thread_control(&device_id, "thread-active")
        .await;
    assert_eq!(adapter.lock_state(&device_id).await.unwrap().owner, None);

    // 4. Stale `physical-ios-service` lease is reclaimed cleanly once policy confirms it is idle
    // and no human touch yield is active; active human touch blocks reclamation.
    adapter
        .grant_control(&device_id, "physical-ios-service")
        .await
        .unwrap();
    let reclaim_policy = Arc::new(SessionAwareTestPolicy::new(
        &["thread-opened"],
        &["physical-ios-service"],
    ));
    let reclaim_engine = Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), reclaim_policy);
    // Simulate an active human touch yield: must NOT preempt active human touch!
    reclaim_engine.note_human_input(&device_id, crate::screen::collab::HumanInputKind::Tap);
    let blocked_by_human = call_claim(&reclaim_engine, &device_id, "thread-opened")
        .await
        .unwrap_err();
    assert_eq!(blocked_by_human.code(), "control_lock_denied");
    assert_eq!(
        adapter
            .lock_state(&device_id)
            .await
            .unwrap()
            .owner
            .as_deref(),
        Some("physical-ios-service")
    );

    // Fresh engine with no active human touch reclaims the stale idle service lease cleanly.
    let reclaim_engine_clear = Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(SessionAwareTestPolicy::new(
            &["thread-opened"],
            &["physical-ios-service"],
        )),
    );
    let claimed = call_claim(&reclaim_engine_clear, &device_id, "thread-opened")
        .await
        .expect("stale idle physical-ios-service lease should be reclaimed");
    assert_eq!(claimed.value["owner"], json!("screen-cell:thread-opened"));
}
