use super::*;
use crate::forge::credentials::{
    CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeService, PullRequestRef,
    ScopedForgeBackend,
};
use crate::secrets::SecretValue;
use futures_util::future::{BoxFuture, FutureExt};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn comment_requires_both_provider_and_viewer_permission() {
    let capability = json!({"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}});
    let viewer = json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false});
    let capability = serde_json::from_value(capability).unwrap();
    let mut viewer = serde_json::from_value(viewer).unwrap();
    assert!(
        authorize(
            "pr.comment",
            &json!({"body":"hello"}),
            &capability,
            &viewer,
            None
        )
        .is_err()
    );
    viewer.comment = true;
    assert!(
        authorize(
            "pr.comment",
            &json!({"body":"hello"}),
            &capability,
            &viewer,
            None
        )
        .is_ok()
    );
}

#[test]
fn merge_requires_an_expected_head_and_an_advertised_strategy() {
    let capability = json!({"diff":true,"comment":true,"actions":["merge"],"mergeMethods":["squash"],"expectedHeadMergeMethods":["squash"],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}});
    let viewer = json!({"actions":["merge"],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false});
    let caps = serde_json::from_value(capability).unwrap();
    let viewer = serde_json::from_value(viewer).unwrap();
    let merge = MergeCapabilities {
        merge: false,
        squash: true,
        rebase: false,
        fast_forward: None,
    };
    assert!(
        authorize(
            "pr.run_action",
            &json!({"action":"merge","mergeMethod":"squash"}),
            &caps,
            &viewer,
            Some(&merge)
        )
        .is_err()
    );
    assert!(
        authorize(
            "pr.run_action",
            &json!({"action":"merge","mergeMethod":"squash","headSha":"abc"}),
            &caps,
            &viewer,
            Some(&merge)
        )
        .is_ok()
    );
    assert!(
        authorize(
            "pr.run_action",
            &json!({"action":"merge","mergeMethod":"merge","headSha":"abc"}),
            &caps,
            &viewer,
            Some(&merge)
        )
        .is_err()
    );
}

#[test]
fn every_non_action_write_requires_its_provider_and_viewer_flags() {
    let capability = json!({"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"reactions":true,"labels":true,"edit":{"changeRequest":true,"comment":true,"maintainerEdits":true},"review":{"inlineComment":true,"reply":true,"resolve":true,"verdicts":["approve"]},"reviewers":{"request":true,"listCandidates":true}});
    let viewer = json!({"actions":[],"comment":true,"resolve":true,"verdicts":["approve"],"requestReviewers":true,"labels":true,"editChangeRequest":true,"maintainerEdits":true});
    let caps: PullRequestCapabilities = serde_json::from_value(capability).unwrap();
    let viewer: PullRequestViewerPermissions = serde_json::from_value(viewer).unwrap();
    for (method, input) in [
        ("pr.comment", json!({"body":"a"})),
        ("pr.update", json!({"title":"a"})),
        (
            "pr.update_comment",
            json!({"commentId":"c","kind":"issue-comment","body":"a"}),
        ),
        (
            "pr.submit_review",
            json!({"verdict":"approve","body":"","comments":[]}),
        ),
        ("pr.reply_thread", json!({"threadId":"t","body":"a"})),
        (
            "pr.set_thread_resolution",
            json!({"threadId":"t","resolved":true}),
        ),
        ("pr.set_reaction", json!({"content":"heart","reacted":true})),
        ("pr.reviewer_candidates", json!({})),
        (
            "pr.request_reviewers",
            json!({"reviewers":[{"id":"a","kind":"user"}],"requested":true}),
        ),
        ("pr.label_candidates", json!({})),
        ("pr.set_labels", json!({"labels":["a"],"applied":true})),
    ] {
        assert!(
            authorize(method, &input, &caps, &viewer, None).is_ok(),
            "{method}"
        );
        let denied: PullRequestViewerPermissions = serde_json::from_value(json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false})).unwrap();
        assert!(
            authorize(method, &input, &caps, &denied, None).is_err(),
            "{method}"
        );
    }
}

