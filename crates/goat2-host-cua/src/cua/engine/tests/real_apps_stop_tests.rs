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

PNG_1X1 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII="

def reply_ok(req_id, structured, content=None):
    send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result(structured, content)}})

def reply_err(req_id, structured, text="err"):
    send({{"jsonrpc": "2.0", "id": req_id, "result": err_result(structured, text)}})

def reply_win(req_id, title="Doc", wid=7, bounds=None, elems=None, md=None, snap="snap-1", complete=True, shot=False, img_b64=None, mime="image/png", sw=1, sh=1, extra_sc=None):
    b = bounds or {{"x": 0, "y": 0, "width": 400, "height": 300}}
    es = elems if elems is not None else [{{"element_index": 0, "element_token": "t0", "role": "AXWindow", "label": title, "frame": {{"x": b["x"], "y": b["y"], "w": b.get("width", b.get("w", 400)), "h": b.get("height", b.get("h", 300))}}}}]
    sc = {{"pid": 42, "window_id": wid, "window_title": title, "window_bounds": b, "tree_markdown": md if md is not None else f'- [0] AXWindow "{{title}}"', "elements_complete": complete, "snapshot_id": snap, "elements": es}}
    content = [{{"type": "text", "text": "window"}}]
    if shot:
        sc.update({{"screenshot_width": sw, "screenshot_height": sh}})
        content.append({{"type": "image", "mimeType": mime, "data": img_b64 or PNG_1X1}})
    if extra_sc:
        sc.update(extra_sc)
    reply_ok(req_id, sc, content)

