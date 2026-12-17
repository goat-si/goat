use super::*;
use goat2_contracts::LiveViewInputText;
use std::sync::atomic::AtomicBool;

struct FakeProvider {
    target: Mutex<Result<AdmittedDesktopTarget, LiveViewControlError>>,
    sync_gate_err: Mutex<Option<LiveViewControlError>>,
    dispatched: Mutex<Vec<(&'static str, Value)>>,
    monitor_armed: AtomicU64,
    editable: AtomicBool,
    bump_on_arm: Option<Arc<LiveStateSignal>>,
}

impl FakeProvider {
    fn with_target(target: AdmittedDesktopTarget) -> Arc<Self> {
        Arc::new(Self {
            target: Mutex::new(Ok(target)),
            sync_gate_err: Mutex::new(None),
            dispatched: Mutex::new(Vec::new()),
            monitor_armed: AtomicU64::new(0),
            editable: AtomicBool::new(false),
            bump_on_arm: None,
        })
    }
}

#[async_trait]
impl DesktopLiveControlProvider for FakeProvider {
    async fn resolve_admitted_target(
        &self,
        _thread_id: &ThreadId,
    ) -> Result<AdmittedDesktopTarget, LiveViewControlError> {
        self.target.lock().unwrap().clone()
    }

    fn verify_sync_gates(
        &self,
        _thread_id: &ThreadId,
        _target: &AdmittedDesktopTarget,
    ) -> Result<(), LiveViewControlError> {
        if let Some(err) = self.sync_gate_err.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(())
    }

    async fn ensure_input_monitor_armed(&self) {
        self.monitor_armed.fetch_add(1, Ordering::Relaxed);
        if let Some(sig) = &self.bump_on_arm {
            sig.bump();
        }
    }

    async fn dispatch_live_input(
        &self,
        _thread_id: &ThreadId,
        _target: &AdmittedDesktopTarget,
        _conn_id: u64,
        tool: &'static str,
        args: Value,
    ) -> Result<(), LiveViewControlError> {
        self.dispatched.lock().unwrap().push((tool, args));
        Ok(())
    }

