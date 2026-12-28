/// A screenshot through the engine: the picture travels beside the value as an AppImage
/// whose ref is the value's imageRef. Needs Screen Recording for the app running the test as
/// well (an agent shell usually has none: the driver then answers that neither tree nor
/// screenshot succeeded).
#[tokio::test]
#[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER, Accessibility and Screen Recording for the launching app"]
async fn textedit_screenshot_through_the_engine() {
    let state = tempfile::tempdir().unwrap();
    let launch = DriverLaunch::from_env(state.path().join("cua")).expect("GOAT2_CUA_DRIVER");
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    let textedit_pids = |value: &Value| -> BTreeSet<u64> {
        value["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|a| a["bundle_id"] == "com.apple.TextEdit")
            .filter_map(|a| a["pid"].as_u64())
            .collect()
    };
    let list_apps = || engine.call(ctx(None, None), AppMethod::ListApps, json!({}));
    let before = textedit_pids(&list_apps().await.expect("list_apps").value);
    std::process::Command::new("open")
        .args(["-n", "-a", "TextEdit"])
        .status()
        .unwrap();
    // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
    tokio::time::sleep(Duration::from_secs(2)).await;
    // The process this test opened (TextEdit lists under its localized name; other
    // instances are left alone).
    let pid = *textedit_pids(&list_apps().await.expect("list_apps").value)
        .difference(&before)
        .next()
        .expect("the TextEdit this test opened");
    let windows = engine
        .call(ctx(None, None), AppMethod::ListWindows, json!({}))
        .await
        .expect("list_windows");
    let window_id = windows.value["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["pid"].as_u64() == Some(pid) && w["layer"] == 0)
        .and_then(|w| w["window_id"].as_u64())
        .expect("a window of the TextEdit this test opened");
    let result = async {
        let bound = engine
            .call(
                ctx(None, None),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": window_id}),
            )
            .await
            .expect("bind_app");
        assert_eq!(bound.value["binding"]["pid"].as_u64(), Some(pid));
        let target = json!({"id": "t1", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
        let at = |call_id| {
            let mut c = ctx(
                Some(AppBinding { pid: pid as i64, window_id }),
                Some(target.clone()),
            );
            c.call_id = call_id;
            c
        };
        let observed = engine
            .call(at(2), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        assert!(observed.value.is_object());
        let shot = engine
            .call(at(4), AppMethod::Screenshot, json!({}))
            .await
            .expect("screenshot");
        let image = shot.image.expect("a picture");
        assert_eq!(shot.value["imageRef"], json!(image.image_ref));
        assert!(image.well_formed() && !image.bytes.is_empty(), "{image:?}");
        eprintln!("screenshot: {image:?}");
    }
    .await;
    // Close only the instance this test opened (its unsaved document included).
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();
    result
}

/// The real driver through the engine: launch_app with bind: true (Calculator), the window
/// it opened bound and observed. Needs GOAT2_CUA_DRIVER and Accessibility for the app
/// running the test.
#[tokio::test]
#[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER and Accessibility for the launching app"]
async fn calculator_launch_through_the_engine() {
    let state = tempfile::tempdir().unwrap();
    let launch = DriverLaunch::from_env(state.path().join("cua")).expect("GOAT2_CUA_DRIVER");
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = CuaAppEngine::new(Some(launch), None, desk);
    let running_before = std::process::Command::new("pgrep")
        .args(["-x", "Calculator"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let launched = engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.calculator", "bind": true}),
        )
        .await
        .expect("launch_app");
    eprintln!("launched: {}", launched.value);
    let pid = launched.value["binding"]["pid"]
        .as_i64()
        .expect("a binding pid");
    let window_id = launched.value["binding"]["windowId"]
        .as_u64()
        .expect("a binding window");
    assert_ne!(launched.effect, Effect::NotSent);
    let target = json!({"id": "calc", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
    let mut at = ctx(Some(AppBinding { pid, window_id }), Some(target));
    at.call_id = 2;
    let observed = engine.call(at, AppMethod::GetWindowState, json!({})).await;
    if !running_before {
        let _ = std::process::Command::new("kill")
            .arg(pid.to_string())
            .status();
    }
    assert!(observed.expect("observe").value.is_object());
}

/// The AppImage obligation (owner ruling): no picture while a secure field is focused. An
/// osascript dialog with a hidden answer holds secure input while it is up.
#[tokio::test]
#[ignore = "real macOS desktop: needs GOAT2_CUA_DRIVER and Accessibility for the launching app"]
async fn no_picture_while_a_secure_field_is_focused() {
    let state = tempfile::tempdir().unwrap();
    let launch = DriverLaunch::from_env(state.path().join("cua")).expect("GOAT2_CUA_DRIVER");
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AllowOnce);
    let engine = CuaAppEngine::new(Some(launch), None, desk);
    let launched = engine
        .call(
            ctx(None, None),
            AppMethod::LaunchApp,
            json!({"bundle_id": "com.apple.calculator", "bind": true}),
        )
        .await
        .expect("launch_app");
    let pid = launched.value["binding"]["pid"].as_i64().unwrap();
    let window_id = launched.value["binding"]["windowId"].as_u64().unwrap();
    let mut dialog = std::process::Command::new("osascript")
        .args([
            "-e",
            "display dialog \"GOAT secure-field test\" default answer \"\" with hidden answer giving up after 20",
        ])
        .spawn()
        .unwrap();
    // Wait (bounded) for the dialog's secure field to take secure input.
    let mut on = false;
    for _ in 0..100 {
        if secure_input_active() {
            on = true;
            break;
        }
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let target = json!({"id": "calc", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1});
    let shot = engine
        .call(
            ctx(Some(AppBinding { pid, window_id }), Some(target)),
            AppMethod::Screenshot,
            json!({}),
        )
        .await;
    let _ = dialog.kill();
    let _ = dialog.wait();
    let _ = std::process::Command::new("kill")
        .arg(pid.to_string())
        .status();
    assert!(on, "the dialog's secure field never turned secure input on");
    let error = shot.expect_err("no picture under secure input");
    assert_eq!(error.code(), "secure_input_active");
    assert!(error.nothing_sent());
}

#[cfg(unix)]
fn write_fake_mcp_executable(
    dir: &std::path::Path,
    name: &str,
    script_body: &str,
) -> std::path::PathBuf {
    let path = dir.join(name);
    super::super::test_script::write_fake_executable(&path, script_body);
    path
}

#[cfg(unix)]
fn fake_mcp_driver_script(
    version: &str,
    helper_bundle_id: Option<&str>,
    log_path: &std::path::Path,
    extra_handlers: &str,
) -> String {
    let hello_stmt = match helper_bundle_id {
        Some(bid) => format!(
            "sys.stderr.write(json.dumps({{'type':'hello','protocol':1,'pid':os.getpid(),'bundleId':'{bid}','features':['watch','sessions','overlayAck']}}) + '\\n')\nsys.stderr.flush()"
        ),
        None => String::new(),
    };
    format!(
        r#"#!/usr/bin/env python3
import json, os, socket, sys, threading, time

LOG_PATH = {log_path:?}
READY_PATH = {ready_path:?}
{hello_stmt}

ACTIVE_CONN = [None]

def log_event(obj):
    with open(LOG_PATH, "a") as f:
        f.write(json.dumps(obj) + "\n")
        f.flush()

def send(obj):
    conn = ACTIVE_CONN[0]
    if conn is not None:
        if isinstance(obj, dict) and "result" in obj:
            wire = {{"ok": True, "result": obj["result"]}}
        elif isinstance(obj, dict) and "error" in obj:
            err = obj["error"]
            msg = err.get("message", "error") if isinstance(err, dict) else str(err)
            wire = {{"ok": False, "error": msg}}
        else:
            wire = obj
        try:
            conn.sendall((json.dumps(wire) + "\n").encode("utf-8"))
        except OSError:
            pass
        return
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()

def overlay_fd():
    if "--overlay-fd" in sys.argv:
        idx = sys.argv.index("--overlay-fd")
        if idx + 1 < len(sys.argv):
            return int(sys.argv[idx + 1])
    return 3

def ok_result(structured, content=None):
    return {{
        "content": content if content is not None else [{{"type": "text", "text": "ok"}}],
        "structuredContent": structured,
        "isError": False,
    }}

def err_result(structured, text="err"):
    return {{
        "content": [{{"type": "text", "text": text}}],
        "structuredContent": structured,
        "isError": True,
    }}

def iter_requests():
    if "serve" in sys.argv and "--socket" in sys.argv:
        sock_path = sys.argv[sys.argv.index("--socket") + 1]
        stop_event = threading.Event()
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        srv.bind(sock_path)
        srv.listen(16)
        srv.settimeout(0.05)

        def watch_stdin():
            try:
                sys.stdin.read()
            finally:
                stop_event.set()

        threading.Thread(target=watch_stdin, daemon=True).start()
        seen_turns = set()
        try:
            while not stop_event.is_set():
                try:
                    conn, _ = srv.accept()
                except socket.timeout:
                    continue
                except OSError:
                    break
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
                    method = req.get("method")
                    if method == "metadata":
                        resp = {{
                            "ok": True,
                            "result": {{
                                "driver_version": "{version}",
                                "embedded": True,
                                "pid": os.getpid(),
                            }},
                        }}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                        with open(READY_PATH, "w") as ready:
                            ready.write(str(os.getpid()))
                    elif method == "list":
                        props = {{
                            "pid": {{"type": "integer"}},
                            "window_id": {{"type": "integer"}},
                            "include_accessibility_tree": {{"type": "boolean"}},
                            "include_screenshot": {{"type": "boolean"}},
                            "max_elements": {{"type": "integer"}},
                            "tree_format": {{"type": "string"}},
                            "query": {{"type": "string"}},
                            "query_role": {{"type": "string"}},
                            "since": {{"type": "string"}},
                            "session": {{"type": "string"}},
                        }}
                        if sys.platform != "linux":
                            props["include_ocr"] = {{"type": "boolean"}}
                        resp = {{
                            "ok": True,
                            "result": {{
                                "tools": [{{
                                    "name": "get_window_state",
                                    "description": "Read window state",
                                    "inputSchema": {{
                                        "type": "object",
                                        "properties": props,
                                    }},
                                }}],
                            }},
                        }}
                        try:
                            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                        except OSError:
                            pass  # The host stopped waiting for a slow list. It asks again.
                    elif method == "call":
                        ACTIVE_CONN[0] = conn
                        try:
                            yield (1, req.get("name") or "", req.get("args") or {{}})
                        finally:
                            ACTIVE_CONN[0] = None
                    elif method == "turn_ended":
                        t_args = req.get("args") or {{}}
                        log_event({{"daemon_method": "turn_ended", "args": t_args}})
                        key = (t_args.get("session_id"), t_args.get("turn_id"))
                        replay = key in seen_turns
                        seen_turns.add(key)
                        resp = {{
                            "ok": True,
                            "result": {{
                                "session_id": t_args.get("session_id", ""),
                                "turn_id": t_args.get("turn_id", ""),
                                "reason": t_args.get("reason", "stop"),
                                "idempotent_replay": replay,
                                "released_held_inputs": 0 if replay else 1,
                                "released_leases": 0 if replay else 1,
                                "cursor_parked": True,
                                "handles_closed": True,
                            }},
                        }}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    elif method == "host_cursor_frame":
                        c_args = req.get("args") or {{}}
                        log_event({{"daemon_method": "host_cursor_frame", "args": c_args}})
                        resp = {{"ok": True, "result": {{"outcome": "applied"}}}}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                    elif method == "host_cursor_forget":
                        c_args = req.get("args") or {{}}
                        log_event({{"daemon_method": "host_cursor_forget", "args": c_args}})
                        resp = {{"ok": True, "result": {{"forgotten": True}}}}
                        try:
                            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                        except OSError:
                            pass  # The host stopped waiting while a slow call was running.
                    elif method == "shutdown":
                        resp = {{"ok": True, "result": {{"shutdown": True}}}}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                        stop_event.set()
                        break
                    else:
                        resp = {{"ok": False, "error": f"Unknown method: {{method}}"}}
                        conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
        finally:
            srv.close()
            try:
                os.unlink(sock_path)
            except FileNotFoundError:
                pass
        return

    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        msg = json.loads(line)
        method = msg.get("method")
        req_id = msg.get("id")
        if method == "initialize":
            send({{
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {{
                    "protocolVersion": "2025-03-26",
                    "capabilities": {{"tools": {{}}}},
                    "serverInfo": {{"name": "cua-driver", "version": "{version}"}},
                }},
            }})
            with open(READY_PATH, "w") as ready:
                ready.write(str(os.getpid()))
        elif method == "notifications/initialized":
            continue
        elif method == "tools/list":
            props = {{
                "pid": {{"type": "integer"}},
                "window_id": {{"type": "integer"}},
                "include_accessibility_tree": {{"type": "boolean"}},
                "include_screenshot": {{"type": "boolean"}},
                "max_elements": {{"type": "integer"}},
                "tree_format": {{"type": "string"}},
                "query": {{"type": "string"}},
                "query_role": {{"type": "string"}},
                "since": {{"type": "string"}},
                "session": {{"type": "string"}},
            }}
            if sys.platform != "linux":
                props["include_ocr"] = {{"type": "boolean"}}
            send({{
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {{
                    "tools": [{{
                        "name": "get_window_state",
                        "description": "Read window state",
                        "inputSchema": {{
                            "type": "object",
                            "properties": props,
                        }},
                    }}],
                }},
            }})
        elif method == "tools/call":
            params = msg.get("params", {{}})
            yield (req_id, params.get("name", ""), params.get("arguments", {{}}))

for req_id, name, args in iter_requests():
    if True:
        log_event({{"tool": name, "args": args}})
        handled = False
{extra_handlers}
        if handled:
            continue
        if name == "start_session":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host")}})}})
        elif name == "set_agent_cursor_theme":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host"), "theme": {{"id": args.get("theme_id", "goat.default")}}}})}})
        elif name == "set_agent_cursor_motion":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host"), "motion": {{"style": "signature_arc", "timing": "steady"}}}})}})
        elif name == "set_agent_cursor_badge":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host"), "badge": {{"show_session_label": args.get("show_session_label", False)}}}})}})
        elif name == "set_agent_cursor_enabled":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"session": args.get("session", "goat-host"), "enabled": bool(args.get("enabled", True))}})}})
        elif name == "list_apps":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"apps": [{{"pid": 42, "bundle_id": "com.apple.TextEdit", "name": "TextEdit"}}]}})}})
        elif name == "list_windows":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"windows": [{{"pid": 42, "window_id": 7, "title": "Doc", "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}]}})}})
        elif name == "click":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"status": "ok", "dispatched": True, "effect": "confirmed", "focused": True}})}})
        else:
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{}})}})
"#,
        log_path = log_path.display().to_string(),
        ready_path = log_path
            .with_extension("initialize-ready")
            .display()
            .to_string(),
    )
}

