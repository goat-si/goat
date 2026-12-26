// A fully covered window that stops reacting: detection, the one recovery, and the refusal.

#[cfg(unix)]
struct FreezeRig {
    dir: tempfile::TempDir,
    engine: CuaAppEngine,
    desk: Arc<Desk>,
    button: Value,
}

#[cfg(unix)]
impl FreezeRig {
    /// cover_width 500 hides the whole window. The picture changes once dir/thawed exists;
    /// bring_to_front creates it when thaws is true.
    async fn start(cover_width: u32, thaws: bool) -> Self {
        let dir = tempfile::Builder::new()
            .prefix("cua-freeze-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let thawed = dir.path().join("thawed");
        let thaw = if thaws { "True" } else { "False" };
        let extra = format!(
            r#"
        import base64
        thawed = {thawed:?}
        picture = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+X2dIAAAAASUVORK5CYII=")
        if name == "list_windows":
            box = lambda w: {{"x":0,"y":0,"width":w,"height":400}}
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"windows":[
                {{"pid":42,"window_id":7,"title":"Doc","layer":0,"z_index":1,"is_on_screen":True,"bounds":box(500)}},
                {{"pid":43,"window_id":8,"title":"Cover","layer":0,"z_index":2,"is_on_screen":True,"bounds":box({cover_width})}},
            ]}})}})
            handled = True
        elif name == "get_window_state" and args.get("display_only"):
            png = picture + (b"B" if os.path.exists(thawed) else b"")
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"pid":42,"window_id":7,"display_only":True,"screenshot_width":1,"screenshot_height":1,"window_bounds":{{"x":0,"y":0,"width":500,"height":400}}}},
                [{{"type":"text","text":"ok"}},{{"type":"image","mimeType":"image/png","data":base64.b64encode(png).decode()}}])}})
            handled = True
        elif name == "get_window_state" and os.path.exists(thawed + "-gone"):
            send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{"code":"window_not_found"}})}})
            handled = True
        elif name == "get_window_state" and os.path.exists(thawed + "-slow"):
            # The host gave up by then, so nobody reads an answer.
            time.sleep(3)  # discipline-allow: test-fixed-sleep a read slower than the picture may take
            handled = True
        elif name == "get_window_state":
            # Like the pinned driver, each read retires the tokens of the one before.
            reads = globals().get("reads", 0) + 1
            globals()["reads"] = reads
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{{"x":0,"y":0,"width":500,"height":400}},
                "screenshot_width":1,"screenshot_height":1,
                # Off macOS a pixel click needs the driver's proof of where this capture's window was.
                "window_basis":{{"snapshot_id":f"basis-{{reads}}","capture_width":1,"capture_height":1,"pid":42,"window_id":7}},
                "tree_markdown":'- [0] AXWindow "Doc"\n  - [1] AXButton "Save"',
                "elements_complete":True,"snapshot_id":"snap-1",
                "elements":[
                    {{"element_index":0,"element_token":f"t0-{{reads}}","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":500,"h":400}}}},
                    {{"element_index":1,"element_token":f"t1-{{reads}}","parent_index":0,"role":"AXButton","label":"Save","identifier":"save","actions":["AXPress"],"frame":{{"x":20,"y":20,"w":80,"h":30}}}}
                ]
            }}, [{{"type":"image","mimeType":"image/png","data":base64.b64encode(picture).decode()}}] if args.get("include_screenshot") else None)}})
            handled = True
        elif name == "click" and args.get("element_token") not in (None, "t1-%d" % globals()["reads"]):
            send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{"code":"stale_element_token","effect":"refused"}})}})
            handled = True
        elif name == "click":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed"}})}})
            handled = True
        elif name == "bring_to_front":
            if {thaw}:
                open(thawed, "w").close()
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed","activated":True}})}})
            handled = True
