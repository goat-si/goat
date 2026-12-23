// Pixels of the delivered window picture through the whole engine: capture, shrink or crop, input,
// and what the driver is asked to do.

/// A 1600x1000 pt window whose capture is 3200x2000 px.
#[cfg(unix)]
async fn shot_points_fixture() -> (CuaAppEngine, tempfile::TempDir) {
    use base64::Engine as _;
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("shot-calls.jsonl");
    let mut png = Vec::new();
    image::RgbImage::from_pixel(3200, 2000, image::Rgb([200, 210, 220]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let png = base64::engine::general_purpose::STANDARD.encode(png);
    let extra = format!(
        r#"
        PNG = {png:?}
        def picture(structured):
            send({{"jsonrpc":"2.0","id":req_id,"result":{{"content":[{{"type":"image","mimeType":"image/png","data":PNG}}],"structuredContent":structured,"isError":False}}}})
        if name == "list_apps":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"apps":[{{"pid":42,"name":"Notes","bundle_id":"com.example.Notes"}}]}})}})
            handled = True
        elif name == "get_window_state" and args.get("include_screenshot"):
            picture({{"pid":42,"window_id":7,"window_title":"Notes","snapshot_id":"snap-1","window_bounds":{{"x":10,"y":20,"width":1600,"height":1000}},"screenshot_width":3200,"screenshot_height":2000,"screenshot_scale":2,"window_basis":{{"snapshot_id":"basis-1","capture_width":3200,"capture_height":2000,"pid":42,"window_id":7}}}})
            handled = True
        elif name == "get_window_state":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"pid":42,"window_id":7,"window_title":"Notes","window_bounds":{{"x":10,"y":20,"width":1600,"height":1000}},"tree_markdown":"- [0] AXWindow \"Notes\"","elements_complete":True,"snapshot_id":"snap-1","elements":[{{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Notes","frame":{{"x":10,"y":20,"w":1600,"h":1000}}}}]}})}})
            handled = True
        elif name == "zoom":
            picture({{"source_snapshot_id":"snap-1"}})
            handled = True
        elif name in ("click", "drag", "scroll"):
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"status":"ok","dispatched":True,"effect":"confirmed"}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "shot-driver", &script);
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
            json!({"bundle_id":"com.example.Notes","window_id":7}),
        ),
    )
    .await
    .expect("bind");
    (engine, dir)
}

