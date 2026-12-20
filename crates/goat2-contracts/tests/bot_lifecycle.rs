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

#[test]
fn bot_chat_tabs_max_headroom_stays_well_under_host_frame_budget() {
    use goat2_contracts::{
        BOT_CHAT_TABS_MAX, BotChatTab, BotFace, BotId, BotRole, ModelSelection, ProviderInstanceId,
        ThreadId, limits,
    };

    assert_eq!(BOT_CHAT_TABS_MAX, 512);
    let tabs: Vec<BotChatTab> = (0..BOT_CHAT_TABS_MAX)
        .map(|i| BotChatTab {
            thread_id: ThreadId::new(format!("thr_{i:032x}")),
            closed_at: Some("2026-12-20T07:00:00.000Z".into()),
        })
        .collect();
    let profile = BotProfile {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        bot_id: BotId::new("goat"),
        name: "GOAT".into(),
        purpose: "p".repeat(4000),
        face: BotFace {
            shape: "circle".into(),
            color: "#225588".into(),
            goat: true,
            image_url: None,
            image_crop: None,
        },
        role: BotRole::Main,
        session_thread_id: ThreadId::new("thr_main_000000000000000000000000"),
        default_model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-5".into(),
            options: None,
        },
        instructions: Some("i".repeat(limits::BOT_INSTRUCTIONS_MAX_CHARS)),
        archived_at: None,
        exclude_shared_memory: false,
        capabilities: None,
        trust_origin: Default::default(),
        tools: None,
        connectors: None,
        approved_fallbacks: Vec::new(),
        final_confirm: false,
        chat_tabs: tabs,
    };
    let bytes = serde_json::to_vec(&profile).unwrap();
    assert!(
        bytes.len() < 128 * 1024,
        "maximal BotProfile with {BOT_CHAT_TABS_MAX} closed tabs serialized to {} bytes",
        bytes.len()
    );
    assert!(bytes.len() * 64 < limits::HOST_FRAME_MAX_BYTES);
    let roundtripped: BotProfile = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(roundtripped, profile);
}

#[test]
fn closed_at_ordering_handles_rfc3339_precision_and_timezone_offsets() {
    use goat2_contracts::{
        BotChatTab, BotFace, BotId, BotRole, ModelSelection, ProviderInstanceId, ThreadId,
        bot::closed_at_order_key,
    };

    // Fractional precision: .500Z is AFTER seconds-only Z (whereas ASCII '.' < 'Z' fails).
    assert!(
        closed_at_order_key("2026-12-20T01:00:00Z")
            < closed_at_order_key("2026-12-20T01:00:00.500Z")
    );
    assert_eq!(
        closed_at_order_key("2026-12-20T01:00:00Z"),
        closed_at_order_key("2026-12-20T01:00:00.000Z")
    );
    // Timezone offset: 09:00+09:00 is 00:00Z, BEFORE 01:00Z.
    assert!(
        closed_at_order_key("2026-12-20T09:00:00+09:00")
            < closed_at_order_key("2026-12-20T01:00:00Z")
    );

    let profile = BotProfile {
        default_work_machine_id: None,
        fast_routing: None,
        cache_policy: None,
        runtime_mode: None,
        bot_id: BotId::new("goat"),
        name: "GOAT".into(),
        purpose: "Main".into(),
        face: BotFace {
            shape: "circle".into(),
            color: "#225588".into(),
            goat: true,
            image_url: None,
            image_crop: None,
        },
        role: BotRole::Main,
        session_thread_id: ThreadId::new("thr-main"),
        default_model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-5".into(),
            options: None,
        },
        instructions: None,
        archived_at: None,
        exclude_shared_memory: false,
        capabilities: None,
        trust_origin: Default::default(),
        tools: None,
        connectors: None,
        approved_fallbacks: Vec::new(),
        final_confirm: false,
        chat_tabs: vec![
            BotChatTab {
                thread_id: ThreadId::new("t-offset-early"),
                closed_at: Some("2026-12-20T09:00:00+09:00".into()), // 00:00:00Z
            },
            BotChatTab {
                thread_id: ThreadId::new("t-frac-latest"),
                closed_at: Some("2026-12-20T01:00:00.500Z".into()), // 01:00:00.500Z
            },
            BotChatTab {
                thread_id: ThreadId::new("t-whole-second"),
                closed_at: Some("2026-12-20T01:00:00Z".into()), // 01:00:00Z
            },
        ],
    };
    assert_eq!(
        profile.last_closed_chat(),
        Some(&ThreadId::new("t-frac-latest"))
    );
}
