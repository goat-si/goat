#[test]
fn non_macos_readiness_fails_closed_on_invalid_executable_or_blocking_preflight() {
    use super::super::permissions::PlatformPreflightDiagnostics;
    let dir = tempfile::tempdir().unwrap();
    let clean = PlatformPreflightDiagnostics::default();

    for p in [
        None,
        Some(dir.path().join("missing-driver")),
        Some(dir.path().to_path_buf()),
    ] {
        assert!(matches!(
            evaluate_non_macos_readiness(p.as_deref(), &clean, DriverMissingCause::Unknown),
            AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                ..
            }
        ));
    }

    let non_exec = dir.path().join("not-executable");
    std::fs::write(&non_exec, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(matches!(
            evaluate_non_macos_readiness(Some(&non_exec), &clean, DriverMissingCause::Unknown),
            AppReadiness::NotReady {
                code: "computer_use_driver_missing",
                ..
            }
        ));
    }

    let exec = dir.path().join("driver-bin");
    std::fs::write(&exec, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exec, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut no_display = PlatformPreflightDiagnostics::default();
    no_display
        .blocking_issues
        .push("No graphical Linux display session detected".into());
    assert!(matches!(
        evaluate_non_macos_readiness(Some(&exec), &no_display, DriverMissingCause::Unknown),
        AppReadiness::NotReady {
            code: "computer_use_unavailable",
            ..
        }
    ));

    let mut missing_uia = PlatformPreflightDiagnostics::default();
    missing_uia
        .blocking_issues
        .push("Missing sibling Windows UI Automation helper cua-driver-uia.exe.".into());
    assert!(matches!(
        evaluate_non_macos_readiness(Some(&exec), &missing_uia, DriverMissingCause::Unknown),
        AppReadiness::NotReady {
            code: "computer_use_driver_missing",
            ..
        }
    ));

    assert_eq!(
        evaluate_non_macos_readiness(Some(&exec), &clean, DriverMissingCause::Unknown),
        AppReadiness::Ready
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn macos_readiness_reprobes_after_ready_for_expires_even_with_running_driver() {
    let dir = tempfile::Builder::new()
        .prefix("cua-macos-reprobe-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "check_permissions":
            reply_ok(req_id, {"accessibility": False, "screen_recording": False, "source": {"attribution": "host", "embedded": True, "pid": os.getpid(), "responsible_pid": os.getpid()}}); handled = True
"#;
    let launch = make_driver_launch(dir.path(), &log, extra);
    let engine = CuaAppEngine::new(
        Some(launch.clone()),
        Some(launch),
        Arc::new(Desk::default()),
    );

    wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("start driver");
    assert!(
        engine
            .inner
            .lock()
            .await
            .driver
            .as_ref()
            .is_some_and(|d| !d.is_connection_lost())
    );

    let expired = std::time::Instant::now()
        .checked_sub(READY_FOR + Duration::from_secs(1))
        .unwrap();
    *engine.ready.lock().unwrap() = Some((expired, AppReadiness::Ready));
    assert!(matches!(
        engine.readiness(&ThreadId::new("thread-a")).await,
        AppReadiness::NotReady { .. }
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn embedded_daemon_emergency_stop_fails_closed_without_callbacks_and_handles_non_input_person_stop()
 {
    let dir = tempfile::Builder::new()
        .prefix("cua-emb-p14-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("daemon-calls.jsonl");
    let extra = r#"
        if name == "list_apps":
            if os.environ.get("STOP_ON_LIST_APPS") == "1" or os.path.exists(LOG_PATH + ".stop_list"):
                reply_ok(req_id, {"apps": [], "personStop": "person_esc"}); handled = True
        elif name == "get_window_state":
            reply_ok(req_id, {"elements": [], "window": {"window_id": 7, "pid": 42, "title": "Doc"}, "personStop": "person_esc"}); handled = True
"#;
    let launch = make_driver_launch(dir.path(), &log, extra);
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), desk.clone())
        .with_transport_override(DriverTransport::EmbeddedDaemon);

    // 1. Idle + no callbacks -> false.
    assert!(engine.embedded_callbacks.lock().unwrap().is_none());
    assert!(
        !engine.trigger_embedded_daemon_emergency_stop("person_esc")
            && !engine.is_emergency_stopped()
    );

    // 2. Pending approval + no callbacks -> still fails closed via stop_handle().
    assert_eq!(
        engine
            .call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7})
            )
            .await
            .unwrap_err()
            .code(),
        "app_needs_approval"
    );
    *engine.embedded_callbacks.lock().unwrap() = None;
    assert!(
        engine.trigger_embedded_daemon_emergency_stop("person_esc")
            && engine.is_emergency_stopped()
    );
    assert!(engine.resume_from_emergency_stop());

    // 3. Non-send_input RPCs returning personStop with isError=false trigger emergency stop.
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    bind_textedit(&engine, &log).await;

    let obs_err = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect_err("observe personStop");
    assert!(matches!(
        obs_err.code(),
        "stopped_by_person" | "computer_use_emergency_stopped"
    ));
    assert!(engine.is_emergency_stopped() && engine.resume_from_emergency_stop());

    std::fs::write(format!("{}.stop_list", log.display()), b"1").unwrap();
    let list_err = engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect_err("list_apps personStop");
    assert!(matches!(
        list_err.code(),
        "stopped_by_person" | "computer_use_emergency_stopped"
    ));
    assert!(engine.is_emergency_stopped());

    let env = json!({"status": "settled", "result": {"isError": false, "structuredContent": {"apps": [], "personStop": "person_esc"}}});
    assert_eq!(
        driver_error(&env, Some("list_apps"), None).unwrap().code,
        "stopped_by_person"
    );
}

#[cfg(unix)]
fn solid_rgba_png_b64(w: u32, h: u32, color: [u8; 4]) -> (Vec<u8>, String) {
    use base64::Engine as _;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&color);
    }
    let bytes = super::super::private_mode::encode_png_rgba(w, h, &rgba).expect("encode test png");
    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    (bytes, b64)
}

