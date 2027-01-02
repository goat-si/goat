//! Permanent FSM & security tests (Whitelist #1, #4, #5) for turn-less co-browsing.

use super::*;
use goat2_contracts::{
    LiveViewInputEvent, LiveViewKeyAction, LiveViewMouseAction, LiveViewMouseButton, ThreadId,
};
use serde_json::json;

#[test]
fn implicit_takeover_and_hover_or_modifier_non_interference() {
    let mut fsm = TabCobrowsingState::default();
    assert!(!fsm.snapshot().in_use);
    assert_eq!(fsm.snapshot().turn, 0);

    // Mouse hover (pointermove without buttons) and bare modifiers MUST NEVER take control.
    for ev in [
        HumanInputEvent::Hover,
        HumanInputEvent::PointerMove { buttons: 0 },
        HumanInputEvent::ModifierKeyDown,
        HumanInputEvent::KeyDown {
            key: "Shift".into(),
            modifiers: 8,
        },
        HumanInputEvent::KeyDown {
            key: "Control".into(),
            modifiers: 2,
        },
        HumanInputEvent::KeyDown {
            key: "Meta".into(),
            modifiers: 4,
        },
        HumanInputEvent::KeyDown {
            key: "Alt".into(),
            modifiers: 1,
        },
        HumanInputEvent::PointerUp { buttons: 0 },
    ] {
        let out = fsm.on_human_input(1_000, ev);
        assert!(out.ignored);
        assert!(!out.in_use);
        assert_eq!(out.turn, 0);
        assert_eq!(out.deeds, 0);
    }

    // Wire LiveViewInputEvent::Mouse Move with buttons=0 classifies as Hover.
    let wire_hover = LiveViewInputEvent::Mouse {
        action: LiveViewMouseAction::Move,
        x: 100,
        y: 200,
        button: LiveViewMouseButton::None,
        buttons: 0,
        click_count: 0,
        modifiers: 0,
    };
    assert_eq!(
        classify_live_view_input(&wire_hover),
        HumanInputEvent::Hover
    );

    // First qualifying human click immediately marks inUse = true and increments turn += 1.
    let out = fsm.on_human_input(2_000, HumanInputEvent::Click);
    assert!(!out.ignored);
    assert!(out.took_control);
    assert!(out.in_use);
    assert_eq!(out.turn, 1);
    assert_eq!(out.deeds, 1);
    assert_eq!(out.decay_until_ms, Some(2_000 + DECAY_ACTION_MS));

    // Hover while inUse MUST NOT extend the decay deadline.
    let hover_during = fsm.on_human_input(11_500, HumanInputEvent::PointerMove { buttons: 0 });
    assert!(hover_during.ignored);
    assert_eq!(hover_during.decay_until_ms, Some(2_000 + DECAY_ACTION_MS));
    assert!(fsm.tick(12_000));
    assert!(!fsm.snapshot().in_use);
}

