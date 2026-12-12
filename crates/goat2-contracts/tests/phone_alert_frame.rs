//! `phone_alert` host frame (capability `phone_alerts/1`): the host's alert decision on a phone's live socket.

use goat2_contracts::{HostFrame, PHONE_ALERTS_CAPABILITY, PhoneAlertKind};
use serde_json::json;

#[test]
fn needs_you_round_trips_with_its_request() {
    let wire = json!({
        "type": "phone_alert",
        "eventId": "evt_1",
        "kind": "needs_you",
        "threadId": "thr_00000000000000000000000000000001",
        "botId": "main",
        "requestId": "req_1",
        "viaPush": false
    });
    let frame: HostFrame = serde_json::from_value(wire.clone()).unwrap();
    match &frame {
        HostFrame::PhoneAlert {
            kind,
            request_id,
            via_push,
            ..
        } => {
            assert_eq!(*kind, PhoneAlertKind::NeedsYou);
            assert_eq!(request_id.as_ref().map(|r| r.as_str()), Some("req_1"));
            assert!(!via_push);
        }
        other => panic!("unexpected frame {other:?}"),
    }
    assert_eq!(serde_json::to_value(&frame).unwrap(), wire);
}

#[test]
fn a_finished_turn_omits_absent_bot_and_request() {
    let wire = json!({
        "type": "phone_alert",
        "eventId": "evt_2",
        "kind": "turn_completed",
        "threadId": "thr_00000000000000000000000000000001",
        "viaPush": true
    });
    let frame: HostFrame = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(serde_json::to_value(&frame).unwrap(), wire);
}

#[test]
fn a_preview_round_trips_and_an_older_frame_without_one_still_reads() {
    let wire = json!({
        "type": "phone_alert",
        "eventId": "evt_4",
        "kind": "bot_reply",
        "threadId": "thr_00000000000000000000000000000001",
        "botId": "main",
        "preview": "PR #12 is open and green.",
        "viaPush": false
    });
    let frame: HostFrame = serde_json::from_value(wire.clone()).unwrap();
    match &frame {
        HostFrame::PhoneAlert { preview, .. } => {
            assert_eq!(preview.as_deref(), Some("PR #12 is open and green."));
        }
        other => panic!("unexpected frame {other:?}"),
    }
    assert_eq!(serde_json::to_value(&frame).unwrap(), wire);
    let mut older = wire;
    older.as_object_mut().unwrap().remove("preview");
    match serde_json::from_value::<HostFrame>(older).unwrap() {
        HostFrame::PhoneAlert { preview, .. } => assert_eq!(preview, None),
        other => panic!("unexpected frame {other:?}"),
    }
}

#[test]
fn a_silent_dismiss_is_never_a_phone_alert() {
    let wire = json!({
        "type": "phone_alert",
        "eventId": "evt_3",
        "kind": "dismiss",
        "threadId": "thr_00000000000000000000000000000001",
        "viaPush": false
    });
    assert!(serde_json::from_value::<HostFrame>(wire).is_err());
    assert_eq!(PHONE_ALERTS_CAPABILITY, "phone_alerts/1");
}
