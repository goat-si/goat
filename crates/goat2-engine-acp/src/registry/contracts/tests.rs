use super::*;
use serde_json::{Value, json};

/// Round 7 part 7.1: an oversized header value or base URL is reported by its length, never
/// quoted (headers are write-only credentials; a base URL may carry a token).
#[test]
fn oversized_provider_secrets_are_not_quoted() {
    let secret = "tok-".to_owned() + &"s".repeat(9_000);
    let input = json!({"instanceId": "i", "projectId": "p", "providerId": "x",
        "apiType": "openai", "baseUrl": "https://a.example", "headers": {"Authorization": secret}});
    let error = decode::<AcpRegistrySetProviderInput>(input).unwrap_err();
    assert!(!error.message.contains("tok-"), "{}", error.message);
    let url = format!("https://a.example/?key=tok-{}", "u".repeat(3_000));
    let input = json!({"instanceId": "i", "projectId": "p", "providerId": "x",
        "apiType": "openai", "baseUrl": url});
    let error = decode::<AcpRegistrySetProviderInput>(input).unwrap_err();
    assert!(!error.message.contains("tok-"), "{}", error.message);
}

#[test]
fn search_input_trims_and_bounds_limit() {
    let input: AcpRegistrySearchInput = decode(json!({"query": "  devin  ", "limit": 3})).unwrap();
    assert_eq!(input.query, "devin");
    assert_eq!(input.limit(), Some(3));
    let long = "x".repeat(121);
    assert_eq!(
        decode::<AcpRegistrySearchInput>(json!({"query": long}))
            .unwrap_err()
            .path,
        ["query"]
    );
    for (limit, message) in [
        (json!(0), "Expected a value between 1 and 512, got 0"),
        (json!(513), "Expected a value between 1 and 512, got 513"),
        (json!(1.5), "Expected an integer, got 1.5"),
    ] {
        let e = decode::<AcpRegistrySearchInput>(json!({"query": "", "limit": limit})).unwrap_err();
        assert_eq!(e.message, message);
        assert_eq!(e.path, ["limit"]);
    }
}

#[test]
fn agent_and_instance_ids_follow_v1_patterns() {
    let ok: AcpRegistryPrepareInput = decode(json!({"agentId": " devin "})).unwrap();
    assert_eq!(ok.agent_id, "devin");
    let e = decode::<AcpRegistryPrepareInput>(json!({"agentId": "Devin"})).unwrap_err();
    assert_eq!(
        e.to_string(),
        "Expected a string matching the RegExp ^[a-z0-9][a-z0-9._-]*$, got \"Devin\"\n  at [\"agentId\"]"
    );
    assert_eq!(
        decode::<AcpRegistryPrepareInput>(json!({"agentId": "  "}))
            .unwrap_err()
            .message,
        "Expected a non-blank string, got \"\""
    );
    assert!(decode::<AcpRegistryLogoutInput>(json!({"instanceId": "acp-devin_1"})).is_ok());
    assert!(decode::<AcpRegistryLogoutInput>(json!({"instanceId": "1acp"})).is_err());
    assert!(decode::<AcpRegistryLogoutInput>(json!({"instanceId": "a".repeat(65)})).is_err());
}

#[test]
fn continuation_and_session_rules() {
    let base = json!({"instanceId": "acp", "projectId": "p"});
    let mut short = base.clone();
    short["continuation"] = json!("abc");
    assert_eq!(
        decode::<AcpRegistryListSessionsInput>(short)
            .unwrap_err()
            .message,
        "Expected a value with a length of at least 16, got \"abc\""
    );
    let mut bad = base.clone();
    bad["continuation"] = json!("abcdefghijklmnop!");
    assert!(decode::<AcpRegistryListSessionsInput>(bad).is_err());
    let mut good = base;
    good["continuation"] = json!("abcdefghijklmnop");
    assert!(decode::<AcpRegistryListSessionsInput>(good).is_ok());
    let dirs: Vec<String> = (0..33).map(|i| format!("/d{i}")).collect();
    let session = json!({"sessionId": "s", "cwd": "/w", "additionalDirectories": dirs, "title": null, "updatedAt": null, "importedThreadId": null});
    assert_eq!(
        decode::<AcpRegistrySession>(session).unwrap_err().path,
        ["additionalDirectories"]
    );
}

