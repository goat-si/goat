use serde_json::json;

use super::*;

fn el(ref_id: &str, role: &str, x: f64, y: f64, width: f64, height: f64) -> CoverElement {
    CoverElement {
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
