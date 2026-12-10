//! Recorded GitLab action, update, and label contracts.

use super::testkit;

#[tokio::test]
async fn recorded_action_update_and_label_contracts() {
    testkit::run_prefixes(&["action-", "update-", "labels-"]).await;
}
