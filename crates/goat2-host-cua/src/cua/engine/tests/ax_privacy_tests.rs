// discipline-allow: test-bloat-ratio also covers driver/window_privacy.rs, wave90b.rs and gate.rs through the real call paths
// An accessibility tree read gets the same privacy admission as a screenshot: no tree of a
// private-browsing window, an excluded app, or while secure input is on, including when secure
// input turns on (even for a moment) while the driver read is in flight, and nothing a refused
// read produced is served later from the window's read caches.

#[cfg(unix)]
const AX_PRIVATE_TITLE: &str = "Account — Private Browsing";

/// One pixel, for a read that asks for a picture.
#[cfg(unix)]
const AX_PICTURE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

/// Rows past the default reply budget, so a whole read is cut and keeps pages for observe({after}).
#[cfg(unix)]
const AX_PAGED_ROWS: usize = 400;

#[cfg(unix)]
struct AxPrivacyRig {
    log: std::path::PathBuf,
    /// The fake driver reads its tree title from here on every read.
    title: std::path::PathBuf,
    /// Present for a gated rig: the fake driver connects here from inside get_window_state and
    /// waits for a reply before it answers. Dropping it (or a held stream) releases the driver.
    gate: Option<tokio::net::UnixListener>,
    engine: Arc<CuaAppEngine>,
    // Dropped last: the engine kills its driver child first, then the scratch dir goes.
    _dir: tempfile::TempDir,
}

/// A fake driver whose window lists as listed_title and whose tree (rows elements) carries
/// tree_title. With gated, get_window_state holds on a Unix socket the test owns: it never
/// blocks the test, and a test that fails or drops the gate releases it.
#[cfg(unix)]
async fn ax_privacy_rig(
    listed_title: &str,
    tree_title: &str,
    rows: usize,
    gated: bool,
) -> AxPrivacyRig {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.jsonl");
    let gate_path = dir.path().join("gate.sock");
    let title = dir.path().join("tree-title.txt");
    std::fs::write(&title, tree_title).unwrap();
    let gate = gated.then(|| tokio::net::UnixListener::bind(&gate_path).unwrap());
    let extra = format!(
        r#"
        if name == "list_windows":
            # Once the test asks, this many more lists name an ordinary window, and later ones a private one.
            listed = {listed_title:?}
            if os.path.exists({private_list:?}):
                with open({private_list:?}) as left_file:
                    left = int(left_file.read())
                with open({private_list:?}, "w") as left_file:
                    left_file.write(str(max(left - 1, 0)))
                listed = listed if left > 0 else {AX_PRIVATE_TITLE:?}
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"windows": [
                {{"pid": 42, "window_id": 7, "title": listed, "layer": 0, "is_on_screen": not os.path.exists({off_screen:?}), "bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}}}}
            ]}})}})
            handled = True
        elif name == "click" and os.path.exists({stale_path:?}):
            with open({title_path:?}, "w", encoding="utf-8") as title_file:
                title_file.write({AX_PRIVATE_TITLE:?})
            send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"code": "stale_element_token", "effect": "refused"}})}})
            handled = True
        elif name == "get_window_state":
            if {gated}:
                gate = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
                gate.connect({gate_path:?})
                gate.sendall(b"in\n")
                gate.recv(16)
                gate.close()
            with open({title_path:?}, encoding="utf-8") as title_file:
                tree_title = title_file.read()
            if tree_title == "driver refuses":
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"code": "private_mode", "effect": "refused"}})}})
                continue
            elements = [{{"element_index": 0, "element_token": "tok-win", "role": "AXWindow", "label": "Inbox", "frame": {{"x": 0, "y": 0, "w": 400, "h": 300}}}}]
            lines = ['- [0] AXWindow "Inbox"']
            for i in range(1, {rows}):
                elements.append({{"element_index": i, "parent_index": 0, "element_token": "tok-save-%d" % i, "role": "AXButton", "label": "Save %d" % i, "actions": ["AXPress"], "frame": {{"x": 20, "y": 20 + (i % 250), "w": 40, "h": 1}}}})
                lines.append('  - [%d] AXButton "Save %d"' % (i, i))
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{
                "pid": 42,
                "window_id": 7,
                "window_title": tree_title,
                "snapshot_id": "snap-1",
                "window_bounds": {{"x": 0, "y": 0, "width": 400, "height": 300}},
                "tree_markdown": "\n".join(lines),
                "elements_complete": True,
                "window_basis": {{"snapshot_id": "basis-1", "capture_width": 1, "capture_height": 1, "pid": 42, "window_id": 7}},
                "screenshot_width": 1,
                "screenshot_height": 1,
                "elements": elements
            }}, [{{"type": "image", "mimeType": "image/png", "data": {AX_PICTURE:?}}}] if args.get("include_screenshot") else None)}})
            handled = True
