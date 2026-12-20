//! R-D phones (docs/design/mesh-phones.md, owner-approved 2026-11-30): the contract frames for pairing a phone with
//! this machine. The rules a JSON Schema cannot hold (the phone list sorted by id with unique ids, checked on write too)
//! and wire compatibility for today's host_status are pinned here; the fixtures cover the rest.

use goat2_contracts::{ClientFrame, HostFrame};
use serde_json::{Value, json};

fn row(id: &str) -> Value {
    json!({"id": id, "name": "Pixel", "platform": "android", "pairedAt": "2026-11-30T09:00:00Z", "connected": false})
}

/// Today's host_status (no phones key) is read and written byte for byte; phones is absent-only (null refused).
#[test]
fn todays_host_status_is_unchanged_and_phones_is_absent_only() {
    let text = r#"{"type":"host_status","subId":"s","pressure":{"level":"ok","since":"2026-11-30T00:00:00Z","reasons":[],"loadPerCore":null,"eventLoopDelayMs":null},"disk":{"level":"ok","since":"2026-11-30T00:00:00Z","availableBytes":1,"totalBytes":2},"admission":{"running":0,"waiting":0,"waitingThreadIds":[],"maxRuns":null}}"#;
    let frame: HostFrame = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&frame).unwrap(), text);
    let mut with: Value = serde_json::from_str(text).unwrap();
    with["phones"] = json!({"max": 8});
    let frame: HostFrame = serde_json::from_value(with.clone()).unwrap();
    assert_eq!(serde_json::to_value(&frame).unwrap(), with);
    with["phones"] = Value::Null;
    assert!(serde_json::from_value::<HostFrame>(with).is_err());
}

/// The phone list is sorted by id with each id once, at most 8: refused on read, and a host cannot write it either.
#[test]
fn the_phone_list_is_sorted_unique_and_bounded_on_read_and_write() {
    let a = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
    let b = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
    let frame = |phones: Vec<Value>| json!({"type": "phones", "subId": "p", "phones": phones});
    let ok: HostFrame = serde_json::from_value(frame(vec![row(a), row(b)])).unwrap();
    assert!(
        serde_json::from_value::<HostFrame>(frame(vec![row(b), row(a)])).is_err(),
        "unsorted"
    );
    assert!(
        serde_json::from_value::<HostFrame>(frame(vec![row(a), row(a)])).is_err(),
        "twice"
    );
    let HostFrame::Phones { sub_id, mut phones } = ok else {
        unreachable!()
    };
    phones.reverse();
    let bad = HostFrame::Phones { sub_id, phones };
    assert!(
        serde_json::to_string(&bad).is_err(),
        "a host cannot write what every reader refuses"
    );
}

/// A refusal never echoes the value it refused: not the QR text (it holds the invite secret), not a phone's name.
#[test]
fn refusals_never_echo_the_qr_or_a_name() {
    let qr = "goat2-pair:SECRETSECRET with a space";
    let invite =
        json!({"inviteId": "0Fh_z1uKAGoODu_-", "qr": qr, "expiresAt": "2026-11-30T09:10:00Z"});
    let e = serde_json::from_value::<goat2_contracts::PhoneInvite>(invite)
        .unwrap_err()
        .to_string();
    assert!(!e.contains("SECRET"), "{e}");
    let name = "Jun\nPRIVATE";
    let e = serde_json::from_value::<goat2_contracts::PhoneRow>(json!({"id": "aaaaaaaaaaaaaaaaaaaaaaaaaa", "name": name, "platform": "ios", "pairedAt": "2026-11-30T09:00:00Z", "connected": true})).unwrap_err().to_string();
    assert!(!e.contains("PRIVATE"), "{e}");
}

/// The three commands carry a clientRequestId (deduplicated like every command); subscribe_phones is a feed.
#[test]
fn the_phone_commands_are_commands_and_the_feed_is_not() {
    for frame in [
        json!({"type":"create_phone_invite","reqId":"r","clientRequestId":"c"}),
        json!({"type":"answer_phone_pairing","reqId":"r","clientRequestId":"c","pairingId":"cccccccccccccccccccccccccc","accept":false}),
        json!({"type":"remove_phones","reqId":"r","clientRequestId":"c","phoneIds":["aaaaaaaaaaaaaaaaaaaaaaaaaa"]}),
    ] {
        let f: ClientFrame = serde_json::from_value(frame).unwrap();
        assert_eq!(f.client_request_id(), Some("c"));
    }
    let f: ClientFrame =
        serde_json::from_value(json!({"type":"subscribe_phones","subId":"p"})).unwrap();
    assert_eq!(f.client_request_id(), None);
}