#[test]
fn action_typed_decay_timers_10s_20s_3s_60s_and_open_dialog_never_auto_returns() {
    // 10s click/action decay
    let mut fsm = TabCobrowsingState::default();
    fsm.on_human_input(0, HumanInputEvent::Click);
    assert!(!fsm.tick(9_999));
    assert!(fsm.snapshot().in_use);
    assert!(fsm.tick(10_000));
    assert!(!fsm.snapshot().in_use);

    // 10s browser navigation decay
    fsm.on_human_input(20_000, HumanInputEvent::Navigation);
    assert!(!fsm.tick(29_999));
    assert!(fsm.tick(30_000));

    // 20s typing / IME composition decay
    fsm.on_human_input(
        40_000,
        HumanInputEvent::KeyDown {
            key: "a".into(),
            modifiers: 0,
        },
    );
    assert!(!fsm.tick(59_999));
    assert!(fsm.tick(60_000));
    fsm.on_human_input(70_000, HumanInputEvent::TextOrComposition);
    assert!(!fsm.tick(89_999));
    assert!(fsm.tick(90_000));

    // 3s scroll-only decay (NO deeds bump, DOES bump scroll_gen)
    let deeds_before = fsm.snapshot().deeds;
    let scroll_before = fsm.snapshot().scroll_gen;
    fsm.on_human_input(100_000, HumanInputEvent::Wheel);
    assert_eq!(fsm.snapshot().deeds, deeds_before);
    assert_eq!(fsm.snapshot().scroll_gen, scroll_before + 1);
    assert!(!fsm.tick(102_999));
    assert!(fsm.tick(103_000));

    // 3s copy decay (NO deeds bump, NO scroll bump)
    let scroll_before_copy = fsm.snapshot().scroll_gen;
    fsm.on_human_input(
        110_000,
        HumanInputEvent::KeyDown {
            key: "c".into(),
            modifiers: 4, // Cmd+C
        },
    );
    assert_eq!(fsm.snapshot().deeds, deeds_before);
    assert_eq!(fsm.snapshot().scroll_gen, scroll_before_copy);
    assert!(!fsm.tick(112_999));
    assert!(fsm.tick(113_000));

    // 60s held mouse button decay; drops to 10s action decay on PointerUp
    fsm.on_human_input(120_000, HumanInputEvent::PointerDown { buttons: 1 });
    assert_eq!(fsm.snapshot().decay_until_ms, Some(120_000 + DECAY_HOLD_MS));
    assert!(!fsm.tick(179_999));
    assert!(fsm.snapshot().in_use);
    fsm.on_human_input(125_000, HumanInputEvent::PointerUp { buttons: 0 });
    assert_eq!(
        fsm.snapshot().decay_until_ms,
        Some(125_000 + DECAY_ACTION_MS)
    );
    assert!(!fsm.tick(134_999));
    assert!(fsm.tick(135_000));

    // Open JS dialog / file picker during user's turn: 60s hold and NEVER auto-returns while open!
    fsm.on_human_input(200_000, HumanInputEvent::UserDialogOpened);
    assert!(fsm.snapshot().in_use);
    assert!(!fsm.tick(260_000));
    assert!(!fsm.tick(600_000));
    assert!(!fsm.tick(3_600_000));
    assert!(fsm.snapshot().in_use);
    fsm.on_human_input(3_600_000, HumanInputEvent::UserDialogClosed);
    assert!(!fsm.tick(3_609_999));
    assert!(fsm.tick(3_610_000));
    assert!(!fsm.snapshot().in_use);

    fsm.on_human_input(4_000_000, HumanInputEvent::UserFilePickerOpened);
    assert!(!fsm.tick(5_000_000));
    assert!(fsm.snapshot().in_use);
    fsm.on_human_input(5_000_000, HumanInputEvent::UserFilePickerClosed);
    assert!(fsm.tick(5_010_000));
    assert!(!fsm.snapshot().in_use);
}

#[test]
fn one_time_browser_page_used_and_scroll_only_coord_invalidation() {
    let mut fsm = TabCobrowsingState::default();
    fsm.mark_observed(0);

    // 1. Scroll-only episode: does NOT trigger browser_page_used, invalidates raw (x, y) coords,
    //    preserves DOM ref clicks!
    fsm.on_human_input(1_000, HumanInputEvent::Wheel);
    assert!(fsm.tick(4_000));
    assert_eq!(
        fsm.check_agent_call(4_000, AgentCallClass::Mutating, false),
        AgentGateDecision::Allow,
        "DOM ref action must stay allowed after scroll-only"
    );
    assert_eq!(
        fsm.check_agent_call(4_000, AgentCallClass::Mutating, true),
        AgentGateDecision::StaleCoordinates,
        "raw (x, y) click must be invalidated after scroll-only"
    );
    assert!(fsm.mark_screenshot_observed(4_100));
    assert_eq!(
        fsm.check_agent_call(4_100, AgentCallClass::Mutating, true),
        AgentGateDecision::Allow,
        "fresh screenshot restores raw coordinate validity"
    );

    // 2. Human mutates page (deeds > known): first non-read action fails ONCE with PageUsed,
    //    while read calls remain allowed.
    fsm.on_human_input(5_000, HumanInputEvent::Click);
    assert!(fsm.tick(15_000));
    assert_eq!(
        fsm.check_agent_call(15_000, AgentCallClass::ReadWait, false),
        AgentGateDecision::Allow
    );
    assert_eq!(
        fsm.check_agent_call(15_000, AgentCallClass::Mutating, false),
        AgentGateDecision::PageUsed
    );
    assert_eq!(
        fsm.check_agent_call(15_000, AgentCallClass::Mutating, false),
        AgentGateDecision::Allow,
        "browser_page_used fires once per human mutation episode"
    );

    // 3. Fresh observe() clears deeds > known proactively before any mutation.
    fsm.on_human_input(20_000, HumanInputEvent::TextOrComposition);
    assert!(fsm.tick(40_000));
    assert!(fsm.mark_observed(40_100));
    assert_eq!(
        fsm.check_agent_call(40_100, AgentCallClass::Mutating, true),
        AgentGateDecision::Allow
    );
}

