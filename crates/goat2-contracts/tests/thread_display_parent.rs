use goat2_contracts::{
    ClientFrame, ThreadCard, ThreadChanged, ThreadOrganizeInput, codegen::schema_value,
};
use serde_json::{Value, json};

#[test]
fn display_parent_round_trips_legacy_top_and_parent() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/card_file/example.json")).unwrap();
    let card_schema = jsonschema::validator_for(&schema_value::<ThreadCard>()).unwrap();
    let patch_schema = jsonschema::validator_for(&schema_value::<ThreadChanged>()).unwrap();
    for patch in [
        json!({}),
        json!({"organizedParentThreadId":null}),
        json!({"organizedParentThreadId":"parent"}),
    ] {
        let mut card = fixture["card"].clone();
        card.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        assert!(card_schema.is_valid(&card));
        assert!(patch_schema.is_valid(&patch));
        let saved =
            serde_json::to_value(serde_json::from_value::<ThreadCard>(card.clone()).unwrap())
                .unwrap();
        assert_eq!(
            saved.get("organizedParentThreadId"),
            patch.get("organizedParentThreadId")
        );
        let changed: ThreadChanged = serde_json::from_value(patch.clone()).unwrap();
        assert_eq!(serde_json::to_value(changed).unwrap(), patch);
    }
    for bad in [json!(""), json!(" "), json!(false)] {
        let mut card = fixture["card"].clone();
        card["organizedParentThreadId"] = bad.clone();
        let patch = json!({"organizedParentThreadId":bad});
        assert!(!card_schema.is_valid(&card));
        assert!(!patch_schema.is_valid(&patch));
        assert!(serde_json::from_value::<ThreadCard>(card).is_err());
        assert!(serde_json::from_value::<ThreadChanged>(patch).is_err());
    }
}

#[test]
fn display_parent_frame_requires_an_explicit_destination() {
    let schema = jsonschema::validator_for(&schema_value::<ClientFrame>()).unwrap();
    let base =
        json!({"type":"set_thread_parent","reqId":"r","clientRequestId":"key","threadId":"child"});
    for fields in [
        json!({"parentThreadId":null}),
        json!({"parentThreadId":null,"detach":true}),
        json!({"parentThreadId":"parent","machine":{"nodeId":"peer","name":"Peer"}}),
    ] {
        let mut value = base.clone();
        value
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(frame.client_request_id(), Some("key"));
        assert_eq!(serde_json::to_value(frame).unwrap(), value);
        assert!(schema.is_valid(&value));
    }
    for fields in [
        json!({}),
        json!({"parentThreadId":""}),
        json!({"parentThreadId":" "}),
        json!({"parentThreadId":false}),
        json!({"parentThreadId":null,"extra":1}),
        json!({"parentThreadId":null,"detach":null}),
        json!({"parentThreadId":null,"detach":"yes"}),
        json!({"parentThreadId":null,"threadId":""}),
        json!({"parentThreadId":null,"clientRequestId":""}),
        json!({"parentThreadId":null,"reqId":"x".repeat(257)}),
        json!({"parentThreadId":null,"machine":null}),
        json!({"parentThreadId":null,"machine":{"nodeId":"peer","name":"Peer","extra":true}}),
    ] {
        let mut value = base.clone();
        value
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        assert!(
            serde_json::from_value::<ClientFrame>(value.clone()).is_err(),
            "{value}"
        );
        assert!(!schema.is_valid(&value), "{value}");
    }
}

#[test]
fn display_parent_organization_is_keyed_and_action_specific() {
    let schema = jsonschema::validator_for(&schema_value::<ThreadOrganizeInput>()).unwrap();
    for value in [
        json!({"action":"reparent","parentThreadId":"parent","clientRequestId":"key","host":"peer","threadId":"child"}),
        json!({"action":"unparent","clientRequestId":"key","host":"peer"}),
        json!({"action":"detach","clientRequestId":"key","host":"peer","threadId":"child"}),
    ] {
        let input: ThreadOrganizeInput = serde_json::from_value(value.clone()).unwrap();
        assert!(schema.is_valid(&value));
        assert_eq!(
            input.thread_id().map(|id| id.as_str()),
            value["threadId"].as_str()
        );
        assert_eq!(input.client_request_id().unwrap().as_str(), "key");
        assert_eq!(input.host().unwrap().as_str(), "peer");
        assert_eq!(serde_json::to_value(&input).unwrap(), value);
        let mut local = value;
        local.as_object_mut().unwrap().remove("host");
        assert_eq!(serde_json::to_value(input.without_host()).unwrap(), local);
    }
    for value in [
        json!({"action":"reparent","parentThreadId":"parent"}),
        json!({"action":"reparent","clientRequestId":"key"}),
        json!({"action":"reparent","clientRequestId":"key","parentThreadId":null}),
        json!({"action":"reparent","clientRequestId":"key","parentThreadId":" "}),
        json!({"action":"unparent"}),
        json!({"action":"detach"}),
        json!({"action":"detach","clientRequestId":"key","parentThreadId":"parent"}),
        json!({"action":"unparent","clientRequestId":""}),
        json!({"action":"unparent","clientRequestId":"key","parentThreadId":null}),
        json!({"action":"unparent","clientRequestId":"key","parentThreadId":"parent"}),
        json!({"action":"unparent","clientRequestId":"key","snoozedUntil":"2026-01-01T00:00:00Z"}),
        json!({"action":"unparent","clientRequestId":"key","extra":false}),
        json!({"action":"pin","parentThreadId":"parent"}),
    ] {
        assert!(
            serde_json::from_value::<ThreadOrganizeInput>(value.clone()).is_err(),
            "{value}"
        );
        assert!(!schema.is_valid(&value), "{value}");
    }
}
