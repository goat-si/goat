use super::window_closure::{WindowClosure, window_closure};
use serde_json::{Value, json};

fn listing(windows: Value, ids: Value) -> Value {
    json!({"windows": windows, "enumeration_complete": true, "authoritative_window_ids": ids})
}

// v1 apps/server/src/screenCode/DesktopWindowClosure.test.ts:32 a complete enumeration without the window proves it closed, including when the process left none
#[test]
fn complete_enumeration_proves_closed() {
    assert_eq!(
        window_closure(
            Some(&listing(
                json!([{"pid":42,"window_id":9,"title":"Other"}]),
                json!([9])
            )),
            42,
            7
        ),
        WindowClosure::Closed
    );
    assert_eq!(
        window_closure(Some(&listing(json!([]), json!([]))), 42, 7),
        WindowClosure::Closed
    );
}

// v1 apps/server/src/screenCode/DesktopWindowClosure.test.ts:37 a window in the authoritative ids is present even when the listing filtered it out
#[test]
fn authoritative_ids_can_show_filtered_window() {
    assert_eq!(
        window_closure(
            Some(&listing(
                json!([{"pid":42,"window_id":9,"title":"Other"}]),
                json!([7, 9])
            )),
            42,
            7
        ),
        WindowClosure::Present
    );
    assert_eq!(
        window_closure(
            Some(&json!({"enumeration_complete":true,"authoritative_window_ids":[7,9]})),
            42,
            7
        ),
        WindowClosure::Unproven
    );
    assert_eq!(
        window_closure(Some(&listing(json!([null]), json!([7, 9]))), 42, 7),
        WindowClosure::Unproven
    );
}

// v1 apps/server/src/screenCode/DesktopWindowClosure.test.ts:43 an old driver, an incomplete enumeration or malformed ids prove nothing
#[test]
fn old_incomplete_or_malformed_ids_prove_nothing() {
    let other = json!({"pid":42,"window_id":9,"title":"Other"});
    assert_eq!(
        window_closure(Some(&json!({"windows":[other]})), 42, 7),
        WindowClosure::Unproven
    );
    assert_eq!(
        window_closure(
            Some(
                &json!({"windows":[other],"enumeration_complete":false,"authoritative_window_ids":[9]})
            ),
            42,
            7
        ),
        WindowClosure::Unproven
    );
    assert_eq!(
        window_closure(
            Some(&json!({"windows":[other],"enumeration_complete":true})),
            42,
            7
        ),
        WindowClosure::Unproven
    );
    for ids in [
        json!([9, 0]),
        json!([9, -1]),
        json!([9, 1.5]),
        json!([9, "7"]),
        json!("9"),
        json!([9_007_199_254_740_992_u64]),
    ] {
        assert_eq!(
            window_closure(Some(&listing(json!([other]), ids)), 42, 7),
            WindowClosure::Unproven
        );
    }
}

// v1 apps/server/src/screenCode/DesktopWindowClosure.test.ts:57 a listing that still shows the window while its ids omit it is a contradiction, not a closure
#[test]
fn contradictory_listing_proves_nothing() {
    assert_eq!(
        window_closure(
            Some(&listing(
                json!([{"pid":42,"window_id":7,"title":"Doc"}]),
                json!([9])
            )),
            42,
            7
        ),
        WindowClosure::Unproven
    );
}

