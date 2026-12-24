// waitForSettle through GOAT's helper: the helper answers the wait itself, its reads retire the agent's
// element tokens, and a wait that ends without handing its read over must not lock the window out.

/// A fake helper that serves wait_for_window_settle. mode is how the wait ends: "noisy" hands the
/// final read over; "pending" keeps it back, is busy for two more calls and then refuses all but a
/// read of the window in the same session; "stuck" is "pending" with a read that never succeeds,
/// "hung" with one that never answers. "denied" refuses the wait.
#[cfg(unix)]
struct SettleRig {
    dir: tempfile::TempDir,
    engine: CuaAppEngine,
    desk: Arc<Desk>,
    button: Value,
}

#[cfg(unix)]
impl SettleRig {
    async fn start(mode: &str, advertises_ceiling: bool) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("cua-settle-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = r#"
        g = globals()
        g.setdefault("reads", 0); g.setdefault("busy", 0); g.setdefault("fence", None)
        def refuse(code):
            send({"jsonrpc":"2.0","id":req_id,"result":err_result({"code":code,"effect":"refused"})})
        def tree(**more):
            g["reads"] += 1
            return {"pid":42,"window_id":7,"window_title":"Doc","snapshot_id":"snap-%d" % g["reads"],
                "window_bounds":{"x":0,"y":0,"width":500,"height":400},"elements_complete":True,
                "elements":[
                    {"element_index":0,"element_token":"t0-%d" % g["reads"],"role":"AXWindow","label":"Doc","depth":0,"frame":{"x":0,"y":0,"w":500,"h":400}},
                    {"element_index":1,"element_token":"t1-%d" % g["reads"],"parent_index":0,"depth":1,"role":"AXButton","label":"Save","identifier":"save","actions":["AXPress"],"frame":{"x":20,"y":20,"w":80,"h":30}}
                ], **more}
        reading = name == "get_window_state" and args.get("session") == g["fence"]
        if name in ("get_window_state", "click", "invoke_menu", "wait_for_window_settle") and g["busy"] > 0:
            g["busy"] -= 1
            refuse("busy"); handled = True
        elif MODE == "hung" and reading and g["fence"] is not None:
            handled = True
        elif MODE == "denied" and name == "wait_for_window_settle":
            refuse("app_not_approved"); handled = True
        elif name in ("get_window_state", "click", "invoke_menu") and g["fence"] is not None and not (reading and MODE != "stuck"):
            refuse("fresh_observation_required"); handled = True
        elif name == "get_window_state":
            g["fence"] = None
            markdown = '- [0] AXWindow "Doc"\n  - [1] AXButton "Save"'
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result(tree(tree_markdown=markdown))}); handled = True
        elif name == "click" and args.get("element_token") != "t1-%d" % g["reads"]:
            refuse("stale_element_token"); handled = True
        elif name in ("click", "invoke_menu", "bring_to_front"):
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"effect":"confirmed"})}); handled = True
        elif name == "wait_for_window_settle":
            tree()
            settle = {"outcome":"settled","reason":"noisy_ceiling","quiet_ms":80,"observed_quiet_ms":90,"coverage":["AXValueChanged"]}
            if MODE == "noisy":
                state = tree(settle=settle, sample={"unavailable":False})
            else:
                g["busy"] = 2; g["fence"] = args.get("session", "")
                settle.update(outcome="pending", reason="deadline")
                state = {"pid":42,"window_id":7,"settle":settle,"sample":{"unavailable":True,"reason":"deadline"}}
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result(state)}); handled = True
"#
        .replace("MODE", &format!("{mode:?}"));
        let script = fake_mcp_driver_script(
            super::super::pin::DRIVER_VERSION,
            Some("si.goat.goat2.dev.computer-use"),
            &log,
            &extra,
        );
        // The stdio listing; the daemon one is indented further.
        let listed = "\n                    \"tools\": [{\n";
        assert!(script.contains(listed), "fake driver tool list changed shape");
        let ceiling = if advertises_ceiling { "\"noisy_ceiling_ms\":{}," } else { "" };
        let settle_tool = format!(
            "\n                    \"tools\": [{{\"name\":\"wait_for_window_settle\",\"description\":\"wait\",\"inputSchema\":{{\"type\":\"object\",\"properties\":{{\"pid\":{{}},\"window_id\":{{}},\"session\":{{}},\"quiet_ms\":{{}},{ceiling}\"timeout_ms\":{{}}}}}}}}, {{\n"
        );
        let script = script.replacen(listed, &settle_tool, 1);
        let executable = write_fake_mcp_executable(dir.path(), "fake-helper-settle", &script);
        let helper = super::super::driver::HelperApp {
            app: dir.path().join("FakeHelper.app"),
            executable,
            bundle_id: "si.goat.goat2.dev.computer-use".to_owned(),
            source: super::super::helper::HelperSource::Bundled,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let launch = DriverLaunch::through(helper, dir.path().join("cua"));
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
        bind_escape_tap_helper(&engine, &log).await;
        let seen = engine
            .call(startup_ctx_from(bound_ctx()), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        let button = seen.value["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["index"] == 1)
            .unwrap()["ref"]
            .clone();
        Self { dir, engine, desk, button }
    }

    async fn send(&self, method: AppMethod, args: Value) -> Result<AppReply, AppError> {
        self.engine
            .call(startup_ctx_from(bound_ctx()), method, args)
            .await
    }

    async fn click(&self, wait: Value) -> AppReply {
        let args = json!({"elementRef": self.button, "waitForSettle": wait});
        self.send(AppMethod::Click, args).await.expect("click")
    }

    /// The arguments of every call of one tool, in order.
    fn sent(&self, tool: &str) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|call| call["tool"] == tool)
            .map(|call| call["args"].clone())
            .collect()
    }
}

