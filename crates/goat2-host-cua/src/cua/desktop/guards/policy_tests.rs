// DesktopInputGuards.test.ts host-level cases still require DesktopTargetHost/testkit:
// lines 277, 311, 337, 371, 412, 468, 557, 620, 650, 676, 773, 807, 900.
// Guard-level portions are covered below; driver dispatch, binding and focus confirmation are not.

use super::*;
use serde_json::{Map, Value, json};
// v1 DesktopInputGuards.strict.test.ts:62-78.
#[test]
fn strict_modes_and_replace() {
    let cases = [
        ("click", json!({"x":10,"y":10}), "KakaoTalk"),
        ("drag", json!({"from_x":1,"to_x":5}), "KakaoTalk"),
        ("press_key", json!({"key":"Enter"}), "KakaoTalk"),
        ("press_key", json!({"key":"cmd+v"}), "Editor"),
        ("invoke_menu", json!({"path":["Edit","Paste"]}), "Editor"),
    ];
    for (method, value, app) in cases {
        let a = args(value);
        for strict in [None, Some(true), Some(false)] {
            let bound = GuardBound {
                app_id: app,
                bundle_id: None,
                elements_by_token: None,
                frames: None,
                frames_basis: None,
                window_bounds: None,
                last_clicked_table_cell: None,
                strict_input_guards: strict,
                clipboard_owned_by_cell: false,
            };
            let input = build_guard_input(method, &a, &bound, None, |_| None).unwrap();
            assert_eq!(
                admit_desktop_input(&input).refused.is_some(),
                strict == Some(true)
            );
        }
    }
    // Remaining strict cases: addressed send, off-window click and selected cell.
    for kind in 0..3 {
        let mut button = element("AXButton", if kind == 0 { "Send" } else { "Off" });
        button.index = Some(if kind == 0 { 4 } else { 9 });
        let bounds = super::super::frames::Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 300.0,
        };
        let placed = super::super::frames::Placed {
            frame: super::super::frames::Rect {
                x: if kind == 1 { 900.0 } else { 1.0 },
                y: if kind == 1 { 900.0 } else { 1.0 },
                w: 20.0,
                h: 10.0,
            },
            window: None,
            sheet: None,
        };
        let a = args(json!({"text":"x"}));
        let cell = json!(3);
        for strict in [None, Some(true), Some(false)] {
            let input = GuardInput {
                method: if kind == 2 { "type_text" } else { "click" },
                args: &a,
                app_id: if kind == 0 { "KakaoTalk" } else { "Editor" },
                bundle_id: None,
                element_token: if kind == 2 { None } else { Some("s:4") },
                element: if kind == 2 { None } else { Some(&button) },
                placed: Some(placed),
                window_bounds: Some(bounds),
                last_clicked_table_cell: if kind == 2 { Some(&cell) } else { None },
                drag_endpoints: None,
                strict,
                clipboard_owned_by_cell: false,
            };
            assert_eq!(
                admit_desktop_input(&input).refused.is_some(),
                strict == Some(true)
            );
        }
    }
    let a = args(json!({"text":"x", "replace":true}));
    let bound = GuardBound {
        app_id: "Editor",
        bundle_id: None,
        elements_by_token: None,
        frames: None,
        frames_basis: None,
        window_bounds: None,
        last_clicked_table_cell: None,
        strict_input_guards: Some(false),
        clipboard_owned_by_cell: false,
    };
    let input = build_guard_input("type_text", &a, &bound, None, |_| None).unwrap();
    assert_eq!(
        admit_desktop_input(&input).refused.unwrap().code,
        "unsupported"
    );
}
// v1 DesktopInputGuards.test.ts:277,311,620,900 (guard portions).
#[test]
fn table_cell_and_menu_bounds() {
    let mut e = element("AXTextField", "Name");
    e.index = Some(41);
    e.table_cell = true;
    let a = args(json!({"text":"renamed"}));
    let mut input = GuardInput {
        method: "type_text",
        args: &a,
        app_id: "Editor",
        bundle_id: None,
        element_token: Some("41"),
        element: Some(&e),
        placed: None,
        window_bounds: None,
        last_clicked_table_cell: None,
        drag_endpoints: None,
        strict: Some(true),
        clipboard_owned_by_cell: false,
    };
    assert_eq!(
        admit_desktop_input(&input).refused.unwrap().code,
        "invalid_argument"
    );
    input.method = "click";
    assert_eq!(
        admit_desktop_input(&input).clicked_table_cell,
        Some(json!(41))
    );
    let win = super::super::frames::Rect {
        x: 0.0,
        y: 0.0,
        w: 100.0,
        h: 100.0,
    };
    let mut placed = super::super::frames::Placed {
        frame: super::super::frames::Rect {
            x: 150.0,
            y: 150.0,
            w: 10.0,
            h: 10.0,
        },
        window: None,
        sheet: None,
    };
    let mut menu = element("AXMenuItem", "Open");
    menu.menu_surface = true;
    assert!(has_visible_click_bounds(
        Some(placed),
        Some(win),
        Some(&menu)
    ));
    menu.menu_surface = false;
    assert!(!has_visible_click_bounds(
        Some(placed),
        Some(win),
        Some(&menu)
    ));
    menu.menu_surface = true;
    placed.frame.w = 0.0;
    assert!(!has_visible_click_bounds(
        Some(placed),
        Some(win),
        Some(&menu)
    ));
}
#[test]
fn batch_preflight_stops_all_calls() {
    let calls = [1u64, 2, 3];
    let empty = Map::new();
    let paste = args(json!({"key":"cmd+v"}));
    let results = preflight_desktop_batch(
        &calls,
        |id| {
            Ok((
                *id,
                GuardInput {
                    method: if *id == 2 { "press_key" } else { "click" },
                    args: if *id == 2 { &paste } else { &empty },
                    app_id: "Editor",
                    bundle_id: None,
                    element_token: None,
                    element: None,
                    placed: None,
                    window_bounds: None,
                    last_clicked_table_cell: None,
                    drag_endpoints: None,
                    strict: Some(true),
                    clipboard_owned_by_cell: false,
                },
            ))
        },
        |id| *id,
    )
    .unwrap();
    assert_eq!(
        results.iter().map(|(_, e)| e.code).collect::<Vec<_>>(),
        ["not_run", "permission_denied", "not_run"]
    );
    assert_eq!(
        results[0].1.next_step,
        "Call 2 in this cell failed, so this call did not run. Observe in a new cell before acting again."
    );
}
#[test]
fn drag_input_validation() {
    let bound = GuardBound {
        app_id: "app",
        bundle_id: None,
        elements_by_token: None,
        frames: None,
        frames_basis: None,
        window_bounds: None,
        last_clicked_table_cell: None,
        strict_input_guards: Some(false),
        clipboard_owned_by_cell: false,
    };
    let drag = args(json!({"fromEnd":{"x":1},"toEnd":{"y":2}}));
    let input = build_guard_input("drag", &drag, &bound, None, |_| None).unwrap();
    assert!(input.drag_endpoints.unwrap().iter().all(|e| e.aimed));
    let invalid = args(json!({"fromEnd":{"x":1}}));
    assert!(matches!(
        build_guard_input("drag", &invalid, &bound, None, |_| None),
        Err(GuardInputError::InvalidArgument)
    ));
    let stale = args(json!({"fromEnd":{"elementRef":{}},"toEnd":{"x":1}}));
    assert!(matches!(
        build_guard_input("drag", &stale, &bound, None, |_| None),
        Err(GuardInputError::StaleReference)
    ));
}