/// Lane C P1: the QR text (the invite secret) never appears in a Debug of the invite, of a command result carrying it,
/// or of the frame.
#[test]
fn debug_never_shows_the_qr() {
    let invite: goat2_contracts::PhoneInvite = serde_json::from_value(json!({"inviteId": "0Fh_z1uKAGoODu_-", "qr": "goat2-pair:TOPSECRET", "expiresAt": "2026-11-30T09:10:00Z"})).unwrap();
    let value = goat2_contracts::CommandValue {
        phone_invite: Some(Box::new(invite.clone())),
        ..Default::default()
    };
    let frame: HostFrame = serde_json::from_value(json!({"type": "command_result", "reqId": "r", "ok": true, "value": {"phoneInvite": {"inviteId": "0Fh_z1uKAGoODu_-", "qr": "goat2-pair:TOPSECRET", "expiresAt": "2026-11-30T09:10:00Z"}}})).unwrap();
    for shown in [
        format!("{invite:?}"),
        format!("{value:?}"),
        format!("{frame:?}"),
        format!("{frame:#?}"),
    ] {
        assert!(!shown.contains("TOPSECRET"), "{shown}");
        assert!(shown.contains("<redacted>"), "{shown}");
    }
    // the wire still carries it to the local UI
    assert_eq!(
        serde_json::to_value(&value).unwrap()["phoneInvite"]["qr"],
        "goat2-pair:TOPSECRET"
    );
}

/// Lane C P2: phoneInvite is absent-only (null refused); the capacity is 1 to 8 on read and write; ids that every
/// reader refuses cannot be written.
#[test]
fn absent_only_capacity_and_write_side_ids() {
    assert!(
        serde_json::from_value::<goat2_contracts::CommandValue>(json!({"phoneInvite": null}))
            .is_err()
    );
    for max in [0, 9, 255] {
        assert!(
            serde_json::from_value::<goat2_contracts::PhoneCapacity>(json!({"max": max})).is_err(),
            "{max}"
        );
        assert!(
            serde_json::to_string(&goat2_contracts::PhoneCapacity { max }).is_err(),
            "{max}"
        );
    }
    assert!(serde_json::to_string(&goat2_contracts::PhoneCapacity { max: 8 }).is_ok());
    let answer = ClientFrame::AnswerPhonePairing {
        req_id: "r".into(),
        client_request_id: "c".into(),
        pairing_id: "NOT-AN-ID".into(),
        accept: true,
    };
    assert!(serde_json::to_string(&answer).is_err());
    let remove = ClientFrame::RemovePhones {
        req_id: "r".into(),
        client_request_id: "c".into(),
        phone_ids: vec![
            "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        ],
    };
    assert!(serde_json::to_string(&remove).is_err());
}

/// R-D slice 4: phone_hello round-trips byte for byte; cancel_phone_invite is closed with the invite id rule.
#[test]
fn phone_hello_round_trips_and_cancel_phone_invite_is_closed() {
    let text = r#"{"type":"phone_hello","hello":{"protocolVersion":1,"minProtocolVersion":1,"capabilities":[],"hostVersion":"1"},"environmentId":"machine-a","label":"Machine A","phoneId":"cccccccccccccccccccccccccc"}"#;
    let frame: HostFrame = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&frame).unwrap(), text);
    let cancel = json!({"type":"cancel_phone_invite","reqId":"r","clientRequestId":"c","inviteId":"0Fh_z1uKAGoODu_-"});
    let parsed: ClientFrame = serde_json::from_value(cancel.clone()).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap(), cancel);
    let err = serde_json::from_value::<ClientFrame>(json!({"type":"cancel_phone_invite","reqId":"r","clientRequestId":"c","inviteId":"bad id with secret"}))
        .unwrap_err()
        .to_string();
    assert!(!err.contains("secret"), "never echoed: {err}");
}

