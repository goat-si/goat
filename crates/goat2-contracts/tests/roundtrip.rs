mod common;

use goat2_contracts::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::BTreeSet;

fn roundtrip<T: DeserializeOwned + Serialize>(value: Value) -> Result<Value, String> {
    let parsed: T = serde_json::from_value(value).map_err(|e| e.to_string())?;
    serde_json::to_value(parsed).map_err(|e| e.to_string())
}

fn decode(root: &str, value: Value) -> Result<Value, String> {
    match root {
        "log_line" => roundtrip::<LogLine>(value),
        "log_event" => roundtrip::<LogEvent>(value),
        "log_header" => roundtrip::<LogHeader>(value),
        "turn_item" => roundtrip::<TurnItem>(value),
        "turn_item_body" => roundtrip::<TurnItemBody>(value),
        "client_frame" => roundtrip::<ClientFrame>(value),
        "host_frame" => roundtrip::<HostFrame>(value),
        "provider_capabilities" => roundtrip::<ProviderCapabilities>(value),
        "thread_card" => roundtrip::<ThreadCard>(value),
        "card_file" => roundtrip::<CardFile>(value),
        "fold" => roundtrip::<Fold>(value),
        "bot_profile" => roundtrip::<BotProfile>(value),
        "channel_attention_event" => roundtrip::<ChannelAttentionEvent>(value),
        "decision_answer_input" => roundtrip::<DecisionAnswerInput>(value),
        "decision_escalate_input" => roundtrip::<DecisionEscalateInput>(value),
        "decision_item" => roundtrip::<DecisionItem>(value),
        "decision_request_input" => roundtrip::<DecisionRequestInput>(value),
        "provider_probe_result" => roundtrip::<ProviderProbeResult>(value),
        "server_provider_entry" => roundtrip::<ServerProviderEntry>(value),
        "goat_project_file" => roundtrip::<GoatProjectFile>(value),
        "projects_file" => roundtrip::<ProjectsFile>(value),
        "agent_cursor_snapshot" => roundtrip::<AgentCursorSnapshot>(value),
        "diff_scope" => roundtrip::<DiffScope>(value),
        "engine_diagnosis" => roundtrip::<EngineDiagnosis>(value),
        "provider_usage_snapshot" => roundtrip::<ProviderUsageSnapshot>(value),
        "pull_request_detail_tab" => roundtrip::<PullRequestDetailTab>(value),
        "pull_request_summary" => roundtrip::<PullRequestSummary>(value),
        "right_panel_kind" => roundtrip::<RightPanelKind>(value),
        "screen_run_result" => roundtrip::<ScreenRunResult>(value),
        "secret_request" => roundtrip::<SecretRequest>(value),
        "secret_request_answer_input" => roundtrip::<SecretRequestAnswerInput>(value),
        "secret_request_failure_reason" => roundtrip::<SecretRequestFailureReason>(value),
        "request_secret_input" => roundtrip::<RequestSecretInput>(value),
        "request_secret_result" => roundtrip::<RequestSecretResult>(value),
        _ => panic!("unknown root {root}"),
    }
}

fn schema(root: &str) -> Value {
    macro_rules! s {
        ($t:ty) => {
            codegen::schema_value::<$t>()
        };
    }
    match root {
        "log_line" => s!(LogLine),
        "log_event" => s!(LogEvent),
        "log_header" => s!(LogHeader),
        "turn_item" => s!(TurnItem),
        "turn_item_body" => s!(TurnItemBody),
        "client_frame" => s!(ClientFrame),
        "host_frame" => s!(HostFrame),
        "provider_capabilities" => s!(ProviderCapabilities),
        "thread_card" => s!(ThreadCard),
        "card_file" => s!(CardFile),
        "fold" => s!(Fold),
        "bot_profile" => s!(BotProfile),
        "channel_attention_event" => s!(ChannelAttentionEvent),
        "decision_answer_input" => s!(DecisionAnswerInput),
        "decision_escalate_input" => s!(DecisionEscalateInput),
        "decision_item" => s!(DecisionItem),
        "decision_request_input" => s!(DecisionRequestInput),
        "provider_probe_result" => s!(ProviderProbeResult),
        "server_provider_entry" => s!(ServerProviderEntry),
        "goat_project_file" => s!(GoatProjectFile),
        "projects_file" => s!(ProjectsFile),
        "agent_cursor_snapshot" => s!(AgentCursorSnapshot),
        "diff_scope" => s!(DiffScope),
        "engine_diagnosis" => s!(EngineDiagnosis),
        "provider_usage_snapshot" => s!(ProviderUsageSnapshot),
        "pull_request_detail_tab" => s!(PullRequestDetailTab),
        "pull_request_summary" => s!(PullRequestSummary),
        "right_panel_kind" => s!(RightPanelKind),
        "screen_run_result" => s!(ScreenRunResult),
        "secret_request" => s!(SecretRequest),
        "secret_request_answer_input" => s!(SecretRequestAnswerInput),
        "secret_request_failure_reason" => s!(SecretRequestFailureReason),
        "request_secret_input" => s!(RequestSecretInput),
        "request_secret_result" => s!(RequestSecretResult),
        _ => panic!("unknown root {root}"),
    }
}
fn validator(root: &str) -> jsonschema::Validator {
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .build(&schema(root))
        .expect("compile schema")
}