fn args(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}
fn element(role: &str, label: &str) -> GuardElement {
    GuardElement {
        index: None,
        role: role.into(),
        name: label.into(),
        raw_label: label.into(),
        non_value_label: label.into(),
        description: String::new(),
        placeholder: String::new(),
        subrole: String::new(),
        identifier: String::new(),
        editable: false,
        editing_cell: false,
        table_cell: false,
        menu_surface: false,
        panel: crate::cua::desktop::panels::PanelScope::None,
        in_web_content: false,
    }
}
#[test]
fn keys_and_modifiers() {
    for (raw, expected) in [
        ("Return", "enter"),
        ("kp_enter", "enter"),
        (" ", "space"),
        ("ArrowDown", "down"),
        ("Backspace", "backspace"),
        ("plus", "="),
        ("question", "/"),
    ] {
        assert_eq!(resolve_key_press(&args(json!({"key":raw}))).0, expected);
    }
    let (key, modifiers) = resolve_key_press(&args(
        json!({"key":"cmd+shift+g", "modifiers":["Alt", "control"]}),
    ));
    assert_eq!(key, "g");
    for m in ["cmd", "shift", "option", "ctrl"] {
        assert!(modifiers.contains(m));
    }
    assert!(
        resolve_key_press(&args(json!({"key":"plus"})))
            .1
            .contains("shift")
    );
}
#[test]
fn send_buttons_and_search_field() {
    for label in ["Send", ""] {
        let button = element("AXButton", label);
        for key in ["space", " ", "Enter", "Return", "kp_enter"] {
            assert_eq!(
                send_policy(
                    "press_key",
                    &args(json!({"key":key})),
                    Some("4"),
                    Some(&button),
                    false
                ),
                SendPolicy::RefuseSend
            );
        }
        assert_eq!(
            send_policy(
                "press_key",
                &args(json!({"key":"space", "send":true})),
                Some("4"),
                Some(&button),
                false
            ),
            SendPolicy::Allow
        );
    }
    let mut field = element("AXTextField", "검색");
    field.non_value_label.clear();
    let enter = args(json!({"key":"Enter"}));
    assert_eq!(
        send_policy("press_key", &enter, Some("2"), Some(&field), false),
        SendPolicy::RefuseSend
    );
    field.placeholder = "메시지 검색".into();
    assert_eq!(
        send_policy("press_key", &enter, Some("2"), Some(&field), false),
        SendPolicy::Allow
    );
}
#[test]
fn paste_and_send_policy() {
    for chord in ["cmd+v", "super+v", "meta+v", "win+v", "cmd+option+shift+v"] {
        assert!(is_paste_action(
            "press_key",
            &args(json!({"key":chord})),
            None,
            None
        ));
    }
    assert!(is_paste_action(
        "invoke_menu",
        &args(json!({"path":["Edit", "Paste and Match Style"]})),
        None,
        None
    ));
    assert!(is_paste_menu_item(Some(&element("AXMenuItem", "붙여넣기"))));
    assert!(!is_paste_menu_item(Some(&element("AXButton", "Paste"))));
    assert_eq!(
        chat_app_name("unknown", Some("com.kakao.KakaoTalkMac")),
        Some("KakaoTalk")
    );
    assert_eq!(
        send_policy("drag", &Map::new(), None, None, false),
        SendPolicy::RefusePoint
    );
    assert_eq!(
        send_policy(
            "type_text",
            &args(json!({"text":"hello"})),
            None,
            None,
            false
        ),
        SendPolicy::RefuseUnaddressed
    );
    assert_eq!(
        send_policy(
            "type_text",
            &args(json!({"text":"hello\n"})),
            Some("1"),
            None,
            false
        ),
        SendPolicy::RefuseSend
    );
    assert_eq!(
        send_policy(
            "invoke_menu",
            &args(json!({"path":["File","Send"]})),
            None,
            None,
            false
        ),
        SendPolicy::RefuseSend
    );
}

