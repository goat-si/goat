use super::*;

#[tokio::test]
async fn sim01_sim07_sim13_element_ref_rebind_lease_unobserved_stale_and_scoped_estop() {
    let driver_a = Arc::new(goat2_phone::MockPhoneDriver::new("sim-a"));
    driver_a.set_locked(false);
    let driver_b = Arc::new(goat2_phone::MockPhoneDriver::new("usb-b"));
    driver_b.set_locked(false);

    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(Arc::clone(&driver_a)));
    adapter
        .register_device_driver(driver_b.descriptor(), driver_b.clone())
        .await;
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine));

    // 1. SIM-07 (unobserved @eN): tapping '@e2' before any observe() returns stale_reference.
    let before_obs = run_cell(
        &supervisor,
        "t-multi",
        "turn-1",
        "cell-1",
        r#"
            const phone = await screen.phone('sim-a');
            const lease = await phone.claimControl();
            let err = null;
            try {
                await phone.tap('@e2');
            } catch (e) {
                err = { code: e.code, nothingSent: e.nothingSent };
            }
            return { epoch: lease.controlEpoch, err };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        before_obs.frame["status"], "completed",
        "{}",
        before_obs.frame
    );
    assert_eq!(
        before_obs.frame["value"]["err"],
        json!({ "code": "stale_reference", "nothingSent": true }),
        "{}",
        before_obs.frame
    );
    let claimed_epoch = before_obs.frame["value"]["epoch"].as_u64().unwrap();

    // 2. SIM-07 (rebind preserves control lease) + SIM-01/AND-02 (tap/type accept el.elementRef).
    // New turn + new cell in the SAME thread rebinds screen.phone('sim-a') WITHOUT calling claimControl().
    let rebind_same = run_cell(
        &supervisor,
        "t-multi",
        "turn-2",
        "cell-2",
        r#"
            const phone = await screen.phone('sim-a');
            const rehydratedEpoch = phone.controlEpoch;
            const obs = await phone.observe();
            const tapRes = await phone.tap(obs.elements[1].elementRef);
            const typeRes = await phone.type(obs.elements[0].elementRef, 'hello');
            const ptTap = await phone.tap({ x: 100, y: 200 });
            return { rehydratedEpoch, tapRef: tapRes.refId, typeLen: typeRes.textLength, ptVerdict: ptTap.verdict };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        rebind_same.frame["status"], "completed",
        "{}",
        rebind_same.frame
    );
    assert_eq!(
        rebind_same.frame["value"],
        json!({
            "rehydratedEpoch": claimed_epoch,
            "tapRef": "@e2",
            "typeLen": 5,
            "ptVerdict": "delivered",
        }),
        "{}",
        rebind_same.frame
    );

    // 3. SIM-07 isolation: ANOTHER thread binding 'sim-a' MUST NOT inherit t-multi's lease!
    let other_thread = run_cell(
        &supervisor,
        "t-other",
        "turn-1",
        "cell-other",
        r#"
            const phone = await screen.phone('sim-a');
            let ptErr = null;
            try { await phone.tap({ x: 50, y: 50 }); }
            catch (e) { ptErr = { code: e.code, nothingSent: e.nothingSent }; }
            return { epoch: phone.controlEpoch ?? null, ptErr };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        other_thread.frame["status"], "completed",
        "{}",
        other_thread.frame
    );
    assert_eq!(
        other_thread.frame["value"],
        json!({
            "epoch": null,
            "ptErr": { "code": "control_locked", "nothingSent": true },
        }),
        "{}",
        other_thread.frame
    );

    // 4. SIM-13: device-scoped phone.emergencyStop() on 'sim-a' MUST NOT stop or block 'usb-b'!
    let scoped_estop = run_cell(
        &supervisor,
        "t-multi",
        "turn-3",
        "cell-3",
        r#"
            const simA = await screen.phone('sim-a');
            const usbB = await screen.phone('usb-b');
            await usbB.claimControl();
            await usbB.observe();
            const estopA = await simA.emergencyStop();
            let simAErr = null;
            try { await simA.press('home'); }
            catch (e) { simAErr = { code: e.code, nothingSent: e.nothingSent }; }
            const usbBTap = await usbB.tap('@e2');
            return {
                estopAStopped: estopA.stoppedDevices,
                estopAScope: estopA.scope,
                simAErr,
                usbBRef: usbBTap.refId,
            };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        scoped_estop.frame["status"], "completed",
        "{}",
        scoped_estop.frame
    );
    assert_eq!(
        scoped_estop.frame["value"]["estopAStopped"],
        json!(1),
        "{}",
        scoped_estop.frame
    );
    assert_eq!(
        scoped_estop.frame["value"]["estopAScope"],
        json!("device"),
        "{}",
        scoped_estop.frame
    );
    assert_eq!(
        scoped_estop.frame["value"]["simAErr"]["nothingSent"],
        json!(true),
        "{}",
        scoped_estop.frame
    );
    assert_eq!(
        scoped_estop.frame["value"]["usbBRef"],
        json!("@e2"),
        "stopping sim-a must NOT block usb-b: {}",
        scoped_estop.frame
    );
    assert_eq!(driver_b.tapped_refs(), vec!["@e2".to_owned()]);
    assert_eq!(
        driver_b.release_hid_count(),
        0,
        "scoped emergencyStop on sim-a must not release HID on usb-b"
    );

    // 5. Explicit phone.emergencyStop({ all: true }) stops ALL devices including usb-b,
    //    AND clears controlEpoch on ALL bound phone handles in the same cell (R1-P1 #5).
    let global_estop = run_cell(
        &supervisor,
        "t-multi",
        "turn-4",
        "cell-4",
        r#"
            const simA = await screen.phone('sim-a');
            const usbB = await screen.phone('usb-b');
            const usbBEpochBefore = usbB.controlEpoch ?? null;
            let badSecretRefErr = null;
            try { await screen.phone_fill_secret({ targetRef: usbB.targetRef, refId: '@e5' }); }
            catch (e) { badSecretRefErr = { code: e.code, nothingSent: e.nothingSent }; }
            const estopAll = await simA.emergencyStop({ all: true });
            const usbBEpochAfter = usbB.controlEpoch ?? null;
            let usbBErr = null;
            try { await usbB.press('home'); }
            catch (e) { usbBErr = { code: e.code, nothingSent: e.nothingSent }; }
            return {
                stopped: estopAll.stoppedDevices,
                scope: estopAll.scope,
                usbBEpochBefore,
                usbBEpochAfter,
                usbBErr,
                badSecretRefErr,
            };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        global_estop.frame["status"], "completed",
        "{}",
        global_estop.frame
    );
    assert_eq!(global_estop.frame["value"]["stopped"], json!(2));
    assert_eq!(global_estop.frame["value"]["scope"], json!("all"));
    assert!(
        global_estop.frame["value"]["usbBEpochBefore"].is_number(),
        "usb-b should hold a rehydrated controlEpoch before global stop: {}",
        global_estop.frame
    );
    assert_eq!(
        global_estop.frame["value"]["usbBEpochAfter"],
        json!(null),
        "simA.emergencyStop({{ all: true }}) must clear usbB.controlEpoch in the same cell: {}",
        global_estop.frame
    );
    assert_eq!(
        global_estop.frame["value"]["usbBErr"]["nothingSent"],
        json!(true)
    );
    assert_eq!(
        global_estop.frame["value"]["badSecretRefErr"],
        json!({ "code": "invalid_argument", "nothingSent": true }),
        "phone_fill_secret must reject refId/@eN element refs: {}",
        global_estop.frame
    );
    assert!(driver_b.release_hid_count() >= 1);
}

