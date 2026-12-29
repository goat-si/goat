// goat2 against a driver of the 0.87 generation, and app.verify / app.waitFor without the driver's verify_state.
//
// The strict fake refuses what the released upstream 0.87.0 (Linux x86_64) was observed to refuse: a capability
// manifest naming a tool it does not know (it exits), a tool outside its manifest, a tool or an argument it does not
// have. Its tool list is that release's own tools/list.

#[cfg(target_os = "linux")]
const UPSTREAM_087_TOOLS: &str = include_str!("../../../../tests/fixtures/cua/upstream-0.87.0-linux-tools.json");

/// Tools that existed up to 0.86 and are gone in 0.87.0.
#[cfg(target_os = "linux")]
const RETIRED_IN_087: &[&str] = &[
    "verify_state", "run_script", "get_guide", "page", "zoom", "move_cursor", "right_click", "double_click",
    "hotkey", "get_accessibility_tree", "set_agent_cursor_enabled", "set_agent_cursor_motion",
    "set_agent_cursor_theme", "set_agent_cursor_badge",
];

/// A window whose element tokens belong to the session that read them last, the way the driver keeps them.
#[cfg(unix)]
const SESSION_WINDOW: &str = r#"
        if name == "get_window_state" and not args.get("include_screenshot"):
            SNAPS[args.get("session")] = SNAPS.get(args.get("session"), 0) + 1
            snap = "%s-%d" % (args.get("session"), SNAPS[args.get("session")])
            value = open(LOG_PATH + ".value").read() if os.path.exists(LOG_PATH + ".value") else "old"
            rows = [("AXWindow", "Doc", None), ("AXButton", "Go", None), ("AXTextField", "Title", value)]
            if not os.path.exists(LOG_PATH + ".closed"):
                rows.append(("AXButton", "Later", None))
            elements = [{"element_index":i,"element_token":"%s:%d" % (snap, i),"role":r,"label":l,"enabled":True,
                "frame":{"x":10,"y":10 + 20 * i,"w":80,"h":18},**({"parent_index":0} if i else {}),
                **({"value":v} if v is not None else {})} for i, (r, l, v) in enumerate(rows)]
            tree = "\n".join(("  " if i else "") + "- [%d] %s \"%s\"" % (i, r, l) for i, (r, l, v) in enumerate(rows))
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{"x":0,"y":0,"width":400,"height":300},"tree_markdown":tree,"snapshot_id":snap,
                "elements_complete":True,"elements":elements,
                "observations":[{"role":"AXStaticText","depth":1,"value":"12","label":"Count"}]})})
            handled = True
        elif name in ("click", "set_value", "hover", "right_click", "move_cursor") and args.get("element_token") \
                and args["element_token"].rsplit(":", 1)[0] != "%s-%d" % (args.get("session"), SNAPS.get(args.get("session"), 0)):
            send({"jsonrpc":"2.0","id":req_id,"result":err_result({"status":"refused","refusal":{"code":"stale_element_token"}},"stale")})
            handled = True
        elif name in ("click", "set_value", "right_click"):
            if name == "set_value":
                open(LOG_PATH + ".value", "w").write(args["value"])
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed"})})
            handled = True
        elif name in ("hover", "move_cursor"):
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"scope":"window","window_id":7,"hover_delivered":True,"hover_route":"test","effect":"confirmed"})})
            handled = True
        elif name == "set_agent_cursor":
            out = {"session":args.get("session")}
            out.update({k: args[k] for k in ("enabled", "badge") if k in args})
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result(out)})
            handled = True
"#;

#[cfg(unix)]
fn session_window_script(version: &str, log: &std::path::Path, first: &str) -> String {
    fake_mcp_driver_script(version, None, log, &format!("{first}{SESSION_WINDOW}"))
        .replacen("ACTIVE_CONN = [None]", "ACTIVE_CONN = [None]\nSNAPS = {}", 1)
}