#[test]
fn signin_and_2fa_auto_return_localized_and_never_on_checkout_or_payment() {
    // Spacebar is NOT a modifier key and must take control.
    assert!(!is_modifier_only_key(" "));
    let mut space_fsm = TabCobrowsingState::default();
    let space_out = space_fsm.on_human_input(
        100,
        HumanInputEvent::KeyDown {
            key: " ".into(),
            modifiers: 0,
        },
    );
    assert!(!space_out.ignored && space_out.took_control);

    let mut fsm = TabCobrowsingState::default();
    fsm.on_human_input(
        0,
        HumanInputEvent::ExplicitTakeover {
            signin_handover: true,
            checkout_locked: false,
        },
    );
    let clean_page = json!({
        "url": "https://app.example.com/dashboard",
        "title": "Dashboard",
        "elements": [{ "tag": "button", "role": "button", "name": "New project" }]
    });

    // Before a password/OTP field has been seen (e.g. email-first or push-approval step), NEVER
    // auto-return even after user clicks Next and 10s pass.
    assert_eq!(
        fsm.poll_signin_return(5_000, Some("https://app.example.com/signin"), &clean_page),
        LoginPollOutcome::WaitingForSigninFields
    );
    fsm.on_human_input(6_000, HumanInputEvent::Click);
    assert_eq!(
        fsm.poll_signin_return(10_000, Some("https://app.example.com/signin"), &clean_page),
        LoginPollOutcome::WaitingForSigninFields
    );
    assert!(fsm.snapshot().in_use);

    // User types into password / OTP fields (EN, KO, JA, ZH).
    fsm.on_human_input(11_000, HumanInputEvent::TextOrComposition);
    let localized_otp_pages = [
        json!({ "elements": [{ "tag": "input", "type": "password", "name": "pw" }] }),
        json!({ "elements": [{ "tag": "input", "type": "text", "autocomplete": "one-time-code" }] }),
        json!({ "elements": [{ "tag": "input", "role": "textbox", "placeholder": "Enter verification code" }] }),
        json!({ "elements": [{ "tag": "input", "role": "textbox", "placeholder": "인증번호 6자리 입력" }] }),
        json!({ "elements": [{ "tag": "input", "role": "textbox", "ariaLabel": "認証コードを入力" }] }),
        json!({ "elements": [{ "tag": "input", "role": "textbox", "placeholder": "请输入短信验证码" }] }),
        json!({ "elements": [{ "tag": "input", "role": "textbox", "label": "請輸入驗證碼" }] }),
    ];
    for page in &localized_otp_pages {
        assert!(
            has_signin_or_otp_fields(page),
            "expected OTP/password match: {page}"
        );
        assert_eq!(
            fsm.poll_signin_return(12_000, Some("https://app.example.com/login"), page),
            LoginPollOutcome::FieldsStillPresent
        );
    }

    // Checkout / payment / order-review pages MUST NEVER auto-return (even after user action and
    // zero password/OTP fields for 60s+).
    let checkout_cases = [
        (
            "https://checkout.stripe.com/c/pay/cs_test_123",
            clean_page.clone(),
        ),
        ("https://shop.example.com/checkout", clean_page.clone()),
        ("https://shop.example.com/order-review", clean_page.clone()),
        (
            "https://shop.example.com/step/final",
            json!({
                "title": "Review your order",
                "elements": [{ "tag": "button", "role": "button", "name": "Place your order" }]
            }),
        ),
        (
            "https://shop.example.com/step/pay",
            json!({
                "title": "주문 확인",
                "elements": [{ "tag": "button", "role": "button", "name": "결제하기" }]
            }),
        ),
        (
            "https://shop.example.com/step/jp",
            json!({
                "title": "ご注文内容の確認",
                "elements": [{ "tag": "button", "role": "button", "name": "注文を確定" }]
            }),
        ),
        (
            "https://shop.example.com/step/zh",
            json!({
                "title": "确认订单",
                "elements": [{ "tag": "input", "autocomplete": "cc-number" }]
            }),
        ),
        (
            "https://shop.example.com/step/amount",
            json!({
                "title": "Payment",
                "elements": [{ "tag": "button", "role": "button", "name": "Pay $49.99" }]
            }),
        ),
    ];
    for (url, page) in &checkout_cases {
        assert!(
            is_checkout_or_payment_page(Some(url), page),
            "must block checkout: {url}"
        );
        assert_eq!(
            fsm.poll_signin_return(20_000, Some(url), page),
            LoginPollOutcome::BlockedCheckout
        );
        assert_eq!(
            fsm.poll_signin_return(90_000, Some(url), page),
            LoginPollOutcome::BlockedCheckout
        );
        assert!(fsm.snapshot().in_use);
    }

    // Once user lands on normal post-login page with no sign-in/2FA fields, waits full 3s then auto-returns.
    assert_eq!(
        fsm.poll_signin_return(
            100_000,
            Some("https://app.example.com/dashboard"),
            &clean_page
        ),
        LoginPollOutcome::ClearingCountdown {
            remaining_ms: LOGIN_CLEAR_AUTO_RETURN_MS
        }
    );
    assert_eq!(
        fsm.poll_signin_return(
            102_999,
            Some("https://app.example.com/dashboard"),
            &clean_page
        ),
        LoginPollOutcome::ClearingCountdown { remaining_ms: 1 }
    );
    assert!(fsm.snapshot().in_use);
    assert_eq!(
        fsm.poll_signin_return(
            103_000,
            Some("https://app.example.com/dashboard"),
            &clean_page
        ),
        LoginPollOutcome::AutoReturned
    );
    assert!(!fsm.snapshot().in_use);

    // Explicit payment handoff lock NEVER auto-returns even on a plain URL.
    let mut payment_fsm = TabCobrowsingState::default();
    payment_fsm.on_human_input(
        0,
        HumanInputEvent::ExplicitTakeover {
            signin_handover: false,
            checkout_locked: true,
        },
    );
    payment_fsm.on_human_input(1_000, HumanInputEvent::Click);
    assert!(!payment_fsm.tick(1_000_000));
    assert!(payment_fsm.snapshot().in_use);
    // Viewer disconnect / non-locked yield MUST preserve checkout lock.
    assert!(!payment_fsm.yield_if_not_locked());
    assert!(payment_fsm.snapshot().in_use && payment_fsm.snapshot().checkout_locked);
    // Dismissed/cancelled handoff unlocks checkout lock and arms normal 10s decay.
    let unlock_until = payment_fsm.clear_explicit_handover(1_000_000);
    assert_eq!(unlock_until, Some(1_000_000 + DECAY_ACTION_MS));
    assert!(!payment_fsm.snapshot().checkout_locked);
    assert!(payment_fsm.tick(1_000_000 + DECAY_ACTION_MS));
    assert!(!payment_fsm.snapshot().in_use);
}

