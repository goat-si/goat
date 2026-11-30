//! Live desktop screen relay wire contracts.
use goat2_contracts::subscribe::{ClientFrame, HostFrame};
use serde_json::json;

#[test]
fn relay_attach_redacts_and_validates() {
    let credential = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let value = json!({"type":"desktop_screen_attach","reqId":"r1","version":1,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":credential});
    let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&frame).unwrap(), value);
    assert!(!format!("{frame:?}").contains(credential));
    // Any version is read, so the host can answer version_unsupported; only 1 is written.
    let mut newer = value.clone();
    newer["version"] = json!(2);
    let parsed: ClientFrame = serde_json::from_value(newer).unwrap();
    assert!(serde_json::to_value(&parsed).is_err());
    let mut invalid = value;
    invalid.as_object_mut().unwrap().remove("relayCredential");
    assert!(serde_json::from_value::<ClientFrame>(invalid).is_err());
}

#[test]
fn unknown_op_is_preserved_and_bad_id_rejected() {
    let value = json!({"type":"screen_tab_request","id":"0123456789abcdef0123456789abcdef.host1:1","threadKey":"env:thread","request":{"op":"future","extra":true}});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    let mut invalid = value;
    invalid["id"] = json!("bad");
    assert!(serde_json::from_value::<HostFrame>(invalid).is_err());
}

const ID: &str = "0123456789abcdef0123456789abcdef.host1:7";

fn tab() -> serde_json::Value {
    json!({"threadId":"thread-1","tabId":"tab-9","generation":3})
}

#[test]
fn typed_requests_round_trip_and_known_ops_stay_closed() {
    for request in [
        json!({"op":"open","url":"https://example.com/"}),
        json!({"op":"close","tabRef":tab()}),
        json!({"op":"navigate","tabRef":tab(),"url":"https://example.com/a"}),
        json!({"op":"history","tabRef":tab(),"direction":"back"}),
        json!({"op":"observe","tabRef":tab(),"limits":{"elements":100,"totalChars":5000}}),
        json!({"op":"logs","tabRef":tab(),"since":12}),
        json!({"op":"receipt","requestId":ID}),
    ] {
        let value = json!({"type":"screen_tab_request","id":ID,"threadKey":"env-1:thread-1","request":request});
        let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&frame).unwrap(), value);
    }
    // A known op with an extra field, or a bad field, is refused rather than read as Unknown.
    for request in [
        json!({"op":"open","url":"https://example.com/","extra":1}),
        json!({"op":"history","tabRef":tab(),"direction":"sideways"}),
        json!({"op":"open","url":"x".repeat(8193)}),
        json!({"op":"close","tabRef":{"threadId":"t","tabId":"a","generation":9007199254740992u64}}),
    ] {
        let value = json!({"type":"screen_tab_request","id":ID,"threadKey":"env-1:thread-1","request":request});
        assert!(serde_json::from_value::<HostFrame>(value).is_err());
    }
    for key in ["nocolon", ":thread", "env:", "env:thr ead"] {
        let value = json!({"type":"screen_tab_request","id":ID,"threadKey":key,"request":{"op":"open","url":"u"}});
        assert!(serde_json::from_value::<HostFrame>(value).is_err(), "{key}");
    }
    for id in [
        "0123456789ABCDEF0123456789abcdef.host1:1",
        "0123456789abcdef0123456789abcdef.client1:1",
        "0123456789abcdef0123456789abcdef.host1:",
    ] {
        let value = json!({"type":"screen_tab_request","id":id,"threadKey":"e:t","request":{"op":"open","url":"u"}});
        assert!(serde_json::from_value::<HostFrame>(value).is_err(), "{id}");
    }
}

