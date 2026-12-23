#[cfg(unix)]
fn yield_window_ctx(window_id: u64) -> AppCallCtx {
    startup_ctx_from(ctx(
        Some(AppBinding {
            pid: 42,
            window_id,
        }),
        Some(json!({
            "id": format!("yield-{window_id}"),
            "kind": "app",
            "environmentId": "e",
            "runId": "run-1",
            "turnId": "turn-1",
            "generation": 1
        })),
    ))
}

#[cfg(unix)]
fn assert_yielded(err: &AppError, max_retry: u64) {
    assert_eq!(err.code(), "screen_paused");
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(err.nothing_sent());
    let retry = err.retry_after_ms().expect("retryAfterMs");
    assert!(
        retry > 0 && retry <= max_retry,
        "retryAfterMs {retry} above {max_retry}"
    );
    let step = err.next_step().unwrap_or("");
    assert!(
        step.to_ascii_lowercase().contains("observe"),
        "next step should say to observe: {step}"
    );
}

#[cfg(unix)]
fn assert_needs_observe(err: &AppError) {
    assert_eq!(err.code(), "screen_paused");
    assert_eq!(err.effect(), Effect::NotSent);
    assert!(err.nothing_sent());
    assert!(err.retry_after_ms().is_none());
    let step = err.next_step().unwrap_or("");
    assert!(
        step.to_ascii_lowercase().contains("observe"),
        "next step should say to observe: {step}"
    );
}

#[cfg(unix)]
async fn yield_input(engine: &CuaAppEngine, window_id: u64) -> Result<AppReply, AppError> {
    engine
        .call(
            yield_window_ctx(window_id),
            AppMethod::PressKey,
            json!({"key": "a"}),
        )
        .await
}

#[cfg(unix)]
async fn yield_observe(engine: &CuaAppEngine, window_id: u64) -> Result<AppReply, AppError> {
    engine
        .call(
            yield_window_ctx(window_id),
            AppMethod::GetWindowState,
            json!({}),
        )
        .await
}

#[cfg(unix)]
fn note_person(engine: &CuaAppEngine, kind: super::super::input_log::InputKind) {
    let at = now_ms().saturating_add(2_000);
    assert!(
        engine.ingest_person_input(at, at, Some(kind)),
        "the person event was treated as the agent's own input"
    );
}

/// Pointer and keyboard yields, a fresh observation, other windows, and an unknown target.
#[cfg(unix)]
#[tokio::test]
async fn human_input_yields_only_the_driven_window() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                {"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}},
                {"pid": 42, "window_id": 8, "title": "Other", "layer": 0, "bounds": {"x": 40, "y": 40, "width": 320, "height": 240}}
            ]})})
            handled = True
        elif name in ("get_window_state", "get_accessibility_tree"):
            wid = args.get("window_id") or args.get("windowId") or 7
            structured = {
                "pid": 42,
                "window_id": wid,
                "window_title": "Doc",
                "window_bounds": {"x": 0, "y": 0, "w": 400, "h": 300},
                "screenshot_width": 1,
                "screenshot_height": 1,
                "tree_markdown": "- [0] AXWindow Doc",
                "elements_complete": True,
                "snapshot_id": "snap-1",
                "elements": [
                    {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 0, "y": 0, "w": 400, "h": 300}}
                ],
            }
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result(structured)})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "yield-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind window A");
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 8}),
        )
        .await
        .expect("bind window B");

    // No agent input yet: the person event yields every window. A read still runs, and an
    // observation during the yield does not unlock input.
    engine.set_window_yield_now(1_000);
    note_person(&engine, super::super::input_log::InputKind::Pointer);
    assert_yielded(&yield_input(&engine, 7).await.unwrap_err(), 750);
    assert_yielded(&yield_input(&engine, 8).await.unwrap_err(), 750);
    yield_observe(&engine, 7).await.expect("read during yield");
    assert_yielded(&yield_input(&engine, 7).await.unwrap_err(), 750);
    engine.clear_window_yields();

    yield_input(&engine, 7).await.expect("agent starts driving window A");

    // Pointer: refuse for 750 ms, then until a fresh observation, then allow.
    engine.set_window_yield_now(5_000);
    note_person(&engine, super::super::input_log::InputKind::Pointer);
    assert_yielded(&yield_input(&engine, 7).await.unwrap_err(), 750);
    engine.set_window_yield_now(5_100);
    yield_observe(&engine, 7)
        .await
        .expect("observe during the yield");
    assert_yielded(&yield_input(&engine, 7).await.unwrap_err(), 750);
    engine.set_window_yield_now(5_750);
    assert_needs_observe(&yield_input(&engine, 7).await.unwrap_err());
    yield_observe(&engine, 7)
        .await
        .expect("fresh observe of A");
    yield_input(&engine, 7)
        .await
        .expect("input to A after observe");

    // Keyboard: 3_000 ms from the last key.
    engine.set_window_yield_now(10_000);
    note_person(&engine, super::super::input_log::InputKind::Keyboard);
    let first = yield_input(&engine, 7).await.unwrap_err();
    assert_eq!(first.retry_after_ms(), Some(3_000));
    engine.set_window_yield_now(10_400);
    note_person(&engine, super::super::input_log::InputKind::Keyboard);
    let extended = yield_input(&engine, 7).await.unwrap_err();
    assert_eq!(extended.retry_after_ms(), Some(3_000));
    engine.set_window_yield_now(13_399);
    assert_eq!(
        yield_input(&engine, 7).await.unwrap_err().retry_after_ms(),
        Some(1)
    );
    engine.set_window_yield_now(13_400);
    assert_needs_observe(&yield_input(&engine, 7).await.unwrap_err());
    yield_observe(&engine, 7).await.expect("observe after typing");
    yield_input(&engine, 7)
        .await
        .expect("input after the typing settle");

    // While A is yielded, B's input and A's read both proceed.
    engine.set_window_yield_now(20_000);
    note_person(&engine, super::super::input_log::InputKind::Pointer);
    yield_input(&engine, 8)
        .await
        .expect("input to window B during A's yield");
    yield_observe(&engine, 7)
        .await
        .expect("read of A during its yield");
    assert_yielded(&yield_input(&engine, 7).await.unwrap_err(), 750);
    // Launching an app takes focus from every window: it waits for any running yield.
    let launch = engine
        .call(
            yield_window_ctx(8),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.TextEdit"}),
        )
        .await
        .unwrap_err();
    assert_yielded(&launch, 750);
}