#[tokio::test]
async fn async_read_wait_25s_signals_agent_waiting_and_chat_send_yields_immediately() {
    tokio::time::pause();
    let hub = CobrowsingHub::new();
    let thread = ThreadId::new("thr-1");
    let tab = "tab-1";

    // Human starts typing (20s decay): mutating call fails immediately with ControlPaused.
    hub.record_human_input(&thread, tab, HumanInputEvent::TextOrComposition);
    assert_eq!(
        hub.check_agent_call(&thread, tab, AgentCallClass::Mutating, false)
            .0,
        AgentGateDecision::ControlPaused
    );

    // Read call blocks and signals agentWaiting: true until chat-send instant yield wakes it!
    let hub_wait = Arc::clone(&hub);
    let thread_wait = thread.clone();
    let read_task = tokio::spawn(async move {
        hub_wait
            .wait_for_return(&thread_wait, tab, Instant::now() + Duration::from_secs(60))
            .await
    });
    tokio::task::yield_now().await;
    assert!(hub.snapshot(&thread, tab).agent_waiting);
    assert_eq!(hub.yield_on_user_chat_send(&thread), 1);
    assert!(
        read_task.await.unwrap(),
        "chat-send yield must wake read immediately"
    );
    assert!(!hub.snapshot(&thread, tab).in_use);
    assert!(!hub.snapshot(&thread, tab).agent_waiting);

    // Read wait caps at 25s when human holds a 60s dialog open.
    hub.record_human_input(&thread, tab, HumanInputEvent::UserDialogOpened);
    let hub_cap = Arc::clone(&hub);
    let thread_cap = thread.clone();
    let cap_task = tokio::spawn(async move {
        hub_cap
            .wait_for_return(&thread_cap, tab, Instant::now() + Duration::from_secs(120))
            .await
    });
    tokio::task::yield_now().await;
    assert!(hub.snapshot(&thread, tab).agent_waiting);
    tokio::time::advance(Duration::from_millis(AGENT_READ_WAIT_MAX_MS - 10)).await;
    tokio::task::yield_now().await;
    assert!(!cap_task.is_finished());
    tokio::time::advance(Duration::from_millis(20)).await;
    assert!(
        !cap_task.await.unwrap(),
        "read wait must stop at 25s ceiling when human still holds control"
    );
    assert!(!hub.snapshot(&thread, tab).agent_waiting);
    assert!(hub.snapshot(&thread, tab).in_use);

    // probed_decay_owned prevents concurrent check_agent_call/snapshot from bypassing dialog probe.
    let probe_tab = "tab-probe";
    let click_out = hub.record_human_input(&thread, probe_tab, HumanInputEvent::Click);
    hub.set_probed_decay_owned(&thread, probe_tab, true);
    hub.advance_for_test(DECAY_ACTION_MS);
    assert!(
        hub.raw_snapshot(&thread, probe_tab).in_use && hub.snapshot(&thread, probe_tab).in_use,
        "probed decay tab must not expire before the post-probe try_expire_decay runs"
    );
    assert_eq!(
        hub.check_agent_call(&thread, probe_tab, AgentCallClass::Mutating, false)
            .0,
        AgentGateDecision::ControlPaused
    );
    let dlg_out = hub.record_human_input(&thread, probe_tab, HumanInputEvent::UserDialogOpened);
    assert!(dlg_out.in_use && hub.raw_snapshot(&thread, probe_tab).user_dialog_open);
    assert!(matches!(
        hub.try_expire_decay(
            &thread,
            probe_tab,
            click_out.turn,
            click_out.decay_until_ms.unwrap()
        ),
        DecayExpiryOutcome::Reschedule { .. }
    ));

    // LocalDesktopOwned never decays on host, clears on desktop Agent hand-back (yield_if_not_locked),
    // and preserves full runtime tab id for chat-send local release.
    let runtime_local = "[\"env\",\"thr-1\",null,\"tab-local\"]";
    hub.record_human_input(&thread, runtime_local, HumanInputEvent::LocalDesktopOwned);
    hub.advance_for_test(DECAY_HOLD_MS * 10);
    assert!(hub.snapshot(&thread, runtime_local).in_use);
    assert!(hub.yield_tab_if_not_locked(&thread, runtime_local));
    assert!(!hub.snapshot(&thread, runtime_local).in_use);

    hub.record_human_input(&thread, runtime_local, HumanInputEvent::LocalDesktopOwned);
    let (yielded_count, local_tabs) = hub.yield_on_user_chat_send_with_local_tabs(&thread);
    assert!(yielded_count >= 2);
    assert_eq!(local_tabs, vec![runtime_local.to_owned()]);
    // Subsequent chat send on untouched thread returns 0 local tabs (never touches headless tabs).
    assert_eq!(
        hub.yield_on_user_chat_send_with_local_tabs(&thread),
        (0, vec![])
    );
}