#[cfg(unix)]
fn last_shot_call(dir: &tempfile::TempDir, tool: &str) -> Value {
    std::fs::read_to_string(dir.path().join("shot-calls.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .rfind(|call| call["tool"] == tool)
        .map(|call| call["args"].clone())
        .unwrap_or(Value::Null)
}

/// Whether the driver was given this window point: in points on macOS, in capture pixels elsewhere.
#[cfg(unix)]
fn assert_sent_to(args: &Value, keys: (&str, &str), point: (f64, f64)) {
    let per_point = if cfg!(target_os = "macos") {
        assert_eq!(args["coordinate_space"], "window_points", "{args}");
        1.0
    } else {
        assert_eq!(args["snapshot_id"], "basis-1", "{args}");
        2.0
    };
    let sent = (args[keys.0].as_f64(), args[keys.1].as_f64());
    assert_eq!(
        sent,
        (Some(point.0 * per_point), Some(point.1 * per_point)),
        "{args}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn pixels_of_the_delivered_window_picture_reach_the_point_they_show() {
    let (engine, dir) = shot_points_fixture().await;
    let shoot = async |args: Value| {
        engine
            .call(bound_ctx(), AppMethod::Screenshot, args)
            .await
            .expect("screenshot")
    };
    let send = async |method: AppMethod, args: Value| {
        engine
            .call(bound_ctx(), method, args)
            .await
            .expect("dispatched")
    };

    let whole = shoot(json!({})).await;
    assert_eq!(whole.value["pixelWidth"], 1280, "{}", whole.value);
    assert_eq!(whole.value["pixelHeight"], 800);
    assert_eq!(whole.value["sourceWidth"], 3200);
    let whole_id = whole.value["regionId"].clone();
    send(
        AppMethod::Click,
        json!({"x": 640, "y": 400, "regionId": whole_id}),
    )
    .await;
    assert_sent_to(&last_shot_call(&dir, "click"), ("x", "y"), (800.0, 500.0));
    send(
        AppMethod::Drag,
        json!({"from_x": 64, "from_y": 80, "to_x": 1272, "to_y": 792, "regionId": whole_id}),
    )
    .await;
    let drag = last_shot_call(&dir, "drag");
    assert_sent_to(&drag, ("from_x", "from_y"), (80.0, 100.0));
    assert_sent_to(&drag, ("to_x", "to_y"), (1590.0, 990.0));

    let half = shoot(json!({"scale": 0.5})).await;
    assert_eq!(half.value["pixelWidth"], 800);
    // An ephemeral capture that is not delivered was never recorded: the earlier picture stays.
    let outside_window = json!({"x": 5000, "y": 0, "width": 50, "height": 50});
    let refused = engine
        .call(
            bound_ctx(),
            AppMethod::Screenshot,
            json!({"ephemeral": true, "crop": outside_window}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "invalid_argument");
    send(AppMethod::Click, json!({"x": 100, "y": 50})).await;
    assert_sent_to(&last_shot_call(&dir, "click"), ("x", "y"), (200.0, 100.0));

    let crop = shoot(json!({"crop": {"x": 1000, "y": 600, "width": 300, "height": 200}})).await;
    assert_eq!(
        crop.value["crop"],
        json!({"x": 1000, "y": 600, "width": 300, "height": 200})
    );
    assert_eq!(crop.value["pixelWidth"], 600);
    send(
        AppMethod::Scroll,
        json!({"x": 300, "y": 200, "direction": "down", "amount": 1, "regionId": crop.value["regionId"]}),
    )
    .await;
    assert_sent_to(&last_shot_call(&dir, "scroll"), ("x", "y"), (1150.0, 700.0));
    // The driver's own cached crop is asked for in capture pixels of what the crop shows.
    let zoom = shoot(json!({"cached_zoom": true, "x1": 0, "y1": 0, "x2": 100, "y2": 100})).await;
    let asked = last_shot_call(&dir, "zoom");
    assert_eq!(
        (&asked["x1"], &asked["y1"], &asked["x2"], &asked["y2"]),
        (
            &json!(2000.0),
            &json!(1200.0),
            &json!(2100.0),
            &json!(1300.0)
        )
    );
    assert_eq!(zoom.value["clickable"], false);
    // Its pixels have no place: a point that names no picture is refused, a named one still works.
    let clicks = last_shot_call(&dir, "click");
    let refused = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 5, "y": 5}))
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "stale_reference");
    assert!(refused.nothing_sent());
    assert_eq!(last_shot_call(&dir, "click"), clicks);
    let outside = engine
        .call(
            bound_ctx(),
            AppMethod::Click,
            json!({"x": 1300, "y": 5, "regionId": whole_id}),
        )
        .await
        .unwrap_err();
    assert_eq!(outside.code(), "invalid_argument");
    assert_eq!(last_shot_call(&dir, "click"), clicks);

    // A recorded capture that is not delivered leaves no picture for a point that names none.
    shoot(json!({})).await;
    engine
        .call(
            bound_ctx(),
            AppMethod::Screenshot,
            json!({"crop": outside_window}),
        )
        .await
        .unwrap_err();
    let refused = engine
        .call(bound_ctx(), AppMethod::Click, json!({"x": 5, "y": 5}))
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "stale_reference");
    assert_eq!(last_shot_call(&dir, "click"), clicks);
}

#[cfg(unix)]
#[tokio::test]
async fn an_unchanged_window_sends_no_second_picture_and_a_refusal_or_turn_end_forgets_it() {
    use std::sync::atomic::Ordering;
    let (engine, dir) = shot_points_fixture().await;
    let skip = json!({"skipUnchanged": true});
    let shoot = async |ctx: AppCallCtx, args: &Value| {
        engine
            .call(ctx, AppMethod::Screenshot, args.clone())
            .await
            .expect("screenshot")
    };
    // Another cell binds the same window again under its own target.
    let next_cell = || {
        let mut ctx = bound_ctx();
        if let Some(reference) = ctx.target_ref.as_mut() {
            reference["id"] = json!("t2");
        }
        ctx
    };
    let records = async || {
        let inner = engine.inner.lock().await;
        inner
            .bound
            .values()
            .filter(|b| b.last_screenshot_hash.is_some())
            .count()
    };

    let first = shoot(bound_ctx(), &skip).await;
    let first_ref = first.value["imageRef"].clone();
    assert!(first.image.is_some() && first_ref.is_string());
    let same = shoot(bound_ctx(), &skip).await;
    assert!(same.image.is_none());
    assert_eq!(same.value["unchanged"], true, "{}", same.value);
    assert_eq!(same.value["unchangedFromImageRef"], first_ref);
    assert!(same.value.get("imageRef").is_none());
    let later = shoot(next_cell(), &skip).await;
    assert_eq!(later.value["unchangedFromImageRef"], first_ref);
    assert_eq!(records().await, 1, "one record per window");
    // A pixel of the picture the agent has reaches the point it shows.
    engine
        .call(
            next_cell(),
            AppMethod::Click,
            json!({"x": 640, "y": 400, "regionId": later.value["regionId"]}),
        )
        .await
        .expect("dispatched");
    assert_sent_to(&last_shot_call(&dir, "click"), ("x", "y"), (800.0, 500.0));

    // An ephemeral capture compares with nothing and leaves the record alone.
    let ephemeral = shoot(
        next_cell(),
        &json!({"ephemeral": true, "skipUnchanged": true}),
    )
    .await;
    assert!(ephemeral.image.is_some());
    assert_eq!(records().await, 1);

    // Secure input refuses the capture under one target; no target of the window keeps a record.
    engine.secure_input_override.store(true, Ordering::SeqCst);
    engine
        .call(bound_ctx(), AppMethod::Screenshot, skip.clone())
        .await
        .expect_err("refused while a password is typed");
    assert_eq!(records().await, 0);
    engine.secure_input_override.store(false, Ordering::SeqCst);
    let after = shoot(next_cell(), &skip).await;
    assert!(after.image.is_some(), "{}", after.value);

    // A subagent's turn end keeps its targets but not the record.
    engine
        .on_turn_ended("thread-a", 1, TurnEndReason::SubagentStop)
        .await;
    assert_eq!(records().await, 0);
    let after = shoot(next_cell(), &skip).await;
    assert!(after.image.is_some(), "{}", after.value);

    let refused = engine
        .call(
            bound_ctx(),
            AppMethod::Screenshot,
            json!({"skipUnchanged": 1}),
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code(), "invalid_argument");
    assert!(refused.nothing_sent());
}