#[test]
fn reply_outcomes_and_their_effects() {
    use goat2_contracts::screen_relay::ScreenTabOutcome;
    let cases = [
        (
            json!({"kind":"ok","tabRef":tab(),"truncated":false,"receipt":{"kind":"dispatched","requestId":ID}}),
            false,
        ),
        (
            json!({"kind":"ok","value":{"elements":[]},"truncated":true}),
            false,
        ),
        (json!({"kind":"refused","reason":"tab_limit"}), true),
        (json!({"kind":"refused","reason":"some_newer_reason"}), true),
        (json!({"kind":"unknown","reason":"lost_channel"}), false),
        (json!({"kind":"partially_done","detail":1}), false),
    ];
    for (outcome, nothing_sent) in cases {
        let value = json!({"type":"screen_tab_reply","id":ID,"outcome":outcome});
        let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(&frame).unwrap(), value);
        let parsed: ScreenTabOutcome = serde_json::from_value(value["outcome"].clone()).unwrap();
        assert_eq!(parsed.nothing_sent(), nothing_sent, "{value}");
    }
    let big = "x".repeat(goat2_contracts::screen_relay::SCREEN_RELAY_VALUE_MAX_BYTES);
    let value = json!({"type":"screen_tab_reply","id":ID,"outcome":{"kind":"ok","value":big,"truncated":false}});
    assert!(
        serde_json::from_value::<ClientFrame>(value).is_err(),
        "oversized value refused"
    );
    let value = json!({"type":"screen_tab_reply","id":ID,"outcome":{"kind":"ok","truncated":false},"extra":1});
    assert!(serde_json::from_value::<ClientFrame>(value).is_err());
}

#[test]
fn tab_events_round_trip_and_stay_closed() {
    let value = json!({"type":"screen_tab_event","threadKey":"env-1:thread-1","tabRef":tab(),"kind":"state","controller":"agent","reset":"navigated","navPhase":"loaded","canGoBack":true,"canGoForward":false,"surfaceGeneration":4});
    let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&frame).unwrap(), value);
    let mut extra = value;
    extra["url"] = json!("https://example.com/");
    assert!(
        serde_json::from_value::<ClientFrame>(extra).is_err(),
        "no url or title in events"
    );
}

