// app.findText on the host: what it refuses before and after the helper reads, what it asks the
// helper for, and that a match can be clicked as it is.

#[cfg(unix)]
struct FindRig {
    rig: FreezeRig,
    /// The parameters of every request that reached the helper.
    asked: Arc<std::sync::Mutex<Vec<Value>>>,
}

#[cfg(unix)]
fn found_save() -> Value {
    json!({
        "pid": 42, "windowId": 7, "total": 1, "timedOut": false, "warming": false,
        "accuracy": "fast", "languages": ["en-US"], "elapsedMs": 60,
        "windowBounds": {"x": 30.0, "y": 40.0, "width": 500.0, "height": 400.0},
        "matches": [{
            "text": "Save", "line": "Save", "confidence": 0.5, "exact": true, "approximate": false,
            "bounds": {"x": 200.0, "y": 100.0, "width": 40.0, "height": 12.0},
        }],
    })
}

#[cfg(unix)]
impl FindRig {
    async fn start() -> Self {
        Self::answering(|_| Ok(found_save())).await
    }

    async fn answering(
        answer: impl Fn(&Value) -> Result<Value, crate::cua::helper::ServiceCallError> + Send + Sync + 'static,
    ) -> Self {
        let rig = FreezeRig::start(10, false).await;
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let log = asked.clone();
        rig.engine
            .set_window_text_override(Some(Arc::new(move |params: Value| {
                let reply = answer(&params);
                log.lock().unwrap().push(params);
                reply
            })));
        Self { rig, asked }
    }

    async fn find(&self, args: Value) -> Result<AppReply, AppError> {
        self.rig
            .engine
            .call(startup_ctx_from(bound_ctx()), AppMethod::FindText, args)
            .await
    }

    /// The code both of two calls in a row are refused with: a refusal must not open the way.
    async fn refused_twice(&self) -> &'static str {
        let mut codes = Vec::new();
        for _ in 0..2 {
            let error = self.find(json!({"query": "Save"})).await.expect_err("refused");
            assert_eq!(error.effect(), Effect::NotSent);
            codes.push(error.code());
        }
        assert_eq!(codes[0], codes[1], "the second call is refused the same way");
        codes[0]
    }

    fn requests(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    async fn with_bound(&self, change: impl FnOnce(&mut BoundWindow)) {
        let key = CuaAppEngine::bound_key(&bound_ctx()).unwrap();
        change(self.rig.engine.inner.lock().await.bound.get_mut(&key).unwrap());
    }

    async fn make_save_a_password_field(&self) {
        let mut inner = self.rig.engine.inner.lock().await;
        let generation = inner.generation;
        let mut read = inner.bound.values().next().unwrap().last_tree.clone().unwrap().state;
        read["elements"][1] = json!({"element_index": 9, "role": "AXSecureTextField", "frame": {"x": 20, "y": 20, "w": 80, "h": 30}});
        inner.secure_fields.note((42, 7), generation, &read, false, None);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn find_text_asks_for_the_bound_window_only() {
    let rig = FindRig::start().await;
    let reply = rig
        .find(json!({"query": "Save", "languages": ["ko-KR"], "accuracy": "accurate", "caseSensitive": true, "timeoutMs": 900}))
        .await
        .expect("found");
    assert_eq!(reply.effect, Effect::NotSent);
    assert!(reply.image.is_none(), "no picture comes back");
    assert_eq!(reply.value["unique"], true);
    let asked = rig.asked.lock().unwrap()[0].clone();
    assert_eq!((&asked["pid"], &asked["windowId"]), (&json!(42), &json!(7)));
    assert_eq!(asked["apps"], json!(["com.apple.TextEdit"]));
    assert_eq!(asked["query"], "Save");
    assert_eq!(asked["accuracy"], "accurate");
    assert_eq!(asked["languages"], json!(["ko-KR"]));
    assert_eq!(asked["caseSensitive"], true);
    assert_eq!(asked["budgetMs"], 900);
    assert_eq!(asked["redactRects"], json!([]));
}

/// The point counts from where the window was in the picture, not from the tree read before it moved.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_found_target_is_clicked_from_the_place_it_was_read_in() {
    let rig = FindRig::start().await;
    let reply = rig.find(json!({"query": "Save"})).await.expect("found");
    let target = &reply.value["matches"][0]["target"]["window"];
    assert_eq!(target, &json!([220.0, 106.0]));
    let _ = rig
        .rig
        .engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::Click,
            json!({"x": target[0], "y": target[1], "coordinate_space": "window_points"}),
        )
        .await;
    let log = std::fs::read_to_string(rig.rig.dir.path().join("calls.jsonl")).unwrap();
    let click = log
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .find(|entry| entry["tool"] == "click")
        .expect("the click reached the driver");
    assert_eq!(click["args"]["x"].as_f64(), Some(220.0));
    assert_eq!(click["args"]["y"].as_f64(), Some(106.0));
    assert_eq!(click["args"]["coordinate_space"], "window_points");
    let basis = &click["args"]["window_basis"];
    let side = |name: &str| basis[name].as_f64();
    assert_eq!(
        (side("x"), side("y"), side("w"), side("h")),
        (Some(30.0), Some(40.0), Some(500.0), Some(400.0))
    );
}