#[test]
fn paste_guard_blocks_ctrl_v_and_shift_insert_for_win_linux_and_sets_static_details() {
    for chord in [
        "ctrl+v",
        "control+v",
        "ctrl+shift+v",
        "shift+insert",
        "Shift+Insert",
    ] {
        assert!(
            is_paste_action("press_key", &args(json!({"key": chord})), None, None),
            "paste guard must block {chord}"
        );
        let a = args(json!({"key": chord}));
        let bound = GuardBound {
            app_id: "Notepad",
            bundle_id: None,
            elements_by_token: None,
            frames: None,
            frames_basis: None,
            window_bounds: None,
            last_clicked_table_cell: None,
            strict_input_guards: Some(true),
            clipboard_owned_by_cell: false,
        };
        let input = build_guard_input("press_key", &a, &bound, None, |_| None).unwrap();
        let err = admit_desktop_input(&input)
            .refused
            .expect("must refuse paste");
        assert_eq!(err.code, "permission_denied");
        assert_eq!(err.detail.as_deref(), Some("clipboard_paste_blocked"));
        assert!(err.public_message.is_some());
    }
    // Non-paste chords stay allowed.
    for chord in ["ctrl+c", "ctrl+a", "insert"] {
        assert!(
            !is_paste_action("press_key", &args(json!({"key": chord})), None, None),
            "must not block non-paste chord {chord}"
        );
    }
}

