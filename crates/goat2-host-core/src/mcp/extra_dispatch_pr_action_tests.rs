//! Host-handler tests for `pull_request.action` (docs/design/forge-pr-action.md) on a fake forge
//! transport and a fixture credential: nothing here reaches a real repository.

use std::sync::{Arc, Mutex as StdMutex};

use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use goat2_contracts::RuntimeMode;
use serde_json::{Value, json};

use super::test_support::*;
use super::*;
use crate::forge::credentials::{
    CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeBackendError, ForgeError, ForgeOperation, ForgeRead,
    ForgeService, ScopedForgeBackend,
};
use goat2_host_secrets::SecretValue;

const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba98";
const URL: &str = "https://github.com/acme/repo/pull/42";

#[derive(Default)]
struct Fake {
    writes: StdMutex<Vec<(String, Value)>>,
    /// Viewer may do nothing (every action is refused by the permission check).
    deny: bool,
    /// Writes time out after dispatch (outcome unknown).
    time_out: bool,
}

fn detail() -> crate::forge::protocol::PullRequestDetail {
    let parsed = parse_pr_url(URL).unwrap();
    crate::forge::protocol::PullRequestDetail {
        closing_issues: None,
        base_branch_candidates: None,
        maintainer_can_modify: None,
        can_edit_maintainer_edits: None,
        merge_state_status: None,
        behind_by: None,
        summary: fallback_pr_summary(&parsed),
        merge_queue_removal: None,
        body: None,
        head_sha: Some(HEAD.into()),
        reviewers: None,
        checks: Some(vec![]),
        merge_capabilities: Some(crate::forge::protocol::MergeCapabilities {
            merge: true,
            squash: true,
            rebase: true,
            fast_forward: None,
        }),
    }
}

impl ScopedForgeBackend for Fake {
    fn dispatch(
        &self,
        _: &crate::forge::PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Ok(async { Ok(detail().summary) }.boxed())
    }
    fn dispatch_operation(
        &self,
        _: &crate::forge::PullRequestRef,
        context: &ExecutionContext,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        let operation = context.operation;
        Ok(async move {
            Ok(match operation {
                ForgeOperation::PullRequestDetail => ForgeRead::Detail(detail()),
                _ => ForgeRead::Summary(detail().summary),
            })
        }
        .boxed())
    }
    fn dispatch_pr_write(
        &self,
        _: &crate::forge::PullRequestRef,
        method: &str,
        input: &Value,
        _: &CredentialIdentity,
        value: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<Value, ForgeBackendError>>, ForgeBackendError> {
        assert_eq!(value.map(SecretValue::expose), Some("fixture-secret"));
        let actions = json!([
            "merge",
            "ready",
            "draft",
            "close",
            "reopen",
            "rerun-failed-checks"
        ]);
        let verdicts = json!(["comment", "approve", "request-changes"]);
        match method {
            "pr.capabilities" => {
                let caps = json!({"diff":true,"comment":true,"actions":actions,"mergeMethods":["merge","squash","rebase"],"expectedHeadMergeMethods":["merge","squash","rebase"],"search":false,"labels":true,"review":{"inlineComment":false,"reply":false,"resolve":false,"verdicts":verdicts},"reviewers":{"request":true,"listCandidates":true}});
                let viewer = if self.deny {
                    json!({"actions":[],"comment":false,"resolve":false,"verdicts":[],"requestReviewers":false,"labels":false})
                } else {
                    json!({"actions":actions,"comment":true,"resolve":false,"verdicts":verdicts,"requestReviewers":true,"labels":true})
                };
                Ok(
                    async move { Ok(json!({"capabilities":caps,"viewerPermissions":viewer})) }
                        .boxed(),
                )
            }
            "pr.merge_hold" => Ok(async { Ok(json!({"reason":null})) }.boxed()),
            _ => {
                self.writes
                    .lock()
                    .unwrap()
                    .push((method.to_owned(), input.clone()));
                if self.time_out {
                    Ok(async { Err(Box::new(ForgeError::Timeout) as ForgeBackendError) }.boxed())
                } else {
                    Ok(async { Ok(json!({})) }.boxed())
                }
            }
        }
    }
}

struct Source(CredentialSnapshot);
#[async_trait::async_trait]
impl CredentialSource for Source {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        Ok(self.0.clone())
    }
}