#[cfg(unix)]
#[tokio::test]
async fn find_text_without_a_helper_that_reads_text_is_a_typed_refusal() {
    let rig = FreezeRig::start(10, false).await;
    let reply = rig
        .engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::FindText,
            json!({"query": "Save"}),
        )
        .await
        .expect("a refusal the cell gets as a result");
    assert_eq!(reply.effect, Effect::NotSent);
    assert_eq!(reply.value["category"], "refused");
    let refusal = &reply.value["refusal"];
    assert_eq!(refusal["code"], "unsupported");
    assert_eq!(refusal["refusalCode"], "find_text_unsupported");
    assert_eq!(refusal["recoverable"], true);
    assert_eq!(refusal["nothingSent"], true);
}

#[cfg(unix)]
#[tokio::test]
async fn find_text_masks_known_password_fields() {
    let rig = FindRig::start().await;
    rig.make_save_a_password_field().await;
    rig.find(json!({"query": "Save"})).await.expect("found");
    let asked = rig.asked.lock().unwrap()[0].clone();
    assert_eq!(
        asked["redactRects"],
        json!([{"x": 20.0, "y": 20.0, "width": 80.0, "height": 30.0}])
    );
    assert_eq!(asked["basis"], json!({"width": 500.0, "height": 400.0}));
}

#[cfg(unix)]
#[tokio::test]
async fn find_text_refuses_while_password_fields_are_not_known() {
    let rig = FindRig::start().await;
    rig.make_save_a_password_field().await;
    rig.with_bound(|bound| bound.frames_outdated = true).await;
    assert_eq!(rig.refused_twice().await, "stale_reference", "it may have moved");
    // What another refusal leaves behind: no read at all.
    rig.with_bound(|bound| bound.elements_by_token = None).await;
    assert_eq!(rig.refused_twice().await, "stale_reference", "never read");
    rig.with_bound(|bound| {
        bound.elements_by_token = Some(Default::default());
        bound.frames_outdated = false;
        bound.read_partial = true;
    })
    .await;
    assert_eq!(rig.refused_twice().await, "stale_reference", "only matches read");
    assert_eq!(rig.requests(), 0);
    rig.rig
        .engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::GetWindowState,
            json!({}),
        )
        .await
        .expect("observe");
    rig.find(json!({"query": "Save"})).await.expect("read again");
    assert_eq!(rig.asked.lock().unwrap()[0]["redactRects"], json!([]), "the new read has no such field");
}

#[cfg(unix)]
#[tokio::test]
async fn find_text_refuses_a_password_field_without_a_known_place() {
    let rig = FindRig::start().await;
    rig.make_save_a_password_field().await;
    let other = crate::cua::desktop::frames::Rect {
        x: 0.0,
        y: 0.0,
        w: 900.0,
        h: 400.0,
    };
    rig.with_bound(|bound| bound.frames_basis = Some(other)).await;
    assert_eq!(rig.refused_twice().await, "stale_reference");
    assert_eq!(rig.requests(), 0);
    // A size kept from before a resize does not stand in the way of the read's own.
    rig.with_bound(|bound| {
        bound.window_bounds = Some(other);
        bound.frames_basis = Some(crate::cua::desktop::frames::Rect { w: 500.0, ..other });
    })
    .await;
    rig.find(json!({"query": "Save"})).await.expect("found");
    assert_eq!(
        rig.asked.lock().unwrap()[0]["basis"],
        json!({"width": 500.0, "height": 400.0})
    );
}