#[test]
fn request_secret_input_schema_and_serde_reject_the_same_inputs() {
    use serde_json::json;
    let schema = validator("request_secret_input");
    for bad in [
        json!({"reason": "r"}),
        json!({"label": " ", "reason": "r"}),
        json!({"label": "l", "reason": ""}),
        json!({"label": "l", "reason": "r", "placeholder": "  "}),
        json!({"label": "l", "reason": "r", "timeoutMs": 999}),
        json!({"label": "l", "reason": "r", "timeoutMs": 3_600_001}),
        json!({"label": "l", "reason": "r", "origin": "a".repeat(2049)}),
        json!({"label": "l", "reason": "r", "origin": " "}),
        json!({"label": "l", "reason": "r", "clientRequestId": "a".repeat(257)}),
        json!({"label": "l", "reason": "r", "kind": "future"}),
        json!({"label": "l", "reason": "r", "delivery": "env"}),
    ] {
        assert!(!schema.is_valid(&bad), "schema accepts {bad}");
        assert!(
            serde_json::from_value::<RequestSecretInput>(bad.clone()).is_err(),
            "serde accepts {bad}"
        );
    }
    for good in [
        json!({"label": "l", "reason": "r", "timeoutMs": 1000}),
        json!({"label": "l", "reason": "r", "timeoutMs": 3_600_000}),
        json!({"label": "l", "reason": "r", "origin": "a".repeat(2048),
            "clientRequestId": "a".repeat(256), "kind": "secret", "delivery": "secretRef"}),
        // Characters outside the BMP count once in the schema and in serde alike.
        json!({"label": "l", "reason": "r", "clientRequestId": "\u{1F600}".repeat(256)}),
        json!({"label": "l", "reason": "r", "origin": "\u{1F600}".repeat(2048)}),
    ] {
        assert!(schema.is_valid(&good), "schema rejects {good}");
        assert!(serde_json::from_value::<RequestSecretInput>(good).is_ok());
    }
    for bad in [
        json!({"label": "l", "reason": "r", "clientRequestId": "\u{1F600}".repeat(257)}),
        json!({"label": "l", "reason": "r", "origin": "\u{1F600}".repeat(2049)}),
    ] {
        assert!(!schema.is_valid(&bad), "schema accepts {bad}");
        assert!(serde_json::from_value::<RequestSecretInput>(bad).is_err());
    }
    // Padded input: the schema checks the untrimmed text, serde the trimmed one, so the schema is
    // the stricter side and never accepts what serde refuses.
    let padded =
        json!({"label": "l", "reason": "r", "clientRequestId": format!(" {} ", "a".repeat(256))});
    assert!(!schema.is_valid(&padded));
    assert!(serde_json::from_value::<RequestSecretInput>(padded).is_ok());
    // Numbers as an agent may spell them: raw JSON text, so 1e3 and 1000.0 stay floats.
    let raw = |ms: &str| -> serde_json::Value {
        serde_json::from_str(&format!(
            r#"{{"label": "l", "reason": "r", "timeoutMs": {ms}}}"#
        ))
        .unwrap()
    };
    for ms in ["1000.0", "1e3", "3.6e6", "600000.0"] {
        let value = raw(ms);
        assert!(schema.is_valid(&value), "schema rejects {ms}");
        let input: RequestSecretInput = serde_json::from_value(value).unwrap();
        assert!(input.timeout_ms.is_some(), "{ms}");
    }
    for ms in ["1000.5", "999.0", "3600001.0", "-1000", "1e300"] {
        let value = raw(ms);
        assert!(!schema.is_valid(&value), "schema accepts {ms}");
        assert!(
            serde_json::from_value::<RequestSecretInput>(value).is_err(),
            "serde accepts {ms}"
        );
    }
}

