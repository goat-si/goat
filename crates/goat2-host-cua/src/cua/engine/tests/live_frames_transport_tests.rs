/// N5 x N8 merge: with `CursorHub` attached (as the host always does), the native overlay is
/// driven by the hub and the input path skips its own overlay show; the live preview target
/// must still follow the window the agent acts in.
#[cfg(unix)]
#[tokio::test]
async fn live_frames_input_promotes_bound_window_when_cursor_hub_wired() {
    use super::super::live_frames::{PreviewFrameWatch, ViewerAsk};

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [{"type": "text", "text": "windows"}],
                "structuredContent": {
                    "windows": [
                        {"pid": 42, "window_id": 7, "title": "Window A", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}, "is_on_screen": True},
                        {"pid": 42, "window_id": 8, "title": "Window B", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {"x": 20, "y": 20, "width": 400, "height": 300}, "is_on_screen": True}
                    ],
                    "count": 2,
                    "authoritative_window_ids": [7, 8]
                },
                "isError": False
            }})
            handled = True
"#;
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "input-promote-hub", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.path().join("cua"))),
        None,
        desk,
    ));
    let hub = crate::cursor::CursorHub::new();
    CuaAppEngine::attach_cursor_hub(&engine, &hub, hub.phases());

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 8}),
        ),
    )
    .await
    .expect("bind window B");
    engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind window A");

    let watch = PreviewFrameWatch {
        thread_id: startup_ctx().thread,
        bundle_id: Some("com.apple.TextEdit".into()),
        target: Some("TextEdit".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    assert_eq!(
        engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(7),
        "window A must be selected after binding B then A"
    );

    let click_ctx = startup_ctx_from(ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 8,
        }),
        Some(
            json!({"id": "win-b", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
        ),
    ));
    let _ = engine
        .call(click_ctx, AppMethod::Click, json!({"x": 5, "y": 5}))
        .await;
    assert_eq!(
        engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(8),
        "an input in window B must promote it as the live preview target with the cursor hub wired"
    );
}

/// N5 x N8 merge: a screenshot whose reply names another window retires the binding (N5
/// also unbinds its overlay aliases there); the live preview must drop that window too (N8).
#[cfg(unix)]
#[tokio::test]
async fn live_frames_capture_eviction_drops_the_live_target() {
    use super::super::live_frames::{PreviewFrameWatch, ViewerAsk};

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "list_windows":
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [{"type": "text", "text": "windows"}],
                "structuredContent": {
                    "windows": [
                        {"pid": 42, "window_id": 7, "title": "Window A", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}, "is_on_screen": True}
                    ],
                    "count": 1,
                    "authoritative_window_ids": [7]
                },
                "isError": False
            }})
            handled = True
        elif name == "get_window_state":
            send({"jsonrpc": "2.0", "id": req_id, "result": {
                "content": [{"type": "text", "text": "window"}],
                "structuredContent": {
                    "pid": 42,
                    "window_id": 8,
                    "window_title": "Other",
                    "window_bounds": {"x": 0, "y": 0, "w": 400, "h": 300},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Other\"",
                    "elements_complete": True,
                    "snapshot_id": "snap-1",
                    "elements": []
                },
                "isError": False
            }})
            handled = True