/// The window is elsewhere than the read said. Rectangles measured from the read's own window frame
/// still fit; ones measured from a remembered corner may not, and what was read is dropped. Either
/// way the new place is not taken for the one the password field was read in.
#[cfg(unix)]
#[tokio::test]
async fn a_moved_window_with_a_password_field_is_observed_before_the_next_read() {
  for own_frame in [true, false] {
    let rig = FindRig::answering(|_| {
        let mut moved = found_save();
        moved["windowBounds"]["x"] = json!(330.0);
        Ok(moved)
    })
    .await;
    rig.make_save_a_password_field().await;
    rig.with_bound(|bound| {
        let corner = bound.frames_basis.expect("a basis");
        let frames = bound.frames.as_mut().expect("frames");
        let read: Vec<_> = frames.iter().map(|(t, p)| (t.to_owned(), *p)).collect();
        for (token, mut placed) in read {
            placed.window = own_frame.then_some(corner);
            frames.insert(token, placed);
        }
    })
    .await;
    let first = rig.find(json!({"query": "Save"})).await;
    assert_eq!(first.err().map(|e| e.code()), (!own_frame).then_some("stale_reference"));
    assert_eq!(rig.refused_twice().await, "stale_reference");
    assert_eq!(rig.requests(), 1);
  }
}

