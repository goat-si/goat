use serde_json::json;

use super::*;

fn el(ref_id: &str, role: &str, x: f64, y: f64, width: f64, height: f64) -> CoverElement {
    CoverElement {
        picker_host: is_picker_host(&norm(role)),
        ref_id: ref_id.to_owned(),
        role: role.to_owned(),
        label: String::new(),
        bounds: BoundingBox {
            x,
            y,
            width,
            height,
        },
        enabled: true,
        is_secure: false,
        focused: false,
        mirrored_text: false,
    }
}

/// The issue #4777 screen on a 402x874 iPhone 17: header confirm button @e3 (346,66 36x36), a
/// focused field, a "Send" button overlapping the keyboard band, the full-screen `tab`
/// (0,0 402x874), and the software keyboard.
fn issue_4777(tab_first: bool) -> Vec<CoverElement> {
    let tab = el("@e0", "tab", 0.0, 0.0, 402.0, 874.0);
    let mut elements = vec![
        el("@e1", "navigation_bar", 0.0, 54.0, 402.0, 60.0),
        el("@e2", "static_text", 140.0, 74.0, 122.0, 20.0),
        el("@e3", "button", 346.0, 66.0, 36.0, 36.0),
        el("@e4", "text_field", 16.0, 140.0, 370.0, 44.0),
        el("@e5", "button", 160.0, 700.0, 80.0, 40.0),
    ];
    if tab_first {
        elements.insert(0, tab);
    } else {
        elements.push(tab);
    }
    elements.extend([
        el("@e7", "keyboard", 0.0, 538.0, 402.0, 336.0),
        el("@e8", "key", 4.0, 546.0, 36.0, 44.0),
        el("@e9", "key", 100.0, 790.0, 200.0, 44.0),
    ]);
    elements
}

#[test]
fn issue_4777_header_button_is_clear_whether_the_full_screen_tab_comes_before_or_after_it() {
    assert_eq!(
        recheck_ref_tap_cover(&issue_4777(false), "@e3"),
        CoverRecheck::Clear {
            x: 364.0,
            y: 84.0,
            ignored_containers: vec!["navigation_bar".to_owned(), "tab".to_owned()],
        }
    );
    assert_eq!(
        recheck_ref_tap_cover(&issue_4777(true), "@e3"),
        CoverRecheck::Clear {
            x: 364.0,
            y: 84.0,
            ignored_containers: vec!["tab".to_owned(), "navigation_bar".to_owned()],
        }
    );
}

