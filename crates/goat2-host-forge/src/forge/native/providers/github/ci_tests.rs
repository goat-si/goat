use serde_json::json;

use super::super::testkit;
use crate::forge::native::replay::ContractFixture;

#[tokio::test]
async fn recorded_ci_contracts() {
    for fixture in testkit::fixtures("ci") {
        testkit::replay(&fixture).await;
    }
}

#[tokio::test]
async fn deploy_truncated_caps_at_thirty_deployments() {
    const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let mut fixture = ContractFixture::load("github/ci/deploy-success.json");
    fixture.name = "pr.deployments truncated".into();
    fixture.rpc.error = None;
    fixture.rpc.result = Some(json!({
        "headSha": HEAD,
        "deployments": (1..=30).map(|id| json!({
            "id": id,
            "environment": "prod",
            "state": null,
            "environmentUrl": null
        })).collect::<Vec<_>>(),
        "pendingReviews": [],
        "truncated": true
    }));
    fixture.exchanges.truncate(1);
    fixture.exchanges.push(testkit::rest_get(
        &format!("/repos/acme/web/deployments?sha={HEAD}&per_page=31"),
        json!(
            (1..=31)
                .map(|id| json!({"id": id, "sha": HEAD, "environment": "prod"}))
                .collect::<Vec<_>>()
        ),
    ));
    for id in 1..=30 {
        fixture.exchanges.push(testkit::rest_get(
            &format!("/repos/acme/web/deployments/{id}/statuses?per_page=1"),
            json!([]),
        ));
    }
    fixture.exchanges.push(testkit::rest_get(
        &format!("/repos/acme/web/actions/runs?head_sha={HEAD}&status=waiting&per_page=31"),
        json!({"total_count": 0, "workflow_runs": []}),
    ));
    testkit::replay_fixture(fixture).await;
}