// v1 apps/server/src/screenCode/DesktopWindowClosure.test.ts:63 a missing or malformed listing could hide the window, so it proves nothing
#[test]
fn missing_or_malformed_listing_proves_nothing() {
    assert_eq!(
        window_closure(
            Some(&json!({"enumeration_complete":true,"authoritative_window_ids":[9]})),
            42,
            7
        ),
        WindowClosure::Unproven
    );
    assert_eq!(
        window_closure(Some(&listing(json!("none"), json!([9]))), 42, 7),
        WindowClosure::Unproven
    );
    for bad in [
        json!(null),
        json!("7"),
        json!({"window_id":"7"}),
        json!({"window_id":0}),
        json!({"pid":"42","window_id":7}),
    ] {
        assert_eq!(
            window_closure(
                Some(&listing(
                    json!([{"pid":42,"window_id":9,"title":"Other"},bad]),
                    json!([9])
                )),
                42,
                7
            ),
            WindowClosure::Unproven
        );
    }
    assert_eq!(window_closure(None, 42, 7), WindowClosure::Unproven);
    assert_eq!(
        window_closure(Some(&json!([])), 42, 7),
        WindowClosure::Unproven
    );
}

// DesktopEvidence.test.ts: an answer keeps its timing while host and guest fit.
#[test]
fn input_timing_respects_both_budgets() {
    use super::windows::with_input_timing;
    let timing = json!({"ms":0,"phases":{"driverMs":0}});
    let host = serde_json::to_vec(&json!({"_timing":timing,"_noResult":true}))
        .unwrap()
        .len();
    let guest =
        serde_json::to_vec(&json!({"verdict":"unverifiable","ms":0,"phases":{"driverMs":0}}))
            .unwrap()
            .len();
    let limit = host.max(guest);
    assert_eq!(
        with_input_timing(None, &timing, limit),
        Some(json!({"_timing":timing,"_noResult":true}))
    );
    assert_eq!(with_input_timing(None, &timing, limit - 1), None);
    let empty = serde_json::to_vec(
        &json!({"verdict":"unverifiable","ms":0,"phases":{"driverMs":0},"result":{}}),
    )
    .unwrap()
    .len();
    assert_eq!(
        with_input_timing(Some(&json!({})), &timing, empty),
        Some(json!({"_timing":timing}))
    );
    assert_eq!(
        with_input_timing(Some(&json!({})), &timing, empty - 1),
        Some(json!({}))
    );
}

#[test]
fn app_window_layer_admits_floating_panels_and_display_label_propagates() {
    use super::windows::{
        FLOATING_PANEL_LAYER, MODAL_PANEL_LAYER, app_window_layer, parse_window_list, to_summary,
    };
    assert!(app_window_layer(Some(0), Some(10.0), Some(10.0)));
    assert!(app_window_layer(
        Some(FLOATING_PANEL_LAYER),
        Some(40.0),
        Some(40.0)
    ));
    assert!(!app_window_layer(
        Some(FLOATING_PANEL_LAYER),
        Some(39.0),
        Some(40.0)
    ));
    assert!(!app_window_layer(
        Some(FLOATING_PANEL_LAYER),
        Some(40.0),
        Some(12.0)
    ));
    assert!(app_window_layer(
        Some(MODAL_PANEL_LAYER),
        Some(120.0),
        Some(80.0)
    ));
    assert!(!app_window_layer(Some(24), Some(1440.0), Some(24.0)));

    let list = json!({
        "windows": [
            {
                "window_id": 10,
                "pid": 42,
                "title": "Inspector",
                "layer": 3,
                "bounds": {"x": 100.0, "y": 50.0, "width": 260.0, "height": 420.0},
                "is_on_screen": true,
                "display_label": "Built-in Display"
            },
            {
                "window_id": 11,
                "pid": 42,
                "title": "Plain",
                "layer": 0,
                "bounds": {"x": 0.0, "y": 0.0, "width": 800.0, "height": 600.0},
                "is_on_screen": true
            }
        ]
    });
    let parsed = parse_window_list(Some(&list), 42, None).expect("window list");
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].layer, Some(FLOATING_PANEL_LAYER));
    assert_eq!(parsed[0].display_label.as_deref(), Some("Built-in Display"));
    assert_eq!(to_summary(&parsed[0])["displayLabel"], "Built-in Display");
    assert_eq!(parsed[1].display_label, None);
    assert!(to_summary(&parsed[1]).get("displayLabel").is_none());
}
