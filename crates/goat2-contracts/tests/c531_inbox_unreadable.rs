//! C5-31: inbox.unreadable names the threads a list leaves out.
use goat2_contracts::*;
use serde_json::json;

/// The list is checked on write as on read: an unsorted, empty, over-cap or under-counted list
/// can't be sent.
#[test]
fn an_invalid_unreadable_list_is_refused_on_write() {
    let ids = |v: &[&str]| v.iter().map(|s| ThreadId::new(*s)).collect::<Vec<_>>();
    for bad in [
        InboxUnreadable {
            thread_ids: ids(&[]),
            total: 0,
        },
        InboxUnreadable {
            thread_ids: ids(&["b", "a"]),
            total: 2,
        },
        InboxUnreadable {
            thread_ids: ids(&["a", "a"]),
            total: 2,
        },
        InboxUnreadable {
            thread_ids: ids(&["a", "b"]),
            total: 1,
        },
    ] {
        assert!(serde_json::to_string(&bad).is_err(), "{bad:?}");
    }
    let capped = InboxUnreadable {
        thread_ids: ids(&["a"]),
        total: 70,
    };
    assert_eq!(
        serde_json::to_value(&capped).unwrap(),
        json!({"threadIds": ["a"], "total": 70})
    );
}

/// Absent on today's frame: an inbox list without unreadable threads is byte-identical.
#[test]
fn todays_inbox_frame_is_unchanged() {
    let text = include_str!("fixtures/host_frame/inbox.json");
    let frame: HostFrame = serde_json::from_str(text).unwrap();
    assert!(
        !serde_json::to_string(&frame)
            .unwrap()
            .contains("unreadable")
    );
}

/// Order and total >= the list length are serde-only (JSON Schema can't compare items or
/// fields; it does enforce uniqueness): such a list is refused on read too.
#[test]
fn an_unsorted_or_under_counted_list_is_refused_on_read() {
    let mut frame: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/inbox.json")).unwrap();
    for bad in [
        json!({"threadIds": ["b", "a"], "total": 2}),
        json!({"threadIds": ["a", "b"], "total": 1}),
    ] {
        frame["unreadable"] = bad;
        assert!(serde_json::from_value::<HostFrame>(frame.clone()).is_err());
    }
}
