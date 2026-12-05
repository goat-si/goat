use super::*;

#[tokio::test]
async fn stale_review_revision_is_refused_for_every_non_github_provider_without_writes() {
    for provider in [
        "gitlab",
        "bitbucket",
        "forgejo",
        "gitcafe",
        "cursor-origin",
        "azure-devops",
        "other",
    ] {
        let dir = scratch();
        let backend = Arc::new(AllWrites(std::sync::Mutex::new(Vec::new())));
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: provider.into(),
                origin: "https://example.test".into(),
                account: Some("fixture".into()),
                secret_kind: (provider == "bitbucket")
                    .then_some(crate::forge::credentials::SecretKind::AccessToken),
            },
            SecretValue::new("fixture-secret"),
        )
        .unwrap();
        let host = super::super::super::ForgeHost::open(
            dir.path().into(),
            Some(super::super::super::ForgeHostConfig {
                service: Some(ForgeService::with_credentials(backend.clone())),
                credential_source: Some(Arc::new(Source(snapshot))),
                ..Default::default()
            }),
            None,
        );
        let pr = goat2_contracts::PullRequestRef {
            host: "example.test".into(),
            repository: "org/repo".into(),
            number: 1.try_into().unwrap(),
        };
        let result = host.pull_request_submit_review("/repo".into(), pr, json!({
            "verdict":"approve", "body":"", "comments":[], "revision":{"baseSha":"abc1234", "headSha":"deadbeef"}
        })).await;
        assert!(
            matches!(result, Err(ForgeHostError::Precondition(_))),
            "{provider}: {result:?}"
        );
        assert!(
            backend.0.lock().unwrap().is_empty(),
            "{provider} dispatched a mutation"
        );
    }
}

#[tokio::test]
async fn github_review_with_revision_remains_available() {
    let dir = scratch();
    let backend = Arc::new(AllWrites(std::sync::Mutex::new(Vec::new())));
    let snapshot = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://example.test".into(),
            account: Some("fixture".into()),
            secret_kind: None,
        },
        SecretValue::new("fixture-secret"),
    )
    .unwrap();
    let host = super::super::super::ForgeHost::open(
        dir.path().into(),
        Some(super::super::super::ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            credential_source: Some(Arc::new(Source(snapshot))),
            ..Default::default()
        }),
        None,
    );
    let pr = goat2_contracts::PullRequestRef {
        host: "example.test".into(),
        repository: "org/repo".into(),
        number: 1.try_into().unwrap(),
    };
    host.pull_request_submit_review("/repo".into(), pr, json!({"verdict":"approve", "body":"", "comments":[], "revision":{"baseSha":"abc1234", "headSha":"deadbeef"}})).await.unwrap();
    assert_eq!(*backend.0.lock().unwrap(), ["pr.submit_review"]);
}
