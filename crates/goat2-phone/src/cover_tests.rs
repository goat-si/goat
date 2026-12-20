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
    }
}

/// The issue #4777 screen on a 402x874 iPhone 17: header confirm button @e3 (346,66 36x36), a
/// focused field, a "Send" button under the keyboard, the full-screen `tab` (0,0 402x874) and
/// the software keyboard.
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
fn a_target_under_the_keyboard_is_covered_even_in_the_gap_between_keys() {
    // @e5's center (200,720) lies in the keyboard area but on no key.
    let verdict = recheck_ref_tap_cover(&issue_4777(false), "@e5");
    assert!(
        matches!(
            verdict,
            CoverRecheck::Covered {
                reason: "keyboard",
                ..
            }
        ),
        "{verdict:?}"
    );
    // Keys only, no keyboard container: the band still starts at the top key.
    let keys_only: Vec<_> = issue_4777(false)
        .into_iter()
        .filter(|e| e.role != "keyboard")
        .collect();
    let verdict = recheck_ref_tap_cover(&keys_only, "@e5");
    assert!(
        matches!(
            verdict,
            CoverRecheck::Covered {
                reason: "keyboard",
                ..
            }
        ),
        "{verdict:?}"
    );
}

#[test]
fn a_keyboard_drawn_with_generic_roles_still_covers_the_target_under_it() {
    // Keyboard background reported as a bottom-only `other` container after the target and its
    // keys as plain buttons.
    let elements = vec![
        el("@e1", "tab", 0.0, 0.0, 402.0, 874.0),
        el("@e2", "button", 160.0, 700.0, 80.0, 40.0),
        el("@e3", "other", 0.0, 538.0, 402.0, 336.0),
        el("@e4", "button", 100.0, 790.0, 200.0, 44.0),
    ];
    let verdict = recheck_ref_tap_cover(&elements, "@e2");
    assert_eq!(
        verdict,
        CoverRecheck::Covered {
            by_ref: "@e3".to_owned(),
            by_role: "other".to_owned(),
            reason: "container_above_target",
        }
    );
}

#[test]
fn any_alert_or_sheet_the_target_is_not_inside_keeps_the_refusal() {
    let mut with_alert = issue_4777(false);
    with_alert.push(el("@e20", "alert", 60.0, 330.0, 282.0, 180.0));
    with_alert.push(el("@e21", "button", 70.0, 460.0, 262.0, 44.0));
    let verdict = recheck_ref_tap_cover(&with_alert, "@e3");
    assert!(
        matches!(verdict, CoverRecheck::Covered { reason: "modal_surface", ref by_ref, .. } if by_ref == "@e20"),
        "{verdict:?}"
    );

    let mut with_sheet = issue_4777(false);
    with_sheet.push(el("@e20", "sheet", 0.0, 437.0, 402.0, 437.0));
    let verdict = recheck_ref_tap_cover(&with_sheet, "@e3");
    assert!(
        matches!(
            verdict,
            CoverRecheck::Covered {
                reason: "modal_surface",
                ..
            }
        ),
        "{verdict:?}"
    );
}

#[test]
fn a_modal_that_comes_before_and_encloses_the_target_still_keeps_the_refusal() {
    // The sidecar refuses under a higher window layer whatever the list order, so an alert or sheet
    // listed before the target is never taken for its ancestor.
    let elements = vec![
        el("@e1", "tab", 0.0, 0.0, 402.0, 874.0),
        el("@e2", "button", 346.0, 66.0, 36.0, 36.0),
        el("@e3", "alert", 60.0, 330.0, 282.0, 180.0),
        el("@e4", "static_text", 80.0, 350.0, 242.0, 40.0),
        el("@e5", "button", 70.0, 460.0, 262.0, 44.0),
    ];
    let verdict = recheck_ref_tap_cover(&elements, "@e5");
    assert!(
        matches!(
            verdict,
            CoverRecheck::Covered {
                reason: "modal_surface",
                ..
            }
        ),
        "{verdict:?}"
    );
    let sheet_first = vec![
        el("@e1", "sheet", 0.0, 0.0, 402.0, 874.0),
        el("@e2", "button", 346.0, 66.0, 36.0, 36.0),
    ];
    let verdict = recheck_ref_tap_cover(&sheet_first, "@e2");
    assert!(
        matches!(
            verdict,
            CoverRecheck::Covered {
                reason: "modal_surface",
                ..
            }
        ),
        "{verdict:?}"
    );
}

