//! Joining with a six-digit code without an account or relay (lane goat2_pen_connection_path_join slice 3, Part 10
//! #2b, Pen v1.10 code join): `code_join_start` / `code_join_finish` / `code_join_answer`, their results,
//! `host_status.codeJoin` and `host_status.codeJoins`.

use goat2_contracts::{
    ClientFrame, CodeJoinAnswer, CodeJoinAnswerState, CodeJoinOutcome, CodeJoinRequest,
    CodeJoinResult, CodeJoinStarted, CommandValue, HostFrame,
};
use serde_json::{Value, json};

fn validator_for<T: schemars::JsonSchema>() -> jsonschema::Validator {
    let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
    jsonschema::validator_for(&schema).unwrap()
}

#[test]
fn code_join_frames_are_closed_and_roundtrip() {
    let validator = validator_for::<ClientFrame>();
    for mut frame in [
        json!({"type": "code_join_start", "reqId": "r1", "clientRequestId": "c1", "address": "100.64.0.20"}),
        json!({"type": "code_join_start", "reqId": "r1", "clientRequestId": "c1", "address": "fd7a:115c:a1e0::20", "name": "office-mac"}),
        // Pen v1.18: a MagicDNS name and port; the host, not the wire, judges the address (code_join_address).
        json!({"type": "code_join_start", "reqId": "r1", "clientRequestId": "c1", "address": "studio.tail1234.ts.net:47021"}),
        json!({"type": "code_join_start", "reqId": "r1", "clientRequestId": "c1", "address": "user@evil.com:80/x y"}),
        json!({"type": "code_join_finish", "reqId": "r2", "clientRequestId": "c2", "joinId": "JJJJJJJJJJJJJJJJ", "confirm": false}),
        json!({"type": "code_join_answer", "reqId": "r3", "clientRequestId": "c3", "id": "A-_AAAAAAAAAAAAA", "accept": true}),
    ] {
        assert!(validator.is_valid(&frame), "schema rejected {frame}");
        let parsed: ClientFrame = serde_json::from_value(frame.clone()).expect("decode");
        assert!(parsed.client_request_id().is_some());
        assert_eq!(serde_json::to_value(&parsed).unwrap(), frame);
        frame["unknown_sentinel"] = json!(1);
        assert!(!validator.is_valid(&frame));
        assert_eq!(
            serde_json::from_value::<ClientFrame>(frame)
                .unwrap_err()
                .to_string(),
            "invalid client frame"
        );
    }
}

#[test]
fn bad_code_join_frames_are_refused() {
    // The longest address the host can take: a 253-byte name, its trailing dot and a five-digit port (260 bytes).
    let longest = format!("{}.ts.net.:47021", "a".repeat(246));
    assert_eq!(longest.len(), 260);
    let validator = validator_for::<ClientFrame>();
    let start = |address: &str| json!({"type": "code_join_start", "reqId": "r", "clientRequestId": "c", "address": address});
    assert!(serde_json::from_value::<ClientFrame>(start(&longest)).is_ok());
    assert!(validator.is_valid(&start(&longest)));
    // Schema and deserializer both count characters: 260 two-byte characters pass both, 261 neither.
    let wide = "é".repeat(260);
    assert!(serde_json::from_value::<ClientFrame>(start(&wide)).is_ok());
    assert!(validator.is_valid(&start(&wide)));
    let wider = "é".repeat(261);
    assert!(serde_json::from_value::<ClientFrame>(start(&wider)).is_err());
    assert!(!validator.is_valid(&start(&wider)));
    for address in [
        format!("a{longest}"),
        String::new(),
        "studio.tail1234.ts.net:1\n".into(),
        "a\u{0}b:1".into(),
        "a\u{85}:1".into(),
        "a\u{2028}:1".into(),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(start(&address)).is_err(),
            "took {address:?}"
        );
        assert!(
            !validator.is_valid(&start(&address)),
            "schema took {address:?}"
        );
    }
    for bad in [
        json!({"type": "code_join_start", "reqId": "r", "clientRequestId": "c", "address": "100.64.0.20", "name": "Office Mac"}),
        json!({"type": "code_join_start", "reqId": "r", "clientRequestId": "c", "address": "100.64.0.20", "name": "-x"}),
        json!({"type": "code_join_start", "reqId": "r", "clientRequestId": "c"}),
        json!({"type": "code_join_finish", "reqId": "r", "clientRequestId": "c", "joinId": "short", "confirm": true}),
        json!({"type": "code_join_finish", "reqId": "r", "clientRequestId": "c", "joinId": "JJJJJJJJJJJJJJJJ"}),
        json!({"type": "code_join_answer", "reqId": "r", "clientRequestId": "c", "id": "AAAAAAAAAAAAAAA=", "accept": true}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(bad.clone()).is_err(),
            "took {bad}"
        );
    }
}