#[test]
fn non_secure_overlapping_chrome_backdrops_modals_keyboards_and_nested_controls_do_not_block_taps()
{
    let labeled = |ref_id: &str, role: &str, label: &str, x: f64, y: f64, w: f64, h: f64| {
        let mut e = el(ref_id, role, x, y, w, h);
        e.label = label.to_owned();
        e
    };

    // 1. Target overlapping keyboard container / keys (non-secure) clears.
    assert_eq!(
        recheck_ref_tap_cover(&issue_4777(false), "@e5"),
        CoverRecheck::Clear {
            x: 200.0,
            y: 720.0,
            ignored_containers: vec!["tab".to_owned(), "keyboard".to_owned()],
        }
    );

    // 2. Non-secure alert / dialog / sheet / popover / menu overlays do not block taps.
    for modal_role in ["alert", "dialog", "sheet", "popover", "menu"] {
        let mut with_modal = issue_4777(false);
        with_modal.push(el("@e20", modal_role, 0.0, 0.0, 402.0, 874.0));
        assert_eq!(
            recheck_ref_tap_cover(&with_modal, "@e3"),
            CoverRecheck::Clear {
                x: 364.0,
                y: 84.0,
                ignored_containers: vec![
                    "navigation_bar".to_owned(),
                    "tab".to_owned(),
                    modal_role.to_owned(),
                ],
            },
            "{modal_role}"
        );
    }

    // 3. Fullscreen generic containers drawn after the target (other, view, FrameLayout, cell).
    for role in ["other", "view", "FrameLayout", "cell"] {
        let mut overlay = issue_4777(false);
        overlay.push(el("@e40", role, 0.0, 0.0, 402.0, 874.0));
        assert_eq!(
            recheck_ref_tap_cover(&overlay, "@e3"),
            CoverRecheck::Clear {
                x: 364.0,
                y: 84.0,
                ignored_containers: vec![
                    "navigation_bar".to_owned(),
                    "tab".to_owned(),
                    role.to_owned(),
                ],
            },
            "{role}"
        );
    }

    // 4. Overlapping floating button, sibling badge, banner, or nested switch inside a cell.
    let mut fab = issue_4777(false);
    fab.push(el("@e30", "button", 340.0, 70.0, 50.0, 30.0));
    assert_eq!(
        recheck_ref_tap_cover(&fab, "@e3"),
        CoverRecheck::Clear {
            x: 364.0,
            y: 84.0,
            ignored_containers: vec![
                "navigation_bar".to_owned(),
                "tab".to_owned(),
                "button".to_owned(),
            ],
        }
    );

    let cell = vec![
        el("@e1", "cell", 0.0, 200.0, 402.0, 60.0),
        el("@e2", "switch", 180.0, 215.0, 50.0, 30.0),
    ];
    assert_eq!(
        recheck_ref_tap_cover(&cell, "@e1"),
        CoverRecheck::Clear {
            x: 201.0,
            y: 230.0,
            ignored_containers: vec!["switch".to_owned()],
        }
    );

    // 5. Fullscreen & partial dismiss backdrops ("닫기", "Dismiss", "Pay Now", half-sheet).
    for (label, y, h) in [
        ("닫기", 59.0, 839.0),
        ("Dismiss", 59.0, 839.0),
        ("Pay Now", 59.0, 839.0),
        ("닫기", 115.0, 56.0),
    ] {
        let tree = vec![
            el("@e0", "window", 0.0, 0.0, 430.0, 932.0),
            labeled("@e1", "button", "Settings", 24.0, 120.0, 180.0, 44.0),
            labeled("@e2", "button", label, 0.0, y, 430.0, h),
        ];
        assert_eq!(
            recheck_ref_tap_cover(&tree, "@e1"),
            CoverRecheck::Clear {
                x: 114.0,
                y: 142.0,
                ignored_containers: vec!["window".to_owned(), "button".to_owned()],
            },
            "backdrop {label:?}"
        );
    }

    // 6. Target's own label/icon and iOS scroll bar indicators.
    let elements = vec![
        el("@e1", "button", 100.0, 100.0, 200.0, 44.0),
        el("@e2", "static_text", 150.0, 110.0, 100.0, 24.0),
        el("@e3", "image", 190.0, 112.0, 20.0, 20.0),
    ];
    assert_eq!(
        recheck_ref_tap_cover(&elements, "@e1"),
        CoverRecheck::Clear {
            x: 200.0,
            y: 122.0,
            ignored_containers: vec!["static_text".to_owned(), "image".to_owned()],
        }
    );

    let alert_with_scrollbars = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e1" }, "role": "tab", "label": "", "bounds": { "x": 0.0, "y": 0.0, "width": 402.0, "height": 874.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e11" }, "role": "button", "label": "Don’t Allow", "bounds": { "x": 57.0, "y": 560.0, "width": 288.0, "height": 48.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e12" }, "role": "slider", "label": "Vertical scroll bar, 1 page", "bounds": { "x": 328.0, "y": 432.0, "width": 30.0, "height": 192.0 }, "enabled": true, "isSecure": false },
        ]
    });
    let parsed = parse_cover_elements(&alert_with_scrollbars).unwrap();
    assert_eq!(
        recheck_ref_tap_cover(&parsed, "@e11"),
        CoverRecheck::Clear {
            x: 201.0,
            y: 584.0,
            ignored_containers: vec!["tab".to_owned()],
        }
    );
}

