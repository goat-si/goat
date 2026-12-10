//! Azure DevOps adapter tests that need no recorded fixture.

use serde_json::json;

use super::*;
use crate::forge::native::providers::v1_wire::replay_support::admitted_from;

#[tokio::test]
async fn status_reports_the_credential_host_and_account_without_network() {
    let credential = admitted_from(&json!({"credential": {
        "provider": "azure-devops", "origin": "http://127.0.0.1:1",
        "account": "alice@example.com", "value": "token"
    }}))
    .unwrap();
    let provider = AzureDevOps::new(&NativeContext::default());
    let status = provider.status(None, &credential).await.unwrap();
    assert_eq!(status["status"], "available");
    assert_eq!(status["auth"]["status"], "unknown");
    assert_eq!(status["auth"]["host"], "127.0.0.1:1");
    assert_eq!(status["auth"]["account"], "alice@example.com");
}

#[tokio::test]
async fn a_bad_token_or_foreign_repository_is_refused_before_any_request() {
    let provider = AzureDevOps::new(&NativeContext::default());
    let bad = admitted_from(&json!({"credential": {"provider": "azure-devops", "origin": "https://dev.azure.com", "account": "a", "value": "bad token"}})).unwrap();
    let params =
        json!({"cwd": "/", "host": "dev.azure.com", "repository": "org/p/_git/r", "number": 1});
    for method in ["pr.get", "pr.comment", "pr.diff"] {
        let answer = provider
            .call(WireCall {
                method,
                params: &params,
                credential: &bad,
            })
            .await;
        assert_eq!(answer, Err(ForgeError::Unavailable), "{method}");
    }
    let good = admitted_from(&json!({"credential": {"provider": "azure-devops", "origin": "https://dev.azure.com", "account": "a", "value": "token"}})).unwrap();
    let foreign =
        json!({"cwd": "/", "host": "evil.example", "repository": "org/p/_git/r", "number": 1});
    let answer = provider
        .call(WireCall {
            method: "pr.get",
            params: &foreign,
            credential: &good,
        })
        .await;
    assert_eq!(answer, Err(ForgeError::Unavailable));
    let answer = provider
        .call(WireCall {
            method: "pr.checkout_info",
            params: &params,
            credential: &good,
        })
        .await;
    assert_eq!(answer, Err(ForgeError::Unavailable));
}