#[cfg(unix)]
#[tokio::test]
async fn observe_screenshot_blacks_out_secure_field_pixels_at_retina_2x_and_jpeg_downscale() {
    use base64::Engine as _;
    use std::sync::atomic::Ordering::SeqCst;

    let (png_bytes, png_b64) = solid_rgba_png_b64(200, 160, [230, 210, 190, 255]);
    let mut rgb = vec![0u8; 150 * 120 * 3];
    for px in rgb.chunks_exact_mut(3) {
        px.copy_from_slice(&[220, 40, 40]);
    }
    let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(
        super::super::private_mode::encode_jpeg_rgb(150, 120, &rgb).expect("encode test jpeg"),
    );
    let mut corrupt_png = png_bytes[..33].to_vec();
    corrupt_png.extend_from_slice(b"\x00\x00\x00\x04IDATbad!\x00\x00\x00\x00");
    let corrupt_b64 = base64::engine::general_purpose::STANDARD.encode(&corrupt_png);

    let rig = DriverRig::bound_with(|dir| {
        let mode_file = dir.join("mode");
        std::fs::write(&mode_file, "png2x").unwrap();
        format!(
            r#"
        if name == "get_window_state":
            mode = open({mode_path:?}).read().strip()
            b = {{"x":100,"y":50,"width":100,"height":80}}
            if args.get("include_screenshot"):
                if mode == "png2x":
                    reply_win(req_id, title="Vault Form", bounds=b, snap="snap-r1", shot=True, img_b64={png_b64:?}, sw=200, sh=160, extra_sc={{"screenshot_scale":2.0}})
                elif mode == "jpeg15x":
                    reply_win(req_id, title="Vault Form", bounds=b, snap="snap-r1", shot=True, img_b64={jpeg_b64:?}, mime="image/jpeg", sw=150, sh=120, extra_sc={{"screenshot_scale":2.0}})
                elif mode == "corrupt":
                    reply_win(req_id, title="Vault Form", bounds=b, snap="snap-r1", shot=True, img_b64={corrupt_b64:?}, sw=200, sh=160, extra_sc={{"screenshot_scale":2.0}})
            else:
                reply_win(req_id, title="Vault Form", bounds=b, snap="snap-r1",
                    md='- [0] AXWindow "Vault Form"\n  - [1] AXSecureTextField "Secret"\n  - [2] AXTextField "Note"',
                    elems=[
                        {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Vault Form","frame":{{"x":100,"y":50,"w":100,"h":80}}}},
                        {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXSecureTextField","is_password":True,"focused":(mode=="focused_password"),"label":"Secret","value":"hunter2","frame":{{"x":120,"y":70,"w":20,"h":10}}}},
                        {{"element_index":2,"element_token":"t2","parent_index":0,"role":"AXTextField","label":"Note","value":"hello","frame":{{"x":105,"y":55,"w":40,"h":10}}}}
                    ])
            handled = True
"#,
            mode_path = mode_file.display().to_string(),
        )
    })
    .await;
    let mode_file = rig.dir.path().join("mode");
    let assert_png_redacted = |bytes: &[u8]| {
        let (pw, ph, pixels) =
            super::super::private_mode::decode_png_rgba(bytes).expect("decode png");
        assert_eq!((pw, ph), (200, 160));
        for y in 36..64 {
            for x in 36..84 {
                let idx = ((y * pw + x) * 4) as usize;
                assert_eq!(&pixels[idx..idx + 4], &[0, 0, 0, 255], "({x},{y})");
            }
        }
        assert_eq!(
            &pixels[(10 * 200 + 10) * 4..(10 * 200 + 10) * 4 + 4],
            &[230, 210, 190, 255]
        );
        assert_eq!(
            &pixels[(50 * 200 + 35) * 4..(50 * 200 + 35) * 4 + 4],
            &[230, 210, 190, 255]
        );
    };

    // 1. Observe learns unfocused AXSecureTextField at window-local (20,20,20,10).
    let obs = rig
        .engine
        .call(ctx_at(2), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    assert!(obs.image.is_none());

    // 2. 2x Retina PNG screenshot redacts [36..84) x [36..64).
    let png_reply = rig
        .engine
        .call(ctx_at(3), AppMethod::Screenshot, json!({}))
        .await
        .expect("2x png");
    let shot_call = read_jsonl(&rig.log)
        .into_iter()
        .find(|c| c["tool"] == "get_window_state" && c["args"]["include_screenshot"] == true)
        .unwrap();
    assert_eq!(
        shot_call["args"]
            .get("screenshot_format")
            .and_then(Value::as_str),
        if cfg!(target_os = "linux") {
            None
        } else {
            Some("jpeg")
        }
    );
    assert_eq!(
        png_reply.value["redactRects"].as_array().map(Vec::len),
        Some(1)
    );
    let png_img = png_reply.image.expect("png");
    assert_eq!(png_img.mime_type, "image/png");
    assert_png_redacted(&png_img.bytes);

    // 3. 1.5x downscaled JPEG redacts [30..60) x [30..45).
    std::fs::write(&mode_file, "jpeg15x").unwrap();
    let jpeg_img = rig
        .engine
        .call(ctx_at(4), AppMethod::Screenshot, json!({}))
        .await
        .expect("1.5x jpeg")
        .image
        .unwrap();
    assert_eq!(jpeg_img.mime_type, "image/jpeg");
    let (jw, jh, jpixels) =
        super::super::private_mode::decode_jpeg_rgb(&jpeg_img.bytes).expect("decode jpeg");
    assert_eq!((jw, jh), (150, 120));
    for y in 30..45 {
        for x in 30..60 {
            let idx = ((y * jw + x) * 3) as usize;
            assert_eq!(
                (jpixels[idx], jpixels[idx + 1], jpixels[idx + 2]),
                (0, 0, 0)
            );
        }
    }
    assert!(jpixels[(8 * 150 + 8) * 3] >= 180);

    // 4. cached_zoom over secure window fails closed; 5. corrupt image fails closed.
    let zoom_err = rig
        .engine
        .call(
            ctx_at(9),
            AppMethod::Screenshot,
            json!({"cached_zoom": true, "x1": 10, "y1": 10, "x2": 50, "y2": 50}),
        )
        .await
        .expect_err("zoom");
    assert_eq!(
        (zoom_err.code(), zoom_err.detail().map(|d| d.as_str())),
        ("secure_input_active", Some("redaction_failed"))
    );

    std::fs::write(&mode_file, "corrupt").unwrap();
    let err = rig
        .engine
        .call(ctx_at(5), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("corrupt");
    assert_eq!(
        (err.code(), err.detail().map(|d| d.as_str())),
        ("secure_input_active", Some("redaction_failed"))
    );
    assert!(err.message().contains("redaction_failed"));

    // 5b. Helper secure_input signal blocks screenshot cross-platform.
    std::fs::write(&mode_file, "png2x").unwrap();
    rig.engine.set_helper_secure_input_active(true);
    assert_eq!(
        rig.engine
            .call(ctx_at(6), AppMethod::Screenshot, json!({}))
            .await
            .unwrap_err()
            .code(),
        "secure_input_active"
    );
    rig.engine.set_helper_secure_input_active(false);

    // 6. D054 Tier B: focused password owned by bound PID partially masks; foreign/unknown PID fails closed.
    std::fs::write(&mode_file, "focused_password").unwrap();
    rig.engine
        .call(ctx_at(7), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe focused");
    std::fs::write(&mode_file, "png2x").unwrap();
    rig.engine.secure_input_override.store(true, SeqCst);
    rig.engine.secure_input_pid_override.store(42, SeqCst);
    let partial_img = rig
        .engine
        .call(ctx_at(8), AppMethod::Screenshot, json!({}))
        .await
        .expect("D054 partial")
        .image
        .unwrap();
    assert_png_redacted(&partial_img.bytes);

    for (cid, pid) in [(10, 999), (11, 0)] {
        rig.engine.secure_input_pid_override.store(pid, SeqCst);
        assert_eq!(
            rig.engine
                .call(ctx_at(cid), AppMethod::Screenshot, json!({}))
                .await
                .unwrap_err()
                .code(),
            "secure_input_active"
        );
    }
    rig.engine.secure_input_override.store(false, SeqCst);
}

#[test]
fn capture_reply_elements_with_nonzero_screen_origin_convert_to_window_local_and_fail_closed() {
    let shot_basis = super::super::desktop::frames::Rect {
        x: 500.0,
        y: 300.0,
        w: 400.0,
        h: 300.0,
    };
    let mut reply_map = json!({
        "window_bounds": {"x": 500, "y": 300, "width": 400, "height": 300},
        "elements": [{"role": "AXSecureTextField", "value": "topsecret", "frame": {"x": 550, "y": 350, "w": 80, "h": 20}}]
    }).as_object().unwrap().clone();
    let (rects, focused, basis_unknown) =
        extract_capture_reply_secure_state(&mut reply_map, Some(shot_basis));
    assert!(!focused && !basis_unknown && reply_map["elements"][0]["value"] == "[redacted]");
    assert_eq!(
        rects,
        vec![RedactRect {
            x: 50.0,
            y: 50.0,
            width: 80.0,
            height: 20.0
        }]
    );

    let mut rgba = vec![0u8; 800 * 600 * 4];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[200, 220, 240, 255]);
    }
    let raw_png = super::super::private_mode::encode_png_rgba(800, 600, &rgba).expect("encode png");
    let redacted = redact_image_bytes(
        &raw_png,
        "image/png",
        &rects,
        RedactCoordSpace::WindowPoints {
            window_width: 400.0,
            window_height: 300.0,
        },
        Some((800, 600)),
        DEFAULT_REDACT_MARGIN_PX,
    )
    .expect("redaction");
    let (pw, ph, pixels) =
        super::super::private_mode::decode_png_rgba(&redacted).expect("decode png");
    assert_eq!((pw, ph), (800, 600));
    for (x, y) in [(96u32, 96u32), (180, 120), (263, 143)] {
        let idx = ((y * pw + x) * 4) as usize;
        assert_eq!(&pixels[idx..idx + 4], &[0, 0, 0, 255]);
    }
    for (x, y) in [(95u32, 120u32), (264, 120), (10, 10), (700, 500)] {
        let idx = ((y * pw + x) * 4) as usize;
        assert_eq!(&pixels[idx..idx + 4], &[200, 220, 240, 255]);
    }

    let mut no_origin_map = json!({"elements": [{"role": "AXSecureTextField", "frame": {"x": 550, "y": 350, "w": 80, "h": 20}}]}).as_object().unwrap().clone();
    let (r1, _, u1) = extract_capture_reply_secure_state(&mut no_origin_map, None);
    assert!(r1.is_empty() && u1);

    let mut resized_map = json!({"window_bounds": {"x": 500, "y": 300, "width": 500, "height": 300}, "elements": [{"role": "AXSecureTextField", "frame": {"x": 550, "y": 350, "w": 80, "h": 20}}]}).as_object().unwrap().clone();
    let (r2, _, u2) = extract_capture_reply_secure_state(&mut resized_map, Some(shot_basis));
    assert!(r2.is_empty() && u2);
}

#[cfg(unix)]
#[tokio::test]
async fn observe_screenshot_with_inline_elements_at_nonzero_screen_origin_blacks_out_exact_pixels()
{
    let (_, png_b64) = solid_rgba_png_b64(200, 160, [210, 230, 250, 255]);
    let extra = format!(
        r#"
        if name == "get_window_state":
            reply_win(req_id, title="Vault Inline", bounds={{"x":500,"y":300,"width":100,"height":80}}, snap="snap-inline-1",
                md='- [0] AXWindow "Vault Inline"\n  - [1] AXSecureTextField "Secret"',
                elems=[
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Vault Inline","frame":{{"x":500,"y":300,"w":100,"h":80}}}},
                    {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXSecureTextField","label":"Secret","value":"pw","frame":{{"x":520,"y":320,"w":20,"h":10}}}}
                ], shot=True, img_b64={png_b64:?}, sw=200, sh=160, extra_sc={{"screenshot_scale":2.0}})
            handled = True
"#
    );
    let rig = DriverRig::bound(&extra).await;
    let img = rig
        .engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("inline redact")
        .image
        .unwrap();
    let (pw, ph, pixels) =
        super::super::private_mode::decode_png_rgba(&img.bytes).expect("decode png");
    assert_eq!((pw, ph), (200, 160));
    for y in 36..64 {
        for x in 36..84 {
            let idx = ((y * pw + x) * 4) as usize;
            assert_eq!(&pixels[idx..idx + 4], &[0, 0, 0, 255]);
        }
    }
    assert_eq!(
        &pixels[(10 * 200 + 10) * 4..(10 * 200 + 10) * 4 + 4],
        &[210, 230, 250, 255]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn screen_recording_guide_gate_shows_once_per_session_in_engine_and_surfaces_bundle_error() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("Fake.app");
    let exe = app.join("Contents/MacOS/helper");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(app.join("Contents/Info.plist"), r#"<plist><dict><key>CFBundleDisplayName</key><string>GOAT 2 Computer Use (Nightly)</string></dict></plist>"#).unwrap();
    super::super::test_script::write_fake_executable(
        &exe,
        r#"#!/bin/sh
echo '{"type":"hello","protocol":1,"pid":4242,"bundleId":"si.goat.goat2.dev.computer-use","features":["watch","sessions","overlayAck"]}'
read line
echo '{"id":"grants","result":{"accessibility":true,"screenRecording":false}}'
read line
"#,
    );
    let helper = super::super::driver::HelperApp {
        app: app.clone(),
        executable: exe,
        bundle_id: TEST_HELPER_BUNDLE_ID.into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let engine = helper_engine(Arc::new(Desk::default()), helper, dir.path());
    let guide = Arc::new(Guide::default());
    engine.set_guide(guide.clone());

    for run in ["run-1", "run-2"] {
        let mut c = ctx(None, None);
        c.run_id = RunId::new(run);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        assert_eq!(
            engine.wait_for_grants(&c).await.unwrap_err().code(),
            "computer_use_permission_pending"
        );
    }
    assert_eq!(*guide.shown.lock().unwrap(), vec!["screen_recording"]);

    let first_details = engine
        .screen_recording_not_ready_error(
            "fresh-session",
            "GOAT 2 Computer Use (Nightly)",
            Some(&app),
        )
        .details
        .unwrap();
    assert_eq!(
        (
            &first_details["showPermissionGuide"],
            &first_details["displayName"],
            &first_details["bundlePath"]
        ),
        (
            &json!(true),
            &json!("GOAT 2 Computer Use (Nightly)"),
            &json!(app.display().to_string())
        )
    );
    let second_details = engine
        .screen_recording_not_ready_error(
            "fresh-session",
            "GOAT 2 Computer Use (Nightly)",
            Some(&app),
        )
        .details
        .unwrap();
    assert_eq!(second_details["showPermissionGuide"], json!(false));
}

#[test]
fn refused_app_reply_preserves_structured_human_yield_metadata() {
    let envelope = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "effect": "refused", "code": "foreground_window_input_active", "human_yield": true,
                "frontmost": "com.apple.Safari", "window_scope": "same_window", "idle_ms": 180, "retry_after_ms": 1500
            }
        }
    });
    let error = driver_error(&envelope, Some("click"), None).expect("human_yield error");
    let reply = refused_app_reply(&envelope, &error);
    let r = &reply.value["refusal"];
    assert_eq!(
        (
            &reply.value["category"],
            &r["code"],
            &r["driverCode"],
            &r["humanYield"],
            &r["frontmost"],
            &r["windowScope"],
            &r["idleMs"],
            &r["retryAfterMs"]
        ),
        (
            &json!("refused"),
            &json!("human_yield"),
            &json!("foreground_window_input_active"),
            &json!(true),
            &json!("com.apple.Safari"),
            &json!("same_window"),
            &json!(180),
            &json!(1500)
        )
    );
}

#[test]
fn linux_preflight_blocks_answer_with_their_typed_code() {
    let mut headless = super::super::permissions::PlatformPreflightDiagnostics::default();
    headless
        .blocking_issues
        .push("No graphical Linux display session detected.".to_owned());
    headless.blocking_code = Some("no_display");
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("cua-driver");
    std::fs::write(&exe, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(
        evaluate_non_macos_readiness(Some(&exe), &headless, DriverMissingCause::Unknown),
        AppReadiness::NotReady {
            code: "no_display",
            next_step: super::super::permissions::linux_preflight_next_step("no_display")
        }
    );
    assert_eq!(platform_preflight_not_ready(None), None);
    assert!(matches!(
        platform_preflight_not_ready(Some("dbus_session_unavailable")),
        Some(AppReadiness::NotReady {
            code: "dbus_session_unavailable",
            ..
        })
    ));
}

#[test]
fn windows_preflight_preserves_the_first_actionable_block_in_app_readiness() {
    use super::super::permissions::{WindowsPreflightSnapshot, evaluate_windows_preflight};
    let exe = std::env::current_exe().unwrap();
    let mut snapshot = WindowsPreflightSnapshot {
        uipi_elevation_mismatch: true,
        ..Default::default()
    };
    let evaluate = |snapshot: &WindowsPreflightSnapshot, expected| {
        let diag = evaluate_windows_preflight(snapshot);
        assert_eq!(diag.blocking_code, expected);
        let ready = evaluate_non_macos_readiness(Some(&exe), &diag, DriverMissingCause::Unknown);
        if diag.has_blocking() {
            let AppReadiness::NotReady { next_step, .. } = ready else {
                panic!("blocking preflight accepted")
            };
            assert_eq!(
                platform_preflight_not_ready(diag.blocking_code),
                Some(ready.clone())
            );
            assert_eq!(Some(next_step), diag.next_step.as_deref());
        }
        ready
    };
    assert_eq!(evaluate(&snapshot, None), AppReadiness::Ready);
    snapshot.uia_helper_present = Some(false);
    assert!(matches!(
        evaluate(&snapshot, Some("windows_uia_helper_missing")),
        AppReadiness::NotReady {
            code: "computer_use_driver_missing",
            ..
        }
    ));
    snapshot.uia_available = Some(false);
    evaluate(&snapshot, Some("windows_uia_unavailable"));
    snapshot.input_desktop = Some("Winlogon".into());
    evaluate(&snapshot, Some("windows_secure_desktop"));
    snapshot.connect_state = Some("disconnected".into());
    evaluate(&snapshot, Some("windows_disconnected"));
    snapshot.driver_windows_reported = true;
    evaluate(&snapshot, Some("windows_elevation_unknown"));
    snapshot.elevated = Some(true);
    evaluate(&snapshot, Some("windows_elevated"));
    snapshot.interactive_session = Some(false);
    evaluate(&snapshot, Some("windows_non_interactive"));
}