#[test]
fn canonical_and_derived_round_trip_and_validate() {
    let fixtures = common::fixtures();
    let roots: BTreeSet<_> = fixtures.iter().map(|f| f.root.as_str()).collect();
    assert_eq!(roots.len(), codegen::ROOTS.len());
    for fixture in fixtures {
        let label = format!("{}/{}", fixture.root, fixture.name);
        let result =
            decode(&fixture.root, fixture.value.clone()).unwrap_or_else(|e| panic!("{label}: {e}"));
        assert_eq!(result, fixture.value, "{label}");
        assert!(
            validator(&fixture.root).is_valid(&fixture.value),
            "{label}: {:?}",
            validator(&fixture.root)
                .iter_errors(&fixture.value)
                .collect::<Vec<_>>()
        );
    }
}

fn schema_tags(root: &str) -> BTreeSet<String> {
    schema(root)["oneOf"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            v["properties"]["type"]["const"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}
#[test]
fn inventory_covers_all_tags() {
    let fixtures = common::fixtures();
    for root in ["log_event", "turn_item_body", "client_frame", "host_frame"] {
        let actual: BTreeSet<_> = fixtures
            .iter()
            .filter(|f| f.root == root)
            .map(|f| f.value["type"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(actual, schema_tags(root), "{root}");
        if root == "log_event" {
            assert_eq!(
                actual,
                LogEvent::TYPE_TAGS.iter().map(|s| s.to_string()).collect()
            );
        }
    }
}

#[test]
fn normalize_reader_inputs() {
    for (path, text) in common::files("normalize") {
        let value: Value = serde_json::from_str(&text).unwrap();
        let root = value["root"].as_str().unwrap();
        assert!(validator(root).is_valid(&value["input"]), "{path}");
        assert_eq!(
            decode(root, value["input"].clone()).unwrap(),
            value["output"],
            "{path}"
        );
    }
}

#[test]
fn invalid_inputs_are_rejected() {
    for (path, text) in common::files("invalid") {
        let root = path.split('/').nth(1).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert!(!validator(root).is_valid(&value), "schema accepted {path}");
        assert!(decode(root, value).is_err(), "serde accepted {path}");
    }
}

#[test]
fn max_safe_integer_survives_wire_round_trip() {
    let mut value = common::fixtures()
        .into_iter()
        .find(|f| f.root == "log_line" && f.name == "run_started")
        .unwrap()
        .value;
    value["seq"] = limits::MAX_SAFE_WIRE_INTEGER.into();
    let line: LogLine = serde_json::from_value(value.clone()).unwrap();
    let serialized = serde_json::to_value(&line).unwrap();
    assert_eq!(serialized["seq"], serde_json::json!(9007199254740991_u64));
    assert!(validator("log_line").is_valid(&serialized));
    assert_eq!(serde_json::from_value::<LogLine>(serialized).unwrap(), line);
}

/// v1 limits a decision reason to 2000 UTF-16 code units (JavaScript `length`). Serde enforces
/// exactly that; JSON Schema `maxLength` counts code points, so the schema bound is the same for
/// BMP text and looser outside it.
#[test]
fn decision_reason_counts_utf16_units_like_v1() {
    let answer =
        |reason: String| serde_json::json!({"id": "decision:1", "optionId": "a", "reason": reason});
    let escalate = |reason: String| serde_json::json!({"id": "decision:1", "reason": reason});
    let emoji = |n: usize| "\u{1F600}".repeat(n);
    let bmp = |n: usize| "é".repeat(n);
    for (make, root) in [
        (&answer as &dyn Fn(String) -> Value, "decision_answer_input"),
        (&escalate, "decision_escalate_input"),
    ] {
        // At the limit: both accept.
        for reason in [emoji(1000), bmp(DECISION_REASON_MAX_UTF16)] {
            let value = make(reason);
            assert!(decode(root, value.clone()).is_ok(), "{root}");
            assert!(validator(root).is_valid(&value), "{root}");
        }
        // One BMP character over: both reject.
        let value = make(bmp(DECISION_REASON_MAX_UTF16 + 1));
        assert!(decode(root, value.clone()).is_err(), "{root}");
        assert!(!validator(root).is_valid(&value), "{root}");
        // 1001 emoji = 1001 code points but 2002 UTF-16 units: v1 and serde reject; the
        // code-point schema bound cannot see it.
        let value = make(emoji(1001));
        assert!(decode(root, value.clone()).is_err(), "{root}");
        assert!(validator(root).is_valid(&value), "{root}");
        // v1 trims before counting: padding around a reason at the limit is accepted and
        // removed (the untrimming schema sees 2002 characters).
        let padded = format!(" {}\u{3000}", bmp(DECISION_REASON_MAX_UTF16));
        let decoded = decode(root, make(padded)).unwrap();
        assert_eq!(
            decoded["reason"],
            Value::from(bmp(DECISION_REASON_MAX_UTF16)),
            "{root}"
        );
        assert!(
            decode(
                root,
                make(format!(" {} ", bmp(DECISION_REASON_MAX_UTF16 + 1)))
            )
            .is_err()
        );
    }
}

#[test]
fn bot_instructions_limit_agrees_in_serde_and_schema() {
    let mut value = common::fixtures()
        .into_iter()
        .find(|f| f.root == "bot_profile")
        .unwrap()
        .value;
    for (text, ok) in [
        ("\u{e9}".repeat(limits::BOT_INSTRUCTIONS_MAX_CHARS), true),
        ("a".repeat(limits::BOT_INSTRUCTIONS_MAX_CHARS + 1), false),
        (
            "\u{e9}".repeat(limits::BOT_INSTRUCTIONS_MAX_CHARS + 1),
            false,
        ),
    ] {
        value["instructions"] = serde_json::json!(text);
        assert_eq!(
            serde_json::from_value::<BotProfile>(value.clone()).is_ok(),
            ok
        );
        assert_eq!(validator("bot_profile").is_valid(&value), ok);
    }
}

#[test]
fn sign_in_urls_are_http_only_in_serde_and_schema() {
    let probe = common::fixtures()
        .into_iter()
        .find(|f| f.root == "provider_probe_result" && f.name == "registry_signin")
        .unwrap()
        .value;
    for (url, ok) in [
        ("https://auth.example.invalid/x", true),
        ("HTTP://auth.example.invalid/x", true),
        ("https://auth.example.invalid/a b", true),
        ("javascript:alert(1)", false),
        ("vscode://auth/cb", false),
        (" https://padded.invalid", false),
        ("https://padded.invalid ", false),
        ("https://padded.invalid\t", false),
        ("https://padded.invalid\n", false),
        ("https://padded.invalid\u{3000}", false),
        ("https://padded.invalid\u{feff}", false),
    ] {
        let mut value = probe.clone();
        value["auth"]["action"]["url"] = serde_json::json!(url);
        assert_eq!(
            serde_json::from_value::<ProviderProbeResult>(value.clone()).is_ok(),
            ok,
            "serde {url:?}"
        );
        assert_eq!(
            validator("provider_probe_result").is_valid(&value),
            ok,
            "schema {url:?}"
        );
    }
}

#[test]
fn required_nullable_keys_must_be_present() {
    let install = serde_json::json!({
        "driver": "codex", "operationId": null, "phase": "idle", "downloadedBytes": 0,
        "totalBytes": null, "version": null, "installedVersion": null, "canRemove": false,
        "message": null
    });
    assert!(serde_json::from_value::<ProviderInstallState>(install.clone()).is_ok());
    for key in [
        "operationId",
        "totalBytes",
        "version",
        "installedVersion",
        "message",
    ] {
        let mut missing = install.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            serde_json::from_value::<ProviderInstallState>(missing).is_err(),
            "{key} may not be omitted"
        );
    }
    let note = serde_json::json!({"index": 0, "date": null, "text": "x"});
    assert!(serde_json::from_value::<ChannelBotNote>(note.clone()).is_ok());
    let mut missing = note;
    missing.as_object_mut().unwrap().remove("date");
    assert!(serde_json::from_value::<ChannelBotNote>(missing).is_err());
}

#[test]
fn provider_auth_response_debug_redacts_secrets() {
    let secret = "sentinel-secret-325";
    for response in [
        serde_json::json!({"type":"credentials", "values":{"password":secret}}),
        serde_json::json!({"type":"terminal", "data":secret}),
    ] {
        let frame: ClientFrame = serde_json::from_value(serde_json::json!({
            "type":"provider_auth_respond", "reqId":"r", "clientRequestId":"c",
            "instanceId":"codex", "flowId":"flow", "interactionId":"i", "response":response
        }))
        .unwrap();
        assert!(!format!("{frame:?}").contains(secret));
        assert!(!format!("{frame:#?}").contains(secret));
    }
}

/// v1 trims credential field names (SetupOperationId) before use; two names that trim to the same
/// field are refused by serde (a JSON Schema cannot express this, so it is not an invalid fixture).
#[test]
fn credential_names_that_trim_to_one_field_are_refused() {
    let frame = |values: Value| {
        serde_json::json!({"type":"provider_auth_respond", "reqId":"r", "clientRequestId":"c",
            "instanceId":"codex", "flowId":"flow", "interactionId":"i",
            "response":{"type":"credentials", "values":values}})
    };
    let err = decode(
        "client_frame",
        frame(serde_json::json!({"apiKey":"a", " apiKey\t":"b"})),
    )
    .unwrap_err();
    assert!(err.contains("duplicate credential field name"), "{err}");
    let ok = decode(
        "client_frame",
        frame(serde_json::json!({" apiKey ":"a", "org":"b"})),
    )
    .unwrap();
    assert_eq!(
        ok["response"]["values"],
        serde_json::json!({"apiKey":"a", "org":"b"})
    );
}

/// Two environment entries naming the same variable (after trimming) are refused by serde (a
/// JSON Schema cannot express it); values and config paths never show in Debug.
#[test]
fn provider_instance_environment_is_unique_and_redacted() {
    let frame = |environment: Value| {
        serde_json::json!({"type":"set_provider_instance", "reqId":"r", "clientRequestId":"c",
            "instanceId":"codex", "driver":"codex", "enabled":true,
            "config":{"homePath":"/Users/SECRET_SENTINEL_path/.codex"}, "environment":environment})
    };
    let err = decode(
        "client_frame",
        frame(serde_json::json!([{"name":"KEY","value":"a"},{"name":" KEY ","value":null}])),
    )
    .unwrap_err();
    assert!(err.contains("duplicate environment variable name"), "{err}");
    let parsed: ClientFrame = serde_json::from_value(frame(
        serde_json::json!([{"name":"OPENAI_API_KEY","value":"SECRET_SENTINEL_env","sensitive":true}]),
    ))
    .unwrap();
    for text in [format!("{parsed:?}"), format!("{parsed:#?}")] {
        assert!(!text.contains("SECRET_SENTINEL"), "{text}");
        assert!(
            text.contains("OPENAI_API_KEY") && text.contains("homePath"),
            "{text}"
        );
    }
}

#[test]
fn auth_response_lengths_count_utf16() {
    let mut frame = serde_json::json!({"type":"provider_auth_respond", "reqId":"r", "clientRequestId":"c", "instanceId":"codex", "flowId":"flow", "interactionId":"i", "response":{"type":"terminal", "data":""}});
    for (count, valid) in [(2048, true), (2049, false)] {
        frame["response"]["data"] = "😀".repeat(count).into();
        assert_eq!(decode("client_frame", frame.clone()).is_ok(), valid);
    }
    frame["response"] =
        serde_json::json!({"type":"credentials", "values":{"key":"😀".repeat(8192)}});
    assert!(decode("client_frame", frame.clone()).is_ok());
    frame["response"]["values"]["key"] = "😀".repeat(8193).into();
    assert!(decode("client_frame", frame).is_err());
}

#[test]
fn client_command_future_enums_are_rejected() {
    let cases = [
        ("start_thread", "kind"),
        ("start_thread", "runtimeMode"),
        ("change_thread", "runtimeMode"),
        ("change_thread", "followUpMode"),
        ("resolve_request", "outcome"),
        ("send_input", "mode"),
        ("send_input", "attachments"),
    ];
    for (fixture, field) in cases {
        let path = format!(
            "{}/tests/fixtures/client_frame/{fixture}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let mut value: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        value[field] = if field == "attachments" {
            serde_json::json!([{ "type": "future", "id": "i", "name": "n", "mimeType": "text/plain", "sizeBytes": 1 }])
        } else {
            serde_json::json!("future")
        };
        assert!(
            decode("client_frame", value.clone()).is_err(),
            "serde accepted {fixture}.{field}"
        );
        assert!(
            !validator("client_frame").is_valid(&value),
            "schema accepted {fixture}.{field}"
        );
    }
}