/// SIM-14: `emergency_stop_phone()` -> `resume_phone_device()` / `resume_phone()` clears global
/// stop & per-device curtains so `screen.phone()` observe + claimControl work again.
#[tokio::test]
async fn sim14_supervisor_resume_phone_and_device_unblock_targets() {
    let driver_a = Arc::new(goat2_phone::MockPhoneDriver::new("sim-a"));
    driver_a.set_locked(false);
    let driver_b = Arc::new(goat2_phone::MockPhoneDriver::new("usb-b"));
    driver_b.set_locked(false);

    let adapter = Arc::new(Goat2PhoneAdapter::with_mock(Arc::clone(&driver_a)));
    adapter
        .register_device_driver(driver_b.descriptor(), driver_b.clone())
        .await;
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine.clone()));

    assert!(!phone_engine.is_emergency_stopped());
    let _ = supervisor.emergency_stop_phone().await;
    assert!(phone_engine.is_emergency_stopped());
    assert!(phone_engine.is_device_stopped("sim-a"));
    assert!(phone_engine.is_device_stopped("usb-b"));

    // Partial resume unblocks sim-a while keeping usb-b stopped.
    supervisor.resume_phone_device("sim-a").await;
    assert!(!phone_engine.is_emergency_stopped());
    assert!(!phone_engine.is_device_stopped("sim-a"));
    assert!(phone_engine.is_device_stopped("usb-b"));

    let make_ctx = |binding: Option<PhoneBinding>| PhoneCallCtx {
        thread: ThreadId::new("t-sim14"),
        run_id: RunId::new("run-sim14"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding,
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };

    let obs_a = phone_engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "sim-a".to_owned(),
                control_epoch: None,
                host: None,
            })),
            PhoneMethod::PhoneObserve,
            json!({}),
        )
        .await
        .expect("resumed sim-a must observe cleanly");
    assert!(obs_a.value["snapshotId"].is_string());

    let claim_a = phone_engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "sim-a".to_owned(),
                control_epoch: None,
                host: None,
            })),
            PhoneMethod::PhoneClaimControl,
            json!({}),
        )
        .await
        .expect("resumed sim-a must claimControl cleanly");
    assert!(claim_a.value["controlEpoch"].as_u64().unwrap() > 0);

    let claim_b_err = phone_engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "usb-b".to_owned(),
                control_epoch: None,
                host: None,
            })),
            PhoneMethod::PhoneClaimControl,
            json!({}),
        )
        .await
        .expect_err("unresumed usb-b must stay paused");
    assert_eq!(claim_b_err.code(), "control_paused");

    // Global resume unblocks usb-b as well.
    let _ = supervisor.emergency_stop_phone().await;
    assert!(phone_engine.is_emergency_stopped());
    let resume_report = supervisor
        .resume_phone()
        .await
        .expect("resume_phone returns report");
    assert_eq!(resume_report["resumed"], json!(true));
    assert!(!phone_engine.is_emergency_stopped());
    assert!(!phone_engine.is_device_stopped("usb-b"));
    let claim_b = phone_engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "usb-b".to_owned(),
                control_epoch: None,
                host: None,
            })),
            PhoneMethod::PhoneClaimControl,
            json!({}),
        )
        .await
        .expect("resume_phone must unblock usb-b");
    assert!(claim_b.value["controlEpoch"].as_u64().unwrap() > 0);
}