fn clipboard_admission(
    method: &str,
    a: &Map<String, Value>,
    el: Option<&GuardElement>,
    owned: bool,
    strict: Option<bool>,
) -> Admission {
    let bound = GuardBound {
        app_id: "TextEdit",
        bundle_id: Some("com.apple.TextEdit"),
        elements_by_token: None,
        frames: None,
        frames_basis: None,
        window_bounds: None,
        last_clicked_table_cell: None,
        strict_input_guards: strict,
        clipboard_owned_by_cell: owned,
    };
    let mut input = build_guard_input(method, a, &bound, None, |_| None).unwrap();
    input.element = el;
    admit_desktop_input(&input)
}

#[test]
fn paste_needs_the_cells_own_clipboard_on_every_path() {
    let menu_item = element("AXMenuItem", "Paste");
    let cases: [(&str, Map<String, Value>, Option<&GuardElement>); 5] = [
        ("press_key", args(json!({"key": "cmd+v"})), None),
        ("press_key", args(json!({"key": "ctrl+v"})), None),
        ("press_key", args(json!({"key": "shift+insert"})), None),
        (
            "invoke_menu",
            args(json!({"path": ["Edit", "Paste"]})),
            None,
        ),
        ("click", args(json!({})), Some(&menu_item)),
    ];
    for (method, a, el) in &cases {
        let refused = clipboard_admission(method, a, *el, false, Some(true));
        let err = refused.refused.expect("unowned paste refused");
        assert_eq!(
            err.detail.as_deref(),
            Some("clipboard_paste_blocked"),
            "{method} {a:?}"
        );
        let owned = clipboard_admission(method, a, *el, true, Some(true));
        assert!(
            owned.refused.is_none(),
            "owned paste admitted: {method} {a:?}"
        );
        assert!(
            owned.pastes_cell_clipboard,
            "dispatch must re-check: {method} {a:?}"
        );
        assert!(!owned.copies_clipboard);
    }
    // Strict guards off: paste was never guarded, so there is nothing to re-check.
    let loose = clipboard_admission("press_key", &cases[0].1, None, false, Some(false));
    assert!(loose.refused.is_none() && !loose.pastes_cell_clipboard);
}

#[test]
fn drag_onto_paste_menu_item_stays_refused_even_when_owned() {
    let menu_item = element("AXMenuItem", "Paste");
    let a = args(json!({}));
    let input = GuardInput {
        method: "drag",
        args: &a,
        app_id: "TextEdit",
        bundle_id: None,
        element_token: None,
        element: None,
        placed: None,
        window_bounds: None,
        last_clicked_table_cell: None,
        drag_endpoints: Some(vec![DragEndpointGuard {
            element_token: None,
            element: Some(&menu_item),
            placed: None,
            aimed: false,
        }]),
        strict: Some(true),
        clipboard_owned_by_cell: true,
    };
    let err = admit_desktop_input(&input).refused.expect("refused");
    assert_eq!(err.detail.as_deref(), Some("clipboard_paste_blocked"));
}