#[cfg(unix)]
#[tokio::test]
async fn helper_fd3_person_stop_immediately_triggers_emergency_stop_and_kills_inflight_call() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let ready = dir.path().join("inflight.ready");
    let trigger = dir.path().join("send-stop.trigger");
    let overlay_log = dir.path().join("overlay.jsonl");
    let extra = format!(
        r#"
        if name == "list_apps":
            import threading
            def watch_overlay():
                try:
                    with os.fdopen(os.dup(overlay_fd()), "r", buffering=1) as ov:
                        for ov_line in ov:
                            with open({overlay_log:?}, "a") as of:
                                of.write(ov_line)
                                of.flush()
                except Exception:
                    pass
            threading.Thread(target=watch_overlay, daemon=True).start()
            with open({ready:?}, "w") as rf:
                rf.write("ready\n")
                rf.flush()
            while not os.path.exists({trigger:?}):
                time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            os.write(overlay_fd(), b'{{"personStop":"person_panic_chord"}}\n')
            # Block until killed by the host's immediate emergency stop.
            time.sleep(30)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            handled = True
"#,
        ready = ready.display().to_string(),
        trigger = trigger.display().to_string(),
        overlay_log = overlay_log.display().to_string(),
    );
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some(bundle_id),
        &log,
        &extra,
    );
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-fd3", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let desk = Arc::new(Desk::default());
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
    let observed_states = Arc::new(std::sync::Mutex::new(Vec::new()));
    {
        let observed = observed_states.clone();
        engine.set_control_state_observer(Arc::new(move |state| {
            observed.lock().unwrap().push(state);
        }));
    }

    let eng = engine.clone();
    let inflight = tokio::spawn(async move {
        let mut c = ctx(None, None);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        eng.call(c, AppMethod::ListApps, json!({})).await
    });

    // Wait for the fake helper to prove `list_apps` is actively in-flight.
    let wait_start = std::time::Instant::now();
    while !ready.exists() {
        assert!(
            wait_start.elapsed() < Duration::from_secs(30),
            "fake helper never entered in-flight list_apps"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Now trigger `{"personStop":"person_esc"}\n` over fd 3 and arm a tight latency check.
    let stop_armed = std::time::Instant::now();
    std::fs::write(&trigger, "go\n").unwrap();

    let call_outcome = tokio::time::timeout(Duration::from_secs(5), inflight)
        .await
        .expect("fd 3 personStop must immediately abort the 30s in-flight call")
        .expect("task joined");
    assert!(
        call_outcome.is_err(),
        "in-flight call must fail when stopped"
    );
    assert!(
        stop_armed.elapsed() < Duration::from_secs(5),
        "abort took {:?}",
        stop_armed.elapsed()
    );
    assert!(engine.is_emergency_stopped());
    let state = engine.emergency_stop_state().expect("emergency stop state");
    assert_eq!(state.reason, EMERGENCY_STOP_ESC_REASON);

    let seen = observed_states.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|s| s.emergency_stopped && s.reason.as_deref() == Some(EMERGENCY_STOP_ESC_REASON)),
        "control state observer must receive live emergency stop: {seen:?}"
    );
}

