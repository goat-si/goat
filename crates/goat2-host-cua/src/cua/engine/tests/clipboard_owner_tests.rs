// Same-cell clipboard ownership through the engine: a fake driver stands in for the app (its copy
// moves a counter file), a fake pasteboard reads that file plus writes from "outside".

#[cfg(unix)]
struct FakeBoard {
    app_writes: std::path::PathBuf,
    external: std::sync::atomic::AtomicI64,
    /// Counts reads down; the read that reaches zero first lands `write_delta` outside writes.
    write_on_read: std::sync::atomic::AtomicI64,
    write_delta: std::sync::atomic::AtomicI64,
}

#[cfg(unix)]
impl crate::cua::desktop::clipboard_owner::PasteboardChangeCount for FakeBoard {
    fn change_count(&self) -> Option<i64> {
        use std::sync::atomic::Ordering;
        if self.write_on_read.load(Ordering::SeqCst) > 0
            && self.write_on_read.fetch_sub(1, Ordering::SeqCst) == 1
        {
            let delta = self.write_delta.load(Ordering::SeqCst).max(1);
            self.external.fetch_add(delta, Ordering::SeqCst);
        }
        let app: i64 = std::fs::read_to_string(&self.app_writes)
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        Some(100 + app + self.external.load(Ordering::SeqCst))
    }
}

#[cfg(unix)]
fn pastes_sent(log: &std::path::Path) -> usize {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("\"clipboard_paste_received\""))
        .count()
}

#[cfg(unix)]
struct ClipboardRig {
    _dir: tempfile::TempDir,
    engine: CuaAppEngine,
    board: Arc<FakeBoard>,
    log: std::path::PathBuf,
    /// While this file exists, the next paste answers "session ended" once (the driver revives).
    dead_once: std::path::PathBuf,
}