#[test]
fn session_paths_preserve_literal_edge_whitespace() {
    let session: AcpRegistrySession = decode(json!({
        "sessionId": "s",
        "cwd": " /tmp/ leading-and-trailing ",
        "additionalDirectories": [" /tmp/extra "],
        "title": null,
        "updatedAt": null,
        "importedThreadId": null
    }))
    .expect("edge whitespace paths must decode");
    assert_eq!(session.cwd, " /tmp/ leading-and-trailing ");
    assert_eq!(session.additional_directories, vec![" /tmp/extra "]);
    // Blank-only paths remain rejected.
    assert!(
        decode::<AcpRegistrySession>(json!({
            "sessionId": "s",
            "cwd": "   ",
            "additionalDirectories": [],
            "title": null,
            "updatedAt": null,
            "importedThreadId": null
        }))
        .is_err()
    );
}

#[test]
fn import_title_distinguishes_absent_and_null() {
    let absent: AcpRegistryImportSessionInput =
        decode(json!({"instanceId": "a", "projectId": "p", "sessionId": "s"})).unwrap();
    assert_eq!(absent.title, None);
    let null: AcpRegistryImportSessionInput =
        decode(json!({"instanceId": "a", "projectId": "p", "sessionId": "s", "title": null}))
            .unwrap();
    assert_eq!(null.title, Some(None));
    assert!(
        decode::<AcpRegistryImportSessionInput>(
            json!({"instanceId": "a", "projectId": "p", "sessionId": "s", "title": " "})
        )
        .is_err()
    );
}

#[test]
fn set_provider_headers_are_bounded_and_hidden_from_debug() {
    let input: AcpRegistrySetProviderInput = decode(json!({
        "instanceId": "a", "projectId": "p", "providerId": "openai", "apiType": "openai",
        "baseUrl": "https://api.example.test", "headers": {" Authorization ": "secret-token"}
    }))
    .unwrap();
    assert!(
        input
            .headers
            .as_ref()
            .unwrap()
            .contains_key("Authorization")
    );
    assert!(!format!("{input:?}").contains("secret-token"));
    let e = decode::<AcpRegistrySetProviderInput>(json!({
        "instanceId": "a", "projectId": "p", "providerId": "x", "apiType": "y",
        "baseUrl": "https://x.test", "headers": {"k": "v".repeat(8_193)}
    }))
    .unwrap_err();
    assert_eq!(e.path, ["headers", "k"]);
}

#[test]
fn probe_result_defaults_session_management_and_checks_lists() {
    let result: AcpRegistryProbeResult = decode(json!({
        "instanceId": "acp", "ready": true, "icon": null, "authMethods": [],
        "models": [{"id": " m ", "name": "M", "description": null, "reasoningEffort": null}],
        "currentModelId": null, "configOptions": []
    }))
    .unwrap();
    assert_eq!(
        result.session_management,
        AcpRegistrySessionManagement::default()
    );
    assert_eq!(result.models[0].id, "m");
    assert_eq!(result.models[0].reasoning_effort, Some(None));
    assert!(
        decode::<AcpRegistryProbeResult>(json!({
            "instanceId": "acp", "ready": false, "icon": null, "authMethods": [],
            "models": [], "currentModelId": null, "configOptions": []
        }))
        .is_err()
    );
    let method = json!({"id": "a", "name": "A", "description": null, "type": "env_var", "envVarNames": vec!["K"; 17]});
    assert_eq!(
        decode::<AcpRegistryProbeAuthMethod>(method)
            .unwrap_err()
            .path,
        ["envVarNames"]
    );
}

