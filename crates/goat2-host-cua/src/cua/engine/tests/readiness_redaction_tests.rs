#[test]
fn non_macos_readiness_fails_closed_on_invalid_executable_or_blocking_preflight() {
    let dir = tempfile::tempdir().unwrap();
    let clean = super::super::permissions::PlatformPreflightDiagnostics::default();

    // Missing path and directory path both fail closed as driver_missing.
    assert!(matches!(
        evaluate_non_macos_readiness(None, &clean, DriverMissingCause::Unknown),
        AppReadiness::NotReady {
            code: "computer_use_driver_missing",
            ..
        }
    ));
    assert!(matches!(
        evaluate_non_macos_readiness(Some(&dir.path().join("missing-driver")), &clean, DriverMissingCause::Unknown),
        AppReadiness::NotReady {
            code: "computer_use_driver_missing",
            ..
        }
    ));
    assert!(matches!(
        evaluate_non_macos_readiness(Some(dir.path()), &clean, DriverMissingCause::Unknown),
        AppReadiness::NotReady {
            code: "computer_use_driver_missing",
            ..
        }
    ));

    // Non-executable regular file fails closed on Unix.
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

    // Valid executable file with blocking display preflight fails closed as unavailable.
    let exec = dir.path().join("driver-bin");
    std::fs::write(&exec, b"#!/bin/sh\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exec, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut no_display = super::super::permissions::PlatformPreflightDiagnostics::default();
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

    // Missing Windows sibling UIA helper fails closed as driver_missing.
    let mut missing_uia = super::super::permissions::PlatformPreflightDiagnostics::default();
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

    // Valid executable + clean preflight is Ready.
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
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "accessibility": False,
                "screen_recording": False,
                "source": {"attribution": "host", "embedded": True, "pid": os.getpid(), "responsible_pid": os.getpid()}
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "reprobe-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), desk);

    // Start a healthy running driver first.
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
            .is_some_and(|d| !d.is_connection_lost()),
        "driver must be running and healthy"
    );

    // Seed an expired Ready cache entry (past READY_FOR).
    let expired = std::time::Instant::now()
        .checked_sub(READY_FOR + Duration::from_secs(1))
        .expect("instant subtraction");
    *engine.ready.lock().unwrap() = Some((expired, AppReadiness::Ready));

    // Readiness MUST re-probe instead of indefinitely reusing cached Ready.
    let readiness = engine.readiness(&ThreadId::new("thread-a")).await;
    assert!(
        matches!(readiness, AppReadiness::NotReady { .. }),
        "expired READY_FOR on macOS must re-probe TCC grants even with a running driver, got {readiness:?}"
    );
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
                send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"apps": [], "personStop": "person_esc"})})
                handled = True
        elif name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "elements": [],
                "window": {"window_id": 7, "pid": 42, "title": "Doc"},
                "personStop": "person_esc"
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "emb-p14-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), desk.clone())
        .with_transport_override(DriverTransport::EmbeddedDaemon);

    // 1. With embedded_callbacks == None and engine completely idle, trigger returns false.
    assert!(engine.embedded_callbacks.lock().unwrap().is_none());
    assert!(!engine.trigger_embedded_daemon_emergency_stop("person_esc"));
    assert!(!engine.is_emergency_stopped());

    // 2. With embedded_callbacks == None and a pending approval active, emergency stop MUST
    //    fail closed via stop_handle()!
    let err = engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect_err("unapproved bind opens pending approval");
    assert_eq!(err.code(), "app_needs_approval");
    *engine.embedded_callbacks.lock().unwrap() = None;
    assert!(
        engine.trigger_embedded_daemon_emergency_stop("person_esc"),
        "emergency stop must fail closed via stop_handle() even when embedded_callbacks is None"
    );
    assert!(engine.is_emergency_stopped());
    assert!(engine.resume_from_emergency_stop());

    // 3. Non-send_input EmbeddedDaemon RPCs (list_apps and observe/get_window_state) returning
    //    personStop in structuredContent with isError == false MUST fail closed and trigger
    //    host-wide emergency stop!
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind over EmbeddedDaemon");

    // Trigger personStop with isError == false on observe (GetWindowState).
    let obs_err = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect_err("observe reply carrying personStop with isError=false must fail closed");
    assert!(
        matches!(
            obs_err.code(),
            "stopped_by_person" | "computer_use_emergency_stopped"
        ),
        "expected stop error code on observe personStop, got {}",
        obs_err.code()
    );
    assert!(
        engine.is_emergency_stopped(),
        "observe personStop must activate host-wide emergency stop"
    );
    assert!(engine.resume_from_emergency_stop());

    // Trigger personStop with isError == false on list_apps.
    std::fs::write(format!("{}.stop_list", log.display()), b"1").unwrap();
    let list_err = engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect_err("list_apps reply carrying personStop with isError=false must fail closed");
    assert!(
        matches!(
            list_err.code(),
            "stopped_by_person" | "computer_use_emergency_stopped"
        ),
        "expected stop error code on list_apps personStop, got {}",
        list_err.code()
    );
    assert!(
        engine.is_emergency_stopped(),
        "list_apps personStop must activate host-wide emergency stop"
    );

    // Verify driver_error directly treats structuredContent.personStop with isError=false as
    // a hard stopped_by_person error.
    let env = json!({
        "status": "settled",
        "result": {
            "isError": false,
            "structuredContent": {
                "apps": [],
                "personStop": "person_esc"
            }
        }
    });
    let derr = driver_error(&env, Some("list_apps"), None)
        .expect("driver_error must treat personStop with isError=false as hard stop");
    assert_eq!(derr.code, "stopped_by_person");
}