#[test]
fn secure_elements_disabled_targets_and_invalid_trees_still_fail_closed() {
    let tree = issue_4777(false);
    assert_eq!(
        recheck_ref_tap_cover(&tree, "@e99"),
        CoverRecheck::Unknown("target_not_in_snapshot")
    );

    let mut dup = tree.clone();
    dup.push(el("@e3", "button", 0.0, 0.0, 10.0, 10.0));
    assert_eq!(
        recheck_ref_tap_cover(&dup, "@e3"),
        CoverRecheck::Unknown("ambiguous_target_ref")
    );

    let mut secure_target = tree.clone();
    secure_target[2].is_secure = true;
    assert_eq!(
        recheck_ref_tap_cover(&secure_target, "@e3"),
        CoverRecheck::Unknown("target_disabled_or_secure")
    );

    let mut disabled_target = tree.clone();
    disabled_target[2].enabled = false;
    assert_eq!(
        recheck_ref_tap_cover(&disabled_target, "@e3"),
        CoverRecheck::Unknown("target_disabled_or_secure")
    );

    let mut flat = tree.clone();
    flat[2].bounds.height = 0.0;
    assert_eq!(
        recheck_ref_tap_cover(&flat, "@e3"),
        CoverRecheck::Unknown("degenerate_target_bounds")
    );

    // A secure/password element covering the target center MUST still fail closed!
    let mut with_secure_overlay = tree;
    let mut pw = el("@e50", "secure_text_field", 300.0, 50.0, 100.0, 60.0);
    pw.is_secure = true;
    with_secure_overlay.push(pw);
    assert_eq!(
        recheck_ref_tap_cover(&with_secure_overlay, "@e3"),
        CoverRecheck::Covered {
            by_ref: "@e50".to_owned(),
            by_role: "secure_text_field".to_owned(),
            reason: "secure_element",
        }
    );
}

#[test]
fn parse_reads_the_wire_elements_and_refuses_partial_trees() {
    let element = json!({
        "elementRef": { "snapshotId": "s1", "refId": "@e3" },
        "role": "button",
        "label": "Confirm",
        "bounds": { "x": 346.0, "y": 66.0, "width": 36.0, "height": 36.0 },
        "enabled": true,
        "isSecure": false
    });
    let parsed = parse_cover_elements(&json!({ "elements": [element.clone()] })).unwrap();
    let mut expected = el("@e3", "button", 346.0, 66.0, 36.0, 36.0);
    expected.label = "Confirm".to_owned();
    assert_eq!(parsed, vec![expected]);

    assert_eq!(
        parse_cover_elements(&json!({ "elements": [element.clone()], "truncated": true })),
        None
    );
    assert_eq!(
        parse_cover_elements(&json!({ "elements": [], "elementsMalformed": true })),
        None
    );
    assert_eq!(
        parse_cover_elements(&json!({ "elements": [element, { "role": "tab" }] })),
        None
    );
    assert_eq!(parse_cover_elements(&json!({})), None);
}
#[test]
fn issue_6590_safe_fill_focus_point_avoids_inline_attachment_chip_and_fails_closed_on_secure() {
    use super::find_safe_fill_focus_point;

    // iOS composer (x: 16..376, y: 680..760 -> center = 196, 720) contains an inline attachment
    // preview chip button right over its center (x: 140..250, y: 700..740).
    let detail = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e1" }, "role": "window", "label": "", "bounds": { "x": 0.0, "y": 0.0, "width": 392.0, "height": 852.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "textField", "label": "Message", "bounds": { "x": 16.0, "y": 680.0, "width": 360.0, "height": 80.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e3" }, "role": "button", "label": "image-chip.png", "bounds": { "x": 140.0, "y": 700.0, "width": 110.0, "height": 40.0 }, "enabled": true, "isSecure": false }
        ]
    });
    let elements = parse_cover_elements(&detail).unwrap();
    let (fx, fy) =
        find_safe_fill_focus_point(&elements, "@e2").expect("must find safe point in composer");
    assert!((16.0..=376.0).contains(&fx) && (680.0..=760.0).contains(&fy));
    // Must avoid the inline attachment chip bounds (140..250, 700..740).
    assert!(
        !((140.0..=250.0).contains(&fx) && (700.0..=740.0).contains(&fy)),
        "focus point ({fx}, {fy}) must not land on inline attachment chip"
    );

    // Non-secure overlays (e.g. a non-secure backdrop or sibling alert) do NOT block focusing a
    // non-secure text field.
    let non_secure_overlay = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "textField", "label": "Message", "bounds": { "x": 16.0, "y": 680.0, "width": 360.0, "height": 80.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e9" }, "role": "alert", "label": "Notice", "bounds": { "x": 40.0, "y": 300.0, "width": 310.0, "height": 180.0 }, "enabled": true, "isSecure": false }
        ]
    });
    let non_secure_els = parse_cover_elements(&non_secure_overlay).unwrap();
    assert!(find_safe_fill_focus_point(&non_secure_els, "@e2").is_some());

    // Secure text fields must NEVER get a coordinate tap focus fallback.
    let secure_detail = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "textField", "label": "Password", "bounds": { "x": 16.0, "y": 680.0, "width": 360.0, "height": 80.0 }, "enabled": true, "isSecure": true }
        ]
    });
    let secure_els = parse_cover_elements(&secure_detail).unwrap();
    assert_eq!(find_safe_fill_focus_point(&secure_els, "@e2"), None);

    // A secure element covering the entire editable target must fail closed.
    let secure_cover_detail = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "textField", "label": "Message", "bounds": { "x": 16.0, "y": 680.0, "width": 360.0, "height": 80.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e9" }, "role": "secureTextField", "label": "Passcode", "bounds": { "x": 0.0, "y": 660.0, "width": 392.0, "height": 120.0 }, "enabled": true, "isSecure": true }
        ]
    });
    let secure_cover_els = parse_cover_elements(&secure_cover_detail).unwrap();
    assert_eq!(find_safe_fill_focus_point(&secure_cover_els, "@e2"), None);

    // Secure text role with omitted/false isSecure MUST stay refused, as must non-editable roles.
    let secure_role_detail = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "secureTextField", "label": "PIN", "bounds": { "x": 16.0, "y": 680.0, "width": 360.0, "height": 80.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e4" }, "role": "button", "label": "Submit", "bounds": { "x": 16.0, "y": 560.0, "width": 200.0, "height": 44.0 }, "enabled": true, "isSecure": false }
        ]
    });
    let secure_role_els = parse_cover_elements(&secure_role_detail).unwrap();
    assert_eq!(find_safe_fill_focus_point(&secure_role_els, "@e2"), None);
    assert_eq!(find_safe_fill_focus_point(&secure_role_els, "@e4"), None);
}