/// The end of a run reaches the engine the way the host sends it, through the supervisor.
#[cfg(unix)]
#[tokio::test]
async fn the_end_of_a_run_forgets_the_screenshots_it_took() {
    let (engine, _dir) = shot_points_fixture().await;
    let engine = Arc::new(engine);
    let supervisor = crate::screen::supervisor::Supervisor::with_app_engine(
        std::path::PathBuf::from("unused"),
        Some(engine.clone()),
    );
    let run = bound_ctx().run_id.as_str().to_owned();
    let shoot = async || {
        engine
            .call(
                bound_ctx(),
                AppMethod::Screenshot,
                json!({"skipUnchanged": true}),
            )
            .await
            .expect("screenshot")
    };
    let records = async || {
        let inner = engine.inner.lock().await;
        inner
            .bound
            .values()
            .filter(|b| b.last_screenshot_hash.is_some())
            .count()
    };
    assert!(shoot().await.image.is_some());
    assert!(shoot().await.image.is_none());
    {
        // The next target of the window takes the record over with its run.
        let mut inner = engine.inner.lock().await;
        let mut next = inner.bound.values().next().expect("bound").clone();
        next.forget_last_screenshot();
        inner.adopt_last_screenshot(&bound_ctx().thread, &mut next);
        inner.bound.insert((bound_ctx().thread, "t9".into()), next);
    }
    supervisor.finish_cursor_run("another-run");
    assert_eq!(records().await, 2);
    supervisor.finish_cursor_run(&run);
    assert_eq!(records().await, 0);

    // A run that ends while the engine is busy is forgotten when the engine is free again.
    assert!(shoot().await.image.is_some());
    let busy = engine.inner.lock().await;
    supervisor.finish_cursor_run(&run);
    drop(busy);
    tokio::task::yield_now().await;
    assert_eq!(records().await, 0);
}

/// A run whose end is never announced, like one on another machine, leaves nothing behind for long.
#[cfg(unix)]
#[tokio::test]
async fn an_old_screenshot_record_is_dropped_without_another_call() {
    let (engine, _dir) = shot_points_fixture().await;
    engine
        .call(bound_ctx(), AppMethod::Screenshot, json!({}))
        .await
        .expect("screenshot");
    let Some(long_ago) = std::time::Instant::now().checked_sub(Duration::from_secs(601)) else {
        return;
    };
    // The next cell's target took the record over, and only its copy is old.
    let copy = (ThreadId::new("thread-a"), "t9".to_owned());
    {
        let mut inner = engine.inner.lock().await;
        let mut taken = inner
            .bound
            .values()
            .find(|b| b.last_screenshot_hash.is_some())
            .expect("a record")
            .clone();
        taken.last_screenshot_by = Some(("run".into(), long_ago));
        inner.bound.insert(copy.clone(), taken);
    }
    let records = async || {
        let inner = engine.inner.lock().await;
        inner
            .bound
            .values()
            .filter(|b| b.last_screenshot_hash.is_some())
            .count()
    };
    assert_eq!(records().await, 2);
    tokio::time::pause();
    // discipline-allow: test-fixed-sleep the clock is paused, so this only moves virtual time
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(records().await, 1, "the new record stays");
    // The timer is still running for the one that is left.
    for bound in engine.inner.lock().await.bound.values_mut() {
        bound.last_screenshot_by = Some(("run".into(), long_ago));
    }
    // discipline-allow: test-fixed-sleep the clock is paused, so this only moves virtual time
    tokio::time::sleep(Duration::from_secs(61)).await;
    assert_eq!(records().await, 0);
    assert!(!engine.inner.lock().await.shot_sweep);
}