/// [session_window_script] of a 0.80.0 driver that lists get_window_state's include_ocr or does not, on every OS. The
/// shared fake lists it by OS.
#[cfg(unix)]
fn ocr_window_script(log: &std::path::Path, first: &str, lists_include_ocr: bool) -> String {
    const BY_OS: &str = r#"if sys.platform != "linux":"#;
    let script = session_window_script("0.80.0", log, first);
    assert_eq!(script.matches(BY_OS).count(), 2, "the daemon's and the stdio driver's tool list");
    script.replace(BY_OS, if lists_include_ocr { "if True:" } else { "if False:" })
}

/// [SESSION_WINDOW] behind the released 0.87.0's own checks.
#[cfg(target_os = "linux")]
fn strict_087_script(version: &str, log: &std::path::Path, reloads: bool) -> String {
    let checks = r#"
        listed = manifest_tools() if RELOADS else STARTED_WITH
        if name not in TOOLS or name not in listed:
            send({"jsonrpc":"2.0","id":req_id,"error":{"message":"Permission denied: tool '%s' is outside the capability manifest" % name}})
            log_event({"refused": name})
            continue
        steps = [(s.get("tool"), s.get("args") or {}) for s in args.get("steps") or []]
        odd = [(t, sorted(set(a) - set(TOOLS.get(t) or []))) for t, a in [(name, args)] + steps if t not in TOOLS or set(a) - set(TOOLS[t])]
        if odd:
            send({"jsonrpc":"2.0","id":req_id,"result":err_result({"status":"refused","refusal":{"code":"invalid_arguments"}},"%s: unknown arguments" % name)})
            log_event({"refused": name, "unknown": odd})
            continue
"#;
    let start = format!(
        r#"ACTIVE_CONN = [None]
TOOLS = json.loads({tools:?})
RELOADS = {reloads}
def manifest_tools():
    text = open(os.environ["CUA_DRIVER_CAPABILITY_MANIFEST_FILE"]).read()
    return [l.strip()[2:].strip('"') for l in text.split("allow:\n  tools:\n", 1)[1].splitlines()]
STARTED_WITH = manifest_tools()
for tool in STARTED_WITH:
    if tool not in TOOLS:
        log_event_early = open(LOG_PATH, "a"); log_event_early.write(json.dumps({{"exit": tool}}) + "\n"); log_event_early.close()
        sys.stderr.write("cua-driver: authorization startup error: capability manifest allow.tools contains unknown or unreviewed tool '%s'\n" % tool)
        sys.exit(1)
"#,
        tools = tools_with_goat_extras(version),
        reloads = if reloads { "True" } else { "False" },
    );
    session_window_script(version, log, checks)
        .replacen("ACTIVE_CONN = [None]", &start, 1)
        .replacen(
            r#"                    elif method == "list":"#,
            r#"                    elif method == "list":
                        conn.sendall((json.dumps({"ok": True, "result": {"tools": [{"name": t, "inputSchema": {"properties": {p: {} for p in ps}}} for t, ps in TOOLS.items()]}}) + "\n").encode("utf-8"))
                    elif method == "never":"#,
            1,
        )
}

/// A GOAT build brings its own tools beside upstream's.
#[cfg(target_os = "linux")]
fn tools_with_goat_extras(version: &str) -> String {
    let mut tools: Value = serde_json::from_str(UPSTREAM_087_TOOLS).unwrap();
    if version.contains("-goat.") {
        tools["select_text"] = json!(["pid", "window_id", "session", "element_token", "text"]);
        tools["get_guide"] = json!(["topic"]);
    }
    tools.to_string()
}

#[cfg(unix)]
struct ContractRig {
    dir: tempfile::TempDir,
    engine: Arc<CuaAppEngine>,
}