def start_overlay_watcher(log_path=None, per_pid_dir=None, ack=True):
    if getattr(log_event, "_overlay_started", False):
        return
    log_event._overlay_started = True
    def _watch():
        try:
            ov_fd = overlay_fd()
            out_path = os.path.join(per_pid_dir, f"overlay-{{os.getpid()}}.jsonl") if per_pid_dir else log_path
            with os.fdopen(os.dup(ov_fd), "r", buffering=1) as ov:
                for ov_line in ov:
                    if out_path:
                        with open(out_path, "a") as of:
                            of.write(ov_line); of.flush()
                    if ack:
                        try:
                            seq = json.loads(ov_line).get("seq", 0)
                            if seq > 0:
                                os.write(ov_fd, (json.dumps({{"ack": seq, "ok": True}}) + "\n").encode())
                        except Exception:
                            pass
        except Exception:
            pass
    threading.Thread(target=_watch, daemon=True).start()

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
    let rig = DriverRig::helper_with(Arc::new(Desk::default()), |dir| {
        format!(
            r#"
        if name == "list_apps":
            start_overlay_watcher(log_path={overlay_log:?}, ack=False)
            open({ready:?}, "w").write("ready\n")
            while not os.path.exists({trigger:?}):
                time.sleep(0.01)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            os.write(overlay_fd(), b'{{"personStop":"person_panic_chord"}}\n')
            time.sleep(30)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            handled = True
"#,
            ready = dir.join("inflight.ready").display().to_string(),
            trigger = dir.join("send-stop.trigger").display().to_string(),
            overlay_log = dir.join("overlay.jsonl").display().to_string(),
        )
    });
    let (ready, trigger) = (
        rig.dir.path().join("inflight.ready"),
        rig.dir.path().join("send-stop.trigger"),
    );
    let observed_states = Arc::new(std::sync::Mutex::new(Vec::new()));
    let obs_sink = observed_states.clone();
    rig.engine
        .set_control_state_observer(Arc::new(move |state| obs_sink.lock().unwrap().push(state)));

    let eng = rig.engine.clone();
    let inflight = tokio::spawn(async move {
        eng.call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
    });

    let wait_start = std::time::Instant::now();
    while !ready.exists() {
        assert!(
            wait_start.elapsed() < Duration::from_secs(30),
            "fake helper never entered list_apps"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let stop_armed = std::time::Instant::now();
    std::fs::write(&trigger, "go\n").unwrap();
    let call_outcome = tokio::time::timeout(Duration::from_secs(5), inflight)
        .await
        .expect("aborts 30s call")
        .expect("join");
    assert!(call_outcome.is_err() && stop_armed.elapsed() < Duration::from_secs(5));
    assert!(rig.engine.is_emergency_stopped());
    assert_eq!(
        rig.engine.emergency_stop_state().unwrap().reason,
        EMERGENCY_STOP_ESC_REASON
    );
    assert!(
        observed_states
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.emergency_stopped && s.reason.as_deref() == Some(EMERGENCY_STOP_ESC_REASON))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_grouped_inputs_batch_marker_never_reaches_the_driver() {
    let rig = DriverRig::bound("").await;
    rig.engine
        .call(
            bound_ctx(),
            AppMethod::PressKey,
            json!({"key": "a", "batch": {"index": 0, "size": 2}}),
        )
        .await
        .expect("press_key");
    let press = read_jsonl(&rig.log)
        .into_iter()
        .find(|e| e["tool"] == "press_key")
        .expect("press_key logged");
    assert!(press["args"].get("batch").is_none(), "{press}");
}

#[cfg(unix)]
#[tokio::test]
async fn cursor_sync_runs_once_per_driver_generation_even_when_optional_badge_tool_fails() {
    let extra = r#"
        if name == "set_agent_cursor_badge":
            reply_err(req_id, {"code": "unsupported"}, "badge unsupported"); handled = True
"#;
    let rig = DriverRig::plain(extra, Arc::new(Desk::default()));
    wait_fake_driver_startup(
        &rig.log,
        rig.engine
            .call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("first");
    rig.engine
        .call(ctx(None, None), AppMethod::ListApps, json!({}))
        .await
        .expect("second");

    let logged = read_jsonl(&rig.log);
    let count = |tool: &str| logged.iter().filter(|e| e["tool"] == tool).count();
    let expected_session = super::super::cursor_sync::host_cursor_session_for_generation(1);
    for tool in [
        "start_session",
        "set_agent_cursor_theme",
        "set_agent_cursor_motion",
        "set_agent_cursor_badge",
        "set_agent_cursor_enabled",
    ] {
        assert_eq!(count(tool), 1, "{tool}");
        let entry = logged.iter().find(|e| e["tool"] == tool).unwrap();
        assert_eq!(
            entry["args"]["session"].as_str(),
            Some(expected_session.as_str()),
            "{tool}"
        );
    }
    assert_eq!(count("list_apps"), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn dead_driver_during_screenshot_cursor_hide_is_evicted_and_recovers_fresh() {
    let rig = DriverRig::bound_with(|dir| {
        format!(
            r#"
        if name == "set_agent_cursor_enabled" and args.get("enabled") is False:
            if not os.path.exists({marker:?}):
                open({marker:?}, "w").write("crashed\n"); sys.exit(1)
        elif name == "get_window_state":
            reply_win(req_id, bounds={{"x": 0, "y": 0, "w": 400, "h": 300}}, shot=True); handled = True
"#,
            marker = dir.join("crashed-once").display().to_string(),
        )
    })
    .await;
    let gen_before = rig.engine.inner.lock().await.generation;

    assert_eq!(
        rig.engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .unwrap_err()
            .code(),
        "cursor_hide_unconfirmed"
    );
    assert!(rig.engine.inner.lock().await.driver.is_none());

    let shot = wait_fake_driver_startup(
        &rig.log,
        rig.engine.call(
            startup_ctx_from(bound_ctx()),
            AppMethod::Screenshot,
            json!({}),
        ),
    )
    .await
    .expect("recovers");
    assert!(shot.image.is_some() && rig.engine.inner.lock().await.generation > gen_before);
}

#[cfg(unix)]
#[tokio::test]
async fn emergency_stop_all_immediately_kills_inflight_call_before_deadline() {
    let rig = DriverRig::plain_with(Arc::new(Desk::default()), |dir| {
        format!(
            r#"
        if name == "list_apps":
            open({ready:?}, "w").write("ready\n")
            time.sleep(30)  # discipline-allow: test-fixed-sleep fake driver script, moved unchanged from cua/engine.rs
            handled = True
"#,
            ready = dir.join("slow-call.ready").display().to_string(),
        )
    });
    let ready = rig.dir.path().join("slow-call.ready");
    let eng = rig.engine.clone();
    let inflight = tokio::spawn(async move {
        eng.call(startup_ctx(), AppMethod::ListApps, json!({}))
            .await
    });

    let wait_start = std::time::Instant::now();
    while !ready.exists() {
        assert!(wait_start.elapsed() < Duration::from_secs(30));
        // discipline-allow: test-fixed-sleep moved unchanged from cua/engine.rs
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let stop_started = std::time::Instant::now();
    let report = tokio::time::timeout(
        Duration::from_secs(5),
        rig.engine.emergency_stop_all(EMERGENCY_STOP_ESC_REASON),
    )
    .await
    .expect("emergency_stop_all");
    assert_eq!(report.reason, EMERGENCY_STOP_ESC_REASON);
    assert!(
        tokio::time::timeout(Duration::from_secs(5), inflight)
            .await
            .expect("aborts")
            .expect("join")
            .is_err()
    );
    assert!(stop_started.elapsed() < Duration::from_secs(5) && rig.engine.is_emergency_stopped());
}

/// Host shutdown ends the live frames hub this engine built (#4771).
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
    tokio::time::timeout(Duration::from_secs(5), async {
        while viewer.next().await.is_some() {}
    })
    .await
    .expect("hub closed viewers");
}