/// #6618: pausing a device directly on the engine must surface `collabState: "SOFT_PAUSE"` and
/// `paused: true` in `describe()`, report `is_device_stopped() == true`, and refuse
/// `claimControl()` with `control_paused` until resumed.
#[tokio::test]
async fn engine_pause_surfaces_soft_pause_in_describe_and_blocks_claim_control() {
    let adapter = Arc::new(Goat2PhoneAdapter::default());
    let drv = Arc::new(goat2_phone::MockPhoneDriver::new("emulator-5554"));
    drv.set_locked(false);
    adapter.register_device_driver(drv.descriptor(), drv).await;

    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));

    let make_ctx = || PhoneCallCtx {
        thread: ThreadId::new("thr-6618-describe"),
        run_id: RunId::new("run-6618"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: "emulator-5554".to_owned(),
            control_epoch: None,
            host: None,
        }),
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(30),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };

    // Pause directly through the engine pause path (DeviceService not involved).
    phone_engine.sync_device_paused("emulator-5554").await;

    assert!(
        phone_engine.is_device_stopped("emulator-5554"),
        "sync_device_paused must surface in is_device_stopped"
    );

    let desc = phone_engine
        .call(make_ctx(), PhoneMethod::PhoneDescribe, json!({}))
        .await
        .expect("describe succeeds on paused device");
    assert_eq!(
        desc.value["collabState"],
        json!("SOFT_PAUSE"),
        "describe() must report SOFT_PAUSE (not CONTINUE) when paused: {}",
        desc.value
    );

    let err = phone_engine
        .call(make_ctx(), PhoneMethod::PhoneClaimControl, json!({}))
        .await
        .expect_err("paused device must refuse claimControl");
    assert_eq!(err.code(), "control_paused");
    assert!(
        err.next_step().unwrap_or("").contains("Resume"),
        "control_paused nextStep must tell person/agent how to resume: {:?}",
        err.next_step()
    );

    // Explicit resume clears pause and restores CONTINUE + claimControl.
    phone_engine.sync_device_resumed("emulator-5554").await;
    assert!(!phone_engine.is_device_stopped("emulator-5554"));
    let desc_after = phone_engine
        .call(make_ctx(), PhoneMethod::PhoneDescribe, json!({}))
        .await
        .unwrap();
    assert_eq!(desc_after.value["collabState"], json!("CONTINUE"));
    let claim_ok = phone_engine
        .call(make_ctx(), PhoneMethod::PhoneClaimControl, json!({}))
        .await
        .expect("claimControl must succeed after resume");
    assert!(claim_ok.value["controlEpoch"].as_u64().unwrap() > 0);
}