#[test]
fn partial_drawer_over_fullscreen_scrim_picks_exposed_strip_and_fails_closed_if_secure() {
    // Fullscreen dismiss scrim button `{x:0, y:47, w:390, h:763}` behind a left drawer
    // `{x:0, y:0, w:320, h:844}`: center (195, 428.5) is covered by the drawer, while the right
    // strip x in (320..390) is exposed.
    let tree = vec![
        el("@e0", "window", 0.0, 0.0, 390.0, 844.0),
        el("@e1", "button", 0.0, 47.0, 390.0, 763.0),
        el("@e2", "group", 0.0, 0.0, 320.0, 844.0),
    ];
    match recheck_ref_tap_cover(&tree, "@e1") {
        CoverRecheck::Clear {
            x,
            y,
            ignored_containers,
        } => {
            assert!(
                x > 320.0 && x < 390.0,
                "expected tap point on exposed right strip (320..390), got ({x}, {y})"
            );
            assert!(
                (47.0..=810.0).contains(&y),
                "expected tap point inside scrim y range, got ({x}, {y})"
            );
            assert_eq!(ignored_containers, vec!["window".to_owned()]);
        }
        other => panic!("expected Clear on exposed strip, got {other:?}"),
    }

    // If a secure element covers the exposed right strip, cover recheck MUST fail closed.
    let mut with_secure_strip = tree;
    let mut secure = el("@e9", "secure_text_field", 320.0, 47.0, 70.0, 763.0);
    secure.is_secure = true;
    with_secure_strip.push(secure);
    assert_eq!(
        recheck_ref_tap_cover(&with_secure_strip, "@e1"),
        CoverRecheck::Covered {
            by_ref: "@e9".to_owned(),
            by_role: "secure_text_field".to_owned(),
            reason: "secure_element",
        }
    );
}

