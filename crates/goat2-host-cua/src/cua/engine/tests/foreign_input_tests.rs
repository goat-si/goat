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
            getattr(time, "sleep")(3)  # slow read intentionally exceeds capture deadline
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
                "elements_complete":False,"observation_incomplete_reasons":[{{"kind":"unknown","detail":"not_asserted"}}],"snapshot_id":"snap-1",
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

// Another thread, or a person in the live view, uses an app between this thread's look at it and
// its next input.

#[cfg(unix)]
fn other_thread_ctx() -> AppCallCtx {
    let mut context = startup_ctx_from(bound_ctx());
    context.thread = ThreadId::new("thread-b");
    context.run_id = RunId::new("run-b");
    context.cell_id = "cell-b".into();
    context
}

/// This thread bound the same window again in a later cell.
#[cfg(unix)]
fn rebound_ctx() -> AppCallCtx {
    let mut context = startup_ctx_from(bound_ctx());
    context.cell_id = "cell-2".into();
    context.target_ref = Some(
        json!({"id": "t2", "kind": "app", "environmentId": "e", "runId": "run-1", "turnId": "turn-1", "generation": 1}),
    );
    context
}

#[cfg(unix)]
async fn bind_again(rig: &FreezeRig, mut context: AppCallCtx) {
    context.binding = None;
    context.target_ref = None;
    rig.engine
        .call(
            context,
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind");
}

#[cfg(unix)]
async fn other_thread_acts(rig: &FreezeRig) {
    bind_again(rig, other_thread_ctx()).await;
    rig.engine
        .call(other_thread_ctx(), AppMethod::PressKey, json!({"key": "down"}))
        .await
        .expect("the other thread's key");
    // Its turn ends, and its hold on the app with it.
    rig.engine
        .inner
        .lock()
        .await
        .leases
        .release_thread(&ThreadId::new("thread-b"));
}

#[cfg(unix)]
async fn looked_rig() -> (FreezeRig, Value) {
    let rig = FreezeRig::start(10, false).await;
    rig.desk
        .foreground_allowed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let region = take_picture(&rig, json!({})).await;
    (rig, region)
}

#[cfg(unix)]
async fn take_picture(rig: &FreezeRig, args: Value) -> Value {
    rig.engine
        .call(startup_ctx_from(bound_ctx()), AppMethod::Screenshot, args)
        .await
        .expect("screenshot");
    let key = CuaAppEngine::bound_key(&bound_ctx()).unwrap();
    let inner = rig.engine.inner.lock().await;
    inner.bound[&key]
        .latest_screenshot
        .as_ref()
        .map_or(Value::Null, |shot| json!(shot.region_id))
}

#[cfg(unix)]
async fn read_tree(rig: &mut FreezeRig, args: Value) {
    let seen = rig
        .engine
        .call(startup_ctx_from(bound_ctx()), AppMethod::GetWindowState, args)
        .await
        .expect("observe");
    if let Some(button) = seen.value["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|e| e["index"] == 1)
    {
        rig.button = button["ref"].clone();
    }
}

#[cfg(unix)]
fn assert_stale(what: &str, answer: Result<AppReply, AppError>) {
    let error = match answer {
        Ok(reply) => panic!("{what} went through: {}", reply.value),
        Err(error) => error,
    };
    assert_eq!(error.code(), "stale_reference", "{what}: {error:?}");
    assert!(error.nothing_sent(), "{what}");
}

#[cfg(unix)]
#[tokio::test]
async fn nothing_goes_by_a_look_from_before_another_threads_input() {
    let (rig, _) = looked_rig().await;
    other_thread_acts(&rig).await;
    let before = (rig.sent("click"), rig.sent("press_key"), rig.sent("invoke_menu"));
    let act = async |context: AppCallCtx, method: AppMethod, args: Value| {
        rig.engine.call(context, method, args).await
    };
    let own = || startup_ctx_from(bound_ctx());
    assert_stale("an element", rig.click().await);
    assert_stale("a pixel", act(own(), AppMethod::Click, json!({"x": 0, "y": 0})).await);
    assert_stale("a key", act(own(), AppMethod::PressKey, json!({"key": "Return"})).await);
    assert_stale("typing", act(own(), AppMethod::TypeText, json!({"text": "a"})).await);
    let menu = json!({"path": ["File", "Move to Trash"]});
    assert_stale("a menu command", act(own(), AppMethod::InvokeMenu, menu.clone()).await);

    act(own(), AppMethod::BringToFront, json!({"settle": false}))
        .await
        .expect("bringToFront relies on nothing seen");
    assert_stale("a key after it", act(own(), AppMethod::PressKey, json!({"key": "a"})).await);

    bind_again(&rig, rebound_ctx()).await;
    assert_stale(
        "a key after binding again",
        act(rebound_ctx(), AppMethod::PressKey, json!({"key": "a"})).await,
    );
    assert_stale(
        "a menu command after binding again",
        act(rebound_ctx(), AppMethod::InvokeMenu, menu).await,
    );

    let step = |id: u64| {
        let mut context = own();
        context.call_id = id;
        (context, json!({"key": "a"}))
    };
    if let Some(answers) = rig.engine.call_press_key_batch(&[step(20), step(21)]).await {
        for answer in answers {
            assert!(answer.is_err_and(|e| e.nothing_sent()), "a batch step");
        }
    }
    let key = CuaAppEngine::bound_key(&bound_ctx()).unwrap();
    let mut inner = rig.engine.inner.lock().await;
    assert_stale(
        "a secret",
        rig.engine
            .prepare_secret_fill_context(&mut inner, &own(), &Map::new())
            .await
            .map(|_| unreachable!("a secret was let through")),
    );
    // selectOption has its own check on where things are; the other input alone must be enough.
    let bound = inner.bound.get_mut(&key).unwrap();
    bound.frames_outdated = false;
    for element in bound.elements_by_token.as_mut().unwrap().values_mut() {
        element.role = "AXPopUpButton".into();
    }
    assert_stale(
        "an option",
        CuaAppEngine::option_params(
            &mut inner,
            &own(),
            &key,
            &json!({"elementRef": rig.button, "title": "Red"}),
        )
        .map(|_| unreachable!("an option was let through")),
    );
    drop(inner);
    assert_eq!(
        (rig.sent("click"), rig.sent("press_key"), rig.sent("invoke_menu")),
        before,
        "nothing reached the driver"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_tree_renews_elements_and_keys_but_no_old_picture() {
    let (mut rig, _) = looked_rig().await;
    other_thread_acts(&rig).await;
    read_tree(&mut rig, json!({"mode": "query", "query": {"name": "Save"}})).await;
    assert_stale("an element after a query", rig.click().await);
    read_tree(&mut rig, json!({})).await;
    rig.click().await.expect("an element of the new tree");
    let own = || startup_ctx_from(bound_ctx());
    rig.engine
        .call(own(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("a key after a new tree");
    assert_stale(
        "a pixel of the old picture",
        rig.engine
            .call(own(), AppMethod::Click, json!({"x": 0, "y": 0}))
            .await,
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_picture_renews_its_own_points_and_keys_only() {
    let (rig, old) = looked_rig().await;
    other_thread_acts(&rig).await;
    let own = || startup_ctx_from(bound_ctx());
    let new = take_picture(&rig, json!({})).await;
    assert_ne!(old, new);
    assert_stale(
        "a pixel that names the old picture",
        rig.engine
            .call(own(), AppMethod::Click, json!({"x": 0, "y": 0, "regionId": old}))
            .await,
    );
    assert_stale("an element of the old tree", rig.click().await);
    for args in [json!({"x": 0, "y": 0}), json!({"x": 0, "y": 0, "regionId": new})] {
        rig.engine
            .call(own(), AppMethod::Click, args)
            .await
            .expect("a pixel of the new picture");
    }
    assert_eq!(rig.sent("click"), 2, "only the new picture's pixels were clicked");
    rig.engine
        .call(own(), AppMethod::PressKey, json!({"key": "a"}))
        .await
        .expect("a key after a new picture");
}

#[cfg(unix)]
#[tokio::test]
async fn a_threads_own_input_never_makes_its_look_old() {
    let (rig, _) = looked_rig().await;
    rig.click().await.expect("the first input");
    let mut later = startup_ctx_from(bound_ctx());
    later.cell_id = "cell-2".into();
    for (method, args) in [
        (AppMethod::Click, json!({"elementRef": rig.button})),
        (AppMethod::Click, json!({"x": 0, "y": 0})),
        (AppMethod::PressKey, json!({"key": "a"})),
    ] {
        rig.engine
            .call(later.clone(), method, args)
            .await
            .expect("the thread's own input came first");
    }
}

#[test]
fn a_persons_input_counts_and_another_apps_does_not() {
    use foreign_input::{ForeignInputs, InputSource, SeenRead};
    let thread = ThreadId::new("thread-a");
    let mut bound = BoundWindow::new(json!({"id": "t1", "generation": 1}), 42, 7, "App".into());
    let mut inputs = ForeignInputs::default();
    let key = json!({"key": "a"}).as_object().unwrap().clone();
    let found = json!({"x": 10.0, "y": 20.0, "coordinate_space": "window_points"});
    let found = found.as_object().unwrap().clone();
    inputs.note_input(42, InputSource::Person);
    assert!(
        inputs.check(&thread, &bound, "press_key", &key).is_ok(),
        "nothing was seen yet, so nothing seen is old"
    );
    inputs.note_read(&thread, &mut bound, SeenRead::Tree);
    inputs.note_input(43, InputSource::Thread(ThreadId::new("thread-b")));
    inputs.note_input(42, InputSource::Thread(thread.clone()));
    assert!(inputs.check(&thread, &bound, "press_key", &key).is_ok());
    inputs.note_input(42, InputSource::Person);
    assert!(inputs.check(&thread, &bound, "press_key", &key).is_err());
    assert!(inputs.check(&thread, &bound, "bring_to_front", &key).is_ok());
    // A drag between two elements goes by the elements, as a click on one does.
    let mut rebound = BoundWindow::new(json!({"id": "t2", "generation": 1}), 42, 7, "App".into());
    inputs.note_read(&thread, &mut rebound, SeenRead::PartOfTree);
    let end = json!({"elementRef": {"id": "e1"}});
    let drag = json!({"fromEnd": end, "toEnd": end});
    let drag = drag.as_object().unwrap();
    assert!(inputs.check(&thread, &rebound, "drag", drag).is_ok());
    assert!(inputs.check(&thread, &bound, "drag", drag).is_err());
    // findText measures its points on a picture of its own.
    assert!(inputs.check(&thread, &bound, "click", &found).is_err());
    inputs.note_read(&thread, &mut bound, SeenRead::Found(vec![(10.0, 20.0)]));
    assert!(inputs.check(&thread, &bound, "click", &found).is_ok());
    let mut elsewhere = found.clone();
    elsewhere.insert("x".into(), json!(11.0));
    assert!(inputs.check(&thread, &bound, "click", &elsewhere).is_err());
    assert!(inputs.check(&thread, &bound, "press_key", &key).is_err());
    inputs.note_input(42, InputSource::Person);
    assert!(inputs.check(&thread, &bound, "click", &found).is_err());
}

/// A window point comes from a tree the thread read, whichever binding it is sent through.
#[cfg(unix)]
#[tokio::test]
async fn a_window_point_of_an_old_tree_stays_old_after_binding_again() {
    let (rig, _) = looked_rig().await;
    other_thread_acts(&rig).await;
    bind_again(&rig, rebound_ctx()).await;
    rig.engine
        .call(rebound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    assert_stale(
        "a window point",
        rig.engine
            .call(
                rebound_ctx(),
                AppMethod::Click,
                json!({"x": 20, "y": 20, "coordinate_space": "window_points"}),
            )
            .await,
    );
}

/// Observing a sheet can move the binding to its window. The look still counts for the sheet.
#[cfg(unix)]
#[tokio::test]
async fn a_look_that_moved_to_another_window_counts_for_the_window_it_was_asked_of() {
    let (rig, _) = looked_rig().await;
    let context = bound_ctx();
    let key = CuaAppEngine::bound_key(&context).unwrap();
    let mut inner = rig.engine.inner.lock().await;
    let sheet = inner.bound[&key].clone();
    inner.foreign = Default::default();
    inner.bound.get_mut(&key).unwrap().window_id = 9;
    inner.note_seen(&context, foreign_input::SeenRead::Tree);
    inner
        .foreign
        .note_input(42, foreign_input::InputSource::Person);
    let press = Map::from_iter([("key".to_owned(), json!("a"))]);
    let checked = inner
        .foreign
        .check(&context.thread, &sheet, "press_key", &press);
    assert!(checked.is_err(), "the sheet was seen before the person's input");
}
