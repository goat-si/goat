// NEW-P1-ESC: through a helper, escapeTapAvailable means the helper's physical Esc tap runs now,
// as that helper's overlay channel reports with {"escapeTap": true}. The desktop shell drops its
// bare global Escape (which also fires on the driver's own synthesized Esc) while it is true, so a
// permission (the hello's or a probe's inputMonitoring, a CGPreflightListenEventAccess preflight)
// must never set it: CGEvent.tapCreate can still fail, and then nothing would stop on Esc.

/// A helper engine whose fake helper's hello reports `inputMonitoring` (a Python literal, or
/// None to leave the key out), that writes `frames` to its overlay channel as it starts (before
/// MCP initialize) and runs `extra` as tool handlers.
#[cfg(unix)]
fn escape_tap_helper_engine(
    dir: &std::path::Path,
    input_monitoring: Option<&str>,
    frames: &[&str],
    extra: &str,
) -> (CuaAppEngine, std::path::PathBuf) {
    let log = dir.join("calls.jsonl");
    let bundle_id = "si.goat.goat2.dev.computer-use";
    let script = escape_tap_helper_script(dir, input_monitoring, frames, extra);
    let exe = write_fake_mcp_executable(dir, "fake-helper-escape", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.join("FakeHelper.app"),
        executable: exe,
        bundle_id: bundle_id.to_owned(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(
        Some(DriverLaunch::through(helper, dir.join("cua"))),
        None,
        desk,
    );
    (engine, log)
}

#[cfg(unix)]
fn escape_tap_helper_script(
    dir: &std::path::Path,
    input_monitoring: Option<&str>,
    frames: &[&str],
    extra: &str,
) -> String {
    let log = dir.join("calls.jsonl");
    let mut script = fake_mcp_driver_script(
        super::super::pin::DRIVER_VERSION,
        Some("si.goat.goat2.dev.computer-use"),
        &log,
        extra,
    );
    if let Some(value) = input_monitoring {
        let features = "'features':['watch','sessions','overlayAck']";
        assert!(script.contains(features), "fake helper hello changed shape");
        script = script.replacen(
            features,
            &format!("{features},'inputMonitoring':{value}"),
            1,
        );
    }
    let serve = "for req_id, name, args in iter_requests():";
    assert!(script.contains(serve), "fake helper loop changed shape");
    let writes: String = frames
        .iter()
        .map(|frame| format!("os.write(overlay_fd(), b'{frame}\\n')\n"))
        .collect();
    script.replacen(serve, &format!("{writes}{serve}"), 1)
}

#[cfg(unix)]
async fn bind_escape_tap_helper(engine: &CuaAppEngine, log: &std::path::Path) {
    let _ = wait_fake_driver_startup(
        log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind_app starts the driver through the helper");
}

/// Waits (bounded) for the published activity state to show `live`.
#[cfg(unix)]
async fn wait_escape_tap(
    rx: &mut tokio::sync::watch::Receiver<CuaActivityState>,
    live: bool,
    why: &str,
) {
    tokio::time::timeout(
        Duration::from_secs(10),
        rx.wait_for(|s| s.escape_tap_available == live),
    )
    .await
    .unwrap_or_else(|_| panic!("escapeTapAvailable never became {live}: {why}"))
    .expect("activity stream open");
}

fn restart_armed(engine: &CuaAppEngine) -> bool {
    engine
        .restart_driver
        .load(std::sync::atomic::Ordering::SeqCst)
}

/// (a) The round-1 bug: a hello that says inputMonitoring:true is a preflight, not a tap. A helper
/// whose channel never reports one (its tapCreate failed, or it is older than the frame) leaves
/// the flag false, so the desktop keeps its bare Escape and Esc still stops.
#[cfg(unix)]
#[tokio::test]
async fn a_hello_with_input_monitoring_but_no_tap_report_keeps_the_escape_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, log) = escape_tap_helper_engine(dir.path(), Some("True"), &[], "");
    bind_escape_tap_helper(&engine, &log).await;
    // One more round trip: anything the helper wrote before answering has been read by now.
    engine
        .call(bound_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("list_apps");
    assert!(
        !engine.cua_activity_state().escape_tap_available,
        "a hello's inputMonitoring:true without an escapeTap report must not claim a tap"
    );
    assert!(
        !restart_armed(&engine),
        "the hello of the helper that just started must not arm a restart"
    );
}

/// (b) The helper's channel reports its tap: the flag turns true and is published, and no restart
/// is armed (the reporting helper already runs its tap).
#[cfg(unix)]
#[tokio::test]
async fn a_tap_report_on_the_channel_makes_the_escape_tap_available_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, log) =
        escape_tap_helper_engine(dir.path(), Some("True"), &[r#"{"escapeTap":true,"panicChord":true}"#], "");
    let mut rx = engine.watch_cua_activity();
    assert!(!rx.borrow_and_update().escape_tap_available);
    bind_escape_tap_helper(&engine, &log).await;
    wait_escape_tap(&mut rx, true, "the channel reported escapeTap:true").await;
    assert!(engine.cua_activity_state().escape_tap_available);
    assert!(
        !restart_armed(&engine),
        "a report-driven false -> true must not arm a driver restart"
    );
    // A later permission probe that agrees changes nothing and still arms nothing.
    engine.update_escape_tap_available(true);
    assert!(engine.cua_activity_state().escape_tap_available);
    assert!(!restart_armed(&engine));
}

/// (c) The tap is gone when the channel says so, when the channel closes, or when the driver stops.
#[cfg(unix)]
#[tokio::test]
async fn the_escape_tap_is_gone_on_a_false_report_a_closed_channel_or_a_stopped_driver() {
    for how in ["false", "close", "stop"] {
        let dir = tempfile::tempdir().unwrap();
        // The next list_apps does what the test wrote into this file, once.
        let order = dir.path().join("order");
        let extra = format!(
            r#"
        if name == "list_apps" and os.path.exists({order:?}):
            what = open({order:?}).read().strip()
            os.unlink({order:?})
            if what == "false":
                os.write(overlay_fd(), b'{{"escapeTap":false}}\n')
            elif what == "close":
                os.close(overlay_fd())
"#,
            order = order.display().to_string()
        );
        let (engine, log) = escape_tap_helper_engine(
            dir.path(),
            Some("True"),
            &[r#"{"escapeTap":true,"panicChord":true}"#],
            &extra,
        );
        let mut rx = engine.watch_cua_activity();
        bind_escape_tap_helper(&engine, &log).await;
        wait_escape_tap(&mut rx, true, how).await;
        if how == "stop" {
            engine
                .on_session_lock(true, &["screen_locked".to_owned()])
                .await;
        } else {
            std::fs::write(&order, how).unwrap();
            let _ = engine
                .call(bound_ctx(), AppMethod::ListApps, json!({}))
                .await;
            assert!(!order.exists(), "the helper carried out {how}");
        }
        wait_escape_tap(&mut rx, false, how).await;
        assert!(!restart_armed(&engine), "{how}");
    }
}

/// A restarted helper's tap counts only once its own channel reports it.
#[cfg(unix)]
#[tokio::test]
async fn a_new_driver_start_counts_the_tap_gone_until_its_channel_reports() {
    let dir = tempfile::tempdir().unwrap();
    let (engine, log) =
        escape_tap_helper_engine(dir.path(), Some("True"), &[r#"{"escapeTap":true,"panicChord":true}"#], "");
    let mut rx = engine.watch_cua_activity();
    bind_escape_tap_helper(&engine, &log).await;
    wait_escape_tap(&mut rx, true, "first helper").await;
    let generation = engine.inner.lock().await.generation;
    // The next helper this engine starts has no tap (its tapCreate fails).
    let script = escape_tap_helper_script(
        dir.path(),
        Some("True"),
        &[r#"{"escapeTap":false}"#],
        "",
    );
    write_fake_mcp_executable(dir.path(), "fake-helper-escape", &script);
    engine
        .restart_driver
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = wait_fake_driver_startup(
        &log,
        engine.call(startup_ctx(), AppMethod::ListApps, json!({})),
    )
    .await
    .expect("the restarted driver answers");
    assert_eq!(engine.inner.lock().await.generation, generation + 1);
    wait_escape_tap(&mut rx, false, "the restarted helper reported no tap").await;
}

/// An older channel's frames and close never overwrite the channel of a newer driver start.
#[tokio::test]
async fn an_older_channel_never_overrides_the_current_one() {
    let engine = CuaAppEngine::new(None, None, Arc::new(Desk::default()));
    engine.helper_escape_tap.set_helper_mode(true);
    let older = engine.helper_escape_tap_reporter();
    let current = engine.helper_escape_tap_reporter();
    current(true);
    assert!(engine.cua_activity_state().escape_tap_available);
    older(false);
    older(true);
    assert!(engine.cua_activity_state().escape_tap_available);
    current(false);
    assert!(!engine.cua_activity_state().escape_tap_available);
    older(true);
    assert!(
        !engine.cua_activity_state().escape_tap_available,
        "a closed or stale channel cannot bring the tap back"
    );
    // A new start counts the tap gone until its own channel reports.
    current(true);
    let _next = engine.helper_escape_tap_reporter();
    assert!(!engine.cua_activity_state().escape_tap_available);
}

/// (d) Permission probes (readiness, the Settings page through the AppEngine port, the grants
/// wait) never make the tap available by themselves. A newly granted permission arms one restart
/// so the next helper can start its tap; a missing one drops the tap.
#[tokio::test]
async fn helper_mode_permission_probes_never_claim_a_tap() {
    let dir = tempfile::tempdir().unwrap();
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: dir.path().join("fake-helper"),
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let launch = DriverLaunch::through(helper, dir.path().join("cua"));
    let engine = CuaAppEngine::new(Some(launch), None, Arc::new(Desk::default()));
    assert!(
        !engine.cua_activity_state().escape_tap_available,
        "helper mode must default escape_tap_available to false"
    );

    AppEngine::update_escape_tap_available(&engine, true);
    assert!(
        !engine.cua_activity_state().escape_tap_available,
        "Input Monitoring granted is no running tap"
    );
    assert!(
        restart_armed(&engine),
        "a newly granted permission arms the restart that starts the tap"
    );
    engine
        .restart_driver
        .store(false, std::sync::atomic::Ordering::SeqCst);
    AppEngine::update_escape_tap_available(&engine, true);
    assert!(!restart_armed(&engine), "true -> true arms nothing");

    // Lock and unlock never overwrite the helper's state with the host process's permission.
    engine
        .on_session_lock(true, &["screen_locked".to_owned()])
        .await;
    engine
        .on_session_lock(false, &["screen_unlocked".to_owned()])
        .await;
    assert!(!engine.cua_activity_state().escape_tap_available);

    // A running helper's report is what counts; a later probe keeps it and a revoked permission
    // drops it.
    let report = engine.helper_escape_tap_reporter();
    report(true);
    AppEngine::update_escape_tap_available(&engine, true);
    assert!(engine.cua_activity_state().escape_tap_available);
    engine
        .on_session_lock(false, &["screen_unlocked".to_owned()])
        .await;
    assert!(engine.cua_activity_state().escape_tap_available);
    AppEngine::update_escape_tap_available(&engine, false);
    assert!(!engine.cua_activity_state().escape_tap_available);
}

/// (d) The readiness probe through a helper whose hello and check_permissions both say Input
/// Monitoring is granted leaves the tap unavailable: only the running helper's channel says that.
/// macOS only, like the helper itself: on Linux `readiness` refuses a headless session (no display,
/// session bus or private XDG_RUNTIME_DIR, as on CI runners) before any probe starts, so the helper
/// would never be asked.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_readiness_probe_through_a_helper_never_makes_the_tap_available() {
    let dir = tempfile::tempdir().unwrap();
    let extra = r#"
        if name == "check_permissions":
            send({"jsonrpc":"2.0","id":req_id,"result":ok_result({"accessibility": True, "screen_recording": True, "input_monitoring": True})})
            handled = True
"#;
    let script = escape_tap_helper_script(dir.path(), Some("True"), &[], extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-helper-probe", &script);
    let helper = super::super::driver::HelperApp {
        app: dir.path().join("FakeHelper.app"),
        executable: exe,
        bundle_id: "si.goat.goat2.dev.computer-use".into(),
        source: super::super::helper::HelperSource::Bundled,
    };
    let engine = CuaAppEngine::new(
        Some(DriverLaunch::through(helper.clone(), dir.path().join("cua"))),
        Some(DriverLaunch::through(helper, dir.path().join("probe"))),
        Arc::new(Desk::default()),
    );
    let _ = AppEngine::readiness(&engine, &ThreadId::new("thread-esc")).await;
    assert!(
        std::fs::read_to_string(dir.path().join("calls.jsonl"))
            .unwrap_or_default()
            .contains("check_permissions"),
        "the readiness probe asked the helper"
    );
    assert!(
        !engine.cua_activity_state().escape_tap_available,
        "a readiness probe in helper mode must never flip escapeTapAvailable true by itself"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn legacy_bare_escape_person_stop_and_legacy_escape_tap_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let order = dir.path().join("order");
    let extra = format!(
        r#"
        if name == "list_apps" and os.path.exists({order:?}):
            what = open({order:?}).read().strip()
            os.unlink({order:?})
            if what == "legacy_esc":
                os.write(overlay_fd(), b'{{"personStop":"person_esc"}}\n')
            elif what == "panic_chord":
                os.write(overlay_fd(), b'{{"personStop":"person_panic_chord"}}\n')
"#,
        order = order.display().to_string()
    );
    // Legacy helper advertises `{"escapeTap":true}` WITHOUT `"panicChord":true`.
    let (engine, log) =
        escape_tap_helper_engine(dir.path(), Some("True"), &[r#"{"escapeTap":true}"#], &extra);
    bind_escape_tap_helper(&engine, &log).await;

    // 1. Legacy bare-Esc `{"escapeTap":true}` (no panicChord:true) must NOT claim tap availability.
    assert!(
        !engine.cua_activity_state().escape_tap_available,
        "legacy bare-Escape helper frame must not mark escapeTapAvailable true"
    );

    // 2. Legacy bare-Esc `{"personStop":"person_esc"}` must be ignored and never emergency-stop.
    std::fs::write(&order, "legacy_esc").unwrap();
    let _ = engine
        .call(bound_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("list_apps after legacy person_esc succeeds");
    assert!(!order.exists(), "helper wrote legacy person_esc");
    // Flush a second RPC so the overlay channel reader has processed the legacy line.
    let _ = engine
        .call(bound_ctx(), AppMethod::ListApps, json!({}))
        .await
        .expect("follow-up call must not be emergency-stopped by legacy person_esc");
    assert!(
        !engine.is_emergency_stopped(),
        "legacy bare-Escape person_esc must never trigger emergency stop"
    );

    // 3. Explicit panic chord `{"personStop":"person_panic_chord"}` MUST still emergency-stop.
    let mut rx = engine.watch_cua_activity();
    std::fs::write(&order, "panic_chord").unwrap();
    let _ = engine
        .call(bound_ctx(), AppMethod::ListApps, json!({}))
        .await;
    tokio::time::timeout(
        Duration::from_secs(3),
        rx.wait_for(|s| s.emergency_stopped),
    )
    .await
    .expect("panic_chord personStop must trigger emergency stop")
    .expect("activity channel open");
    assert!(engine.is_emergency_stopped());
}

