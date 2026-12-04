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
