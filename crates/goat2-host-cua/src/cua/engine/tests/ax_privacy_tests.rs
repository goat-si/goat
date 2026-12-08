// An accessibility tree read gets the same privacy admission as a screenshot: no tree of a
// private-browsing window, an excluded app, or while secure input is on, including when secure
// input turns on while the driver read is in flight.

#[cfg(unix)]
const AX_PRIVATE_TITLE: &str = "Account — Private Browsing";

#[cfg(unix)]
struct AxPrivacyRig {
    _dir: tempfile::TempDir,
    log: std::path::PathBuf,
    entered: std::path::PathBuf,
    release: std::path::PathBuf,
    engine: Arc<CuaAppEngine>,
}

#[cfg(unix)]
fn ax_privacy_fifo(path: &std::path::Path) {
    use std::os::unix::ffi::OsStrExt as _;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: c_path is a valid NUL-terminated path that outlives the call.
    let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    assert_eq!(rc, 0, "mkfifo {}", path.display());
}

/// A fake driver whose window lists as listed_title and whose tree reply carries tree_title.
/// With gated, get_window_state writes the entered FIFO and blocks reading the release FIFO
/// before it answers, so the test holds the driver call in flight without timing.
#[cfg(unix)]
async fn ax_privacy_rig(listed_title: &str, tree_title: &str, gated: bool) -> AxPrivacyRig {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let entered = dir.path().join("entered.fifo");
    let release = dir.path().join("release.fifo");
    if gated {
        ax_privacy_fifo(&entered);
        ax_privacy_fifo(&release);
    }
    let extra = format!(
        r#"
        if name == "list_windows":
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"windows": [
                {{"pid": 42, "window_id": 7, "title": {listed_title:?}, "layer": 0, "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}
            ]}})}})
            handled = True
        elif name == "get_window_state":
            if {gated}:
                with open({entered:?}, "w") as gate:
                    gate.write("in\n")
                with open({release:?}, "r") as gate:
                    gate.read()
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{
                "pid": 42,
                "window_id": 7,
                "window_title": {tree_title:?},
                "snapshot_id": "snap-1",
                "window_bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}},
                "tree_markdown": "- [0] AXWindow \"Inbox\"\n  - [1] AXButton \"Save\"",
                "elements_complete": True,
                "elements": [
                    {{"element_index": 0, "element_token": "tok-win", "role": "AXWindow", "label": "Inbox", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}},
                    {{"element_index": 1, "parent_index": 0, "element_token": "tok-save", "role": "AXButton", "label": "Save", "actions": ["AXPress"], "frame": {{"x": 20, "y": 20, "w": 40, "h": 20}}}}
                ]
            }})}})
            handled = True
"#,
        listed_title = listed_title,
        tree_title = tree_title,
        gated = if gated { "True" } else { "False" },
        entered = entered.display().to_string(),
        release = release.display().to_string(),
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "fake-driver-ax-privacy", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = Arc::new(CuaAppEngine::new(Some(launch), None, desk));
    engine
        .call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        )
        .await
        .expect("bind_app");
    AxPrivacyRig {
        _dir: dir,
        log,
        entered,
        release,
        engine,
    }
}

#[cfg(unix)]
fn ax_tree_reads_sent(log: &std::path::Path) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|e| e["tool"] == "get_window_state")
        .count()
}

#[cfg(unix)]
fn assert_ax_refused_without_tree(result: Result<AppReply, AppError>, code: &str, case: &str) {
    let err = match result {
        Ok(reply) => panic!("{case}: AX read must be refused, got tree {}", reply.value),
        Err(err) => err,
    };
    assert_eq!(err.code(), code, "{case}: {err:?}");
    assert_eq!(err.effect(), Effect::NotSent, "{case}");
    let shown = format!("{err:?}");
    for leaked in ["Save", "Inbox", "AXButton", "tok-save"] {
        assert!(!shown.contains(leaked), "{case}: refusal leaked {leaked}: {shown}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn ax_read_of_a_private_browsing_window_is_refused_before_any_tree_returns() {
    // The window lists as private at bind time: refused before the driver is asked for a tree.
    let rig = ax_privacy_rig(AX_PRIVATE_TITLE, AX_PRIVATE_TITLE, false).await;
    let before = ax_tree_reads_sent(&rig.log);
    let result = rig
        .engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::GetAccessibilityTree,
            json!({}),
        )
        .await;
    assert_ax_refused_without_tree(result, "secure_input_active", "listed private title");
    assert_eq!(
        ax_tree_reads_sent(&rig.log),
        before,
        "a window known to be private must be refused before the driver reads its tree"
    );

    // Only the tree reply names the window private (it turned private after bind): the read is
    // still refused and the tree never reaches the caller.
    let rig = ax_privacy_rig("Doc", AX_PRIVATE_TITLE, false).await;
    let result = rig
        .engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::GetAccessibilityTree,
            json!({}),
        )
        .await;
    assert_ax_refused_without_tree(result, "secure_input_active", "private title in tree");
}

#[cfg(unix)]
#[tokio::test]
async fn ax_read_is_refused_while_secure_input_is_active() {
    let rig = ax_privacy_rig("Doc", "Doc", false).await;
    rig.engine
        .secure_input_override
        .store(true, std::sync::atomic::Ordering::Release);
    let before = ax_tree_reads_sent(&rig.log);
    let result = rig
        .engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::GetAccessibilityTree,
            json!({}),
        )
        .await;
    assert_ax_refused_without_tree(result, "secure_input_active", "secure input on");
    assert_eq!(
        ax_tree_reads_sent(&rig.log),
        before,
        "secure input must refuse the AX read before the driver is asked"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn ax_read_refuses_when_secure_input_turns_on_during_the_driver_call() {
    let rig = ax_privacy_rig("Doc", "Doc", true).await;
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let entered = rig.entered.clone();
    // Opening a FIFO blocks until the other side opens it, so this resolves exactly when the
    // fake driver is inside get_window_state.
    std::thread::spawn(move || {
        let _ = entered_tx.send(std::fs::read_to_string(&entered));
    });
    let task_engine = rig.engine.clone();
    let mut task = tokio::spawn(async move {
        task_engine
            .call(
                startup_ctx_from(bound_ctx()),
                AppMethod::GetAccessibilityTree,
                json!({}),
            )
            .await
    });
    tokio::select! {
        biased;
        entered = entered_rx => {
            assert_eq!(entered.unwrap().unwrap(), "in\n");
        }
        finished = &mut task => {
            panic!("the AX read finished before the driver call was held: {finished:?}");
        }
    }
    rig.engine
        .secure_input_override
        .store(true, std::sync::atomic::Ordering::Release);
    let release = rig.release.clone();
    std::thread::spawn(move || std::fs::write(&release, "go"));
    let result = task.await.unwrap();
    assert_ax_refused_without_tree(result, "secure_input_active", "secure input mid read");
    assert_eq!(ax_tree_reads_sent(&rig.log), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn ax_read_of_a_normal_window_still_returns_its_tree() {
    let rig = ax_privacy_rig("Doc", "Doc", false).await;
    let reply = rig
        .engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::GetAccessibilityTree,
            json!({}),
        )
        .await
        .expect("a normal window's tree is returned");
    assert!(
        reply.value["elements"]
            .as_array()
            .is_some_and(|els| els.iter().any(|e| e["name"] == "Save")),
        "tree: {}",
        reply.value
    );
    assert_eq!(reply.effect, Effect::NotSent);
}
