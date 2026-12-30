//! `phone_alert` host frame (capability `phone_alerts/1`): the host's alert decision on a phone's live socket.

use goat2_contracts::{HostFrame, PHONE_ALERTS_CAPABILITY};
use serde_json::json;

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