#[test]
fn attach_refuses_bad_epoch_credential_and_extra_fields() {
    let good = json!({"type":"desktop_screen_attach","reqId":"r1","version":1,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":"A".repeat(43),"machine":"mac-studio"});
    assert!(serde_json::from_value::<ClientFrame>(good.clone()).is_ok());
    for (field, bad) in [
        ("epoch", json!("0123")),
        ("relayCredential", json!("A".repeat(42))),
        ("relayCredential", json!(format!("{}+", "A".repeat(42)))),
        ("version", json!(-1)),
        ("reqId", json!("")),
        ("machine", json!(null)),
        ("extra", json!(true)),
    ] {
        let mut value = good.clone();
        value[field] = bad;
        let error = serde_json::from_value::<ClientFrame>(value)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("AAAA"), "errors never quote input: {error}");
    }
}

#[test]
fn serde_and_schema_agree_on_every_expressible_bound() {
    let client =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>())
            .unwrap();
    let host =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    let attach = json!({"type":"desktop_screen_attach","reqId":"r1","version":1,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":"A".repeat(43)});
    let request = |request: serde_json::Value, id: &str, key: &str| json!({"type":"screen_tab_request","id":id,"threadKey":key,"request":request});
    let open = json!({"op":"open","url":"https://example.com/"});
    let valid_client = [
        attach.clone(),
        json!({"type":"screen_tab_reply","id":ID,"outcome":{"kind":"refused","reason":"tab_limit"}}),
        json!({"type":"screen_tab_reply","id":ID,"outcome":{"kind":"newer","x":1}}),
    ];
    for value in &valid_client {
        assert!(
            serde_json::from_value::<ClientFrame>(value.clone()).is_ok(),
            "{value}"
        );
        assert!(client.is_valid(value), "schema refused {value}");
    }
    let mut invalid_client = Vec::new();
    for (field, bad) in [
        ("epoch", json!("0123")),
        ("relayCredential", json!("A".repeat(44))),
        ("version", json!(256)),
        ("reqId", json!("")),
        ("machine", json!(null)),
        ("extra", json!(1)),
    ] {
        let mut value = attach.clone();
        value[field] = bad;
        invalid_client.push(value);
    }
    let mut missing = attach.clone();
    missing.as_object_mut().unwrap().remove("relayCredential");
    invalid_client.push(missing);
    invalid_client.push(json!({"type":"screen_tab_reply","id":"bad","outcome":{"kind":"unknown","reason":"lost_channel"}}));
    invalid_client.push(json!({"type":"screen_tab_reply","id":ID,"outcome":{"kind":"ok","truncated":false,"extra":1}}));
    for value in &invalid_client {
        assert!(
            serde_json::from_value::<ClientFrame>(value.clone()).is_err(),
            "{value}"
        );
        assert!(!client.is_valid(value), "schema accepted {value}");
    }
    let valid_host = [
        request(open.clone(), ID, "env-1:thread-1"),
        request(json!({"op":"future","x":1}), ID, "e:t"),
    ];
    for value in &valid_host {
        assert!(
            serde_json::from_value::<HostFrame>(value.clone()).is_ok(),
            "{value}"
        );
        assert!(host.is_valid(value), "schema refused {value}");
    }
    let invalid_host = [
        request(open.clone(), "bad", "e:t"),
        request(open.clone(), ID, "nocolon"),
        request(open.clone(), ID, "e:t t"),
        request(json!({"op":"open","url":"x".repeat(8193)}), ID, "e:t"),
        request(json!({"op":"open","url":"u","extra":1}), ID, "e:t"),
        request(
            json!({"op":"history","tabRef":tab(),"direction":"up"}),
            ID,
            "e:t",
        ),
        request(
            json!({"op":"close","tabRef":{"threadId":"t","tabId":"a","generation":9007199254740992u64}}),
            ID,
            "e:t",
        ),
    ];
    for value in &invalid_host {
        assert!(
            serde_json::from_value::<HostFrame>(value.clone()).is_err(),
            "{value}"
        );
        assert!(!host.is_valid(value), "schema accepted {value}");
    }
    // Documented residual (PROVENANCE): JSON Schema cannot count serialized bytes, so only
    // serde refuses an oversized reply value; the schema is the looser side.
    let big = json!({"type":"screen_tab_reply","id":ID,"outcome":{"kind":"ok","value":"x".repeat(goat2_contracts::screen_relay::SCREEN_RELAY_VALUE_MAX_BYTES),"truncated":true}});
    assert!(serde_json::from_value::<ClientFrame>(big.clone()).is_err());
    assert!(client.is_valid(&big));
}

#[test]
fn optional_fields_are_absent_only() {
    let event = json!({"type":"screen_tab_event","threadKey":"e:t","tabRef":tab(),"kind":"state"});
    assert!(serde_json::from_value::<ClientFrame>(event.clone()).is_ok());
    for field in [
        "controller",
        "reset",
        "navPhase",
        "canGoBack",
        "canGoForward",
        "surfaceGeneration",
    ] {
        let mut value = event.clone();
        value[field] = serde_json::Value::Null;
        assert!(
            serde_json::from_value::<ClientFrame>(value).is_err(),
            "{field}: null"
        );
    }
    let reply =
        |outcome: serde_json::Value| json!({"type":"screen_tab_reply","id":ID,"outcome":outcome});
    for outcome in [
        json!({"kind":"ok","truncated":false,"tabRef":null}),
        json!({"kind":"ok","truncated":false,"value":null}),
        json!({"kind":"refused","reason":"tab_limit","receipt":null}),
    ] {
        assert!(
            serde_json::from_value::<ClientFrame>(reply(outcome.clone())).is_err(),
            "{outcome}"
        );
    }
    let request = |r: serde_json::Value| json!({"type":"screen_tab_request","id":ID,"threadKey":"e:t","request":r});
    for r in [
        json!({"op":"observe","tabRef":tab(),"limits":null}),
        json!({"op":"observe","tabRef":tab(),"limits":{"elements":null}}),
        json!({"op":"logs","tabRef":tab(),"since":null}),
    ] {
        assert!(
            serde_json::from_value::<HostFrame>(request(r.clone())).is_err(),
            "{r}"
        );
    }
    let mut no_req = json!({"type":"desktop_screen_attach","version":1,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":"A".repeat(43)});
    assert!(
        serde_json::from_value::<ClientFrame>(no_req.clone()).is_err(),
        "reqId is required"
    );
    no_req["reqId"] = json!("r");
    assert!(serde_json::from_value::<ClientFrame>(no_req).is_ok());
}
