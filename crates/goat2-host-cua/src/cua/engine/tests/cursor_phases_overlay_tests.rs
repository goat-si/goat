#[cfg(unix)]
fn cursor_phase_ctx(
    call_id: u64,
    binding: Option<AppBinding>,
    target_ref: Option<Value>,
) -> AppCallCtx {
    let mut c = ctx(binding, target_ref);
    c.thread = ThreadId::new("thread-1");
    c.call_id = call_id;
    c.deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    c
}

#[cfg(unix)]
#[tokio::test]
async fn desktop_cua_actions_emit_cursor_phases_points_and_hub_snapshots() {
    use goat2_contracts::AgentCursorPhase;

    let extra = r#"
        if name == "list_windows":
            reply_ok(req_id, {"windows": [{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 100, "y": 50, "width": 400, "height": 200}}]}); handled = True
        elif name == "get_window_state":
            if args.get("include_screenshot"):
                reply_win(req_id, bounds={"x": 100, "y": 50, "width": 400, "height": 200}, shot=True, extra_sc={"screenshot_scale": 1.0, "capture_id": "cap-1"})
            else:
                reply_win(req_id, bounds={"x": 100, "y": 50, "width": 400, "height": 200},
                    md='- [0] AXWindow "Doc"\n  - [1] AXButton "Save"',
                    elems=[
                        {"element_index": 0, "element_token": "tok-win", "role": "AXWindow", "label": "Doc", "frame": {"x": 100, "y": 50, "w": 400, "h": 200}},
                        {"element_index": 1, "parent_index": 0, "element_token": "tok-save", "role": "AXButton", "label": "Save", "actions": ["AXPress"], "frame": {"x": 180, "y": 90, "w": 40, "h": 20}}
                    ])
            handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let hub = crate::cursor::CursorHub::new();
    let flusher = tokio::spawn(hub.clone().run());
    let (_, mut hub_rx) = hub.subscribe(&ThreadId::new("thread-1"));
    let recorded = Arc::new(std::sync::Mutex::new(
        Vec::<crate::cursor::CursorPhaseEvent>::new(),
    ));
    let (rec_sink, hub_sink) = (recorded.clone(), hub.clone());
    rig.engine
        .set_cursor_phases(ScreenCursorPhases::new(move |event| {
            rec_sink.lock().unwrap().push(event.clone());
            if !event.overlay_only {
                hub_sink.publish(event.thread_id, event.snapshot);
            }
        }));

    let app_binding = Some(AppBinding {
        pid: 42,
        window_id: 7,
    });
    let app_ref = Some(
        json!({"kind": "app", "environmentId": "thread-1", "runId": "run-1", "turnId": "turn-1", "id": "target-1", "generation": 1}),
    );
    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx_from(cursor_phase_ctx(1, None, None)),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");

    let obs = rig
        .engine
        .call(
            cursor_phase_ctx(2, app_binding, app_ref.clone()),
            AppMethod::GetAccessibilityTree,
            json!({}),
        )
        .await
        .expect("observe");
    let save_ref = elem_ref(&obs, 1);
    rig.engine
        .call(
            cursor_phase_ctx(3, app_binding, app_ref.clone()),
            AppMethod::Click,
            json!({"elementRef": save_ref}),
        )
        .await
        .expect("click Save");
    rig.engine
        .call(
            cursor_phase_ctx(4, app_binding, app_ref.clone()),
            AppMethod::Screenshot,
            json!({}),
        )
        .await
        .expect("screenshot");
    rig.engine
        .call(
            cursor_phase_ctx(5, app_binding, app_ref.clone()),
            AppMethod::TypeText,
            json!({"text": "hello"}),
        )
        .await
        .expect("type_text");
    rig.engine
        .call(
            cursor_phase_ctx(6, app_binding, app_ref),
            AppMethod::EndForeground,
            json!({}),
        )
        .await
        .expect("end_foreground");

    let events = recorded.lock().unwrap().clone();
    let summary: Vec<_> = events
        .iter()
        .map(|e| {
            (
                e.snapshot.identity.generation,
                e.snapshot.phase.clone(),
                e.hide_reason,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (1, AgentCursorPhase::Thinking, None),
            (1, AgentCursorPhase::Resting, None),
            (1, AgentCursorPhase::Thinking, None),
            (1, AgentCursorPhase::Acting, None),
            (1, AgentCursorPhase::Resting, None),
            (1, AgentCursorPhase::Hidden, Some(CursorHideReason::Capture)),
            (2, AgentCursorPhase::Thinking, None),
            (2, AgentCursorPhase::Acting, None),
            (2, AgentCursorPhase::Resting, None),
            (2, AgentCursorPhase::Hidden, Some(CursorHideReason::Ended)),
        ],
    );
    assert_eq!(
        events[3].snapshot.point,
        Some(AgentCursorPoint { fx: 0.25, fy: 0.25 })
    );

    let mut received = Vec::new();
    while let Ok(Some(frame)) =
        tokio::time::timeout(Duration::from_millis(120), hub_rx.recv()).await
    {
        received.push(frame);
    }
    assert!(!received.is_empty());
    assert_eq!(received.last().unwrap().phase, AgentCursorPhase::Hidden);
    assert!(hub.subscribe(&ThreadId::new("thread-1")).0.is_empty());
    flusher.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn desktop_cua_cursor_phases_handle_emergency_stop_pause_and_approval_wait() {
    use goat2_contracts::AgentCursorPhase;

    let extra = r#"
        if name == "list_apps":
            reply_ok(req_id, {"apps": [{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}, {"pid": 43, "bundle_id": "com.apple.Notes", "name": "Notes"}]}); handled = True
        elif name == "list_windows":
            reply_ok(req_id, {"windows": [{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 200}}, {"pid": 43, "window_id": 8, "title": "Note", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 200}}]}); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let recorded = Arc::new(std::sync::Mutex::new(
        Vec::<crate::cursor::CursorPhaseEvent>::new(),
    ));
    let sink = recorded.clone();
    rig.engine
        .set_cursor_phases(ScreenCursorPhases::new(move |event| {
            sink.lock().unwrap().push(event)
        }));

    let app_binding = Some(AppBinding {
        pid: 42,
        window_id: 7,
    });
    let app_ref = Some(
        json!({"kind": "app", "environmentId": "thread-1", "runId": "run-1", "turnId": "turn-1", "id": "target-1", "generation": 1}),
    );
    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx_from(cursor_phase_ctx(1, None, None)),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");
    rig.engine
        .call(
            cursor_phase_ctx(2, app_binding, app_ref.clone()),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
        .expect("press_key");

    let _ = rig.engine.emergency_stop_esc().await;
    assert!(rig.engine.resume_from_emergency_stop());
    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx_from(cursor_phase_ctx(3, app_binding, app_ref.clone())),
            AppMethod::PressKey,
            json!({"key": "b"}),
        ),
    )
    .await
    .expect("after resume");

    rig.engine.pause().hold_for_person(now_ms());
    assert_eq!(
        rig.engine
            .call(
                cursor_phase_ctx(4, app_binding, app_ref.clone()),
                AppMethod::PressKey,
                json!({"key": "c"})
            )
            .await
            .unwrap_err()
            .code(),
        "screen_paused"
    );

    rig.desk
        .resumed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    rig.engine
        .call(
            cursor_phase_ctx(5, app_binding, app_ref),
            AppMethod::PressKey,
            json!({"key": "d"}),
        )
        .await
        .expect("after human resume");

    *rig.desk.answer.lock().unwrap() = None;
    assert_eq!(
        rig.engine
            .call(
                cursor_phase_ctx(6, None, None),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.Notes", "window_id": 8})
            )
            .await
            .unwrap_err()
            .code(),
        "app_needs_approval"
    );

    let summary: Vec<_> = recorded
        .lock()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e.snapshot.identity.generation,
                e.snapshot.phase.clone(),
                e.hide_reason,
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (1, AgentCursorPhase::Thinking, None),
            (1, AgentCursorPhase::Acting, None),
            (1, AgentCursorPhase::Resting, None),
            (1, AgentCursorPhase::Hidden, Some(CursorHideReason::Ended)),
            (2, AgentCursorPhase::Thinking, None),
            (2, AgentCursorPhase::Acting, None),
            (2, AgentCursorPhase::Resting, None),
            (
                2,
                AgentCursorPhase::Hidden,
                Some(CursorHideReason::HumanInput)
            ),
            (3, AgentCursorPhase::Thinking, None),
            (3, AgentCursorPhase::Acting, None),
            (3, AgentCursorPhase::Resting, None),
            (3, AgentCursorPhase::Hidden, Some(CursorHideReason::Idle)),
        ],
    );
}

