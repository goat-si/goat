// app.menu with the helper's press in front of the driver's menu route: who runs the command, and what
// can still stop it. A fake helper answers; the fake driver logs every invoke_menu it gets.

#[cfg(unix)]
type Hook = Box<dyn Fn() + Send + Sync>;

#[cfg(unix)]
struct FakeHelper {
    answer: Result<Value, crate::cua::helper::ServiceCallError>,
    asked: std::sync::Mutex<Vec<Value>>,
    pressed: std::sync::atomic::AtomicUsize,
    /// Runs while the request still waits for the helper.
    waiting: Hook,
    /// When set, the request waits for the helper until this is notified.
    busy: Option<Arc<tokio::sync::Notify>>,
    /// Runs when the helper presses.
    pressing: Hook,
    /// When set, the helper answers only after this is notified.
    hold: Option<Arc<tokio::sync::Notify>>,
}

#[cfg(unix)]
#[async_trait]
impl closed_menu::ClosedMenuRpc for FakeHelper {
    fn helper(&self, _driver: &CuaDriver) -> Option<String> {
        Some("si.goat.test-helper".into())
    }

    async fn press(
        &self,
        _helper: &str,
        params: Value,
        may_send: &(dyn Fn() -> bool + Send + Sync),
    ) -> Result<Value, crate::cua::helper::ServiceCallError> {
        self.asked.lock().unwrap().push(params);
        (self.waiting)();
        if let Some(busy) = &self.busy {
            busy.notified().await;
        }
        if matches!(self.answer, Err(crate::cua::helper::ServiceCallError::NotSent(_))) {
            return self.answer.clone();
        }
        if !may_send() {
            return Err(crate::cua::helper::ServiceCallError::NotSent("withdrawn".into()));
        }
        self.pressed
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        (self.pressing)();
        if let Some(hold) = &self.hold {
            hold.notified().await;
        }
        self.answer.clone()
    }
}

#[cfg(unix)]
fn helper_says(status: &str, acted: bool, active: bool) -> FakeHelper {
    helper_answers(Ok(
        json!({"status": status, "acted": acted, "appActive": active}),
    ))
}

#[cfg(unix)]
fn helper_answers(answer: Result<Value, crate::cua::helper::ServiceCallError>) -> FakeHelper {
    FakeHelper {
        answer,
        asked: std::sync::Mutex::default(),
        pressed: std::sync::atomic::AtomicUsize::new(0),
        waiting: Box::new(|| {}),
        busy: None,
        pressing: Box::new(|| {}),
        hold: None,
    }
}

#[cfg(unix)]
async fn menu_rig(helper: FakeHelper) -> (ClipboardRig, Arc<FakeHelper>) {
    let mut rig = clipboard_rig().await;
    let helper = Arc::new(helper);
    rig.engine.closed_menu = helper.clone();
    (rig, helper)
}

#[cfg(unix)]
impl ClipboardRig {
    async fn menu(&self, path: &[&str]) -> Result<AppReply, AppError> {
        self.engine
            .call(clipboard_cell(), AppMethod::InvokeMenu, json!({"path": path}))
            .await
    }

    /// The menu calls the driver got.
    fn driver_menus(&self) -> Vec<Value> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .filter(|call| call["tool"] == "invoke_menu")
            .map(|call| call["args"]["path"].clone())
            .collect()
    }
}

