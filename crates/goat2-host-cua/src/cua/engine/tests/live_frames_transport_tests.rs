/// N5 x N8 merge: with `CursorHub` attached, the live preview target must still follow the window
/// the agent acts in.
#[cfg(unix)]
#[tokio::test]
async fn live_frames_input_promotes_bound_window_when_cursor_hub_wired() {
    use super::super::live_frames::{PreviewFrameWatch, ViewerAsk};
    let extra = r#"
        if name == "list_windows":
            reply_ok(req_id, {
                "windows": [
                    {"pid": 42, "window_id": 7, "title": "Window A", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}, "is_on_screen": True},
                    {"pid": 42, "window_id": 8, "title": "Window B", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {"x": 20, "y": 20, "width": 400, "height": 300}, "is_on_screen": True}
                ], "count": 2, "authoritative_window_ids": [7, 8]
            }); handled = True
"#;
    let rig = DriverRig::helper(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let hub = crate::cursor::CursorHub::new();
    CuaAppEngine::attach_cursor_hub(&rig.engine, &hub, hub.phases());

    wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 8}),
        ),
    )
    .await
    .expect("bind B");
    rig.engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind A");

    let watch = PreviewFrameWatch {
        thread_id: startup_ctx().thread,
        bundle_id: Some("com.apple.TextEdit".into()),
        target: Some("TextEdit".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    assert_eq!(
        rig.engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(7)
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
    let _ = rig
        .engine
        .call(click_ctx, AppMethod::Click, json!({"x": 5, "y": 5}))
        .await;
    assert_eq!(
        rig.engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(8)
    );
}

/// N5 x N8 merge: a screenshot whose reply names another window retires the binding and drops the live target.
#[cfg(unix)]
#[tokio::test]
async fn live_frames_capture_eviction_drops_the_live_target() {
    use super::super::live_frames::{PreviewFrameWatch, ViewerAsk};
    let extra = r#"
        if name == "list_windows":
            reply_ok(req_id, {"windows": [{"pid": 42, "window_id": 7, "title": "Window A", "app_name": "TextEdit", "bundle_id": "com.apple.TextEdit", "bounds": {"x": 0, "y": 0, "width": 400, "height": 300}, "is_on_screen": True}], "count": 1, "authoritative_window_ids": [7]}); handled = True
        elif name == "get_window_state":
            reply_win(req_id, title="Other", wid=8, bounds={"x": 0, "y": 0, "w": 400, "h": 300}, elems=[]); handled = True
"#;
    let rig = DriverRig::plain(extra, desk_with(Some(AppAnswer::AlwaysAllow)));
    let hub = crate::cursor::CursorHub::new();
    CuaAppEngine::attach_cursor_hub(&rig.engine, &hub, hub.phases());
    bind_textedit(&rig.engine, &rig.log).await;

    let watch = PreviewFrameWatch {
        thread_id: startup_ctx().thread,
        bundle_id: Some("com.apple.TextEdit".into()),
        target: Some("TextEdit".into()),
        ask: ViewerAsk::clamped(Some(480), Some(500)),
    };
    assert_eq!(
        rig.engine.resolve_live_target(&watch).map(|t| t.window_id),
        Some(7)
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
    assert_eq!(
        rig.engine
            .call(shot_ctx, AppMethod::Screenshot, json!({}))
            .await
            .unwrap_err()
            .code(),
        "stale_reference"
    );
    assert_eq!(
        rig.engine.resolve_live_target(&watch).map(|t| t.window_id),
        None
    );
}

#[cfg(unix)]
#[tokio::test]
async fn embedded_daemon_default_transport_cursor_frames_forgets_and_monotonic_turn_ended() {
    let extra = r#"
        if name == "get_window_state":
            reply_win(req_id, bounds={"x": 100, "y": 200, "width": 400, "height": 300}, snap="snap-emb-1",
                md='- [0] AXWindow "Doc"\n  - [1] AXButton "Go"',
                elems=[
                    {"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {"x": 100, "y": 200, "w": 400, "h": 300}},
                    {"element_index": 1, "element_token": "t1", "parent_index": 0, "role": "AXButton", "label": "Go", "frame": {"x": 150, "y": 250, "w": 80, "h": 30}}
                ]); handled = True
"#;
    let rig = DriverRig::bound(extra).await;
    assert_eq!(
        rig.engine
            .inner
            .lock()
            .await
            .driver
            .as_ref()
            .unwrap()
            .transport(),
        DriverTransport::EmbeddedDaemon
    );

    let obs = rig
        .engine
        .call(bound_ctx(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    rig.engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"elementRef": elem_ref(&obs, 1)}),
        )
        .await
        .expect("click");

    rig.engine
        .on_turn_ended("thread-a:subagent:s1", 1, TurnEndReason::SubagentStop)
        .await;
    assert!(rig.engine.inner.lock().await.driver.is_some());

    rig.engine
        .on_turn_ended("thread-a", 5, TurnEndReason::Stop)
        .await;
    rig.engine
        .on_turn_ended("thread-a", 4, TurnEndReason::Interrupt)
        .await;
    rig.engine
        .on_turn_ended("thread-a", 5, TurnEndReason::Interrupt)
        .await;

    let events = read_jsonl(&rig.log);
    let cursor_frames: Vec<&Value> = events
        .iter()
        .filter(|e| e["daemon_method"] == "host_cursor_frame")
        .collect();
    assert!(cursor_frames.len() >= 2, "{cursor_frames:?}");
    let expected_epoch = rig.engine.cursor_emitter.lock().await.epoch();
    assert_eq!(
        (
            &cursor_frames[0]["args"]["epoch"],
            &cursor_frames[0]["args"]["generation"],
            &cursor_frames[0]["args"]["pressed"]
        ),
        (&json!(expected_epoch), &json!(1), &json!(true))
    );
    assert_eq!(
        (
            &cursor_frames[1]["args"]["generation"],
            &cursor_frames[1]["args"]["pressed"]
        ),
        (&json!(2), &json!(false))
    );

    let turn_ends: Vec<&Value> = events
        .iter()
        .filter(|e| e["daemon_method"] == "turn_ended")
        .collect();
    assert_eq!(turn_ends.len(), 2, "{turn_ends:?}");
    assert_eq!(
        (
            &turn_ends[0]["args"]["session_id"],
            &turn_ends[0]["args"]["reason"]
        ),
        (&json!("thread-a:subagent:s1"), &json!("subagent_stop"))
    );
    assert_eq!(
        (
            &turn_ends[1]["args"]["session_id"],
            &turn_ends[1]["args"]["turn_id"],
            &turn_ends[1]["args"]["reason"]
        ),
        (&json!("thread-a"), &json!("turn-5"), &json!("stop"))
    );
    assert!(
        events
            .iter()
            .any(|e| e["daemon_method"] == "host_cursor_forget")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn on_turn_ended_escalates_to_process_kill_when_daemon_wedges_past_timeout() {
    let dir = tempfile::Builder::new()
        .prefix("cua-turn-wedge-")
        .tempdir_in("/tmp")
        .unwrap();
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, socket, sys, time
sock_path = sys.argv[sys.argv.index("--socket") + 1]
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM); srv.bind(sock_path); srv.listen(16)
while True:
    conn, _ = srv.accept()
    with conn:
        data = b""
        while b"\n" not in data:
            chunk = conn.recv(65536)
            if not chunk: break
            data += chunk
        if not data: continue
        req = json.loads(data.decode("utf-8").strip()); m = req.get("method")
        if m == "metadata":
            conn.sendall((json.dumps({{"ok": True, "result": {{"driver_version": {ver:?}, "embedded": True, "pid": os.getpid()}}}}) + "\n").encode())
        elif m == "call":
            st = {{"apps": [{{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}}]}} if req.get("name") == "list_apps" else {{"session": "goat-host", "enabled": True}}
            conn.sendall((json.dumps({{"ok": True, "result": {{"content": [{{"type": "text", "text": "ok"}}], "structuredContent": st, "isError": False}}}}) + "\n").encode())
        elif m == "turn_ended":
            time.sleep(10)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
"#,
        ver = super::super::pin::DRIVER_VERSION
    );
    let launch = DriverLaunch {
        executable: write_fake_mcp_executable(dir.path(), "wedged-turn-end", &script),
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch), None, desk_with(Some(AppAnswer::AlwaysAllow)));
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
        .unwrap()
        .pid()
        .unwrap();
    engine.on_turn_ended("t", 1, TurnEndReason::Interrupt).await;
    assert!(engine.inner.lock().await.driver.is_none());

    let mut exited = false;
    for _ in 0..40 {
        if unsafe { libc::kill(pid as i32, 0) != 0 } {
            exited = true;
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(exited, "wedged daemon pid {pid} must be terminated");
}

#[cfg(unix)]
#[tokio::test]
async fn timeout_suspect_recycles_connection_without_replaying_mutations() {
    let rig = DriverRig::bound_with(|dir| {
        format!(
            r#"
        if name == "press_key":
            open({received:?}, "w").write(str(os.getpid()))
            time.sleep(120)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            handled = True
"#,
            received = dir.join("calls.mutation-received").display().to_string(),
        )
    })
    .await;
    let received = rig.dir.path().join("calls.mutation-received");
    let (gen1, pid1) = {
        let inner = rig.engine.inner.lock().await;
        (inner.generation, inner.driver.as_ref().unwrap().pid())
    };

    let mut slow_ctx = bound_ctx();
    slow_ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let call = rig
        .engine
        .call(slow_ctx, AppMethod::PressKey, json!({"key": "a"}));
    tokio::pin!(call);
    let marker_wait = tokio::time::timeout(Duration::from_secs(10), async {
        while !received.exists() {
            // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });
    tokio::select! {
        biased;
        result = &mut call => panic!("press_key ended before marker: {}", result.is_ok()),
        seen = marker_wait => seen.expect("driver did not receive press_key"),
    }
    let err = call.await.expect_err("times out");
    assert_eq!(
        (err.code(), err.effect()),
        ("unknown_outcome", Effect::Unknown)
    );
    assert!(rig.engine.inner.lock().await.timeout_suspect);

    rig.engine
        .call(startup_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("list_apps after recycle");
    let (gen2, pid2, suspect_after) = {
        let inner = rig.engine.inner.lock().await;
        (
            inner.generation,
            inner.driver.as_ref().unwrap().pid(),
            inner.timeout_suspect,
        )
    };
    assert_eq!(gen2, gen1 + 1);
    assert_ne!(pid2, pid1);
    assert!(!suspect_after);
    assert_eq!(rig.engine.cursor_emitter.lock().await.epoch(), gen2 + 1);

    let old_pid = pid1.unwrap() as i32;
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
    assert_eq!(
        read_jsonl(&rig.log)
            .iter()
            .filter(|e| e["tool"] == "press_key")
            .count(),
        1
    );
}

#[cfg(unix)]
#[tokio::test]
async fn zero_rt_crash_loop_breaker_and_respawn_cap_preserve_pause() {
    let dir = tempfile::Builder::new()
        .prefix("cua-crashloop-")
        .tempdir_in("/tmp")
        .unwrap();
    let launch = DriverLaunch {
        executable: write_fake_mcp_executable(
            dir.path(),
            "crash-immediately",
            "#!/bin/sh\nexit 1\n",
        ),
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let engine = CuaAppEngine::new(Some(launch), None, desk_with(Some(AppAnswer::AlwaysAllow)));
    *engine.crash_loop_cooldown_override.write().unwrap() = Some(Duration::from_millis(120));

    for expected in [
        "computer_use_unavailable",
        "computer_use_unavailable",
        "computer_use_crash_loop",
        "computer_use_crash_loop",
    ] {
        let e = engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err();
        assert_eq!(e.code(), expected);
        assert!(e.nothing_sent());
    }

    engine.pause().hold_for_person(now_ms());
    assert!(engine.pause().is_paused());
    engine.record_driver_drop().await;
    assert!(engine.pause().is_paused());
    engine.pause().resume(now_ms());

    // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
    tokio::time::sleep(Duration::from_millis(150)).await;
    *engine.respawn_cap_override.write().unwrap() = Some((1, Duration::from_secs(60)));
    assert_eq!(
        engine
            .call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
            .unwrap_err()
            .code(),
        "computer_use_crash_loop"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn startup_timeout_reports_exact_phase_endpoint_ready_and_metadata() {
    let dir = tempfile::Builder::new()
        .prefix("cua-phase-")
        .tempdir_in("/tmp")
        .unwrap();
    let _start_timeout = crate::cua::driver::override_daemon_start_timeout_for_current_thread(
        Duration::from_secs(60),
    );

    let cases = [
        (
            "slow-endpoint",
            "cua1",
            "slow-endpoint.started",
            DriverStartupPhase::EndpointReady,
            "endpoint_ready",
            r#"#!/usr/bin/env python3
import select, sys
open(MARKER, "w").write("started")
select.select([sys.stdin], [], [], 60)
"#,
        ),
        (
            "slow-meta",
            "cua2",
            "slow-meta.bound",
            DriverStartupPhase::Metadata,
            "metadata",
            r#"#!/usr/bin/env python3
import select, socket, sys
srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
srv.bind(sys.argv[sys.argv.index("--socket") + 1]); srv.listen(4)
open(MARKER, "w").write("bound")
select.select([sys.stdin], [], [], 60)
"#,
        ),
    ];

    for (name, state, marker_name, expected_phase, needle, tmpl) in cases {
        let marker = dir.path().join(marker_name);
        let script = tmpl.replace("MARKER", &format!("{:?}", marker.display().to_string()));
        let launch = DriverLaunch {
            executable: write_fake_mcp_executable(dir.path(), name, &script),
            state_dir: dir.path().join(state),
            helper: None,
        };
        let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));
        let trigger = Arc::new(tokio::sync::Notify::new());
        *engine.startup_deadline_trigger.write().unwrap() = Some(trigger.clone());
        let mut c = startup_ctx();
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(3600);
        let call = engine.call(c, AppMethod::ListApps, json!({}));
        tokio::pin!(call);
        let ready = tokio::time::timeout(Duration::from_secs(30), async {
            while !(marker.exists() && engine.last_startup_phase() == expected_phase) {
                // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        tokio::select! {
            biased;
            res = &mut call => panic!("startup ended early (ok: {}) for {name}", res.is_ok()),
            seen = ready => seen.expect("fake driver did not reach phase"),
        }
        trigger.notify_one();
        let err = call.await.unwrap_err();
        assert_eq!(engine.last_startup_phase(), expected_phase);
        assert!(
            err.message().contains(needle),
            "unexpected message: {}",
            err.message()
        );
    }
}