#[tokio::test]
async fn tab_dispatcher_enforces_paused_page_used_scroll_coords_and_inflight_abort() {
    use crate::screen::relay::fake::FakeDesktop;
    use crate::screen::relay::{TabPort, TabRelay};
    use crate::screen::tabs::TabMethod;
    use goat2_contracts::screen_relay::{
        ScreenRelayValue, ScreenTabOutcome, ScreenTabRef, ScreenTabRequest,
    };

    tokio::time::pause();
    let relay = Arc::new(TabRelay::with_credential(
        crate::screen::relay::new_credential(),
    ));
    relay.set_environment("env".into());
    let thread = ThreadId::new("t");
    let tab_ref = ScreenTabRef {
        thread_id: ThreadId::new(relay.thread_key(&thread).unwrap().as_str()),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab-1").unwrap(),
        generation: 1,
    };
    let scroll_shift = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let block_click = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let click_started = Arc::new(tokio::sync::Notify::new());
    let shift_c = Arc::clone(&scroll_shift);
    let block_c = Arc::clone(&block_click);
    let started_c = Arc::clone(&click_started);
    let tab_ref_c = tab_ref.clone();
    let _desk = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref_c.clone()),
            value: ScreenRelayValue::new(json!({"url": "https://example.com"})),
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::Observe { .. } => {
            let dy = shift_c.load(std::sync::atomic::Ordering::SeqCst);
            Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab_ref_c.clone()),
                value: ScreenRelayValue::new(json!({
                    "url": "https://example.com",
                    "domGeneration": 1,
                    "surfaceGeneration": 1,
                    "elements": [
                        {
                            "frameId": "f",
                            "backendNodeId": 1,
                            "role": "text",
                            "name": "Header",
                            "states": [],
                            "bounds": { "x": 10, "y": 20 + dy, "width": 200, "height": 30 }
                        },
                        {
                            "frameId": "f",
                            "backendNodeId": 9,
                            "role": "button",
                            "name": "Save",
                            "states": ["pointer"],
                            "bounds": { "x": 10, "y": 80 + dy, "width": 120, "height": 40 }
                        }
                    ]
                })),
                truncated: false,
                receipt: None,
            })
        }
        ScreenTabRequest::Click { .. } => {
            if block_c.load(std::sync::atomic::Ordering::SeqCst) {
                started_c.notify_one();
                None
            } else {
                Some(ScreenTabOutcome::Ok {
                    tab_ref: Some(tab_ref_c.clone()),
                    value: ScreenRelayValue::new(json!({"sent": true})),
                    truncated: false,
                    receipt: None,
                })
            }
        }
        _ => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref_c.clone()),
            value: ScreenRelayValue::new(json!({"url": "https://example.com"})),
            truncated: false,
            receipt: None,
        }),
    });

    let mut initial_bindings = crate::screen::child::Bindings::default();
    initial_bindings.turn = "turn-1".into();
    let bindings = std::sync::Mutex::new(initial_bindings);
    let images = std::sync::Mutex::new(Vec::new());
    let hints = crate::screen::ScreenBindingHints::default();
    let policy = crate::screen::browser_policy::AllowAllBrowserPolicy;
    let make_ctx = || crate::screen::tabs::TabCallCtx {
        thread: "t",
        run_id: "run-1",
        turn_id: "turn-1",
        cell_id: "cell-1",
        call_id: 1,
        deadline: Instant::now() + Duration::from_secs(60),
        return_bytes: 65_536,
        image_bytes: 1_000_000,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &hints,
        upload_roots: &[],
        site_notes: None,
        browser_policy: &policy,
    };

    let (opened, _) = crate::screen::tabs::call(
        Some(&*relay),
        &make_ctx(),
        TabMethod::Open,
        &json!({"args": [{"url": "https://example.com"}]}),
        &bindings,
        &images,
    )
    .await;
    let target = opened["result"]["v"]["targetRef"].clone();

    let call_tab = |method: TabMethod, mut args: Value| {
        args["targetRef"] = target.clone();
        let frame = json!({"targetRef": target, "args": [args]});
        let relay = Arc::clone(&relay);
        let ctx = make_ctx();
        let bindings = &bindings;
        let images = &images;
        async move {
            crate::screen::tabs::call(Some(&*relay), &ctx, method, &frame, bindings, images)
                .await
                .0
        }
    };

    // Initial observation issues DOM ref #9.
    let obs = call_tab(TabMethod::Observe, json!({})).await;
    let btn_ref = obs["result"]["v"]["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["ref"]["backendNodeId"] == 9)
        .unwrap()["ref"]
        .clone();

    // 1. Human scrolls (wheel) -> inUse=true (3s), NO deeds bump, uniform viewport shift dy=-40.
    scroll_shift.store(-40, std::sync::atomic::Ordering::SeqCst);
    relay
        .cobrowsing()
        .record_human_input(&thread, "tab-1", HumanInputEvent::Wheel);

    // Mutating call while inUse fails immediately with browser_control_paused.
    let paused = call_tab(TabMethod::Click, json!({"ref": btn_ref})).await;
    assert_eq!(paused["error"]["code"], CODE_CONTROL_PAUSED, "{paused}");

    // Advance 3s so scroll decays.
    relay.cobrowsing().advance_for_test(DECAY_SCROLL_COPY_MS);

    // Raw (x, y) coordinate click is invalidated after scroll-only.
    let raw_xy = call_tab(TabMethod::Click, json!({"x": 50, "y": 90})).await;
    assert_eq!(raw_xy["error"]["code"], "stale_reference", "{raw_xy}");

    // Valid DOM ref click SUCCEEDS after scroll-only (even though bounds shifted uniformly by -40)!
    let ref_ok = call_tab(TabMethod::Click, json!({"ref": btn_ref})).await;
    assert!(
        ref_ok["result"].is_object(),
        "DOM ref must survive scroll-only: {ref_ok}"
    );

    // 2. Human clicks (mutates page -> deeds > known) and decays 10s.
    relay
        .cobrowsing()
        .record_human_input(&thread, "tab-1", HumanInputEvent::Click);
    relay.cobrowsing().advance_for_test(DECAY_ACTION_MS);

    // First non-read action fails ONCE with browser_page_used!
    let used = call_tab(TabMethod::Click, json!({"selector": "button"})).await;
    assert_eq!(used["error"]["code"], CODE_PAGE_USED, "{used}");
    // Fresh observe clears stale coords/deeds cleanly.
    let obs2 = call_tab(TabMethod::Observe, json!({})).await;
    assert!(obs2["result"].is_object(), "{obs2}");

    // 3. In-flight agent click is immediately aborted when human takes over (turn += 1)!
    block_click.store(true, std::sync::atomic::Ordering::SeqCst);
    let mut click_args = json!({"selector": "button"});
    click_args["targetRef"] = target.clone();
    let click_frame = json!({"targetRef": target, "args": [click_args]});
    let click_ctx = make_ctx();
    let click_fut = crate::screen::tabs::call(
        Some(&*relay),
        &click_ctx,
        TabMethod::Click,
        &click_frame,
        &bindings,
        &images,
    );
    tokio::pin!(click_fut);
    let abort_res = tokio::select! {
        res = &mut click_fut => panic!("click should stay in flight: {:?}", res),
        () = click_started.notified() => {
            relay.cobrowsing().record_human_input(&thread, "tab-1", HumanInputEvent::PointerDown { buttons: 1 });
            click_fut.await
        }
    };
    assert_eq!(
        abort_res.0["error"]["code"], CODE_CONTROL_PAUSED,
        "in-flight action must abort immediately on human takeover"
    );
    // Clean up unused import warning on KeyDown wire check.
    let _ = LiveViewKeyAction::Down;
}