"#,
        listed_title = listed_title,
        rows = rows,
        gated = if gated { "True" } else { "False" },
        gate_path = gate_path.display().to_string(),
        title_path = title.display().to_string(),
        private_list = dir.path().join("private-list").display().to_string(),
        stale_path = dir.path().join("stale-click").display().to_string(),
        off_screen = dir.path().join("off-screen").display().to_string(),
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
        log,
        title,
        gate,
        engine,
        _dir: dir,
    }
}

#[cfg(unix)]
async fn ax_tree_read(rig: &AxPrivacyRig, args: Value) -> Result<AppReply, AppError> {
    rig.engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::GetAccessibilityTree,
            args,
        )
        .await
}

/// Starts a tree read and returns once the fake driver is inside get_window_state, holding it.
/// Panics (never waits) if the read ends first or the driver goes away.
#[cfg(unix)]
async fn ax_hold_tree_read(
    rig: &AxPrivacyRig,
) -> (
    tokio::task::JoinHandle<Result<AppReply, AppError>>,
    tokio::net::UnixStream,
) {
    use tokio::io::AsyncReadExt as _;
    let engine = rig.engine.clone();
    let mut task = tokio::spawn(async move {
        engine
            .call(
                startup_ctx_from(bound_ctx()),
                AppMethod::GetAccessibilityTree,
                json!({}),
            )
            .await
    });
    let gate = rig.gate.as_ref().expect("a gated rig");
    let mut held = tokio::select! {
        biased;
        accepted = gate.accept() => accepted.expect("the driver reached the gate").0,
        finished = &mut task => {
            panic!("the AX read finished before the driver call was held: {finished:?}")
        }
    };
    let mut entered = [0u8; 3];
    held.read_exact(&mut entered)
        .await
        .expect("the held driver says it is in");
    assert_eq!(&entered, b"in\n");
    (task, held)
}