    async fn probe_editable(
        &self,
        _thread_id: &ThreadId,
        _target: &AdmittedDesktopTarget,
        _x: f64,
        _y: f64,
    ) -> bool {
        self.editable.load(Ordering::Relaxed)
    }
}

impl DesktopLiveControl {
    pub(in crate::cua) fn for_frame_test(
        signal: Arc<LiveStateSignal>,
        target: AdmittedDesktopTarget,
    ) -> Arc<Self> {
        Arc::new(Self::new(
            DesktopLiveControlState::new(signal),
            FakeProvider::with_target(target),
        ))
    }
}

fn sample_target() -> AdmittedDesktopTarget {
    AdmittedDesktopTarget {
        pid: 4242,
        window_id: 9001,
        app_key: "com.apple.textedit".into(),
        driver_app_id: "com.apple.TextEdit".into(),
        window_bounds: Some(Rect {
            x: 100.0,
            y: 80.0,
            w: 800.0,
            h: 600.0,
        }),
    }
}

#[test]
fn forbidden_desktop_keys_block_app_switchers_launchers_and_devtools() {
    // App switchers & Spotlight (Rule 2)
    assert!(is_forbidden_desktop_live_key("Tab", "Tab", Some(9), 4)); // Cmd+Tab
    assert!(is_forbidden_desktop_live_key(
        "`",
        "Backquote",
        Some(192),
        4
    )); // Cmd+`
    assert!(is_forbidden_desktop_live_key(" ", "Space", Some(32), 4)); // Cmd+Space
    assert!(is_forbidden_desktop_live_key(" ", "Space", Some(32), 2)); // Ctrl+Space
    assert!(is_forbidden_desktop_live_key("Tab", "Tab", Some(9), 1)); // Alt+Tab
    assert!(is_forbidden_desktop_live_key(
        "Delete",
        "Delete",
        Some(46),
        3
    )); // Ctrl+Alt+Del
    assert!(is_forbidden_desktop_live_key(
        "Escape",
        "Escape",
        Some(27),
        10
    )); // Ctrl+Shift+Esc
    assert!(is_forbidden_desktop_live_key("4", "Digit4", Some(52), 12)); // Cmd+Shift+4
    // Inherited browser/host guards (Cmd+Q/W/H/M, Alt+F4, F12)
    assert!(is_forbidden_desktop_live_key("q", "KeyQ", Some(81), 4));
    assert!(is_forbidden_desktop_live_key(
        "Unidentified",
        "KeyQ",
        Some(81),
        4
    ));
    assert!(is_forbidden_desktop_live_key("F12", "F12", Some(123), 0));
    // Ordinary editing keys allowed
    assert!(!is_forbidden_desktop_live_key(
        "Enter",
        "Enter",
        Some(13),
        0
    ));
    assert!(!is_forbidden_desktop_live_key("c", "KeyC", Some(67), 4)); // Cmd+C
    assert!(!is_forbidden_desktop_live_key("v", "KeyV", Some(86), 4)); // Cmd+V
}

/// A person's own keyboard and mouse end every remote viewer's lease but keep the hold the
/// person at this host took (explicit Take over, SOFT_PAUSE); Give back ends it.
#[tokio::test]
async fn local_input_keeps_the_local_hold_and_revokes_remote_viewers() {
    let state = DesktopLiveControlState::new(LiveStateSignal::new());
    let local = DesktopLiveControl::new(state.clone(), FakeProvider::with_target(sample_target()));
    let mut other_target = sample_target();
    other_target.pid = 5151;
    other_target.window_id = 77;
    other_target.app_key = "com.apple.notes".into();
    let remote = DesktopLiveControl::new(state.clone(), FakeProvider::with_target(other_target));
    let held = ThreadId::new("thr_local_hold");
    let viewed = ThreadId::new("thr_remote_view");
    let revoked = Arc::new(Mutex::new(Vec::<ThreadId>::new()));
    let sink = |r: Arc<Mutex<Vec<ThreadId>>>| -> ControlRevokedCallback {
        Arc::new(move |st: LiveViewControlState| r.lock().unwrap().push(st.thread_id))
    };
    local
        .take_control_local(
            1,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &held,
            sink(revoked.clone()),
        )
        .await
        .expect("local hold");
    remote
        .take_control(
            2,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &viewed,
            sink(revoked.clone()),
        )
        .await
        .expect("remote viewer");

    state.revoke_remote();
    assert_eq!(*revoked.lock().unwrap(), vec![viewed.clone()]);
    assert!(state.has_thread_lease(&held), "the person's own hold stays");
    assert!(!state.has_thread_lease(&viewed));
    assert!(state.is_thread_or_pid_controlled(&held, Some(4242)));

    state.revoke_remote();
    assert_eq!(revoked.lock().unwrap().len(), 1, "nothing more to revoke");
    local.release_control(1, &held).await.expect("give back");
    assert!(!state.has_thread_lease(&held));
}

#[tokio::test]
async fn take_input_drag_scroll_text_key_and_revocation_work_end_to_end() {
    let signal = LiveStateSignal::new();
    let state = DesktopLiveControlState::new(signal);
    let provider = FakeProvider::with_target(sample_target());
    let control = DesktopLiveControl::new(state.clone(), provider.clone());
    let tid = ThreadId::new("thr_cua_1");
    let alive = ControlAlive::from(Arc::new(AtomicBool::new(true)));
    let revoked_states = Arc::new(Mutex::new(Vec::<LiveViewControlState>::new()));
    let revoked_sink = revoked_states.clone();
    let on_revoked: ControlRevokedCallback = Arc::new(move |st| {
        revoked_sink.lock().unwrap().push(st);
    });

    let taken = control
        .take_control(10, alive.clone(), &tid, on_revoked)
        .await
        .expect("take_control");
    assert_eq!(taken.controller, LiveViewController::You);
    assert_eq!(taken.viewport_width, Some(800));
    assert_eq!(taken.viewport_height, Some(600));
    assert_eq!(provider.monitor_armed.load(Ordering::Relaxed), 1);
    assert!(state.is_thread_or_pid_controlled(&tid, Some(4242)));

    // Second viewer on same thread or same pid is refused `already_controlled`
    let other = control
        .take_control(
            11,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &ThreadId::new("thr_cua_2"),
            Arc::new(|_| {}),
        )
        .await
        .unwrap_err();
    assert_eq!(other.code, "already_controlled");

    // Click (down + up within drag threshold)
    control
        .send_input(
            10,
            &tid,
            LiveViewInputEvent::Mouse {
                action: LiveViewMouseAction::Down,
                x: 120,
                y: 240,
                button: LiveViewMouseButton::Left,
                buttons: 1,
                click_count: 1,
                modifiers: 0,
            },
        )
        .await
        .unwrap();
    control
        .send_input(
            10,
            &tid,
            LiveViewInputEvent::Mouse {
                action: LiveViewMouseAction::Up,
                x: 122,
                y: 241,
                button: LiveViewMouseButton::Left,
                buttons: 0,
                click_count: 1,
                modifiers: 0,
            },
        )
        .await
        .unwrap();

    // Drag (down + up >= 8 pts)
    control
        .send_input(
            10,
            &tid,
            LiveViewInputEvent::Mouse {
                action: LiveViewMouseAction::Down,
                x: 10,
                y: 20,
                button: LiveViewMouseButton::Left,
                buttons: 1,
                click_count: 1,
                modifiers: 0,
            },
        )
        .await
        .unwrap();
    control
        .send_input(
            10,
            &tid,
            LiveViewInputEvent::Mouse {
                action: LiveViewMouseAction::Up,
                x: 200,
                y: 300,
                button: LiveViewMouseButton::Left,
                buttons: 0,
                click_count: 1,
                modifiers: 0,
            },
        )
        .await
        .unwrap();

    // Scroll, Text, Key, and forbidden shortcut
    control
        .send_input(
            10,
            &tid,
            LiveViewInputEvent::Wheel {
                x: 50,
                y: 60,
                delta_x: 0,
                delta_y: 90,
                modifiers: 0,
            },
        )
        .await
        .unwrap();
    control
        .send_input(
            10,
            &tid,
            LiveViewInputEvent::Text {
                text: LiveViewInputText::new("hello").unwrap(),
            },
        )
        .await
        .unwrap();
    control
        .send_input(
            10,
            &tid,
            LiveViewInputEvent::Key {
                action: LiveViewKeyAction::Down,
                key: "Enter".into(),
                code: "Enter".into(),
                key_code: Some(13),
                text: None,
                modifiers: 0,
            },
        )
        .await
        .unwrap();
    let blocked = control
        .send_input(
            10,
            &tid,
            LiveViewInputEvent::Key {
                action: LiveViewKeyAction::Down,
                key: "Tab".into(),
                code: "Tab".into(),
                key_code: Some(9),
                text: None,
                modifiers: 4,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(blocked.code, "forbidden_shortcut");

    let dispatched = provider.dispatched.lock().unwrap();
    assert_eq!(dispatched.len(), 5);
    assert_eq!(dispatched[0].0, "click");
    assert_eq!(dispatched[0].1["target"]["window_id"], 9001);
    assert_eq!(dispatched[0].1["coordinate_space"], "window_points");
    assert_eq!(dispatched[1].0, "drag");
    assert_eq!(dispatched[2].0, "scroll");
    assert_eq!(dispatched[2].1["direction"], "down");
    assert_eq!(dispatched[2].1["by"], "line");
    assert_eq!(dispatched[3].0, "type_text");
    assert_eq!(dispatched[3].1["literal"], true);
    assert_eq!(dispatched[4].0, "press_key");
    assert_eq!(dispatched[4].1["key"], "return");
    drop(dispatched);

    // Local desktop human wins -> revoke_all drops lease and notifies controlling viewer
    state.revoke_all();
    assert!(!state.has_any_lease());
    let notices = revoked_states.lock().unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].controller, LiveViewController::None);
    assert_eq!(notices[0].surface, PreviewFrameSurface::Desktop);
}

#[tokio::test]
async fn admission_revocation_mid_control_revokes_lease_and_blocks_input() {
    let signal = LiveStateSignal::new();
    let state = DesktopLiveControlState::new(signal);
    let provider = FakeProvider::with_target(sample_target());
    let control = DesktopLiveControl::new(state.clone(), provider.clone());
    let tid = ThreadId::new("thr_cua_priv");
    let revoked = Arc::new(AtomicBool::new(false));
    let revoked_flag = revoked.clone();
    control
        .take_control(
            20,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &tid,
            Arc::new(move |_| {
                revoked_flag.store(true, Ordering::SeqCst);
            }),
        )
        .await
        .unwrap();

    // A provider refusal must still cancel the lease before dispatch.
    *provider.target.lock().unwrap() = Err(LiveViewControlError::new(
        "private",
        "Sensitive content is hidden in live view.",
    ));
    let err = control
        .send_input(
            20,
            &tid,
            LiveViewInputEvent::Text {
                text: LiveViewInputText::new("secret").unwrap(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "private");
    assert!(revoked.load(Ordering::SeqCst));
    assert!(!state.has_thread_lease(&tid));
    assert!(provider.dispatched.lock().unwrap().is_empty());
}

#[tokio::test]
async fn control_lease_does_not_follow_reused_window_ids_to_a_different_app() {
    let state = DesktopLiveControlState::new(LiveStateSignal::new());
    let provider = FakeProvider::with_target(sample_target());
    let control = DesktopLiveControl::new(state.clone(), provider.clone());
    let tid = ThreadId::new("thr_reused_window");
    control
        .take_control(
            20,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &tid,
            Arc::new(|_| {}),
        )
        .await
        .unwrap();
    *provider.target.lock().unwrap() = Ok(AdmittedDesktopTarget {
        app_key: "com.apple.notes".into(),
        driver_app_id: "com.apple.Notes".into(),
        ..sample_target()
    });
    let err = control
        .send_input(
            20,
            &tid,
            LiveViewInputEvent::Text {
                text: LiveViewInputText::new("test").unwrap(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_available");
    assert!(!state.has_thread_lease(&tid));
    assert!(provider.dispatched.lock().unwrap().is_empty());
}

#[test]
fn forbidden_key_filter_and_allowlist_block_driver_chords_padding_and_aliases() {
    // P0-2: embedded `+` combo bypasses with modifiers == 0
    for combo in [
        "cmd+tab",
        "command+q",
        "super+space",
        "meta+space",
        "cmd+shift+4",
        "cmd+grave",
        "alt+tab",
        "ctrl+alt+delete",
        "cmd+option+escape",
        "alt+f4",
    ] {
        assert!(
            is_forbidden_desktop_live_key(combo, "", None, 0),
            "expected embedded combo {combo:?} to be blocked"
        );
        assert_eq!(
            map_web_key_to_driver(combo),
            None,
            "expected allowlist to reject {combo:?}"
        );
    }
    // P0-2: whitespace padding bypasses
    assert!(is_forbidden_desktop_live_key(" q ", "", None, 4));
    assert!(is_forbidden_desktop_live_key(" tab ", "", None, 4));
    assert!(is_forbidden_desktop_live_key(" space ", "", None, 4));
    assert_eq!(map_web_key_to_driver(" q "), None);
    // P0-2: cua-driver keysym aliases
    assert!(is_forbidden_desktop_live_key("space", "", None, 4));
    assert!(is_forbidden_desktop_live_key("grave", "", None, 4));
    assert!(is_forbidden_desktop_live_key("asciitilde", "", None, 4));
    assert!(is_forbidden_desktop_live_key("del", "", None, 3));
    assert!(is_forbidden_desktop_live_key("bksp", "", None, 3));
    assert!(is_forbidden_desktop_live_key("forward_delete", "", None, 3));
    // Defense-in-depth OS shortcuts
    assert!(is_forbidden_desktop_live_key(
        "Escape",
        "Escape",
        Some(27),
        5
    )); // Cmd+Opt+Esc
    assert!(is_forbidden_desktop_live_key(
        "ArrowUp",
        "ArrowUp",
        Some(38),
        2
    )); // Ctrl+Up
    assert!(is_forbidden_desktop_live_key(
        "PrintScreen",
        "PrintScreen",
        Some(44),
        0
    ));
    assert!(is_forbidden_desktop_live_key("6", "Digit6", Some(54), 12)); // Cmd+Shift+6
    // P1-2: shifted screenshot symbols under Meta even with shift == false
    for sym in ["#", "$", "%", "^"] {
        assert!(
            is_forbidden_desktop_live_key(sym, "", None, 4),
            "expected shifted screenshot symbol {sym:?} under Meta to be blocked"
        );
    }
    assert!(is_forbidden_desktop_live_key("F11", "F11", Some(122), 0));
    // Case-insensitive bare modifiers rejected
    for bare in [
        "super", "win", "cmd", "command", "option", "ctrl", "Meta", "Shift",
    ] {
        assert_eq!(
            map_web_key_to_driver(bare),
            None,
            "expected bare modifier {bare:?} rejected"
        );
    }
    // Strict allowlist mappings (including P2-5 Delete -> forward_delete, + -> plus)
    assert_eq!(
        map_web_key_to_driver("Delete").as_deref(),
        Some("forward_delete")
    );
    assert_eq!(
        map_web_key_to_driver("Backspace").as_deref(),
        Some("backspace")
    );
    assert_eq!(map_web_key_to_driver("+").as_deref(), Some("plus"));
    assert_eq!(map_web_key_to_driver(" ").as_deref(), Some("space"));
    assert_eq!(map_web_key_to_driver("a").as_deref(), Some("a"));
    assert_eq!(map_web_key_to_driver("unknown_keysym"), None);
}

#[tokio::test]
async fn take_control_fails_closed_if_host_state_changes_mid_flight() {
    let signal = LiveStateSignal::new();
    let state = DesktopLiveControlState::new(signal.clone());
    let provider = Arc::new(FakeProvider {
        target: Mutex::new(Ok(sample_target())),
        sync_gate_err: Mutex::new(None),
        dispatched: Mutex::new(Vec::new()),
        monitor_armed: AtomicU64::new(0),
        editable: AtomicBool::new(false),
        bump_on_arm: Some(signal),
    });
    let control = DesktopLiveControl::new(state.clone(), provider);
    let tid = ThreadId::new("thr_cua_race");
    let err = control
        .take_control(
            30,
            ControlAlive::from(Arc::new(AtomicBool::new(true))),
            &tid,
            Arc::new(|_| {}),
        )
        .await
        .expect_err("mid-flight state signal bump must fail closed");
    assert_eq!(err.code, "not_available");
    assert!(!state.has_any_lease());
}