#[cfg(unix)]
#[tokio::test]
async fn observe_screenshot_blacks_out_secure_field_pixels_at_retina_2x_and_jpeg_downscale() {
    use base64::Engine as _;
    let dir = tempfile::Builder::new()
        .prefix("cua-redact-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let mode_file = dir.path().join("mode");
    std::fs::write(&mode_file, "png2x").unwrap();

    // 2x Retina PNG (200x160 px for a 100x80 pt window at screen origin (100, 50)).
    let mut rgba = vec![0u8; 200 * 160 * 4];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[230, 210, 190, 255]);
    }
    let png_bytes =
        super::super::private_mode::encode_png_rgba(200, 160, &rgba).expect("encode test png");
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

    // 1.5x downscaled JPEG (150x120 px for the same 100x80 pt window).
    let mut rgb = vec![0u8; 150 * 120 * 3];
    for px in rgb.chunks_exact_mut(3) {
        px.copy_from_slice(&[220, 40, 40]);
    }
    let jpeg_bytes =
        super::super::private_mode::encode_jpeg_rgb(150, 120, &rgb).expect("encode test jpeg");
    let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);

    // Corrupt PNG: valid 24-byte IHDR header (200x160) so driver::image_size succeeds,
    // followed by corrupt IDAT payload so pixel redaction MUST fail closed.
    let mut corrupt_png = png_bytes[..33].to_vec();
    corrupt_png.extend_from_slice(b"\x00\x00\x00\x04IDATbad!\x00\x00\x00\x00");
    let corrupt_b64 = base64::engine::general_purpose::STANDARD.encode(&corrupt_png);

    let extra = format!(
        r#"
        if name == "get_window_state":
            mode = open({mode_path:?}).read().strip()
            if args.get("include_screenshot"):
                if mode == "png2x":
                    send({{"jsonrpc":"2.0","id":req_id,"result":{{
                        "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/png","data":{png_b64:?}}}],
                        "structuredContent":{{
                            "pid":42,"window_id":7,"window_title":"Vault Form","snapshot_id":"snap-r1",
                            "window_bounds":{{"x":100,"y":50,"width":100,"height":80}},
                            "screenshot_width":200,"screenshot_height":160,"screenshot_scale":2.0
                        }},
                        "isError":False
                    }}}})
                elif mode == "jpeg15x":
                    send({{"jsonrpc":"2.0","id":req_id,"result":{{
                        "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/jpeg","data":{jpeg_b64:?}}}],
                        "structuredContent":{{
                            "pid":42,"window_id":7,"window_title":"Vault Form","snapshot_id":"snap-r1",
                            "window_bounds":{{"x":100,"y":50,"width":100,"height":80}},
                            "screenshot_width":150,"screenshot_height":120,"screenshot_scale":2.0
                        }},
                        "isError":False
                    }}}})
                elif mode == "corrupt":
                    send({{"jsonrpc":"2.0","id":req_id,"result":{{
                        "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/png","data":{corrupt_b64:?}}}],
                        "structuredContent":{{
                            "pid":42,"window_id":7,"window_title":"Vault Form","snapshot_id":"snap-r1",
                            "window_bounds":{{"x":100,"y":50,"width":100,"height":80}},
                            "screenshot_width":200,"screenshot_height":160,"screenshot_scale":2.0
                        }},
                        "isError":False
                    }}}})
            else:
                focused_pw = (mode == "focused_password")
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                    "pid":42,"window_id":7,"window_title":"Vault Form",
                    "window_bounds":{{"x":100,"y":50,"width":100,"height":80}},
                    "tree_markdown":"- [0] AXWindow \"Vault Form\"\n  - [1] AXSecureTextField \"Secret\"\n  - [2] AXTextField \"Note\"",
                    "elements_complete":True,"snapshot_id":"snap-r1",
                    "elements":[
                        {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Vault Form","frame":{{"x":100,"y":50,"w":100,"h":80}}}},
                        {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXSecureTextField","is_password":True,"focused":focused_pw,"label":"Secret","value":"hunter2","frame":{{"x":120,"y":70,"w":20,"h":10}}}},
                        {{"element_index":2,"element_token":"t2","parent_index":0,"role":"AXTextField","label":"Note","value":"hello","frame":{{"x":105,"y":55,"w":40,"h":10}}}}
                    ]
                }})}})
            handled = True