/// A helper that reports no notification, whatever happens in the app: a person's click must still
/// lead to a real read before agent input goes on, however young the last tree is.
#[cfg(unix)]
#[tokio::test]
async fn a_quiet_window_a_person_used_is_read_before_input_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"windows": [
                {"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}}
            ]})})
            handled = True
        elif name == "get_window_state":
            state = {"pid": 42, "window_id": 7, "snapshot_id": "snap-1", "ax_revision": "obs.1"}
            if args.get("if_ax_revision") == "obs.1":
                # Answers once the test lets it, so the person can act while it is still working.
                deadline = time.monotonic() + 10
                while not os.path.exists(LOG_PATH + ".go") and time.monotonic() < deadline:
                    time.sleep(0.01)  # discipline-allow: test-fixed-sleep poll interval of a bounded wait for the test's go file
                state.update({"since_status": "no_change", "ax_unchanged": {"basis": "notifications", "tree_age_ms": 5}})
            else:
                state.update({
                    "window_title": "Doc", "window_bounds": {"x": 0, "y": 0, "w": 400, "h": 300},
                    "tree_markdown": "- [0] AXWindow \"Doc\"", "elements_complete": True,
                    "elements": [{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 0, "y": 0, "w": 400, "h": 300}}],
                })
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result(state)})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra).replace(
        r#""since": {"type": "string"},"#,
        r#""since": {"type": "string"}, "if_ax_revision": {"type": "string"},"#,
    );
    let exe = write_fake_mcp_executable(dir.path(), "quiet-driver", &script);
    let launch = DriverLaunch { executable: exe, state_dir: dir.path().join("cua"), helper: None };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::BindApp, json!({"bundle_id": "com.apple.TextEdit", "window_id": 7})),
    )
    .await
    .expect("bind");
    let offered = || {
        std::fs::read_to_string(&log).unwrap().lines().filter(|line| line.contains("obs.1")).count()
    };
    let go = dir.path().join("calls.jsonl.go");
    std::fs::write(&go, "").unwrap();
    let observe = async |args: Value| {
        engine.call(yield_window_ctx(7), AppMethod::GetAccessibilityTree, args).await.expect("read").value
    };
    let delta = async |base: &Value| {
        observe(json!({"mode": "diff", "deltaOnly": true, "baseObservationId": base["observationId"]})).await
    };
    engine.set_window_yield_now(1_000);
    let first = observe(json!({})).await;
    assert_eq!(first["axRevision"], "obs.1", "{first}");
    let quiet = delta(&first).await;
    assert_eq!((&quiet["basis"], &quiet["unchanged"]), (&json!("notifications"), &json!(true)), "{quiet}");
    assert_eq!(offered(), 1);

    // Agent input: the next read is a real one, and carries a revision again.
    yield_input(&engine, 7).await.expect("agent input");
    let after = delta(&quiet).await;
    assert_eq!((&after["basis"], &after["axRevision"]), (&json!("tree"), &json!("obs.1")), "{after}");
    assert_eq!(offered(), 1, "no revision is offered after input");
    let asked = std::fs::read_to_string(&log).unwrap();
    let last = asked.lines().rfind(|line| line.contains("get_window_state")).unwrap();
    assert!(last.contains(r#""if_ax_revision": "none""#), "a read after input asks for a new revision: {last}");

    // A person clicks. During the yield and after it, a revision is not offered.
    engine.set_window_yield_now(5_000);
    note_person(&engine, super::super::input_log::InputKind::Pointer);
    let during = delta(&after).await;
    assert_eq!(during["basis"], "tree");
    engine.set_window_yield_now(5_750);
    assert_needs_observe(&yield_input(&engine, 7).await.unwrap_err());
    let read = delta(&during).await;
    assert_eq!(read["basis"], "tree", "{read}");
    assert_eq!(offered(), 1, "a used window is read");
    yield_input(&engine, 7).await.expect("input after a real read");

    // The person clicks while the helper is answering: the quiet answer is dropped for a read.
    let base = delta(&read).await;
    std::fs::remove_file(&go).unwrap();
    let (late, ()) = tokio::join!(delta(&base), async {
        tokio::time::timeout(Duration::from_secs(10), async {
            while offered() < 2 {
                // discipline-allow: test-fixed-sleep poll interval of a bounded wait for the driver's log line
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the helper is asked");
        note_person(&engine, super::super::input_log::InputKind::Pointer);
        std::fs::write(&go, "").unwrap();
    });
    assert_eq!(offered(), 2);
    assert_eq!(late["basis"], "tree", "{late}");
    engine.set_window_yield_now(6_500);
    assert_needs_observe(&yield_input(&engine, 7).await.unwrap_err());
}
