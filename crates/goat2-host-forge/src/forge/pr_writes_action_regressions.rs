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
                "/repo".into(),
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