"#
        );
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let executable = write_fake_mcp_executable(dir.path(), "freeze-driver", &script);
        let launch = DriverLaunch {
            executable,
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
        .expect("bind");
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
        Self {
            dir,
            engine,
            desk,
            button,
        }
    }

    async fn click(&self) -> Result<AppReply, AppError> {
        self.engine
            .call(
                startup_ctx_from(bound_ctx()),
                AppMethod::Click,
                json!({"elementRef": self.button}),
            )
            .await
    }

    fn sent(&self, tool: &str) -> usize {
        std::fs::read_to_string(self.dir.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .filter(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == tool)
            .count()
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_frozen_covered_window_is_refused_without_foreground_approval() {
    let rig = FreezeRig::start(500, true).await;
    rig.click().await.expect("the first unchanged write is only counted");
    let second = rig.click().await.expect_err("the second one latches");
    assert_eq!(second.code(), "silent_freeze_occluded");
    assert_eq!(second.effect(), Effect::Unknown, "that click was already sent");
    let third = rig.click().await.expect_err("latched");
    assert_eq!(third.code(), "silent_freeze_occluded");
    assert_eq!(third.effect(), Effect::NotSent);
    assert_eq!((rig.sent("click"), rig.sent("bring_to_front")), (2, 0));
}

#[cfg(unix)]
#[tokio::test]
async fn an_approved_recovery_thaws_the_window_once() {
    let rig = FreezeRig::start(500, true).await;
    rig.desk
        .foreground_allowed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let other = (bound_ctx().thread, bound_ctx().run_id, 99);
    let mut inner = rig.engine.inner.lock().await;
    inner.foreground_window_leases.insert(other.clone());
    drop(inner);
    rig.click().await.expect("counted");
    let recovered = rig.click().await.expect("the recovery brought the window back");
    assert_eq!(recovered.value["foregroundEscalationAttempted"], true);
    assert_eq!(recovered.value["category"], "unverifiable", "a repaint is no proof");
    assert_eq!(recovered.effect, Effect::Unknown);
    assert_eq!((rig.sent("click"), rig.sent("bring_to_front")), (2, 1));
    let inner = rig.engine.inner.lock().await;
    assert_eq!(
        inner.foreground_window_leases,
        HashSet::from([other]),
        "the recovery keeps no lease on this window and takes none from another"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_recovery_is_not_repeated() {
    let rig = FreezeRig::start(500, false).await;
    rig.desk
        .foreground_allowed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    rig.click().await.expect("counted");
    for _ in 0..3 {
        let refused = rig.click().await.expect_err("still frozen");
        assert_eq!(refused.code(), "silent_freeze_occluded");
    }
    assert_eq!((rig.sent("click"), rig.sent("bring_to_front")), (2, 1));
}

#[cfg(unix)]
#[tokio::test]
async fn a_partly_covered_window_is_never_latched() {
    let rig = FreezeRig::start(499, false).await;
    for _ in 0..4 {
        rig.click().await.expect("visible windows are left alone");
    }
    assert_eq!(rig.sent("click"), 4);
}

#[cfg(unix)]
#[tokio::test]
async fn a_latched_window_refuses_every_other_input_path() {
    let rig = FreezeRig::start(500, false).await;
    rig.click().await.expect("counted");
    rig.click().await.expect_err("latched");
    for (method, args) in [
        (AppMethod::PressKey, json!({"key": "a"})),
        (AppMethod::InvokeMenu, json!({"path": ["File", "Save"]})),
        (
            AppMethod::SelectText,
            json!({"elementRef": rig.button, "text": "Save"}),
        ),
    ] {
        let refused = rig
            .engine
            .call(startup_ctx_from(bound_ctx()), method, args)
            .await
            .expect_err("latched");
        assert_eq!(refused.effect(), Effect::NotSent, "{method:?}");
        assert_eq!(refused.code(), "silent_freeze_occluded", "{method:?}");
    }
    let context = startup_ctx_from(bound_ctx());
    let mut inner = rig.engine.inner.lock().await;
    let secret = rig
        .engine
        .prepare_secret_fill_context(&mut inner, &context, &Map::new())
        .await
        .expect_err("latched");
    assert_eq!(secret.code(), "silent_freeze_occluded");
    assert_eq!(
        (rig.sent("press_key"), rig.sent("invoke_menu"), rig.sent("select_text")),
        (0, 0, 0)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn references_outlive_the_detectors_own_read() {
    let rig = FreezeRig::start(500, false).await;
    rig.click().await.expect("counted, and the tree was read again");
    let context = startup_ctx_from(bound_ctx());
    let key = CuaAppEngine::bound_key(&context).unwrap();
    let inner = rig.engine.inner.lock().await;
    let bound = &inner.bound[&key];
    let index = &inner.observations[&context.thread].index;
    let token = index
        .resolve_element(&crate::cua::desktop::observations::ElementRef {
            id: rig.button["id"].as_str().unwrap().into(),
            target_id: rig.button["targetId"].as_str().unwrap().into(),
            observation_id: rig.button["observationId"].as_str().unwrap().into(),
            surface_generation: rig.button["surfaceGeneration"].as_u64().unwrap(),
        })
        .expect("the agent's reference still resolves");
    assert_ne!(token, "t1-1", "the driver retired the first token");
    assert!(bound.elements_by_token.as_ref().unwrap().contains_key(token));
    assert!(bound.frames.as_ref().unwrap().get(token).is_some());
    assert!(bound.frames_outdated, "where things are is still from before the click");
}

#[cfg(unix)]
#[tokio::test]
async fn keys_to_a_covered_window_are_not_batched() {
    let batch = async |cover: u32| {
        let rig = FreezeRig::start(cover, false).await;
        let keys = [20, 21].map(|id| {
            let mut context = bound_ctx();
            context.call_id = id;
            (context, json!({"key": "2"}))
        });
        let batched = rig.engine.call_press_key_batch(&keys).await.is_some();
        (batched, rig.sent("run_steps"), rig.sent("press_key"))
    };
    assert_eq!(batch(500).await, (false, 0, 0));
    assert_eq!(batch(10).await, (true, 1, 0));
}

#[cfg(unix)]
#[tokio::test]
async fn the_settle_tool_joins_the_manifest_only_when_advertised() {
    let rig = FreezeRig::start(10, false).await;
    let inner = rig.engine.inner.lock().await;
    let driver = inner.driver.as_ref().unwrap();
    let tool = crate::cua::capabilities::WAIT_FOR_WINDOW_SETTLE_TOOL;
    let mut caps = driver.probe_capabilities().await;
    assert!(!driver.allow_advertised_settle(&caps));
    assert!(!driver.manifest_allows_tool(tool));
    caps.native_wait_for_window_settle = true;
    assert!(driver.allow_advertised_settle(&caps));
    assert!(driver.manifest_allows_tool(tool));
    assert!(driver.manifest_allows_tool("click"), "the rest of the manifest stays");
    let applied = driver.manifest_sha256();
    assert!(driver.allow_advertised_settle(&caps));
    assert_eq!(driver.manifest_sha256(), applied, "a second call writes nothing");
}