#[cfg(unix)]
#[tokio::test]
async fn overlay_show_fires_on_bind_observe_screenshot_restore_and_input_with_cursor_sync() {
    let rig = DriverRig::helper_with(desk_with(Some(AppAnswer::AllowOnce)), |dir| {
        let overlay_dir = dir.join("overlays");
        std::fs::create_dir_all(&overlay_dir).unwrap();
        format!(
            r#"
        start_overlay_watcher(per_pid_dir={overlay_dir:?})
        if name == "get_window_state":
            reply_win(req_id, bounds={{"x": 0, "y": 0, "w": 400, "h": 300}}, shot=True); handled = True
"#,
            overlay_dir = overlay_dir.display().to_string(),
        )
    });
    let overlay_dir = rig.dir.path().join("overlays");

    let bound_reply = bind_textedit(&rig.engine, &rig.log).await;
    assert_eq!(bound_reply.value["binding"]["windowId"], json!(7));
    rig.engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("get_window_state");
    let shot = rig
        .engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    rig.engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": shot.value["elements"][0]["ref"]}),
        )
        .await
        .expect("click");

    rig.engine.pause().hold_for_person(now_ms());
    let paused = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect_err("paused");
    assert_eq!(paused.code(), "screen_paused");
    assert!(paused.nothing_sent());

    let overlay_cmds = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(entries) = std::fs::read_dir(&overlay_dir) {
                for entry in entries.flatten() {
                    let parsed = read_jsonl(&entry.path());
                    if parsed
                        .iter()
                        .any(|e| e["command"]["op"] == "show" && e["command"]["phase"] == "acting")
                        && parsed.len() >= 7
                    {
                        return parsed;
                    }
                }
            }
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("overlay commands logged over fd 3");

    let ops: Vec<(&str, Option<&str>)> = overlay_cmds
        .iter()
        .map(|e| {
            (
                e["command"]["op"].as_str().unwrap_or(""),
                e["command"]["phase"].as_str(),
            )
        })
        .collect();
    assert_eq!(
        ops[..7],
        [
            ("show", ops[0].1),
            ("show", ops[1].1),
            ("hide", ops[2].1),
            ("show", ops[3].1),
            ("show", Some("acting")),
            ("show", Some("resting")),
            ("hide", ops[6].1),
        ],
        "{ops:?}"
    );
    for entry in overlay_cmds.iter().filter(|e| e["command"]["op"] == "show") {
        let cmd = &entry["command"];
        assert_eq!(
            (
                &cmd["windowId"],
                &cmd["pid"],
                &cmd["showBorder"],
                &cmd["escEnabled"]
            ),
            (&json!(7), &json!(42), &json!(true), &json!(true))
        );
        let status = cmd["statusText"].as_str().unwrap_or("");
        assert!(
            status.contains("TextEdit") && !status.contains("Esc to stop"),
            "{status}"
        );
    }

    let logged = read_jsonl(&rig.log);
    for tool in [
        "set_agent_cursor_theme",
        "set_agent_cursor_motion",
        "set_agent_cursor_badge",
    ] {
        assert!(logged.iter().any(|e| e["tool"] == tool), "missing {tool}");
    }
    let enabled_seq: Vec<bool> = logged
        .iter()
        .filter(|e| e["tool"] == "set_agent_cursor_enabled")
        .filter_map(|e| e["args"]["enabled"].as_bool())
        .collect();
    assert!(
        !enabled_seq.is_empty() && enabled_seq.iter().all(|e| !e),
        "{enabled_seq:?}"
    );
}