#[cfg(unix)]
async fn ax_release_tree_read(
    task: tokio::task::JoinHandle<Result<AppReply, AppError>>,
    mut held: tokio::net::UnixStream,
) -> Result<AppReply, AppError> {
    use tokio::io::AsyncWriteExt as _;
    held.write_all(b"go").await.unwrap();
    drop(held);
    task.await.unwrap()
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
fn ax_reply_has_rows(reply: &AppReply) -> bool {
    reply.value["elements"].as_array().is_some_and(|els| {
        els.iter()
            .any(|e| e["name"].as_str().is_some_and(|n| n.starts_with("Save")))
    })
}

/// The start of a reply, enough to show what leaked without flooding the failure output.
#[cfg(unix)]
fn ax_head(value: &Value) -> String {
    value.to_string().chars().take(240).collect()
}

#[cfg(unix)]
fn assert_ax_refused_without_tree(result: Result<AppReply, AppError>, code: &str, case: &str) {
    let err = match result {
        Ok(reply) => panic!(
            "{case}: AX read must be refused, got tree {}",
            ax_head(&reply.value)
        ),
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
    let rig = ax_privacy_rig(AX_PRIVATE_TITLE, AX_PRIVATE_TITLE, 2, false).await;
    let before = ax_tree_reads_sent(&rig.log);
    let result = ax_tree_read(&rig, json!({})).await;
    assert_ax_refused_without_tree(result, "secure_input_active", "listed private title");
    assert_eq!(
        ax_tree_reads_sent(&rig.log),
        before,
        "a window known to be private must be refused before the driver reads its tree"
    );

    // Only the tree reply names the window private (it turned private after bind): the read is
    // still refused and the tree never reaches the caller.
    let rig = ax_privacy_rig("Doc", AX_PRIVATE_TITLE, 2, false).await;
    let result = ax_tree_read(&rig, json!({})).await;
    assert_ax_refused_without_tree(result, "secure_input_active", "private title in tree");
}

#[cfg(unix)]
#[tokio::test]
async fn ax_page_read_after_a_refused_private_read_returns_nothing() {
    // Control: the same tree under a normal title is cut, and observe({after: 0}) pages it.
    let rig = ax_privacy_rig("Doc", "Doc", AX_PAGED_ROWS, false).await;
    let whole = ax_tree_read(&rig, json!({})).await.expect("whole read");
    assert!(ax_reply_has_rows(&whole), "tree: {}", whole.value);
    let page = ax_tree_read(&rig, json!({"after": 0}))
        .await
        .expect("a cut read keeps pages for observe({after})");
    assert!(ax_reply_has_rows(&page), "page: {}", page.value);

    // The window lists as Doc but the read comes back private: refused, and no page of it is
    // served afterwards under the stale listed title.
    let rig = ax_privacy_rig("Doc", AX_PRIVATE_TITLE, AX_PAGED_ROWS, false).await;
    let result = ax_tree_read(&rig, json!({})).await;
    assert_ax_refused_without_tree(result, "secure_input_active", "private paged read");
    let reads = ax_tree_reads_sent(&rig.log);
    let page = ax_tree_read(&rig, json!({"after": 0})).await;
    let err = match page {
        Ok(reply) => panic!(
            "a page of a refused private read must not be served, got {}",
            ax_head(&reply.value)
        ),
        Err(err) => err,
    };
    assert_eq!(err.effect(), Effect::NotSent);
    let shown = format!("{err:?}");
    for leaked in ["Save", "Inbox", "AXButton", "tok-save"] {
        assert!(!shown.contains(leaked), "page refusal leaked {leaked}: {shown}");
    }
    assert_eq!(
        ax_tree_reads_sent(&rig.log),
        reads,
        "a page read is served from the host's pages, never a new driver read"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn ax_pages_of_an_earlier_read_are_gone_after_a_refusal_before_the_driver() {
    let rig = ax_privacy_rig("Doc", "Doc", AX_PAGED_ROWS, false).await;
    let whole = ax_tree_read(&rig, json!({})).await.expect("admitted whole read");
    assert!(ax_reply_has_rows(&whole), "tree: {}", ax_head(&whole.value));
    rig.engine
        .secure_input_override
        .store(true, std::sync::atomic::Ordering::Release);
    let reads = ax_tree_reads_sent(&rig.log);
    let result = ax_tree_read(&rig, json!({})).await;
    assert_ax_refused_without_tree(result, "secure_input_active", "secure input on");
    assert_eq!(ax_tree_reads_sent(&rig.log), reads, "refused before the driver");
    rig.engine
        .secure_input_override
        .store(false, std::sync::atomic::Ordering::Release);

    // Secure input is off again: the pages of the read from before the refusal are not served.
    let page = ax_tree_read(&rig, json!({"after": 0})).await;
    let err = match page {
        Ok(reply) => panic!(
            "pages kept across a privacy refusal must not be served, got {}",
            ax_head(&reply.value)
        ),
        Err(err) => err,
    };
    assert_eq!(err.effect(), Effect::NotSent);
    let shown = format!("{err:?}");
    for leaked in ["Save", "Inbox", "AXButton", "tok-save"] {
        assert!(!shown.contains(leaked), "page refusal leaked {leaked}: {shown}");
    }

    // A fresh read of the window still works.
    let fresh = ax_tree_read(&rig, json!({})).await.expect("a fresh read");
    assert!(ax_reply_has_rows(&fresh), "tree: {}", ax_head(&fresh.value));
}

#[cfg(unix)]
#[tokio::test]
async fn ax_read_is_refused_while_secure_input_is_active() {
    let rig = ax_privacy_rig("Doc", "Doc", 2, false).await;
    rig.engine
        .secure_input_override
        .store(true, std::sync::atomic::Ordering::Release);
    let before = ax_tree_reads_sent(&rig.log);
    let result = ax_tree_read(&rig, json!({})).await;
    assert_ax_refused_without_tree(result, "secure_input_active", "secure input on");
    assert_eq!(
        ax_tree_reads_sent(&rig.log),
        before,
        "secure input must refuse the AX read before the driver is asked"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn ax_read_of_an_excluded_app_is_refused_without_a_tree() {
    let rig = ax_privacy_rig("Doc", "Doc", 2, false).await;
    // The first admitted read creates the bound entry the app is then swapped on.
    ax_tree_read(&rig, json!({}))
        .await
        .expect("an admitted read of the bound window");
    {
        let mut inner = rig.engine.inner.lock().await;
        let key = CuaAppEngine::bound_key(&bound_ctx()).expect("bound key");
        let bound = inner.bound.get_mut(&key).expect("bound by bind_app");
        bound.bundle_id = Some("com.1password.1password".into());
    }
    let before = ax_tree_reads_sent(&rig.log);
    let result = ax_tree_read(&rig, json!({})).await;
    assert_ax_refused_without_tree(result, "app_excluded", "excluded app");
    assert_eq!(
        ax_tree_reads_sent(&rig.log),
        before,
        "an excluded app's tree is never read"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn ax_read_refuses_when_secure_input_turns_on_during_the_driver_call() {
    let rig = ax_privacy_rig("Doc", "Doc", 2, true).await;
    let (task, held) = ax_hold_tree_read(&rig).await;
    rig.engine
        .secure_input_override
        .store(true, std::sync::atomic::Ordering::Release);
    let result = ax_release_tree_read(task, held).await;
    assert_ax_refused_without_tree(result, "secure_input_active", "secure input mid read");
    assert_eq!(ax_tree_reads_sent(&rig.log), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn ax_read_refuses_when_secure_input_flickers_during_the_driver_call() {
    // The helper reports secure input on and off again while the driver read is held: no 5 ms
    // sample has to land inside that moment for the read to be refused.
    let rig = ax_privacy_rig("Doc", "Doc", 2, true).await;
    let (task, held) = ax_hold_tree_read(&rig).await;
    rig.engine.set_helper_secure_input_active(true);
    rig.engine.set_helper_secure_input_active(false);
    let result = ax_release_tree_read(task, held).await;
    assert_ax_refused_without_tree(result, "secure_input_active", "secure input flicker");
}

/// The live preview entry this thread keeps for the bound window (pid 42, window 7), if any.
#[cfg(unix)]
fn ax_live_target(rig: &AxPrivacyRig) -> Option<crate::cua::live_frames::LiveTargetInfo> {
    rig.engine
        .live_targets
        .lock()
        .unwrap()
        .get(&ThreadId::new("thread-a"))?
        .iter()
        .find(|e| e.pid == 42 && e.window_id == 7)
        .cloned()
}

#[cfg(unix)]
#[tokio::test]
async fn ax_live_target_returns_once_a_refused_window_reads_normal_again() {
    let rig = ax_privacy_rig("Doc", AX_PRIVATE_TITLE, 2, false).await;
    assert!(ax_live_target(&rig).is_some(), "binding records the live target");
    let result = ax_tree_read(&rig, json!({})).await;
    assert_ax_refused_without_tree(result, "secure_input_active", "private title in tree");
    assert!(
        ax_live_target(&rig).is_none(),
        "a window refused as private leaves live view"
    );

    // The window is normal again: the admitted read brings its live target back, under the
    // title that read saw.
    std::fs::write(&rig.title, "Notes").unwrap();
    let reply = ax_tree_read(&rig, json!({}))
        .await
        .expect("the window reads normally again");
    assert!(ax_reply_has_rows(&reply), "tree: {}", ax_head(&reply.value));
    let restored = ax_live_target(&rig).expect("an admitted read restores the live target");
    assert_eq!(restored.window_title.as_deref(), Some("Notes"));
    assert_eq!(restored.bundle_id.as_deref(), Some("com.apple.TextEdit"));
}

#[cfg(unix)]
#[tokio::test]
async fn ax_read_of_a_normal_window_still_returns_its_tree() {
    let rig = ax_privacy_rig("Doc", "Doc", 2, false).await;
    let reply = ax_tree_read(&rig, json!({}))
        .await
        .expect("a normal window's tree is returned");
    assert!(ax_reply_has_rows(&reply), "tree: {}", reply.value);
    assert_eq!(reply.effect, Effect::NotSent);
}

/// A rig whose window belongs to Chrome.
#[cfg(unix)]
async fn browser_privacy_rig(listed_title: &str, tree_title: &str, rows: usize) -> AxPrivacyRig {
    let rig = ax_privacy_rig(listed_title, tree_title, rows, false).await;
    for binding in rig.engine.inner.lock().await.bindings.values_mut() {
        *binding = ("com.google.Chrome".into(), Some("com.google.Chrome".into()));
    }
    rig
}

#[cfg(unix)]
fn calls_of(rig: &AxPrivacyRig, tool: &str) -> usize {
    let log = std::fs::read_to_string(&rig.log).unwrap();
    log.lines()
        .filter(|line| serde_json::from_str::<Value>(line).unwrap()["tool"] == tool)
        .count()
}

/// Presses a key that names no element, and says whether the driver got it.
#[cfg(unix)]
async fn browser_key_lands(rig: &AxPrivacyRig) -> bool {
    let before = calls_of(rig, "press_key");
    let ctx = startup_ctx_from(bound_ctx());
    let answer = rig
        .engine
        .call(ctx, AppMethod::PressKey, json!({"key": "a"}))
        .await;
    if let Err(error) = &answer {
        assert_eq!(error.code(), "stale_reference");
        assert!(error.nothing_sent());
    }
    assert_eq!(
        calls_of(rig, "press_key") - before,
        usize::from(answer.is_ok())
    );
    answer.is_ok()
}

/// Input that names no element needs no read of its own, so a browser window takes none until a read showed an
/// ordinary window. Whatever spoils that, through any handle or kind of read, ends it.
#[cfg(unix)]
#[tokio::test]
async fn a_browser_window_takes_no_input_before_an_ordinary_read() {
    let rig = browser_privacy_rig("Account", AX_PRIVATE_TITLE, AX_PAGED_ROWS).await;
    let call = |ctx, method, args| rig.engine.call(ctx, method, args);
    let tree = AppMethod::GetAccessibilityTree;
    let mut other_handle = bound_ctx();
    other_handle.target_ref.as_mut().unwrap()["id"] = json!("another-handle");

    assert!(!browser_key_lands(&rig).await, "never read");
    let menu = json!({"path": ["Edit", "Select All"]});
    call(bound_ctx(), AppMethod::InvokeMenu, menu)
        .await
        .expect_err("a menu needs the read too");
    assert_eq!(calls_of(&rig, "invoke_menu"), 0);
    let private = ax_tree_read(&rig, json!({})).await.expect_err("private");
    assert!(!browser_key_lands(&rig).await, "private tree");

    for spoiler in [
        "tree",
        "screenshot",
        "other handle, then a cached page",
        "private, then an untitled picture",
        "driver refuses",
        "new driver",
    ] {
        std::fs::write(&rig.title, "Account").unwrap();
        ax_tree_read(&rig, json!({})).await.expect("ordinary window");
        assert!(browser_key_lands(&rig).await, "before {spoiler}");
        ax_tree_read(&rig, json!({})).await.expect("pages to serve later");
        std::fs::write(&rig.title, AX_PRIVATE_TITLE).unwrap();
        match spoiler {
            "tree" => drop(ax_tree_read(&rig, json!({})).await.expect_err(spoiler)),
            "screenshot" => {
                let error = call(bound_ctx(), AppMethod::Screenshot, json!({}))
                    .await
                    .expect_err(spoiler);
                assert_eq!(error.code(), private.code(), "refused as private");
            }
            "other handle, then a cached page" => {
                call(other_handle.clone(), tree, json!({}))
                    .await
                    .expect_err(spoiler);
                let reads = calls_of(&rig, "get_window_state");
                call(bound_ctx(), tree, json!({"after": 0}))
                    .await
                    .expect_err("its cached page is private too");
                assert_eq!(calls_of(&rig, "get_window_state"), reads);
            }
            "private, then an untitled picture" => {
                ax_tree_read(&rig, json!({})).await.expect_err(spoiler);
                std::fs::write(&rig.title, "").unwrap();
                call(bound_ctx(), AppMethod::Screenshot, json!({}))
                    .await
                    .expect_err("no pixels of a window known to be private");
            }
            "driver refuses" => {
                std::fs::write(&rig.title, spoiler).unwrap();
                ax_tree_read(&rig, json!({})).await.expect_err(spoiler);
                std::fs::write(&rig.title, "").unwrap();
                ax_tree_read(&rig, json!({})).await.expect_err("still private");
            }
            _ => rig
                .engine
                .restart_driver
                .store(true, std::sync::atomic::Ordering::SeqCst),
        }
        assert!(!browser_key_lands(&rig).await, "after {spoiler}");
    }
}

/// A click whose element went stale is looked up in a fresh read. If that read shows a private window, the click
/// is not sent again.
#[cfg(unix)]
#[tokio::test]
async fn a_recovered_click_stops_at_a_window_that_turned_private() {
    let rig = browser_privacy_rig("Account", "Account", 2).await;
    let read = ax_tree_read(&rig, json!({})).await.expect("ordinary window");
    let element = read.value["elements"][1]["ref"].clone();
    std::fs::write(rig.title.with_file_name("stale-click"), "").unwrap();
    rig.engine
        .call(
            startup_ctx_from(bound_ctx()),
            AppMethod::Click,
            json!({"elementRef": element}),
        )
        .await
        .expect_err("private by now");
    assert_eq!(calls_of(&rig, "click"), 1);
    assert!(!browser_key_lands(&rig).await);
}

/// A driver that cannot check a picture's basis makes the host list the windows right before the click. If that last
/// list is the first to show a private window, the click is not sent.
#[cfg(unix)]
#[tokio::test]
async fn a_click_stops_when_the_last_list_shows_a_private_window() {
    let mut lists_before_click = 0;
    for private in [false, true] {
        let rig = browser_privacy_rig("Account", "Account", 2).await;
        rig.engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await
            .expect("picture");
        let key = CuaAppEngine::bound_key(&bound_ctx()).unwrap();
        let region = {
            let mut inner = rig.engine.inner.lock().await;
            let params = ["pid", "window_id", "x", "y", "coordinate_space", "session"];
            inner
                .driver
                .as_mut()
                .unwrap()
                .advertise_only("click", &params);
            let shot = inner.bound[&key].latest_screenshot.as_ref().unwrap();
            shot.region_id.clone()
        };
        if private {
            let ordinary = (lists_before_click - 1).to_string();
            std::fs::write(rig.title.with_file_name("private-list"), ordinary).unwrap();
        }
        let listed = calls_of(&rig, "list_windows");
        let answer = rig
            .engine
            .call(
                startup_ctx_from(bound_ctx()),
                AppMethod::Click,
                json!({"x": 0, "y": 0, "regionId": region}),
            )
            .await;
        assert_eq!(calls_of(&rig, "click"), usize::from(!private), "{answer:?}");
        if private {
            assert_eq!(answer.expect_err("private by now").code(), "stale_reference");
            assert_eq!(calls_of(&rig, "list_windows") - listed, lists_before_click);
        } else {
            let log = std::fs::read_to_string(&rig.log).unwrap();
            lists_before_click = log
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap()["tool"].clone())
                .take_while(|tool| tool != "click")
                .filter(|tool| tool == "list_windows")
                .count()
                - listed;
        }
    }
}

/// A new driver starts with what the host learned from the one before: private windows stay private, whatever reads
/// them first, and ordinary ones must be read again.
#[cfg(unix)]
#[tokio::test]
async fn a_new_driver_keeps_private_windows_and_forgets_ordinary_ones() {
    for (title, wait_reads_it) in [(AX_PRIVATE_TITLE, true), ("Account", false)] {
        let rig = browser_privacy_rig("Account", title, 2).await;
        let read = ax_tree_read(&rig, json!({})).await;
        assert_eq!(read.is_ok(), title == "Account");
        rig.engine
            .restart_driver
            .store(true, std::sync::atomic::Ordering::SeqCst);
        if wait_reads_it {
            std::fs::write(&rig.title, "").unwrap();
            let reads = calls_of(&rig, "get_window_state");
            let ctx = startup_ctx_from(bound_ctx());
            rig.engine
                .call(ctx, AppMethod::WaitFor, json!({"name": "Save 1"}))
                .await
                .expect("the wait reads the untitled window");
            assert!(calls_of(&rig, "get_window_state") > reads);
        }
        assert!(!browser_key_lands(&rig).await, "{title}");
    }
}

/// A wait that reads a window which the host refuses to observe must not open it to keys.
#[cfg(unix)]
#[tokio::test]
async fn a_refusal_before_the_read_ends_an_ordinary_verdict() {
    let rig = browser_privacy_rig("Account", "Account", 2).await;
    ax_tree_read(&rig, json!({})).await.expect("ordinary window");
    assert!(browser_key_lands(&rig).await);
    let key = CuaAppEngine::bound_key(&bound_ctx()).unwrap();
    let mut inner = rig.engine.inner.lock().await;
    inner.cell_trackers.clear();
    let bound = inner.bound.get_mut(&key).unwrap();
    for window in bound.bound_windows.iter_mut().flatten() {
        window.title = AX_PRIVATE_TITLE.into();
    }
    drop(inner);
    let reads = calls_of(&rig, "get_window_state");
    ax_tree_read(&rig, json!({})).await.expect_err("the host knows it as private");
    assert_eq!(calls_of(&rig, "get_window_state"), reads);
    assert!(!browser_key_lands(&rig).await);
}

/// A browser without a window opens its first one from the menu. Once it has one, that handle's menu is refused.
#[cfg(unix)]
#[tokio::test]
async fn a_windowless_browser_handle_reaches_the_menu_only_without_windows() {
    for (windows, off_screen) in [(false, false), (true, false), (true, true)] {
        let rig = browser_privacy_rig("Account", "Account", 2).await;
        ax_tree_read(&rig, json!({})).await.expect("bound");
        if off_screen {
            std::fs::write(rig.title.with_file_name("off-screen"), "").unwrap();
        }
        let key = CuaAppEngine::bound_key(&bound_ctx()).unwrap();
        let mut inner = rig.engine.inner.lock().await;
        inner.bound.get_mut(&key).unwrap().window_id = 0;
        if !windows {
            inner.bound.get_mut(&key).unwrap().pid = 41;
        }
        let answer = rig
            .engine
            .refuse_menu_over_browser_windows(&mut inner, &bound_ctx(), &key)
            .await;
        assert_eq!(answer.is_err(), windows, "{answer:?}");
        let (bound, driver) = (&inner.bound[&key], inner.driver.as_ref());
        let allowed = |tool| CuaAppEngine::refuse_unread_browser(driver, bound, tool).is_ok();
        assert!(allowed("invoke_menu"));
        assert!(!allowed("press_key"));
    }
}

/// A picture without a title is refused by the listed one. Where nothing says private, it counts as a read.
#[cfg(unix)]
#[tokio::test]
async fn an_untitled_picture_is_judged_by_the_listed_title() {
    for (listed, ordinary) in [(AX_PRIVATE_TITLE, false), ("Account", true), ("", true)] {
        let rig = browser_privacy_rig(listed, "", 2).await;
        let picture = rig
            .engine
            .call(bound_ctx(), AppMethod::Screenshot, json!({}))
            .await;
        assert_eq!(picture.is_ok(), ordinary, "{listed:?}");
        assert_eq!(browser_key_lands(&rig).await, ordinary, "{listed:?}");
    }
}
