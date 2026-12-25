use super::*;
use crate::forge::credentials::{
    CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeService, PullRequestRef,
    ScopedForgeBackend,
};
use crate::secrets::SecretValue;

#[path = "pr_writes_action_regressions.rs"]
mod action_regressions;
#[path = "pr_writes_read_invalidation_tests.rs"]
mod read_invalidation;
#[path = "pr_writes_review_regressions.rs"]
mod review_regressions;

/// An absolute checkout folder on this OS that nothing reads (the host refuses a relative cwd, and
/// `/repo` has no drive, so it is relative on Windows).
fn abs(name: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!(r"C:\{name}"))
    } else {
        PathBuf::from(format!("/{name}"))
    }
}

fn scratch() -> tempfile::TempDir {
    let path = crate::forge::test_home().join(".cache/goat2/scratch/forge");
    std::fs::create_dir_all(&path).unwrap();
    tempfile::Builder::new()
        .prefix("pr-writes-")
        .tempdir_in(path)
        .unwrap()
}
use futures_util::future::{BoxFuture, FutureExt};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn milestone_candidate_search_validates_query() {
    assert!(validate_input("pr.milestone_candidates", &json!({"query":"later"})).is_ok());
    for query in [
        json!(""),
        json!(" padded "),
        json!("x".repeat(101)),
        json!(null),
    ] {
        assert!(validate_input("pr.milestone_candidates", &json!({"query":query})).is_err());
    }
}

#[test]
fn milestone_operations_require_explicit_set_or_clear_and_permission() {
    assert!(validate_input("pr.milestone_candidates", &json!({})).is_ok());
    assert!(validate_input("pr.set_milestone", &json!({"milestone":null})).is_ok());
    assert!(validate_input("pr.set_milestone", &json!({"milestone":12})).is_ok());
    assert!(validate_input("pr.set_milestone", &json!({})).is_err());
    assert!(validate_input("pr.set_milestone", &json!({"milestone":0})).is_err());
    let caps = serde_json::from_value(json!({"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false},"milestone":true})).unwrap();
    let denied: PullRequestViewerPermissions = serde_json::from_value(json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false,"milestone":false})).unwrap();
    let allowed: PullRequestViewerPermissions = serde_json::from_value(json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false,"milestone":true})).unwrap();
    assert!(
        authorize(
            "pr.set_milestone",
            &json!({"milestone":null}),
            &caps,
            &denied,
            None
        )
        .is_err()
    );
    assert!(
        authorize(
            "pr.set_milestone",
            &json!({"milestone":null}),
            &caps,
            &allowed,
            None
        )
        .is_ok()
    );
}

#[test]
fn assignee_operations_require_bounded_inputs_and_triage() {
    assert!(validate_input("pr.assignee_candidates", &json!({"query":"octo"})).is_ok());
    assert!(
        validate_input(
            "pr.set_assignees",
            &json!({"assignees":["octo"],"assigned":true})
        )
        .is_ok()
    );
    assert!(validate_input("pr.set_assignees", &json!({"assignees":[],"assigned":true})).is_err());
    let caps = serde_json::from_value(json!({"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false},"assignees":true})).unwrap();
    let viewer: PullRequestViewerPermissions = serde_json::from_value(json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false,"assignees":false})).unwrap();
    assert!(
        authorize(
            "pr.set_assignees",
            &json!({"assignees":["octo"],"assigned":true}),
            &caps,
            &viewer,
            None
        )
        .is_err()
    );
    let viewer: PullRequestViewerPermissions = serde_json::from_value(json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false,"assignees":true})).unwrap();
    assert!(
        authorize(
            "pr.set_assignees",
            &json!({"assignees":["octo"],"assigned":true}),
            &caps,
            &viewer,
            None
        )
        .is_ok()
    );
}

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
fn deployment_review_requires_fresh_capability_and_guarded_input() {
    let capability = json!({"diff":true,"comment":true,"actions":["approve-deployment","reject-deployment"],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}});
    let viewer = json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false});
    let caps = serde_json::from_value(capability).unwrap();
    let mut viewer: PullRequestViewerPermissions = serde_json::from_value(viewer).unwrap();
    for action in ["approve-deployment", "reject-deployment"] {
        let input = json!({"action":action,"headSha":"abcdef123","runId":7,"environmentIds":[4],"message":""});
        assert!(validate_input("pr.run_action", &input).is_ok());
        assert!(authorize("pr.run_action", &input, &caps, &viewer, None).is_err());
        viewer.actions.push(action.into());
        assert!(authorize("pr.run_action", &input, &caps, &viewer, None).is_ok());
        assert!(
            validate_input(
                "pr.run_action",
                &json!({"action":action,"headSha":"abcdef123","runId":7,"environmentIds":[]})
            )
            .is_err()
        );
        assert!(
            validate_input(
                "pr.run_action",
                &json!({"action":action,"headSha":"abcdef123","runId":7,"environmentIds":[4,4]})
            )
            .is_err()
        );
        assert!(validate_input("pr.run_action", &json!({"action":action,"headSha":"abcdef123","runId":7,"environmentIds":[4],"workflowId":1,"workflowInputs":{}})).is_err());
    }
    assert!(validate_input("pr.run_action", &json!({"action":"dispatch-workflow","headSha":"abcdef123","workflowId":1,"workflowInputs":{},"environmentIds":[4]})).is_err());
}

