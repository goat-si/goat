use goat2_contracts::*;
use serde_json::json;

#[test]
fn snooze_missing_time_uses_fixed_input_error() {
    let error = serde_json::from_value::<ThreadOrganizeInput>(json!({"action":"snooze"}))
        .unwrap_err()
        .to_string();
    assert_eq!(error, "invalid input");
}

#[test]
fn handoff_normalizes_git_refs_and_rejects_unknown_fields() {
    let value: WorktreeMcpHandoffInput =
        serde_json::from_value(json!({"branch":"  topic  "})).unwrap();
    assert_eq!(
        serde_json::to_value(value).unwrap(),
        json!({"branch":"topic"})
    );
    assert!(
        serde_json::from_value::<WorktreeMcpHandoffInput>(
            json!({"branch":"x","secret-field":true})
        )
        .is_err()
    );
}

#[test]
fn worktree_results_preserve_future_status_and_required_nulls() {
    let v = json!({"threadId":"a","title":"x","status":"future","archived":false,"busy":false});
    let x: WorktreeMcpBoundThread = serde_json::from_value(v.clone()).unwrap();
    let _: &ThreadId = &x.thread_id;
    assert_eq!(serde_json::to_value(x).unwrap(), v);
    assert!(
        serde_json::from_value::<WorktreeMcpStatusResult>(
            json!({"attached":false,"projectWorkspaceRoot":"/p","defaultStartFromOrigin":true})
        )
        .is_err()
    );
}

#[test]
fn organize_requires_valid_snooze_time_and_closed_input() {
    for v in [
        json!({"action":"snooze"}),
        json!({"action":"snooze","snoozedUntil":"2025-02-30T00:00:00Z"}),
        json!({"action":"future"}),
        json!({"action":"pin","secret-field":1}),
    ] {
        assert!(serde_json::from_value::<ThreadOrganizeInput>(v).is_err());
    }
    assert!(
        serde_json::from_value::<ThreadOrganizeInput>(
            json!({"action":"snooze","snoozedUntil":"2024-02-29T00:00:00Z"})
        )
        .is_ok()
    );
}

#[test]
fn search_enforces_bounds_and_closed_inputs() {
    for v in [
        json!({"query":"x"}),
        json!({"query":"ok","limit":51}),
        json!({"query":"ok","statuses":["future"]}),
        json!({"query":"ok","extra":true}),
    ] {
        assert!(serde_json::from_value::<OrchestratorMcpThreadSearchInput>(v).is_err());
    }
    assert!(
        serde_json::from_value::<OrchestratorMcpThreadSearchInput>(
            json!({"query":" hi ","limit":50})
        )
        .is_ok()
    );
}

#[test]
fn optional_inputs_reject_null_and_hide_bad_values() {
    for v in [
        json!({"branch":"x","baseRef":null}),
        json!({"branch":"x","surprise_secret":true}),
    ] {
        let error = serde_json::from_value::<WorktreeMcpHandoffInput>(v)
            .unwrap_err()
            .to_string();
        assert!(!error.contains("surprise_secret"));
    }
}

#[test]
fn known_status_variants_require_their_payloads() {
    assert!(
        serde_json::from_value::<WorktreeMcpSetupScriptStatus>(json!({"status":"started"}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<WorktreeMcpContinuationStatus>(json!({"status":"scheduled"}))
            .is_err()
    );
    assert!(
        serde_json::from_value::<WorktreeMcpContinuationStatus>(json!({"status":"future"})).is_ok()
    );
}

#[test]
fn failure_tag_must_match_v1() {
    assert!(
        serde_json::from_value::<WorktreeMcpFailure>(
            json!({"_tag":"unexpected","code":"invalid_request","message":"x"})
        )
        .is_err()
    );
}
