#[test]
fn pull_request_stream_survives_transient_poll_errors_and_stops_on_permanent_rejections() {
    use super::stream::{StreamKind, is_terminal_stream_error};

    for transient in [
        "rate_limited",
        "timeout",
        "busy",
        "not_available",
        "internal",
        "payload_too_large",
    ] {
        assert!(
            !is_terminal_stream_error(StreamKind::PullRequest, Some(transient)),
            "PR stream should stay open across transient error {transient}"
        );
    }
    for permanent in ["thread_not_found", "not_allowed", "bad_frame"] {
        assert!(
            is_terminal_stream_error(StreamKind::PullRequest, Some(permanent)),
            "PR stream should close on permanent validation error {permanent}"
        );
    }
    assert!(!is_terminal_stream_error(
        StreamKind::Terminal,
        Some("payload_too_large")
    ));
    assert!(is_terminal_stream_error(
        StreamKind::Terminal,
        Some("not_allowed")
    ));
}