fn forge(fake: Arc<Fake>) -> crate::forge::host::ForgeHostConfig {
    let snapshot = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some("fixture".into()),
            secret_kind: None,
        },
        SecretValue::new("fixture-secret"),
    )
    .unwrap();
    crate::forge::host::ForgeHostConfig {
        service: Some(ForgeService::with_credentials(fake)),
        credential_source: Some(Arc::new(Source(snapshot))),
        ..Default::default()
    }
}

async fn setup(fake: Arc<Fake>, mode: RuntimeMode) -> (Host, Caller, ThreadId, tempfile::TempDir) {
    let (host, codex, dir) = make_host_with_forge(None, None, Some(forge(fake))).await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread_with_mode(&host, &codex, "pr-action", &cwd, mode).await;
    // Keep the engine alive for the whole test (its run stays active).
    std::mem::forget(codex);
    (host, caller, tid, dir)
}

/// What the router does for an approval-gated write: the gate before any key, then the handler.
async fn call(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    if let Err(res) = authorize_extra_write(host, caller, "pull_request.action", &args).await {
        return res;
    }
    handle_host(host, caller, "pull_request.action", args)
        .await
        .expect("pull_request.action is served")
}

fn reason(res: &SurfaceResult) -> String {
    match res {
        SurfaceResult::Error { error } => error.reason.clone(),
        SurfaceResult::NeedsHuman { .. } => "needs_human".into(),
        _ => "ok".into(),
    }
}

#[tokio::test]
async fn each_action_goes_through_the_checked_forge_write() {
    let cases = [
        (
            json!({"url":URL,"action":"merge","headSha":HEAD,"mergeMethod":"squash"}),
            "pr.run_action",
            json!({"action":"merge","headSha":HEAD,"mergeMethod":"squash"}),
        ),
        (
            json!({"url":URL,"action":"rerun_failed_checks","headSha":HEAD}),
            "pr.run_action",
            json!({"action":"rerun-failed-checks","headSha":HEAD}),
        ),
        (
            json!({"url":URL,"action":"ready"}),
            "pr.run_action",
            json!({"action":"ready"}),
        ),
        (
            json!({"url":URL,"action":"draft"}),
            "pr.run_action",
            json!({"action":"draft"}),
        ),
        (
            json!({"repository":"acme/repo","number":42,"action":"close"}),
            "pr.run_action",
            json!({"action":"close"}),
        ),
        (
            json!({"url":URL,"action":"reopen"}),
            "pr.run_action",
            json!({"action":"reopen"}),
        ),
        (
            json!({"url":URL,"action":"approve","headSha":HEAD}),
            "pr.submit_review",
            json!({"verdict":"approve","body":"","comments":[],"expectedHeadSha":HEAD}),
        ),
        (
            json!({"url":URL,"action":"request_changes","headSha":HEAD,"body":"Fix the race."}),
            "pr.submit_review",
            json!({"verdict":"request-changes","body":"Fix the race.","comments":[],"expectedHeadSha":HEAD}),
        ),
        (
            json!({"url":URL,"action":"comment","body":"Looks fine."}),
            "pr.submit_review",
            json!({"verdict":"comment","body":"Looks fine.","comments":[]}),
        ),
        (
            json!({"url":URL,"action":"add_labels","labels":["bug"]}),
            "pr.set_labels",
            json!({"labels":["bug"],"applied":true}),
        ),
        (
            json!({"url":URL,"action":"remove_labels","labels":["bug"]}),
            "pr.set_labels",
            json!({"labels":["bug"],"applied":false}),
        ),
        (
            json!({"url":URL,"action":"request_reviewers","reviewers":[{"id":"octocat"}]}),
            "pr.request_reviewers",
            json!({"reviewers":[{"id":"octocat","kind":"user"}],"requested":true}),
        ),
        (
            json!({"url":URL,"action":"remove_reviewers","reviewers":[{"id":"core","kind":"team"}]}),
            "pr.request_reviewers",
            json!({"reviewers":[{"id":"core","kind":"team"}],"requested":false}),
        ),
    ];
    let fake = Arc::new(Fake::default());
    let (host, caller, tid, _dir) = setup(fake.clone(), RuntimeMode::FullAccess).await;
    for (i, (mut args, method, forge_input)) in cases.into_iter().enumerate() {
        args["clientRequestId"] = json!(format!("k{i}"));
        let res = call(&host, &caller, args.clone()).await;
        let SurfaceResult::Ok { value, .. } = res else {
            panic!("{args}: {res:?}");
        };
        assert_eq!(value["status"], "accepted", "{args}");
        assert_eq!(value["action"], args["action"], "{args}");
        assert_eq!(value["threadId"], json!(tid), "{args}");
        assert_eq!(
            value["pullRequest"],
            json!({"host":"github.com","repository":"acme/repo","number":42})
        );
        let writes = std::mem::take(&mut *fake.writes.lock().unwrap());
        assert_eq!(writes, vec![(method.to_owned(), forge_input)], "{args}");
    }
}

