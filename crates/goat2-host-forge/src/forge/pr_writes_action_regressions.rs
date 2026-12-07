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

struct MovingHeadBackend {
    writes: RerunBackend,
    reads: std::sync::atomic::AtomicUsize,
}
impl ScopedForgeBackend for MovingHeadBackend {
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
        self.writes.dispatch(request, context, identity, value)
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
        let read = self
            .writes
            .dispatch_operation(request, context, identity, value, fence)?;
        let moved = self.reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0;
        Ok(async move {
            let mut value = read.await?;
            if moved && let crate::forge::ForgeRead::Detail(ref mut detail) = value {
                detail.head_sha = Some("fedcba987".into());
            }
            Ok(value)
        }
        .boxed())
    }
    fn dispatch_pr_write(
        &self,
        request: &PullRequestRef,
        method: &str,
        input: &Value,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        self.writes
            .dispatch_pr_write(request, method, input, identity, value, fence)
    }
}

#[tokio::test]
async fn dequeue_refuses_head_moving_after_admission() {
    let dir = scratch();
    let backend = Arc::new(MovingHeadBackend {
        writes: RerunBackend(std::sync::Mutex::new(Vec::new())),
        reads: std::sync::atomic::AtomicUsize::new(0),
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
            json!({"action":"dequeue-merge-queue","headSha":"abcdef123"}),
        )
        .await;
    assert!(
        matches!(result, Err(ForgeHostError::Precondition(_))),
        "{result:?}"
    );
    assert!(backend.writes.0.lock().unwrap().is_empty());
}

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
            "capabilities":{"diff":true,"comment":true,"actions":["rerun-failed-checks","rerun-all-checks","enqueue-merge-queue","dequeue-merge-queue"],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}},
            "viewerPermissions":{"actions":["rerun-failed-checks","rerun-all-checks","enqueue-merge-queue","dequeue-merge-queue"],"comment":true,"resolve":false,"verdicts":[],"requestReviewers":false}
        })) }.boxed());
        }
        if method == "pr.merge_hold" {
            return Ok(async { Ok(json!({"reason":null})) }.boxed());
        }
        self.0.lock().unwrap().push(format!("{method} {input}"));
        Ok(async { Ok(json!({})) }.boxed())
    }
}

#[tokio::test]
async fn queue_actions_require_the_shown_head() {
    let dir = scratch();
    let backend = Arc::new(RerunBackend(std::sync::Mutex::new(Vec::new())));
    let host = rerun_host(backend.clone(), &dir);
    let pr = goat2_contracts::PullRequestRef {
        host: "example.test".into(),
        repository: "org/repo".into(),
        number: 1.try_into().unwrap(),
    };
    for action in ["enqueue-merge-queue", "dequeue-merge-queue"] {
        let result = host
            .pull_request_run_action(
                abs("repo"),
                pr.clone(),
                json!({"action":action,"headSha":"abcdef123"}),
            )
            .await;
        assert!(result.is_ok(), "{result:?}");
        backend.0.lock().unwrap().clear();
        assert!(
            host.pull_request_run_action(
                abs("repo"),
                pr.clone(),
                json!({"action":action,"headSha":"fedcba987"})
            )
            .await
            .is_err()
        );
        assert!(
            host.pull_request_run_action(abs("repo"), pr.clone(), json!({"action":action}))
                .await
                .is_err()
        );
        assert!(backend.0.lock().unwrap().is_empty());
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

struct PartialRerunBackend(RerunBackend);
impl ScopedForgeBackend for PartialRerunBackend {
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
        self.0.dispatch(request, context, identity, value)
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
        self.0
            .dispatch_operation(request, context, identity, value, fence)
    }
    fn dispatch_pr_write(
        &self,
        request: &PullRequestRef,
        method: &str,
        input: &Value,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        if method == "pr.run_action" {
            self.0.0.lock().unwrap().push(method.into());
            return Ok(async {
                Err(
                    Box::new(ForgeError::PartialRerunUnknown { accepted_runs: 2 })
                        as ForgeBackendError,
                )
            }
            .boxed());
        }
        self.0
            .dispatch_pr_write(request, method, input, identity, value, fence)
    }
}

#[tokio::test]
async fn partial_rerun_preserves_count_and_is_not_retried() {
    let dir = scratch();
    let backend = Arc::new(PartialRerunBackend(RerunBackend(std::sync::Mutex::new(
        Vec::new(),
    ))));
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
    let error = host
        .pull_request_run_action(
            abs("repo"),
            pr,
            json!({"action":"rerun-all-checks","headSha":"abcdef123"}),
        )
        .await
        .unwrap_err();
    assert!(matches!(
        error,
        ForgeHostError::PartialRerunUnknown { accepted_runs: 2 }
    ));
    assert!(super::super::super::ForgeHost::is_pull_request_write_outcome_unknown(&error));
    assert_eq!(backend.0.0.lock().unwrap().as_slice(), ["pr.run_action"]);
}
