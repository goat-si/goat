use super::*;

struct ActionBackend(std::sync::Mutex<Vec<String>>);
impl ScopedForgeBackend for ActionBackend {
    fn dispatch(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: &SecretValue,
    ) -> Result<
        BoxFuture<'static, Result<goat2_contracts::PullRequestSummary, ForgeBackendError>>,
        ForgeBackendError,
    > {
        AllWrites(std::sync::Mutex::new(Vec::new())).dispatch(request, context, identity, value)
    }
    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<
        BoxFuture<'static, Result<crate::forge::ForgeRead, ForgeBackendError>>,
        ForgeBackendError,
    > {
        AllWrites(std::sync::Mutex::new(Vec::new()))
            .dispatch_operation(request, context, identity, value, fence)
    }
    fn dispatch_pr_write(
        &self,
        _: &PullRequestRef,
        method: &str,
        _: &Value,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        if method == "pr.capabilities" {
            return Ok(async { Ok(json!({
            "capabilities":{"diff":true,"comment":true,"actions":["ready","draft","close","reopen","delete-branch","update-branch","disable-auto-merge","revert","approve-workflows"],"mergeMethods":["merge"],"expectedHeadMergeMethods":["merge"],"deleteBranch":true,"updateMethods":["merge"],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}},
            "viewerPermissions":{"actions":["ready","draft","close","reopen","delete-branch","update-branch","disable-auto-merge","revert","approve-workflows"],"comment":true,"resolve":false,"verdicts":[],"requestReviewers":false,"updateMethods":["merge"]}
        })) }.boxed());
        }
        self.0.lock().unwrap().push(method.into());
        Ok(async { Ok(json!({})) }.boxed())
    }
}

#[tokio::test]
async fn expected_head_is_refused_for_non_merge_actions_without_writes() {
    for action in [
        "close",
        "ready",
        "draft",
        "reopen",
        "delete-branch",
        "update-branch",
        "disable-auto-merge",
        "revert",
        "approve-workflows",
    ] {
        let dir = scratch();
        let backend = Arc::new(ActionBackend(std::sync::Mutex::new(Vec::new())));
        let snapshot = CredentialSnapshot::external(
            CredentialMetadata {
                provider: "bitbucket".into(),
                origin: "https://example.test".into(),
                account: Some("fixture".into()),
                secret_kind: Some(crate::forge::credentials::SecretKind::AccessToken),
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
        let result = host
            .pull_request_run_action(
                abs("repo"),
                pr,
                json!({"action":action,"headSha":"abcdef123"}),
            )
            .await;
        assert!(
            matches!(result, Err(ForgeHostError::Precondition(_))),
            "{action}: {result:?}"
        );
        assert!(
            backend.0.lock().unwrap().is_empty(),
            "{action} dispatched a mutation"
        );
    }
}

struct RerunBackend(std::sync::Mutex<Vec<String>>);
impl ScopedForgeBackend for RerunBackend {
    fn dispatch(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: &SecretValue,
    ) -> Result<
        BoxFuture<'static, Result<goat2_contracts::PullRequestSummary, ForgeBackendError>>,
        ForgeBackendError,
    > {
        AllWrites(std::sync::Mutex::new(Vec::new())).dispatch(request, context, identity, value)
    }
    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<
        BoxFuture<'static, Result<crate::forge::ForgeRead, ForgeBackendError>>,
        ForgeBackendError,
    > {
        // Detail head is "abcdef123".
        AllWrites(std::sync::Mutex::new(Vec::new()))
            .dispatch_operation(request, context, identity, value, fence)
    }
    fn dispatch_pr_write(
        &self,
        _: &PullRequestRef,
        method: &str,
        input: &Value,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        if method == "pr.capabilities" {
            return Ok(async { Ok(json!({
            "capabilities":{"diff":true,"comment":true,"actions":["rerun-failed-checks","rerun-all-checks"],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}},
            "viewerPermissions":{"actions":["rerun-failed-checks","rerun-all-checks"],"comment":true,"resolve":false,"verdicts":[],"requestReviewers":false}
        })) }.boxed());
        }
        self.0.lock().unwrap().push(format!("{method} {input}"));
        Ok(async { Ok(json!({})) }.boxed())
    }
}

#[tokio::test]
async fn rerun_all_checks_requires_the_shown_head() {
    let dir = scratch();
    let backend = Arc::new(RerunBackend(std::sync::Mutex::new(Vec::new())));
    let host = rerun_host(backend.clone(), &dir);
    let pr = goat2_contracts::PullRequestRef {
        host: "example.test".into(),
        repository: "org/repo".into(),
        number: 1.try_into().unwrap(),
    };
    let result = host
        .pull_request_run_action(
            abs("repo"),
            pr.clone(),
            json!({"action":"rerun-all-checks","headSha":"abcdef123"}),
        )
        .await;
    assert!(result.is_ok(), "{result:?}");
    backend.0.lock().unwrap().clear();
    assert!(
        host.pull_request_run_action(
            abs("repo"),
            pr.clone(),
            json!({"action":"rerun-all-checks","headSha":"fedcba987"})
        )
        .await
        .is_err()
    );
    assert!(
        host.pull_request_run_action(abs("repo"), pr, json!({"action":"rerun-all-checks"}))
            .await
            .is_err()
    );
    assert!(backend.0.lock().unwrap().is_empty());
}

fn rerun_host(
    backend: Arc<RerunBackend>,
    dir: &tempfile::TempDir,
) -> Arc<super::super::super::ForgeHost> {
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
    super::super::super::ForgeHost::open(
        dir.path().into(),
        Some(super::super::super::ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend)),
            credential_source: Some(Arc::new(Source(snapshot))),
            ..Default::default()
        }),
        None,
    )
}

/// #4156's panel button and the helper both bind a re-run to the head shown; the host must let
/// that head guard through (it used to refuse every re-run before dispatch).
#[tokio::test]
async fn rerun_failed_checks_carries_the_shown_head() {
    let dir = scratch();
    let backend = Arc::new(RerunBackend(std::sync::Mutex::new(Vec::new())));
    let host = rerun_host(backend.clone(), &dir);
    let pr = goat2_contracts::PullRequestRef {
        host: "example.test".into(),
        repository: "org/repo".into(),
        number: 1.try_into().unwrap(),
    };
    let result = host
        .pull_request_run_action(
            abs("repo"),
            pr.clone(),
            json!({"action":"rerun-failed-checks","headSha":"abcdef123"}),
        )
        .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        backend.0.lock().unwrap().as_slice(),
        [r#"pr.run_action {"action":"rerun-failed-checks","headSha":"abcdef123"}"#]
    );

    // A moved head and a missing head are refused before any write.
    backend.0.lock().unwrap().clear();
    let moved = host
        .pull_request_run_action(
            abs("repo"),
            pr.clone(),
            json!({"action":"rerun-failed-checks","headSha":"fedcba987"}),
        )
        .await;
    assert!(
        matches!(moved, Err(ForgeHostError::Precondition(_))),
        "{moved:?}"
    );
    let missing = host
        .pull_request_run_action(abs("repo"), pr, json!({"action":"rerun-failed-checks"}))
        .await;
    assert!(missing.is_err(), "{missing:?}");
    assert!(backend.0.lock().unwrap().is_empty());
}
