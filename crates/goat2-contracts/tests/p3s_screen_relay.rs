//! Live desktop screen relay wire contracts.
use goat2_contracts::subscribe::{ClientFrame, HostFrame};
use serde_json::json;

#[test]
fn relay_attach_redacts_and_validates() {
    let credential = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let value = json!({"type":"desktop_screen_attach","reqId":"r1","version":2,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":credential});
    let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&frame).unwrap(), value);
    assert!(!format!("{frame:?}").contains(credential));
    // Any version is read, so the host can answer version_unsupported; only 2 is written.
    let mut newer = value.clone();
    newer["version"] = json!(1);
    let parsed: ClientFrame = serde_json::from_value(newer).unwrap();
    assert!(serde_json::to_value(&parsed).is_err());
    let mut invalid = value;
    invalid.as_object_mut().unwrap().remove("relayCredential");
    assert!(serde_json::from_value::<ClientFrame>(invalid).is_err());
}

#[test]
fn unknown_op_is_preserved_and_bad_id_rejected() {
    let value = json!({"type":"screen_tab_request","browserPolicy":{"generation":1,"agentAccess":true,"blockedBrowserHosts":[]},"id":"0123456789abcdef0123456789abcdef.host0123456789abcdef-1:1","threadKey":"env:thread","budgetMs":5000,"deadlineAtMs":1800000000000u64,"request":{"op":"future","extra":true}});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(frame).unwrap(), value);
    let mut invalid = value;
    invalid["id"] = json!("bad");
    assert!(serde_json::from_value::<HostFrame>(invalid).is_err());
}

