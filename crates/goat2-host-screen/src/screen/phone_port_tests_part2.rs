use super::*;

#[tokio::test]
async fn denied_policy_blocks_readiness_and_mutations_with_zero_driver_actions() {
    let (adapter, driver) = Goat2PhoneAdapter::with_mock_default();
    driver.set_locked(false);
    let adapter = Arc::new(adapter);
    let policy = Arc::new(ConfigurablePolicy::new(
        PhoneReadiness::NotReady {
            code: "device_support_disabled",
            next_step: "Device support is off.",
        },
        PhoneAccessDecision::Denied {
            code: "device_support_disabled",
            next_step: "Device support is off.",
        },
    ));
    let phone_engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        policy.clone(),
    ));
    let supervisor = Supervisor::new(helper()).with_phone_engine(Some(phone_engine.clone()));

    // 1. Device support disabled blocks screen.phone().
    let disabled = run_cell(
        &supervisor,
        "t-pol-1",
        "turn-1",
        "cell-1",
        r#"
            let err = null;
            try { await screen.phone(); }
            catch (e) { err = { code: e.code, nothingSent: e.nothingSent }; }
            return err;
        "#,
        json!({}),
    )
    .await;
    assert_eq!(disabled.frame["status"], "completed", "{}", disabled.frame);
    assert_eq!(
        disabled.frame["value"],
        json!({ "code": "device_support_disabled", "nothingSent": true }),
        "{}",
        disabled.frame
    );

    // 2. Agent access disabled blocks screen.phone().
    policy.set_readiness(PhoneReadiness::NotReady {
        code: "device_agent_access_disabled",
        next_step: "Agent device access is off.",
    });
    let agent_off = run_cell(
        &supervisor,
        "t-pol-2",
        "turn-1",
        "cell-2",
        r#"
            let err = null;
            try { await screen.phone(); }
            catch (e) { err = { code: e.code, nothingSent: e.nothingSent }; }
            return err;
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        agent_off.frame["status"], "completed",
        "{}",
        agent_off.frame
    );
    assert_eq!(
        agent_off.frame["value"],
        json!({ "code": "device_agent_access_disabled", "nothingSent": true }),
        "{}",
        agent_off.frame
    );

    // 3. Ready for read-only observe, but control_disabled denies claimControl and mutations.
    policy.set_readiness(PhoneReadiness::Ready);
    policy.set_mutation(PhoneAccessDecision::Denied {
        code: "control_disabled",
        next_step: "Device is read-only.",
    });
    let read_only = run_cell(
        &supervisor,
        "t-pol-3",
        "turn-1",
        "cell-3",
        r#"
            const phone = await screen.phone();
            const obs = await phone.observe();
            const errs = {};
            for (const [name, fn] of [
                ['claim', () => phone.claimControl()],
                ['tap', () => phone.tap('@e2')],
                ['type', () => phone.type('@e1', 'hello')],
                ['swipe', () => phone.swipe({ x: 10, y: 20 }, { x: 10, y: 80 })],
                ['press', () => phone.press('home')],
                ['openApp', () => phone.openApp('com.apple.Preferences')],
                ['fillSecret', () => phone.fillSecret('iphone.passcode', 'keypad')],
            ]) {
                try { await fn(); }
                catch (e) { errs[name] = { code: e.code, nothingSent: e.nothingSent }; }
            }
            return { observed: Boolean(obs.snapshotId), errs };
        "#,
        json!({}),
    )
    .await;
    assert_eq!(
        read_only.frame["status"], "completed",
        "{}",
        read_only.frame
    );
    assert_eq!(read_only.frame["value"]["observed"], json!(true));
    for key in [
        "claim",
        "tap",
        "type",
        "swipe",
        "press",
        "openApp",
        "fillSecret",
    ] {
        assert_eq!(
            read_only.frame["value"]["errs"][key],
            json!({ "code": "control_disabled", "nothingSent": true }),
            "{key}: {}",
            read_only.frame
        );
    }

    // 4. Paused device denies mutation even after control was previously allowed.
    policy.set_mutation(PhoneAccessDecision::Denied {
        code: "device_paused",
        next_step: "Device is paused.",
    });
    let paused = run_cell(
        &supervisor,
        "t-pol-4",
        "turn-1",
        "cell-4",
        r#"
            const phone = await screen.phone();
            let err = null;
            try { await phone.claimControl(); }
            catch (e) { err = { code: e.code, nothingSent: e.nothingSent }; }
            return err;
        "#,
        json!({}),
    )
    .await;
    assert_eq!(paused.frame["status"], "completed", "{}", paused.frame);
    assert_eq!(
        paused.frame["value"],
        json!({ "code": "device_paused", "nothingSent": true }),
        "{}",
        paused.frame
    );
    assert!(driver.tapped_refs().is_empty());
    assert!(driver.filled_secret_sha256s().is_empty());
    assert!(driver.live_input_events().is_empty());
}