"#,
        mode_path = mode_file.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "redact-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let _bound = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");
    let make_ctx = |call_id: u64| {
        let mut ctx = bound_ctx();
        ctx.call_id = call_id;
        ctx
    };

    // 1. Observe tree: learns unfocused AXSecureTextField at screen (120, 70, 20, 10)
    //    -> window-local (20, 20, 20, 10).
    let obs = engine
        .call(make_ctx(2), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    assert!(obs.image.is_none());

    // 2. Screenshot (2x Retina PNG): window-local (20,20,20,10) -> pixels [40..80) x [40..60),
    //    expanded by DEFAULT_REDACT_MARGIN_PX (4) -> [36..84) x [36..64).
    let png_reply = engine
        .call(make_ctx(3), AppMethod::Screenshot, json!({}))
        .await
        .expect("2x png screenshot must succeed with pixel redaction");
    let screenshot_call = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|call| {
            call["tool"] == "get_window_state" && call["args"]["include_screenshot"] == true
        })
        .expect("screen screenshot must request window pixels");
    assert_eq!(
        screenshot_call["args"]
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
    let png_img = png_reply.image.expect("redacted png AppImage");
    assert_eq!(png_img.mime_type, "image/png");
    let (pw, ph, pixels) =
        super::super::private_mode::decode_png_rgba(&png_img.bytes).expect("decode redacted png");
    assert_eq!((pw, ph), (200, 160));
    for y in 36..64 {
        for x in 36..84 {
            let idx = ((y * pw + x) * 4) as usize;
            assert_eq!(
                &pixels[idx..idx + 4],
                &[0, 0, 0, 255],
                "Retina 2x PNG pixel ({x},{y}) inside secret field must be opaque black"
            );
        }
    }
    // Outside margin must remain untouched.
    assert_eq!(
        &pixels[(10 * 200 + 10) * 4..(10 * 200 + 10) * 4 + 4],
        &[230, 210, 190, 255]
    );
    assert_eq!(
        &pixels[(50 * 200 + 35) * 4..(50 * 200 + 35) * 4 + 4],
        &[230, 210, 190, 255]
    );

    // 3. Screenshot (1.5x downscaled JPEG): window-local (20,20,20,10) -> pixels [30..60) x [30..45).
    std::fs::write(&mode_file, "jpeg15x").unwrap();
    let jpeg_reply = engine
        .call(make_ctx(4), AppMethod::Screenshot, json!({}))
        .await
        .expect("1.5x jpeg screenshot must succeed with pixel redaction");
    let jpeg_img = jpeg_reply.image.expect("redacted jpeg AppImage");
    assert_eq!(jpeg_img.mime_type, "image/jpeg");
    let (jw, jh, jpixels) =
        super::super::private_mode::decode_jpeg_rgb(&jpeg_img.bytes).expect("decode redacted jpeg");
    assert_eq!((jw, jh), (150, 120));
    for y in 30..45 {
        for x in 30..60 {
            let idx = ((y * jw + x) * 3) as usize;
            assert_eq!(
                (jpixels[idx], jpixels[idx + 1], jpixels[idx + 2]),
                (0, 0, 0),
                "Downscaled 1.5x JPEG pixel ({x},{y}) inside secret field must be pure black"
            );
        }
    }
    assert!(
        jpixels[(8 * 150 + 8) * 3] >= 180,
        "surrounding JPEG pixels must stay intact"
    );

    // 4. cached_zoom on a window with known secure fields MUST fail closed rather than
    //    returning an unredacted crop from the driver's raw backing frame.
    let zoom_err = engine
        .call(
            make_ctx(9),
            AppMethod::Screenshot,
            json!({"cached_zoom": true, "x1": 10, "y1": 10, "x2": 50, "y2": 50}),
        )
        .await
        .expect_err("cached_zoom over secure window must fail closed");
    assert_eq!(zoom_err.code(), "secure_input_active");
    assert_eq!(
        zoom_err.detail().map(|d| d.as_str()),
        Some("redaction_failed")
    );

    // 5. Fail-closed on corrupt image payload when redact_rects is non-empty:
    //    image MUST be dropped with structured secure_input_active / redaction_failed refusal.
    std::fs::write(&mode_file, "corrupt").unwrap();
    let err = engine
        .call(make_ctx(5), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("corrupt image with non-empty redact_rects must fail closed");
    assert_eq!(err.code(), "secure_input_active");
    assert_eq!(
        err.detail().map(|d| d.as_str()),
        Some("redaction_failed"),
        "structured refusal detail must report redaction_failed, got {:?}",
        err.detail()
    );
    assert!(
        err.message().contains("redaction_failed"),
        "{}",
        err.message()
    );

    // 5. Cross-OS helper secure-input signal blocks screenshot even when macOS HIToolbox is off.
    std::fs::write(&mode_file, "png2x").unwrap();
    engine.set_helper_secure_input_active(true);
    let helper_err = engine
        .call(make_ctx(6), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("helper secure_input signal must block screenshot cross-platform");
    assert_eq!(helper_err.code(), "secure_input_active");
    engine.set_helper_secure_input_active(false);

    // 6. D054 Tier B partial masking: a focused password field in a non-excluded app with valid
    //    `redact_rects` partially masks ONLY the password box (even while OS secure input is active
    //    for the same PID), while foreign or unknown secure-input PIDs still fail closed.
    std::fs::write(&mode_file, "focused_password").unwrap();
    let _ = engine
        .call(make_ctx(7), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe with focused password field succeeds with scrubbed tree");
    std::fs::write(&mode_file, "png2x").unwrap();
    engine
        .secure_input_override
        .store(true, std::sync::atomic::Ordering::SeqCst);
    engine
        .secure_input_pid_override
        .store(42, std::sync::atomic::Ordering::SeqCst);
    let partial_reply = engine
        .call(make_ctx(8), AppMethod::Screenshot, json!({}))
        .await
        .expect("D054: focused secure field owned by bound PID must partially redact screenshot");
    let partial_img = partial_reply.image.expect("partially redacted png AppImage");
    let (ppw, pph, ppixels) = super::super::private_mode::decode_png_rgba(&partial_img.bytes)
        .expect("decode partially redacted png");
    assert_eq!((ppw, pph), (200, 160));
    for y in 36..64 {
        for x in 36..84 {
            let idx = ((y * ppw + x) * 4) as usize;
            assert_eq!(
                &ppixels[idx..idx + 4],
                &[0, 0, 0, 255],
                "D054 focused password pixel ({x},{y}) must be opaque black"
            );
        }
    }
    assert_eq!(
        &ppixels[(10 * 200 + 10) * 4..(10 * 200 + 10) * 4 + 4],
        &[230, 210, 190, 255],
        "D054 surrounding login UI pixels must stay visible"
    );

    // 7. Negative: foreign PID owning secure input MUST still fail closed with secure_input_active.
    engine
        .secure_input_pid_override
        .store(999, std::sync::atomic::Ordering::SeqCst);
    let foreign_err = engine
        .call(make_ctx(10), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("foreign secure-input PID must fail closed");
    assert_eq!(foreign_err.code(), "secure_input_active");

    // 8. Negative: unknown secure-input PID (0) MUST still fail closed with secure_input_active.
    engine
        .secure_input_pid_override
        .store(0, std::sync::atomic::Ordering::SeqCst);
    let unknown_err = engine
        .call(make_ctx(11), AppMethod::Screenshot, json!({}))
        .await
        .expect_err("unknown secure-input PID must fail closed");
    assert_eq!(unknown_err.code(), "secure_input_active");

    engine
        .secure_input_override
        .store(false, std::sync::atomic::Ordering::SeqCst);
}

#[test]
fn capture_reply_elements_with_nonzero_screen_origin_convert_to_window_local_and_fail_closed() {
    // Window at non-zero screen origin (500, 300), size 400x300 pt, 2x Retina (800x600 px).
    // Password field at screen (550, 350, 80, 20) -> window-local (50, 50, 80, 20)
    // -> 2x pixels [100..260) x [100..140), with 4px margin -> [96..264) x [96..144).
    let shot_basis = super::super::desktop::frames::Rect {
        x: 500.0,
        y: 300.0,
        w: 400.0,
        h: 300.0,
    };
    let mut reply_map = json!({
        "window_bounds": {"x": 500, "y": 300, "width": 400, "height": 300},
        "elements": [
            {"role": "AXSecureTextField", "value": "topsecret", "frame": {"x": 550, "y": 350, "w": 80, "h": 20}}
        ]
    })
    .as_object()
    .unwrap()
    .clone();
    let (rects, focused, basis_unknown) =
        extract_capture_reply_secure_state(&mut reply_map, Some(shot_basis));
    assert!(!focused);
    assert!(!basis_unknown);
    assert_eq!(reply_map["elements"][0]["value"], "[redacted]");
    assert_eq!(
        rects,
        vec![RedactRect {
            x: 50.0,
            y: 50.0,
            width: 80.0,
            height: 20.0,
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
    .expect("redaction must succeed");
    let (pw, ph, pixels) =
        super::super::private_mode::decode_png_rgba(&redacted).expect("decode png");
    assert_eq!((pw, ph), (800, 600));
    // Spot-check interior & corners of [96..264) x [96..144) are opaque black.
    for (x, y) in [(96u32, 96u32), (180, 120), (263, 143)] {
        let idx = ((y * pw + x) * 4) as usize;
        assert_eq!(
            &pixels[idx..idx + 4],
            &[0, 0, 0, 255],
            "pixel ({x},{y}) inside shifted Retina 2x secret box must be black"
        );
    }
    // Outside margin must remain untouched.
    for (x, y) in [(95u32, 120u32), (264, 120), (10, 10), (700, 500)] {
        let idx = ((y * pw + x) * 4) as usize;
        assert_eq!(&pixels[idx..idx + 4], &[200, 220, 240, 255]);
    }

    // Unknown window origin with secure element must fail closed (basis_unknown == true).
    let mut no_origin_map = json!({
        "elements": [
            {"role": "AXSecureTextField", "frame": {"x": 550, "y": 350, "w": 80, "h": 20}}
        ]
    })
    .as_object()
    .unwrap()
    .clone();
    let (no_origin_rects, _, no_origin_unknown) =
        extract_capture_reply_secure_state(&mut no_origin_map, None);
    assert!(no_origin_rects.is_empty());
    assert!(no_origin_unknown);

    // Resized window between element bounds and shot_basis must fail closed.
    let mut resized_map = json!({
        "window_bounds": {"x": 500, "y": 300, "width": 500, "height": 300},
        "elements": [
            {"role": "AXSecureTextField", "frame": {"x": 550, "y": 350, "w": 80, "h": 20}}
        ]
    })
    .as_object()
    .unwrap()
    .clone();
    let (resized_rects, _, resized_unknown) =
        extract_capture_reply_secure_state(&mut resized_map, Some(shot_basis));
    assert!(resized_rects.is_empty());
    assert!(resized_unknown);
}

#[cfg(unix)]
#[tokio::test]
async fn observe_screenshot_with_inline_elements_at_nonzero_screen_origin_blacks_out_exact_pixels()
{
    use base64::Engine as _;
    let dir = tempfile::Builder::new()
        .prefix("cua-redact-inline-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");

    // 2x Retina PNG (200x160 px) for a 100x80 pt window at non-zero screen origin (500, 300).
    let mut rgba = vec![0u8; 200 * 160 * 4];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&[210, 230, 250, 255]);
    }
    let png_bytes =
        super::super::private_mode::encode_png_rgba(200, 160, &rgba).expect("encode test png");
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

    let extra = format!(
        r#"
        if name == "get_window_state":
            send({{"jsonrpc":"2.0","id":req_id,"result":{{
                "content":[{{"type":"text","text":"window"}},{{"type":"image","mimeType":"image/png","data":{png_b64:?}}}],
                "structuredContent":{{
                    "pid":42,"window_id":7,"window_title":"Vault Inline","snapshot_id":"snap-inline-1",
                    "window_bounds":{{"x":500,"y":300,"width":100,"height":80}},
                    "screenshot_width":200,"screenshot_height":160,"screenshot_scale":2.0,
                    "tree_markdown":"- [0] AXWindow \"Vault Inline\"\n  - [1] AXSecureTextField \"Secret\"",
                    "elements_complete":True,
                    "elements":[
                        {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Vault Inline","frame":{{"x":500,"y":300,"w":100,"h":80}}}},
                        {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXSecureTextField","label":"Secret","value":"pw","frame":{{"x":520,"y":320,"w":20,"h":10}}}}
                    ]
                }},
                "isError":False
            }}}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "inline-redact-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    // Call Screenshot directly WITHOUT a prior GetWindowState so elements + image arrive in
    // the same observe reply on a non-zero screen origin (500, 300).
    let reply = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot with inline elements must redact accurately");
    let img = reply.image.expect("redacted AppImage");
    let (pw, ph, pixels) =
        super::super::private_mode::decode_png_rgba(&img.bytes).expect("decode redacted png");
    assert_eq!((pw, ph), (200, 160));
    // Screen (520,320,20,10) - origin (500,300) = window-local (20,20,20,10)
    // * 2x = [40..80) x [40..60), + 4px margin = [36..84) x [36..64).
    for y in 36..64 {
        for x in 36..84 {
            let idx = ((y * pw + x) * 4) as usize;
            assert_eq!(
                &pixels[idx..idx + 4],
                &[0, 0, 0, 255],
                "inline-elements Retina 2x pixel ({x},{y}) must be opaque black"
            );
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
    let desk = Arc::new(Desk::default());
    let app = dir.path().join("Fake.app");
    let exe = app.join("Contents/MacOS/helper");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(
        app.join("Contents/Info.plist"),
        r#"<plist><dict><key>CFBundleDisplayName</key><string>GOAT 2 Computer Use (Nightly)</string></dict></plist>"#,
    )
    .unwrap();
    // Fake helper: Accessibility is already granted, Screen Recording stays denied.
    let script = r#"#!/bin/sh
echo '{"type":"hello","protocol":1,"pid":4242,"bundleId":"si.goat.goat2.dev.computer-use","features":["watch","sessions","overlayAck"]}'
read line
echo '{"id":"grants","result":{"accessibility":true,"screenRecording":false}}'
read line
"#;
    super::super::test_script::write_fake_executable(&exe, script);
    let helper = super::super::driver::HelperApp {
        app: app.clone(),
        executable: exe,
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let engine = helper_engine(desk, helper, dir.path());
    let guide = Arc::new(Guide::default());
    engine.set_guide(guide.clone());

    // 1st denied wait in session `thread-1`: shows the Screen Recording guide once.
    let mut c1 = ctx(None, None);
    c1.deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let err1 = engine
        .wait_for_grants(&c1)
        .await
        .expect_err("pending without screen recording");
    assert_eq!(err1.code(), "computer_use_permission_pending");
    assert_eq!(*guide.shown.lock().unwrap(), vec!["screen_recording"]);

    // 2nd denied wait in the SAME session (even on a new run): gate suppresses re-showing the
    // Screen Recording guide so repeated CUA calls never loop OS TCC prompts.
    let mut c2 = ctx(None, None);
    c2.run_id = RunId::new("run-2");
    c2.deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    let err2 = engine
        .wait_for_grants(&c2)
        .await
        .expect_err("still pending without screen recording");
    assert_eq!(err2.code(), "computer_use_permission_pending");
    assert_eq!(
        *guide.shown.lock().unwrap(),
        vec!["screen_recording"],
        "second denied call in same session must not re-open the Screen Recording guide"
    );

    // Direct surface error helper also honors 1x-per-session gating with exact bundle metadata.
    let first_err = engine.screen_recording_not_ready_error(
        "fresh-session",
        "GOAT 2 Computer Use (Nightly)",
        Some(&app),
    );
    let first_details = first_err.details.expect("first surface error details");
    assert_eq!(first_details["showPermissionGuide"], json!(true));
    assert_eq!(
        first_details["displayName"],
        json!("GOAT 2 Computer Use (Nightly)")
    );
    assert_eq!(
        first_details["bundlePath"],
        json!(app.display().to_string())
    );

    let second_err = engine.screen_recording_not_ready_error(
        "fresh-session",
        "GOAT 2 Computer Use (Nightly)",
        Some(&app),
    );
    assert_eq!(
        second_err.details.expect("second details")["showPermissionGuide"],
        json!(false)
    );
}

#[test]
fn refused_app_reply_preserves_structured_human_yield_metadata() {
    let envelope = json!({
        "status": "settled",
        "result": {
            "isError": true,
            "structuredContent": {
                "effect": "refused",
                "code": "foreground_window_input_active",
                "human_yield": true,
                "frontmost": "com.apple.Safari",
                "window_scope": "same_window",
                "idle_ms": 180,
                "retry_after_ms": 1500
            }
        }
    });
    let error = driver_error(&envelope, Some("click"), None).expect("human_yield error");
    let reply = refused_app_reply(&envelope, &error);
    assert_eq!(reply.value["category"], "refused");
    assert_eq!(reply.value["refusal"]["code"], "human_yield");
    assert_eq!(
        reply.value["refusal"]["driverCode"],
        "foreground_window_input_active"
    );
    assert_eq!(reply.value["refusal"]["humanYield"], true);
    assert_eq!(reply.value["refusal"]["frontmost"], "com.apple.Safari");
    assert_eq!(reply.value["refusal"]["windowScope"], "same_window");
    assert_eq!(reply.value["refusal"]["idleMs"], 180);
    assert_eq!(reply.value["refusal"]["retryAfterMs"], 1500);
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
            next_step: super::super::permissions::linux_preflight_next_step("no_display"),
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
            // The live status path passes only the first block through to the engine.
            assert_eq!(platform_preflight_not_ready(diag.blocking_code), Some(ready.clone()));
            assert_eq!(Some(next_step), diag.next_step.as_deref());
        }
        ready
    };
    assert_eq!(evaluate(&snapshot, None), AppReadiness::Ready);
    snapshot.uia_helper_present = Some(false);
    assert!(matches!(evaluate(&snapshot, Some("windows_uia_helper_missing")), AppReadiness::NotReady { code: "computer_use_driver_missing", .. }));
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