#[test]
fn truncated_large_list_cover_recheck_requires_explicit_full_security_attestation() {
    let row = json!({
        "elementRef": { "snapshotId": "s1", "refId": "@e12" },
        "role": "button",
        "label": "Thread 12",
        "bounds": { "x": 16.0, "y": 140.0, "width": 358.0, "height": 64.0 },
        "enabled": true,
        "isSecure": false
    });
    let wrapper = json!({
        "elementRef": { "snapshotId": "s1", "refId": "@e1" },
        "role": "scroll_area",
        "label": "",
        "bounds": { "x": 0.0, "y": 0.0, "width": 390.0, "height": 844.0 },
        "enabled": true,
        "isSecure": false
    });

    // 1) Unattested truncated trees (either `truncated` or `elementsTruncated`) fail closed.
    assert_eq!(
        parse_cover_elements(
            &json!({ "elements": [wrapper.clone(), row.clone()], "truncated": true })
        ),
        None
    );
    assert_eq!(
        parse_cover_elements(
            &json!({ "elements": [wrapper.clone(), row.clone()], "elementsTruncated": true })
        ),
        None
    );

    // 2) Fully attested truncated large-list snapshot parses cleanly and supports cover recheck.
    for trunc_key in ["truncated", "elementsTruncated"] {
        let attested = json!({
            "elements": [wrapper.clone(), row.clone()],
            trunc_key: true,
            "elementsMalformed": false,
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "hasPasswordField": false,
            "surfaceAttested": true
        });
        let parsed = parse_cover_elements(&attested)
            .unwrap_or_else(|| panic!("attested {trunc_key}: true should parse"));
        assert_eq!(
            recheck_ref_tap_cover(&parsed, "@e12"),
            CoverRecheck::Clear {
                x: 195.0,
                y: 172.0,
                ignored_containers: vec!["scroll_area".to_owned()],
            }
        );
    }

    // 3) Even with attestations, malformed elements, password field, missing attestation, or any
    //    secure element inside the slice MUST still fail closed (`None`).
    let base_attested = || {
        json!({
            "elements": [wrapper.clone(), row.clone()],
            "truncated": true,
            "elementsMalformed": false,
            "locked": false,
            "secureScreenDetected": false,
            "privacyCurtainActive": false,
            "hasPasswordField": false,
            "surfaceAttested": true
        })
    };
    for (name, mut detail) in [
        ("elementsMalformed", {
            let mut d = base_attested();
            d["elementsMalformed"] = json!(true);
            d
        }),
        ("hasPasswordField", {
            let mut d = base_attested();
            d["hasPasswordField"] = json!(true);
            d
        }),
        ("locked", {
            let mut d = base_attested();
            d["locked"] = json!(true);
            d
        }),
        ("surfaceAttested_false", {
            let mut d = base_attested();
            d["surfaceAttested"] = json!(false);
            d
        }),
        ("secure_element_present", {
            let mut d = base_attested();
            d["elements"].as_array_mut().unwrap().push(json!({
                "elementRef": { "snapshotId": "s1", "refId": "@e99" },
                "role": "secure_text_field",
                "label": "Passcode",
                "bounds": { "x": 16.0, "y": 300.0, "width": 200.0, "height": 44.0 },
                "enabled": true,
                "isSecure": true
            }));
            d
        }),
    ] {
        assert_eq!(
            parse_cover_elements(&detail),
            None,
            "truncated case `{name}` must fail closed"
        );
        // Ensure mutating back doesn't leak across iterations.
        detail["truncated"] = json!(true);
    }
}

/// Three elements word for word from the iOS Build 31 report: a composer with text, and the two text
/// views of one read-only chat bubble. The driver reports no focus and no traits.
#[test]
fn a_recorded_bubble_takes_no_text_and_the_recorded_composer_does() {
    let detail = json!({ "elements": [
        {"bounds":{"height":56,"width":350,"x":26,"y":726},"clickable":null,"elementRef":{"refId":"@e27","snapshotId":"snap_sim_0016"},"enabled":true,"isSecure":false,"label":"GOAT에게 메시지 보내기","onScreen":true,"ref":"@e27","role":"text_view","value":"배포 상태를 정리해서 알려 주세요. 이 글은 두 줄이 되도록 길게 썼습니다."},
        {"bounds":{"height":43,"width":292,"x":30,"y":640.6666666666665},"clickable":null,"elementRef":{"refId":"@e23","snapshotId":"snap_sim_0016"},"enabled":true,"isSecure":false,"label":"","onScreen":true,"ref":"@e23","role":"text_view","value":"Replay (dev) answered this prompt with its default turn."},
        {"bounds":{"height":42.1875,"width":290.7890625,"x":30,"y":640.6666666666665},"clickable":null,"elementRef":{"refId":"@e24","snapshotId":"snap_sim_0016"},"enabled":true,"isSecure":false,"label":"Replay (dev) answered this prompt with its default turn.","onScreen":true,"ref":"@e24","role":"text_view","value":null}
    ] });
    let elements = parse_cover_elements(&detail).unwrap();
    for bubble in ["@e23", "@e24"] {
        assert!(takes_no_text(&elements, bubble, false, false), "{bubble}");
        // A tap that opened the keyboard is the evidence that text can go there after all.
        assert!(!takes_no_text(&elements, bubble, false, true), "{bubble}");
        assert_eq!(unfocused_field(&elements, bubble, None), None);
    }
    assert!(!takes_no_text(&elements, "@e27", false, false));
    let field = unfocused_field(&elements, "@e27", Some("app")).unwrap();
    let closed = KeyboardView::default();
    // Without a word about focus, the one field with this role and name is the field.
    assert!(matches!(
        refind_field(&elements, closed, &field),
        RefoundField::LookAgain { ref_id, .. } if ref_id == "@e27"
    ));
}