#[tokio::test]
async fn phone_bind_surfaces_honest_phone_unavailable_when_sidecar_not_provisioned() {
    let dir = tempfile::tempdir().unwrap();
    let packaged_host = dir
        .path()
        .join("GOAT.app")
        .join("Contents")
        .join("MacOS")
        .join("goat2-host");
    let adapter = Arc::new(Goat2PhoneAdapter::new(goat2_phone::Goat2PhoneConfig {
        sidecar: goat2_phone::SidecarConfig {
            socket_path: None,
            attach_existing_socket: false,
            data_dir: Some(dir.path().to_path_buf()),
            host_exe: Some(packaged_host),
            auto_install: false,
            request_timeout: std::time::Duration::from_secs(5),
            ..goat2_phone::SidecarConfig::default()
        },
        ..goat2_phone::Goat2PhoneConfig::default()
    }));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let ctx = || PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-unprov"),
        run_id: goat2_contracts::RunId::new("run-unprov"),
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
    };

    let auto_err = engine
        .call(ctx(), PhoneMethod::PhoneBind, json!({}))
        .await
        .expect_err("unprovisioned auto bind must fail honestly");
    assert_eq!(
        auto_err.code(),
        "phone_unavailable",
        "auto bind must surface phone_unavailable rather than generic phone_refused"
    );

    let explicit_err = engine
        .call(
            ctx(),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44" }),
        )
        .await
        .expect_err("unprovisioned explicit bind must fail honestly");
    assert_eq!(
        explicit_err.code(),
        "phone_unavailable",
        "explicit bind must surface phone_unavailable rather than misleading device_not_found"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn phone_bind_transport_error_surfaces_phone_unavailable_not_sent() {
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("broken-sidecar.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    // Accept connections and immediately drop them to trigger AdapterError::Transport.
    let server = tokio::spawn(async move {
        for _ in 0..4 {
            if let Ok((stream, _)) = listener.accept().await {
                drop(stream);
            }
        }
    });

    let adapter = Arc::new(Goat2PhoneAdapter::new(goat2_phone::Goat2PhoneConfig {
        sidecar: goat2_phone::SidecarConfig {
            socket_path: Some(sock_path),
            attach_existing_socket: true,
            data_dir: Some(dir.path().to_path_buf()),
            host_exe: None,
            auto_install: false,
            request_timeout: std::time::Duration::from_secs(5),
            ..goat2_phone::SidecarConfig::default()
        },
        ..goat2_phone::Goat2PhoneConfig::default()
    }));
    let engine = Goat2PhoneEngine::with_access_policy(adapter, Arc::new(AllowAllPhonePolicy));
    let ctx = || PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-bind-transport"),
        run_id: goat2_contracts::RunId::new("run-bind-transport"),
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
    };

    let auto_err = engine
        .call(ctx(), PhoneMethod::PhoneBind, json!({}))
        .await
        .expect_err("broken sidecar transport on auto bind must fail");
    assert_eq!(
        auto_err.code(),
        "phone_unavailable",
        "auto bind transport failure must report phone_unavailable, not unknown_outcome"
    );
    assert_eq!(
        auto_err.effect(),
        Effect::NotSent,
        "pre-dispatch auto bind transport failure must be NotSent, not Unknown"
    );

    let explicit_err = engine
        .call(
            ctx(),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "emulator-5554" }),
        )
        .await
        .expect_err("broken sidecar transport on explicit bind must fail");
    assert_eq!(
        explicit_err.code(),
        "phone_unavailable",
        "explicit bind transport failure must report phone_unavailable, not unknown_outcome"
    );
    assert_eq!(
        explicit_err.effect(),
        Effect::NotSent,
        "pre-dispatch explicit bind transport failure must be NotSent, not Unknown"
    );

    server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn phone_bind_prefers_booted_simulator_and_matches_explicit_udid_case_insensitively() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let dir = tempfile::tempdir().unwrap();
    let sock_path = dir.path().join("bind-sim.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = tokio::spawn(async move {
        let devices = json!({
            "devices": [
                {
                    "deviceId": "30C23765-8343-4876-AD49-DF62F02084A4",
                    "hostId": "local",
                    "platform": "ios_simulator",
                    "name": "iPad Air 13-inch (M4)",
                    "osVersion": "iOS 27.0",
                    "transport": "simctl",
                    "locked": null,
                    "orientation": "landscape_left",
                    "scaleFactor": 2.0
                },
                {
                    "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44",
                    "hostId": "local",
                    "platform": "ios_simulator",
                    "name": "iPhone 17e",
                    "osVersion": "iOS 27.0",
                    "transport": "simctl",
                    "locked": false,
                    "orientation": "portrait",
                    "scaleFactor": 3.0
                }
            ]
        });
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(&line).unwrap();
            let method = req["method"].as_str().unwrap_or_default();
            let resp = match method {
                "list_devices" | "refresh_devices" => {
                    json!({ "id": req["id"], "ok": true, "result": devices })
                }
                "control" => json!({
                    "id": req["id"],
                    "ok": true,
                    "result": {
                        "deviceId": "7F48C86F-2ED9-4006-9172-0D77F2046F44",
                        "controlEpoch": 1,
                        "holder": null,
                        "paused": false
                    }
                }),
                _ => json!({
                    "id": req["id"],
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
    let engine =
        Goat2PhoneEngine::with_access_policy(Arc::clone(&adapter), Arc::new(AllowAllPhonePolicy));
    let ctx = || PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-sim-bind"),
        run_id: goat2_contracts::RunId::new("run-sim-bind"),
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
    };

    let auto_reply = engine
        .call(ctx(), PhoneMethod::PhoneBind, json!({}))
        .await
        .expect("auto bind should select booted iPhone 17e");
    assert_eq!(
        auto_reply.value["deviceId"],
        json!("7F48C86F-2ED9-4006-9172-0D77F2046F44")
    );

    let explicit_reply = engine
        .call(
            ctx(),
            PhoneMethod::PhoneBind,
            json!({ "deviceId": "7f48c86f-2ed9-4006-9172-0d77f2046f44" }),
        )
        .await
        .expect("case-insensitive explicit UDID bind should resolve canonical deviceId");
    assert_eq!(
        explicit_reply.value["deviceId"],
        json!("7F48C86F-2ED9-4006-9172-0D77F2046F44")
    );
    server.abort();
}

/// Regression for R1 P1: host `DeviceService` state broadcasts (paused / read-only physical
/// devices) must never trigger unsolicited `agent-iphone` HTTPS auto-install or child spawn
/// when no sidecar is attached or running.
#[tokio::test]
async fn sync_device_paused_and_control_disabled_never_provision_or_spawn_idle_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let engine = Goat2PhoneEngine::for_host(dir.path());
    assert!(
        !engine.adapter().has_active_sidecar().await,
        "fresh host engine must start with no active sidecar"
    );

    let result = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        engine.sync_device_paused("phys-readonly-01").await;
        engine
            .sync_device_control_disabled("phys-readonly-01")
            .await;
    })
    .await;
    assert!(
        result.is_ok(),
        "sync calls must return immediately without triggering HTTPS auto-install"
    );
    assert!(
        !engine.adapter().has_active_sidecar().await,
        "sync calls must not spawn a sidecar child"
    );
    assert!(
        !dir.path().join("tools").exists(),
        "sync calls must not create or download into <data_dir>/tools"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn phone_observe_with_screenshot_and_include_media_attaches_png_and_enforces_fail_closed_guards()
 {
    use base64::Engine as _;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixListener;

    let tmp = tempfile::tempdir().unwrap();
    let sock_path = tmp.path().join("observe-img.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    // Minimal valid 1x1 PNG header+payload.
    let fake_png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
    ];
    let fake_png_b64 = base64::engine::general_purpose::STANDARD.encode(&fake_png);
    let mode = Arc::new(std::sync::atomic::AtomicU8::new(0));
    let mode_srv = Arc::clone(&mode);
    let saw_include_image = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let saw_include_image_srv = Arc::clone(&saw_include_image);
    let png_b64_srv = fake_png_b64.clone();

    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read_half, mut write_half) = stream.into_split();
            let mut reader = BufReader::new(read_half);
            let mut line = String::new();
            if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                continue;
            }
            let req: Value = serde_json::from_str(line.trim()).unwrap();
            let method = req["method"].as_str().unwrap_or("");
            let resp = match method {
                "observe" => {
                    let wants_img = req["params"]["includeImage"].as_bool().unwrap_or(false);
                    if wants_img {
                        saw_include_image_srv.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
                    }
                    let current_mode = mode_srv.load(std::sync::atomic::Ordering::Acquire);
                    let (locked, elements) = match current_mode {
                        1 => (true, json!([])),
                        2 => (
                            false,
                            json!([
                                {
                                    "elementRef": { "snapshotId": "snap-1", "refId": "@e1" },
                                    "role": "button",
                                    "label": "Continue",
                                    "value": null,
                                    "bounds": { "x": 10.0, "y": 10.0, "width": 100.0, "height": 40.0 },
                                    "enabled": true,
                                    "isSecure": false
                                },
                                {
                                    "elementRef": { "snapshotId": "snap-1", "refId": "@e2" },
                                    "role": "text_field",
                                    "label": "Password",
                                    "value": "secret-pass",
                                    "bounds": { "x": 10.0, "y": 60.0, "width": 200.0, "height": 40.0 },
                                    "enabled": true,
                                    "isSecure": true
                                }
                            ]),
                        ),
                        _ => (false, json!([])),
                    };
                    let snap_id = match current_mode {
                        3 => "snap-missing-flags",
                        4 => "snap-post-taint-clean",
                        _ => "snap-1",
                    };
                    let mut detail = json!({
                        "method": "phone.observe",
                        "deviceId": "ios-img-1",
                        "snapshotId": snap_id,
                        "platform": "physical_ios",
                        "orientation": "portrait",
                        "foregroundBundle": "com.apple.Preferences",
                        "locked": locked,
                        "secureScreenDetected": false,
                        "privacyCurtainActive": false,
                        "elements": elements,
                        "imageIncluded": wants_img,
                    });
                    if current_mode == 3
                        && let Some(obj) = detail.as_object_mut()
                    {
                        obj.insert("locked".into(), Value::Null);
                        obj.remove("secureScreenDetected");
                    }
                    if wants_img {
                        detail["screenshotBase64"] = json!(png_b64_srv);
                    }
                    json!({
                        "id": req["id"],
                        "ok": true,
                        "result": {
                            "verdict": "confirmed",
                            "effect": "done",
                            "snapshotId": snap_id,
                            "errorCode": null,
                            "nothingSent": false,
                            "detail": detail,
                        }
                    })
                }
                "act" => json!({
                    "id": req["id"],
                    "ok": true,
                    "result": {
                        "verdict": "unverifiable",
                        "effect": "unknown",
                        "snapshotId": "snap-1",
                        "errorCode": "transport_dropped",
                        "nothingSent": false,
                        "detail": { "method": "phone.tap", "deviceId": "ios-img-1" },
                    }
                }),
                _ => json!({
                    "id": req["id"],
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
    let engine = Arc::new(Goat2PhoneEngine::with_access_policy(
        Arc::clone(&adapter),
        Arc::new(AllowAllPhonePolicy),
    ));
    let make_ctx = |image_bytes: u32| PhoneCallCtx {
        thread: goat2_contracts::ThreadId::new("t-obs-img"),
        run_id: goat2_contracts::RunId::new("run-obs-img"),
        turn_id: "turn-1".into(),
        cell_id: "cell-1".into(),
        call_id: 1,
        binding: Some(PhoneBinding {
            device_id: "ios-img-1".into(),
            control_epoch: None,
            host: None,
        }),
        target_ref: None,
        limits: AppLimits {
            image_bytes,
            ..AppLimits::default()
        },
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(30),
        secret_requests: None,
        cursor_batch_hook: None,
        upload_roots: Default::default(),
    };

    // 1. screenshot: true attaches PNG AppImage, sets imageIncluded: true + imageRef, strips base64.
    let reply_shot = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true }),
        )
        .await
        .expect("observe({ screenshot: true }) succeeds");
    assert_eq!(reply_shot.value["imageIncluded"], json!(true));
    assert_eq!(reply_shot.value["mimeType"], json!("image/png"));
    assert!(reply_shot.value.get("screenshotBase64").is_none());
    let img = reply_shot.image.expect("PNG AppImage attached");
    assert_eq!(img.mime_type, "image/png");
    assert_eq!(img.bytes, fake_png);
    assert_eq!(reply_shot.value["imageRef"], json!(img.image_ref));

    // 2. includeMedia: true also attaches PNG AppImage.
    let reply_media = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "includeMedia": true }),
        )
        .await
        .expect("observe({ includeMedia: true }) succeeds");
    assert_eq!(reply_media.value["imageIncluded"], json!(true));
    assert!(reply_media.image.is_some());
    assert_eq!(
        saw_include_image.load(std::sync::atomic::Ordering::Acquire),
        2
    );

    // 2b. skipUnchanged: the same screen answers with the picture the caller has. A picture the
    // caller does not have is never named, and a batch step always sends its picture.
    let skip = json!({ "screenshot": true, "skipUnchanged": true });
    let has = reply_media.value["imageRef"].clone();
    let same = engine
        .call(make_ctx(1_048_576), PhoneMethod::PhoneObserve, skip.clone())
        .await
        .expect("observe with skipUnchanged");
    assert!(same.image.is_none());
    assert_eq!(same.value["unchanged"], json!(true), "{}", same.value);
    assert_eq!(same.value["unchangedFromImageRef"], has);
    assert_eq!(same.value["imageWidth"], json!(1));
    let mut elsewhere = skip.clone();
    elsewhere["unchangedFromImageRef"] = json!("img-never-sent");
    let sent = engine
        .call(make_ctx(1_048_576), PhoneMethod::PhoneObserve, elsewhere)
        .await
        .expect("observe naming another picture");
    assert!(sent.image.is_some() && sent.value.get("unchanged").is_none());
    let batched = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneBatch,
            json!({ "steps": [{ "method": "observe", "args": skip }] }),
        )
        .await
        .expect("batched observe");
    assert!(batched.image.is_some(), "{}", batched.value);
    let wrong = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true, "skipUnchanged": 1 }),
        )
        .await
        .expect_err("skipUnchanged is a boolean");
    assert_eq!(wrong.code(), "invalid_argument");

    // 2c. The end of the run reaches the engine the way the host sends it, and forgets the picture.
    let routed = crate::screen::phone_port::RoutingPhoneEngine::new(Some(engine.clone()));
    let supervisor = Supervisor::new(std::path::PathBuf::from("unused"))
        .with_phone_engine(Some(Arc::new(routed)));
    supervisor.finish_cursor_run("another-run");
    assert_eq!(engine.screenshot_cache().last_shot_count(), 1);
    supervisor.finish_cursor_run("run-obs-img");
    assert_eq!(engine.screenshot_cache().last_shot_count(), 0);

    // 3. Fail-closed on locked device: withholds PNG even when screenshot: true.
    mode.store(1, std::sync::atomic::Ordering::Release);
    let reply_locked = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true }),
        )
        .await
        .expect("observe on locked device succeeds without pixels");
    assert_eq!(reply_locked.value["imageIncluded"], json!(false));
    assert!(reply_locked.value.get("imageRef").is_none());
    assert!(reply_locked.image.is_none());

    // 3b. The refusal forgot what was sent before it: the first look after it is a picture.
    mode.store(0, std::sync::atomic::Ordering::Release);
    let after_lock = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true, "skipUnchanged": true }),
        )
        .await
        .expect("observe after the lock");
    assert!(after_lock.image.is_some(), "{}", after_lock.value);

    // 4. Fail-closed on secure element even when maxElements truncates the list before it.
    mode.store(2, std::sync::atomic::Ordering::Release);
    let reply_secure = engine
        .call(
            make_ctx(1_048_576),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true, "maxElements": 1 }),
        )
        .await
        .expect("observe with secure element succeeds without pixels");
    assert_eq!(reply_secure.value["imageIncluded"], json!(false));
    assert!(reply_secure.image.is_none());

    // 5. Enforces ctx.limits.image_bytes.
    mode.store(0, std::sync::atomic::Ordering::Release);
    let err = engine
        .call(
            make_ctx(8),
            PhoneMethod::PhoneObserve,
            json!({ "screenshot": true }),
        )
        .await
        .expect_err("oversized screenshot must fail with image_too_large");
    assert_eq!(err.code(), "image_too_large");

    // 6. Fail-closed SIM-03: an observe receipt with missing/null `locked` or
    // `secureScreenDetected` must NOT clear session taint; only explicit `false` flags do.
    let mut tap_ctx = make_ctx(1_048_576);
    tap_ctx.binding = Some(PhoneBinding {
        device_id: "ios-img-1".into(),
        control_epoch: Some(1),
        host: None,
    });
    let tap_err = engine
        .call(tap_ctx, PhoneMethod::PhoneTap, json!({ "ref": "@e1" }))
        .await
        .expect_err("unknown tap effect must fail with tainting error");
    assert_eq!(tap_err.effect, Effect::Unknown);
    assert!(
        adapter.is_tainted("ios-img-1").await.unwrap(),
        "unknown tap effect over sidecar must taint adapter session"
    );
    mode.store(3, std::sync::atomic::Ordering::Release);
    let _ = engine
        .call(make_ctx(1_048_576), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("observe with missing/null security flags completes");
    assert!(
        adapter.is_tainted("ios-img-1").await.unwrap(),
        "missing/null locked or secureScreenDetected MUST NOT clear taint (fail-closed)"
    );
    mode.store(4, std::sync::atomic::Ordering::Release);
    let _ = engine
        .call(make_ctx(1_048_576), PhoneMethod::PhoneObserve, json!({}))
        .await
        .expect("clean observe with explicit false flags completes");
    assert!(
        !adapter.is_tainted("ios-img-1").await.unwrap(),
        "fresh observe with explicit false lock/secure/curtain flags clears sidecar taint"
    );

    server.abort();
}
