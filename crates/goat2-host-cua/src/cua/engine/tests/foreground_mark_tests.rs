// Which window the agent holds in front, as the desktop shell's subscription sees it.

#[cfg(unix)]
fn published_foreground(engine: &CuaAppEngine) -> Value {
    serde_json::to_value(*engine.watch_foreground().borrow()).unwrap()
}

#[cfg(unix)]
async fn staged_rig() -> FreezeRig {
    let rig = FreezeRig::start(0, true).await;
    rig.desk
        .foreground_allowed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    rig
}

#[cfg(unix)]
async fn raise(rig: &FreezeRig, run: &str) -> Result<AppReply, AppError> {
    let mut context = startup_ctx_from(bound_ctx());
    context.run_id = RunId::new(run);
    rig.engine
        .call(context, AppMethod::BringToFront, json!({}))
        .await
}

#[cfg(unix)]
#[tokio::test]
async fn the_window_brought_to_the_front_is_published_until_its_run_ends() {
    let rig = staged_rig().await;
    assert_eq!(published_foreground(&rig.engine), Value::Null);
    raise(&rig, "run-1").await.expect("raised");
    assert_eq!(
        published_foreground(&rig.engine),
        json!({"pid": 42, "windowId": 7})
    );
    rig.engine.finish_cursor_run("run-1");
    assert_eq!(published_foreground(&rig.engine), Value::Null);
}

#[cfg(unix)]
#[tokio::test]
async fn a_later_run_that_only_reads_does_not_bring_the_old_window_back() {
    let rig = staged_rig().await;
    raise(&rig, "run-1").await.expect("raised");
    rig.engine.finish_cursor_run("run-1");
    let mut reader = startup_ctx_from(bound_ctx());
    reader.run_id = RunId::new("run-2");
    rig.engine
        .call(reader, AppMethod::GetWindowState, json!({}))
        .await
        .expect("read");
    assert!(rig.engine.cua_activity_state().active);
    assert_eq!(published_foreground(&rig.engine), Value::Null);
}

#[cfg(unix)]
#[tokio::test]
async fn stopping_and_ending_the_foreground_release_the_window() {
    let rig = staged_rig().await;
    raise(&rig, "run-1").await.expect("raised");
    rig.engine
        .call(startup_ctx_from(bound_ctx()), AppMethod::EndForeground, json!({}))
        .await
        .expect("ended");
    assert_eq!(published_foreground(&rig.engine), Value::Null);

    let rig = staged_rig().await;
    raise(&rig, "run-1").await.expect("raised");
    rig.engine.emergency_stop_all("test").await;
    assert_eq!(published_foreground(&rig.engine), Value::Null);
    rig.engine.resume_emergency_stop().await;
    assert_eq!(
        published_foreground(&rig.engine),
        Value::Null,
        "a stop ends the hold for good"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn the_silent_freeze_recovery_is_not_a_foreground_hold() {
    let rig = FreezeRig::start(500, true).await;
    rig.desk
        .foreground_allowed
        .store(true, std::sync::atomic::Ordering::SeqCst);
    rig.click().await.expect("counted");
    rig.click().await.expect("recovered");
    assert_eq!(rig.sent("bring_to_front"), 1);
    assert_eq!(published_foreground(&rig.engine), Value::Null);
}