#[test]
fn a_tapped_field_is_taken_only_where_no_key_can_be() {
    let at = |y: f64| el("@e3", "text_view", 26.0, y, 350.0, 56.0);
    let key = |y: f64| el("@e9", "keyboard_key", 8.0, y, 30.0, 42.0);
    // The page also lists a row far below the screen.
    let page = el("@e0", "static_text", 0.0, 1560.0, 400.0, 40.0);
    let field = unfocused_field(&[page.clone(), at(690.0)], "@e3", None).unwrap();
    let look = |elements: &[CoverElement], summary: Value| {
        let detail = json!({ "viewportHeight": 874.0, "keyboardSummary": summary });
        refind_field(elements, KeyboardView::read(&detail, elements), &field)
    };
    let every_key = || json!({ "visible": true, "omittedKeyCount": 0 });
    let some_keys = || json!({ "visible": true, "omittedKeyCount": 26 });
    let (moved, stayed) = (at(432.0), at(690.0));
    let ref_id = "@e3".to_owned();
    assert_eq!(
        look(&[page.clone(), moved.clone(), key(560.0)], every_key()),
        RefoundField::Clear { ref_id }
    );
    // A list without every key does not show where the keyboard begins.
    for elements in [
        vec![page.clone(), moved.clone(), key(800.0)],
        vec![page.clone(), moved.clone()],
    ] {
        let place = look(&elements, some_keys());
        assert!(matches!(place, RefoundField::LookAgain { .. }), "{place:?}");
    }
    for elements in [
        vec![page.clone(), stayed.clone(), key(560.0)],
        vec![page.clone(), stayed.clone(), key(860.0)],
        vec![page.clone(), stayed.clone()],
    ] {
        assert_eq!(look(&elements, some_keys()), RefoundField::UnderKeyboard);
    }
    // The keyboard may still be on its way, or the driver may know where it is.
    let sliding = look(&[page.clone(), stayed.clone(), key(850.0)], every_key());
    assert!(
        matches!(sliding, RefoundField::LookAgain { .. }),
        "{sliding:?}"
    );
    let framed = json!({ "visible": true, "omittedKeyCount": 30, "bounds": { "y": 440.0 } });
    assert_eq!(
        look(std::slice::from_ref(&moved), framed),
        RefoundField::UnderKeyboard
    );
    // Another field has the focus, two fields fit, or none does.
    let mut other = el("@e4", "text_field", 0.0, 0.0, 100.0, 40.0);
    other.focused = true;
    assert_eq!(
        look(&[moved.clone(), other], every_key()),
        RefoundField::Missing
    );
    assert_eq!(
        look(&[moved.clone(), at(100.0)], every_key()),
        RefoundField::Missing
    );
    assert_eq!(
        look(std::slice::from_ref(&page), every_key()),
        RefoundField::Missing
    );
    let mut secure = moved.clone();
    secure.is_secure = true;
    assert_eq!(look(&[secure], every_key()), RefoundField::Missing);
    // A field that shares its role and name with another cannot be found again.
    assert_eq!(unfocused_field(&[stayed, moved], "@e3", None), None);
}