#[cfg(unix)]
#[tokio::test]
async fn find_text_refuses_a_focused_password_field() {
    let rig = FindRig::start().await;
    rig.with_bound(|bound| {
        let kept = bound.last_tree.as_mut().expect("a kept read");
        kept.base = bound.observation_id.clone().unwrap();
        kept.state.insert(
            "elements".into(),
            json!([{"role": "AXTextField", "subrole": "AXSecureTextField", "focused": true,
                "frame": {"x": 1, "y": 1, "w": 20, "h": 10}}]),
        );
    })
    .await;
    assert_eq!(rig.refused_twice().await, "secure_input_active");
    assert_eq!(rig.requests(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn find_text_refuses_what_a_screenshot_refuses() {
    use std::sync::atomic::Ordering;
    let rig = FindRig::start().await;
    let engine = &rig.rig.engine;
    engine.secure_input_override.store(true, Ordering::SeqCst);
    assert_eq!(rig.refused_twice().await, "secure_input_active");
    engine.secure_input_override.store(false, Ordering::SeqCst);

    engine.update_live_target_title(&bound_ctx().thread, 42, 7, "Notes — Private Browsing");
    assert_eq!(rig.refused_twice().await, "secure_input_active", "a private window");
    engine.update_live_target_title(&bound_ctx().thread, 42, 7, "Doc");

    let (_tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        enable_computer_screen_capture: false,
        ..goat2_contracts::HostSettings::default()
    });
    *engine.settings.write().unwrap() = Some(rx);
    assert_eq!(rig.refused_twice().await, "screen_capture_disabled");
    assert_eq!(rig.requests(), 0, "nothing was read for any of them");
}

#[cfg(unix)]
#[tokio::test]
async fn find_text_refuses_an_excluded_app() {
    let rig = FindRig::start().await;
    rig.with_bound(|bound| bound.bundle_id = Some("com.1password.1password".into()))
        .await;
    assert_eq!(rig.refused_twice().await, "app_excluded");
    assert_eq!(rig.requests(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn an_answer_read_under_secure_input_is_dropped() {
    let flag = Arc::new(std::sync::Mutex::new(None::<Arc<std::sync::atomic::AtomicBool>>));
    let raise = flag.clone();
    let rig = FindRig::answering(move |_| {
        if let Some(flag) = raise.lock().unwrap().as_ref() {
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(found_save())
    })
    .await;
    *flag.lock().unwrap() = Some(rig.rig.engine.secure_input_override.clone());
    let error = rig.find(json!({"query": "Save"})).await.expect_err("dropped");
    assert_eq!(error.code(), "secure_input_active");
    assert_eq!(rig.requests(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn an_answer_that_comes_after_a_stop_is_dropped() {
    let pause = Arc::new(std::sync::Mutex::new(None::<Arc<std::sync::Mutex<ScreenPause>>>));
    let stop = pause.clone();
    let rig = FindRig::answering(move |_| {
        if let Some(pause) = stop.lock().unwrap().as_ref() {
            pause.lock().unwrap().emergency_stop(now_ms(), "test");
        }
        Ok(found_save())
    })
    .await;
    *pause.lock().unwrap() = Some(rig.rig.engine.pause.clone());
    let error = rig.find(json!({"query": "Save"})).await.expect_err("dropped");
    assert_eq!(error.code(), "computer_use_emergency_stopped");
    assert_eq!(rig.requests(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_helper_refusal_reaches_the_cell_by_its_code() {
    let rig = FindRig::answering(|_| {
        Err(crate::cua::helper::ServiceCallError::Refused {
            code: "private".into(),
            message: "A secure field is focused.".into(),
        })
    })
    .await;
    assert_eq!(rig.refused_twice().await, "secure_input_active");
    assert_eq!(rig.requests(), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn find_text_waits_for_an_input_to_show_and_needs_time_to_answer() {
    let rig = FindRig::start().await;
    rig.with_bound(|bound| bound.needs_settle_before_capture = true).await;
    let started = std::time::Instant::now();
    rig.find(json!({"query": "Save"})).await.expect("found");
    assert!(started.elapsed() >= Duration::from_millis(60));

    let mut late = bound_ctx();
    late.deadline = tokio::time::Instant::now() + Duration::from_millis(1_100);
    let error = rig
        .rig
        .engine
        .call(late, AppMethod::FindText, json!({"query": "Save"}))
        .await
        .expect_err("the helper would have no time");
    assert_eq!(error.code(), "deadline");
    assert_eq!(rig.requests(), 1);
}

/// The real way to the helper: a busy client counts against the deadline, a dropped call leaves the
/// client working for others, and the helper's error code arrives.
#[cfg(unix)]
#[tokio::test]
async fn the_shared_helper_survives_a_dropped_and_a_late_call() {
    use crate::cua::driver::HelperApp;
    use crate::cua::helper::{HelperServiceManager, HelperSource};
    let dir = tempfile::tempdir().unwrap();
    let bundle_id = "si.goat.goat2.dev.computer-use.find-text-test";
    let executable = dir.path().join("service");
    let (asked, go) = (dir.path().join("asked"), dir.path().join("go"));
    super::super::test_script::write_fake_executable(
        &executable,
        format!(
            r#"#!/usr/bin/env python3
import json, os, sys, time
def send(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()
send({{"type": "hello", "protocol": 1, "pid": os.getpid(), "bundleId": {bundle_id:?}, "features": ["sessions", "overlayAck", "windowText"]}})
for line in sys.stdin:
    req = json.loads(line)
    params = req.get("params") or {{}}
    if req["method"] == "openSession":
        send({{"id": req["id"], "result": {{"sessionId": params["sessionId"], "socketPath": "/nonexistent", "servicePid": os.getpid(), "launch": "x"}}}})
    elif req["method"] == "findWindowText" and params["query"] == "slow":
        open({asked:?}, "w").close()
        while not os.path.exists({go:?}):
            time.sleep(0.01)  # discipline-allow: test-fixed-sleep polls until the test opens the gate
        send({{"id": req["id"], "result": {{"budgetMs": params["budgetMs"]}}}})
    elif req["method"] == "findWindowText":
        send({{"id": req["id"], "error": {{"code": "private", "message": "x"}}}})
    else:
        send({{"id": req["id"], "result": {{}}}})
"#,
            asked = asked.display().to_string(),
            go = go.display().to_string(),
        ),
    );
    let manifest = dir.path().join("manifest.yaml");
    std::fs::write(&manifest, "version: 1\n").unwrap();
    let app = HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable,
        bundle_id: bundle_id.to_owned(),
        source: HelperSource::Bundled,
    };
    let lease = HelperServiceManager::global()
        .open_agent_session(&app, &manifest, &[])
        .await
        .expect("the fake service");
    let engine = Arc::new(CuaAppEngine::new(None, None, Arc::new(Desk::default())));
    let ask = |query: &'static str, left: Duration| {
        let engine = engine.clone();
        async move {
            engine
                .ask_window_text(
                    bundle_id.into(),
                    json!({"query": query}),
                    Duration::from_secs(3),
                    tokio::time::Instant::now() + left,
                )
                .await
        }
    };
    let dropped = tokio::spawn(ask("slow", Duration::from_secs(60)));
    tokio::time::timeout(Duration::from_secs(10), async {
        while !asked.exists() {
            // discipline-allow: test-fixed-sleep polls for the service's own sign, within a bound
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the service never got the request");
    dropped.abort();
    let late = ask("other", Duration::from_millis(200)).await;
    assert_eq!(
        late.expect_err("the client is busy").code(),
        "deadline",
        "waiting for the client counts against the cell"
    );
    std::fs::write(&go, "").unwrap();
    let next = ask("other", Duration::from_secs(30)).await.expect("asked");
    assert_eq!(
        next.expect_err("the service refuses"),
        crate::cua::helper::ServiceCallError::Refused {
            code: "private".into(),
            message: "x".into(),
        },
        "the dropped call left the client working"
    );
    lease.close().await;
}