#[test]
fn a_full_screen_generic_container_drawn_after_the_target_keeps_the_refusal() {
    // Only window roots (tab, window, application) are set aside after the target; a later
    // full-screen `other`, `view` or Android `FrameLayout` may be a real overlay.
    for role in ["other", "view", "FrameLayout", "cell"] {
        let mut overlay = issue_4777(false);
        overlay.push(el("@e40", role, 0.0, 0.0, 402.0, 874.0));
        let verdict = recheck_ref_tap_cover(&overlay, "@e3");
        assert_eq!(
            verdict,
            CoverRecheck::Covered {
                by_ref: "@e40".to_owned(),
                by_role: role.to_owned(),
                reason: "container_above_target",
            },
            "{role}"
        );
    }
    // The same overlay with the keys reported as plain buttons and the center in a key gap.
    let gap = vec![
        el("@e1", "button", 160.0, 700.0, 80.0, 40.0),
        el("@e2", "other", 0.0, 0.0, 402.0, 874.0),
        el("@e3", "button", 4.0, 690.0, 150.0, 60.0),
        el("@e4", "button", 246.0, 690.0, 150.0, 60.0),
    ];
    let verdict = recheck_ref_tap_cover(&gap, "@e1");
    assert!(
        matches!(verdict, CoverRecheck::Covered { reason: "container_above_target", ref by_ref, .. } if by_ref == "@e2"),
        "{verdict:?}"
    );
}

#[test]
fn an_overlapping_control_or_partial_container_over_the_center_keeps_the_refusal() {
    // A floating button drawn over the header button's center.
    let mut fab = issue_4777(false);
    fab.push(el("@e30", "button", 340.0, 70.0, 50.0, 30.0));
    let verdict = recheck_ref_tap_cover(&fab, "@e3");
    assert!(
        matches!(verdict, CoverRecheck::Covered { reason: "overlapping_element", ref by_ref, .. } if by_ref == "@e30"),
        "{verdict:?}"
    );
    // A banner container after the target that encloses it but is not screen-sized.
    let mut banner = issue_4777(false);
    banner.push(el("@e31", "other", 0.0, 0.0, 402.0, 130.0));
    let verdict = recheck_ref_tap_cover(&banner, "@e3");
    assert!(
        matches!(
            verdict,
            CoverRecheck::Covered {
                reason: "container_above_target",
                ..
            }
        ),
        "{verdict:?}"
    );
    // A control inside a larger target (a switch inside a cell) is not the cell's own content.
    let cell = vec![
        el("@e1", "cell", 0.0, 200.0, 402.0, 60.0),
        el("@e2", "switch", 180.0, 215.0, 50.0, 30.0),
    ];
    let verdict = recheck_ref_tap_cover(&cell, "@e1");
    assert!(
        matches!(
            verdict,
            CoverRecheck::Covered {
                reason: "overlapping_element",
                ..
            }
        ),
        "{verdict:?}"
    );
}

#[test]
fn the_targets_own_label_and_icon_do_not_cover_it() {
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
            ignored_containers: vec![],
        }
    );
}