#[test]
fn ghost_keyboard_summary_with_no_bounds_or_keys_is_not_under_keyboard() {
    let field_el = el("@e3", "text_view", 26.0, 690.0, 350.0, 56.0);
    let field = unfocused_field(std::slice::from_ref(&field_el), "@e3", None).unwrap();
    for summary in [
        json!({ "visible": true }),
        json!({ "visible": true, "bounds": null }),
        json!({ "visible": true, "bounds": null, "omittedKeyCount": 0, "actionKeys": [] }),
        json!({ "visible": true, "bounds": null, "omitted_key_count": 0 }),
        json!({ "visible": true, "bounds": { "x": 0.0, "y": 0.0, "width": 0.0, "height": 0.0 }, "omittedKeyCount": 0 }),
    ] {
        let detail = json!({ "viewportHeight": 874.0, "keyboardSummary": summary.clone() });
        let kb = KeyboardView::read(&detail, std::slice::from_ref(&field_el));
        assert!(
            !kb.visible,
            "ghost keyboard {summary} must not mark keyboard visible"
        );
        assert_eq!(
            extract_keyboard_bounds(&detail, Some((402.0, 874.0))),
            None,
            "ghost keyboard {summary} must produce no occlusion bounds"
        );
        assert!(
            matches!(
                refind_field(std::slice::from_ref(&field_el), kb, &field),
                RefoundField::LookAgain { ref ref_id, .. } if ref_id == "@e3"
            ),
            "ghost keyboard {summary} must not classify low field as UnderKeyboard"
        );
    }

    let ghost = crate::protocol::KeyboardSummary {
        visible: true,
        bounds: None,
        omitted_key_count: 0,
        action_keys: Vec::new(),
    };
    assert!(ghost.is_ghost());
    assert!(!ghost.has_on_screen_presence());

    let real = crate::protocol::KeyboardSummary {
        visible: true,
        bounds: Some(BoundingBox {
            x: 0.0,
            y: 538.0,
            width: 402.0,
            height: 336.0,
        }),
        omitted_key_count: 0,
        action_keys: Vec::new(),
    };
    assert!(!real.is_ghost());
    assert!(real.has_on_screen_presence());
}

/// Two editors in one place are no bubble unless one's text is the other's name.
#[test]
fn text_views_that_do_not_mirror_each_other_stay_editable() {
    let pair = |label: &str, other: &str, y: f64| {
        let view = |id: &str, label: &str, value: &str, y: f64| {
            json!({ "refId": id, "role": "text_view", "label": label, "value": value,
                "bounds": { "x": 30.0, "y": y, "width": 290.0, "height": 42.0 } })
        };
        json!({ "elements": [view("@e1", "", other, 100.0), view("@e2", label, "", y)] })
    };
    for detail in [
        pair("Message", "Hello", 100.0),
        pair("Hello", "Hello", 140.0),
        pair("", "", 100.0),
    ] {
        let elements = parse_cover_elements(&detail).unwrap();
        assert!(!takes_no_text(&elements, "@e1", false, false), "{detail}");
        assert!(!takes_no_text(&elements, "@e2", false, false), "{detail}");
    }
}

/// A secure or editable field over the target leaves the decision to the driver and its checks.
#[test]
fn only_clear_cases_are_refused_as_not_editable() {
    let label = el("@e1", "static_text", 10.0, 10.0, 200.0, 40.0);
    let field = el("@e2", "text_field", 0.0, 0.0, 300.0, 60.0);
    let mut secure = field.clone();
    secure.is_secure = true;
    assert!(takes_no_text(
        std::slice::from_ref(&label),
        "@e1",
        false,
        false
    ));
    assert!(!takes_no_text(&[label.clone(), field], "@e1", false, false));
    assert!(!takes_no_text(
        &[label.clone(), secure.clone()],
        "@e1",
        false,
        false
    ));
    assert!(!takes_no_text(&[secure], "@e2", false, false));
    assert!(!takes_no_text(&[label.clone(), label], "@e1", false, false));
    let unknown = el("@e1", "other", 0.0, 0.0, 10.0, 10.0);
    assert!(!takes_no_text(&[unknown], "@e1", false, false));
}

/// A photo picker over an app: its Metal canvas, a cell that juts out of the canvas under the
/// navigation bar, and a cell inside it.
fn picker(host_role: &str) -> Vec<CoverElement> {
    vec![
        el("@e1", "other", 0.0, 0.0, 402.0, 874.0),
        el("@e2", "cell", 0.0, 100.0, 130.0, 130.0),
        el("@e3", "cell", 134.0, 240.0, 130.0, 130.0),
        el("@e4", host_role, 0.0, 150.0, 402.0, 724.0),
    ]
}

