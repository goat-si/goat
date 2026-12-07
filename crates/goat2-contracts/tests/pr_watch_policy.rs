use goat2_contracts::HostSettings;
use serde_json::json;

#[test]
fn watch_policy_defaults_preserve_current_behavior_and_roundtrip() {
    let settings: HostSettings = serde_json::from_value(json!({})).unwrap();
    let policy = &serde_json::to_value(&settings).unwrap()["pullRequestWatchPolicy"];
    assert_eq!(policy["checksFailed"], "react");
    assert_eq!(policy["checksPassed"], "react");
    assert_eq!(policy["humanRemarks"], "react");
    assert_eq!(policy["botRemarks"], "ignore");
    assert_eq!(policy["allowedBotLogins"], json!([]));
    assert_eq!(policy["conflicts"], "react");
    assert_eq!(policy["conflictMaxIdleDays"], 3);
    let restored: HostSettings =
        serde_json::from_value(serde_json::to_value(settings).unwrap()).unwrap();
    assert_eq!(
        serde_json::to_value(restored).unwrap()["pullRequestWatchPolicy"],
        *policy
    );
}

#[test]
fn watch_policy_rejects_invalid_modes_and_idle_limits() {
    for policy in [
        json!({"botRemarks":"surprise"}),
        json!({"conflictMaxIdleDays":0}),
        json!({"conflictMaxIdleDays":91}),
    ] {
        assert!(
            serde_json::from_value::<HostSettings>(json!({"pullRequestWatchPolicy": policy}))
                .is_err()
        );
    }
}

#[test]
fn old_settings_do_not_claim_watch_policy_capability() {
    let settings: HostSettings = serde_json::from_value(json!({})).unwrap();
    assert!(!settings.pull_request_watch_policy_supported);
    assert!(
        serde_json::to_value(settings)
            .unwrap()
            .get("pullRequestWatchPolicySupported")
            .is_none()
    );
}
