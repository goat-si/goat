use serde_json::{Value, json};

use super::super::testkit;
use crate::forge::native::replay::{ContractFixture, Exchange};

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn check_run_row(i: usize) -> Value {
    json!({
        "node_id": format!("check-{i}"),
        "name": format!("Build {i}"),
        "status": "completed",
        "conclusion": "success",
        "started_at": null,
        "completed_at": null,
        "html_url": "https://github.com/check",
        "app": {"slug": "ci"}
    })
}

fn check_runs_page(page: usize, runs: Vec<Value>) -> Exchange {
    testkit::rest_get(
        &format!("/repos/acme/web/commits/{HEAD}/check-runs?per_page=100&page={page}"),
        json!({"check_runs": runs}),
    )
}

#[tokio::test]
async fn recorded_activity_contract() {
    for fixture in testkit::fixtures("activity") {
        testkit::replay(&fixture).await;
    }
}

#[tokio::test]
async fn checks_limit_returns_payload_too_large() {
    let mut fixture = ContractFixture::load("github/activity/checks-404.json");
    fixture.name = "activity checks-limit".into();
    fixture.rpc.result = None;
    fixture.rpc.error = Some("payload_too_large".into());
    fixture.exchanges.truncate(4);
    let page_runs: Vec<Value> = (0..100).map(check_run_row).collect();
    for page in 1..=100 {
        fixture
            .exchanges
            .push(check_runs_page(page, page_runs.clone()));
    }
    testkit::replay_fixture(fixture).await;
}

#[tokio::test]
async fn checks_pages_collects_all_check_runs() {
    let mut fixture = ContractFixture::load("github/activity/checks-404.json");
    fixture.name = "activity checks-pages".into();
    fixture.rpc.error = None;
    fixture.rpc.result = Some(json!({
        "comments": [],
        "commentsTruncated": false,
        "reviewThreadsTruncated": false,
        "viewer": "viewer",
        "checkRuns": (0..101).map(|i| json!({
            "id": format!("check-{i}"),
            "name": format!("Build {i}"),
            "author": "ci",
            "status": "completed",
            "conclusion": "success",
            "startedAt": null,
            "completedAt": null,
            "url": "https://github.com/check"
        })).collect::<Vec<_>>()
    }));
    fixture.exchanges.truncate(4);
    fixture
        .exchanges
        .push(check_runs_page(1, (0..100).map(check_run_row).collect()));
    fixture
        .exchanges
        .push(check_runs_page(2, vec![check_run_row(100)]));
    testkit::replay_fixture(fixture).await;
}