#[cfg(unix)]
impl ContractRig {
    /// An engine bound to window 7 of the driver "script" is, which reports "version".
    async fn start(version: &str, script: impl Fn(&std::path::Path) -> String) -> Self {
        let dir = tempfile::Builder::new().prefix("cua-087-").tempdir_in("/tmp").unwrap();
        let log = dir.path().join("calls.jsonl");
        let executable = write_fake_mcp_executable(dir.path(), "contract-driver", &script(&log));
        let state_dir = dir.path().join("cua");
        crate::cua::driver::expect_driver_version_for_test(&state_dir, version);
        let desk = Arc::new(Desk::default());
        desk.full_access.store(true, std::sync::atomic::Ordering::SeqCst);
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let launch = DriverLaunch { executable, state_dir, helper: None };
        let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
        let bind = json!({"bundle_id": "com.apple.TextEdit", "window_id": 7});
        engine
            .call(startup_ctx(), AppMethod::BindApp, bind)
            .await
            .unwrap_or_else(|e| panic!("bind: {e:?}\n{}", std::fs::read_to_string(&log).unwrap_or_default()));
        Self { dir, engine }
    }

    /// A rig on [ocr_window_script] whose tool list the engine has read. A list it could not read in time refuses a wait
    /// the same way as one without include_ocr.
    async fn start_with_ocr_listing(first: &str, lists_include_ocr: bool) -> Self {
        use crate::cua::driver::ToolParamSupport;
        let rig = Self::start("0.80.0", |log| ocr_window_script(log, first, lists_include_ocr)).await;
        let expected = if lists_include_ocr { ToolParamSupport::Supported } else { ToolParamSupport::Unsupported };
        let started = tokio::time::Instant::now();
        loop {
            let listed = {
                let inner = rig.engine.inner.lock().await;
                let driver = inner.driver.as_ref().expect("the bind started the driver");
                driver.tool_param_support("get_window_state", "include_ocr").await
            };
            if listed == expected {
                return rig;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "include_ocr is {listed:?}: {:#?}", rig.events());
            // discipline-allow: test-fixed-sleep the poll interval of a bounded wait for the driver's tool list
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn call(&self, method: AppMethod, args: Value) -> AppReply {
        let reply = self.engine.call(bound_ctx(), method, args).await;
        reply.unwrap_or_else(|e| panic!("{method:?}: {e:?}\n{:#?}", self.events()))
    }

    fn events(&self) -> Vec<Value> {
        let log = std::fs::read_to_string(self.dir.path().join("calls.jsonl")).unwrap_or_default();
        log.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    fn sent(&self, tool: &str) -> Vec<Value> {
        self.events().into_iter().filter(|e| e["tool"] == tool).map(|e| e["args"].clone()).collect()
    }

    #[cfg(target_os = "linux")]
    fn manifest(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("cua/capability-manifest.yaml")).unwrap()
    }

    /// Polls for something the fake driver did, for at most 10 s.
    async fn until(&self, what: &str, done: impl Fn() -> bool) {
        let started = tokio::time::Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(10), "{what}: {:#?}", self.events());
            // discipline-allow: test-fixed-sleep the poll interval of a bounded wait for an observed event
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// The refs of the window's elements by index.
    async fn refs(&self) -> Vec<Value> {
        let seen = self.call(AppMethod::GetWindowState, json!({})).await;
        seen.value["elements"].as_array().unwrap().iter().map(|e| e["ref"].clone()).collect()
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_087_driver_starts_and_gets_only_tools_and_arguments_it_has() {
    let rig = ContractRig::start("0.87.0", |log| strict_087_script("0.87.0", log, false)).await;
    let refs = rig.refs().await;
    rig.call(AppMethod::Click, json!({"elementRef": refs[1]})).await;
    rig.call(AppMethod::RightClick, json!({"elementRef": refs[1]})).await;
    rig.call(AppMethod::Hover, json!({"elementRef": refs[1]})).await;
    rig.call(AppMethod::SetValue, json!({"elementRef": refs[2], "value": "new"})).await;
    let found = rig.call(AppMethod::WaitFor, json!({"role": "AXButton", "name": "go", "timeoutMs": 2000})).await;
    assert_eq!(found.value["met"], true, "{}", found.value);

    let events = rig.events();
    assert!(events.iter().all(|e| e.get("refused").is_none() && e.get("exit").is_none()), "{events:#?}");
    for tool in RETIRED_IN_087 {
        assert!(rig.sent(tool).is_empty(), "{tool} was sent");
        assert!(!crate::cua::manifest::manifest_allows_tool(&rig.manifest(), tool), "{tool} is in the manifest");
    }
    let right: Vec<_> = rig.sent("click").into_iter().filter(|a| a["button"] == "right").collect();
    assert_eq!(right.len(), 1, "a right click is a click with the right button");
    assert_eq!(rig.sent("hover").len(), 1);
    let cursor = rig.sent("set_agent_cursor");
    assert!(cursor.iter().any(|a| a["enabled"].is_boolean()), "{cursor:?}");
    assert!(cursor.iter().any(|a| a["badge"]["show_session_label"].is_boolean()), "{cursor:?}");
    let started = rig.sent("start_session");
    assert!(!started.is_empty() && started.iter().all(|a| a.get("cursor_theme").is_none() && a.get("cursor_motion").is_none()));
}

/// A GOAT build of that generation reloads its manifest, so it also gets the GOAT tools it lists, and keeps them when
/// another app is approved. An upstream build does not reload it: the second app restarts the driver.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_087_driver_gets_the_goat_tools_it_lists_and_later_apps() {
    for (version, reloads) in [("0.88.0-goat.1", true), ("0.87.0", false)] {
        let rig = ContractRig::start(version, |log| strict_087_script(version, log, reloads)).await;
        let allows = |tool: &str| crate::cua::manifest::manifest_allows_tool(&rig.manifest(), tool);
        assert_eq!(allows("select_text"), reloads, "{version}");
        assert!(!allows("get_guide"), "a retired tool is never added, even when the driver lists it");
        let starts = rig.sent("start_session").len();
        {
            let mut inner = rig.engine.inner.lock().await;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            rig.engine.driver_for_thread(&mut inner, Some("com.example.Second"), None, deadline).await.expect("second app");
        }
        assert!(rig.manifest().contains("com.example.Second"));
        assert_eq!(allows("select_text"), reloads, "{version}: a new app keeps the added tools");
        assert_eq!(rig.sent("start_session").len() > starts, !reloads, "{version}: restarted only without reload");
        assert!(rig.events().iter().all(|e| e.get("exit").is_none()), "{:#?}", rig.events());
    }
}

/// The same start against the real upstream release. Runs when GOAT2_CUA_DRIVER_087 names its executable and a display is
/// there (xvfb-run).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_released_087_driver_takes_goats_manifest_and_cursor_calls() {
    let Some(executable) = std::env::var_os("GOAT2_CUA_DRIVER_087").map(std::path::PathBuf::from) else {
        eprintln!("NOT RUN: GOAT2_CUA_DRIVER_087 names no driver");
        return;
    };
    let dir = tempfile::Builder::new().prefix("cua-real87-").tempdir_in("/tmp").unwrap();
    let state_dir = dir.path().join("cua");
    goat2_engine_api::private_fs::create_private_dir_all(&state_dir).unwrap();
    crate::cua::driver::expect_driver_version_for_test(&state_dir, "0.87.0");
    let launch = DriverLaunch { executable, state_dir, helper: None };
    let driver = CuaDriver::start_with_transport(
        &launch,
        DriverTransport::EmbeddedDaemon,
        &launch.capability_manifest(&[], false),
        DriverCallbacks::default(),
        &[],
    )
    .await
    .expect("the released 0.87.0 takes the manifest");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let config = crate::cua::cursor_sync::HostCursorConfig::default();
    assert!(start_driver_cursor_session_for(&driver, &config, "goat-host-1", deadline).await.ok);
    let synced = sync_driver_cursor_for(&driver, &config, "goat-host-1", deadline).await;
    assert!(synced.all_ok(), "{synced:?}");
    crate::cua::cursor_sync::confirm_cursor_hidden_for(&driver, "goat-host-1", deadline)
        .await
        .expect("the hidden cursor is confirmed");
    let gone = driver.call_envelope("zoom", json!({"pid": 1, "window_id": 1}), deadline).await;
    assert_eq!(gone.envelope["status"], "not_started", "zoom has no 0.87 counterpart: {}", gone.envelope);
    driver.shutdown().await;
}

#[cfg(unix)]
const NO_VERIFY_STATE: &str = r#"
        if name == "verify_state":
            log_event({"called": "verify_state"})
            send({"jsonrpc":"2.0","id":req_id,"error":{"message":"Unknown tool: verify_state"}})
            continue
"#;

/// app.verify, app.verifyState and app.waitFor read the window themselves, under a session of their own: a read in the
/// agent's session would retire the element refs the agent holds.
#[cfg(unix)]
#[tokio::test]
async fn verify_and_wait_need_no_driver_verify_state_and_keep_the_agents_refs() {
    let version = super::super::pin::DRIVER_VERSION;
    let rig = ContractRig::start(version, |log| session_window_script(version, log, NO_VERIFY_STATE)).await;
    let refs = rig.refs().await;
    let agent = rig.sent("get_window_state").last().unwrap()["session"].clone();
    for (method, args, met) in [
        (AppMethod::VerifyState, json!({"role": "button", "name": "go", "timeoutMs": 60}), true),
        (AppMethod::WaitFor, json!({"role": "AXTextField", "value": "old", "timeoutMs": 60}), true),
        (AppMethod::WaitFor, json!({"role": "AXTextField", "value": "other", "timeoutMs": 60}), false),
        (AppMethod::WaitFor, json!({"name": "Count", "value": "12", "timeoutMs": 60}), true),
        (AppMethod::WaitFor, json!({"name": "Missing", "timeoutMs": 0}), false),
        (AppMethod::WaitFor, json!({"name": "Missing", "gone": true, "timeoutMs": 60}), true),
        (AppMethod::WaitFor, json!({"name": "Go", "gone": true, "timeoutMs": 60}), false),
        (AppMethod::WaitFor, json!({"window": "exists", "timeoutMs": 60}), true),
    ] {
        let reply = rig.call(method, args.clone()).await;
        assert_eq!(reply.value["met"], met, "{args}: {}", reply.value);
        assert_eq!(reply.effect, Effect::NotSent);
    }
    assert!(rig.events().iter().all(|e| e.get("called").is_none()), "verify_state reached the driver");
    let sessions: std::collections::HashSet<String> =
        rig.sent("get_window_state").iter().map(|a| a["session"].to_string()).collect();
    assert_eq!(sessions.len(), 2, "the agent's reads and the waits' reads: {sessions:?}");
    // The driver still knows the agent's refs, although the waits read the window many times since.
    let clicked = rig.call(AppMethod::Click, json!({"elementRef": refs[1]})).await;
    assert_eq!(clicked.value["category"], "confirmed", "{}", clicked.value);
    assert_eq!(rig.sent("click").len(), 1, "the ref was not stale: no second try");
    assert_eq!(rig.sent("click")[0]["session"], agent);
}

/// A retired or unknown tool is outside the manifest, takes every app, posts any input, is no read, and is refused for
/// a remote caller.
#[test]
fn retired_and_unknown_tools_fail_closed_everywhere() {
    use crate::cua::manifest::{capability_manifest, manifest_allows_tool, read_only_capability_manifest};
    let app = [AdmittedApp::BundleId("com.apple.TextEdit".into())];
    let scoped = json!({"pid": 42, "window_id": 7});
    for tool in ["verify_state", "run_script", "get_guide", "page", "browser_click", "browser_navigate", "a_tool_of_tomorrow"] {
        assert!(!manifest_allows_tool(&capability_manifest(&app, None), tool), "{tool}");
        assert!(!manifest_allows_tool(&read_only_capability_manifest(&app), tool), "{tool}");
        assert!(crate::cua::manifest::EXCLUDED_TOOLS.iter().all(|(name, _)| *name != tool), "{tool} is still listed");
        assert_eq!(need_for(tool, &scoped, Some("com.apple.TextEdit")), AppNeed::Every, "{tool}");
        let batch = json!({"app_scope": scoped, "steps": [{"tool": tool, "args": scoped}]});
        assert_eq!(need_for("run_steps", &batch, Some("com.apple.TextEdit")), AppNeed::Every, "{tool}");
        assert!(!crate::cua::input_log::is_read(tool), "{tool}");
        assert_eq!(crate::cua::input_log::input_kinds(tool, &json!({})).len(), 2, "{tool}");
        assert!(!crate::cua::lease_messages::is_read_only_call(Some(tool), None), "{tool}");
        let read_only = crate::cua::driver::McpSessionFlags { compact: false, read_only: true };
        assert!(!read_only.allows_tool(tool, &json!({})), "{tool}");
        // verify_state is also the wire name of app.verifyState(), which the host answers itself.
        assert_eq!(is_remote_blocked_tool(tool), tool != "verify_state", "{tool}");
    }
}

/// A driver that lists set_value without delivery_mode refuses the field (macOS), so it goes out only to one that lists it.
#[cfg(unix)]
#[tokio::test]
async fn foreground_set_value_goes_only_to_a_driver_that_lists_delivery_mode() {
    let version = super::super::pin::DRIVER_VERSION;
    for (listed, expected) in [("\"delivery_mode\": {}, ", Some("foreground")), ("", None)] {
        let rig = ContractRig::start(version, |log| {
            let set_value = format!(
                r#""tools": [{{"name": "set_value", "inputSchema": {{"type": "object", "properties": {{{listed}"value": {{}}}}}}}}, {{"#
            );
            session_window_script(version, log, "").replace(r#""tools": [{"#, &set_value)
        })
        .await;
        let refs = rig.refs().await;
        rig.call(AppMethod::SetValue, json!({"elementRef": refs[2], "value": "plain"})).await;
        rig.call(AppMethod::BringToFront, json!({"settle": false})).await;
        let refs = rig.refs().await;
        rig.call(AppMethod::SetValue, json!({"elementRef": refs[2], "value": "front", "foreground": true})).await;
        let sent = rig.sent("set_value");
        assert!(sent[0].get("delivery_mode").is_none(), "{sent:?}");
        assert_eq!(sent.last().unwrap().get("delivery_mode").and_then(Value::as_str), expected, "{sent:?}");
    }
}

/// With screen capture off, a wait that has to read the window is refused before any read unless the driver is known to
/// leave the pixels alone. A wait that only lists windows still runs.
#[cfg(unix)]
#[tokio::test]
async fn with_screen_capture_off_a_wait_reads_only_through_a_driver_without_ocr() {
    let rig = ContractRig::start_with_ocr_listing("", false).await;
    let (_settings, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        enable_computer_screen_capture: false,
        ..goat2_contracts::HostSettings::default()
    });
    rig.engine.attach_settings(rx);
    let reads = rig.sent("get_window_state").len();
    for args in [
        json!({"name": "go", "timeoutMs": 60}),
        json!({"name": "go", "window": "open", "timeoutMs": 60}),
        json!({"name": "go", "gone": true, "timeoutMs": 60}),
    ] {
        let refused = rig.engine.call(bound_ctx(), AppMethod::WaitFor, args.clone()).await.expect_err("refused");
        assert_eq!(refused.code(), "screen_capture_disabled", "{args}");
        assert_eq!(refused.effect(), Effect::NotSent, "{args}");
    }
    assert_eq!(rig.sent("get_window_state").len(), reads, "a refused wait read the window");
    let listed = rig.call(AppMethod::WaitFor, json!({"window": "exists", "timeoutMs": 60})).await;
    assert_eq!(listed.value["met"], true, "{}", listed.value);
}

/// With screen capture off, a wait still reads the window through a driver that lists include_ocr, and every read turns
/// OCR off.
#[cfg(unix)]
#[tokio::test]
async fn with_screen_capture_off_a_wait_turns_ocr_off_in_a_driver_that_lists_it() {
    let rig = ContractRig::start_with_ocr_listing("", true).await;
    let (_settings, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        enable_computer_screen_capture: false,
        ..goat2_contracts::HostSettings::default()
    });
    rig.engine.attach_settings(rx);
    let before = rig.sent("get_window_state").len();
    let found = rig.call(AppMethod::WaitFor, json!({"name": "go", "timeoutMs": 2000})).await;
    assert_eq!(found.value["met"], true, "{}", found.value);
    let sent = rig.sent("get_window_state");
    let reads = &sent[before..];
    assert!(!reads.is_empty(), "the wait did not read the window");
    assert!(reads.iter().all(|a| a["include_ocr"] == json!(false)), "{reads:?}");
}

/// Turning screen capture off while a wait is polling ends it before its next read.
#[cfg(unix)]
#[tokio::test]
async fn screen_capture_turned_off_during_a_wait_stops_its_reads() {
    let rig = ContractRig::start_with_ocr_listing("", false).await;
    let (settings, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    rig.engine.attach_settings(rx);
    let before = rig.sent("get_window_state").len();
    let engine = rig.engine.clone();
    let waiting = tokio::spawn(async move {
        engine.call(bound_ctx(), AppMethod::WaitFor, json!({"name": "Missing", "timeoutMs": 10_000})).await
    });
    rig.until("the wait reads the window", || rig.sent("get_window_state").len() > before).await;
    settings.send_modify(|s| s.enable_computer_screen_capture = false);
    let stopped = waiting.await.unwrap().expect_err("the wait ends");
    assert_eq!(stopped.code(), "screen_capture_disabled");
    assert_eq!(stopped.detail().map(|d| d.as_str()), Some("driver_schema_unverifiable"));
    assert_eq!(stopped.effect(), Effect::NotSent);
}

/// The first wait read finds its session ended, and starting it again takes until ".go" exists.
#[cfg(unix)]
const SESSION_ENDS_IN_A_WAIT: &str = r#"
        if name == "get_window_state" and str(args.get("session")).endswith("-wait") and not os.path.exists(LOG_PATH + ".ended"):
            open(LOG_PATH + ".ended", "w").close()
            send({"jsonrpc":"2.0","id":req_id,"result":err_result({"status":"refused","effect":"refused","refusal":{"code":"session_ended"}},"ended")})
            continue
        if name == "start_session" and os.path.exists(LOG_PATH + ".ended"):
            open(LOG_PATH + ".reviving", "w").close()
            end = time.time() + 10
            while not os.path.exists(LOG_PATH + ".go") and time.time() < end:
                # discipline-allow: test-fixed-sleep the poll interval of a bounded wait for the test's go file
                time.sleep(0.01)
"#;

/// A read is sent again after its ended session was started again. Screen capture turned off meanwhile stops it too.
#[cfg(unix)]
#[tokio::test]
async fn screen_capture_turned_off_while_a_session_restarts_stops_the_second_read() {
    let rig = ContractRig::start_with_ocr_listing(SESSION_ENDS_IN_A_WAIT, false).await;
    let (settings, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    rig.engine.attach_settings(rx);
    let before = rig.sent("get_window_state").len();
    let engine = rig.engine.clone();
    let waiting = tokio::spawn(async move {
        engine.call(bound_ctx(), AppMethod::WaitFor, json!({"name": "go", "timeoutMs": 5_000})).await
    });
    rig.until("the session is started again", || rig.dir.path().join("calls.jsonl.reviving").exists()).await;
    settings.send_modify(|s| s.enable_computer_screen_capture = false);
    std::fs::write(rig.dir.path().join("calls.jsonl.go"), "").unwrap();
    let stopped = waiting.await.unwrap().expect_err("the wait ends");
    assert_eq!(stopped.code(), "screen_capture_disabled");
    assert_eq!(rig.sent("get_window_state").len(), before + 1, "the read was sent again");
}
