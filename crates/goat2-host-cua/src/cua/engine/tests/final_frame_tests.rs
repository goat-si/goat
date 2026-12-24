// The last picture of a finished run: Supervisor::finish_cursor_run calls the engine's hook of the same name.

#[cfg(unix)]
async fn final_rig() -> (Arc<CuaAppEngine>, FreezeRigParts) {
    let FreezeRig { dir, engine, desk, button } = FreezeRig::start(0, true).await;
    let engine = Arc::new(engine);
    engine.start_run_end_worker();
    (engine, FreezeRigParts { dir, desk, button })
}

#[cfg(unix)]
struct FreezeRigParts {
    dir: tempfile::TempDir,
    desk: Arc<Desk>,
    button: Value,
}

#[cfg(unix)]
impl FreezeRigParts {
    async fn click(&self, engine: &CuaAppEngine, run: &str) {
        let mut context = startup_ctx_from(bound_ctx());
        context.run_id = RunId::new(run);
        engine
            .call(context, AppMethod::Click, json!({"elementRef": self.button}))
            .await
            .expect("clicked");
    }

    fn calls(&self, tool: &str) -> usize {
        std::fs::read_to_string(self.dir.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|call| call["tool"] == tool)
            .count()
    }
}

#[cfg(unix)]
impl CuaAppEngine {
    /// Ends `run`, whose input is the thread's newest, and waits until the worker is done with it: it
    /// forgets that input and takes the picture under one engine lock.
    async fn end_run(&self, run: &str) {
        self.finish_cursor_run(run);
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let waiting = self
                    .inner
                    .lock()
                    .await
                    .last_input
                    .values()
                    .any(|ctx| ctx.run_id.as_str() == run);
                if !waiting {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the worker finished");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_finished_run_leaves_one_picture_that_is_taken_once() {
    let (engine, rig) = final_rig().await;
    rig.click(&engine, "run-1").await;
    engine.activity_handle().clear_all();
    engine.end_run("run-1").await;
    assert!(!engine.cua_activity_state().active, "taking it is no use of the computer");
    assert!(engine.live_targets.lock().unwrap().is_empty());
    let thread = bound_ctx().thread;
    let frame = engine.take_final_frame(&thread).await.expect("picture");
    assert!(!frame.image.bytes.is_empty());
    assert!(engine.take_final_frame(&thread).await.is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn no_picture_without_an_input_of_that_run() {
    let (engine, rig) = final_rig().await;
    // A run that sent nothing, and one whose window a newer run already uses, end first.
    rig.click(&engine, "run-1").await;
    rig.click(&engine, "run-2").await;
    let before = rig.calls("get_window_state");
    engine.finish_cursor_run("run-0");
    engine.finish_cursor_run("run-1");
    engine.end_run("run-2").await;
    assert_eq!(rig.calls("get_window_state"), before + 1, "only the last run's picture");
    assert!(engine.take_final_frame(&bound_ctx().thread).await.is_some());
}

#[cfg(unix)]
#[tokio::test]
async fn a_full_access_run_gets_its_picture_without_a_stored_answer() {
    let (engine, rig) = final_rig().await;
    rig.desk
        .full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    engine.inner.lock().await.approvals = Default::default();
    *rig.desk.answer.lock().unwrap() = None;
    rig.click(&engine, "run-1").await;
    engine.end_run("run-1").await;
    assert!(engine.take_final_frame(&bound_ctx().thread).await.is_some());
}

#[cfg(unix)]
#[tokio::test]
async fn doubt_means_no_picture_no_question_and_no_new_driver() {
    type Change = fn(&mut Inner);
    let cases: [(&str, Change); 4] = [
        ("driver suspect", |inner| inner.timeout_suspect = true),
        ("recycle waiting", |inner| inner.session_recycle_pending = true),
        ("no driver", |inner| inner.driver = None),
        ("window gone", |inner| inner.bound.clear()),
    ];
    for (name, change) in cases {
        let (engine, rig) = final_rig().await;
        rig.click(&engine, "run-1").await;
        change(&mut *engine.inner.lock().await);
        *rig.desk.answer.lock().unwrap() = None;
        let before = (rig.calls("get_window_state"), rig.calls("start_session"));
        engine.end_run("run-1").await;
        let after = (rig.calls("get_window_state"), rig.calls("start_session"));
        assert_eq!(after, before, "{name}");
        assert!(engine.take_final_frame(&bound_ctx().thread).await.is_none(), "{name}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_stop_or_the_next_input_drops_the_waiting_picture() {
    let thread = bound_ctx().thread;
    let (engine, rig) = final_rig().await;
    rig.click(&engine, "run-1").await;
    engine.end_run("run-1").await;
    rig.click(&engine, "run-2").await;
    assert!(engine.take_final_frame(&thread).await.is_none());
    engine.end_run("run-2").await;
    engine.emergency_stop_all("test").await;
    assert!(engine.take_final_frame(&thread).await.is_none());
    engine.resume_emergency_stop().await;
    assert!(engine.take_final_frame(&thread).await.is_none(), "gone for good");
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_picture_leaves_the_driver_as_it_was() {
    for trouble in ["gone", "slow"] {
        let (engine, rig) = final_rig().await;
        rig.click(&engine, "run-1").await;
        let marker = rig.dir.path().join(format!("thawed-{trouble}"));
        std::fs::write(&marker, "").unwrap();
        engine.end_run("run-1").await;
        std::fs::remove_file(&marker).unwrap();
        let thread = bound_ctx().thread;
        assert!(engine.take_final_frame(&thread).await.is_none(), "{trouble}");
        assert!(!engine.inner.lock().await.timeout_suspect, "{trouble}");
        let mut reader = startup_ctx_from(bound_ctx());
        reader.run_id = RunId::new("run-2");
        engine
            .call(reader, AppMethod::GetWindowState, json!({}))
            .await
            .expect("the next call works");
        assert_eq!(rig.calls("start_session"), 1, "{trouble}: same driver");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_denial_after_the_last_input_means_no_picture() {
    let (engine, rig) = final_rig().await;
    rig.click(&engine, "run-1").await;
    *rig.desk.answer.lock().unwrap() = Some(AppAnswer::Deny);
    engine.end_run("run-1").await;
    assert!(engine.take_final_frame(&bound_ctx().thread).await.is_none());
}