#[cfg(unix)]
#[tokio::test]
async fn an_explicit_settle_runs_in_the_helper_and_keeps_the_agents_references() {
    let rig = SettleRig::start("noisy", true).await;
    let first = rig.click(json!({"noisyCeilingMs": 300})).await;
    assert_eq!(first.value["category"], "confirmed", "{:?}", first.value);
    let settle = &first.value["settle"];
    assert_eq!(
        (&settle["settled"], &settle["reason"], &settle["settleMode"]),
        (&json!(true), &json!("noisy_ceiling"), &json!(if cfg!(windows) { "uia_native" } else { "native" }))
    );
    let asked = &rig.sent("wait_for_window_settle")[0];
    assert_eq!(asked["quiet_ms"], 80);
    assert_eq!(asked["noisy_ceiling_ms"], 300);
    let reads = rig.sent("get_window_state");
    assert_eq!(asked["session"], reads[0]["session"], "recovery reads must match the wait's session");
    if cfg!(target_os = "macos") {
        assert_eq!(rig.sent("click")[0]["post_action_wait"], "none", "the host does the waiting");
    } else {
        assert!(
            rig.sent("click")[0].get("post_action_wait").is_none(),
            "post_action_wait is macOS-only (engine/input.rs only calls without_window_watch on macOS)"
        );
    }
    {
        let key = CuaAppEngine::bound_key(&bound_ctx()).unwrap();
        let inner = rig.engine.inner.lock().await;
        assert!(
            !inner.bound[&key].needs_settle_before_capture,
            "90 ms without an event stand in for the fixed wait before the next read"
        );
    }
    // The wait read the window twice, so the first token is gone. The same reference still works,
    // without another read.
    let second = rig.click(json!(false)).await;
    assert_eq!(second.value["category"], "confirmed", "{:?}", second.value);
    assert!(second.value.get("settle").is_none());
    let tokens: Vec<_> = rig.sent("click").iter().map(|c| c["element_token"].clone()).collect();
    assert_eq!(tokens, [json!("t1-1"), json!("t1-3")]);
    assert_eq!(rig.sent("get_window_state").len(), reads.len(), "no extra read");
}

#[cfg(unix)]
#[tokio::test]
async fn an_unfinished_settle_does_not_lock_the_window_out() {
    let rig = SettleRig::start("pending", true).await;
    let first = rig.click(json!(true)).await;
    assert_eq!(first.value["settle"]["outcome"], "pending");
    let next = rig.click(json!(false)).await;
    assert_eq!(next.value["category"], "confirmed", "{:?}", next.value);
    let inner = rig.engine.inner.lock().await;
    assert!(!inner.session_recycle_pending);
}

#[cfg(unix)]
#[tokio::test]
async fn a_settle_whose_window_cannot_be_read_again_starts_a_new_session() {
    let rig = SettleRig::start("stuck", true).await;
    let first = rig.click(json!(true)).await;
    assert_eq!(first.value["settle"]["outcome"], "pending");
    let inner = rig.engine.inner.lock().await;
    assert!(inner.session_recycle_pending, "the helper would refuse every other window too");
}

/// The click landed, so its result must not wait for an app that stopped answering.
#[cfg(unix)]
#[tokio::test]
async fn a_window_that_stops_answering_does_not_hold_the_input_back() {
    let rig = SettleRig::start("hung", true).await;
    let started = std::time::Instant::now();
    let clicked = rig.click(json!(true)).await;
    assert_eq!(clicked.value["category"], "confirmed", "{:?}", clicked.value);
    assert_eq!(clicked.value["settle"]["outcome"], "pending");
    assert!(started.elapsed() < Duration::from_secs(15), "the call had 30 s left");
    assert!(rig.engine.inner.lock().await.session_recycle_pending);
}

#[cfg(unix)]
#[tokio::test]
async fn a_wait_the_helper_refuses_says_why() {
    let rig = SettleRig::start("denied", true).await;
    let clicked = rig.click(json!(true)).await;
    let settle = &clicked.value["settle"];
    assert_eq!(settle["settleMode"], "bounded_poll", "{settle}");
    assert_eq!(settle["nativeReason"], "app_not_approved", "{settle}");
}

#[cfg(unix)]
#[tokio::test]
async fn menus_settle_and_only_a_request_reaches_the_helper() {
    let rig = SettleRig::start("noisy", true).await;
    let args = json!({"path": ["File", "New"], "waitForSettle": true});
    let menu = rig.send(AppMethod::InvokeMenu, args).await.expect("menu");
    assert_eq!(menu.value["settle"]["reason"], "noisy_ceiling", "{:?}", menu.value);
    assert_eq!(rig.sent("wait_for_window_settle").len(), 1);
    rig.desk.full_access.store(true, std::sync::atomic::Ordering::SeqCst);
    let raised = rig.send(AppMethod::BringToFront, json!({})).await.expect("raise");
    assert_eq!(raised.value["settle"]["settleMode"], "bounded_poll", "{:?}", raised.value);
    assert_eq!(rig.sent("wait_for_window_settle").len(), 1);

    // An older helper refuses the ceiling as an unknown argument, so it is not asked at all.
    let older = SettleRig::start("noisy", false).await;
    let clicked = older.click(json!(true)).await;
    assert_eq!(clicked.value["settle"]["settleMode"], "bounded_poll", "{:?}", clicked.value);
    assert!(older.sent("wait_for_window_settle").is_empty());
}