/// AND-01 residual + PHY-02:
/// - `screen.phone({ deviceId: "goat-dev" })` resolves to `"emulator-5554"` via policy alias and
///   via unique Android emulator descriptor name, while rejecting ambiguous duplicate names.
/// - Read-only physical iPhone (`control_disabled`) reports `allowControl: false` in
///   `describe().locks` and `bind().control` even when the daemon holds a keep-awake lease.
#[cfg(unix)]
#[tokio::test]
async fn and01_avd_alias_bind_and_phy02_readonly_describe_locks() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    struct AliasAndReadOnlyPolicy;

    #[async_trait]
    impl PhoneAccessPolicy for AliasAndReadOnlyPolicy {
        async fn check_readiness(&self, _thread: &ThreadId) -> PhoneReadiness {
            PhoneReadiness::Ready
        }
        async fn check_mutation(&self, _thread: &ThreadId, device_id: &str) -> PhoneAccessDecision {
            if device_id.eq_ignore_ascii_case("00008130-READONLY") {
                PhoneAccessDecision::Denied {
                    code: "control_disabled",
                    next_step: "Device is in read-only mode.",
                }
            } else {
                PhoneAccessDecision::Allowed
            }
        }
        async fn resolve_device_alias(&self, requested: &str) -> Option<String> {
            (requested == "goat-dev-policy").then(|| "emulator-5554".to_owned())
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("and01-phy02.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let params = req["params"].clone();
            let resp = match method {
                "list_devices" | "refresh_devices" => json!({
                    "id": id,
                    "ok": true,
                    "result": [
                        {
                            "deviceId": "emulator-5554",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "goat-dev",
                            "osVersion": "16",
                            "transport": "adb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625
                        },
                        {
                            "deviceId": "emulator-5556",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "dup-avd",
                            "osVersion": "16",
                            "transport": "adb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625
                        },
                        {
                            "deviceId": "emulator-5558",
                            "hostId": "local",
                            "platform": "android_emulator",
                            "name": "dup-avd",
                            "osVersion": "16",
                            "transport": "adb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 2.625
                        },
                        {
                            "deviceId": "00008130-READONLY",
                            "hostId": "local",
                            "platform": "physical_ios",
                            "name": "Jun's iPhone",
                            "osVersion": "27.3",
                            "transport": "usb",
                            "locked": false,
                            "orientation": "portrait",
                            "scaleFactor": 3.0
                        }
                    ]
                }),
                "control" if params["action"] == "status" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "deviceId": params["deviceId"],
                        "allowControl": true,
                        "paused": false,
                        "owner": "physical-ios-service",
                        "controlEpoch": 7
                    }
                }),
                "status" | "describe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "emergencyStopped": false,
                        "devices": [
                            {
                                "deviceId": "00008130-READONLY",
                                "hostId": "local",
                                "platform": "physical_ios",
                                "name": "Jun's iPhone",
                                "osVersion": "27.3",
                                "transport": "usb",
                                "locked": false,
                                "orientation": "portrait",
                                "scaleFactor": 3.0
                            }
                        ],
                        "locks": [
                            {
                                "deviceId": "00008130-READONLY",
                                "allowControl": true,
                                "paused": false,
                                "owner": "physical-ios-service",
                                "controlEpoch": 7
                            }
                        ]
                    }
                }),
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AliasAndReadOnlyPolicy));
    let make_ctx = |binding: Option<PhoneBinding>| PhoneCallCtx {
        thread: ThreadId::new("t-and01"),
        run_id: RunId::new("run-and01"),
        turn_id: "turn-1".to_owned(),
        cell_id: "cell-1".to_owned(),
        call_id: 1,
        binding,
        target_ref: None,
        limits: AppLimits::default(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };

    // 1. Unique Android emulator AVD name "goat-dev" resolves to "emulator-5554".
    let by_name = engine
        .call(
            make_ctx(None),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "goat-dev" }),
        )
        .await
        .expect("unique AVD name must resolve");
    assert_eq!(by_name.value["deviceId"], json!("emulator-5554"));

    // 2. Policy alias "goat-dev-policy" resolves to "emulator-5554".
    let by_policy = engine
        .call(
            make_ctx(None),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "goat-dev-policy" }),
        )
        .await
        .expect("policy alias must resolve");
    assert_eq!(by_policy.value["deviceId"], json!("emulator-5554"));

    // 3. Ambiguous duplicate emulator name "dup-avd" must fail closed with device_not_found.
    let dup_err = engine
        .call(
            make_ctx(None),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "dup-avd" }),
        )
        .await
        .expect_err("ambiguous duplicate AVD name must not silently pick one");
    assert_eq!(dup_err.code(), "device_not_found");

    // 4. PHY-02: Read-only physical iPhone must report allowControl: false in bind.control AND describe().locks.
    let bound_ios = engine
        .call(
            make_ctx(None),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "00008130-READONLY" }),
        )
        .await
        .expect("read-only physical iPhone must bind");
    assert_eq!(bound_ios.value["control"]["allowControl"], json!(false));

    let described = engine
        .call(
            make_ctx(Some(PhoneBinding {
                device_id: "00008130-READONLY".to_owned(),
                control_epoch: None,
                host: None,
            })),
            PhoneMethod::PhoneDescribe,
            json!({}),
        )
        .await
        .expect("read-only physical iPhone must describe");
    assert_eq!(
        described.value["locks"][0]["allowControl"],
        json!(false),
        "read-only physical iPhone must not leak allowControl: true in describe().locks: {}",
        described.value
    );
    assert!(described.value["locks"][0]["owner"].is_null());

    server.abort();
}

