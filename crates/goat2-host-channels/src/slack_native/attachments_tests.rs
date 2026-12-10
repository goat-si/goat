use super::*;
use serde_json::json;

#[test]
fn url_and_filename_policy() {
    assert!(is_allowed_slack_download_url("https://files.slack.com/a"));
    for url in [
        "https://files.slack.com.evil.example/x",
        "http://files.slack.com",
        "https://u:p@files.slack.com",
        "https://files.slack.com:444/",
    ] {
        assert!(!is_allowed_slack_download_url(url));
    }
    assert_eq!(
        sanitize_slack_filename(Some("../../report.exe.."), None),
        "report.exe"
    );
    assert_eq!(
        sanitize_slack_filename(Some(".."), Some("A/1")),
        "attachment-A1"
    );
}
#[test]
fn validates_and_serializes_files() {
    let files = parse_slack_files(
        &json!([{ "id":"F123", "name":"report.txt", "size":1234, "mimetype":"text/plain", "url_private":"https://files.slack.com/x" }]),
    );
    let result = filter_slack_attachments(&files, &AttachmentPolicy::default());
    assert_eq!(
        serde_json::to_value(&result.accepted).ok(),
        Some(
            json!([{ "id":"F123", "filename":"report.txt", "mimeType":"text/plain", "sizeBytes":1234, "downloadUrl":"https://files.slack.com/x" }])
        )
    );
    let files = parse_slack_files(
        &json!([{ "id":"F123", "name":"report.exe..", "size":1234, "mimetype":"text/plain", "url_private":"https://files.slack.com/x" }]),
    );
    assert_eq!(
        filter_slack_attachments(&files, &AttachmentPolicy::default())
            .rejected
            .first()
            .map(|r| r.reason),
        Some("blocked_type")
    );
}

#[test]
fn count_and_cumulative_limits_apply_to_accepted_files() {
    let files = parse_slack_files(&json!([
        {"id":"F1", "name":"one.txt", "size":3, "mimetype":"text/plain", "url_private":"https://files.slack.com/a"},
        {"id":"F2", "name":"two.txt", "size":3, "mimetype":"text/plain", "url_private":"https://files.slack.com/b"}
    ]));
    let policy = AttachmentPolicy {
        max_total_bytes: Some(5),
        ..Default::default()
    };
    let result = filter_slack_attachments(&files, &policy);
    assert_eq!(result.total_accepted_bytes, 3.0);
    assert_eq!(
        result.rejected.first().map(|r| r.reason),
        Some("total_size_exceeded")
    );
    let policy = AttachmentPolicy {
        max_attachments_per_message: Some(1),
        ..Default::default()
    };
    assert_eq!(
        filter_slack_attachments(&files, &policy)
            .rejected
            .first()
            .map(|r| r.reason),
        Some("count_exceeded")
    );
}
