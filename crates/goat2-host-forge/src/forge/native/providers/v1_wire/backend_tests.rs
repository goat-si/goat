//! [WireBackend] against a scripted provider: the helper server's rules and the host decoders.

use std::{
    num::NonZeroU32,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use goat2_contracts::{PullRequestInvolvement, PullRequestListState};
use serde_json::{Value, json};

use super::super::super::{
    ForgeMethod, NativeConfigError, NativeContext, NativeProvider, NativeSelection, Route,
    RouterForgeBackend,
};
use super::{Admitted, ChangeRequest, WireCall, WireProvider, backend, frames, to_summary};
use crate::forge::{
    DispatchFence, ExecutionContext, ForgeError, ForgeOperation, ForgeRead, PrReadParams,
    PullRequestListRef, PullRequestRef, ScopedForgeBackend, State,
    credentials::{CredentialIdentity, CredentialMetadata, CredentialSnapshot},
};
use crate::secrets::SecretValue;

const TOKEN: &str = "wire-backend-token-CANARY";

type Script = Box<dyn Fn(&str, &Value) -> Result<Value, ForgeError> + Send + Sync>;

struct Scripted {
    script: Script,
    calls: Mutex<Vec<(String, Value)>>,
}

impl Scripted {
    fn new(
        script: impl Fn(&str, &Value) -> Result<Value, ForgeError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            script: Box::new(script),
            calls: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl WireProvider for Scripted {
    fn kind(&self) -> NativeProvider {
        NativeProvider::Bitbucket
    }
    async fn call(&self, call: WireCall<'_>) -> Result<Value, ForgeError> {
        self.calls
            .lock()
            .unwrap()
            .push((call.method.to_owned(), call.params.clone()));
        (self.script)(call.method, call.params)
    }
    async fn status(
        &self,
        _cwd: Option<&str>,
        _credential: &Admitted,
    ) -> Result<Value, ForgeError> {
        Ok(json!({"kind": "bitbucket"}))
    }
}

fn snapshot() -> CredentialSnapshot {
    CredentialSnapshot::external(
        CredentialMetadata {
            provider: "bitbucket".into(),
            origin: "https://forge.example".into(),
            account: Some("octo".into()),
            secret_kind: Some(crate::forge::credentials::SecretKind::AccessToken),
        },
        SecretValue::new(TOKEN),
    )
    .unwrap()
}

fn identity() -> CredentialIdentity {
    snapshot().identity().clone()
}

fn admitted() -> Admitted {
    Admitted::new(identity(), SecretValue::new(TOKEN))
}

fn fence(invalidated: bool) -> DispatchFence {
    DispatchFence {
        snapshot: snapshot(),
        state: Arc::new(Mutex::new(State::default())),
        invalidated: Arc::new(AtomicBool::new(invalidated)),
    }
}

fn request(number: u32) -> PullRequestRef {
    PullRequestRef {
        cwd: "/repo".into(),
        host: "forge.example".into(),
        repository: "acme/web".into(),
        number: NonZeroU32::new(number).unwrap(),
    }
}

fn summary(number: u64, updated_at: &str) -> Value {
    let change = ChangeRequest {
        number,
        title: "Fix".into(),
        url: format!("https://forge.example/acme/web/pull-requests/{number}"),
        head_branch: "feature".into(),
        base_branch: "main".into(),
        state: "open".into(),
        updated_at: Some(updated_at.into()),
        ..ChangeRequest::default()
    };
    to_summary(
        "forge.example",
        "acme/web",
        number,
        &change,
        "2026-12-11T00:00:00.000Z",
    )
    .unwrap()
}

fn context(operation: ForgeOperation) -> ExecutionContext {
    ExecutionContext {
        execution: "local".into(),
        operation,
    }
}

async fn write(provider: Scripted, method: &str) -> (Result<Value, ForgeError>, Vec<String>) {
    let backend = backend(provider);
    let value = SecretValue::new(TOKEN);
    let result = match backend.dispatch_pr_write(
        &request(7),
        method,
        &json!({}),
        &identity(),
        Some(&value),
        fence(false),
    ) {
        Ok(future) => future
            .await
            .map_err(|error| *error.downcast::<ForgeError>().unwrap()),
        Err(error) => Err(*error.downcast::<ForgeError>().unwrap()),
    };
    let calls = backend
        .provider()
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(m, _)| m.clone())
        .collect();
    (result, calls)
}

#[tokio::test]
async fn any_failure_after_a_mutation_is_an_unknown_outcome() {
    for error in [
        ForgeError::NotFound,
        ForgeError::RateLimited { retry_at: Some(1) },
        ForgeError::Unavailable,
        ForgeError::BadRequest,
    ] {
        let (result, calls) = write(Scripted::new(move |_, _| Err(error)), "pr.comment").await;
        assert_eq!(result, Err(ForgeError::Transport), "{error:?}");
        assert_eq!(calls, ["pr.comment"]);
    }
    let (result, _) = write(
        Scripted::new(|_, _| Err(ForgeError::WritePrecondition)),
        "pr.run_action",
    )
    .await;
    assert_eq!(result, Err(ForgeError::WritePrecondition));
    // A read-only write keeps its own error.
    let (result, _) = write(
        Scripted::new(|_, _| Err(ForgeError::NotFound)),
        "pr.capabilities",
    )
    .await;
    assert_eq!(result, Err(ForgeError::NotFound));
    let (result, _) = write(
        Scripted::new(|_, _| Err(ForgeError::BadRequest)),
        "pr.capabilities",
    )
    .await;
    assert_eq!(result, Err(ForgeError::Transport));
}

#[tokio::test]
async fn github_only_and_unknown_write_methods_never_reach_the_provider() {
    for method in [
        "issue.create",
        "pr.set_assignees",
        "pr.milestone_candidates",
        "pr.watch_fingerprints",
    ] {
        let (result, calls) = write(Scripted::new(|_, _| Ok(json!({}))), method).await;
        assert_eq!(result, Err(ForgeError::Unavailable), "{method}");
        assert!(calls.is_empty());
    }
    let (result, calls) = write(Scripted::new(|_, _| Ok(json!({}))), "pr.delete_everything").await;
    assert_eq!(result, Err(ForgeError::BadRequest));
    assert!(calls.is_empty());
    let backend = backend(Scripted::new(|_, _| Ok(json!({}))));
    let value = SecretValue::new(TOKEN);
    let refused = backend.dispatch_pr_write(
        &request(7),
        "pr.comment",
        &json!({"number": 8, "body": "x"}),
        &identity(),
        Some(&value),
        fence(false),
    );
    assert_eq!(
        *refused.err().unwrap().downcast::<ForgeError>().unwrap(),
        ForgeError::BadRequest
    );
}

#[tokio::test]
async fn write_params_are_the_helpers_and_results_never_echo_the_token() {
    let (result, _) = write(
        Scripted::new(|_, _| Ok(json!({"note": format!("x{TOKEN}y")}))),
        "pr.capabilities",
    )
    .await;
    assert_eq!(result, Err(ForgeError::Transport));
    let backend = backend(Scripted::new(|_, _| Ok(json!({}))));
    let value = SecretValue::new(TOKEN);
    let answer = backend
        .dispatch_pr_write(
            &request(7),
            "pr.comment",
            &json!({"body": "hi"}),
            &identity(),
            Some(&value),
            fence(false),
        )
        .unwrap()
        .await
        .unwrap();
    assert_eq!(answer, json!({}));
    let calls = backend.provider().calls.lock().unwrap().clone();
    assert_eq!(
        calls[0].1,
        json!({"body": "hi", "cwd": "/repo", "host": "forge.example", "repository": "acme/web", "number": 7})
    );
}

#[tokio::test]
async fn a_run_action_summary_must_name_the_requested_pull_request() {
    let (result, _) = write(
        Scripted::new(|_, _| Ok(json!({"summary": summary(8, "2026-01-01T00:00:00Z")}))),
        "pr.run_action",
    )
    .await;
    assert_eq!(result, Err(ForgeError::Transport));
    let (result, _) = write(
        Scripted::new(|_, _| Ok(json!({"summary": summary(7, "2026-01-01T00:00:00Z")}))),
        "pr.run_action",
    )
    .await;
    assert!(result.is_ok());
}

#[tokio::test]
async fn an_invalidated_fence_stops_the_call_before_the_provider() {
    let backend = backend(Scripted::new(|_, _| Ok(summary(7, "2026-01-01T00:00:00Z"))));
    let value = SecretValue::new(TOKEN);
    let error = backend
        .dispatch_operation(
            &request(7),
            &context(ForgeOperation::PullRequestSummary),
            &identity(),
            Some(&value),
            fence(true),
        )
        .unwrap()
        .await
        .unwrap_err();
    assert_eq!(
        *error.downcast::<ForgeError>().unwrap(),
        ForgeError::Invalidated
    );
    assert!(backend.provider().calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn summaries_are_decoded_by_the_host_validator() {
    let backend = backend(Scripted::new(|_, params| {
        let number = params["number"].as_u64().unwrap();
        Ok(summary(
            if number == 9 { 10 } else { number },
            "2026-01-01T00:00:00Z",
        ))
    }));
    let value = SecretValue::new(TOKEN);
    let ctx = context(ForgeOperation::PullRequestSummary);
    let read = backend
        .dispatch_operation(&request(7), &ctx, &identity(), Some(&value), fence(false))
        .unwrap()
        .await
        .unwrap();
    assert!(matches!(read, ForgeRead::Summary(summary) if summary.number.get() == 7));
    let error = backend
        .dispatch_operation(&request(9), &ctx, &identity(), Some(&value), fence(false))
        .unwrap()
        .await
        .unwrap_err();
    assert_eq!(
        *error.downcast::<ForgeError>().unwrap(),
        ForgeError::Transport
    );
    // Operations neither helper adapter serves are refused before any call.
    for operation in [
        ForgeOperation::PullRequestDeployments,
        ForgeOperation::IssueGet,
    ] {
        let refused = backend.dispatch_operation(
            &request(7),
            &context(operation),
            &identity(),
            Some(&value),
            fence(false),
        );
        assert_eq!(
            *refused.err().unwrap().downcast::<ForgeError>().unwrap(),
            ForgeError::Unavailable
        );
    }
    let refused = backend.dispatch_pr_read(
        &request(7),
        &PrReadParams::ViewedFiles,
        &ctx,
        &identity(),
        Some(&value),
        fence(false),
    );
    assert_eq!(
        *refused.err().unwrap().downcast::<ForgeError>().unwrap(),
        ForgeError::Unavailable
    );
}

fn file(name: &str, bytes: usize) -> String {
    format!("diff --git a/{name} b/{name}\n+{}\n", "x".repeat(bytes))
}

#[tokio::test]
async fn a_diff_over_one_frame_is_served_in_whole_files_and_resumes_from_its_cursor() {
    let patch = [file("a", 400_000), file("b", 400_000), file("c", 400_000)].concat();
    let page = json!({"patch": patch, "truncated": false, "nextCursor": "provider-2", "omittedFileStats": [{"path": "z", "additions": 1, "deletions": 0}]});
    let served = page.clone();
    let backend = backend(Scripted::new(move |_, _| Ok(served.clone())));
    let credential = admitted();
    let params = json!({"cwd": "/repo", "host": "forge.example", "repository": "acme/web", "number": 7, "cursor": "provider-1"});
    let first = backend
        .rpc("pr.diff", params.clone(), &credential)
        .await
        .unwrap();
    assert_eq!(
        first["patch"],
        json!([file("a", 400_000), file("b", 400_000)].concat())
    );
    assert!(first["omittedFileStats"].is_array());
    let cursor = first["nextCursor"].as_str().unwrap().to_owned();
    assert!(cursor.starts_with("goat2-diff-v1:"));
    let mut resumed = params.clone();
    resumed["cursor"] = json!(cursor);
    let second = backend
        .rpc("pr.diff", resumed.clone(), &credential)
        .await
        .unwrap();
    assert_eq!(second["patch"], json!(file("c", 400_000)));
    assert_eq!(second["nextCursor"], "provider-2");
    assert!(second.get("omittedFileStats").is_none());
    // The provider was asked for the page the cursor continues, not for the private cursor.
    let calls = backend.provider().calls.lock().unwrap().clone();
    assert_eq!(calls[1].1["cursor"], "provider-1");
    // A cursor for another request, or a tampered one, is refused like the helper's bad_request.
    let mut other = resumed.clone();
    other["number"] = json!(8);
    assert_eq!(
        backend.rpc("pr.diff", other, &credential).await,
        Err(ForgeError::Transport)
    );
    let mut tampered = resumed;
    tampered["cursor"] = json!("goat2-diff-v1:e30");
    assert_eq!(
        backend.rpc("pr.diff", tampered, &credential).await,
        Err(ForgeError::Transport)
    );
}

#[tokio::test]
async fn an_oversized_timeline_drops_hunks_then_refuses() {
    let big = "y".repeat(frames::MAX_REVIEW_HUNK_BYTES - 10);
    let comments: Vec<Value> = (0..20)
        .map(|i| json!({"id": i.to_string(), "diffHunk": big, "originalLine": 1}))
        .collect();
    let timeline = json!({"comments": [], "commentCount": 0, "commentsTruncated": false, "reviewThreads": [{"comments": comments}], "commits": []});
    let backend = backend(Scripted::new(move |_, _| Ok(timeline.clone())));
    let answer = backend
        .rpc("pr.timeline", json!({}), &admitted())
        .await
        .unwrap();
    let kept = answer["reviewThreads"][0]["comments"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|c| c.get("diffHunk").is_some())
        .count();
    assert!(kept > 0 && kept < 20, "{kept}");
    let huge =
        json!({"comments": [{"body": "z".repeat(frames::MAX_FRAME_LENGTH)}], "reviewThreads": []});
    let backend = super::backend(Scripted::new(move |_, _| Ok(huge.clone())));
    assert_eq!(
        backend.rpc("pr.timeline", json!({}), &admitted()).await,
        Err(ForgeError::PayloadTooLarge)
    );
}

#[tokio::test]
async fn a_list_page_over_one_frame_is_trimmed_with_a_cursor_the_host_accepts() {
    let backend = backend(Scripted::new(|_, params| {
        let items: Vec<Value> = (1..=5)
            .map(|n| {
                let mut item = summary(n, &format!("2026-01-0{}T00:00:00Z", 6 - n));
                item["title"] = json!("t".repeat(300_000));
                item
            })
            .collect();
        Ok(
            json!({"scopeId": params["scopeId"], "host": "forge.example", "repository": "acme/web", "items": items, "truncated": false, "continues": false}),
        )
    }));
    let value = SecretValue::new(TOKEN);
    let list = PullRequestListRef {
        cwd: "/repo".into(),
        host: "forge.example".into(),
        repository: "acme/web".into(),
        query: None,
        author: None,
        draft: None,
        review: None,
        checks: None,
        labels: None,
        state: PullRequestListState::Open,
        involvement: PullRequestInvolvement::All,
        limit: 10,
        cursor: None,
    };
    let read = backend
        .dispatch_list(
            &list,
            &context(ForgeOperation::PullRequestList),
            &identity(),
            Some(&value),
            fence(false),
        )
        .unwrap()
        .await
        .unwrap();
    let ForgeRead::List(page) = read else {
        panic!("not a list")
    };
    assert_eq!(page.items.len(), 3);
    assert!(page.truncated && page.continues);
    let cursor = page.next_cursor.unwrap();
    assert_eq!(cursor.updated_before, "2026-01-03T00:00:00Z");
    assert_eq!(cursor.delivered, 3);
    // The trimmed cursor carries the same scope hash the host computed for the request.
    let again = PullRequestListRef {
        cursor: Some(cursor),
        ..list
    };
    assert!(
        backend
            .dispatch_list(
                &again,
                &context(ForgeOperation::PullRequestList),
                &identity(),
                Some(&value),
                fence(false)
            )
            .is_ok()
    );
}

#[test]
fn selecting_the_lane_providers_routes_them_natively_and_leaves_the_rest_on_the_helper() {
    let selection: Result<NativeSelection, NativeConfigError> = Ok(NativeSelection::of([
        NativeProvider::AzureDevops,
        NativeProvider::Bitbucket,
    ]));
    let router = RouterForgeBackend::from_selection(None, selection, &NativeContext::default());
    assert_eq!(
        router.route("azure-devops"),
        Route::Native(NativeProvider::AzureDevops)
    );
    assert_eq!(
        router.route("bitbucket"),
        Route::Native(NativeProvider::Bitbucket)
    );
    assert_eq!(router.route("github"), Route::Helper);
    let router = RouterForgeBackend::from_selection(
        None,
        Ok(NativeSelection::helper_only()),
        &NativeContext::default(),
    );
    assert_eq!(router.route("bitbucket"), Route::Helper);
}

#[tokio::test]
async fn the_helper_servers_provider_rules_refuse_before_the_provider() {
    let cases = [
        (
            "pr.run_action",
            json!({"action": "close", "headSha": "abc"}),
            ForgeError::WritePrecondition,
        ),
        (
            "pr.run_action",
            json!({"action": "merge", "headSha": "abc", "stackNumber": 2}),
            ForgeError::WritePrecondition,
        ),
        (
            "pr.run_action",
            json!({"action": "dismiss-review", "reviewId": "1", "message": "m"}),
            ForgeError::Transport,
        ),
        (
            "pr.run_action",
            json!({"action": "rerun-all-checks"}),
            ForgeError::Transport,
        ),
        (
            "pr.submit_review",
            json!({"verdict": "approve", "body": "", "comments": [], "revision": {"headSha": "a"}}),
            ForgeError::WritePrecondition,
        ),
        (
            "pr.update_comment",
            json!({"commentId": "1", "kind": "delete-issue-comment", "body": ""}),
            ForgeError::Transport,
        ),
    ];
    for (method, input, expected) in cases {
        let backend = backend(Scripted::new(|_, _| Ok(json!({}))));
        let answer = backend.rpc(method, input.clone(), &admitted()).await;
        assert_eq!(answer, Err(expected), "{method} {input}");
        assert!(backend.provider().calls.lock().unwrap().is_empty());
    }
    let backend = backend(Scripted::new(|_, _| Ok(json!({}))));
    let merge = json!({"action": "merge", "headSha": "abc", "mergeMethod": "squash"});
    assert!(
        backend
            .rpc("pr.run_action", merge, &admitted())
            .await
            .is_ok()
    );
}

/// A provider that hands one request per step to the transport through [Admitted::before_send],
/// and replaces the credential (the fence turns stale) just before step `invalidate_at`.
struct Steps {
    steps: Vec<ForgeMethod>,
    invalidate_at: Option<usize>,
    stale: Arc<AtomicBool>,
    delay: Option<std::time::Duration>,
    sent: Arc<Mutex<Vec<ForgeMethod>>>,
}

#[async_trait]
impl WireProvider for Steps {
    fn kind(&self) -> NativeProvider {
        NativeProvider::Bitbucket
    }
    async fn call(&self, call: WireCall<'_>) -> Result<Value, ForgeError> {
        if let Some(delay) = self.delay {
            // discipline-allow: test-fixed-sleep paused tokio clock; no child, the deadline under test is virtual.
            tokio::time::sleep(delay).await;
        }
        for (index, method) in self.steps.iter().enumerate() {
            if self.invalidate_at == Some(index) {
                self.stale.store(true, Ordering::SeqCst);
            }
            call.credential.before_send(*method)?;
            self.sent.lock().unwrap().push(*method);
        }
        Ok(json!({}))
    }
    async fn status(
        &self,
        _cwd: Option<&str>,
        _credential: &Admitted,
    ) -> Result<Value, ForgeError> {
        Ok(json!({"kind": "bitbucket"}))
    }
}

async fn run_steps(
    method: &str,
    steps: Vec<ForgeMethod>,
    invalidate_at: Option<usize>,
    delay: Option<std::time::Duration>,
) -> (Result<Value, ForgeError>, Vec<ForgeMethod>) {
    let stale = Arc::new(AtomicBool::new(false));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let backend = backend(Steps {
        steps,
        invalidate_at,
        stale: stale.clone(),
        delay,
        sent: sent.clone(),
    });
    let fence = DispatchFence {
        snapshot: snapshot(),
        state: Arc::new(Mutex::new(State::default())),
        invalidated: stale,
    };
    let value = SecretValue::new(TOKEN);
    let input = json!({"body": "hi"});
    let result = match backend.dispatch_pr_write(
        &request(7),
        method,
        &input,
        &identity(),
        Some(&value),
        fence,
    ) {
        Ok(future) => future
            .await
            .map_err(|error| *error.downcast::<ForgeError>().unwrap()),
        Err(error) => Err(*error.downcast::<ForgeError>().unwrap()),
    };
    let sent = sent.lock().unwrap().clone();
    (result, sent)
}

#[tokio::test]
async fn the_fence_is_checked_again_before_every_upstream_request() {
    // Replaced before the write left: nothing was applied, so the answer is Invalidated.
    let (result, sent) = run_steps("pr.comment", vec![ForgeMethod::Post], Some(0), None).await;
    assert_eq!((result, sent), (Err(ForgeError::Invalidated), vec![]));
    // Replaced while a preliminary read was out: the write never leaves.
    let (result, sent) = run_steps(
        "pr.request_reviewers",
        vec![ForgeMethod::Get, ForgeMethod::Put],
        Some(1),
        None,
    )
    .await;
    assert_eq!(
        (result, sent),
        (Err(ForgeError::Invalidated), vec![ForgeMethod::Get])
    );
    // Replaced after a first write left: the outcome is unknown (the helper's result_unknown).
    let (result, sent) = run_steps(
        "pr.submit_review",
        vec![ForgeMethod::Post, ForgeMethod::Post],
        Some(1),
        None,
    )
    .await;
    assert_eq!(
        (result, sent),
        (Err(ForgeError::Transport), vec![ForgeMethod::Post])
    );
    // A current fence lets every step through.
    let (result, sent) = run_steps(
        "pr.submit_review",
        vec![ForgeMethod::Post, ForgeMethod::Post],
        None,
        None,
    )
    .await;
    assert_eq!(
        (result, sent),
        (Ok(json!({})), vec![ForgeMethod::Post, ForgeMethod::Post])
    );
}

#[tokio::test(start_paused = true)]
async fn a_mutation_past_the_call_budget_is_an_unknown_outcome_and_a_read_a_timeout() {
    let slow = Some(backend::CALL_TIMEOUT * 2);
    let (result, _) = run_steps("pr.comment", vec![ForgeMethod::Post], None, slow).await;
    assert_eq!(result, Err(ForgeError::Transport));
    let (result, _) = run_steps("pr.capabilities", vec![ForgeMethod::Get], None, slow).await;
    assert_eq!(result, Err(ForgeError::Timeout));
}

// Step 6A: a write the transport's connector fence refused was never written, so a call whose
// only mutation was refused still answers Invalidated (not an unknown outcome), while one that
// already wrote stays a mutation that left.
#[test]
fn a_write_refused_by_the_transport_fence_does_not_count_as_written() {
    let credential = admitted();
    credential.before_send(ForgeMethod::Get).unwrap();
    assert!(!credential.wrote());
    credential.before_send(ForgeMethod::Post).unwrap();
    assert!(credential.wrote());
    credential.not_sent(ForgeMethod::Post);
    assert!(!credential.wrote(), "the refused write never left");
    credential.before_send(ForgeMethod::Put).unwrap();
    credential.before_send(ForgeMethod::Delete).unwrap();
    credential.not_sent(ForgeMethod::Delete);
    assert!(
        credential.wrote(),
        "the PUT left before the DELETE was refused"
    );
    credential.not_sent(ForgeMethod::Get);
    assert!(credential.wrote());
}