#[test]
fn cancel_run_requires_provider_and_viewer_permission_and_guarded_input() {
    let capability = json!({"diff":true,"comment":true,"actions":["cancel-workflow-run"],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}});
    let viewer = json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false});
    let caps = serde_json::from_value(capability).unwrap();
    let mut viewer: PullRequestViewerPermissions = serde_json::from_value(viewer).unwrap();
    let input = json!({"action":"cancel-workflow-run","headSha":"abcdef123","runId":1});
    assert!(validate_input("pr.run_action", &input).is_ok());
    assert!(authorize("pr.run_action", &input, &caps, &viewer, None).is_err());
    viewer.actions.push("cancel-workflow-run".into());
    assert!(authorize("pr.run_action", &input, &caps, &viewer, None).is_ok());
    assert!(
        authorize(
            "pr.run_action",
            &json!({"action":"cancel-workflow-run","headSha":"abcdef123"}),
            &caps,
            &viewer,
            None
        )
        .is_err()
    );
    assert!(
        authorize(
            "pr.run_action",
            &json!({"action":"cancel-workflow-run","headSha":"abcdef123","runId":0}),
            &caps,
            &viewer,
            None
        )
        .is_err()
    );
}

#[test]
fn change_base_update_is_accepted_and_bounded() {
    assert!(validate_input("pr.update", &json!({"baseRefName":"release"})).is_ok());
    assert!(validate_input("pr.update", &json!({"baseRefName":""})).is_err());
    assert!(validate_input("pr.update", &json!({"baseRefName":"bad\nname"})).is_err());
    assert!(validate_input("pr.update", &json!({"baseRefName":"x".repeat(256)})).is_err());
    assert!(validate_input("pr.update", &json!({"baseRefName":"release", "title":"x"})).is_err());
    let caps = serde_json::from_value(json!({"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"edit":{"changeRequest":true,"comment":true},"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}})).unwrap();
    let mut viewer = serde_json::from_value(json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false,"editChangeRequest":true})).unwrap();
    assert!(
        authorize(
            "pr.update",
            &json!({"baseRefName":"release"}),
            &caps,
            &viewer,
            None
        )
        .is_err()
    );
    viewer.actions.push("approve-workflows".into());
    assert!(
        authorize(
            "pr.update",
            &json!({"baseRefName":"release"}),
            &caps,
            &viewer,
            None
        )
        .is_ok()
    );
}

struct CancelBackend {
    action: &'static str,
    allowed: bool,
    fail: bool,
    writes: AtomicUsize,
}