#[test]
fn unusual_targets_and_trees_are_unknown() {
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
    let mut secure = tree.clone();
    secure[2].is_secure = true;
    assert_eq!(
        recheck_ref_tap_cover(&secure, "@e3"),
        CoverRecheck::Unknown("target_disabled_or_secure")
    );
    let mut flat = tree;
    flat[2].bounds.height = 0.0;
    assert_eq!(
        recheck_ref_tap_cover(&flat, "@e3"),
        CoverRecheck::Unknown("degenerate_target_bounds")
    );
    assert_eq!(
        recheck_ref_tap_cover(&issue_4777(false), "@e8"),
        CoverRecheck::Unknown("target_on_overlay_surface")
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
fn only_same_window_overlap_refusals_are_rechecked() {
    for reason in [
        "target center point is obscured by an overlapping UI element",
        "target center point is obscured by a higher-paint-order UI element",
        "target is majority-occluded across 5-point sampling",
    ] {
        assert!(
            is_same_layer_cover_refusal(&json!({ "reason": reason })),
            "{reason}"
        );
    }
    for detail in [
        json!({ "reason": "target center point is obscured by a higher-layer window element" }),
        json!({ "reason": "obscured" }),
        json!({ "reason": 7 }),
        json!({}),
        json!(null),
    ] {
        assert!(!is_same_layer_cover_refusal(&detail), "{detail}");
    }
}

#[test]
fn issue_6586_ios_system_alert_button_overlapped_by_scroll_bar_indicators_is_clear() {
    // Live iOS 26/27 Maps location alert (`com.apple.springboard`): UIAlertController's action
    // scroll view emits sibling vertical/horizontal scroll bar sliders overlapping the right and
    // bottom edges of the bottom/right-most alert button, triggering 5-point majority occlusion.
    let detail = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e1" }, "role": "tab", "label": "", "bounds": { "x": 0.0, "y": 0.0, "width": 402.0, "height": 874.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "table", "label": "Allow “Maps” to use your location?", "bounds": { "x": 41.0, "y": 278.0, "width": 320.0, "height": 346.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e8" }, "role": "tab", "label": "", "bounds": { "x": 41.0, "y": 432.0, "width": 320.0, "height": 192.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e9" }, "role": "button", "label": "Allow Once", "bounds": { "x": 57.0, "y": 448.0, "width": 288.0, "height": 48.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e10" }, "role": "button", "label": "Allow While Using App", "bounds": { "x": 57.0, "y": 504.0, "width": 288.0, "height": 48.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e11" }, "role": "button", "label": "Don’t Allow", "bounds": { "x": 57.0, "y": 560.0, "width": 288.0, "height": 48.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e12" }, "role": "slider", "label": "Vertical scroll bar, 1 page", "bounds": { "x": 328.0, "y": 432.0, "width": 30.0, "height": 192.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e13" }, "role": "slider", "label": "Horizontal scroll bar, 1 page", "bounds": { "x": 41.0, "y": 591.0, "width": 320.0, "height": 30.0 }, "enabled": true, "isSecure": false },
        ]
    });
    let elements = parse_cover_elements(&detail).unwrap();
    assert_eq!(
        recheck_ref_tap_cover(&elements, "@e11"),
        CoverRecheck::Clear {
            x: 201.0,
            y: 584.0,
            ignored_containers: vec!["tab".to_owned(), "table".to_owned()],
        }
    );

    // Even when a narrow button's center itself intersects a scroll bar indicator, it stays clear.
    let narrow = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e1" }, "role": "button", "label": "OK", "bounds": { "x": 320.0, "y": 560.0, "width": 30.0, "height": 40.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "slider", "label": "Vertical scroll bar, 1 page", "bounds": { "x": 325.0, "y": 432.0, "width": 30.0, "height": 192.0 }, "enabled": true, "isSecure": false },
        ]
    });
    let narrow_els = parse_cover_elements(&narrow).unwrap();
    assert_eq!(
        recheck_ref_tap_cover(&narrow_els, "@e1"),
        CoverRecheck::Clear {
            x: 335.0,
            y: 580.0,
            ignored_containers: vec![],
        }
    );

    // A real interactive slider (e.g. Volume) overlapping a button center MUST still keep the refusal.
    let real_slider = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e1" }, "role": "button", "label": "OK", "bounds": { "x": 100.0, "y": 560.0, "width": 120.0, "height": 40.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "slider", "label": "Volume", "bounds": { "x": 80.0, "y": 560.0, "width": 200.0, "height": 40.0 }, "enabled": true, "isSecure": false },
        ]
    });
    let real_slider_els = parse_cover_elements(&real_slider).unwrap();
    assert!(matches!(
        recheck_ref_tap_cover(&real_slider_els, "@e1"),
        CoverRecheck::Covered {
            ref by_ref,
            reason: "overlapping_element",
            ..
        } if by_ref == "@e2"
    ));
}

#[test]
fn issue_6590_safe_fill_focus_point_avoids_inline_attachment_chip_at_composer_center() {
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

    // Secure text fields must NEVER get a coordinate tap focus fallback.
    let secure_detail = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "textField", "label": "Password", "bounds": { "x": 16.0, "y": 680.0, "width": 360.0, "height": 80.0 }, "enabled": true, "isSecure": true }
        ]
    });
    let secure_els = parse_cover_elements(&secure_detail).unwrap();
    assert_eq!(find_safe_fill_focus_point(&secure_els, "@e2"), None);

    // A modal sheet/alert on screen must keep the refusal (never tap behind a modal).
    let modal_detail = json!({
        "elements": [
            { "elementRef": { "snapshotId": "s1", "refId": "@e2" }, "role": "textField", "label": "Message", "bounds": { "x": 16.0, "y": 680.0, "width": 360.0, "height": 80.0 }, "enabled": true, "isSecure": false },
            { "elementRef": { "snapshotId": "s1", "refId": "@e9" }, "role": "alert", "label": "Confirm", "bounds": { "x": 40.0, "y": 300.0, "width": 310.0, "height": 180.0 }, "enabled": true, "isSecure": false }
        ]
    });
    let modal_els = parse_cover_elements(&modal_detail).unwrap();
    assert_eq!(find_safe_fill_focus_point(&modal_els, "@e2"), None);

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