#[tokio::test]
async fn refusals_write_nothing() {
    // The same permission check as the panel: a viewer who may do nothing is refused per action.
    let denied = Arc::new(Fake {
        deny: true,
        ..Default::default()
    });
    let (host, caller, _tid, _dir) = setup(denied.clone(), RuntimeMode::FullAccess).await;
    for args in [
        json!({"url":URL,"action":"merge","headSha":HEAD}),
        json!({"url":URL,"action":"rerun_failed_checks","headSha":HEAD}),
        json!({"url":URL,"action":"ready"}),
        json!({"url":URL,"action":"draft"}),
        json!({"url":URL,"action":"close"}),
        json!({"url":URL,"action":"reopen"}),
        json!({"url":URL,"action":"approve","headSha":HEAD}),
        json!({"url":URL,"action":"request_changes","headSha":HEAD,"body":"b"}),
        json!({"url":URL,"action":"comment","body":"b"}),
        json!({"url":URL,"action":"add_labels","labels":["bug"]}),
        json!({"url":URL,"action":"remove_labels","labels":["bug"]}),
        json!({"url":URL,"action":"request_reviewers","reviewers":[{"id":"octocat"}]}),
        json!({"url":URL,"action":"remove_reviewers","reviewers":[{"id":"octocat"}]}),
    ] {
        let mut args = args;
        args["clientRequestId"] = json!("k");
        let res = call(&host, &caller, args.clone()).await;
        assert_eq!(reason(&res), "not_allowed", "{args}: {res:?}");
    }
    assert!(denied.writes.lock().unwrap().is_empty());

    let fake = Arc::new(Fake::default());
    let (host, caller, _tid, _dir) = setup(fake.clone(), RuntimeMode::FullAccess).await;
    // A head that moved since it was read.
    for args in [
        json!({"url":URL,"action":"merge","headSha":OTHER,"clientRequestId":"k1"}),
        json!({"url":URL,"action":"approve","headSha":OTHER,"clientRequestId":"k2"}),
        json!({"url":URL,"action":"rerun_failed_checks","headSha":OTHER,"clientRequestId":"k3"}),
    ] {
        let res = call(&host, &caller, args.clone()).await;
        assert_eq!(reason(&res), "head_changed", "{args}: {res:?}");
    }
    // Arguments refused before anything runs: a merge without the exact head, or without a named
    // target (the thread's link is never used for merge or close).
    for args in [
        json!({"url":URL,"action":"merge","clientRequestId":"k4"}),
        json!({"url":URL,"action":"merge","headSha":&HEAD[..12],"clientRequestId":"k5"}),
        json!({"action":"merge","headSha":HEAD,"clientRequestId":"k6"}),
        json!({"action":"close","clientRequestId":"k7"}),
        json!({"url":URL,"action":"ready","headSha":HEAD,"clientRequestId":"k8"}),
        json!({"url":URL,"action":"ready","clientRequestId":"k9","stackNumber":1}),
    ] {
        let res = call(&host, &caller, args.clone()).await;
        assert_eq!(reason(&res), "invalid_params", "{args}: {res:?}");
    }
    assert!(fake.writes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_uncertain_write_is_reported_unknown_and_sent_once() {
    let fake = Arc::new(Fake {
        time_out: true,
        ..Default::default()
    });
    let (host, caller, _tid, _dir) = setup(fake.clone(), RuntimeMode::FullAccess).await;
    let res = call(
        &host,
        &caller,
        json!({"url":URL,"action":"merge","headSha":HEAD,"clientRequestId":"k"}),
    )
    .await;
    let SurfaceResult::Error { error } = &res else {
        panic!("{res:?}");
    };
    assert_eq!(error.code, ErrorCode::UnknownOutcome);
    assert_eq!(error.reason, "unknown_outcome");
    assert!(!error.retryable);
    assert_eq!(fake.writes.lock().unwrap().len(), 1);
}

fn handoff_id(res: &SurfaceResult) -> RequestId {
    match res {
        SurfaceResult::NeedsHuman { handoff, .. } => RequestId::new(handoff.handoff_id.clone()),
        other => panic!("expected an approval card, got {other:?}"),
    }
}

fn answer(host: &Host, tid: &ThreadId, id: RequestId, outcome: RequestOutcome) {
    host.append(
        tid,
        vec![LogEvent::RequestResolved(RequestResolved {
            request_id: id,
            outcome,
            option_id: None,
            text: None,
            answers: None,
        })],
    )
    .unwrap();
}

#[tokio::test]
async fn approval_required_merge_is_asked_per_call_and_bound_to_its_arguments() {
    let fake = Arc::new(Fake::default());
    let (host, caller, tid, _dir) = setup(fake.clone(), RuntimeMode::ApprovalRequired).await;
    let merge = json!({"url":URL,"action":"merge","headSha":HEAD,"mergeMethod":"squash","clientRequestId":"m1"});

    // First call: a card, nothing written.
    let asked = call(&host, &caller, merge.clone()).await;
    let id = handoff_id(&asked);
    assert!(fake.writes.lock().unwrap().is_empty());
    // Asking again before an answer points at the same card.
    assert_eq!(handoff_id(&call(&host, &caller, merge.clone()).await), id);
    answer(&host, &tid, id.clone(), RequestOutcome::Accept);

    // The same call now runs once.
    let done = call(&host, &caller, merge.clone()).await;
    assert!(matches!(done, SurfaceResult::Ok { .. }), "{done:?}");
    assert_eq!(fake.writes.lock().unwrap().len(), 1);

    // The approval does not stretch to another head, method, key, or pull request.
    for changed in [
        json!({"url":URL,"action":"merge","headSha":OTHER,"mergeMethod":"squash","clientRequestId":"m1"}),
        json!({"url":URL,"action":"merge","headSha":HEAD,"mergeMethod":"rebase","clientRequestId":"m1"}),
        json!({"url":URL,"action":"merge","headSha":HEAD,"mergeMethod":"squash","clientRequestId":"m2"}),
        json!({"url":"https://github.com/acme/repo/pull/43","action":"merge","headSha":HEAD,"mergeMethod":"squash","clientRequestId":"m1"}),
        json!({"url":URL,"action":"close","clientRequestId":"m1"}),
    ] {
        let res = call(&host, &caller, changed.clone()).await;
        assert_ne!(handoff_id(&res), id, "{changed}");
    }
    assert_eq!(fake.writes.lock().unwrap().len(), 1);

    // A declined merge is refused and writes nothing.
    let other = json!({"url":URL,"action":"merge","headSha":HEAD,"clientRequestId":"m3"});
    let id = handoff_id(&call(&host, &caller, other.clone()).await);
    answer(&host, &tid, id, RequestOutcome::Decline);
    assert_eq!(
        reason(&call(&host, &caller, other).await),
        "capability_denied"
    );
    assert_eq!(fake.writes.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn approval_required_other_actions_use_their_own_grant() {
    let fake = Arc::new(Fake::default());
    let (host, caller, tid, _dir) = setup(fake.clone(), RuntimeMode::ApprovalRequired).await;
    // An accepted pull_request.link approval (pr.open) does not let the agent change a PR.
    let link = authorize_extra_write(&host, &caller, "pull_request.link", &json!({"url":URL}))
        .await
        .expect_err("link asks");
    answer(&host, &tid, handoff_id(&link), RequestOutcome::Accept);
    assert!(
        authorize_extra_write(&host, &caller, "pull_request.link", &json!({"url":URL}))
            .await
            .is_ok()
    );
    let ready = json!({"url":URL,"action":"ready","clientRequestId":"r1"});
    let id = handoff_id(&call(&host, &caller, ready.clone()).await);
    assert!(fake.writes.lock().unwrap().is_empty());

    // Once pr.write is approved, every non-destructive action runs under it in this run.
    answer(&host, &tid, id, RequestOutcome::Accept);
    assert!(matches!(
        call(&host, &caller, ready).await,
        SurfaceResult::Ok { .. }
    ));
    let labels = json!({"url":URL,"action":"add_labels","labels":["bug"],"clientRequestId":"r2"});
    assert!(matches!(
        call(&host, &caller, labels).await,
        SurfaceResult::Ok { .. }
    ));
    // ...but never a merge, which still asks for itself.
    let merge = json!({"url":URL,"action":"merge","headSha":HEAD,"clientRequestId":"r3"});
    handoff_id(&call(&host, &caller, merge).await);
    assert_eq!(fake.writes.lock().unwrap().len(), 2);
}
