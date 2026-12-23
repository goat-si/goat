use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::json;

#[test]
fn browser_tab_owner_round_trips_and_accepts_future_owners() {
    for owner in ["agent", "person", "unknown", "future_owner"] {
        let value = json!({"type":"browser_tab_owner", "subId":"s", "threadId":"t", "tabId":"tab", "generation":1, "owner":owner, "sequence":2});
        let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(frame).unwrap(), value);
        let schema = schemars::schema_for!(HostFrame);
        let validator = jsonschema::validator_for(&serde_json::to_value(schema).unwrap()).unwrap();
        assert!(validator.is_valid(&value));
    }
}

#[test]
fn owner_replay_marker_preserves_the_host_epoch() {
    let value = json!({"type":"browser_tab_owners_caught_up", "subId":"s", "threadId":"t", "ownerEpoch":"0123456789abcdef"});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    let legacy = json!({"type":"browser_tab_owners_caught_up", "subId":"s", "threadId":"t"});
    let parsed: HostFrame = serde_json::from_value(legacy.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), legacy);
    let mut invalid = legacy;
    invalid["ownerEpoch"] = serde_json::Value::Null;
    assert!(serde_json::from_value::<HostFrame>(invalid).is_err());
}

#[test]
fn owner_replay_marker_says_when_the_list_is_complete() {
    let value = json!({"type":"browser_tab_owners_caught_up", "subId":"s", "threadId":"t", "ownerEpoch":"0123456789abcdef", "tabsComplete":true});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert!(matches!(
        &frame,
        HostFrame::BrowserTabOwnersCaughtUp {
            tabs_complete: true,
            ..
        }
    ));
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    let schema = serde_json::to_value(schemars::schema_for!(HostFrame)).unwrap();
    assert!(jsonschema::validator_for(&schema).unwrap().is_valid(&value));
    // An older host sends no flag, and a list that may be short leaves it out: never "complete".
    let mut short = value;
    short["tabsComplete"] = json!(false);
    let frame: HostFrame = serde_json::from_value(short.clone()).unwrap();
    short.as_object_mut().unwrap().remove("tabsComplete");
    assert_eq!(serde_json::to_value(frame).unwrap(), short);
}

#[test]
fn agent_owner_metadata_round_trips() {
    let value = json!({"type":"browser_tab_owner", "subId":"s", "threadId":"t", "tabId":"tab", "generation":1, "owner":"agent", "sequence":2, "title":"Example", "url":"https://example.test/"});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    let schema = schemars::schema_for!(HostFrame);
    assert!(
        jsonschema::validator_for(&serde_json::to_value(schema).unwrap())
            .unwrap()
            .is_valid(&value)
    );
}

#[test]
fn agent_owner_metadata_rejects_oversized_or_null_values() {
    let base = json!({"type":"browser_tab_owner", "subId":"s", "threadId":"t", "tabId":"tab", "generation":1, "owner":"agent", "sequence":2});
    for field in ["title", "url"] {
        for bad in [json!(null), json!("x".repeat(4097))] {
            let mut value = base.clone();
            value[field] = bad;
            assert!(
                serde_json::from_value::<HostFrame>(value).is_err(),
                "{field} must be non-null and bounded"
            );
        }
    }
}

#[test]
fn screen_tab_event_accepts_redacted_owner_metadata() {
    let value = json!({"type":"screen_tab_event", "threadKey":"goat2-local:t", "tabRef":{"threadId":"goat2-local:t", "tabId":"tab", "generation":1}, "kind":"state", "controller":"agent", "title":"Example", "url":"https://example.test/"});
    let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
}