struct FakeWrites(AtomicUsize);
impl ScopedForgeBackend for FakeWrites {
    fn dispatch(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<
        BoxFuture<'static, Result<goat2_contracts::PullRequestSummary, ForgeBackendError>>,
        ForgeBackendError,
    > {
        Err(Box::new(ForgeError::Unavailable))
    }
    fn dispatch_pr_write(
        &self,
        _: &PullRequestRef,
        method: &str,
        _: &Value,
        _: &CredentialIdentity,
        value: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        assert_eq!(value.unwrap().expose(), "fixture-secret");
        self.0.fetch_add(1, Ordering::SeqCst);
        if method == "pr.capabilities" {
            return Ok(async { Ok(json!({"capabilities":{"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}},"viewerPermissions":{"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false}})) }.boxed());
        }
        Ok(async { Err(Box::new(ForgeError::Timeout) as ForgeBackendError) }.boxed())
    }
}

#[tokio::test]
async fn timed_out_write_is_dispatched_once_with_admitted_credential() {
    let backend = Arc::new(FakeWrites(AtomicUsize::new(0)));
    let service = ForgeService::with_credentials(backend.clone());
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
    let request = PullRequestRef {
        cwd: "/repo".into(),
        host: "example.test".into(),
        repository: "org/repo".into(),
        number: 1.try_into().unwrap(),
    };
    assert!(
        service
            .dispatch_pr_write(&request, &snapshot, "pr.comment", &json!({"body":"hello"}))
            .await
            .is_err()
    );
    assert_eq!(backend.0.load(Ordering::SeqCst), 1);
}

struct Source(CredentialSnapshot);
#[async_trait::async_trait]
impl CredentialSource for Source {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.clone())
    }
}

