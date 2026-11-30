//! R-D remote card cursors (owner option B, 2026-11-30; lane C review): additive and absent-only.

use goat2_contracts::{CardCursor, ClientFrame, Epoch, HostFrame};
use serde_json::{Value, json};

fn sub(after: Value) -> Value {
    json!({"type":"subscribe_cards","subId":"s","after":after,"includeRemote":true})
}

fn remote(node: &str) -> Value {
    json!({"nodeId":node,"epoch":"e","cardSeq":3})
}

#[test]
fn todays_frames_parse_and_serialise_exactly_as_before() {
    for (text, client) in [
        (
            r#"{"type":"subscribe_cards","subId":"s","after":{"epoch":"e","cardSeq":7}}"#,
            true,
        ),
        (
            r#"{"type":"subscribe_cards","subId":"s","after":null}"#,
            true,
        ),
        (
            r#"{"type":"cards_reset","subId":"s","reason":"epoch_changed","epoch":"e"}"#,
            false,
        ),
        (
            r#"{"type":"cards_caught_up","subId":"s","cursor":{"epoch":"e","cardSeq":7}}"#,
            false,
        ),
    ] {
        let again = if client {
            serde_json::to_string(&serde_json::from_str::<ClientFrame>(text).unwrap()).unwrap()
        } else {
            serde_json::to_string(&serde_json::from_str::<HostFrame>(text).unwrap()).unwrap()
        };
        assert_eq!(again, text, "byte-identical");
    }
    assert_eq!(
        CardCursor::local(Epoch::new("e"), 7),
        serde_json::from_str(r#"{"epoch":"e","cardSeq":7}"#).unwrap()
    );
}

#[test]
fn remotes_hold_256_machines_and_refuse_the_257th_in_serde_and_schema() {
    let schema = goat2_contracts::codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let list = |n: usize| {
        (0..n)
            .map(|i| remote(&format!("m{i:04}")))
            .collect::<Vec<_>>()
    };
    let ok = sub(json!({"epoch":"e","cardSeq":1,"remotes":list(256)}));
    assert!(validator.is_valid(&ok));
    let parsed: ClientFrame = serde_json::from_value(ok.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), ok);
    let over = sub(json!({"epoch":"e","cardSeq":1,"remotes":list(257)}));
    assert!(!validator.is_valid(&over));
    let err = serde_json::from_value::<ClientFrame>(over)
        .unwrap_err()
        .to_string();
    assert_eq!(err, "invalid remote list");
}

#[test]
fn unsorted_or_repeated_machines_are_refused_without_echoing_them() {
    for remotes in [
        json!([remote("secret-b"), remote("secret-a")]),
        json!([remote("secret-a"), {"nodeId":"secret-a","epoch":"other","cardSeq":9}]),
    ] {
        let frame = sub(json!({"epoch":"e","cardSeq":1,"remotes":remotes}));
        let err = serde_json::from_value::<ClientFrame>(frame)
            .unwrap_err()
            .to_string();
        assert_eq!(err, "invalid remote list");
        assert!(!err.contains("secret"));
        let host = json!({"type":"cards_caught_up","subId":"s","cursor":{"epoch":"e","cardSeq":1,"remotes":remotes}});
        assert!(serde_json::from_value::<HostFrame>(host).is_err());
    }
    // the same rule for the truncation list
    let host = json!({"type":"cards_caught_up","subId":"s","cursor":{"epoch":"e","cardSeq":1},
        "remotesTruncated":[{"nodeId":"b","omittedCards":1},{"nodeId":"a","omittedCards":1}]});
    assert!(serde_json::from_value::<HostFrame>(host).is_err());
}

#[test]
fn a_machine_scoped_reset_and_include_remote_false_round_trip() {
    for frame in [
        json!({"type":"cards_reset","subId":"s","reason":"too_far_behind","epoch":"e2","machine":{"nodeId":"m1","name":"Mac"}}),
        json!({"type":"cards_caught_up","subId":"s","cursor":{"epoch":"e","cardSeq":1,"remotes":[remote("m1")]},"remotesTruncated":[{"nodeId":"m1","omittedCards":5}]}),
    ] {
        let parsed: HostFrame = serde_json::from_value(frame.clone()).unwrap();
        assert_eq!(serde_json::to_value(parsed).unwrap(), frame);
    }
    let off = json!({"type":"subscribe_cards","subId":"s","after":null,"includeRemote":false});
    let parsed: ClientFrame = serde_json::from_value(off.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), off);
}

#[test]
fn the_host_cannot_write_a_list_every_client_would_refuse() {
    use goat2_contracts::RemoteCardCursor;
    let entry = |node: &str| RemoteCardCursor {
        node_id: node.into(),
        epoch: Epoch::new("g"),
        card_seq: 1,
    };
    let mut cursor = CardCursor::local(Epoch::new("e"), 1);
    cursor.remotes = vec![entry("b"), entry("a")];
    assert!(serde_json::to_value(&cursor).is_err(), "unsorted");
    cursor.remotes = vec![entry("a"), entry("a")];
    assert!(serde_json::to_value(&cursor).is_err(), "repeated");
    cursor.remotes = vec![entry("a"), entry("b")];
    assert!(serde_json::to_value(&cursor).is_ok());
}