#[test]
fn a_picker_cell_is_tapped_at_its_centre_and_not_above_the_canvas() {
    for role in ["MTKView", "PHPickerViewController", "AXPHPicker"] {
        for (target, x, y) in [("@e2", 65.0, 165.0), ("@e3", 199.0, 305.0)] {
            match recheck_ref_tap_cover(&picker(role), target) {
                CoverRecheck::Clear { x: tx, y: ty, .. } => {
                    assert_eq!((tx, ty), (x, y), "{role} {target}");
                }
                other => panic!("{role} {target}: {other:?}"),
            }
        }
    }
}

#[test]
fn a_picker_never_hides_a_secure_element_and_a_secure_host_still_covers() {
    let mut over = picker("MTKView");
    over.push(CoverElement {
        is_secure: true,
        ..el("@e9", "text_field", 0.0, 150.0, 402.0, 40.0)
    });
    assert!(matches!(
        recheck_ref_tap_cover(&over, "@e2"),
        CoverRecheck::Covered {
            reason: "secure_element",
            ..
        }
    ));
    let mut host = picker("MTKView");
    host[3].is_secure = true;
    assert!(matches!(
        recheck_ref_tap_cover(&host, "@e2"),
        CoverRecheck::Covered { .. }
    ));
}

#[test]
fn a_dismiss_area_behind_a_picker_is_tapped_beside_the_picker() {
    let elements = vec![
        el("@e1", "button", 0.0, 0.0, 402.0, 874.0),
        el("@e2", "MTKView", 0.0, 300.0, 402.0, 580.0),
    ];
    match recheck_ref_tap_cover(&elements, "@e1") {
        CoverRecheck::Clear { y, .. } => assert!(y < 300.0, "tapped inside the picker at {y}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_picker_host_without_bounds_does_not_make_the_screen_unreadable() {
    let screen = |host: serde_json::Value| {
        let mut detail = json!({
            "locked": false,
            "secureScreenDetected": false,
            "hasPasswordField": false,
            "elements": [
                { "refId": "@e2", "role": "text_view", "label": "", "value": "hello", "isSecure": false,
                  "bounds": { "x": 0.0, "y": 100.0, "width": 130.0, "height": 30.0 } },
                { "refId": "@e3", "role": "text_view", "label": "hello", "value": "", "isSecure": false,
                  "bounds": { "x": 0.0, "y": 100.0, "width": 130.0, "height": 30.0 } },
            ],
        });
        if let Some(elements) = detail["elements"].as_array_mut() {
            elements.insert(0, host);
        }
        detail
    };
    let host = json!({ "refId": "@e1", "role": "MTKView", "isSecure": false, "bounds": null });
    let read = parse_cover_elements(&screen(host.clone())).expect("the rest of the screen counts");
    assert_eq!(read.len(), 2);
    assert!(
        read.iter().all(|e| e.mirrored_text),
        "entries keep their own label and value"
    );

    let with = |key: &str, value: serde_json::Value| {
        let mut changed = host.clone();
        changed[key] = value;
        screen(changed)
    };
    for (case, detail) in [
        ("secure host", with("isSecure", json!(true))),
        ("secure alias", with("is_secure", json!(true))),
        ("unknown security", with("isSecure", json!(null))),
        ("another role", with("role", json!("button"))),
        ("secure role", with("role", json!("MTKViewSecure"))),
    ] {
        assert!(parse_cover_elements(&detail).is_none(), "{case}");
    }
    for key in [
        "locked",
        "secureScreenDetected",
        "hasPasswordField",
        "secureOverlayDetected",
    ] {
        let mut detail = screen(host.clone());
        detail[key] = json!(true);
        assert!(parse_cover_elements(&detail).is_none(), "{key}");
    }
}

#[test]
fn a_control_of_the_app_behind_a_picker_is_never_tapped_through_it() {
    let mut elements = picker("PHPickerViewController");
    elements[1].role = "button".into();
    match recheck_ref_tap_cover(&elements, "@e2") {
        CoverRecheck::Clear { y, .. } => assert!(y < 150.0, "tapped inside the picker at {y}"),
        other => panic!("{other:?}"),
    }
    // A host that does not say it is not secure covers like anything else.
    let mut unsaid = picker("MTKView");
    unsaid[3].picker_host = false;
    match recheck_ref_tap_cover(&unsaid, "@e2") {
        CoverRecheck::Clear { y, .. } => assert!(y < 150.0, "{y}"),
        other => panic!("{other:?}"),
    }
}