#[test]
fn phone_hello_scopes_and_phones_have_bounded_schema_matching_serde() {
    let schema = goat2_contracts::codegen::schema_value::<HostFrame>();
    let branches = schema["oneOf"].as_array().expect("HostFrame oneOf");
    let phone_hello_branch = branches
        .iter()
        .find(|b| b["properties"]["type"]["const"] == "phone_hello")
        .expect("phone_hello branch");
    let scopes_schema = &phone_hello_branch["properties"]["scopes"];
    assert_eq!(scopes_schema["type"], "array", "{scopes_schema}");
    assert_eq!(scopes_schema["maxItems"], 64, "{scopes_schema}");
    assert_eq!(scopes_schema["uniqueItems"], true, "{scopes_schema}");
    assert_eq!(scopes_schema["items"]["type"], "string", "{scopes_schema}");
    assert_eq!(scopes_schema["items"]["minLength"], 3, "{scopes_schema}");
    assert_eq!(scopes_schema["items"]["maxLength"], 64, "{scopes_schema}");
    assert!(
        scopes_schema["items"]["pattern"].is_string(),
        "expected pattern on phone_hello.scopes.items: {scopes_schema}"
    );

    let phones_branch = branches
        .iter()
        .find(|b| b["properties"]["type"]["const"] == "phones")
        .expect("phones branch");
    let phones_schema = &phones_branch["properties"]["phones"];
    assert_eq!(phones_schema["maxItems"], 8, "{phones_schema}");
    assert_eq!(phones_schema["uniqueItems"], true, "{phones_schema}");

    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema)
        .expect("compile HostFrame Draft 2020-12 schema");

    let base_hello = |extra: Option<serde_json::Value>| {
        let mut obj = json!({
            "type": "phone_hello",
            "hello": {
                "protocolVersion": 1,
                "minProtocolVersion": 1,
                "capabilities": [],
                "hostVersion": "1"
            },
            "environmentId": "machine-a",
            "label": "Machine A",
            "phoneId": "cccccccccccccccccccccccccc"
        });
        if let Some(scopes) = extra {
            obj["scopes"] = scopes;
        }
        obj
    };

    // Absent and empty array are both valid (empty array is fail-closed zero scopes).
    for valid_scopes in [
        None,
        Some(json!([])),
        Some(json!([
            "a:b",
            "a0_b-c:d1_e:f-2",
            format!("a:{}", "b".repeat(62))
        ])),
        Some(json!(
            (0..64)
                .map(|i| format!("scope_{i:02}:read"))
                .collect::<Vec<_>>()
        )),
    ] {
        let frame = base_hello(valid_scopes.clone());
        assert!(
            validator.is_valid(&frame),
            "schema should accept {valid_scopes:?}"
        );
        assert!(
            serde_json::from_value::<HostFrame>(frame).is_ok(),
            "serde should accept {valid_scopes:?}"
        );
    }

    // `null`, >64 items, duplicates, and malformed scopes are rejected by both serde (without
    // echoing values) and the generated JSON Schema validator.
    let too_many: Vec<String> = (0..65).map(|i| format!("scope_{i:02}:read")).collect();
    let too_long = format!("a:{}", "b".repeat(63));
    for invalid_scopes in [
        json!(null),
        json!(too_many),
        json!(["orchestration:read", "orchestration:read"]),
        json!(["ab"]),
        json!(["a:"]),
        json!([":a"]),
        json!(["1:a"]),
        json!(["A:secret"]),
        json!(["a:secret value"]),
        json!(["a:b\n"]),
        json!([too_long]),
    ] {
        let frame = base_hello(Some(invalid_scopes.clone()));
        assert!(
            !validator.is_valid(&frame),
            "schema must reject {invalid_scopes}"
        );
        let err = serde_json::from_value::<HostFrame>(frame)
            .unwrap_err()
            .to_string();
        assert!(!err.contains("secret"), "never echoed: {err}");
    }

    // 1-to-1 pattern equivalence check against `valid_scope` for crafted boundary inputs.
    for candidate in [
        "",
        "a",
        "ab",
        "a:b",
        "a::b",
        "a:b:c",
        "a:_",
        "a:-",
        "a:0",
        "a_1:b-2:c_3",
        "a:",
        "a:b:",
        "a::",
        "a_:b",
        "1:2",
        ":b",
        "0:b",
        "_:b",
        "-:b",
        "A:b",
        "a:B",
        "a:b ",
        " a:b",
        "a:b\n",
        "a\nb:c",
        &format!("a:{}", "b".repeat(62)),
        &format!("a:{}", "b".repeat(63)),
    ] {
        let frame = base_hello(Some(json!([candidate])));
        let schema_ok = validator.is_valid(&frame);
        let serde_ok = serde_json::from_value::<HostFrame>(frame).is_ok();
        assert_eq!(
            schema_ok,
            goat2_contracts::valid_scope(candidate),
            "schema vs valid_scope mismatch for {candidate:?}"
        );
        assert_eq!(
            serde_ok,
            goat2_contracts::valid_scope(candidate),
            "serde vs valid_scope mismatch for {candidate:?}"
        );
    }
}

#[test]
fn phone_hello_push_round_trips_and_is_optional() {
    let mut value = json!({"type":"phone_hello","hello":{"protocolVersion":1,"minProtocolVersion":1,"capabilities":[],"hostVersion":"1"},"environmentId":"machine-a","label":"Machine A","phoneId":"cccccccccccccccccccccccccc"});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    value["push"] = json!({"baseUrl":"https://relay.example","accountId":"account"});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
}