/// H3-09: A clean post-taint observation clears session taint even if `screenshot: true` fails
/// with `image_too_large` due to the cell's `image_bytes` limit.
#[cfg(unix)]
#[tokio::test]
async fn h3_09_observe_clears_taint_before_image_too_large_error() {
    use base64::Engine as _;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("h3-09.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();
    let clear_taint_calls = Arc::new(AtomicUsize::new(0));
    let clear_taint_calls_srv = Arc::clone(&clear_taint_calls);

    let mut oversized_png = b"\x89PNG\r\n\x1a\n".to_vec();
    oversized_png.extend_from_slice(&vec![0u8; 4096]);
    let oversized_b64 = base64::engine::general_purpose::STANDARD.encode(&oversized_png);

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut line = String::new();
            if BufReader::new(read_half)
                .read_line(&mut line)
                .await
                .is_err()
                || line.is_empty()
            {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let id = req["id"].clone();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "observe" => json!({
                    "id": id,
                    "ok": true,
                    "result": {
                        "verdict": "confirmed",
                        "effect": "done",
                        "snapshotId": "snap-clean-h309",
                        "nothingSent": false,
                        "detail": {
                            "snapshotId": "snap-clean-h309",
                            "locked": false,
                            "secureScreenDetected": false,
                            "privacyCurtainActive": false,
                            "elements": [],
                            "screenshotBase64": oversized_b64
                        }
                    }
                }),
                "clear_taint" => {
                    clear_taint_calls_srv.fetch_add(1, Ordering::SeqCst);
                    json!({ "id": id, "ok": true, "result": { "cleared": true } })
                }
                _ => json!({
                    "id": id,
                    "ok": false,
                    "error": { "code": "method_not_found", "message": method }
                }),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            let _ = write_half.write_all(out.as_bytes()).await;
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::with_sidecar_socket(&sock_path));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let limits = AppLimits {
        image_bytes: 64,
        ..AppLimits::default()
    };
    let err = engine
        .call(
            PhoneCallCtx {
                thread: ThreadId::new("t-h309"),
                run_id: RunId::new("run-h309"),
                turn_id: "turn-1".to_owned(),
                cell_id: "cell-1".to_owned(),
                call_id: 1,
                binding: Some(PhoneBinding {
                    device_id: "emulator-5554".to_owned(),
                    control_epoch: None,
                    host: None,
                }),
                target_ref: None,
                limits,
                deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
                secret_requests: None,
                cursor_batch_hook: None,
                upload_roots: Default::default(),
            },
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true }),
        )
        .await
        .expect_err("oversized screenshot must still error image_too_large");
    assert_eq!(err.code(), "image_too_large");
    assert_eq!(
        clear_taint_calls.load(Ordering::SeqCst),
        1,
        "clean observation must still invoke sidecar clear_taint before image_too_large"
    );
    server.abort();
}
