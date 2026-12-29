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
impl FakeBoard {
    fn new(app_writes: std::path::PathBuf) -> Arc<Self> {
        Arc::new(Self {
            app_writes,
            external: std::sync::atomic::AtomicI64::new(0),
            write_on_read: std::sync::atomic::AtomicI64::new(0),
            write_delta: std::sync::atomic::AtomicI64::new(1),
        })
    }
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
    dead_once: std::path::PathBuf,
}

#[cfg(unix)]
async fn clipboard_rig_with(
    full_access: bool,
    extra_fn: impl FnOnce(&std::path::Path, &std::path::Path) -> String,
) -> (ClipboardRig, AppReply) {
    let dir = tempfile::Builder::new()
        .prefix("cua-clip-")
        .tempdir_in("/tmp")
        .unwrap();
    let log = dir.path().join("calls.jsonl");
    let app_writes = dir.path().join("app-clipboard-writes");
    let dead_once = dir.path().join("paste-session-dead-once");
    let extra = extra_fn(dir.path(), &app_writes);
    let launch = make_driver_launch(dir.path(), &log, &extra);
    let desk = if full_access {
        let d = desk_full_access();
        *d.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        d
    } else {
        desk_with(Some(AppAnswer::AlwaysAllow))
    };
    let mut engine = CuaAppEngine::new(Some(launch), None, desk);
    engine.set_strict_input_guards(true);
    let board = FakeBoard::new(app_writes);
    engine.pasteboard = board.clone();

    bind_textedit(&engine, &log).await;
    let obs = engine
        .call(clipboard_cell(), AppMethod::GetWindowState, json!({}))
        .await
        .expect("observe");
    (
        ClipboardRig {
            _dir: dir,
            engine,
            board,
            log,
            dead_once,
        },
        obs,
    )
}