#[test]
fn code_join_results_roundtrip_in_command_value() {
    let value = CommandValue {
        code_join_started: Some(Box::new(CodeJoinStarted {
            join_id: "JJJJJJJJJJJJJJJJ".into(),
            code: "042917".into(),
            node_id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
        })),
        code_join_result: Some(Box::new(CodeJoinResult {
            outcome: CodeJoinOutcome::Joined,
            machines: Some(2),
            message: None,
        })),
        code_join_answer: Some(Box::new(CodeJoinAnswer {
            id: "AAAAAAAAAAAAAAAA".into(),
            state: CodeJoinAnswerState::Accepted,
        })),
        ..CommandValue::default()
    };
    let wire = serde_json::to_value(&value).unwrap();
    assert_eq!(
        wire,
        json!({
            "codeJoinStarted": {"joinId": "JJJJJJJJJJJJJJJJ", "code": "042917", "nodeId": "aaaaaaaaaaaaaaaaaaaaaaaaaa"},
            "codeJoinResult": {"outcome": "joined", "machines": 2},
            "codeJoinAnswer": {"id": "AAAAAAAAAAAAAAAA", "state": "accepted"}
        })
    );
    assert_eq!(serde_json::from_value::<CommandValue>(wire).unwrap(), value);
    for outcome in ["declined", "expired", "cancelled", "failed"] {
        let r: CodeJoinResult = serde_json::from_value(json!({"outcome": outcome})).unwrap();
        assert_eq!(serde_json::to_value(r).unwrap()["outcome"], json!(outcome));
    }
    assert!(
        serde_json::from_value::<CodeJoinStarted>(
            json!({"joinId": "JJJJJJJJJJJJJJJJ", "code": "42917", "nodeId": "a"})
        )
        .is_err()
    );
}

fn request(id: &str) -> Value {
    json!({"id": id, "name": "office-mac", "code": "042917", "expiresAt": "2026-12-05T10:10:00Z", "confirmed": false})
}

#[test]
fn waiting_requests_are_bounded_and_checked() {
    let validator = validator_for::<CodeJoinRequest>();
    assert!(validator.is_valid(&request("AAAAAAAAAAAAAAAA")));
    let ok: CodeJoinRequest = serde_json::from_value(request("AAAAAAAAAAAAAAAA")).unwrap();
    assert_eq!(
        serde_json::to_value(&ok).unwrap(),
        request("AAAAAAAAAAAAAAAA")
    );
    for (field, bad) in [
        ("code", json!("04291")),
        ("code", json!("04291a")),
        ("expiresAt", json!("tomorrow")),
        ("name", json!("")),
        ("id", json!("A")),
    ] {
        let mut v = request("AAAAAAAAAAAAAAAA");
        v[field] = bad;
        assert!(
            serde_json::from_value::<CodeJoinRequest>(v.clone()).is_err(),
            "took {v}"
        );
        assert!(!validator.is_valid(&v), "schema took {v}");
    }
    let schema = serde_json::to_string(&schemars::schema_for!(HostFrame)).unwrap();
    assert!(schema.contains("\"codeJoin\"") && schema.contains("\"codeJoins\""));
}