#[cfg(unix)]
#[tokio::test]
async fn the_driver_runs_a_menu_command_only_when_the_helper_pressed_nothing() {
    use crate::cua::helper::ServiceCallError::{NoAnswer, NotSent, Refused};
    let refused = |code: &str| {
        Err(Refused {
            code: code.into(),
            message: String::new(),
        })
    };
    let ok = |status, acted, active| {
        Ok(json!({"status": status, "acted": acted, "appActive": active}))
    };
    for (answer, driver_calls, outcome) in [
        (ok("pressed", true, false), 0, "sent"),
        (ok("unverifiable", true, false), 0, "sent"),
        (Err(NoAnswer("timed out".into())), 0, "unknown_outcome"),
        (refused("internal"), 0, "unknown_outcome"),
        (ok("disabled", false, true), 0, "menu_item_disabled"),
        (ok("disabled", false, false), 1, "menu_item_disabled"),
        (ok("handoff", false, false), 1, "background_unavailable"),
        (refused("app_not_approved"), 1, "background_unavailable"),
        (Err(NotSent("busy".into())), 1, "background_unavailable"),
    ] {
        let what = format!("{answer:?}");
        let (rig, helper) = menu_rig(helper_answers(answer)).await;
        let reply = rig.menu(&["File", "Locked"]).await;
        assert_eq!(rig.driver_menus().len(), driver_calls, "{what}");
        assert_eq!(helper.asked.lock().unwrap().len(), 1, "{what}");
        match outcome {
            "sent" => {
                let reply = reply.expect(&what);
                assert_eq!(reply.value["category"], "unverifiable", "{what}");
                assert_eq!(reply.effect, Effect::Unknown, "{what}");
            }
            "unknown_outcome" => {
                let error = reply.expect_err(&what);
                assert_eq!((error.code(), error.effect()), ("unknown_outcome", Effect::Unknown), "{what}");
            }
            code => {
                let reply = reply.expect(&what);
                assert_eq!(reply.effect, Effect::NotSent, "{what}");
                assert_eq!(reply.value["refusal"]["refusalCode"], code, "{what}");
            }
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_disabled_menu_item_never_sends_the_agent_to_the_foreground() {
    let (rig, _) = menu_rig(helper_says("disabled", false, false)).await;
    let reply = rig.menu(&["File", "Locked"]).await.expect("refusal");
    let refusal = &reply.value["refusal"];
    assert_eq!(refusal["refusalCode"], "menu_item_disabled");
    assert_eq!(refusal["recoverable"], true);
    assert_eq!(refusal["nextCall"], "await app.observe()");
    let text = refusal.to_string();
    for route in ["bringToFront", "bring_to_front", "background_unavailable"] {
        assert!(!text.contains(route), "{route}: {text}");
    }
    // A command the driver could run after validating the menu stays a success.
    let reply = rig.menu(&["File", "Save"]).await.expect("driver ran it");
    assert_ne!(reply.effect, Effect::NotSent);
    assert!(reply.value.get("refusal").is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn the_helper_gets_the_window_the_app_and_a_plain_path() {
    let (rig, helper) = menu_rig(helper_says("handoff", false, false)).await;
    let spelled = " Cafe\u{301}\u{200B}";
    rig.menu(&["File", spelled]).await.expect("driver ran it");
    let asked = helper.asked.lock().unwrap()[0].clone();
    assert_eq!(asked["pid"], 42);
    assert_eq!(asked["windowId"], 7);
    assert_eq!(asked["apps"], json!(["com.apple.TextEdit"]));
    assert_eq!(asked["path"], json!(["File", "Caf\u{e9}"]));
    // The driver matches titles in its own way, so it gets the caller's words.
    assert_eq!(rig.driver_menus(), [json!(["File", spelled])]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_read_only_session_presses_nothing() {
    let (rig, helper) = menu_rig(helper_says("pressed", true, false)).await;
    // The flags count on the running driver; the engine's own reach the next one it starts.
    rig.engine
        .inner
        .lock()
        .await
        .driver
        .as_ref()
        .expect("running driver")
        .set_mcp_flags(crate::cua::driver::McpSessionFlags {
            read_only: true,
            ..Default::default()
        });
    let refused = match rig.menu(&["File", "Delete"]).await {
        Ok(reply) => reply.effect == Effect::NotSent,
        Err(error) => error.nothing_sent(),
    };
    assert!(refused);
    assert!(helper.asked.lock().unwrap().is_empty());
    assert!(rig.driver_menus().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn another_spelling_of_paste_is_still_a_paste() {
    let (rig, helper) = menu_rig(helper_says("pressed", true, false)).await;
    let decomposed = "\u{1107}\u{116e}\u{11c0}\u{110b}\u{1167}\u{1102}\u{1165}\u{11c2}\u{1100}\u{1175}";
    for title in [decomposed, "Paste\u{85}", "Paste\u{200B}", "\u{FEFF}paste "] {
        assert_paste_blocked(rig.menu(&["Edit", title]).await, title);
    }
    assert!(helper.asked.lock().unwrap().is_empty());
    assert!(rig.driver_menus().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_copy_the_helper_pressed_may_be_pasted_and_a_changed_clipboard_may_not() {
    use std::sync::atomic::Ordering;
    let mut rig = clipboard_rig().await;
    // The helper's Copy writes the clipboard once.
    let board = rig.board.clone();
    let mut copies = helper_says("pressed", true, false);
    copies.pressing = Box::new(move || {
        board.external.fetch_add(1, Ordering::SeqCst);
    });
    rig.engine.closed_menu = Arc::new(copies);
    rig.menu(&["Edit", "Copy"]).await.expect("copy");
    let pastes = Arc::new(helper_says("pressed", true, false));
    rig.engine.closed_menu = pastes.clone();
    rig.menu(&["Edit", "Paste"]).await.expect("own copy");
    assert_eq!(pastes.pressed.load(Ordering::SeqCst), 1);

    // The person copies while the request waits for the helper: neither route may paste that.
    for (answer, why) in [
        (Ok(json!({"status": "pressed", "acted": true})), "withdrawn before the press"),
        (
            Err(crate::cua::helper::ServiceCallError::NotSent("busy".into())),
            "the helper stayed busy",
        ),
    ] {
        let board = rig.board.clone();
        let mut late = helper_answers(answer);
        late.waiting = Box::new(move || {
            board.external.fetch_add(1, Ordering::SeqCst);
        });
        let late = Arc::new(late);
        // A fresh own copy first, so that only the outside write can be what stops the paste.
        let board = rig.board.clone();
        let mut copies = helper_says("pressed", true, false);
        copies.pressing = Box::new(move || {
            board.external.fetch_add(1, Ordering::SeqCst);
        });
        rig.engine.closed_menu = Arc::new(copies);
        rig.menu(&["Edit", "Copy"]).await.expect("copy");
        rig.engine.closed_menu = late.clone();
        assert_paste_blocked(rig.menu(&["Edit", "Paste"]).await, why);
        assert_eq!(late.pressed.load(Ordering::SeqCst), 0, "{why}");
    }
    assert!(rig.driver_menus().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_stop_during_the_press_is_reported_and_starts_no_second_route() {
    let hold = Arc::new(tokio::sync::Notify::new());
    let entered = Arc::new(tokio::sync::Notify::new());
    let mut helper = helper_says("pressed", true, false);
    helper.hold = Some(hold.clone());
    let signal = entered.clone();
    helper.pressing = Box::new(move || signal.notify_one());
    let (rig, _) = menu_rig(helper).await;
    let (reply, (), ()) = tokio::join!(
        rig.menu(&["File", "New"]),
        async {
            entered.notified().await;
            let _ = rig.engine.emergency_stop_all("user pressed Esc").await;
        },
        async {
            while !rig.engine.is_emergency_stopped() {
                tokio::task::yield_now().await;
            }
            hold.notify_one();
        }
    );
    let error = reply.expect_err("stopped");
    assert_eq!((error.code(), error.effect()), ("stopped_by_person", Effect::Unknown));
    assert!(rig.driver_menus().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn what_the_person_does_while_the_helper_is_busy_still_counts() {
    use std::sync::atomic::Ordering;
    for code in [
        "computer_use_emergency_stopped",
        "screen_paused",
        "computer_use_disabled",
    ] {
        let stops = code == "computer_use_emergency_stopped";
        let busy = Arc::new(tokio::sync::Notify::new());
        let entered = Arc::new(tokio::sync::Notify::new());
        let mut helper = helper_says("pressed", true, false);
        helper.busy = Some(busy.clone());
        let signal = entered.clone();
        helper.waiting = Box::new(move || signal.notify_one());
        let (rig, helper) = menu_rig(helper).await;
        let (reply, (), ()) = tokio::join!(
            rig.menu(&["File", "New"]),
            async {
                entered.notified().await;
                if stops {
                    let _ = rig.engine.emergency_stop_all("user pressed Esc").await;
                } else {
                    if code == "screen_paused" {
                        note_person(&rig.engine, super::super::input_log::InputKind::Pointer);
                    } else {
                        rig.engine.set_enabled(false);
                    }
                    busy.notify_one();
                }
            },
            async {
                if stops {
                    while !rig.engine.is_emergency_stopped() {
                        tokio::task::yield_now().await;
                    }
                    busy.notify_one();
                }
            }
        );
        let error = reply.expect_err(code);
        assert_eq!((error.code(), error.effect()), (code, Effect::NotSent));
        assert_eq!(helper.pressed.load(Ordering::SeqCst), 0, "{code}");
        assert!(rig.driver_menus().is_empty(), "{code}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_settle_follows_a_press_by_the_helper() {
    use std::sync::atomic::Ordering;
    let mut rig = SettleRig::start("noisy", true).await;
    let helper = Arc::new(helper_says("pressed", true, false));
    rig.engine.closed_menu = helper.clone();
    let args = json!({"path": ["File", "New"], "waitForSettle": true});
    let menu = rig.send(AppMethod::InvokeMenu, args).await.expect("menu");
    assert_eq!(menu.value["settle"]["reason"], "noisy_ceiling", "{:?}", menu.value);
    assert_eq!(helper.pressed.load(Ordering::SeqCst), 1);
    assert_eq!(rig.sent("wait_for_window_settle").len(), 1);
    assert!(rig.sent("invoke_menu").is_empty());
}