#[cfg(unix)]
async fn clipboard_rig() -> ClipboardRig {
    clipboard_rig_with(false, |dir, app_writes| {
        let dead_once = dir.join("paste-session-dead-once");
        format!(
            r#"
        if name == "get_window_state":
            reply_win(req_id, snap="snap-clip", md='- [0] AXWindow "Doc"\n  - [1] AXTextArea "Body"',
                elems=[{{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":400,"h":300}}}},
                       {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Body","frame":{{"x":10,"y":10,"w":300,"h":200}}}}]); handled = True
        elif name in ("press_key", "hotkey", "invoke_menu"):
            text = json.dumps(args).lower(); path = args.get("path") or []; last = str(path[-1]).lower() if path else ""
            if last == "copy" or last.startswith("copy ") or (name != "invoke_menu" and ('"c"' in text or '+c"' in text)):
                cp = {app_writes:?}
                cur = int(open(cp).read().strip() or "0") if os.path.exists(cp) else 0
                open(cp, "w").write(str(cur + 1))
            is_paste = last == "paste" or (name != "invoke_menu" and ('"v"' in text or '+v"' in text))
            if name == "invoke_menu" and last == "locked":
                reply_err(req_id, {{"effect":"refused","status":"refused","code":"background_unavailable","dispatch":"validation_posted","dispatched":False,"keys_sent":True,"next_call":{{"tool":"get_window_state","arguments":{{"pid":42,"window_id":7}}}},"refusal":{{"code":"background_unavailable","message":"call bring_to_front"}}}}, "call bring_to_front")
            elif is_paste and os.path.exists({dead_once:?}):
                os.remove({dead_once:?})
                reply_err(req_id, {{"effect":"refused","refusal":{{"code":"session_ended"}}}}, "session ended")
            else:
                if is_paste: log_event({{"clipboard_paste_received": name}})
                reply_ok(req_id, {{"effect":"confirmed"}})
            handled = True
"#
        )
    })
    .await
    .0
}

#[cfg(unix)]
fn clipboard_cell() -> AppCallCtx {
    startup_ctx_from(bound_ctx())
}

#[cfg(unix)]
fn assert_paste_blocked(result: Result<AppReply, AppError>, why: &str) {
    let err = result.expect_err(why);
    assert_eq!(
        (err.code(), err.detail().map(|d| d.as_str())),
        ("permission_denied", Some("clipboard_paste_blocked")),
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

    // 1. Nothing copied -> blocked.
    assert_paste_blocked(
        engine
            .call(cell(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "paste without copy",
    );
    assert_paste_blocked(
        engine
            .call(
                cell(),
                AppMethod::InvokeMenu,
                json!({"path": ["Edit", "Paste"]}),
            )
            .await,
        "menu paste",
    );
    assert_eq!(pastes_sent(&log), 0);

    // 2. No-op cut owns nothing.
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+x"))
        .await
        .expect("cut");
    assert_paste_blocked(
        engine
            .call(cell(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "paste after no-op cut",
    );
    assert_eq!(pastes_sent(&log), 0);

    // 3. Cell's own copy admits chord and menu paste.
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+c"))
        .await
        .expect("copy");
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+v"))
        .await
        .expect("paste");
    engine
        .call(
            cell(),
            AppMethod::InvokeMenu,
            json!({"path": ["Edit", "Paste"]}),
        )
        .await
        .expect("menu paste");
    assert_eq!(pastes_sent(&log), 2);

    // 4. Another cell cannot paste; 5. Outside write revokes ownership.
    let mut other = cell();
    other.cell_id = format!("{}-other", other.cell_id);
    assert_paste_blocked(
        engine
            .call(other.clone(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "other cell",
    );
    board.external.fetch_add(1, Ordering::SeqCst);
    assert_paste_blocked(
        engine
            .call(cell(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "outside write",
    );
    assert_eq!(pastes_sent(&log), 2);

    // 6. Outside write between admission and dispatch refuses NotSent.
    engine
        .call(
            cell(),
            AppMethod::InvokeMenu,
            json!({"path": ["Edit", "Copy"]}),
        )
        .await
        .expect("menu copy");
    board.write_on_read.store(2, Ordering::SeqCst);
    assert_paste_blocked(
        engine
            .call(cell(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "write between admit & dispatch",
    );
    assert_eq!(
        (
            board.write_on_read.load(Ordering::SeqCst),
            pastes_sent(&log)
        ),
        (0, 2)
    );

    // 7a. +2 copy follows platform MAX_COPY_CHANGE_DELTA; 7b. +5 copy always owns nothing.
    board.write_delta.store(1, Ordering::SeqCst);
    board.write_on_read.store(3, Ordering::SeqCst);
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+c"))
        .await
        .expect("multi-rep copy");
    let multi = usize::from(crate::cua::desktop::clipboard_owner::MAX_COPY_CHANGE_DELTA >= 2);
    if multi == 1 {
        engine
            .call(cell(), AppMethod::PressKey, press("cmd+v"))
            .await
            .expect("+2 copy paste");
    } else {
        assert_paste_blocked(
            engine
                .call(cell(), AppMethod::PressKey, press("cmd+v"))
                .await,
            "macOS +2 copy",
        );
    }
    assert_eq!(pastes_sent(&log), 2 + multi);

    board.write_delta.store(4, Ordering::SeqCst);
    board.write_on_read.store(3, Ordering::SeqCst);
    engine
        .call(cell(), AppMethod::PressKey, press("cmd+c"))
        .await
        .expect("copy +5");
    board.write_delta.store(1, Ordering::SeqCst);
    assert_paste_blocked(
        engine
            .call(cell(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "+5 copy",
    );
    assert_eq!(pastes_sent(&log), 2 + multi);

    // 8. Fresh copy in other cell transfers ownership.
    engine
        .call(other.clone(), AppMethod::PressKey, press("cmd+c"))
        .await
        .expect("other copy");
    engine
        .call(other, AppMethod::PressKey, press("cmd+v"))
        .await
        .expect("other paste");
    assert_paste_blocked(
        engine
            .call(cell(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "first cell after other",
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

    assert!(
        !engine
            .cell_owns_clipboard(&cell.thread, &cell.cell_id)
            .await
    );
    assert_paste_blocked(
        engine
            .call(cell.clone(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "before tab copy",
    );

    let before = engine
        .begin_cell_clipboard_copy(&cell.thread, &cell.cell_id)
        .await;
    board.external.fetch_add(1, Ordering::SeqCst);
    engine
        .finish_cell_clipboard_copy(&cell.thread, &cell.cell_id, before, true)
        .await;

    assert!(
        engine
            .cell_owns_clipboard(&cell.thread, &cell.cell_id)
            .await
    );
    assert!(!engine.cell_owns_clipboard(&cell.thread, "other-cell").await);
    engine
        .call(cell.clone(), AppMethod::PressKey, press("cmd+v"))
        .await
        .expect("app paste after tab copy");
    assert_eq!(pastes_sent(&log), 1);

    board.external.fetch_add(1, Ordering::SeqCst);
    assert!(
        !engine
            .cell_owns_clipboard(&cell.thread, &cell.cell_id)
            .await
    );
    assert_paste_blocked(
        engine
            .call(cell.clone(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "after external write",
    );
    assert_eq!(pastes_sent(&log), 1);

    let before = engine
        .begin_cell_clipboard_copy(&cell.thread, &cell.cell_id)
        .await;
    board.external.fetch_add(2, Ordering::SeqCst);
    engine
        .finish_cell_clipboard_copy(&cell.thread, &cell.cell_id, before, true)
        .await;
    assert_eq!(
        engine
            .cell_owns_clipboard(&cell.thread, &cell.cell_id)
            .await,
        crate::cua::desktop::clipboard_owner::MAX_COPY_CHANGE_DELTA >= 2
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

    std::fs::write(&rig.dead_once, "1").unwrap();
    rig.engine
        .call(clipboard_cell(), AppMethod::PressKey, press("cmd+v"))
        .await
        .expect("retried paste");
    assert!(!rig.dead_once.exists() && pastes_sent(&rig.log) == 1);

    std::fs::write(&rig.dead_once, "1").unwrap();
    rig.board.write_on_read.store(3, Ordering::SeqCst);
    assert_paste_blocked(
        rig.engine
            .call(clipboard_cell(), AppMethod::PressKey, press("cmd+v"))
            .await,
        "outside write during revive",
    );
    assert!(
        !rig.dead_once.exists()
            && rig.board.write_on_read.load(Ordering::SeqCst) == 0
            && pastes_sent(&rig.log) == 1
    );
}

#[cfg(unix)]
#[tokio::test]
async fn finder_item_copy_from_the_menu_owns_the_clipboard_for_move_here() {
    let ClipboardRig {
        _dir, engine, log, ..
    } = clipboard_rig().await;
    assert_paste_blocked(
        engine
            .call(
                clipboard_cell(),
                AppMethod::PressKey,
                json!({"key": "alt+cmd+v"}),
            )
            .await,
        "move here without copy",
    );
    engine
        .call(
            clipboard_cell(),
            AppMethod::InvokeMenu,
            json!({"path": ["Edit", "Copy 3 Items"]}),
        )
        .await
        .expect("finder copy");
    engine
        .call(
            clipboard_cell(),
            AppMethod::PressKey,
            json!({"key": "alt+cmd+v"}),
        )
        .await
        .expect("move here");
    assert_eq!(pastes_sent(&log), 1);
    engine
        .call(
            clipboard_cell(),
            AppMethod::InvokeMenu,
            json!({"path": ["Edit", "Copy \u{201c}report.txt\u{201d}"]}),
        )
        .await
        .expect("single item copy");
    engine
        .call(
            clipboard_cell(),
            AppMethod::PressKey,
            json!({"key": "cmd+v"}),
        )
        .await
        .expect("paste");
    assert_eq!(pastes_sent(&log), 2);
}

#[cfg(unix)]
#[tokio::test]
async fn foreground_escalation_revalidates_paste_and_refreshes_copy_baseline() {
    let (rig, _) = clipboard_rig_with(true, |dir, app_writes| {
        let bump = dir.join("bump-on-bg-paste");
        format!(
            r#"
        def bump_writes():
            cp = {app_writes:?}; cur = int(open(cp).read().strip() or "0") if os.path.exists(cp) else 0
            open(cp, "w").write(str(cur + 1))
        if name == "get_window_state":
            reply_win(req_id, snap="snap-clip-fg", md='- [0] AXWindow "Doc"\n  - [1] AXTextArea "Body"',
                elems=[{{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":400,"h":300}}}},
                       {{"element_index":1,"element_token":"t1","parent_index":0,"role":"AXTextArea","label":"Body","frame":{{"x":10,"y":10,"w":300,"h":200}}}}]); handled = True
        elif name == "bring_to_front":
            reply_ok(req_id, {{"effect":"confirmed","activated":True}}); handled = True
        elif name == "press_key":
            ks = str(args.get("key") or "").lower(); is_c, is_v = ks.endswith("+c"), ks.endswith("+v")
            if args.get("delivery_mode") == "background":
                if is_v and os.path.exists({bump:?}): os.remove({bump:?}); bump_writes()
                reply_err(req_id, {{"effect":"refused","code":"background_unavailable","request_accepted":False}}, "bg refused")
            else:
                if is_c: bump_writes()
                if is_v: log_event({{"clipboard_paste_received": args.get("delivery_mode")}})
                reply_ok(req_id, {{"effect":"confirmed","delivery_mode":args.get("delivery_mode")}})
            handled = True
"#
        )
    }).await;
    rig.engine
        .call(
            clipboard_cell(),
            AppMethod::BringToFront,
            json!({"settle": false}),
        )
        .await
        .expect("bringToFront");

    rig.engine
        .call(
            clipboard_cell(),
            AppMethod::PressKey,
            json!({"key": "cmd+c"}),
        )
        .await
        .expect("escalated copy");
    std::fs::write(rig._dir.path().join("bump-on-bg-paste"), "1").unwrap();
    assert_paste_blocked(
        rig.engine
            .call(
                clipboard_cell(),
                AppMethod::PressKey,
                json!({"key": "cmd+v"}),
            )
            .await,
        "mutated during bg refusal",
    );
    assert_eq!(pastes_sent(&rig.log), 0);

    rig.engine
        .call(
            clipboard_cell(),
            AppMethod::PressKey,
            json!({"key": "cmd+c"}),
        )
        .await
        .expect("re-copy");
    rig.engine
        .call(
            clipboard_cell(),
            AppMethod::PressKey,
            json!({"key": "cmd+v"}),
        )
        .await
        .expect("escalated paste");
    assert_eq!(pastes_sent(&rig.log), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn stale_recovery_then_foreground_escalation_revalidates_paste() {
    let (rig, obs) = clipboard_rig_with(true, |dir, app_writes| {
        let obs_counter = dir.join("obs-count");
        let bump = dir.join("bump-on-bg-paste");
        format!(
            r#"
        def bump_writes():
            cp = {app_writes:?}; cur = int(open(cp).read().strip() or "0") if os.path.exists(cp) else 0
            open(cp, "w").write(str(cur + 1))
        if name == "get_window_state":
            cp = {obs_counter:?}; n = (int(open(cp).read().strip() or "0") if os.path.exists(cp) else 0) + 1
            open(cp, "w").write(str(n))
            reply_win(req_id, snap=f"snap-stale-{{n}}", md='- [0] AXWindow "Doc"\n  - [1] AXTextArea "Body"',
                elems=[{{"element_index":0,"element_token":"t0","role":"AXWindow","label":"Doc","frame":{{"x":0,"y":0,"w":400,"h":300}}}},
                       {{"element_index":1,"element_token":"t1" if n == 1 else "t1-fresh","parent_index":0,"role":"AXTextArea","label":"Body","frame":{{"x":10,"y":10,"w":300,"h":200}}}}]); handled = True
        elif name == "bring_to_front":
            reply_ok(req_id, {{"effect":"confirmed","activated":True}}); handled = True
        elif name == "press_key":
            ks = str(args.get("key") or "").lower(); is_c, is_v = ks.endswith("+c"), ks.endswith("+v")
            if is_c:
                bump_writes(); reply_ok(req_id, {{"effect":"confirmed"}})
            elif is_v and args.get("element_token") == "t1":
                reply_err(req_id, {{"effect":"refused","code":"stale_reference","request_accepted":False}}, "stale")
            elif is_v and args.get("delivery_mode") == "background":
                if os.path.exists({bump:?}): os.remove({bump:?}); bump_writes()
                reply_err(req_id, {{"effect":"refused","code":"background_unavailable","request_accepted":False}}, "bg refused")
            else:
                if is_v: log_event({{"clipboard_paste_received": args.get("delivery_mode")}})
                reply_ok(req_id, {{"effect":"confirmed"}})
            handled = True
"#
        )
    }).await;
    let body_ref = obs.value["elements"][1]["elementRef"].clone();
    rig.engine
        .call(
            clipboard_cell(),
            AppMethod::BringToFront,
            json!({"settle": false}),
        )
        .await
        .expect("bringToFront");
    rig.engine
        .call(
            clipboard_cell(),
            AppMethod::PressKey,
            json!({"key": "cmd+c"}),
        )
        .await
        .expect("copy");
    std::fs::write(rig._dir.path().join("bump-on-bg-paste"), "1").unwrap();
    assert_paste_blocked(
        rig.engine
            .call(
                clipboard_cell(),
                AppMethod::PressKey,
                json!({"key": "cmd+v", "elementRef": body_ref}),
            )
            .await,
        "stale-recovered paste mutated during bg refusal",
    );
    assert_eq!(pastes_sent(&rig.log), 0);
}