#[test]
fn copy_and_cut_are_recognized_and_other_chords_are_not() {
    let copy_item = element("AXMenuItem", "복사");
    for (method, a, el) in [
        ("press_key", args(json!({"key": "cmd+c"})), None),
        ("press_key", args(json!({"key": "ctrl+x"})), None),
        (
            "press_key",
            args(json!({"key": "c", "modifiers": ["cmd"]})),
            None,
        ),
        ("press_key", args(json!({"key": "ctrl+insert"})), None),
        ("invoke_menu", args(json!({"path": ["Edit", "Copy"]})), None),
        (
            "invoke_menu",
            args(json!({"path": ["편집", "오려두기"]})),
            None,
        ),
        ("click", args(json!({})), Some(&copy_item)),
    ] {
        assert!(is_copy_action(method, &a, el), "{method} {a:?}");
        assert!(
            clipboard_admission(method, &a, el, false, Some(true)).copies_clipboard,
            "{method} {a:?}"
        );
    }
    for (method, a) in [
        ("press_key", args(json!({"key": "c"}))),
        ("press_key", args(json!({"key": "cmd+v"}))),
        ("press_key", args(json!({"key": "cmd+a"}))),
        ("press_key", args(json!({"key": "cmd+option+c"}))),
        ("press_key", args(json!({"key": "cmd+shift+x"}))),
        ("press_key", args(json!({"key": "ctrl+alt+c"}))),
        ("invoke_menu", args(json!({"path": ["Edit", "Copy Style"]}))),
        ("type_text", args(json!({"text": "cmd+c"}))),
    ] {
        assert!(!is_copy_action(method, &a, None), "{method} {a:?}");
    }
    assert!(!is_copy_action(
        "click",
        &args(json!({})),
        Some(&element("AXButton", "Copy"))
    ));
    let copy_item = element("AXMenuItem", "Copy");
    assert!(is_copy_action(
        "press_key",
        &args(json!({"key": "enter"})),
        Some(&copy_item)
    ));
    assert!(!is_copy_action(
        "press_key",
        &args(json!({"key": "escape"})),
        Some(&copy_item)
    ));
}

#[test]
fn finder_item_copies_count_as_copies_and_lookalikes_do_not() {
    // Live field retro 20261211.1: Finder names its Edit > Copy after the selection.
    for label in [
        "Copy 3 Items",
        "Copy 1 Item",
        "Copy \"report.txt\"",
        "Copy \u{201c}report.txt\u{201d}",
        "Copy \u{2018}report.txt\u{2019}",
        "  copy 12 items  ",
        "\u{201c}보고서.txt\u{201d} 복사하기",
        "항목 3개 복사하기",
        "3개 항목 복사하기",
        "복사하기",
    ] {
        assert!(is_copy_label(label), "{label}");
        let item = element("AXMenuItem", label);
        assert!(
            is_copy_action("click", &args(json!({})), Some(&item)),
            "{label}"
        );
        assert!(
            is_copy_action("invoke_menu", &args(json!({"path": ["Edit", label]})), None),
            "{label}"
        );
    }
    for label in [
        "Copy Style",
        "Copy Link",
        "Copy items",
        "Copy 3 Itemsx",
        "Copy \u{201c}report.txt\u{201d} as Pathname",
        "Copy \"\"",
        "Copy 3",
        "Copyright",
        "항목 복사하기",
        "스타일 복사하기",
    ] {
        assert!(!is_copy_label(label), "{label}");
    }
    // Only a menu item is a copy: a button with the same label is not.
    assert!(!is_copy_action(
        "click",
        &args(json!({})),
        Some(&element("AXButton", "Copy 3 Items"))
    ));
}
