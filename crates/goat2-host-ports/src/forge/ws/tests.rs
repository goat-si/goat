use super::*;

#[test]
fn disabled_and_missing_credentials_have_distinct_reasons() {
    let disabled = map_forge_error(ForgeHostError::Disabled(
        "forge service is not configured on this host".into(),
    ));
    let credentials = map_forge_error(ForgeHostError::Unavailable(
        "forge credential unavailable".into(),
    ));
    assert_eq!(disabled.reason, "forge_disabled");
    assert_eq!(credentials.reason, "not_available");
}

#[test]
fn pr_read_frames_are_taken_for_dispatch() {
    for kind in [
        "pull_request_timeline",
        "pull_request_diff",
        "pull_request_linked_threads",
        "pull_request_diff_file_contents",
    ] {
        let mut value = serde_json::json!({"type": kind, "reqId":"r", "clientRequestId":"c", "cwd":"/repo", "pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
        if kind == "pull_request_diff_file_contents" {
            value["changeType"] = "change".into();
            value["oldPath"] = "a".into();
            value["newPath"] = "a".into();
        }
        let frame = serde_json::from_value(value).unwrap();
        assert!(take_read_frame(frame).is_ok(), "{kind}");
    }
}
