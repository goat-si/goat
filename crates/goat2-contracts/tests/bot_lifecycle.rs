use goat2_contracts::{BotProfile, ClientFrame, codegen};
use serde_json::{Value, json};

fn lifecycle_frames() -> Vec<Value> {
    vec![
        json!({"type": "archive_bot", "reqId": "r-1", "clientRequestId": "c-1", "botId": "bot-1"}),
        json!({"type": "restore_bot", "reqId": "r-2", "clientRequestId": "c-2", "botId": "bot-1"}),
        json!({"type": "delete_bot", "reqId": "r-3", "clientRequestId": "c-3", "botId": "bot-1"}),
    ]
}

#[test]
fn bot_lifecycle_frames_round_trip_and_extract_client_request_id() {
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema)
        .expect("compile ClientFrame schema");

    for input in lifecycle_frames() {
        assert!(validator.is_valid(&input), "schema rejected {input}");
        let parsed: ClientFrame = serde_json::from_value(input.clone()).expect("decode frame");
        assert_eq!(
            parsed.client_request_id(),
            input["clientRequestId"].as_str(),
            "client_request_id mismatch for {input}"
        );
        let encoded = serde_json::to_value(&parsed).expect("encode frame");
        assert_eq!(encoded, input);
    }
}

#[test]
fn bot_lifecycle_frames_are_closed_and_do_not_echo_unknown_fields() {
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema)
        .expect("compile ClientFrame schema");

    for mut frame in lifecycle_frames() {
        frame["extraField"] = json!("PRIVATE_SENTINEL_VALUE");
        let err = serde_json::from_value::<ClientFrame>(frame.clone())
            .unwrap_err()
            .to_string();
        assert_eq!(err, "invalid client frame");
        assert!(!err.contains("PRIVATE_SENTINEL_VALUE"));
        assert!(!validator.is_valid(&frame), "schema accepted extra field");
    }
}

#[test]
fn bot_lifecycle_frames_reject_empty_and_overlong_request_ids() {
    let schema = codegen::schema_value::<ClientFrame>();
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema)
        .expect("compile ClientFrame schema");

    let overlong = "a".repeat(257);
    for frame in lifecycle_frames() {
        for field in ["reqId", "clientRequestId"] {
            for bad_id in ["", overlong.as_str()] {
                let mut invalid = frame.clone();
                invalid[field] = json!(bad_id);
                assert!(
                    serde_json::from_value::<ClientFrame>(invalid.clone()).is_err(),
                    "serde accepted invalid {field} on {frame}"
                );
                assert!(
                    !validator.is_valid(&invalid),
                    "schema accepted invalid {field} on {frame}"
                );
            }
        }
    }
}

#[test]
fn bot_profile_archived_at_is_optional_and_backward_compatible() {
    let schema = codegen::schema_value::<BotProfile>();
    let validator = jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema)
        .expect("compile BotProfile schema");

    let active_json = json!({
        "botId": "bot-member-1",
        "name": "Reviewer",
        "purpose": "Reviews changes",
        "face": { "shape": "circle", "color": "#112233", "goat": false },
        "role": "member",
        "sessionThreadId": "thr-1",
        "defaultModelSelection": { "instanceId": "codex", "model": "gpt-5" }
    });
    assert!(validator.is_valid(&active_json));
    let active: BotProfile = serde_json::from_value(active_json.clone()).expect("decode active");
    assert_eq!(active.archived_at, None);
    let reencoded = serde_json::to_value(&active).expect("encode active");
    assert_eq!(reencoded, active_json);
    assert!(reencoded.get("archivedAt").is_none());

    let mut archived_json = active_json;
    archived_json["archivedAt"] = json!("2026-12-01T15:30:00Z");
    assert!(validator.is_valid(&archived_json));
    let archived: BotProfile =
        serde_json::from_value(archived_json.clone()).expect("decode archived");
    assert_eq!(
        archived.archived_at.as_deref(),
        Some("2026-12-01T15:30:00Z")
    );
    assert_eq!(
        serde_json::to_value(&archived).expect("encode archived"),
        archived_json
    );
}

#[test]
fn generated_typescript_includes_bot_lifecycle_contracts() {
    let files = codegen::render_typescript().expect("render typescript");
    let bot_ts = &files["packages/contracts-rs/src/generated/BotProfile.ts"];
    assert!(
        bot_ts.contains("archivedAt?: string"),
        "BotProfile.ts missing optional archivedAt: {bot_ts}"
    );
    let client_ts = &files["packages/contracts-rs/src/generated/ClientFrame.ts"];
    for tag in ["\"archive_bot\"", "\"restore_bot\"", "\"delete_bot\""] {
        assert!(client_ts.contains(tag), "ClientFrame.ts missing {tag}");
    }
}