const ID: &str = "0123456789abcdef0123456789abcdef.host0123456789abcdef-1:7";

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
        let value = json!({"type":"screen_tab_request","browserPolicy":{"generation":1,"agentAccess":true,"blockedBrowserHosts":[]},"id":ID,"threadKey":"env-1:thread-1","budgetMs":5000,"deadlineAtMs":1800000000000u64,"request":request});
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
        let value = json!({"type":"screen_tab_request","browserPolicy":{"generation":1,"agentAccess":true,"blockedBrowserHosts":[]},"id":ID,"threadKey":"env-1:thread-1","budgetMs":5000,"deadlineAtMs":1800000000000u64,"request":request});
        assert!(serde_json::from_value::<HostFrame>(value).is_err());
    }
    for key in ["nocolon", ":thread", "env:", "env:thr ead"] {
        let value = json!({"type":"screen_tab_request","browserPolicy":{"generation":1,"agentAccess":true,"blockedBrowserHosts":[]},"id":ID,"threadKey":key,"budgetMs":5000,"deadlineAtMs":1800000000000u64,"request":{"op":"open","url":"u"}});
        assert!(serde_json::from_value::<HostFrame>(value).is_err(), "{key}");
    }
    for id in [
        "0123456789ABCDEF0123456789abcdef.host0123456789abcdef-1:1",
        "0123456789abcdef0123456789abcdef.client1:1",
        "0123456789abcdef0123456789abcdef.host0123456789abcdef-1:",
    ] {
        let value = json!({"type":"screen_tab_request","browserPolicy":{"generation":1,"agentAccess":true,"blockedBrowserHosts":[]},"id":id,"threadKey":"e:t","budgetMs":5000,"deadlineAtMs":1800000000000u64,"request":{"op":"open","url":"u"}});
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
        (json!({"kind":"refused","reason":"capture_timeout"}), true),
        (
            json!({"kind":"refused","reason":"capture_surface_unavailable"}),
            true,
        ),
        (json!({"kind":"refused","reason":"image_too_large"}), true),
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

/// A refusal says why in fixed words. Anything else a desktop sends there is refused.
#[test]
fn a_refusal_diagnostic_holds_only_known_words() {
    use goat2_contracts::screen_relay::ScreenTabOutcome;
    let refusal = |diagnostic: serde_json::Value| json!({"kind":"refused","reason":"redaction_refused","diagnostic":diagnostic});
    let words = json!({"rule":"mask_moved","category":"sensitive_field","phase":"verify","elementRole":"field","frameKind":"same_process"});
    let parsed: ScreenTabOutcome = serde_json::from_value(refusal(words.clone())).unwrap();
    assert!(parsed.nothing_sent());
    assert_eq!(
        serde_json::to_value(&parsed).unwrap(),
        refusal(words.clone())
    );
    for field in ["rule", "category", "phase", "elementRole", "frameKind"] {
        for word in ["the page said hunter2", "other"] {
            let mut unknown = words.clone();
            unknown[field] = json!(word);
            assert!(
                serde_json::from_value::<ScreenTabOutcome>(refusal(unknown)).is_err(),
                "{field}: {word}"
            );
        }
    }
    let mut extra = words;
    extra["text"] = json!("hunter2");
    assert!(serde_json::from_value::<ScreenTabOutcome>(refusal(extra)).is_err());
}

#[test]
fn tab_events_round_trip_and_stay_closed() {
    let value = json!({"type":"screen_tab_event","threadKey":"env-1:thread-1","tabRef":tab(),"kind":"state","controller":"agent","reset":"navigated","navPhase":"loaded","canGoBack":true,"canGoForward":false,"surfaceGeneration":4});
    let frame: ClientFrame = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(serde_json::to_value(&frame).unwrap(), value);
    let mut extra = value;
    extra["unexpected"] = json!("https://example.com/");
    assert!(
        serde_json::from_value::<ClientFrame>(extra).is_err(),
        "unrecognized fields are refused"
    );
}

#[test]
fn tab_event_metadata_is_optional_non_null_and_bounded() {
    let base = json!({"type":"screen_tab_event","threadKey":"env-1:thread-1","tabRef":tab(),"kind":"state","controller":"agent"});
    for field in ["title", "url"] {
        for bad in [json!(null), json!("x".repeat(4097))] {
            let mut value = base.clone();
            value[field] = bad;
            assert!(
                serde_json::from_value::<ClientFrame>(value).is_err(),
                "{field} must reject null and oversized values"
            );
        }
    }
}

#[test]
fn attach_refuses_bad_epoch_credential_and_extra_fields() {
    let good = json!({"type":"desktop_screen_attach","reqId":"r1","version":2,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":"A".repeat(43),"machine":"mac-studio"});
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
    let attach = json!({"type":"desktop_screen_attach","reqId":"r1","version":2,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":"A".repeat(43)});
    let request = |request: serde_json::Value, id: &str, key: &str| json!({"type":"screen_tab_request","browserPolicy":{"generation":1,"agentAccess":true,"blockedBrowserHosts":[]},"id":id,"threadKey":key,"budgetMs":5000,"deadlineAtMs":1800000000000u64,"request":request});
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
    let request = |r: serde_json::Value| json!({"type":"screen_tab_request","browserPolicy":{"generation":1,"agentAccess":true,"blockedBrowserHosts":[]},"id":ID,"threadKey":"e:t","budgetMs":5000,"deadlineAtMs":1800000000000u64,"request":r});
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
    let mut no_req = json!({"type":"desktop_screen_attach","version":2,"epoch":"0123456789abcdef0123456789abcdef","relayCredential":"A".repeat(43)});
    assert!(
        serde_json::from_value::<ClientFrame>(no_req.clone()).is_err(),
        "reqId is required"
    );
    no_req["reqId"] = json!("r");
    assert!(serde_json::from_value::<ClientFrame>(no_req).is_ok());
}

/// Stage 3 (budgetMs, seq bound, reserved nothingSent): a request carries the cell's remaining
/// budget; a request id's sequence has at most 15 digits (the desktop port's pattern); an outcome
/// of a newer kind can never claim nothing was sent.
#[test]
fn requests_carry_a_budget_ids_fit_the_port_and_newer_outcomes_never_say_nothing_sent() {
    let epoch = "0123456789abcdef0123456789abcdef";
    let frame = |id: String, budget: serde_json::Value| json!({"type":"screen_tab_request","browserPolicy":{"generation":1,"agentAccess":true,"blockedBrowserHosts":[]},"id":id,"threadKey":"e:t","budgetMs":budget,"deadlineAtMs":1800000000000u64,"request":{"op":"open","url":"http://x.test"}});
    let id15 = format!("{epoch}.host0123456789abcdef-1:{}", "9".repeat(15));
    let id16 = format!("{epoch}.host0123456789abcdef-1:{}", "9".repeat(16));
    let parsed: HostFrame = serde_json::from_value(frame(id15.clone(), json!(250))).unwrap();
    assert_eq!(serde_json::to_value(&parsed).unwrap()["budgetMs"], 250);
    assert!(serde_json::from_value::<HostFrame>(frame(id16, json!(250))).is_err());
    let mut missing = frame(id15, json!(1));
    missing.as_object_mut().unwrap().remove("budgetMs");
    assert!(serde_json::from_value::<HostFrame>(missing).is_err());
    // Round 1 P1 (df50d014): ids name the host start, so the pre-stage-3 form is refused, and
    // the absolute deadline is required beside the budget.
    let old_form = format!("{epoch}.host1:1");
    assert!(serde_json::from_value::<HostFrame>(frame(old_form, json!(250))).is_err());
    let mut no_deadline = frame(format!("{epoch}.host0123456789abcdef-1:1"), json!(250));
    no_deadline.as_object_mut().unwrap().remove("deadlineAtMs");
    assert!(serde_json::from_value::<HostFrame>(no_deadline).is_err());
    let reply = |outcome: serde_json::Value| json!({"type":"screen_tab_reply","id":format!("{epoch}.host0123456789abcdef-1:1"),"outcome":outcome});
    assert!(
        serde_json::from_value::<ClientFrame>(reply(json!({"kind":"future","detail":1}))).is_ok()
    );
    // Lane C P2 (df50d014): one invalid frame both serde and the generated schema refuse.
    let reserved = reply(json!({"kind":"future","nothingSent":true}));
    assert!(serde_json::from_value::<ClientFrame>(reserved.clone()).is_err());
    let client =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<ClientFrame>())
            .unwrap();
    assert!(!client.is_valid(&reserved));
    assert!(client.is_valid(&reply(json!({"kind":"future","detail":1}))));
    let expired: ClientFrame =
        serde_json::from_value(reply(json!({"kind":"refused","reason":"expired"}))).unwrap();
    assert_eq!(
        serde_json::to_value(&expired).unwrap()["outcome"]["reason"],
        "expired"
    );
}

/// Lane C (round 2): host_status says whether the host serves the relay; without it the frame
/// keeps today's bytes and reads back false, so a desktop never attaches to an older host.
#[test]
fn host_status_screen_relay_is_absent_only() {
    let without: HostFrame =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    let text = serde_json::to_string(&without).unwrap();
    assert!(
        !text.contains("screenRelay"),
        "neither screenRelay nor screenRelayReady when false"
    );
    let original: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/host_frame/host_status.json")).unwrap();
    assert_eq!(serde_json::to_value(&without).unwrap(), original);
    let with_text = include_str!("fixtures/host_frame/host_status_screen_relay.json");
    let with: HostFrame = serde_json::from_str(with_text).unwrap();
    let HostFrame::HostStatus {
        screen_relay,
        screen_relay_ready,
        ..
    } = &with
    else {
        panic!("host_status")
    };
    assert!(*screen_relay && *screen_relay_ready);
    assert_eq!(
        serde_json::to_value(&with).unwrap(),
        serde_json::from_str::<serde_json::Value>(with_text).unwrap()
    );
}

#[test]
fn screen_tab_cancel_round_trips_closed_and_matches_schema() {
    let value = json!({"type":"screen_tab_cancel","id":ID});
    let frame: HostFrame = serde_json::from_value(value.clone()).unwrap();
    let HostFrame::ScreenTabCancel { id } = &frame else {
        panic!("screen_tab_cancel parsed as {frame:?}")
    };
    assert_eq!(id.as_str(), ID);
    assert_eq!(serde_json::to_value(&frame).unwrap(), value);
    let schema =
        jsonschema::validator_for(&goat2_contracts::codegen::schema_value::<HostFrame>()).unwrap();
    assert!(schema.is_valid(&value));
    let mut extra = value.clone();
    extra["extra"] = json!(1);
    assert!(serde_json::from_value::<HostFrame>(extra.clone()).is_err());
    assert!(!schema.is_valid(&extra));
    let mut bad = value;
    bad["id"] = json!("bad");
    assert!(serde_json::from_value::<HostFrame>(bad).is_err());
}