struct AllowedWrites {
    writes: AtomicUsize,
    reads: AtomicUsize,
    fail: bool,
    barrier: Option<Arc<tokio::sync::Barrier>>,
}
impl ScopedForgeBackend for AllowedWrites {
    fn dispatch(
        &self,
        request: &PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<
        BoxFuture<'static, Result<goat2_contracts::PullRequestSummary, ForgeBackendError>>,
        ForgeBackendError,
    > {
        let request = request.clone();
        let count = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(async move {
            Ok(goat2_contracts::PullRequestSummary {
                host: request.host,
                repository: request.repository,
                number: request.number,
                url: "https://example.test/pr/1".into(),
                state: goat2_contracts::PullRequestState::Open,
                title: format!("read-{count}"),
                head_branch: "head".into(),
                base_branch: "main".into(),
                is_draft: false,
                updated_at: None,
                synced_at: "now".into(),
                author: None,
                additions: None,
                deletions: None,
                changed_files: None,
                review_decision: None,
                checks_state: None,
                mergeability: None,
                rebase_required: None,
            })
        }
        .boxed())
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
            return Ok(async { Ok(json!({"capabilities":{"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}},"viewerPermissions":{"actions":[],"comment":true,"resolve":false,"verdicts":[],"requestReviewers":false}})) }.boxed());
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        if self.fail {
            return Ok(async { Err(Box::new(ForgeError::Timeout) as ForgeBackendError) }.boxed());
        }
        let barrier = self.barrier.clone();
        Ok(async move {
            if let Some(barrier) = barrier {
                barrier.wait().await;
            }
            Ok(json!({}))
        }
        .boxed())
    }
}

#[tokio::test]
async fn concurrent_identical_writes_are_independent_and_publish_invalidations() {
    let dir = tempfile::Builder::new()
        .prefix("pr-writes-")
        .tempdir_in(
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/goat2/scratch/forge"),
        )
        .unwrap();
    let backend = Arc::new(AllowedWrites {
        writes: AtomicUsize::new(0),
        reads: AtomicUsize::new(0),
        fail: false,
        barrier: Some(Arc::new(tokio::sync::Barrier::new(2))),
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
    let host = super::super::ForgeHost::open(
        dir.path().into(),
        Some(super::super::ForgeHostConfig {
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
    let mut changes = host.subscribe_invalidations();
    let (a, b) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(
            host.pull_request_comment("/repo".into(), pr.clone(), json!({"body":"hello"})),
            host.pull_request_comment("/repo".into(), pr, json!({"body":"hello"}))
        )
    })
    .await
    .unwrap();
    assert!(a.is_ok() && b.is_ok());
    assert_eq!(backend.writes.load(Ordering::SeqCst), 2);
    assert_eq!(changes.try_recv().unwrap().repository, "org/repo");
    assert_eq!(changes.try_recv().unwrap().repository, "org/repo");
}

#[tokio::test]
async fn successful_write_invalidates_cached_read() {
    let dir = tempfile::Builder::new()
        .prefix("pr-writes-")
        .tempdir_in(
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/goat2/scratch/forge"),
        )
        .unwrap();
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
    let host = super::super::ForgeHost::open(
        dir.path().into(),
        Some(super::super::ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            credential_source: Some(source.clone()),
            ..Default::default()
        }),
        None,
    );
    let request = PullRequestRef {
        cwd: "/repo".into(),
        host: "example.test".into(),
        repository: "org/repo".into(),
        number: 1.try_into().unwrap(),
    };
    let service = host.service.as_ref().unwrap();
    let surface = service
        .open_scoped_surface(
            request.clone(),
            ExecutionContext {
                execution: "local".into(),
                operation: crate::forge::ForgeOperation::PullRequestSummary,
            },
            source,
        )
        .unwrap();
    assert_eq!(service.read(surface).await.unwrap().title, "read-1");
    assert_eq!(service.read(surface).await.unwrap().title, "read-1");
    let pr = goat2_contracts::PullRequestRef {
        host: request.host,
        repository: request.repository,
        number: request.number,
    };
    host.pull_request_comment("/repo".into(), pr, json!({"body":"hello"}))
        .await
        .unwrap();
    assert_eq!(service.read(surface).await.unwrap().title, "read-2");
    assert_eq!(backend.reads.load(Ordering::SeqCst), 2);
    service.close_surface(surface);
}

#[tokio::test]
async fn unknown_write_invalidates_and_is_never_retried() {
    let dir = tempfile::Builder::new()
        .prefix("pr-writes-")
        .tempdir_in(
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/goat2/scratch/forge"),
        )
        .unwrap();
    let backend = Arc::new(AllowedWrites {
        writes: AtomicUsize::new(0),
        reads: AtomicUsize::new(0),
        fail: true,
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
    let host = super::super::ForgeHost::open(
        dir.path().into(),
        Some(super::super::ForgeHostConfig {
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
    let mut changes = host.subscribe_invalidations();
    let error = host
        .pull_request_comment("/repo".into(), pr, json!({"body":"hello"}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("may have been applied"));
    assert_eq!(backend.writes.load(Ordering::SeqCst), 1);
    assert_eq!(changes.try_recv().unwrap().repository, "org/repo");
}

struct HeldWrite(Arc<tokio::sync::Notify>);
impl ScopedForgeBackend for HeldWrite {
    fn dispatch(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<
        BoxFuture<'static, Result<goat2_contracts::PullRequestSummary, ForgeBackendError>>,
        ForgeBackendError,
    > {
        Err(Box::new(ForgeError::Unavailable))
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
            return Ok(async { Ok(json!({"capabilities":{"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}},"viewerPermissions":{"actions":[],"comment":true,"resolve":false,"verdicts":[],"requestReviewers":false}})) }.boxed());
        }
        let started = self.0.clone();
        Ok(async move {
            started.notify_one();
            std::future::pending().await
        }
        .boxed())
    }
}

#[tokio::test]
async fn cancelling_a_dispatched_write_invalidates_its_pr() {
    let dir = tempfile::Builder::new()
        .prefix("pr-writes-")
        .tempdir_in(
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/goat2/scratch/forge"),
        )
        .unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let backend = Arc::new(HeldWrite(started.clone()));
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
    let host = super::super::ForgeHost::open(
        dir.path().into(),
        Some(super::super::ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend)),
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
    let mut changes = host.subscribe_invalidations();
    let owner = host.clone();
    let task = tokio::spawn(async move {
        owner
            .pull_request_comment("/repo".into(), pr, json!({"body":"hello"}))
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), started.notified())
        .await
        .unwrap();
    task.abort();
    let _ = task.await;
    assert_eq!(changes.try_recv().unwrap().repository, "org/repo");
}

struct HeldMerge {
    writes: AtomicUsize,
}
impl ScopedForgeBackend for HeldMerge {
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
        AllowedWrites {
            writes: AtomicUsize::new(0),
            reads: AtomicUsize::new(0),
            fail: false,
            barrier: None,
        }
        .dispatch(request, context, identity, value)
    }
    fn dispatch_operation(
        &self,
        request: &PullRequestRef,
        context: &ExecutionContext,
        identity: &CredentialIdentity,
        value: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<
        BoxFuture<'static, Result<crate::forge::ForgeRead, ForgeBackendError>>,
        ForgeBackendError,
    > {
        let future = self.dispatch(request, context, identity, value.unwrap())?;
        Ok(async move {
            Ok(crate::forge::ForgeRead::Detail(
                crate::forge::protocol::PullRequestDetail {
                    summary: future.await?,
                    body: Some("HOLD: wait".into()),
                    head_sha: Some("abcdef123".into()),
                    reviewers: None,
                    checks: None,
                    merge_capabilities: Some(crate::forge::protocol::MergeCapabilities {
                        merge: false,
                        squash: true,
                        rebase: false,
                        fast_forward: None,
                    }),
                },
            ))
        }
        .boxed())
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
        match method {
            "pr.capabilities" => Ok(async { Ok(json!({"capabilities":{"diff":true,"comment":true,"actions":["merge"],"mergeMethods":["squash"],"expectedHeadMergeMethods":["squash"],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}},"viewerPermissions":{"actions":["merge"],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false}})) }.boxed()),
            "pr.merge_hold" => Ok(async { Ok(json!({"reason":"description"})) }.boxed()),
            _ => { self.writes.fetch_add(1, Ordering::SeqCst); Ok(async { Ok(json!({})) }.boxed()) }
        }
    }
}

#[tokio::test]
async fn merge_on_hold_is_refused_before_mutation() {
    let dir = tempfile::Builder::new()
        .prefix("pr-writes-")
        .tempdir_in(
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/goat2/scratch/forge"),
        )
        .unwrap();
    let backend = Arc::new(HeldMerge {
        writes: AtomicUsize::new(0),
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
    let host = super::super::ForgeHost::open(
        dir.path().into(),
        Some(super::super::ForgeHostConfig {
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
    assert!(matches!(
        host.pull_request_run_action(
            "/repo".into(),
            pr,
            json!({"action":"merge","mergeMethod":"squash","headSha":"abcdef123"})
        )
        .await,
        Err(ForgeHostError::Precondition(_))
    ));
    assert_eq!(backend.writes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn host_refusal_never_dispatches_a_mutation() {
    let dir = tempfile::Builder::new()
        .prefix("pr-writes-")
        .tempdir_in(
            std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/goat2/scratch/forge"),
        )
        .unwrap();
    let backend = Arc::new(FakeWrites(AtomicUsize::new(0)));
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
    let host = super::super::ForgeHost::open(
        dir.path().into(),
        Some(super::super::ForgeHostConfig {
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
    assert!(matches!(
        host.pull_request_comment("/repo".into(), pr, json!({"body":"hello"}))
            .await,
        Err(ForgeHostError::Precondition(_))
    ));
    assert_eq!(backend.0.load(Ordering::SeqCst), 1); // capabilities only, no mutation
}

#[test]
fn write_inputs_are_closed_and_enforce_v1_bounds() {
    assert!(validate_input("pr.comment", &json!({})).is_err());
    assert!(validate_input("pr.comment", &json!({"body":""})).is_err());
    assert!(validate_input("pr.comment", &json!({"body":"   "})).is_err());
    assert!(validate_input("pr.comment", &json!({"body":"x".repeat(65_537)})).is_err());
    assert!(validate_input("pr.comment", &json!({"body":"hello", "extra":true})).is_err());
    assert!(validate_input("pr.comment", &json!({"body":"hello"})).is_ok());
    assert!(validate_input("pr.set_labels", &json!({"labels":[], "applied":true})).is_err());
}
