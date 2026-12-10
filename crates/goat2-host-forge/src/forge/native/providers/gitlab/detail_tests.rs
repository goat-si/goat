//! Contract replays recorded from the TypeScript GitLab helper.
use super::testkit;

#[tokio::test]
async fn recorded_summary_detail_and_capabilities() {
    testkit::run_prefixes(&[
        "summary-",
        "detail-",
        "capabilities-",
        "merge-hold-",
        "checkout-",
    ])
    .await;
}