/// A bound, observed TextEdit-like window behind a fake driver whose copy moves the fake counter.
#[cfg(unix)]
async fn clipboard_rig() -> ClipboardRig {
    let dir = tempfile::Builder::new()
        .prefix("cua-clipboard-owner-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let app_writes = dir.path().join("app-clipboard-writes");
    let dead_once = dir.path().join("paste-session-dead-once");
    let extra = format!(
        r#"
        if name == "get_window_state":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{{"x":0,"y":0,"width":400,"height":300}},
                "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXTextArea \"Body\"",
                "elements_complete":True,"snapshot_id":"snap-clip",
                "elements":[
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":400,"h":300}}}},
                    {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Body","frame":{{"x":10,"y":10,"w":300,"h":200}}}}
                ]
            }})}})
            handled = True
        elif name in ("press_key", "hotkey", "invoke_menu"):
            text = json.dumps(args).lower()
            path = args.get("path") or []
            last = str(path[-1]).lower() if path else ""
            if last == "copy" or last.startswith("copy ") or (name != "invoke_menu" and ('"c"' in text or "+c\"" in text)):
                count_path = {app_writes:?}
                try:
                    current = int(open(count_path).read().strip() or "0")
                except OSError:
                    current = 0
                with open(count_path, "w") as f:
                    f.write(str(current + 1))
            is_paste = last == "paste" or (name != "invoke_menu" and ('"v"' in text or "+v\"" in text))
            if name == "invoke_menu" and last == "locked":
                # The pinned driver's answer for an item that stays disabled after it validated the menu.
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{"effect":"refused","status":"refused","code":"background_unavailable","dispatch":"validation_posted","dispatched":False,"keys_sent":True,"next_call":{{"tool":"get_window_state","arguments":{{"pid":42,"window_id":7}}}},"refusal":{{"code":"background_unavailable","message":"call bring_to_front"}}}},"call bring_to_front")}})
            elif is_paste and os.path.exists({dead_once:?}):
                os.remove({dead_once:?})
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{"effect":"refused","refusal":{{"code":"session_ended"}}}},"session ended")}})
            else:
                if is_paste:
                    log_event({{"clipboard_paste_received": name}})
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed"}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "clipboard-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let mut engine = CuaAppEngine::new(Some(launch), None, desk.clone());
    engine.set_strict_input_guards(true);
    let board = Arc::new(FakeBoard {
        app_writes: app_writes.clone(),
        external: std::sync::atomic::AtomicI64::new(0),
        write_on_read: std::sync::atomic::AtomicI64::new(0),
        write_delta: std::sync::atomic::AtomicI64::new(1),
    });
    engine.pasteboard = board.clone();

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
    engine
        .call(clipboard_cell(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    ClipboardRig {
        _dir: dir,
        engine,
        board,
        log,
        dead_once,
    }
}

#[cfg(unix)]
fn clipboard_cell() -> AppCallCtx {
    startup_ctx_from(bound_ctx())
}

#[cfg(unix)]
fn assert_paste_blocked(result: Result<AppReply, AppError>, why: &str) {
    let err = result.expect_err(why);
    assert_eq!(err.code(), "permission_denied", "{why}");
    assert_eq!(
        err.detail().map(|d| d.as_str()),
        Some("clipboard_paste_blocked"),
        "{why}"
    );
    assert!(err.nothing_sent(), "{why}");
}

#[cfg(unix)]
#[tokio::test]
async fn paste_is_admitted_only_on_the_cells_own_unchanged_copy() {
    use std::sync::atomic::Ordering;
    let ClipboardRig {
        _dir,
        engine,
        board,
        log,
        ..
    } = clipboard_rig().await;
    let cell = clipboard_cell;
    let press = |key: &str| json!({ "key": key });
    let assert_blocked = assert_paste_blocked;

    // 1. Nothing copied in this cell: the person's clipboard stays out of reach.
    assert_blocked(
        engine.call(cell(), AppMethod::PressKey, press("cmd+v")).await,
        "paste without a copy",
    );
    assert_blocked(
        engine
            .call(cell(), AppMethod::InvokeMenu, json!({"path": ["Edit", "Paste"]}))
            .await,
        "menu paste without a copy",
    );
    assert_eq!(pastes_sent(&log), 0);

    // 2. A copy that wrote nothing (the cut below leaves the counter alone) owns nothing.
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+x"))
        .await
        .expect("no-op cut is sent");
    assert_blocked(
        engine.call(cell(), AppMethod::PressKey, press("cmd+v")).await,
        "paste after a copy that wrote nothing",
    );
    assert_eq!(pastes_sent(&log), 0);

    // 3. The cell's own copy moved the counter by one: chord and menu paste go through.
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+c"))
        .await
        .expect("copy");
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+v"))
        .await
        .expect("paste of the cell's own copy");
    engine
        .call(cell(), AppMethod::InvokeMenu, json!({"path": ["Edit", "Paste"]}))
        .await
        .expect("menu paste of the cell's own copy");
    assert_eq!(pastes_sent(&log), 2);

    // 4. Another cell never pastes this cell's copy.
    let mut other = cell();
    other.cell_id = format!("{}-other", other.cell_id);
    assert_blocked(
        engine.call(other.clone(), AppMethod::PressKey, press("cmd+v")).await,
        "paste from another cell",
    );
    assert_eq!(pastes_sent(&log), 2);

    // 5. Something else writes the clipboard after the copy: ownership is gone for good.
    board.external.fetch_add(1, Ordering::SeqCst);
    assert_blocked(
        engine.call(cell(), AppMethod::PressKey, press("cmd+v")).await,
        "paste after an outside write",
    );
    assert_eq!(pastes_sent(&log), 2);

    // 6. An outside write between admission and dispatch: the last check refuses, nothing sent.
    engine
        .call(cell(), AppMethod::InvokeMenu, json!({"path": ["Edit", "Copy"]}))
        .await
        .expect("menu copy");
    board.write_on_read.store(2, Ordering::SeqCst);
    assert_blocked(
        engine.call(cell(), AppMethod::PressKey, press("cmd+v")).await,
        "outside write between admission and dispatch",
    );
    assert_eq!(board.write_on_read.load(Ordering::SeqCst), 0, "admission and dispatch both read");
    assert_eq!(pastes_sent(&log), 2);

    // 7a. A copy advancing by +2 within the guarded span: a Windows/Linux multi-representation copy
    // owns the clipboard; on macOS one copy moves changeCount exactly once, so +2 is another writer.
    board.write_delta.store(1, Ordering::SeqCst);
    board.write_on_read.store(3, Ordering::SeqCst);
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+c"))
        .await
        .expect("multi-representation copy");
    let multi = usize::from(crate::cua::desktop::clipboard_owner::MAX_COPY_CHANGE_DELTA >= 2);
    if multi == 1 {
        engine
            .call(cell(), AppMethod::PressKey, press("cmd+v"))
            .await
            .expect("paste after multi-representation +2 copy");
    } else {
        assert_blocked(
            engine.call(cell(), AppMethod::PressKey, press("cmd+v")).await,
            "macOS copy that moved changeCount by +2",
        );
    }
    assert_eq!(pastes_sent(&log), 2 + multi);

    // 7b. A copy racing heavy outside writes (counter moved by +5 > MAX_COPY_CHANGE_DELTA) owns nothing.
    board.write_delta.store(4, Ordering::SeqCst);
    board.write_on_read.store(3, Ordering::SeqCst);
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+c"))
        .await
        .expect("copy");
    board.write_delta.store(1, Ordering::SeqCst);
    assert_blocked(
        engine.call(cell(), AppMethod::PressKey, press("cmd+v")).await,
        "copy that exceeded MAX_COPY_CHANGE_DELTA (+5)",
    );
    assert_eq!(pastes_sent(&log), 2 + multi);

    // 8. A fresh copy in the other cell is that cell's own; the first cell's claim is gone.
    engine
        .call(other.clone(), AppMethod::PressKey, press("cmd+c"))
        .await
        .expect("other cell copy");
    engine
        .call(other, AppMethod::PressKey, press("cmd+v"))
        .await
        .expect("other cell pastes its own copy");
    assert_blocked(
        engine.call(cell(), AppMethod::PressKey, press("cmd+v")).await,
        "first cell after the other cell copied",
    );
    assert_eq!(pastes_sent(&log), 3 + multi);
}

#[cfg(unix)]
#[tokio::test]
async fn tab_copy_and_app_paste_share_cell_clipboard_provenance() {
    use std::sync::atomic::Ordering;
    let ClipboardRig {
        _dir,
        engine,
        board,
        log,
        ..
    } = clipboard_rig().await;
    let cell = clipboard_cell();
    let press = |key: &str| json!({ "key": key });

    // Before copying in tab, neither tab nor app owns the clipboard.
    assert!(!engine.cell_owns_clipboard(&cell.thread, &cell.cell_id).await);
    assert_paste_blocked(
        engine.call(cell.clone(), AppMethod::PressKey, press("cmd+v")).await,
        "app paste before tab copy",
    );

    // A Chromium tab copy moves the counter once on every platform's bound: on macOS it declares
    // the pasteboard once and then writes every representation (HTML, plain text, Chromium source
    // types). Measured on macOS with Chrome 157 through CDP `commands: ["copy"]`, the path
    // `tab.press("cmd+c")` takes: changeCount +1 in 8 of 8 copies, rich HTML and textarea alike.
    let before = engine
        .begin_cell_clipboard_copy(&cell.thread, &cell.cell_id)
        .await;
    board.external.fetch_add(1, Ordering::SeqCst);
    engine
        .finish_cell_clipboard_copy(&cell.thread, &cell.cell_id, before, true)
        .await;

    // Same cell can now paste into the desktop app AND owns clipboard for tab paste.
    assert!(engine.cell_owns_clipboard(&cell.thread, &cell.cell_id).await);
    engine
        .call(cell.clone(), AppMethod::PressKey, press("cmd+v"))
        .await
        .expect("app paste after tab copy");
    assert_eq!(pastes_sent(&log), 1);

    // Different cell does not inherit ownership.
    assert!(!engine.cell_owns_clipboard(&cell.thread, "other-cell").await);

    // External write revokes ownership for both tab and app.
    board.external.fetch_add(1, Ordering::SeqCst);
    assert!(!engine.cell_owns_clipboard(&cell.thread, &cell.cell_id).await);
    assert_paste_blocked(
        engine.call(cell.clone(), AppMethod::PressKey, press("cmd+v")).await,
        "app paste after external write",
    );
    assert_eq!(pastes_sent(&log), 1);

    // A tab copy that moved the counter by +2 follows the platform bound: a Windows/Linux
    // multi-format write owns it; on macOS the second move is another writer, so nothing is owned.
    let before = engine
        .begin_cell_clipboard_copy(&cell.thread, &cell.cell_id)
        .await;
    board.external.fetch_add(2, Ordering::SeqCst);
    engine
        .finish_cell_clipboard_copy(&cell.thread, &cell.cell_id, before, true)
        .await;
    assert_eq!(
        engine.cell_owns_clipboard(&cell.thread, &cell.cell_id).await,
        crate::cua::desktop::clipboard_owner::MAX_COPY_CHANGE_DELTA >= 2,
        "a +2 tab copy is the cell's own only where one copy may move the counter more than once",
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_paste_retried_after_session_recovery_checks_the_clipboard_again() {
    use std::sync::atomic::Ordering;
    let rig = clipboard_rig().await;
    let press = |key: &str| json!({ "key": key });
    rig.engine
        .call(clipboard_cell(), AppMethod::PressKey, press("cmd+c"))
        .await
        .expect("copy");

    // The driver's session ends on the paste and is revived; the retried paste goes through when
    // nothing touched the clipboard meanwhile (this proves the retry path runs).
    std::fs::write(&rig.dead_once, "1").unwrap();
    rig.engine
        .call(clipboard_cell(), AppMethod::PressKey, press("cmd+v"))
        .await
        .expect("retried paste of the cell's own copy");
    assert!(!rig.dead_once.exists(), "the first paste attempt hit the ended session");
    assert_eq!(pastes_sent(&rig.log), 1);

    // An outside write during recovery (reads: admission, dispatch, then the retry check).
    std::fs::write(&rig.dead_once, "1").unwrap();
    rig.board.write_on_read.store(3, Ordering::SeqCst);
    assert_paste_blocked(
        rig.engine
            .call(clipboard_cell(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "outside write while the session was revived",
    );
    assert!(!rig.dead_once.exists(), "the first paste attempt hit the ended session");
    assert_eq!(rig.board.write_on_read.load(Ordering::SeqCst), 0);
    assert_eq!(pastes_sent(&rig.log), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn finder_item_copy_from_the_menu_owns_the_clipboard_for_move_here() {
    // Live field retro 20261211.1: Finder's Edit > "Copy 3 Items" then alt+cmd+v (Move Item
    // Here) was refused as clipboard_paste_blocked although the cell made that copy itself.
    let ClipboardRig {
        _dir, engine, log, ..
    } = clipboard_rig().await;
    let cell = clipboard_cell;
    assert_paste_blocked(
        engine
            .call(cell(), AppMethod::PressKey, json!({"key": "alt+cmd+v"}))
            .await,
        "move here without a copy",
    );
    engine
        .call(
            cell(),
            AppMethod::InvokeMenu,
            json!({"path": ["Edit", "Copy 3 Items"]}),
        )
        .await
        .expect("finder item copy");
    engine
        .call(cell(), AppMethod::PressKey, json!({"key": "alt+cmd+v"}))
        .await
        .expect("move here of the cell's own finder copy");
    assert_eq!(pastes_sent(&log), 1);
    engine
        .call(
            cell(),
            AppMethod::InvokeMenu,
            json!({"path": ["Edit", "Copy \u{201c}report.txt\u{201d}"]}),
        )
        .await
        .expect("finder single item copy");
    engine
        .call(cell(), AppMethod::PressKey, json!({"key": "cmd+v"}))
        .await
        .expect("paste of the cell's own single item copy");
    assert_eq!(pastes_sent(&log), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn foreground_escalation_revalidates_paste_and_refreshes_copy_baseline() {
    let dir = tempfile::Builder::new()
        .prefix("cua-clip-fg-escalate-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let app_writes = dir.path().join("app-clipboard-writes");
    let bump_on_bg_paste = dir.path().join("bump-on-bg-paste");
    let extra = format!(
        r#"
        if name == "get_window_state":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{{"x":0,"y":0,"width":400,"height":300}},
                "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXTextArea \"Body\"",
                "elements_complete":True,"snapshot_id":"snap-clip-fg",
                "elements":[
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":400,"h":300}}}},
                    {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Body","frame":{{"x":10,"y":10,"w":300,"h":200}}}}
                ]
            }})}})
            handled = True
        elif name == "bring_to_front":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed","activated":True}})}})
            handled = True
        elif name == "press_key":
            key_s = str(args.get("key") or "").lower()
            is_copy = key_s.endswith("+c")
            is_paste = key_s.endswith("+v")
            if args.get("delivery_mode") == "background":
                if is_paste and os.path.exists({bump_on_bg_paste:?}):
                    # Simulate the user copying something else while the background paste refused.
                    os.remove({bump_on_bg_paste:?})
                    count_path = {app_writes:?}
                    cur = int(open(count_path).read().strip() or "0") if os.path.exists(count_path) else 0
                    with open(count_path, "w") as f:
                        f.write(str(cur + 1))
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{
                    "effect":"refused",
                    "code":"background_unavailable",
                    "request_accepted":False
                }},"window refuses background key")}})
            else:
                if is_copy:
                    count_path = {app_writes:?}
                    cur = int(open(count_path).read().strip() or "0") if os.path.exists(count_path) else 0
                    with open(count_path, "w") as f:
                        f.write(str(cur + 1))
                if is_paste:
                    log_event({{"clipboard_paste_received": args.get("delivery_mode")}})
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed","delivery_mode":args.get("delivery_mode")}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "clip-fg-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let mut engine = CuaAppEngine::new(Some(launch), None, desk);
    engine.set_strict_input_guards(true);
    let board = Arc::new(FakeBoard {
        app_writes: app_writes.clone(),
        external: std::sync::atomic::AtomicI64::new(0),
        write_on_read: std::sync::atomic::AtomicI64::new(0),
        write_delta: std::sync::atomic::AtomicI64::new(1),
    });
    engine.pasteboard = board;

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
    engine
        .call(clipboard_cell(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    engine
        .call(
            clipboard_cell(),
            AppMethod::BringToFront,
            json!({"settle": false}),
        )
        .await
        .expect("bringToFront");

    // 1. Copy refuses in background -> escalates to foreground -> must refresh copy_before and grant ownership.
    engine
        .call(clipboard_cell(), AppMethod::PressKey, json!({"key": "cmd+c"}))
        .await
        .expect("escalated copy succeeds and establishes ownership");

    // 2. Paste refuses in background, during which an external clipboard change occurs ->
    //    foreground escalation retry MUST fail closed with clipboard_paste_blocked.
    std::fs::write(&bump_on_bg_paste, "1").unwrap();
    assert_paste_blocked(
        engine
            .call(clipboard_cell(), AppMethod::PressKey, json!({"key": "cmd+v"}))
            .await,
        "paste after clipboard mutated during background_unavailable refusal",
    );
    assert_eq!(pastes_sent(&log), 0, "stale clipboard must never be pasted");

    // 3. Re-copy in foreground escalation, then paste with unchanged clipboard -> succeeds once.
    engine
        .call(clipboard_cell(), AppMethod::PressKey, json!({"key": "cmd+c"}))
        .await
        .expect("second escalated copy");
    engine
        .call(clipboard_cell(), AppMethod::PressKey, json!({"key": "cmd+v"}))
        .await
        .expect("escalated paste with intact ownership");
    assert_eq!(pastes_sent(&log), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn stale_recovery_then_foreground_escalation_revalidates_paste() {
    let dir = tempfile::Builder::new()
        .prefix("cua-clip-stale-fg-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let app_writes = dir.path().join("app-clipboard-writes");
    let obs_counter = dir.path().join("obs-count");
    let bump_on_bg_paste = dir.path().join("bump-on-bg-paste");
    let extra = format!(
        r#"
        if name == "get_window_state":
            cpath = {obs_counter:?}
            n = (int(open(cpath).read().strip() or "0") if os.path.exists(cpath) else 0) + 1
            open(cpath, "w").write(str(n))
            tok = "t1" if n == 1 else "t1-fresh"
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{
                "pid":42,"window_id":7,"window_title":"Doc",
                "window_bounds":{{"x":0,"y":0,"width":400,"height":300}},
                "tree_markdown":"- [0] AXWindow \"Doc\"\n  - [1] AXTextArea \"Body\"",
                "elements_complete":True,"snapshot_id":f"snap-stale-{{n}}",
                "elements":[
                    {{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":400,"h":300}}}},
                    {{"element_index":1,"element_token":tok,"parent_index":0,"role":"AXTextArea","label":"Body","frame":{{"x":10,"y":10,"w":300,"h":200}}}}
                ]
            }})}})
            handled = True
        elif name == "bring_to_front":
            send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed","activated":True}})}})
            handled = True
        elif name == "press_key":
            key_s = str(args.get("key") or "").lower()
            is_copy = key_s.endswith("+c")
            is_paste = key_s.endswith("+v")
            tok = args.get("element_token")
            if is_copy:
                count_path = {app_writes:?}
                cur = int(open(count_path).read().strip() or "0") if os.path.exists(count_path) else 0
                open(count_path, "w").write(str(cur + 1))
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed"}})}})
            elif is_paste and tok == "t1":
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{
                    "effect":"refused",
                    "code":"stale_reference",
                    "request_accepted":False
                }},"element token stale")}})
            elif is_paste and args.get("delivery_mode") == "background":
                if os.path.exists({bump_on_bg_paste:?}):
                    os.remove({bump_on_bg_paste:?})
                    count_path = {app_writes:?}
                    cur = int(open(count_path).read().strip() or "0") if os.path.exists(count_path) else 0
                    open(count_path, "w").write(str(cur + 1))
                send({{"jsonrpc":"2.0","id":req_id,"result":err_result({{
                    "effect":"refused",
                    "code":"background_unavailable",
                    "request_accepted":False
                }},"window refuses background key")}})
            else:
                if is_paste:
                    log_event({{"clipboard_paste_received": args.get("delivery_mode")}})
                send({{"jsonrpc":"2.0","id":req_id,"result":ok_result({{"effect":"confirmed"}})}})
            handled = True