#[test]
fn error_reasons_round_trip_v1_names() {
    let e: AcpRegistryOperationError = decode(json!({
        "_tag": "AcpRegistryOperationError", "reason": "checksum_mismatch", "message": "m"
    }))
    .unwrap();
    assert_eq!(e.reason.as_str(), "checksum_mismatch");
    assert_eq!(
        serde_json::to_value(&e).unwrap()["_tag"],
        "AcpRegistryOperationError"
    );
    assert_eq!(
        serde_json::to_value(AcpRegistryOperationErrorReason::UnsupportedPlatform).unwrap(),
        "unsupported_platform"
    );
}

#[test]
fn option_descriptors_trim_and_reject_blank() {
    let mut d: ProviderOptionDescriptor = serde_json::from_value(json!({
        "type": "select", "id": " effort ", "label": "Reasoning",
        "options": [{"id": "high", "label": "High", "isDefault": true}], "role": "reasoning"
    }))
    .unwrap();
    d.normalize().unwrap();
    assert!(matches!(&d, ProviderOptionDescriptor::Select { id, .. } if id == "effort"));
    let mut bad: ProviderOptionDescriptor = serde_json::from_value(json!({
        "type": "boolean", "id": "x", "label": " "
    }))
    .unwrap();
    assert_eq!(bad.normalize().unwrap_err().path, ["label"]);
}

/// v1 acpRegistry.ts:63-72,163-167 and model.ts:10-44: a `Schema.NullOr` field is required
/// (null is its empty value, a missing key is an error); an `optionalKey`/`optional` field may
/// be missing but is never null (final review finding 14).
#[test]
fn missing_null_and_value_are_distinct() {
    let agent = json!({
        "id": "a", "name": "A", "version": "1", "description": "", "authors": [],
        "license": null, "website": null, "repository": null, "icon": null,
        "distribution": "npx", "integrity": "registry"
    });
    assert!(decode::<AcpRegistrySearchAgent>(agent.clone()).is_ok());
    for key in ["license", "website", "repository", "icon"] {
        let mut missing = agent.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            decode::<AcpRegistrySearchAgent>(missing).is_err(),
            "missing {key}"
        );
    }
    let sessions = json!({"instanceId": "acp", "projectId": "p"});
    assert!(decode::<AcpRegistryListSessionsInput>(sessions.clone()).is_ok());
    for key in ["cursor", "continuation"] {
        let mut null = sessions.clone();
        null[key] = Value::Null;
        assert!(
            decode::<AcpRegistryListSessionsInput>(null).is_err(),
            "null {key}"
        );
    }
    assert!(decode::<AcpRegistrySearchInput>(json!({"query": "", "limit": null})).is_err());
    let probe = json!({
        "instanceId": "acp", "ready": true, "icon": null, "authMethods": [],
        "models": [], "currentModelId": null, "configOptions": []
    });
    assert!(decode::<AcpRegistryProbeResult>(probe.clone()).is_ok());
    for key in ["icon", "currentModelId"] {
        let mut missing = probe.clone();
        missing.as_object_mut().unwrap().remove(key);
        assert!(
            decode::<AcpRegistryProbeResult>(missing).is_err(),
            "missing {key}"
        );
    }
    for key in ["agentVersion", "modelOptionIds"] {
        let mut null = probe.clone();
        null[key] = Value::Null;
        assert!(
            decode::<AcpRegistryProbeResult>(null).is_err(),
            "null {key}"
        );
    }
    let method = json!({"id": "a", "name": "A", "type": "agent"});
    assert!(decode::<AcpRegistryProbeAuthMethod>(method).is_err());
    assert!(
        serde_json::from_value::<ProviderOptionChoice>(
            json!({"id": "a", "label": "A", "description": null})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<ProviderOptionDescriptor>(
            json!({"type": "boolean", "id": "a", "label": "A", "currentValue": null})
        )
        .is_err()
    );
}
