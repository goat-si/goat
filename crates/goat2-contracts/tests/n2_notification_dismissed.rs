//! N-2: `notification_dismissed` host frame (cross-device dismiss and badge sync).

use goat2_contracts::{HostFrame, NotificationDismissReason};
use serde_json::json;

#[test]
fn request_resolved_round_trips_with_optional_fields() {
    let wire = json!({
        "type": "notification_dismissed",
        "sequence": 7,
        "threadId": "thr_00000000000000000000000000000001",
        "requestId": "req_1",
        "reason": "request_resolved",
        "threadOpenAsks": 0,
        "badgeCount": 3
    });
    let frame: HostFrame = serde_json::from_value(wire.clone()).unwrap();
    match &frame {
        HostFrame::NotificationDismissed {
            sequence,
            request_id,
            reason,
            thread_open_asks,
            badge_count,
            ..
        } => {
            assert_eq!(*sequence, 7);
            assert_eq!(request_id.as_ref().map(|r| r.as_str()), Some("req_1"));
            assert_eq!(*reason, NotificationDismissReason::RequestResolved);
            assert_eq!(*thread_open_asks, 0);
            assert_eq!(*badge_count, Some(3));
        }
        other => panic!("unexpected frame {other:?}"),
    }
    assert_eq!(serde_json::to_value(&frame).unwrap(), wire);
}

#[test]
fn thread_read_omits_absent_request_and_badge() {
    let wire = json!({
        "type": "notification_dismissed",
        "sequence": 1,
        "threadId": "thr_00000000000000000000000000000001",
        "reason": "thread_read",
        "threadOpenAsks": 2
    });
    let frame: HostFrame = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&frame).unwrap(), wire);
}

#[test]
fn unknown_reason_is_rejected() {
    let wire = json!({
        "type": "notification_dismissed",
        "sequence": 1,
        "threadId": "thr_00000000000000000000000000000001",
        "reason": "swiped",
        "threadOpenAsks": 0
    });
    assert!(serde_json::from_value::<HostFrame>(wire).is_err());
}