"#
    );
    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "clip-stale-fg-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    desk.full_access
        .store(true, std::sync::atomic::Ordering::SeqCst);
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let mut engine = CuaAppEngine::new(Some(launch), None, desk);
    engine.set_strict_input_guards(true);
    engine.pasteboard = Arc::new(FakeBoard {
        app_writes: app_writes.clone(),
        external: std::sync::atomic::AtomicI64::new(0),
        write_on_read: std::sync::atomic::AtomicI64::new(0),
        write_delta: std::sync::atomic::AtomicI64::new(1),
    });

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
    let obs = engine
        .call(clipboard_cell(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    let body_ref = obs.value["elements"][1]["elementRef"].clone();
    engine
        .call(
            clipboard_cell(),
            AppMethod::BringToFront,
            json!({"settle": false}),
        )
        .await
        .expect("bringToFront");
    engine
        .call(clipboard_cell(), AppMethod::PressKey, json!({"key": "cmd+c"}))
        .await
        .expect("copy establishes ownership");

    // Stale element recovers -> recovered background paste hits background_unavailable while clipboard
    // changes -> foreground escalation MUST fail closed with clipboard_paste_blocked.
    std::fs::write(&bump_on_bg_paste, "1").unwrap();
    assert_paste_blocked(
        engine
            .call(
                clipboard_cell(),
                AppMethod::PressKey,
                json!({"key": "cmd+v", "elementRef": body_ref}),
            )
            .await,
        "stale-recovered paste mutated during background_unavailable refusal",
    );
    assert_eq!(pastes_sent(&log), 0, "stale clipboard must never be pasted");
}
