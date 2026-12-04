use super::*;

#[tokio::test]
async fn a_write_invalidates_cached_timeline_reads_for_other_checkouts() {
    let dir = scratch();
    let backend = Arc::new(AllowedWrites {
        writes: AtomicUsize::new(0),
        reads: AtomicUsize::new(0),
        fail: false,
        barrier: None,
    });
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
    let source = Arc::new(Source(snapshot));
    let host = super::super::super::ForgeHost::open(
        dir.path().into(),
        Some(super::super::super::ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            credential_source: Some(source.clone()),
            ..Default::default()
        }),
        None,
    );
    let service = host.service.as_ref().unwrap();
    let request = PullRequestRef {
        cwd: "/other".into(),
        host: "example.test".into(),
        repository: "org/repo".into(),
        number: 1.try_into().unwrap(),
    };
    let params = crate::forge::PrReadParams::Timeline;
    let context = ExecutionContext {
        execution: "local".into(),
        operation: crate::forge::ForgeOperation::PullRequestActivity,
    };
    let read = || {
        service.read_pr_scoped(
            request.clone(),
            params.clone(),
            context.clone(),
            source.clone(),
        )
    };
    assert!(
        matches!(read().await.unwrap(), crate::forge::ForgeRead::Timeline(value) if value.comment_count == 1)
    );
    assert!(
        matches!(read().await.unwrap(), crate::forge::ForgeRead::Timeline(value) if value.comment_count == 1)
    );
    let pr = goat2_contracts::PullRequestRef {
        host: request.host.clone(),
        repository: request.repository.clone(),
        number: request.number,
    };
    host.pull_request_comment("/repo".into(), pr, json!({"body":"hello"}))
        .await
        .unwrap();
    assert!(
        matches!(read().await.unwrap(), crate::forge::ForgeRead::Timeline(value) if value.comment_count == 2)
    );
}
