//! Contract replay for the GitLab activity port.

#[tokio::test]
async fn recorded_timeline_scenarios() {
    super::testkit::run_prefixes(&["timeline-"]).await;
}