struct IssueBackend {
    allowed: bool,
    writes: AtomicUsize,
}
impl ScopedForgeBackend for IssueBackend {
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
    fn dispatch_pr_write(
        &self,
        _: &PullRequestRef,
        method: &str,
        input: &Value,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        if method == "issue.capabilities" {
            let allowed = self.allowed;
            return Ok(async move { Ok(json!({"accountId":"viewer-1","create":allowed,"comment":allowed,"update":allowed,"close":allowed,"reopen":allowed,"metadata":allowed})) }.boxed());
        }
        if method == "issue.candidates" {
            return Ok(async {
                Ok(json!({"labels":["bug"],"assignees":["alice"],"truncated":false}))
            }
            .boxed());
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        if input.get("body").and_then(Value::as_str) == Some("unknown") {
            return Ok(async { Err(Box::new(ForgeError::Timeout) as ForgeBackendError) }.boxed());
        }
        if method == "issue.create" {
            return Ok(async {
                Ok(json!({"number":8,"url":"https://example.test/org/repo/issues/8"}))
            }
            .boxed());
        }
        Ok(async { Ok(json!({})) }.boxed())
    }
}

#[tokio::test]
async fn issue_write_handler_refreshes_capabilities_and_confines_repository() {
    for allowed in [false, true] {
        let dir = scratch();
        for args in [
            vec!["init", "-q"],
            vec![
                "remote",
                "add",
                "origin",
                "https://example.test/org/repo.git",
            ],
        ] {
            let mut command = std::process::Command::new("git");
            goat2_engine_api::process::scrub_host_runtime_env(&mut command);
            assert!(
                command
                    .current_dir(dir.path())
                    .env("HOME", dir.path())
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let backend = Arc::new(IssueBackend {
            allowed,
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
        let issue = goat2_contracts::PullRequestRef {
            host: "example.test".into(),
            repository: "org/repo".into(),
            number: 1.try_into().unwrap(),
        };
        let mut wrong = issue.clone();
        wrong.repository = "org/other".into();
        assert!(
            host.issue_write(
                dir.path().into(),
                wrong,
                "issue.comment",
                json!({"body":"hi","expectedAccountId":"viewer-1"})
            )
            .await
            .is_err()
        );
        let capabilities = host
            .issue_write(
                dir.path().into(),
                issue.clone(),
                "issue.capabilities",
                json!({}),
            )
            .await
            .unwrap();
        assert_eq!(capabilities["accountId"], "viewer-1");
        assert_eq!(
            host.issue_write(
                dir.path().into(),
                issue.clone(),
                "issue.candidates",
                json!({"expectedAccountId":"viewer-1"})
            )
            .await
            .is_ok(),
            allowed
        );
        assert!(
            host.issue_write(
                dir.path().into(),
                issue.clone(),
                "issue.comment",
                json!({"body":"hi","expectedAccountId":"other"})
            )
            .await
            .is_err()
        );
        assert!(
            host.issue_write(
                dir.path().into(),
                issue.clone(),
                "issue.create",
                json!({"title":"bug","body":"","labels":["missing"],"expectedAccountId":"viewer-1"})
            )
            .await
            .is_err()
        );
        for (method, input) in [
            (
                "issue.comment",
                json!({"body":"hi","expectedAccountId":"viewer-1"}),
            ),
            (
                "issue.state",
                json!({"state":"closed","stateReason":"completed","expectedAccountId":"viewer-1"}),
            ),
            (
                "issue.state",
                json!({"state":"open","stateReason":"reopened","expectedAccountId":"viewer-1"}),
            ),
            (
                "issue.update",
                json!({"title":"changed","expectedAccountId":"viewer-1"}),
            ),
            (
                "issue.create",
                json!({"title":"bug","body":"","labels":["bug"],"expectedAccountId":"viewer-1"}),
            ),
        ] {
            assert_eq!(
                host.issue_write(dir.path().into(), issue.clone(), method, input)
                    .await
                    .is_ok(),
                allowed
            );
        }
        assert_eq!(
            backend.writes.load(Ordering::SeqCst),
            if allowed { 5 } else { 0 }
        );
        if allowed {
            let error = host
                .issue_write(
                    dir.path().into(),
                    issue,
                    "issue.comment",
                    json!({"body":"unknown","expectedAccountId":"viewer-1"}),
                )
                .await
                .unwrap_err();
            assert!(ForgeHost::is_pull_request_write_outcome_unknown(&error));
            assert_eq!(backend.writes.load(Ordering::SeqCst), 6);
        }
    }
}
impl ScopedForgeBackend for CancelBackend {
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
            let action = self.action;
            let actions = if self.allowed { vec![action] } else { vec![] };
            return Ok(async move { Ok(json!({"capabilities":{"diff":true,"comment":false,"actions":[action],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}},"viewerPermissions":{"actions":actions,"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false}})) }.boxed());
        }
        self.writes.fetch_add(1, Ordering::SeqCst);
        let fail = self.fail;
        Ok(async move {
            if fail {
                Err(Box::new(ForgeError::Transport) as ForgeBackendError)
            } else {
                Ok(json!({}))
            }
        }
        .boxed())
    }
}

#[tokio::test]
async fn cancel_run_handler_refreshes_permissions_and_checks_head() {
    for allowed in [false, true] {
        let dir = scratch();
        let backend = Arc::new(CancelBackend {
            action: "cancel-workflow-run",
            allowed,
            fail: false,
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
        assert!(
            host.pull_request_run_action(
                abs("repo"),
                pr.clone(),
                json!({"action":"cancel-workflow-run","headSha":"wrong-head","runId":1})
            )
            .await
            .is_err()
        );
        assert_eq!(backend.writes.load(Ordering::SeqCst), 0);
        let result = host
            .pull_request_run_action(
                abs("repo"),
                pr,
                json!({"action":"cancel-workflow-run","headSha":"abcdef123","runId":1}),
            )
            .await;
        assert_eq!(result.is_ok(), allowed);
        assert_eq!(backend.writes.load(Ordering::SeqCst), usize::from(allowed));
    }
}

#[tokio::test]
async fn dispatch_workflow_handler_refreshes_permissions_and_checks_head() {
    for allowed in [false, true] {
        let dir = scratch();
        let backend = Arc::new(CancelBackend {
            action: "dispatch-workflow",
            allowed,
            fail: false,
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
        assert!(
            host.pull_request_run_action(
                abs("repo"),
                pr.clone(),
                json!({"action":"dispatch-workflow","headSha":"wrong-head","workflowId":1,"workflowInputs":{}})
            )
            .await
            .is_err()
        );
        assert_eq!(backend.writes.load(Ordering::SeqCst), 0);
        let result = host
            .pull_request_run_action(
                abs("repo"),
                pr,
                json!({"action":"dispatch-workflow","headSha":"abcdef123","workflowId":1,"workflowInputs":{}}),
            )
            .await;
        assert_eq!(result.is_ok(), allowed);
        assert_eq!(backend.writes.load(Ordering::SeqCst), usize::from(allowed));
    }
}

#[tokio::test]
async fn deployment_review_handler_refreshes_permissions_and_checks_head() {
    for (action, allowed) in [
        ("approve-deployment", false),
        ("approve-deployment", true),
        ("reject-deployment", false),
        ("reject-deployment", true),
    ] {
        let dir = scratch();
        let backend = Arc::new(CancelBackend {
            action,
            allowed,
            fail: false,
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
        assert!(
            host.pull_request_run_action(
                abs("repo"),
                pr.clone(),
                json!({"action":action,"headSha":"wrong-head","runId":7,"environmentIds":[4],"message":""})
            )
            .await
            .is_err()
        );
        assert_eq!(backend.writes.load(Ordering::SeqCst), 0);
        let result = host
            .pull_request_run_action(
                abs("repo"),
                pr,
                json!({"action":action,"headSha":"abcdef123","runId":7,"environmentIds":[4],"message":""}),
            )
            .await;
        assert_eq!(result.is_ok(), allowed);
        assert_eq!(backend.writes.load(Ordering::SeqCst), usize::from(allowed));
    }
}

#[tokio::test]
async fn deployment_review_transport_failure_has_unknown_outcome() {
    let dir = scratch();
    let backend = Arc::new(CancelBackend {
        action: "approve-deployment",
        allowed: true,
        fail: true,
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
    let error = host.pull_request_run_action(abs("repo"), pr, json!({"action":"approve-deployment","headSha":"abcdef123","runId":7,"environmentIds":[4]})).await.unwrap_err();
    assert!(super::super::ForgeHost::is_pull_request_write_outcome_unknown(&error));
    assert_eq!(backend.writes.load(Ordering::SeqCst), 1);
}

#[test]
fn merge_checks_advertised_strategy_and_supported_expected_head() {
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
        .is_ok()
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
fn default_merge_method_comes_from_actual_merge_capabilities() {
    let capability = json!({"diff":true,"comment":true,"actions":["merge"],"mergeMethods":["merge","squash"],"expectedHeadMergeMethods":["merge","squash"],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}});
    let viewer = json!({"actions":["merge"],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false});
    let caps = serde_json::from_value(capability).unwrap();
    let viewer = serde_json::from_value(viewer).unwrap();
    let merge = MergeCapabilities {
        merge: false,
        squash: true,
        rebase: false,
        fast_forward: None,
    };
    let mut input = json!({"action":"merge","headSha":"abc"});
    select_default_method("pr.run_action", &mut input, &caps, &viewer, Some(&merge)).unwrap();
    assert_eq!(input["mergeMethod"], "squash");
}

#[test]
fn v1_merge_without_an_expected_head_remains_available() {
    let capability = json!({"diff":true,"comment":true,"actions":["merge"],"mergeMethods":["merge"],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}});
    let viewer = json!({"actions":["merge"],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false});
    let caps = serde_json::from_value(capability).unwrap();
    let viewer = serde_json::from_value(viewer).unwrap();
    let merge = MergeCapabilities {
        merge: true,
        squash: false,
        rebase: false,
        fast_forward: None,
    };
    assert!(
        authorize(
            "pr.run_action",
            &json!({"action":"merge","mergeMethod":"merge"}),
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
fn viewed_file_write_needs_host_capability_but_not_comment_permission() {
    let viewer: PullRequestViewerPermissions = serde_json::from_value(json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false})).unwrap();
    let caps: PullRequestCapabilities = serde_json::from_value(json!({"diff":true,"comment":false,"actions":[],"mergeMethods":[],"search":false,"viewedFiles":"host","review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}})).unwrap();
    assert!(
        authorize(
            "pr.set_file_viewed",
            &json!({"path":"src/a", "viewed":true}),
            &caps,
            &viewer,
            None
        )
        .is_ok()
    );
    let mut absent = caps;
    absent.viewed_files = None;
    assert!(
        authorize(
            "pr.set_file_viewed",
            &json!({"path":"src/a", "viewed":true}),
            &absent,
            &viewer,
            None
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

#[test]
fn delete_comment_requires_capability_and_fresh_viewer_permission() {
    let capability = json!({"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}});
    let permission =
        json!({"actions":[],"comment":true,"resolve":false,"verdicts":[],"requestReviewers":false});
    let mut caps: PullRequestCapabilities = serde_json::from_value(capability).unwrap();
    let mut viewer: PullRequestViewerPermissions = serde_json::from_value(permission).unwrap();
    let input = json!({"commentId":"c","kind":"delete-issue-comment","body":""});
    assert!(authorize("pr.update_comment", &input, &caps, &viewer, None).is_err());
    caps.delete_comment = Some(true);
    assert!(authorize("pr.update_comment", &input, &caps, &viewer, None).is_ok());
    viewer.comment = false;
    assert!(authorize("pr.update_comment", &input, &caps, &viewer, None).is_err());
}

#[test]
fn dismiss_review_requires_writer_permission_and_bounded_reason() {
    let capability = json!({"diff":true,"comment":true,"actions":["dismiss-review"],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":true,"listCandidates":true}});
    let permission = json!({"actions":["dismiss-review"],"comment":true,"resolve":false,"verdicts":[],"requestReviewers":false});
    let caps: PullRequestCapabilities = serde_json::from_value(capability).unwrap();
    let mut viewer: PullRequestViewerPermissions = serde_json::from_value(permission).unwrap();
    let input = json!({"action":"dismiss-review","reviewId":"r1","message":"Outdated"});
    assert!(validate_input("pr.run_action", &input).is_ok());
    assert!(authorize("pr.run_action", &input, &caps, &viewer, None).is_err());
    viewer.request_reviewers = true;
    assert!(authorize("pr.run_action", &input, &caps, &viewer, None).is_ok());
    assert!(
        validate_input(
            "pr.run_action",
            &json!({"action":"dismiss-review","reviewId":"r1","message":"  "})
        )
        .is_err()
    );
    assert!(
        validate_input(
            "pr.run_action",
            &json!({"action":"dismiss-review","reviewId":"r1","message":"a".repeat(1025)})
        )
        .is_err()
    );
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
        cwd: abs("repo"),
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
    fn dispatch_pr_read(
        &self,
        _: &PullRequestRef,
        params: &crate::forge::PrReadParams,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<
        BoxFuture<'static, Result<crate::forge::ForgeRead, ForgeBackendError>>,
        ForgeBackendError,
    > {
        let count = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
        if matches!(params, crate::forge::PrReadParams::WorkflowRuns { .. }) {
            return Ok(async move {
                Ok(crate::forge::ForgeRead::WorkflowRuns(
                    goat2_contracts::PullRequestWorkflowRuns {
                        runs: vec![],
                        jobs: vec![],
                        truncated: false,
                        workflows: None,
                        artifacts: None,
                        artifact: None,
                    },
                ))
            }
            .boxed());
        }
        if let crate::forge::PrReadParams::CheckLog { check_url } = params {
            let log = check_url.clone();
            return Ok(async move {
                Ok(crate::forge::ForgeRead::CheckLog(
                    goat2_contracts::PullRequestCheckLog {
                        log: Some(log),
                        detail: None,
                    },
                ))
            }
            .boxed());
        }
        if matches!(params, crate::forge::PrReadParams::Timeline) {
            return Ok(async move {
                Ok(crate::forge::ForgeRead::Timeline(
                    goat2_contracts::PullRequestActivity {
                        author: None,
                        reviewers: None,
                        comments: vec![],
                        comment_count: count as u32,
                        comments_truncated: false,
                        review_threads_truncated: None,
                        review_threads: vec![],
                        overview_threads: None,
                        commits: vec![],
                        reactions: None,
                    },
                ))
            }
            .boxed());
        }
        Ok(async move {
            Ok(crate::forge::ForgeRead::Diff(
                goat2_contracts::PullRequestDiffResult {
                    patch: format!("read-{count}"),
                    truncated: false,
                    next_cursor: None,
                    omitted_file_stats: None,
                    revision: None,
                    withheld_files_readable: None,
                    merge_proof: None,
                    patches_deferred: None,
                    files: None,
                    patches_cursor: None,
                },
            ))
        }
        .boxed())
    }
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
                labels: None,
                viewer_review_requested: None,
                merged_at: None,
                closed_at: None,
                watching: None,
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
    let dir = scratch();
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
            host.pull_request_comment(abs("repo"), pr.clone(), json!({"body":"hello"})),
            host.pull_request_comment(abs("repo"), pr, json!({"body":"hello"}))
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
        cwd: abs("repo"),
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
            source.clone(),
        )
        .unwrap();
    let mut second_request = request.clone();
    second_request.cwd = abs("other");
    let second = service
        .open_scoped_surface(
            second_request,
            ExecutionContext {
                execution: "local".into(),
                operation: crate::forge::ForgeOperation::PullRequestSummary,
            },
            source,
        )
        .unwrap();
    let mut invalidations = host.subscribe_invalidations();
    assert_eq!(service.read(surface).await.unwrap().title, "read-1");
    assert_eq!(service.read(surface).await.unwrap().title, "read-1");
    assert_eq!(service.read(second).await.unwrap().title, "read-2");
    let pr = goat2_contracts::PullRequestRef {
        host: request.host,
        repository: request.repository,
        number: request.number,
    };
    host.pull_request_comment(abs("repo"), pr, json!({"body":"hello"}))
        .await
        .unwrap();
    assert_eq!(service.read(surface).await.unwrap().title, "read-3");
    assert_eq!(service.read(second).await.unwrap().title, "read-4");
    assert_eq!(backend.reads.load(Ordering::SeqCst), 4);
    let mut cwds = [
        invalidations.try_recv().unwrap().cwd,
        invalidations.try_recv().unwrap().cwd,
    ];
    cwds.sort();
    assert_eq!(cwds, [abs("other"), abs("repo")]);
    service.close_surface(surface);
    service.close_surface(second);
}

#[tokio::test]
async fn unknown_write_invalidates_and_is_never_retried() {
    let dir = scratch();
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
        .pull_request_comment(abs("repo"), pr, json!({"body":"hello"}))
        .await
        .unwrap_err();
    assert!(error.to_string().contains("may have been applied"));
    assert!(super::super::ForgeHost::is_pull_request_write_outcome_unknown(&error));
    assert!(
        !super::super::ForgeHost::is_pull_request_write_outcome_unknown(&ForgeHostError::Failed(
            "another error".into()
        ))
    );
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
    let dir = scratch();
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
            .pull_request_comment(abs("repo"), pr, json!({"body":"hello"}))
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
    reason: Option<&'static str>,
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
                    merge_queue: None,
                    merge_queue_removal: None,
                    closing_issues: None,
                    maintainer_can_modify: None,
                    can_edit_maintainer_edits: None,
                    summary: future.await?,
                    body: Some("HOLD: wait".into()),
                    head_sha: Some("abcdef123".into()),
                    reviewers: None,
                    checks: None,
                    merge_state_status: None,
                    behind_by: None,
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
            "pr.capabilities" => Ok(async { Ok(json!({"capabilities":{"diff":true,"comment":true,"actions":["merge","enqueue-merge-queue"],"mergeMethods":["squash"],"expectedHeadMergeMethods":["squash"],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}},"viewerPermissions":{"actions":["merge","enqueue-merge-queue"],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false}})) }.boxed()),
            "pr.merge_hold" => { let reason = self.reason; Ok(async move { if reason == Some("error") { return Err(std::io::Error::other("synthetic hold read failure").into()); } Ok(json!({"reason":reason})) }.boxed()) },
            _ => { self.writes.fetch_add(1, Ordering::SeqCst); Ok(async { Ok(json!({})) }.boxed()) }
        }
    }
}

#[tokio::test]
async fn merge_on_hold_is_refused_before_mutation() {
    let dir = scratch();
    let backend = Arc::new(HeldMerge {
        writes: AtomicUsize::new(0),
        reason: Some("description"),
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
            abs("repo"),
            pr,
            json!({"action":"merge","mergeMethod":"squash","headSha":"abcdef123"})
        )
        .await,
        Err(ForgeHostError::Precondition(_))
    ));
    assert_eq!(backend.writes.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn enqueue_respects_fresh_merge_hold() {
    for reason in [Some("label"), Some("description"), Some("error"), None] {
        let dir = scratch();
        let backend = Arc::new(HeldMerge {
            writes: AtomicUsize::new(0),
            reason,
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
        let result = host
            .pull_request_run_action(
                abs("repo"),
                pr,
                json!({"action":"enqueue-merge-queue","headSha":"abcdef123"}),
            )
            .await;
        if reason == Some("error") {
            assert!(result.is_err(), "{result:?}");
            assert_eq!(backend.writes.load(Ordering::SeqCst), 0);
        } else if reason.is_some() {
            assert!(
                matches!(result, Err(ForgeHostError::Precondition(_))),
                "{reason:?}: {result:?}"
            );
            assert_eq!(backend.writes.load(Ordering::SeqCst), 0);
        } else {
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(backend.writes.load(Ordering::SeqCst), 1);
        }
    }
}

struct AllWrites(std::sync::Mutex<Vec<String>>);
impl ScopedForgeBackend for AllWrites {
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
                    merge_queue: None,
                    merge_queue_removal: None,
                    closing_issues: None,
                    maintainer_can_modify: None,
                    can_edit_maintainer_edits: None,
                    summary: future.await?,
                    body: Some("ready".into()),
                    head_sha: Some("abcdef123".into()),
                    reviewers: None,
                    checks: None,
                    merge_state_status: None,
                    behind_by: None,
                    merge_capabilities: Some(crate::forge::protocol::MergeCapabilities {
                        merge: true,
                        squash: true,
                        rebase: true,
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
        if method == "pr.capabilities" {
            return Ok(async { Ok(json!({"capabilities":{"diff":true,"comment":true,"deleteComment":true,"actions":["close","dismiss-review","approve-workflows"],"mergeMethods":[],"search":false,"reactions":true,"labels":true,"assignees":true,"milestone":true,"edit":{"changeRequest":true,"comment":true,"maintainerEdits":true},"review":{"inlineComment":true,"rangeComment":true,"reply":true,"resolve":true,"verdicts":["approve"]},"reviewers":{"request":true,"listCandidates":true}},"viewerPermissions":{"actions":["close","dismiss-review","approve-workflows"],"comment":true,"resolve":true,"verdicts":["approve"],"requestReviewers":true,"labels":true,"assignees":true,"milestone":true,"editChangeRequest":true,"maintainerEdits":true},"accountId":"42","autoMergeEnabled":false,"autoMergeMethod":"squash","workflowApprovalsRequired":0})) }.boxed());
        }
        if method == "pr.routing_identity" {
            return Ok(async { Ok(json!({"accountId":"42","viewer":"fixture"})) }.boxed());
        }
        if method == "pr.base_candidates" {
            let mode = self.0.lock().unwrap().last().cloned();
            return match mode.as_deref() {
                Some("#base-missing") => {
                    Ok(async { Ok(json!({"candidates":["main"],"truncated":false})) }.boxed())
                }
                Some("#base-unavailable") => Err(Box::new(ForgeError::Transport)),
                _ => Ok(
                    async { Ok(json!({"candidates":["main","release"],"truncated":false})) }
                        .boxed(),
                ),
            };
        }
        self.0.lock().unwrap().push(method.to_owned());
        let candidate = matches!(
            method,
            "pr.reviewer_candidates"
                | "pr.label_candidates"
                | "pr.assignee_candidates"
                | "pr.milestone_candidates"
        );
        Ok(async move {
            Ok(if candidate {
                json!({"candidates":[],"truncated":false})
            } else {
                json!({})
            })
        }
        .boxed())
    }
}

#[tokio::test]
async fn each_host_write_method_dispatches_the_matching_operation() {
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
    let cwd = abs("repo");
    let capabilities = host
        .pull_request_capabilities(cwd.clone(), pr.clone())
        .await
        .unwrap();
    assert!(capabilities.capabilities.comment);
    assert!(capabilities.viewer_permissions.comment);
    assert_eq!(capabilities.account_id.as_deref(), Some("42"));
    assert_eq!(capabilities.auto_merge_enabled, Some(false));
    assert_eq!(
        capabilities.auto_merge_method,
        Some(goat2_contracts::PullRequestMergeMethod::Squash)
    );
    assert_eq!(capabilities.workflow_approvals_required, Some(0));
    host.pull_request_run_action(cwd.clone(), pr.clone(), json!({"action":"close"}))
        .await
        .unwrap();
    host.pull_request_run_action(
        cwd.clone(),
        pr.clone(),
        json!({"action":"dismiss-review", "reviewId":"r1", "message":"Outdated review"}),
    )
    .await
    .unwrap();
    host.pull_request_update(cwd.clone(), pr.clone(), json!({"title":"title"}))
        .await
        .unwrap();
    host.pull_request_update(
        cwd.clone(),
        pr.clone(),
        json!({"maintainerCanModify":false}),
    )
    .await
    .unwrap();
    host.pull_request_update(cwd.clone(), pr.clone(), json!({"baseRefName":"release"}))
        .await
        .unwrap();
    backend.0.lock().unwrap().push("#base-missing".into());
    assert!(
        host.pull_request_update(cwd.clone(), pr.clone(), json!({"baseRefName":"release"}))
            .await
            .is_err()
    );
    *backend.0.lock().unwrap().last_mut().unwrap() = "#base-unavailable".into();
    assert!(
        host.pull_request_update(cwd.clone(), pr.clone(), json!({"baseRefName":"release"}))
            .await
            .is_err()
    );
    backend.0.lock().unwrap().pop();
    let bases = host
        .pull_request_base_candidates(cwd.clone(), pr.clone(), json!({}))
        .await
        .unwrap();
    assert_eq!(bases["candidates"], json!(["main", "release"]));
    host.pull_request_comment(cwd.clone(), pr.clone(), json!({"body":"hello"}))
        .await
        .unwrap();
    host.pull_request_update_comment(
        cwd.clone(),
        pr.clone(),
        json!({"commentId":"c","kind":"issue-comment","body":"hello"}),
    )
    .await
    .unwrap();
    host.pull_request_update_comment(
        cwd.clone(),
        pr.clone(),
        json!({"commentId":"c","kind":"delete-issue-comment","body":""}),
    )
    .await
    .unwrap();
    host.pull_request_submit_review(
        cwd.clone(),
        pr.clone(),
        json!({"verdict":"approve","body":"","comments":[]}),
    )
    .await
    .unwrap();
    host.pull_request_reply_thread(
        cwd.clone(),
        pr.clone(),
        json!({"threadId":"t","body":"hello"}),
    )
    .await
    .unwrap();
    host.pull_request_set_thread_resolution(
        cwd.clone(),
        pr.clone(),
        json!({"threadId":"t","resolved":true}),
    )
    .await
    .unwrap();
    host.pull_request_set_reaction(
        cwd.clone(),
        pr.clone(),
        json!({"content":"heart","reacted":true}),
    )
    .await
    .unwrap();
    host.pull_request_reviewer_candidates(cwd.clone(), pr.clone(), json!({}))
        .await
        .unwrap();
    host.pull_request_request_reviewers(
        cwd.clone(),
        pr.clone(),
        json!({"reviewers":[{"id":"a","kind":"user"}],"requested":true}),
    )
    .await
    .unwrap();
    host.pull_request_label_candidates(cwd.clone(), pr.clone(), json!({}))
        .await
        .unwrap();
    host.pull_request_set_labels(
        cwd.clone(),
        pr.clone(),
        json!({"labels":["a"],"applied":true}),
    )
    .await
    .unwrap();
    host.pull_request_assignee_candidates(cwd.clone(), pr.clone(), json!({}))
        .await
        .unwrap();
    host.pull_request_set_assignees(
        cwd.clone(),
        pr.clone(),
        json!({"assignees":["a"],"assigned":true}),
    )
    .await
    .unwrap();
    host.pull_request_milestone_candidates(cwd.clone(), pr.clone(), json!({"query":"later"}))
        .await
        .unwrap();
    host.pull_request_set_milestone(cwd, pr, json!({"milestone":null}))
        .await
        .unwrap();
    assert_eq!(
        *backend.0.lock().unwrap(),
        [
            "pr.run_action",
            "pr.run_action",
            "pr.update",
            "pr.update",
            "pr.update",
            "pr.comment",
            "pr.update_comment",
            "pr.update_comment",
            "pr.submit_review",
            "pr.reply_thread",
            "pr.set_thread_resolution",
            "pr.set_reaction",
            "pr.reviewer_candidates",
            "pr.request_reviewers",
            "pr.label_candidates",
            "pr.set_labels",
            "pr.assignee_candidates",
            "pr.set_assignees",
            "pr.milestone_candidates",
            "pr.set_milestone"
        ]
    );
}

#[tokio::test]
async fn host_refusal_never_dispatches_a_mutation() {
    let dir = scratch();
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
        host.pull_request_comment(abs("repo"), pr, json!({"body":"hello"}))
            .await,
        Err(ForgeHostError::Precondition(_))
    ));
    assert_eq!(backend.0.load(Ordering::SeqCst), 1); // capabilities only, no mutation
}

#[tokio::test]
async fn expected_account_mismatch_is_refused_before_write() {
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
        host.pull_request_capabilities_for_account(abs("repo"), pr.clone(), Some("other"))
            .await,
        Err(ForgeHostError::Precondition(_))
    ));
    assert!(
        host.pull_request_capabilities_for_account(abs("repo"), pr.clone(), Some("42"))
            .await
            .is_ok()
    );
    assert!(matches!(
        host.pull_request_comment(
            abs("repo"),
            pr.clone(),
            json!({"body":"hello","expectedAccountId":"other"})
        )
        .await,
        Err(ForgeHostError::Precondition(_))
    ));
    assert!(
        !backend
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|method| method == "pr.comment")
    );
    host.pull_request_comment(
        abs("repo"),
        pr,
        json!({"body":"hello","expectedAccountId":"42"}),
    )
    .await
    .unwrap();
    assert_eq!(
        backend
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|method| *method == "pr.comment")
            .count(),
        1
    );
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

#[test]
fn predispatch_refusal_is_distinct_from_an_unknown_outcome() {
    let error = ForgeHostError::from(ForgeError::WritePrecondition);
    assert!(matches!(error, ForgeHostError::Precondition(_)));
    assert!(!super::super::ForgeHost::is_pull_request_write_outcome_unknown(&error));
}

#[tokio::test]
async fn check_log_travels_through_scoped_service() {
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
    let url = "https://example.test/org/repo/actions/runs/1/job/2";
    let result = host
        .pull_request_check_log(abs("repo"), pr, url.into())
        .await
        .unwrap();
    assert_eq!(result.log.as_deref(), Some(url));
    assert_eq!(backend.reads.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn workflow_runs_travel_through_scoped_service() {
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
    let result = host
        .pull_request_workflow_runs(abs("repo"), pr, Some(1), false)
        .await
        .unwrap();
    assert!(result.runs.is_empty() && result.jobs.is_empty());
    assert_eq!(backend.reads.load(Ordering::SeqCst), 1);
}

#[test]
fn maintainer_update_requires_explicit_author_eligibility() {
    let caps = serde_json::from_value(json!({"diff":true,"comment":true,"actions":[],"mergeMethods":[],"search":false,"edit":{"changeRequest":true,"comment":true,"maintainerEdits":true},"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}})).unwrap();
    let mut viewer = serde_json::from_value(json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false,"editChangeRequest":true,"maintainerEdits":false})).unwrap();
    assert!(
        authorize(
            "pr.update",
            &json!({"maintainerCanModify":true}),
            &caps,
            &viewer,
            None
        )
        .is_err()
    );
    viewer.maintainer_edits = Some(true);
    assert!(
        authorize(
            "pr.update",
            &json!({"maintainerCanModify":true}),
            &caps,
            &viewer,
            None
        )
        .is_ok()
    );
}

#[test]
fn dispatch_workflow_requires_head_workflow_and_writer_capability() {
    let capability = json!({"diff":true,"comment":true,"actions":["dispatch-workflow"],"mergeMethods":[],"search":false,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":[]},"reviewers":{"request":false,"listCandidates":false}});
    let viewer = json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false});
    let caps = serde_json::from_value(capability).unwrap();
    let mut viewer: PullRequestViewerPermissions = serde_json::from_value(viewer).unwrap();
    let input = json!({"action":"dispatch-workflow","headSha":"abcdef123","workflowId":12,"workflowInputs":{"target":"prod"}});
    assert!(validate_input("pr.run_action", &input).is_ok());
    assert!(authorize("pr.run_action", &input, &caps, &viewer, None).is_err());
    viewer.actions.push("dispatch-workflow".into());
    assert!(authorize("pr.run_action", &input, &caps, &viewer, None).is_ok());
    assert!(
        authorize(
            "pr.run_action",
            &json!({"action":"dispatch-workflow","workflowId":12}),
            &caps,
            &viewer,
            None
        )
        .is_err()
    );
}

#[test]
fn watch_batches_never_mix_hosts_or_credentials_and_are_bounded() {
    let identity = |account: &str, secret: &str| {
        CredentialSnapshot::external(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some(account.into()),
                secret_kind: None,
            },
            SecretValue::new(secret),
        )
        .unwrap()
        .identity()
        .clone()
    };
    let a = identity("account-a", "credential-a");
    let b = identity("account-b", "credential-a");
    let c = identity("account-a", "credential-b");
    let mut scopes = Vec::new();
    for _ in 0..23 {
        scopes.push(("github.com".to_owned(), a.clone()));
    }
    for _ in 0..2 {
        scopes.push(("GITHUB.COM".to_owned(), b.clone()));
    }
    scopes.push(("github.com".to_owned(), c));
    scopes.push(("enterprise.example".to_owned(), a));
    let batches = watch_scope_batches(&scopes);
    assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), scopes.len());
    assert!(batches.iter().all(|batch| batch.len() <= 10));
    for batch in batches {
        let first = &scopes[batch[0]];
        assert!(
            batch
                .iter()
                .all(|i| scopes[*i].0.eq_ignore_ascii_case(&first.0) && scopes[*i].1 == first.1)
        );
    }
}

struct WatchBatchBackend(std::sync::Mutex<Vec<usize>>, std::sync::atomic::AtomicBool);
impl ScopedForgeBackend for WatchBatchBackend {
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
        input: &Value,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        fence: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        assert_eq!(method, "pr.watch_fingerprints");
        let count = input["items"].as_array().unwrap().len();
        self.0.lock().unwrap().push(count);
        fence.run(|| ()).unwrap();
        if self.1.load(Ordering::SeqCst) {
            return Ok(async move {
                Err(Box::new(ForgeError::RateLimited {
                    retry_at: Some(4_102_444_800_000),
                }) as ForgeBackendError)
            }
            .boxed());
        }
        let pair =
            json!({"status": "a".repeat(64), "remarks": "b".repeat(64), "updated": "c".repeat(64)});
        Ok(async move {
            Ok(json!({"fingerprints": (0..count).map(|i| if i == 1 { Value::Null } else { pair.clone() }).collect::<Vec<_>>() }))
        }
        .boxed())
    }
}

#[tokio::test]
async fn watch_batch_uses_one_pinned_request_and_preserves_null_fallback() {
    let dir = scratch();
    let backend = Arc::new(WatchBatchBackend(
        std::sync::Mutex::new(Vec::new()),
        std::sync::atomic::AtomicBool::new(false),
    ));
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
    let target = |number| {
        (
            abs("repo"),
            goat2_contracts::PullRequestRef {
                host: "example.test".into(),
                repository: "org/repo".into(),
                number: std::num::NonZeroU32::new(number).unwrap(),
            },
        )
    };
    let values = host
        .pull_request_watch_fingerprints(&[target(1), target(2), target(3)])
        .await
        .unwrap();
    assert_eq!(backend.0.lock().unwrap().as_slice(), &[3]);
    use crate::forge::protocol::WatchFingerprintRead as Read;
    assert!(matches!(values[0], Read::Found(_)));
    assert_eq!(
        values[1],
        Read::Missing,
        "a null alias falls back for that PR"
    );
    assert!(matches!(values[2], Read::Found(_)));
    let oversized = host
        .pull_request_watch_fingerprints(&[target(1), target(u32::MAX)])
        .await
        .unwrap();
    assert!(matches!(oversized[0], Read::Found(_)));
    assert_eq!(oversized[1], Read::NotOffered);
    assert_eq!(backend.0.lock().unwrap().as_slice(), &[3, 1]);
    // Status and remarks stay apart, and both are scoped to the credential that read them.
    let Read::Found(first) = values[0].clone() else {
        unreachable!()
    };
    assert_ne!(first.status, first.remarks);
    assert_ne!(first.status, "a".repeat(64));
    assert_eq!(values[2], Read::Found(first));
    // A rate limit fails the whole call so the watch sweep stops instead of reading everything.
    backend.1.store(true, Ordering::SeqCst);
    let limited = host
        .pull_request_watch_fingerprints(&[target(1), target(2)])
        .await;
    assert!(matches!(
        limited,
        Err(super::super::ForgeHostError::RateLimited {
            retry_at: Some(4_102_444_800_000)
        })
    ));
}

struct RotatingWatchSource {
    before: CredentialSnapshot,
    after: CredentialSnapshot,
    calls: AtomicUsize,
    switch_at: usize,
}
#[async_trait::async_trait]
impl CredentialSource for RotatingWatchSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(
            if self.calls.fetch_add(1, Ordering::SeqCst) < self.switch_at {
                self.before.clone()
            } else {
                self.after.clone()
            },
        )
    }
}

#[tokio::test]
async fn watch_batch_discards_credentials_rotated_before_or_after_dispatch() {
    for switch_at in [1, 2] {
        let dir = scratch();
        let backend = Arc::new(WatchBatchBackend(
            std::sync::Mutex::new(Vec::new()),
            std::sync::atomic::AtomicBool::new(false),
        ));
        let make = |value| {
            CredentialSnapshot::external(
                CredentialMetadata {
                    provider: "github".into(),
                    origin: "https://example.test".into(),
                    account: Some("fixture".into()),
                    secret_kind: None,
                },
                SecretValue::new(value),
            )
            .unwrap()
        };
        let source = RotatingWatchSource {
            before: make("fixture-old"),
            after: make("fixture-new"),
            calls: AtomicUsize::new(0),
            switch_at,
        };
        let host = super::super::ForgeHost::open(
            dir.path().into(),
            Some(super::super::ForgeHostConfig {
                service: Some(ForgeService::with_credentials(backend.clone())),
                credential_source: Some(Arc::new(source)),
                ..Default::default()
            }),
            None,
        );
        let pr = goat2_contracts::PullRequestRef {
            host: "example.test".into(),
            repository: "org/repo".into(),
            number: 1.try_into().unwrap(),
        };
        assert_eq!(
            host.pull_request_watch_fingerprints(&[(abs("repo"), pr)])
                .await
                .unwrap(),
            vec![crate::forge::protocol::WatchFingerprintRead::Missing]
        );
        assert_eq!(backend.0.lock().unwrap().len(), usize::from(switch_at == 2));
    }
}