/// A grouped input's cell marker (batch: {index, size}) never reaches the driver: v1
/// DesktopInputPlan.ts:56 strips it and the pinned driver refuses unknown arguments, so every
/// Promise.all group of app inputs failed "The call's arguments are not valid" (owner
/// 2026-12-03, Calculator 2+3).
#[cfg(unix)]
#[tokio::test]
async fn a_grouped_inputs_batch_marker_never_reaches_the_driver() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, "");
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-batch", &script);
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
    .expect("bind_app");
    engine
        .call(
            bound_ctx(),
            AppMethod::PressKey,
            json!({"key": "a", "batch": {"index": 0, "size": 2}}),
        )
        .await
        .expect("press_key in a group");
    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let press = logged
        .iter()
        .find(|e| e["tool"] == "press_key")
        .expect("press_key reached the driver");
    assert!(press["args"].get("batch").is_none(), "{press}");
}

#[cfg(unix)]
#[tokio::test]
async fn cursor_sync_runs_once_per_driver_generation_even_when_optional_badge_tool_fails() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let extra = r#"
        if name == "set_agent_cursor_badge":
            send({"jsonrpc": "2.0", "id": req_id, "result": err_result({"code": "unsupported"}, "badge unsupported")})
            handled = True
"#;
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-sync", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    let engine = CuaAppEngine::new(Some(launch), None, desk);

    let _ = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("first list_apps");
    let _ = engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("second list_apps");

    let logged: Vec<Value> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let count = |tool: &str| {
        logged
            .iter()
            .filter(|e| e["tool"].as_str() == Some(tool))
            .count()
    };
    assert_eq!(
        count("start_session"),
        1,
        "start_session must run once on startup"
    );
    assert_eq!(
        count("set_agent_cursor_theme"),
        1,
        "theme must not repeat on second call"
    );
    assert_eq!(
        count("set_agent_cursor_motion"),
        1,
        "motion must not repeat on second call"
    );
    assert_eq!(
        count("set_agent_cursor_badge"),
        1,
        "failed optional badge must not repeat on every call"
    );
    assert_eq!(
        count("set_agent_cursor_enabled"),
        1,
        "enabled must not repeat on second call"
    );
    assert_eq!(count("list_apps"), 2);

    let expected_session = super::super::cursor_sync::host_cursor_session_for_generation(1);
    let start_call = logged
        .iter()
        .find(|e| e["tool"].as_str() == Some("start_session"))
        .unwrap();
    assert_eq!(
        start_call["args"]["session"].as_str(),
        Some(expected_session.as_str())
    );
    for cursor_tool in [
        "set_agent_cursor_theme",
        "set_agent_cursor_motion",
        "set_agent_cursor_badge",
        "set_agent_cursor_enabled",
    ] {
        let entry = logged
            .iter()
            .find(|e| e["tool"].as_str() == Some(cursor_tool))
            .unwrap();
        assert_eq!(
            entry["args"]["session"].as_str(),
            Some(expected_session.as_str()),
            "{cursor_tool} must carry generation-scoped host session"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn dead_driver_during_screenshot_cursor_hide_is_evicted_and_recovers_fresh() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let crash_marker = dir.path().join("crashed-once");
    // Tiny valid 1x1 PNG (base64) for successful second capture.
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=";
    let extra = format!(
        r#"
        if name == "set_agent_cursor_enabled" and args.get("enabled") is False:
            if not os.path.exists({crash_marker:?}):
                with open({crash_marker:?}, "w") as cf:
                    cf.write("crashed\n")
                    cf.flush()
                sys.exit(1)
        elif name == "get_window_state":
            send({{"jsonrpc": "2.0", "id": req_id, "result": {{
                "content": [
                    {{"type": "text", "text": "window"}},
                    {{"type": "image", "mimeType": "image/png", "data": "{png_b64}"}}
                ],
                "structuredContent": {{
                    "pid": 42,
                    "window_id": 7,
                    "window_title": "Doc",
                    "window_bounds": {{"x": 0, "y": 0, "w": 400, "h": 300}},
                    "screenshot_width": 1,
                    "screenshot_height": 1,
                    "tree_markdown": "- [0] AXWindow \"Doc\"",
                    "elements_complete": True,
                    "snapshot_id": "snap-1",
                    "elements": [
                        {{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": "Doc", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}
                    ]
                }},
                "isError": False
            }}}})
            handled = True
"#,
        crash_marker = crash_marker.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-hide-crash", &script);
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
    .expect("bind_app");
    let gen_before = engine.inner.lock().await.generation;

    // First screenshot crashes the driver during cursor hide -> fails closed AND evicts driver.
    let err = engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "cursor_hide_unconfirmed");
    assert!(
        engine.inner.lock().await.driver.is_none(),
        "dead driver must be evicted after hide transport loss"
    );

    // Next screenshot spawns a fresh driver (higher generation) and succeeds cleanly.
    let shot = wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx_from(bound_ctx()),
            AppMethod::Screenshot,
            json!({}),
        ),
    )
    .await
    .expect("second screenshot recovers with fresh driver");
    assert!(shot.image.is_some());
    assert!(engine.inner.lock().await.generation > gen_before);
}

#[cfg(unix)]
#[tokio::test]
async fn emergency_stop_all_immediately_kills_inflight_call_before_deadline() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let ready = dir.path().join("slow-call.ready");
    let extra = format!(
        r#"
        if name == "list_apps":
            with open({ready:?}, "w") as rf:
                rf.write("ready\n")
                rf.flush()
            time.sleep(30)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            handled = True
"#,
        ready = ready.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-slow", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));

    let eng = engine.clone();
    let inflight = tokio::spawn(async move {
        let mut c = ctx(None, None);
        c.deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        eng.call(c, AppMethod::ListApps, json!({})).await
    });

    let wait_start = std::time::Instant::now();
    while !ready.exists() {
        assert!(
            wait_start.elapsed() < Duration::from_secs(30),
            "fake driver never started slow list_apps"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let stop_started = std::time::Instant::now();
    let report = tokio::time::timeout(
        Duration::from_secs(5),
        engine.emergency_stop_all(EMERGENCY_STOP_ESC_REASON),
    )
    .await
    .expect("emergency_stop_all must not wait for 30s call deadline");
    assert_eq!(report.reason, EMERGENCY_STOP_ESC_REASON);
    let call_outcome = tokio::time::timeout(Duration::from_secs(5), inflight)
        .await
        .expect("in-flight call must abort immediately")
        .expect("task joined");
    assert!(call_outcome.is_err());
    assert!(
        stop_started.elapsed() < Duration::from_secs(5),
        "emergency stop took {:?}",
        stop_started.elapsed()
    );
    assert!(engine.is_emergency_stopped());
}

/// Host shutdown ends the live frames hub this engine built, with its capture process, along
/// with the engine: the host keeps the hub until it exits, so nothing else would stop it (#4771).
#[tokio::test]
async fn engine_shutdown_closes_the_live_frames_hub_it_built() {
    let engine = Arc::new(CuaAppEngine::new(None, None, Arc::new(Desk::default())));
    let hub = engine.build_live_frames_hub();
    let mut viewer = hub.subscribe(crate::cua::live_frames::PreviewFrameWatch {
        thread_id: ThreadId::new("t1"),
        bundle_id: None,
        target: None,
        ask: crate::cua::live_frames::ViewerAsk::clamped(None, None),
    });
    engine.shutdown().await;
    // Whatever the viewer was told before (no picture yet), its stream ends.
    tokio::time::timeout(Duration::from_secs(5), async {
        while viewer.next().await.is_some() {}
    })
    .await
    .expect("the hub closed its viewers on engine shutdown");
}