/// Merge point (N5 x L3b): N5 gates every helper show on current_overlay_suppression; L3b's
/// fail-closed conditions must be part of it.
#[test]
fn l3b_privacy_conditions_suppress_every_n5_overlay_show() {
    use std::sync::atomic::Ordering;
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    assert_eq!(engine.current_overlay_suppression(), None);
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_some()
    );

    engine.capture_cancel_dirty.store(true, Ordering::SeqCst);
    assert_eq!(
        engine.current_overlay_suppression(),
        Some(OverlaySuppression::CaptureCancelled)
    );
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_none()
    );
    engine.capture_cancel_dirty.store(false, Ordering::SeqCst);

    engine.unconfirmed_stop_fenced.store(true, Ordering::SeqCst);
    assert_eq!(
        engine.current_overlay_suppression(),
        Some(OverlaySuppression::StopUnconfirmed)
    );
    engine
        .unconfirmed_stop_fenced
        .store(false, Ordering::SeqCst);

    engine.secure_input_override.store(true, Ordering::Release);
    assert_eq!(
        engine.current_overlay_suppression(),
        Some(OverlaySuppression::SecureInput)
    );
    assert_eq!(
        OverlaySuppression::SecureInput.hide_reason(),
        "secure_input"
    );
    assert!(
        engine
            .build_overlay_show_command(7, 42, "app", "thinking", None)
            .is_none()
    );
}