"#;
    // A plain driver (no helper overlay channel), so the capture's cursor hide needs no ack.
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "capture-evict-live", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
    let hub = crate::cursor::CursorHub::new();
    CuaAppEngine::attach_cursor_hub(&engine, &hub, hub.phases());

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
    let watch = PreviewFrameWatch {
        thread_id: startup_ctx().thread,
        bundle_id: Some("com.apple.TextEdit".into()),
        target: Some("TextEdit".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    assert_eq!(
        engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(7),
        "the bound window is the live target"
    );

    let shot_ctx = startup_ctx_from(ctx(
        Some(AppBinding {
            pid: 42,
            window_id: 7,
        }),
        Some(
            json!({"id": "win-a", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
        ),
    ));
    let err = engine
        .call(shot_ctx, AppMethod::Screenshot, json!({}))
        .await
        .expect_err("a reply naming another window must refuse the screenshot");
    assert_eq!(err.code(), "stale_reference");
    assert_eq!(
        engine.resolve_live_target(&watch).map(|t| t.window_id),
        None,
        "a retired binding must leave the live preview"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn embedded_daemon_default_transport_cursor_frames_forgets_and_monotonic_turn_ended() {
    let dir = tempfile::Builder::new()
        .prefix("cua-emb-e2e-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "get_window_state":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({
                "pid": 42,
                "window_id": 7,
                "window_title": "Doc",
                "window_bounds": {"x": 100, "y": 200, "width": 400, "height": 300},
                "tree_markdown": "- [0] AXWindow \"Doc\"\n  - [1] AXButton \"Go\"",
                "elements_complete": True,
                "snapshot_id": "snap-emb-1",
                "elements": [
                    {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 100, "y": 200, "w": 400, "h": 300}},
                    {"element_index": 1, "element_token": "t1", "parent_index": 0, "role": "AXButton", "label": "Go", "frame": {"x": 150, "y": 250, "w": 80, "h": 30}}
                ]
            })})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "emb-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    assert_eq!(launch.default_transport(), DriverTransport::EmbeddedDaemon);
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");
    {
        let inner = engine.inner.lock().await;
        assert_eq!(
            inner.driver.as_ref().expect("driver").transport(),
            DriverTransport::EmbeddedDaemon
        );
    }

    let obs = engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let btn_ref = obs.value["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["index"] == 1)
        .unwrap()["ref"]
        .clone();
    engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": btn_ref}),
        )
        .await
        .expect("click");

    // Subagent stop with distinct key must NOT clobber parent rank or tear down driver.
    engine
        .on_turn_ended("thread-a:subagent:s1", 1, TurnEndReason::SubagentStop)
        .await;
    assert!(engine.inner.lock().await.driver.is_some());

    // Monotonic parent turn_ended: rank 5 runs; stale rank 4 and duplicate rank 5 are ignored.
    engine
        .on_turn_ended("thread-a", 5, TurnEndReason::Stop)
        .await;
    engine
        .on_turn_ended("thread-a", 4, TurnEndReason::Interrupt)
        .await;
    engine
        .on_turn_ended("thread-a", 5, TurnEndReason::Interrupt)
        .await;

    let events: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let cursor_frames: Vec<&Value> = events
        .iter()
        .filter(|e| e.get("daemon_method").and_then(Value::as_str) == Some("host_cursor_frame"))
        .collect();
    assert!(
        cursor_frames.len() >= 2,
        "expected acting + resting host_cursor_frame events, got {cursor_frames:?}"
    );
    let expected_epoch = engine.cursor_emitter.lock().await.epoch();
    assert_eq!(cursor_frames[0]["args"]["epoch"], expected_epoch);
    assert_eq!(cursor_frames[0]["args"]["generation"], 1);
    assert_eq!(cursor_frames[0]["args"]["pressed"], true);
    assert_eq!(cursor_frames[1]["args"]["generation"], 2);
    assert_eq!(cursor_frames[1]["args"]["pressed"], false);

    let turn_ends: Vec<&Value> = events
        .iter()
        .filter(|e| e.get("daemon_method").and_then(Value::as_str) == Some("turn_ended"))
        .collect();
    assert_eq!(
        turn_ends.len(),
        2,
        "only subagent(1) and parent(5) should fire: {turn_ends:?}"
    );
    assert_eq!(turn_ends[0]["args"]["session_id"], "thread-a:subagent:s1");
    assert_eq!(turn_ends[0]["args"]["reason"], "subagent_stop");
    assert_eq!(turn_ends[1]["args"]["session_id"], "thread-a");
    assert_eq!(turn_ends[1]["args"]["turn_id"], "turn-5");
    assert_eq!(turn_ends[1]["args"]["reason"], "stop");

    let forgets: Vec<&Value> = events
        .iter()
        .filter(|e| e.get("daemon_method").and_then(Value::as_str) == Some("host_cursor_forget"))
        .collect();
    assert!(
        !forgets.is_empty(),
        "on_turn_ended must forget active host cursors"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn on_turn_ended_escalates_to_process_kill_when_daemon_wedges_past_timeout() {
    let dir = tempfile::Builder::new()
        .prefix("cua-turn-wedge-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, socket, sys, threading, time
sock_path = sys.argv[sys.argv.index("--socket") + 1]
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(16)
while True:
    conn, _ = srv.accept()
    with conn:
        data = b""
        while b"\n" not in data:
            chunk = conn.recv(65536)
            if not chunk:
                break
            data += chunk
        if not data:
            continue
        req = json.loads(data.decode("utf-8").strip())
        m = req.get("method")
        if m == "metadata":
            resp = {{"ok": True, "result": {{"driver_version": {ver:?}, "embedded": True, "pid": os.getpid()}}}}
            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
        elif m == "call":
            name = req.get("name")
            if name == "list_apps":
                st = {{"apps": [{{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}}]}}
            elif name == "list_windows":
                st = {{"windows": [{{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}]}}
            elif name == "set_agent_cursor_enabled":
                st = {{"session": "goat-host", "enabled": True}}
            else:
                st = {{}}
            resp = {{"ok": True, "result": {{"content": [{{"type": "text", "text": "ok"}}], "structuredContent": st, "isError": False}}}}
            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
        elif m == "turn_ended":
            time.sleep(10)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
"#,
        ver = super::super::pin::DRIVER_VERSION
    );
    let exe = write_fake_mcp_executable(dir.path(), "wedged-turn-end", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);
    *engine.turn_ended_timeout_override.write().unwrap() = Some(Duration::from_millis(150));

    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("list_apps");
    let pid = engine
        .inner
        .lock()
        .await
        .driver
        .as_ref()
        .expect("running")
        .pid()
        .expect("pid");

    engine.on_turn_ended("t", 1, TurnEndReason::Interrupt).await;

    assert!(
        engine.inner.lock().await.driver.is_none(),
        "wedged daemon must be killed and evicted on turn_ended timeout"
    );
    // Verify process is dead.
    let mut exited = false;
    for _ in 0..40 {
        let alive = unsafe { libc::kill(pid as i32, 0) == 0 };
        if !alive {
            exited = true;
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let _ = log;
    assert!(exited, "wedged daemon pid {pid} must be terminated");
}

#[cfg(unix)]
#[tokio::test]
async fn timeout_suspect_recycles_connection_without_replaying_mutations() {
    let dir = tempfile::Builder::new()
        .prefix("cua-timeout-rec-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    // The slow mutation is press_key: it reaches the driver on every OS, while a pixel click
    // off macOS is refused (stale_reference, nothing sent) without a screenshot basis. The
    // driver proves it received the key, then never answers, so only the call deadline can
    // end the call, however loaded the machine is. The recycle below kills this driver.
    let received = log.with_extension("mutation-received");
    let extra = format!(
        r#"
        if name == "press_key":
            with open({received:?}, "w") as marker:
                marker.write(str(os.getpid()))
            time.sleep(120)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            handled = True
"#,
        received = received.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "timeout-rec-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind");
    let (gen1, pid1) = {
        let inner = engine.inner.lock().await;
        (inner.generation, inner.driver.as_ref().unwrap().pid())
    };

    // Order marker before deadline: the marker wait is bounded at 10 s and runs while the
    // call is pending; the call deadline (20 s) can only expire after the marker was seen.
    let mut slow_ctx = bound_ctx();
    slow_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let call = engine.call(slow_ctx, AppMethod::PressKey, json!({"key": "a"}));
    tokio::pin!(call);
    let marker_wait = tokio::time::timeout(Duration::from_secs(10), async {
        while !received.exists() {
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    tokio::select! {
        biased;
        result = &mut call => panic!(
            "press_key ended (ok: {}) before the driver proved it received it",
            result.is_ok()
        ),
        seen = marker_wait => seen.expect("driver did not receive press_key within 10 s"),
    }
    let err = call.await.expect_err("unanswered press_key must time out");
    assert_eq!(err.code(), "unknown_outcome");
    assert_eq!(err.effect(), Effect::Unknown);
    assert!(
        engine.inner.lock().await.timeout_suspect,
        "timeout must mark connection timeout_suspect"
    );

    // Next call must recycle the driver connection and never replay the timed-out press_key.
    engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("list_apps after recycle");
    let (gen2, pid2, suspect_after) = {
        let inner = engine.inner.lock().await;
        (
            inner.generation,
            inner.driver.as_ref().unwrap().pid(),
            inner.timeout_suspect,
        )
    };
    assert_eq!(gen2, gen1 + 1, "generation must bump on timeout recycle");
    assert_ne!(pid2, pid1, "driver process must be replaced");
    assert!(!suspect_after);
    assert_eq!(
        engine.cursor_emitter.lock().await.epoch(),
        gen2 + 1,
        "cursor emitter epoch must advance on reconnect"
    );

    // The recycled driver was still blocked in press_key; the recycle must have stopped it.
    let old_pid = pid1.expect("first driver pid") as i32;
    let old_gone = tokio::time::timeout(Duration::from_secs(10), async {
        while unsafe { libc::kill(old_pid, 0) == 0 } {
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        old_gone.is_ok(),
        "recycled driver pid {old_pid} must be stopped"
    );

    let press_count = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .filter(|l| {
            serde_json::from_str::<Value>(l)
                .ok()
                .and_then(|v| v.get("tool").and_then(Value::as_str).map(str::to_owned))
                .as_deref()
                == Some("press_key")
        })
        .count();
    assert_eq!(press_count, 1, "timed-out mutation must NEVER be replayed");
}

#[cfg(unix)]
#[tokio::test]
async fn zero_rt_crash_loop_breaker_and_respawn_cap_preserve_pause() {
    let dir = tempfile::Builder::new()
        .prefix("cua-crashloop-")
        .tempdir_in("/tmp")
        .unwrap();
    let exe = write_fake_mcp_executable(dir.path(), "crash-immediately", "#!/bin/sh\nexit 1\n");
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch), None, desk);
    *engine.crash_loop_cooldown_override.write().unwrap() = Some(Duration::from_millis(120));

    // 3 consecutive crashes with 0 answered calls open the breaker.
    let e1 = engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(e1.code(), "computer_use_unavailable");
    let e2 = engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(e2.code(), "computer_use_unavailable");
    let e3 = engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(e3.code(), "computer_use_crash_loop");
    assert!(e3.nothing_sent());

    // Immediate retry while breaker is open stays fail-closed without spawning.
    let e4 = engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(e4.code(), "computer_use_crash_loop");

    // User pause state must remain intact across driver drop/recovery.
    let now = now_ms();
    engine.pause().human_input(now, &[(now, None)]);
    assert!(engine.pause().is_paused());
    engine.record_driver_drop().await;
    assert!(
        engine.pause().is_paused(),
        "user pause must survive driver drop/recovery"
    );
    engine.pause().resume(now_ms());

    // Wait for cooldown and verify bounded respawn cap trips breaker.
    // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
    tokio::time::sleep(Duration::from_millis(150)).await;
    *engine.respawn_cap_override.write().unwrap() = Some((1, Duration::from_secs(60)));
    let cap_err = engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .unwrap_err();
    assert_eq!(cap_err.code(), "computer_use_crash_loop");
}

#[cfg(unix)]
#[tokio::test]
async fn startup_timeout_reports_exact_phase_endpoint_ready_and_metadata() {
    let dir = tempfile::Builder::new()
        .prefix("cua-phase-")
        .tempdir_in("/tmp")
        .unwrap();
    // Each fake driver proves it reached its phase with a marker file, then blocks on stdin
    // (it exits when the engine drops it; kill_on_drop also stops it) and never advances.
    // The call starts with no live deadline: the engine's startup deadline is replaced by a
    // test trigger (`startup_deadline_trigger`) and the context deadline is an hour away. The
    // test waits in real time, bounded and while the call is pending, for the marker and for
    // the engine to report the intended phase, and only then fires the deadline. The
    // phase-naming timeout message proves the call-deadline path ran: a handshake timeout
    // would say the driver did not start. The handshake limit is raised from 10 s to 60 s for
    // this thread (guard restores it), above the 30 s readiness bound, so a slow fake under
    // load is never cut off by it before it proves readiness.
    const READY_BOUND: Duration = Duration::from_secs(30);
    const NO_LIVE_DEADLINE: Duration = Duration::from_secs(3600);
    let _start_timeout = crate::cua::driver::override_daemon_start_timeout_for_current_thread(
        Duration::from_secs(60),
    );

    // Phase 1: spawned, never binds its socket -> endpoint_ready timeout.
    let started = dir.path().join("slow-endpoint.started");
    let slow_endpoint = write_fake_mcp_executable(
        dir.path(),
        "slow-endpoint",
        &format!(
            r#"#!/usr/bin/env python3
import select, sys
with open({started:?}, "w") as marker:
    marker.write("started")
select.select([sys.stdin], [], [], 60)
"#,
            started = started.display().to_string(),
        ),
    );
    let engine1 = CuaAppEngine::new(
        Some(DriverLaunch {
            executable: slow_endpoint,
            state_dir: dir.path().join("cua1"),
            helper: None,
        }),
        None,
        Arc::new(Desk::default()),
    );
    let trigger1 = Arc::new(tokio::sync::Notify::new());
    *engine1.startup_deadline_trigger.write().unwrap() = Some(trigger1.clone());
    let mut c1 = startup_ctx();
    c1.deadline = tokio::time::Instant::now() + NO_LIVE_DEADLINE;
    let call1 = engine1.call(c1, AppMethod::ListApps, json!({}));
    tokio::pin!(call1);
    let ready1 = tokio::time::timeout(READY_BOUND, async {
        while !(started.exists()
            && engine1.last_startup_phase() == DriverStartupPhase::EndpointReady)
        {
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    tokio::select! {
        biased;
        result = &mut call1 => panic!(
            "startup ended (ok: {}) before the driver proved endpoint_ready",
            result.is_ok()
        ),
        seen = ready1 => seen.expect("fake driver did not start within the readiness bound"),
    }
    trigger1.notify_one();
    let err1 = call1.await.unwrap_err();
    assert_eq!(
        engine1.last_startup_phase(),
        DriverStartupPhase::EndpointReady
    );
    assert!(
        err1.message().contains("endpoint_ready"),
        "unexpected message: {}",
        err1.message()
    );

    // Phase 2: binds its socket, never answers metadata -> metadata timeout.
    let bound = dir.path().join("slow-meta.bound");
    let slow_meta = write_fake_mcp_executable(
        dir.path(),
        "slow-meta",
        &format!(
            r#"#!/usr/bin/env python3
import select, socket, sys
sock_path = sys.argv[sys.argv.index("--socket") + 1]
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sock_path)
srv.listen(4)
with open({bound:?}, "w") as marker:
    marker.write("bound")
select.select([sys.stdin], [], [], 60)
"#,
            bound = bound.display().to_string(),
        ),
    );
    let engine2 = CuaAppEngine::new(
        Some(DriverLaunch {
            executable: slow_meta,
            state_dir: dir.path().join("cua2"),
            helper: None,
        }),
        None,
        Arc::new(Desk::default()),
    );
    let trigger2 = Arc::new(tokio::sync::Notify::new());
    *engine2.startup_deadline_trigger.write().unwrap() = Some(trigger2.clone());
    let mut c2 = startup_ctx();
    c2.deadline = tokio::time::Instant::now() + NO_LIVE_DEADLINE;
    let call2 = engine2.call(c2, AppMethod::ListApps, json!({}));
    tokio::pin!(call2);
    let ready2 = tokio::time::timeout(READY_BOUND, async {
        while !(bound.exists() && engine2.last_startup_phase() == DriverStartupPhase::Metadata) {
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    tokio::select! {
        biased;
        result = &mut call2 => panic!(
            "startup ended (ok: {}) before the driver proved its socket was bound",
            result.is_ok()
        ),
        seen = ready2 => seen.expect("fake driver did not bind within the readiness bound"),
    }
    trigger2.notify_one();
    let err2 = call2.await.unwrap_err();
    assert_eq!(engine2.last_startup_phase(), DriverStartupPhase::Metadata);
    assert!(
        err2.message().contains("metadata"),
        "unexpected message: {}",
        err2.message()
    );
}
