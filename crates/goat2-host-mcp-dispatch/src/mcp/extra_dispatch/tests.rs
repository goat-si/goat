use crate::HostMcp as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, EngineConfig, InputMode, LaunchLineage, LaunchLineageKind, LaunchLineageVia,
    ModelSelection, ProjectText, RuntimeMode, ThreadKind,
};

use super::test_support::*;
use super::*;
use crate::core::HostOptions;
use crate::core::commands::{NewThread, create_thread};
use crate::cua::desk::HostDesk;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

async fn start_thread_with_text(
    host: &Host,
    codex: &FakeEngine,
    key: &str,
    cwd: &str,
    parent: Option<ThreadId>,
    text: &str,
) -> (ThreadId, Caller) {
    start_thread_with_parent_and_mode(host, codex, key, cwd, parent, text, RuntimeMode::FullAccess)
        .await
}

async fn resolve_approval(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &str,
    outcome: RequestOutcome,
    key: &str,
) {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: format!("req-{key}"),
        client_request_id: format!("ckey-{key}"),
        thread_id: thread_id.clone(),
        request_id: RequestId::new(request_id),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
}

fn sample_code_cell(
    path: &str,
    step_index: u32,
    fingerprint: &str,
) -> crate::api::ActiveCodeCellCall {
    crate::api::ActiveCodeCellCall {
        cell_id: format!("cell-{step_index}"),
        lineage_id: "lineage-test-1".to_owned(),
        step_index,
        path: path.to_owned(),
        fingerprint: fingerprint.to_owned(),
        call_line: Some(1),
        approval_args: Some("{}".to_owned()),
        completed_steps: Vec::new(),
        redacted_script: Arc::new(format!("await goat.call({path:?}, {{}});")),
    }
}

async fn start_thread(host: &Host, codex: &FakeEngine, key: &str, cwd: &str) -> (ThreadId, Caller) {
    start_thread_with_mode(host, codex, key, cwd, RuntimeMode::FullAccess).await
}

/// Ends the thread's running turn and waits until it is idle: a pull request watch update
/// waits while a turn runs and reaches the thread only after it.
async fn end_turn(host: &Host, codex: &FakeEngine, tid: &ThreadId) {
    let start = Instant::now();
    // A run that is still starting shows as Queued with no active run yet.
    while host.store().card(tid).is_some_and(|card| {
        card.active_run_id.is_some()
            || matches!(
                card.status,
                goat2_contracts::ThreadStatus::Queued | goat2_contracts::ThreadStatus::Running
            )
    }) {
        // The engine may not have taken a just-started turn yet: ask again until it ends.
        let _ = codex.finish_turn(tid, "done");
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the run never ended"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The MCP caller of the thread's current run (a watch update started a new one).
async fn current_caller(host: &Host, codex: &FakeEngine, tid: &ThreadId) -> Caller {
    let start = Instant::now();
    loop {
        let token = codex.calls().into_iter().rev().find_map(|c| match c {
            crate::engine::fake::FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == tid => Some(mcp_token),
            _ => None,
        });
        if let Some(grant) = token.and_then(|token| host.mcp().grant(&token))
            && let Ok(caller) = host.mcp().caller(&grant).await
            && host
                .store()
                .card(tid)
                .is_some_and(|card| card.active_run_id.as_ref() == Some(&caller.run_id))
        {
            return caller;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "no caller for the current run"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// Holds the thread's queue with no run (as a provider sign-out does, watches kept): a watch
/// update then queues as it did before updates waited for the turn.
async fn hold_queue(host: &Host, tid: &ThreadId) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    assert!(host.send(tid, crate::core::actor::Msg::StopForProviderLogout(tx)));
    assert!(rx.await.unwrap(), "the thread held its queue");
}

#[test]
fn parse_pr_url_handles_github_gitlab_and_rejects_malformed() {
    let gh = parse_pr_url("https://github.com/acme/goat/pull/42/files").unwrap();
    assert_eq!(gh.host, "github.com");
    assert_eq!(gh.repository, "acme/goat");
    assert_eq!(gh.number.get(), 42);
    assert_eq!(gh.canonical_url, "https://github.com/acme/goat/pull/42");

    let gl = parse_pr_url("https://gitlab.example.com/group/sub/repo/-/merge_requests/19").unwrap();
    assert_eq!(gl.host, "gitlab.example.com");
    assert_eq!(gl.repository, "group/sub/repo");
    assert_eq!(gl.number.get(), 19);

    assert!(parse_pr_url("not-a-url").is_err());
    assert!(parse_pr_url("ftp://github.com/acme/goat/pull/42").is_err());
    assert!(parse_pr_url("https://github.com/acme/goat/pull/0").is_err());
    assert!(parse_pr_url("https://github.com/acme/goat/issues/10").is_err());
}

#[test]
fn safe_review_task_filename_rejects_path_traversal_and_is_case_safe() {
    let a = safe_review_task_filename("task_review-1").unwrap();
    let b = safe_review_task_filename("task_review-2").unwrap();
    let upper = safe_review_task_filename("TASK_REVIEW-1").unwrap();
    assert!(a.ends_with(".json"));
    assert_ne!(a, b);
    assert_ne!(a, upper);
    assert!(safe_review_task_filename("../escape").is_err());
    assert!(safe_review_task_filename("a/b").is_err());
    assert!(safe_review_task_filename("a\\b").is_err());
    assert!(safe_review_task_filename("").is_err());
}

#[tokio::test]
async fn review_findings_record_replay_ownership_and_export() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (parent_tid, caller) = start_thread(&host, &codex, "rev-parent", &cwd).await;
    let (review_tid, _review_caller) = start_thread_with_text(
        &host,
        &codex,
        "rev-child",
        &cwd,
        Some(parent_tid.clone()),
        "Act as the review sub-agent for this task. Review changes.",
    )
    .await;
    let (foreign_tid, _) = start_thread(&host, &codex, "foreign-rev-thread", &cwd).await;

    let make_entry = |task_id: &str, req_id: &str| {
        json!({
            "taskId": task_id,
            "entries": [
                {
                    "kind": "decision",
                    "findingId": "f-1",
                    "severity": "high",
                    "cites": "src/lib.rs:10",
                    "summary": "Unchecked unwrap on user input.",
                    "decision": "rebutted",
                    "evidence": { "kind": "location", "ref": "src/lib.rs:10" }
                }
            ],
            "clientRequestId": req_id
        })
    };

    // Refuses non-review thread with not_a_review_task.
    let non_review = handle_host(
        &host,
        &caller,
        "review_findings.record",
        make_entry(parent_tid.as_str(), "req-non-review"),
    )
    .await
    .unwrap();
    assert!(matches!(
        non_review,
        SurfaceResult::Error { ref error } if error.reason == "not_a_review_task"
    ));

    // Refuses rebutting a high/critical finding without non-null evidence.
    let missing_evidence = handle_host(
        &host,
        &caller,
        "review_findings.record",
        json!({
            "taskId": review_tid,
            "entries": [
                {
                    "kind": "decision",
                    "findingId": "f-missing-ev",
                    "severity": "critical",
                    "cites": "src/lib.rs:12",
                    "summary": "Critical bug.",
                    "decision": "rebutted",
                    "evidence": null
                }
            ],
            "clientRequestId": "req-no-ev"
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        missing_evidence,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
    ));

    // Refuses foreign thread taskId on both record and export.
    let denied_rec = handle_host(
        &host,
        &caller,
        "review_findings.record",
        make_entry(foreign_tid.as_str(), "req-foreign"),
    )
    .await
    .unwrap();
    assert!(matches!(
        denied_rec,
        SurfaceResult::Error { ref error } if error.reason == "not_your_child"
    ));
    let denied_exp = handle_host(
        &host,
        &caller,
        "review_findings.export",
        json!({ "taskId": foreign_tid }),
    )
    .await
    .unwrap();
    assert!(matches!(
        denied_exp,
        SurfaceResult::Error { ref error } if error.reason == "not_your_child"
    ));

    // Refuses stale/ended run via fence(caller).
    let mut stale_caller = caller.clone();
    stale_caller.run_id = goat2_contracts::RunId::new("run_ended");
    let fenced = handle_host(
        &host,
        &stale_caller,
        "review_findings.record",
        make_entry(review_tid.as_str(), "req-stale"),
    )
    .await
    .unwrap();
    assert!(matches!(
        fenced,
        SurfaceResult::Error { ref error } if error.reason == "no_active_run"
    ));

    let input = make_entry(review_tid.as_str(), "req-1");
    let first = handle_host(&host, &caller, "review_findings.record", input.clone())
        .await
        .unwrap();
    assert!(first.is_ok(), "{first:?}");
    let SurfaceResult::Ok { value: v1, .. } = first else {
        unreachable!()
    };
    assert_eq!(v1["findings"].as_array().unwrap().len(), 1);
    assert_eq!(v1["reviewLedger"].as_array().unwrap().len(), 1);

    // Persisted item is visible on the task thread's UI timeline log.
    let task_lines = host.store().read_after(&review_tid, 0).unwrap();
    assert!(
        task_lines.iter().any(|l| matches!(
            &l.event,
            LogEvent::ItemCompleted(ic)
                if matches!(
                    &ic.item.body,
                    TurnItemBody::DynamicTool { tool_name: Some(name), .. }
                        if name == "goat_review_findings_record"
                )
        )),
        "review_findings.record must append a UI-visible ItemCompleted event to the task log"
    );

    // Idempotent replay with same clientRequestId must not duplicate entries.
    let replay = handle_host(&host, &caller, "review_findings.record", input)
        .await
        .unwrap();
    let SurfaceResult::Ok { value: v2, .. } = replay else {
        panic!("expected ok replay: {replay:?}");
    };
    assert_eq!(v2["reviewLedger"].as_array().unwrap().len(), 1);

    // Record follow-up outcome on rebutted finding -> LaterConfirmed.
    let outcome_res = handle_host(
        &host,
        &caller,
        "review_findings.record",
        json!({
            "taskId": review_tid,
            "entries": [
                {
                    "kind": "outcome",
                    "findingId": "f-1",
                    "link": { "kind": "commit", "ref": "abc123" }
                }
            ],
            "clientRequestId": "req-2"
        }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: v3, .. } = outcome_res else {
        panic!("expected ok outcome: {outcome_res:?}");
    };
    assert_eq!(v3["reviewLedger"].as_array().unwrap().len(), 2);
    assert_eq!(
        v3["findings"][0]["latestOutcome"]["outcome"],
        json!("later_confirmed")
    );

    // Export matches persisted state and includes JSONL output with model metadata.
    let exported = handle_host(
        &host,
        &caller,
        "review_findings.export",
        json!({ "taskId": review_tid }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: ve, .. } = exported else {
        panic!("expected ok export: {exported:?}");
    };
    assert_eq!(ve["count"], json!(1));
    assert_eq!(ve["reviewLedger"].as_array().unwrap().len(), 2);
    let jsonl = ve["jsonl"].as_str().expect("jsonl string");
    let lines: Vec<Value> = jsonl
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["taskId"], json!(review_tid));
    assert_eq!(lines[0]["parentThreadId"], json!(parent_tid));
    assert_eq!(lines[0]["role"], json!("review"));
    assert!(lines[0]["reviewerModel"].is_object());
    assert!(lines[0]["authorModel"].is_object());

    // Cross-task export with `{ from, to }` omits out-of-window entries and rejects from >= to.
    let cross = handle_host(
        &host,
        &caller,
        "review_findings.export",
        json!({ "from": "2020-01-01", "to": "2099-01-01" }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: vc, .. } = cross else {
        panic!("expected ok cross-task export: {cross:?}");
    };
    assert_eq!(vc["count"], json!(1));

    let empty_window = handle_host(
        &host,
        &caller,
        "review_findings.export",
        json!({ "from": "2000-01-01", "to": "2001-01-01" }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: vempty, .. } = empty_window else {
        panic!("expected ok empty window export: {empty_window:?}");
    };
    assert_eq!(vempty["count"], json!(0));
    assert_eq!(vempty["jsonl"], json!(""));

    let inverted = handle_host(
        &host,
        &caller,
        "review_findings.export",
        json!({ "from": "2026-06-01", "to": "2026-06-01" }),
    )
    .await
    .unwrap();
    assert!(matches!(
        inverted,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
    ));

    // Corrupt ledger file must surface storage_failed rather than silently overwriting.
    let fname = safe_review_task_filename(review_tid.as_str()).unwrap();
    let ledger_path = host
        .options()
        .data_dir
        .join(REVIEW_FINDINGS_DIR)
        .join(fname);
    std::fs::write(&ledger_path, "{corrupt json").unwrap();
    let corrupt = handle_host(
        &host,
        &caller,
        "review_findings.export",
        json!({ "taskId": review_tid }),
    )
    .await
    .unwrap();
    assert!(matches!(
        corrupt,
        SurfaceResult::Error { ref error } if error.reason == "storage_failed"
    ));
}

#[tokio::test]
async fn pull_request_link_list_fencing_and_unavailable_forge() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "pr-thread", &cwd).await;
    let (other_tid, _) = start_thread(&host, &codex, "unrelated-thread", &cwd).await;

    // Refuses unrelated thread.
    let denied = handle_host(
        &host,
        &caller,
        "pull_request.link",
        json!({
            "threadId": other_tid,
            "url": "https://github.com/acme/repo/pull/7"
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        denied,
        SurfaceResult::Error { ref error } if error.reason == "not_your_child"
    ));

    // Refuses ended run via fence(caller).
    let mut stale = caller.clone();
    stale.run_id = goat2_contracts::RunId::new("run_ended");
    let fenced = handle_host(
        &host,
        &stale,
        "pull_request.link",
        json!({ "url": "https://github.com/acme/repo/pull/7" }),
    )
    .await
    .unwrap();
    assert!(matches!(
        fenced,
        SurfaceResult::Error { ref error } if error.reason == "no_active_run"
    ));

    // Link two stacked PRs on caller's thread — neither may clobber the other.
    let linked = handle_host(
        &host,
        &caller,
        "pull_request.link",
        json!({ "url": "https://github.com/acme/repo/pull/7" }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: lv, .. } = linked else {
        panic!("expected ok link: {linked:?}");
    };
    assert_eq!(lv["linked"], json!(true));
    assert_eq!(lv["threadId"], json!(tid));
    assert_eq!(lv["url"], json!("https://github.com/acme/repo/pull/7"));

    let linked_second = handle_host(
        &host,
        &caller,
        "pull_request.link",
        json!({ "url": "https://github.com/acme/repo/pull/8" }),
    )
    .await
    .unwrap();
    assert!(linked_second.is_ok(), "{linked_second:?}");

    // Persisted pr-links.json retains both PRs for the same thread.
    let persisted = load_pr_links(&host.options().data_dir).unwrap();
    assert_eq!(persisted.get(tid.as_str()).unwrap().len(), 2);

    // List PRs shows both linked PRs with watching: false.
    let listed = handle_host(
        &host,
        &caller,
        "pull_request.list",
        json!({ "states": ["open"] }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: list_v, .. } = listed else {
        panic!("expected ok list: {listed:?}");
    };
    assert_eq!(list_v["total"], json!(2));
    let prs = list_v["pullRequests"].as_array().unwrap();
    assert_eq!(prs.len(), 2);
    assert_eq!(prs[0]["watching"], json!(false));
    assert_eq!(prs[1]["watching"], json!(false));

    // Cursor pagination honors valid numeric offsets and rejects invalid cursors.
    let paged = handle_host(
        &host,
        &caller,
        "pull_request.list",
        json!({ "cursor": "1" }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: page_v, .. } = paged else {
        panic!("expected ok cursor list: {paged:?}");
    };
    assert_eq!(page_v["total"], json!(2));
    assert_eq!(page_v["pullRequests"].as_array().unwrap().len(), 1);
    let bad_cursor = handle_host(
        &host,
        &caller,
        "pull_request.list",
        json!({ "cursor": "not-a-number" }),
    )
    .await
    .unwrap();
    assert!(matches!(
        bad_cursor,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
    ));

    // Legacy single-entry pr-links.json format remains readable without data loss.
    let legacy_single = persisted.get(tid.as_str()).unwrap()[0].clone();
    let mut legacy_map = BTreeMap::new();
    legacy_map.insert(tid.to_string(), legacy_single);
    atomic_write_json(&host.options().data_dir.join(PR_LINKS_FILE), &legacy_map).unwrap();
    let loaded_legacy = load_pr_links(&host.options().data_dir).unwrap();
    assert_eq!(loaded_legacy.get(tid.as_str()).unwrap().len(), 1);

    // A missing forge cannot establish a baseline; unwatch is idempotent.
    let res = handle_host(&host, &caller, "pull_request.watch", json!({}))
        .await
        .unwrap();
    assert!(
        matches!(res, SurfaceResult::Error { ref error } if error.code == ErrorCode::Unavailable)
    );
    let res = handle_host(&host, &caller, "pull_request.unwatch", json!({}))
        .await
        .unwrap();
    assert!(
        matches!(res, SurfaceResult::Ok { ref value, .. } if value["watching"] == false && value["wasWatching"] == false)
    );

    // Corrupt pr-links.json must return storage_failed rather than silently overwriting.
    std::fs::write(host.options().data_dir.join(PR_LINKS_FILE), "{corrupt").unwrap();
    let corrupt_list = handle_host(&host, &caller, "pull_request.list", json!({}))
        .await
        .unwrap();
    assert!(matches!(
        corrupt_list,
        SurfaceResult::Error { ref error } if error.reason == "storage_failed"
    ));
}

#[tokio::test]
async fn pull_request_unlink_tombstone_hides_pr_from_mcp_list_and_watch() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "pr-unlink-mcp", &cwd).await;

    // 1. Agent links PR #7 via MCP (writes both ForgeHost thread-prs.json and pr-links.json).
    let linked = handle_host(
        &host,
        &caller,
        "pull_request.link",
        json!({ "url": "https://github.com/acme/repo/pull/7" }),
    )
    .await
    .unwrap();
    assert!(linked.is_ok(), "{linked:?}");

    // 2. UI unlinks PR #7 via ForgeHost tombstone.
    let pr7_ref = goat2_contracts::PullRequestRef {
        host: "github.com".into(),
        repository: "acme/repo".into(),
        number: std::num::NonZeroU32::new(7).unwrap(),
    };
    assert!(host.forge().unlink_thread_pr(&tid, &pr7_ref).unwrap());

    // 3. MCP pull_request.list MUST hide the tombstoned PR even though pr-links.json still holds it.
    let listed = handle_host(&host, &caller, "pull_request.list", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: list_v, .. } = listed else {
        panic!("expected ok list: {listed:?}");
    };
    assert_eq!(
        list_v["total"],
        json!(0),
        "unlinked PR must not remain visible in MCP pull_request.list: {list_v}"
    );

    // 4. MCP pull_request.watch without explicit url MUST return pull_request_not_found
    //    rather than falling back to the unlinked entry in pr-links.json.
    let watch_res = handle_host(&host, &caller, "pull_request.watch", json!({}))
        .await
        .unwrap();
    assert!(
        matches!(
            watch_res,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::NotFound && error.reason == "pull_request_not_found"
        ),
        "unlinked PR must not be watchable via implicit lookup: {watch_res:?}"
    );

    // 5. Explicit pull_request.link clears the tombstone and makes PR #7 visible again.
    let relinked = handle_host(
        &host,
        &caller,
        "pull_request.link",
        json!({ "url": "https://github.com/acme/repo/pull/7" }),
    )
    .await
    .unwrap();
    assert!(relinked.is_ok(), "{relinked:?}");
    let listed_after = handle_host(&host, &caller, "pull_request.list", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: list_v2, .. } = listed_after else {
        panic!("expected ok list after relink: {listed_after:?}");
    };
    assert_eq!(list_v2["total"], json!(1));
}

#[derive(Clone)]
struct WatchBackend {
    detail: Arc<Mutex<crate::forge::protocol::PullRequestDetail>>,
    activity: Arc<Mutex<crate::forge::protocol::PullRequestActivity>>,
}
#[async_trait::async_trait]
impl crate::forge::ForgeBackend for WatchBackend {
    async fn read_pull_request(
        &self,
        _: &crate::forge::PullRequestRef,
    ) -> Result<PullRequestSummary, crate::forge::ForgeBackendError> {
        Ok(self.detail.lock().unwrap().summary.clone())
    }
    async fn read_detail(
        &self,
        _: &crate::forge::PullRequestRef,
    ) -> Result<crate::forge::protocol::PullRequestDetail, crate::forge::ForgeBackendError> {
        Ok(self.detail.lock().unwrap().clone())
    }
    async fn read_activity(
        &self,
        _: &crate::forge::PullRequestRef,
    ) -> Result<crate::forge::protocol::PullRequestActivity, crate::forge::ForgeBackendError> {
        Ok(self.activity.lock().unwrap().clone())
    }
}

#[derive(Clone)]
struct ControlledWatchBackend {
    inner: WatchBackend,
    mode: Arc<std::sync::atomic::AtomicU8>,
    started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}
#[async_trait::async_trait]
impl crate::forge::ForgeBackend for ControlledWatchBackend {
    async fn read_pull_request(
        &self,
        pr: &crate::forge::PullRequestRef,
    ) -> Result<PullRequestSummary, crate::forge::ForgeBackendError> {
        self.inner.read_pull_request(pr).await
    }
    async fn read_detail(
        &self,
        pr: &crate::forge::PullRequestRef,
    ) -> Result<crate::forge::protocol::PullRequestDetail, crate::forge::ForgeBackendError> {
        match self.mode.load(std::sync::atomic::Ordering::SeqCst) {
            1 => return Err(Box::new(crate::forge::ForgeError::Transport)),
            2 => {
                return Err(Box::new(crate::forge::ForgeError::RateLimited {
                    retry_at: None,
                }));
            }
            3 => {
                self.started.notify_one();
                self.release.notified().await;
            }
            _ => {}
        }
        self.inner.read_detail(pr).await
    }
    async fn read_activity(
        &self,
        pr: &crate::forge::PullRequestRef,
    ) -> Result<crate::forge::protocol::PullRequestActivity, crate::forge::ForgeBackendError> {
        self.inner.read_activity(pr).await
    }
}

fn controlled_watch_backend() -> ControlledWatchBackend {
    let parsed = parse_pr_url("https://github.com/acme/repo/pull/7").unwrap();
    ControlledWatchBackend {
        inner: WatchBackend {
            detail: Arc::new(Mutex::new(crate::forge::protocol::PullRequestDetail {
                merge_queue: None,
                merge_queue_removal: None,
                closing_issues: None,
                maintainer_can_modify: None,
                can_edit_maintainer_edits: None,
                summary: fallback_pr_summary(&parsed),
                body: None,
                head_sha: Some("abc".into()),
                reviewers: None,
                checks: Some(vec![]),
                merge_state_status: None,
                behind_by: None,
                merge_capabilities: None,
            })),
            activity: Arc::new(Mutex::new(crate::forge::protocol::PullRequestActivity {
                comments: vec![],
                comments_truncated: false,
                review_threads_truncated: false,
                viewer: "agent".into(),
                check_runs: vec![],
            })),
        },
        mode: Arc::new(std::sync::atomic::AtomicU8::new(0)),
        started: Arc::new(tokio::sync::Notify::new()),
        release: Arc::new(tokio::sync::Notify::new()),
    }
}

#[tokio::test]
async fn pull_request_watch_rate_limit_and_eight_failures() {
    use std::sync::atomic::Ordering;
    let backend = controlled_watch_backend();
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
        ..Default::default()
    };
    let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
    let (tid, caller) = start_thread(
        &host,
        &codex,
        "watch-failures",
        &dir.path().display().to_string(),
    )
    .await;
    let url = "https://github.com/acme/repo/pull/7";
    assert!(
        handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
            .await
            .unwrap()
            .is_ok()
    );
    let path = host.options().data_dir.join("pr-watches.json");
    backend.mode.store(2, Ordering::SeqCst);
    let start = chrono::Utc::now().timestamp_millis();
    let _ = crate::core::pr_watch::sweep_at(&host, start).await;
    let mut watches: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(watches[0]["failures"], 0);
    assert!(watches[0]["retry_at_ms"].as_i64().unwrap() > chrono::Utc::now().timestamp_millis());
    backend.mode.store(1, Ordering::SeqCst);
    end_turn(&host, &codex, &tid).await;
    // The rate limit also paused every sweep (in memory) until one sweep interval later, so the
    // failing sweeps run after that pause; clearing retry_at_ms skips each watch's own back-off.
    let after_pause = start + 3 * 60_000;
    for failure in 1..=8 {
        watches[0]["retry_at_ms"] = json!(0);
        std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
        let _ = crate::core::pr_watch::sweep_at(&host, after_pause).await;
        watches = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        if failure < 8 {
            assert_eq!(watches[0]["failures"], failure);
        }
    }
    assert_eq!(watches.as_array().unwrap().len(), 0);
    let wakes: Vec<_> = host
        .store()
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) if input.client_request_id.starts_with("pr-watch:") => {
                Some(input.text)
            }
            _ => None,
        })
        .collect();
    assert_eq!(wakes.len(), 1);
    assert!(wakes[0].contains("failed to read it from the host 8 times in a row"));
    host.shutdown().await;
}

#[tokio::test]
async fn pull_request_watch_reports_no_checks_once_per_head() {
    let backend = controlled_watch_backend();
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
        ..Default::default()
    };
    let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
    let (tid, caller) = start_thread(
        &host,
        &codex,
        "watch-no-checks",
        &dir.path().display().to_string(),
    )
    .await;
    assert!(
        handle_host(
            &host,
            &caller,
            "pull_request.watch",
            json!({"url":"https://github.com/acme/repo/pull/7"})
        )
        .await
        .unwrap()
        .is_ok()
    );
    let path = host.options().data_dir.join("pr-watches.json");
    let expire = || {
        let mut watches: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        watches[0]["checks_waiting_since_ms"] =
            json!(chrono::Utc::now().timestamp_millis() - 16 * 60_000);
        std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
    };
    let wakes = || {
        host.store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::InputAccepted(input)
                    if input.client_request_id.starts_with("pr-watch:") =>
                {
                    Some(input.text)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    end_turn(&host, &codex, &tid).await;
    expire();
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(wakes().len(), 1);
    assert!(wakes()[0].contains("No checks have reported on abc after 16 minutes"));
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(wakes().len(), 1);
    backend.inner.detail.lock().unwrap().head_sha = Some("def".into());
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(wakes().len(), 1);
    end_turn(&host, &codex, &tid).await;
    expire();
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(wakes().len(), 2);
    assert!(wakes()[1].contains("No checks have reported on def"));
    host.shutdown().await;
}

#[tokio::test]
async fn pull_request_watch_done_between_read_and_delivery_drops_wake() {
    use std::sync::atomic::Ordering;
    let backend = controlled_watch_backend();
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
        ..Default::default()
    };
    let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
    let (tid, caller) = start_thread(
        &host,
        &codex,
        "watch-hanging",
        &dir.path().display().to_string(),
    )
    .await;
    assert!(
        handle_host(
            &host,
            &caller,
            "pull_request.watch",
            json!({"url":"https://github.com/acme/repo/pull/7"})
        )
        .await
        .unwrap()
        .is_ok()
    );
    backend.mode.store(3, Ordering::SeqCst);
    let task_host = host.clone();
    let sweep = tokio::spawn(async move { crate::core::pr_watch::sweep(&task_host).await });
    tokio::time::timeout(Duration::from_secs(10), backend.started.notified())
        .await
        .unwrap();
    host.append(
        &tid,
        vec![LogEvent::ThreadChanged(Box::new(
            goat2_contracts::ThreadChanged {
                settled_override: Some(Some(goat2_contracts::SettledOverride::Settled)),
                settled_at: Some(Some(crate::util::now_rfc3339())),
                ..Default::default()
            },
        ))],
    )
    .unwrap();
    backend.inner.detail.lock().unwrap().summary.state = PullRequestState::Merged;
    backend.release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), sweep)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!host.store().read_after(&tid, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("pr-watch:"))));
    host.shutdown().await;
}

#[tokio::test]
async fn pull_request_list_answers_during_hanging_watch_read() {
    use std::sync::atomic::Ordering;
    let backend = controlled_watch_backend();
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
        ..Default::default()
    };
    let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
    let (_tid, caller) = start_thread(
        &host,
        &codex,
        "watch-list-hanging",
        &dir.path().display().to_string(),
    )
    .await;
    assert!(
        handle_host(
            &host,
            &caller,
            "pull_request.watch",
            json!({"url":"https://github.com/acme/repo/pull/7"})
        )
        .await
        .unwrap()
        .is_ok()
    );
    backend.mode.store(3, Ordering::SeqCst);
    let task_host = host.clone();
    let sweep = tokio::spawn(async move { crate::core::pr_watch::sweep(&task_host).await });
    tokio::time::timeout(Duration::from_secs(10), backend.started.notified())
        .await
        .unwrap();
    let list = tokio::time::timeout(
        Duration::from_secs(5),
        handle_host(&host, &caller, "pull_request.list", json!({})),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(list.is_ok());
    backend.release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), sweep)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    host.shutdown().await;
}

#[tokio::test]
async fn pull_request_unwatch_cancels_queued_and_rejects_inflight_wake() {
    use crate::core::actor::{Msg, NewInput};
    use goat2_contracts::InputSource;
    let backend = controlled_watch_backend();
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(backend))),
        ..Default::default()
    };
    let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
    let (tid, caller) = start_thread(
        &host,
        &codex,
        "watch-cancel",
        &dir.path().display().to_string(),
    )
    .await;
    let url = "https://github.com/acme/repo/pull/7";
    assert!(
        handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
            .await
            .unwrap()
            .is_ok()
    );
    let path = host.options().data_dir.join("pr-watches.json");
    let mut watches: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    watches[0]["pending"] = json!({"id":"pr-watch:queued", "text":"update", "cursor":watches[0]["cursor"], "ended":false});
    std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
    let input = || NewInput {
        caller_run: None,
        from: InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: "update".into(),
        attachments: vec![],
        context_records: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: "pr-watch:queued".into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
    };
    hold_queue(&host, &tid).await;
    let ack = crate::core::commands::ask(&host, &tid, |tx| Msg::Wake(input(), tx))
        .await
        .unwrap();
    watches[0]["delivered_wakes"] = json!(["pr-watch:queued"]);
    watches[0]["pending"]["id"] = json!("pr-watch:inflight");
    std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
    // The held thread runs no turn, so the person unwatches from the app.
    let parsed = parse_pr_url(url).unwrap();
    let pr = goat2_contracts::PullRequestRef {
        host: parsed.host,
        repository: parsed.repository,
        number: parsed.number,
    };
    assert!(
        crate::core::pr_watch::unregister_ui(&host, &tid, &pr)
            .await
            .unwrap()
    );
    let _ = &caller;
    let mut inflight = input();
    inflight.client_request_id = "pr-watch:inflight".into();
    assert!(
        crate::core::commands::ask(&host, &tid, |tx| Msg::Wake(inflight, tx))
            .await
            .is_err()
    );
    let lines = host.store().read_after(&tid, 0).unwrap();
    assert!(lines.iter().any(|line| matches!(&line.event, LogEvent::InputChanged(change) if change.input_id == ack.input_id && change.cancelled == Some(true))));
    assert_eq!(lines.iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(accepted) if accepted.client_request_id == "pr-watch:queued")).count(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn pull_request_stop_cancels_a_final_wake_after_watch_ended() {
    use crate::core::actor::{Msg, NewInput};
    use goat2_contracts::InputSource;
    let backend = controlled_watch_backend();
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(backend))),
        ..Default::default()
    };
    let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
    let (tid, caller) = start_thread(
        &host,
        &codex,
        "watch-stop-final",
        &dir.path().display().to_string(),
    )
    .await;
    assert!(
        handle_host(
            &host,
            &caller,
            "pull_request.watch",
            json!({"url":"https://github.com/acme/repo/pull/7"})
        )
        .await
        .unwrap()
        .is_ok()
    );
    let path = host.options().data_dir.join("pr-watches.json");
    let mut watches: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    watches[0]["pending"] = json!({"id":"pr-watch:final", "text":"final update", "cursor":watches[0]["cursor"], "ended":true});
    std::fs::write(&path, serde_json::to_vec(&watches).unwrap()).unwrap();
    let input = NewInput {
        caller_run: None,
        from: InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: "final update".into(),
        attachments: vec![],
        context_records: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: "pr-watch:final".into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
    };
    hold_queue(&host, &tid).await;
    let ack = crate::core::commands::ask(&host, &tid, |tx| Msg::Wake(input, tx))
        .await
        .unwrap();
    std::fs::write(&path, "[]").unwrap();
    crate::core::commands::ask(&host, &tid, |tx| Msg::Stop {
        hold: true,
        fence: None,
        reply: Some(tx),
    })
    .await
    .unwrap();
    assert!(host.store().read_after(&tid, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::InputChanged(change) if change.input_id == ack.input_id && change.cancelled == Some(true))));
    host.shutdown().await;
}

#[tokio::test]
async fn pull_request_watch_skips_archived_and_refuses_done_admission() {
    use crate::core::actor::{Msg, NewInput};
    use goat2_contracts::{InputSource, SettledOverride, ThreadChanged};
    let parsed = parse_pr_url("https://github.com/acme/repo/pull/7").unwrap();
    let backend = WatchBackend {
        detail: Arc::new(Mutex::new(crate::forge::protocol::PullRequestDetail {
            merge_queue: None,
            merge_queue_removal: None,
            closing_issues: None,
            maintainer_can_modify: None,
            can_edit_maintainer_edits: None,
            summary: fallback_pr_summary(&parsed),
            body: None,
            head_sha: Some("abc".into()),
            reviewers: None,
            checks: Some(vec![]),
            merge_state_status: None,
            behind_by: None,
            merge_capabilities: None,
        })),
        activity: Arc::new(Mutex::new(crate::forge::protocol::PullRequestActivity {
            comments: vec![],
            comments_truncated: false,
            review_threads_truncated: false,
            viewer: "agent".into(),
            check_runs: vec![],
        })),
    };
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(backend))),
        ..Default::default()
    };
    let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
    let (tid, caller) = start_thread(
        &host,
        &codex,
        "watch-archive",
        &dir.path().display().to_string(),
    )
    .await;
    let url = "https://github.com/acme/repo/pull/7";
    assert!(
        handle_host(&host, &caller, "pull_request.watch", json!({"url": url}))
            .await
            .unwrap()
            .is_ok()
    );
    let pr = goat2_contracts::PullRequestRef {
        host: parsed.host,
        repository: parsed.repository,
        number: parsed.number,
    };
    host.append(
        &tid,
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            archived_at: Some(Some(crate::util::now_rfc3339())),
            ..Default::default()
        }))],
    )
    .unwrap();
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert!(
        !crate::core::pr_watch::watching(&host, &tid, &pr)
            .await
            .unwrap()
    );
    let refused = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
        .await
        .unwrap();
    assert!(
        matches!(refused, SurfaceResult::Error { ref error } if error.message == format!("Thread {tid} is settled or archived and cannot watch pull requests."))
    );

    // A sweep may have selected a watch just before the card became Done.
    host.append(
        &tid,
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            archived_at: Some(None),
            settled_override: Some(Some(SettledOverride::Settled)),
            settled_at: Some(Some(crate::util::now_rfc3339())),
            ..Default::default()
        }))],
    )
    .unwrap();
    let refused = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
        .await
        .unwrap();
    assert!(
        matches!(refused, SurfaceResult::Error { ref error } if error.message == format!("Thread {tid} is settled or archived and cannot watch pull requests."))
    );
    let input = NewInput {
        caller_run: None,
        from: InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: "watch update".into(),
        attachments: vec![],
        context_records: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: "pr-watch:race".into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
    };
    assert!(
        crate::core::commands::ask(&host, &tid, |tx| Msg::Wake(input, tx))
            .await
            .is_err()
    );
    let card = host.store().card(&tid).unwrap();
    assert_eq!(card.settled_override, Some(SettledOverride::Settled));
    assert!(!host.store().read_after(&tid, 0).unwrap().iter().any(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id == "pr-watch:race")));
    host.append(
        &tid,
        vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
            settled_override: Some(None),
            settled_at: Some(None),
            ..Default::default()
        }))],
    )
    .unwrap();
    assert!(
        handle_host(&host, &caller, "pull_request.watch", json!({"url": url}))
            .await
            .unwrap()
            .is_ok()
    );
    crate::core::commands::ask(&host, &tid, |tx| Msg::Stop {
        hold: true,
        fence: None,
        reply: Some(tx),
    })
    .await
    .unwrap();
    assert!(
        !crate::core::pr_watch::watching(&host, &tid, &pr)
            .await
            .unwrap()
    );
    host.shutdown().await;
}
#[tokio::test]
async fn pull_request_watch_wakes_once_and_unwatch_stops_polling() {
    use crate::forge::protocol::{
        PullRequestActivity, PullRequestCheck, PullRequestDetail, PullRequestRemark,
    };
    let parsed = parse_pr_url("https://github.com/acme/repo/pull/7").unwrap();
    let backend = WatchBackend {
        detail: Arc::new(Mutex::new(PullRequestDetail {
            merge_queue: None,
            merge_queue_removal: None,
            closing_issues: None,
            maintainer_can_modify: None,
            can_edit_maintainer_edits: None,
            summary: fallback_pr_summary(&parsed),
            body: None,
            head_sha: Some("abc".into()),
            reviewers: None,
            checks: Some(vec![PullRequestCheck {
                name: "build".into(),
                status: "pending".into(),
                description: None,
                url: None,
                required: Some(true),
                placeholder: None,
            }]),
            merge_state_status: None,
            behind_by: None,
            merge_capabilities: None,
        })),
        activity: Arc::new(Mutex::new(PullRequestActivity {
            comments: vec![],
            comments_truncated: false,
            review_threads_truncated: false,
            viewer: "agent".into(),
            check_runs: vec![],
        })),
    };
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
        ..Default::default()
    };
    let (host, codex, dir) = make_host_with_forge(None, None, Some(forge)).await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "watch-thread", &cwd).await;
    let url = "https://github.com/acme/repo/pull/7";
    let watch = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
        .await
        .unwrap();
    assert!(
        matches!(watch, SurfaceResult::Ok { ref value, .. } if value["watching"] == true && value["wasWatching"] == false)
    );
    let mut original = fallback_pr_summary(&parsed);
    original.title = "Preserved title".into();
    let second = fallback_pr_summary(&parse_pr_url("https://github.com/acme/repo/pull/8").unwrap());
    for summary in [original, second] {
        host.forge()
            .link_thread_pr(tid.clone(), PathBuf::from(&cwd), summary.clone());
        save_pr_link(
            &host.options().data_dir,
            PersistedPrLink {
                thread_id: tid.clone(),
                cwd: PathBuf::from(&cwd),
                summary,
                linked_at: crate::util::now_rfc3339(),
            },
        )
        .unwrap();
    }
    let repeat = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
        .await
        .unwrap();
    assert!(matches!(repeat, SurfaceResult::Ok { ref value, .. } if value["wasWatching"] == true));
    let links = host.forge().linked_thread_prs(&tid);
    assert_eq!(
        links
            .iter()
            .find(|entry| entry.summary.number.get() == 7)
            .unwrap()
            .summary
            .title,
        "Preserved title"
    );
    let invalid = handle_host(
        &host,
        &caller,
        "pull_request.watch",
        json!({"url":"not a url"}),
    )
    .await
    .unwrap();
    assert!(
        matches!(invalid, SurfaceResult::Error { ref error } if error.code == ErrorCode::InvalidRequest)
    );
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let wakes = || {
        host.store().read_after(&tid, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("pr-watch:"))).count()
    };
    assert_eq!(wakes(), 0);
    backend.detail.lock().unwrap().checks.as_mut().unwrap()[0].status = "success".into();
    backend
        .activity
        .lock()
        .unwrap()
        .comments
        .push(PullRequestRemark {
            id: "review:1".into(),
            kind: "review".into(),
            author: Some(goat2_contracts::PullRequestActor {
                login: "reviewer".into(),
                name: None,
                avatar_url: None,
                is_bot: None,
            }),
            body: "approved".into(),
            created_at: "2099-01-01T00:00:00Z".into(),
            edited_at: None,
            url: None,
            path: None,
            review_state: Some("APPROVED".into()),
        });
    end_turn(&host, &codex, &tid).await;
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(wakes(), 1);
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(wakes(), 1);
    // The update started a run; the agent unwatches from that run.
    let caller = current_caller(&host, &codex, &tid).await;
    let removed = handle_host(&host, &caller, "pull_request.unwatch", json!({"url":url}))
        .await
        .unwrap();
    assert!(matches!(removed, SurfaceResult::Ok { ref value, .. } if value["wasWatching"] == true));
    backend.activity.lock().unwrap().comments[0].edited_at = Some("2099-01-02T00:00:00Z".into());
    crate::core::pr_watch::sweep(&host).await.unwrap();
    assert_eq!(wakes(), 1);

    // A new watch and its cursor survive closing and reopening the host.
    let again = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
        .await
        .unwrap();
    assert!(again.is_ok(), "{again:?}");
    host.shutdown().await;
    drop(host);
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::new(Arc::new(backend.clone()))),
        ..Default::default()
    };
    let opts = HostOptions {
        forge: Some(forge),
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(dir.path().to_owned(), 2, "ui-token".into(), cwd.clone())
    };
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let restarted = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    restarted.start(&[]).await.unwrap();
    let pr = goat2_contracts::PullRequestRef {
        host: parsed.host,
        repository: parsed.repository,
        number: parsed.number,
    };
    assert!(
        crate::core::pr_watch::watching(&restarted, &tid, &pr)
            .await
            .unwrap()
    );
    crate::core::pr_watch::sweep(&restarted).await.unwrap();
    let count = restarted.store().read_after(&tid, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("pr-watch:"))).count();
    assert_eq!(count, 1, "restart must not repeat an unchanged wake");
    backend.detail.lock().unwrap().summary.state = PullRequestState::Merged;
    crate::core::pr_watch::sweep(&restarted).await.unwrap();
    assert!(
        !crate::core::pr_watch::watching(&restarted, &tid, &pr)
            .await
            .unwrap()
    );
    let count = restarted.store().read_after(&tid, 0).unwrap().iter().filter(|line| matches!(&line.event, LogEvent::InputAccepted(input) if input.client_request_id.starts_with("pr-watch:"))).count();
    assert_eq!(count, 2, "merge produces one final wake");
    restarted.shutdown().await;
}

#[tokio::test]
#[ignore = "read-only live GitHub proof; requires gh authentication"]
async fn pull_request_watch_live_public_cycle() {
    use crate::forge::credentials::{
        CredentialError, CredentialMetadata, CredentialSnapshot, CredentialSource,
    };
    use crate::forge::native::{NativeContext, NativeSelection, RouterForgeBackend};
    struct Source(CredentialSnapshot);
    #[async_trait::async_trait]
    impl CredentialSource for Source {
        async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
            Ok(self.0.clone())
        }
    }
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let output = std::process::Command::new("gh")
        .no_console_window()
        .args(["auth", "token", "--hostname", "github.com"])
        .output()
        .expect("gh must be available");
    assert!(output.status.success(), "gh authentication unavailable");
    let token = String::from_utf8(output.stdout)
        .map_err(|_| "gh returned invalid UTF-8")
        .unwrap();
    let viewer = std::process::Command::new("gh")
        .no_console_window()
        .args(["api", "--hostname", "github.com", "user", "--jq", ".login"])
        .output()
        .expect("gh must be available");
    assert!(viewer.status.success(), "gh viewer unavailable");
    let viewer = String::from_utf8(viewer.stdout)
        .map_err(|_| "gh returned invalid UTF-8")
        .unwrap();
    let snapshot = CredentialSnapshot::external(
        CredentialMetadata {
            provider: "github".into(),
            origin: "https://github.com".into(),
            account: Some(viewer.trim().to_owned()),
            secret_kind: None,
        },
        crate::secrets::SecretValue::new(token.trim().to_owned()),
    )
    .unwrap();
    let router = Arc::new(RouterForgeBackend::from_selection(
        Ok(NativeSelection::all()),
        &NativeContext::default(),
    ));
    let forge = crate::forge::host::ForgeHostConfig {
        service: Some(crate::forge::ForgeService::with_credentials(router)),
        credential_source: Some(Arc::new(Source(snapshot))),
        ..Default::default()
    };
    let scratch =
        PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/goat2/scratch/l4/prwatch");
    std::fs::create_dir_all(&scratch).unwrap();
    let (host, codex, dir) = make_host_with_forge_in(None, None, Some(forge), Some(&scratch)).await;
    let (tid, caller) = start_thread(
        &host,
        &codex,
        "live-watch",
        &dir.path().display().to_string(),
    )
    .await;
    let url = "https://github.com/cli/cli/pull/14196";
    let watch = handle_host(&host, &caller, "pull_request.watch", json!({"url":url}))
        .await
        .unwrap();
    assert!(watch.is_ok(), "watch failed: {watch:?}");
    crate::core::pr_watch::sweep(&host).await.unwrap();
    let parsed = parse_pr_url(url).unwrap();
    let pr = goat2_contracts::PullRequestRef {
        host: parsed.host,
        repository: parsed.repository,
        number: parsed.number,
    };
    let (_, detail) = host
        .forge()
        .pull_request_get(dir.path().to_owned(), pr.clone(), true, true)
        .await
        .unwrap();
    let activity = host
        .forge()
        .pull_request_activity(dir.path().to_owned(), pr)
        .await
        .unwrap();
    assert!(!activity.comments_truncated && !activity.review_threads_truncated);
    for kind in ["review", "issue-comment", "review-comment"] {
        assert!(
            activity.comments.iter().any(|remark| remark.kind == kind),
            "missing {kind}"
        );
    }
    assert!(!detail.as_ref().unwrap().checks.as_ref().unwrap().is_empty());
    assert!(
        !activity.check_runs.is_empty(),
        "live PR must expose check runs"
    );
    assert!(
        activity
            .check_runs
            .iter()
            .all(|run| !run.id.is_empty() && !run.status.is_empty())
    );
    assert!(
        activity
            .check_runs
            .iter()
            .any(|run| run.started_at.is_some() || run.completed_at.is_some())
    );
    assert!(activity.check_runs.iter().any(|run| run.author.is_some()));
    let evidence = json!({"url":url, "threadId":tid, "cycle":"completed", "detail":detail, "activity":activity});
    std::fs::write(
        scratch.join("public-pr-watch-cycle.json"),
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    host.shutdown().await;
}

#[tokio::test]
async fn queue_list_read_edit_reorder_cancel_and_resume() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "queue-thread", &cwd).await;

    // Enqueue two inputs while the first run is active.
    for (i, text) in ["first queued", "second queued"].into_iter().enumerate() {
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("qreq-{i}"),
            client_request_id: format!("qkey-{i}"),
            thread_id: tid.clone(),
            text: text.to_owned(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    }

    let listed = handle_host(&host, &caller, "queue.list", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: lv, .. } = listed else {
        panic!("expected ok queue.list: {listed:?}");
    };
    let runs = lv["queuedRuns"].as_array().unwrap();
    assert_eq!(runs.len(), 2);
    let id1 = runs[0]["inputId"].as_str().unwrap().to_owned();
    let id2 = runs[1]["inputId"].as_str().unwrap().to_owned();

    // queue.read
    let read = handle_host(&host, &caller, "queue.read", json!({ "queuedRunId": id1 }))
        .await
        .unwrap();
    assert!(read.is_ok(), "{read:?}");

    // queue.edit
    let edited = handle_host(
        &host,
        &caller,
        "queue.edit",
        json!({ "queuedRunId": id1, "text": "updated first", "clientRequestId": "e1" }),
    )
    .await
    .unwrap();
    assert!(edited.is_ok(), "{edited:?}");

    // queue.reorder with explicit queuedRunIds
    let reordered = handle_host(
        &host,
        &caller,
        "queue.reorder",
        json!({ "queuedRunIds": [id2.clone(), id1.clone()], "clientRequestId": "ro1" }),
    )
    .await
    .unwrap();
    assert!(reordered.is_ok(), "{reordered:?}");

    // queue.reorder with `{ queuedRunId, beforeRunId }` moves id1 back before id2.
    let moved_front = handle_host(
        &host,
        &caller,
        "queue.reorder",
        json!({ "queuedRunId": id1.clone(), "beforeRunId": id2.clone(), "clientRequestId": "ro2" }),
    )
    .await
    .unwrap();
    assert!(moved_front.is_ok(), "{moved_front:?}");
    let listed_after_front = handle_host(&host, &caller, "queue.list", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: lfv, .. } = listed_after_front else {
        panic!("expected ok queue.list: {listed_after_front:?}");
    };
    assert_eq!(lfv["queuedRuns"][0]["inputId"], json!(id1));
    assert_eq!(lfv["queuedRuns"][1]["inputId"], json!(id2));

    // queue.reorder with `{ queuedRunId }` (beforeRunId omitted) moves id1 to the end.
    let moved_end = handle_host(
        &host,
        &caller,
        "queue.reorder",
        json!({ "queuedRunId": id1.clone(), "clientRequestId": "ro3" }),
    )
    .await
    .unwrap();
    assert!(moved_end.is_ok(), "{moved_end:?}");
    let listed_after_end = handle_host(&host, &caller, "queue.list", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: lev, .. } = listed_after_end else {
        panic!("expected ok queue.list: {listed_after_end:?}");
    };
    assert_eq!(lev["queuedRuns"][0]["inputId"], json!(id2));
    assert_eq!(lev["queuedRuns"][1]["inputId"], json!(id1));

    // queue.reorder validation: self-move, ambiguous both-fields, and non-queued target.
    let self_move = handle_host(
        &host,
        &caller,
        "queue.reorder",
        json!({ "queuedRunId": id1.clone(), "beforeRunId": id1.clone() }),
    )
    .await
    .unwrap();
    assert!(matches!(
        self_move,
        SurfaceResult::Error { ref error } if error.reason == "invalid_params"
    ));
    let both_modes = handle_host(
        &host,
        &caller,
        "queue.reorder",
        json!({ "queuedRunId": id1.clone(), "queuedRunIds": [id1.clone(), id2.clone()] }),
    )
    .await
    .unwrap();
    assert!(matches!(
        both_modes,
        SurfaceResult::Error { ref error } if error.reason == "invalid_params"
    ));
    let not_queued = handle_host(
        &host,
        &caller,
        "queue.reorder",
        json!({ "queuedRunId": "inp_nonexistent" }),
    )
    .await
    .unwrap();
    assert!(matches!(
        not_queued,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::Conflict && error.reason == "not_queued"
    ));

    // queue.cancel
    let cancelled = handle_host(
        &host,
        &caller,
        "queue.cancel",
        json!({ "queuedRunId": id2 }),
    )
    .await
    .unwrap();
    assert!(cancelled.is_ok(), "{cancelled:?}");

    let after = handle_host(&host, &caller, "queue.list", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: av, .. } = after else {
        panic!("expected ok queue.list: {after:?}");
    };
    assert_eq!(av["queuedRuns"].as_array().unwrap().len(), 1);
    assert_eq!(av["queuedRuns"][0]["text"], json!("updated first"));

    // queue.resume
    let resumed = handle_host(&host, &caller, "queue.resume", json!({}))
        .await
        .unwrap();
    assert!(resumed.is_ok(), "{resumed:?}");

    // Stale/ended caller run is refused by fence(caller) on all queue writes.
    let mut stale = caller.clone();
    stale.run_id = goat2_contracts::RunId::new("run_ended");
    for (path, payload) in [
        ("queue.edit", json!({ "queuedRunId": id1, "text": "nope" })),
        ("queue.cancel", json!({ "queuedRunId": id1 })),
        ("queue.reorder", json!({ "queuedRunIds": [id1] })),
        ("queue.resume", json!({})),
    ] {
        let fenced = handle_host(&host, &stale, path, payload).await.unwrap();
        assert!(
            matches!(fenced, SurfaceResult::Error { ref error } if error.reason == "no_active_run"),
            "{path} must enforce fence(caller), got {fenced:?}"
        );
    }
}

#[tokio::test]
async fn self_targeted_queue_write_does_not_deadlock_with_concurrent_stop() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread(&host, &codex, "queue-stop-race", &cwd).await;

    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "qrace-1".into(),
        client_request_id: "qrace-key-1".into(),
        thread_id: tid.clone(),
        text: "queued item".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
        quoted_message: None,
    })
    .await
    .unwrap();

    let listed = handle_host(&host, &caller, "queue.list", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: lv, .. } = listed else {
        panic!("expected ok queue.list: {listed:?}");
    };
    let input_id = lv["queuedRuns"][0]["inputId"].as_str().unwrap().to_owned();

    // Reproduce the exact ABBA race:
    // 1. Hold the caller's fence.
    // 2. Start a self-targeted `queue.edit` (which awaits the fence first).
    // 3. Enqueue `Msg::Stop` on the actor (whose stop/finish_run also awaits the fence).
    // 4. Release the fence and verify `queue.edit` completes promptly without deadlocking.
    let fence_guard = host.fence_lock(&tid).lock_owned().await;
    let host_clone = host.clone();
    let caller_clone = caller.clone();
    let edit_task = tokio::spawn(async move {
        handle_host(
            &host_clone,
            &caller_clone,
            "queue.edit",
            json!({ "queuedRunId": input_id, "text": "edited during stop race" }),
        )
        .await
    });
    // Yield so `edit_task` parks on `fence_lock` before `Msg::Stop` is queued.
    tokio::task::yield_now().await;
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
    assert!(host.send(
        &tid,
        crate::core::actor::Msg::Stop {
            hold: false,
            fence: None,
            reply: Some(stop_tx),
        }
    ));
    tokio::task::yield_now().await;
    drop(fence_guard);

    let edit_res = tokio::time::timeout(std::time::Duration::from_secs(5), edit_task)
        .await
        .expect("self-targeted queue.edit deadlocked against concurrent Msg::Stop")
        .expect("queue.edit task panicked");
    assert!(edit_res.is_some());
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), stop_rx)
        .await
        .expect("Msg::Stop reply deadlocked");
}

#[tokio::test]
async fn computer_use_request_opens_approval_handoff_and_refuses_excluded_app() {
    let (host, codex, dir) = make_host_with_desk(Some(Arc::new(HostDesk::default()))).await;
    let cwd = dir.path().display().to_string();
    for (idx, mode) in [RuntimeMode::ApprovalRequired, RuntimeMode::Auto]
        .into_iter()
        .enumerate()
    {
        let (_, caller) =
            start_thread_with_mode(&host, &codex, &format!("cua-thread-{idx}"), &cwd, mode).await;

        // Excluded app refused immediately.
        let excluded = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Inspect secrets",
                "apps": ["com.1password.1password"]
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            excluded,
            SurfaceResult::Error { ref error } if error.reason == "app_excluded"
        ));

        // Normal app opens person-only approval handoff outside FullAccess.
        let req = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({
                "purpose": "Check document layout",
                "apps": ["com.apple.TextEdit"],
                "clientRequestId": format!("cua-{idx}")
            }),
        )
        .await
        .unwrap();
        assert!(matches!(
            req,
            SurfaceResult::NeedsHuman { ref handoff, .. }
                if handoff.target_path == "computer_use.request"
        ));
    }
}

#[tokio::test]
async fn computer_use_request_and_update_auto_admit_in_full_access_with_zero_approval_prompts() {
    let (host, codex, dir) = make_host_with_desk(Some(Arc::new(HostDesk::default()))).await;
    let cwd = dir.path().display().to_string();
    let (thread_id, caller) = start_thread_with_mode(
        &host,
        &codex,
        "cua-full-access",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;

    // Excluded password managers remain refused even in FullAccess.
    let excluded = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "Inspect secrets",
            "apps": ["com.1password.1password"]
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        excluded,
        SurfaceResult::Error { ref error } if error.reason == "app_excluded"
    ));

    // Non-excluded apps auto-admit immediately in FullAccess with 0 approval prompts.
    let req = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "Compute sum in Calculator",
            "apps": ["com.apple.calculator"],
            "clientRequestId": "cua-fa-1"
        }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value, .. } = req else {
        panic!("expected immediate Ok in FullAccess, got {req:?}");
    };
    assert_eq!(value["granted"], json!(true));
    assert_eq!(value["apps"], json!(["com.apple.calculator"]));

    // A request without an app list is refused even in FullAccess: whole-desktop control is
    // not available, so apps must be named.
    let general = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "General desktop verification",
            "clientRequestId": "cua-fa-2"
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            general,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
        ),
        "expected invalid_params for a request without apps, got {general:?}"
    );

    // computer_use.update also auto-admits in FullAccess with 0 approval prompts.
    let updated = handle_host(
        &host,
        &caller,
        "computer_use.update",
        json!({
            "apps": ["com.apple.TextEdit"],
            "clientRequestId": "cua-fa-3"
        }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: upd_val, .. } = updated else {
        panic!("expected immediate Ok for update in FullAccess, got {updated:?}");
    };
    assert_eq!(upd_val["updated"], json!(true));

    let fold = host.store().fold(&thread_id).unwrap();
    assert!(
        fold.open_requests.is_empty(),
        "FullAccess computer_use.request/update must open 0 approval requests: {:?}",
        fold.open_requests
    );
}

/// A new bot's thread with its first run started by `input` (None: the person's own
/// send_input from Desktop/Web/Mobile), and the MCP caller of that run.
async fn bot_thread_caller(
    host: &Host,
    codex: &FakeEngine,
    key: &str,
    input: Option<crate::core::actor::NewInput>,
) -> (ThreadId, Caller) {
    let reply = host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: format!("req-{key}"),
            client_request_id: format!("cid-{key}"),
            name: format!("Bot {key}"),
            purpose: "CUA test".into(),
            face: goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "#225588".into(),
                goat: false,
                image_url: None,
                image_crop: None,
            },
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            },
            approved_fallbacks: None,
            final_confirm: None,
        })
        .await
        .expect("create bot");
    let id = host
        .bot(&reply.bot_id.expect("bot id"))
        .expect("bot exists")
        .session_thread_id;
    match input {
        None => {
            host.command(
                serde_json::from_value(json!({
                    "type": "send_input",
                    "reqId": format!("in-{key}"),
                    "clientRequestId": format!("send-{key}"),
                    "threadId": id,
                    "text": "open Calendar and find 493",
                    "mode": "followup"
                }))
                .unwrap(),
            )
            .await
            .unwrap();
        }
        Some(input) => {
            crate::core::commands::ask(host, &id, |tx| crate::core::actor::Msg::Input(input, tx))
                .await
                .expect("input accepted");
        }
    }
    let start = Instant::now();
    let token = loop {
        let token = codex.calls().into_iter().rev().find_map(|c| match c {
            crate::engine::fake::FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == id => Some(mcp_token),
            _ => None,
        });
        if let Some(token) = token {
            break token;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        if let Ok(c) = host.mcp().caller(&grant).await {
            break c;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    (id, caller)
}

/// Owner 2026-12-06 (IMG_3251): the person asked their bot to use Calendar. On the bot's
/// full-access thread a person-started run gets Computer Use with 0 approval prompts; an
/// agent's send on a bot thread still needs a person.
#[tokio::test]
async fn computer_use_request_auto_admits_person_runs_on_full_access_bot_thread_only() {
    let (host, codex, _dir) = make_host_with_desk(Some(Arc::new(HostDesk::default()))).await;
    let (bot, caller) = bot_thread_caller(&host, &codex, "bot-person", None).await;
    assert!(caller_person_started(&host, &caller).await);
    assert!(is_full_access_user_thread(&host, &bot));
    let req = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "Find 493 in Calendar",
            "apps": ["com.apple.iCal"],
            "clientRequestId": "cua-bot-1"
        }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value, .. } = req else {
        panic!("expected immediate Ok on a person's full-access bot run, got {req:?}");
    };
    assert_eq!(value["granted"], json!(true));
    assert_eq!(value["apps"], json!(["com.apple.iCal"]));
    let excluded = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({ "purpose": "Inspect secrets", "apps": ["com.1password.1password"] }),
    )
    .await
    .unwrap();
    assert!(matches!(
        excluded,
        SurfaceResult::Error { ref error } if error.reason == "app_excluded"
    ));
    assert!(host.store().fold(&bot).unwrap().open_requests.is_empty());

    let agent_sent = crate::core::actor::NewInput {
        caller_run: None,
        from: goat2_contracts::InputSource::System,
        created_by: Some(goat2_contracts::Actor::Agent),
        sender_thread_id: Some(ThreadId::new("other-agent")),
        creation_source: Some(goat2_contracts::CreationSource::Mcp),
        text: "open Calendar".into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: None,
        client_request_id: "agent-send-bot".into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
    };
    let (_, agent_caller) = bot_thread_caller(&host, &codex, "bot-agent", Some(agent_sent)).await;
    assert!(!caller_person_started(&host, &agent_caller).await);
    let req = handle_host(
        &host,
        &agent_caller,
        "computer_use.request",
        json!({ "purpose": "Agent CUA", "apps": ["com.apple.iCal"] }),
    )
    .await
    .unwrap();
    assert!(
        matches!(req, SurfaceResult::NeedsHuman { .. }),
        "an agent-sent bot run must need a person, got {req:?}"
    );
}

#[tokio::test]
async fn computer_use_full_access_honors_same_run_deny_blocks_unattended_and_fences_update() {
    let desk = Arc::new(HostDesk::default());
    let (host, codex, dir) = make_host_with_desk(Some(desk.clone())).await;
    let cwd = dir.path().display().to_string();
    let (thread_id, caller) = start_thread_with_mode(
        &host,
        &codex,
        "cua-fa-harden",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;

    // 1. Explicit same-run Deny MUST override FullAccess in both computer_use.request and
    //    computer_use.update.
    let deny_req_id = cua_app_request_id(&thread_id, &caller.run_id, "com.apple.TextEdit");
    host.append(
        &thread_id,
        vec![
            LogEvent::RequestOpened(RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                code_cell_approval: None,
                computer_use_app: Some(ComputerUseApp {
                    app: "com.apple.TextEdit".to_owned(),
                }),
                opened_at: None,
                request_id: deny_req_id.clone(),
                run_id: Some(caller.run_id.clone()),
                item_id: None,
                kind: RequestKind::Approval,
                summary: "Allow GOAT to use com.apple.TextEdit?".to_owned(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: Some(RequestOrigin::Engine),
                expires_at: None,
                secret: None,
                handoff: None,
            }),
            LogEvent::RequestResolved(RequestResolved {
                request_id: deny_req_id,
                outcome: RequestOutcome::Decline,
                option_id: None,
                text: None,
                answers: None,
            }),
        ],
    )
    .unwrap();

    let denied_req = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "Edit document",
            "apps": ["com.apple.TextEdit"],
            "clientRequestId": "cua-fa-deny-req"
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            denied_req,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
        ),
        "FullAccess computer_use.request must honor same-run Deny, got {denied_req:?}"
    );

    let denied_upd = handle_host(
        &host,
        &caller,
        "computer_use.update",
        json!({
            "apps": ["com.apple.TextEdit"],
            "clientRequestId": "cua-fa-deny-upd"
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            denied_upd,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
        ),
        "FullAccess computer_use.update must honor same-run Deny, got {denied_upd:?}"
    );

    // 2. computer_use.update in FullAccess MUST enforce host.fence(caller) for stale runs.
    let mut stale = caller.clone();
    stale.run_id = RunId::new("run_stale_fa_update");
    let fenced_upd = handle_host(
        &host,
        &stale,
        "computer_use.update",
        json!({
            "apps": ["com.apple.calculator"],
            "clientRequestId": "cua-fa-stale-upd"
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            fenced_upd,
            SurfaceResult::Error { ref error } if error.reason == "no_active_run"
        ),
        "FullAccess computer_use.update must reject stale/ended run via fence, got {fenced_upd:?}"
    );

    // 3. Worker thread under a non-FullAccess parent MUST NOT silently auto-admit; both request
    //    and update must require human approval.
    let (ar_parent_tid, _) = start_thread_with_mode(
        &host,
        &codex,
        "cua-ar-parent",
        &cwd,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (_worker_tid, worker_caller) = start_thread_with_text(
        &host,
        &codex,
        "cua-fa-worker",
        &cwd,
        Some(ar_parent_tid),
        "do unattended desktop work",
    )
    .await;

    let worker_req = handle_host(
        &host,
        &worker_caller,
        "computer_use.request",
        json!({
            "purpose": "Unattended calculator access",
            "apps": ["com.apple.calculator"],
            "clientRequestId": "cua-fa-worker-req"
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            worker_req,
            SurfaceResult::NeedsHuman { ref handoff, .. }
                if handoff.target_path == "computer_use.request"
        ),
        "unattended FullAccess worker must require human approval on request, got {worker_req:?}"
    );

    let worker_upd = handle_host(
        &host,
        &worker_caller,
        "computer_use.update",
        json!({
            "apps": ["com.apple.Notes"],
            "clientRequestId": "cua-fa-worker-upd"
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            worker_upd,
            SurfaceResult::NeedsHuman { ref handoff, .. }
                if handoff.target_path == "computer_use.update"
        ),
        "unattended FullAccess worker must require human approval on update, got {worker_upd:?}"
    );
}

#[tokio::test]
async fn computer_use_request_and_update_use_real_cua_desk_admission_and_enforce_scope() {
    let desk = Arc::new(HostDesk::default());
    let (host, codex, dir) = make_host_with_desk(Some(desk.clone())).await;
    let cwd = dir.path().display().to_string();
    // Desk admission prompts apply outside FullAccess (FullAccess auto-admits non-excluded apps).
    let (tid, caller) = start_thread_with_mode(
        &host,
        &codex,
        "cua-desk-thread",
        &cwd,
        RuntimeMode::ApprovalRequired,
    )
    .await;

    // Excluded app refused immediately.
    let excluded = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "Inspect secrets",
            "apps": ["com.1password.1password"]
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        excluded,
        SurfaceResult::Error { ref error } if error.reason == "app_excluded"
    ));

    // Invalid minutes / conflicting timeoutMs / foreground+apps rejected cleanly.
    for bad_args in [
        json!({ "purpose": "Check", "apps": ["com.apple.TextEdit"], "minutes": 0 }),
        json!({ "purpose": "Check", "apps": ["com.apple.TextEdit"], "minutes": 1441 }),
        json!({ "purpose": "Check", "apps": ["com.apple.TextEdit"], "minutes": 5, "timeoutMs": 5000 }),
        json!({ "purpose": "Check", "foreground": true, "apps": ["com.apple.TextEdit"] }),
        json!({ "purpose": "Check" }),
    ] {
        let bad = handle_host(&host, &caller, "computer_use.request", bad_args)
            .await
            .unwrap();
        assert!(
            matches!(
                bad,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
            ),
            "expected invalid_params, got {bad:?}"
        );
    }

    // Requesting TextEdit opens a real CUA desk approval with origin: Engine,
    // computer_use_app: Some(...), and deterministic cua_app_request_id.
    let req = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "Check document layout",
            "apps": ["com.apple.TextEdit"],
            "minutes": 15,
            "clientRequestId": "cua-1"
        }),
    )
    .await
    .unwrap();
    let expected_req_id = cua_app_request_id(&tid, &caller.run_id, "com.apple.TextEdit");
    let SurfaceResult::NeedsHuman { ref handoff, .. } = req else {
        panic!("expected NeedsHuman handoff, got {req:?}");
    };
    assert_eq!(handoff.target_path, "computer_use.request");
    assert_eq!(handoff.handoff_id, expected_req_id.as_str());
    assert!(handoff.expires_at.is_some());

    let opened = host
        .store()
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestOpened(o) if o.request_id == expected_req_id => Some(o),
            _ => None,
        })
        .expect("CUA RequestOpened must be appended to log");
    assert_eq!(opened.origin, Some(RequestOrigin::Engine));
    assert_eq!(
        opened.computer_use_app,
        Some(ComputerUseApp {
            app: "com.apple.TextEdit".to_owned(),
        })
    );
    assert!(opened.expires_at.is_some());

    // Resolve via UI ResolveRequest -> HostDesk immediately recognizes admission.
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "res-cua-1".into(),
        client_request_id: "res-cua-key-1".into(),
        thread_id: tid.clone(),
        request_id: expected_req_id.clone(),
        outcome: RequestOutcome::AcceptForSession,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
    assert_eq!(
        desk.answer(&tid, &caller.run_id, "com.apple.TextEdit")
            .await,
        Some(AppAnswer::AlwaysAllow)
    );
    assert!(
        desk.always_allowed_apps(&tid)
            .unwrap()
            .iter()
            .any(|a| a == "com.apple.TextEdit")
    );

    // Re-requesting TextEdit now grants cleanly instead of looping!
    let granted = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "Check document layout",
            "apps": ["com.apple.TextEdit"],
            "minutes": 15
        }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: gv, .. } = granted else {
        panic!("expected granted Ok after approval, got {granted:?}");
    };
    assert_eq!(gv["granted"], json!(true));
    assert_eq!(gv["minutes"], json!(15));
    assert_eq!(gv["foreground"], json!(false));

    // Early grant MUST still call host.fence(caller) so stale/ended runs fail with no_active_run.
    let mut stale = caller.clone();
    stale.run_id = RunId::new("run_ended");
    let fenced_early = handle_host(
        &host,
        &stale,
        "computer_use.request",
        json!({
            "purpose": "Check document layout",
            "apps": ["com.apple.TextEdit"]
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        fenced_early,
        SurfaceResult::Error { ref error } if error.reason == "no_active_run"
    ));

    // Foreground mode opens a person-only approval handoff and grants once approved (S1-12).
    let fg_req = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "Focus dialog window",
            "foreground": true,
            "minutes": 5
        }),
    )
    .await
    .unwrap();
    let SurfaceResult::NeedsHuman {
        handoff: fg_handoff,
        ..
    } = fg_req
    else {
        panic!("expected NeedsHuman for foreground:true, got {fg_req:?}");
    };
    assert_eq!(fg_handoff.kind, "approval");
    assert_eq!(fg_handoff.target_path, "computer_use.request");
    host.append(
        &caller.thread_id,
        vec![LogEvent::RequestResolved(RequestResolved {
            request_id: RequestId::new(fg_handoff.handoff_id),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })],
    )
    .unwrap();
    let fg_granted = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({
            "purpose": "Focus dialog window",
            "foreground": true,
            "minutes": 5
        }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: fgv, .. } = fg_granted else {
        panic!("expected granted Ok for approved foreground:true, got {fg_granted:?}");
    };
    assert_eq!(fgv["granted"], json!(true));
    assert_eq!(fgv["foreground"], json!(true));
    assert_eq!(fgv["apps"], json!([]));
    assert_eq!(fgv["minutes"], json!(5));

    // computer_use.update scope & validation:
    // 1) Refuses host-wide `enabled` toggle from thread callers.
    let toggle = handle_host(
        &host,
        &caller,
        "computer_use.update",
        json!({ "enabled": false }),
    )
    .await
    .unwrap();
    assert!(matches!(
        toggle,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "not_allowed"
    ));

    // 2) Refuses empty update, blank revokeApps, and overlap between apps & revokeApps.
    for bad_update in [
        json!({}),
        json!({ "revokeApps": ["   "] }),
        json!({ "apps": ["com.apple.TextEdit"], "revokeApps": ["com.apple.textedit"] }),
    ] {
        let res = handle_host(&host, &caller, "computer_use.update", bad_update)
            .await
            .unwrap();
        assert!(
            matches!(
                res,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::InvalidRequest && error.reason == "invalid_params"
            ),
            "expected invalid_params, got {res:?}"
        );
    }

    // 3) Denied app in update refuses with app_denied BEFORE mutating revocations.
    let notes_req = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({ "purpose": "Read notes", "apps": ["com.apple.Notes"] }),
    )
    .await
    .unwrap();
    let SurfaceResult::NeedsHuman {
        handoff: notes_h, ..
    } = notes_req
    else {
        panic!("expected NeedsHuman for Notes, got {notes_req:?}");
    };
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "res-notes-deny".into(),
        client_request_id: "res-notes-deny-key".into(),
        thread_id: tid.clone(),
        request_id: RequestId::new(notes_h.handoff_id),
        outcome: RequestOutcome::Decline,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
    let denied_update = handle_host(
        &host,
        &caller,
        "computer_use.update",
        json!({
            "apps": ["com.apple.Notes"],
            "revokeApps": ["com.apple.TextEdit"]
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        denied_update,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
    ));
    assert!(
        desk.always_allowed_apps(&tid)
            .unwrap()
            .iter()
            .any(|a| a == "com.apple.TextEdit"),
        "failed update must not have revoked TextEdit"
    );

    // 4) Revoking TextEdit via computer_use.update removes it from HostDesk.
    let revoked = handle_host(
        &host,
        &caller,
        "computer_use.update",
        json!({ "revokeApps": ["com.apple.TextEdit"] }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: rv, .. } = revoked else {
        panic!("expected ok revoke, got {revoked:?}");
    };
    assert_eq!(rv["updated"], json!(true));
    assert_eq!(rv["revokedApps"], json!(["com.apple.TextEdit"]));
    assert!(
        !desk
            .always_allowed_apps(&tid)
            .unwrap()
            .iter()
            .any(|a| a == "com.apple.TextEdit")
    );

    // 5) Requesting a new app via computer_use.update routes into real CUA desk approval.
    let add_app = handle_host(
        &host,
        &caller,
        "computer_use.update",
        json!({ "apps": ["com.apple.Safari"] }),
    )
    .await
    .unwrap();
    let expected_safari_id = cua_app_request_id(&tid, &caller.run_id, "com.apple.Safari");
    let SurfaceResult::NeedsHuman {
        handoff: safari_h, ..
    } = add_app
    else {
        panic!("expected NeedsHuman for Safari update, got {add_app:?}");
    };
    assert_eq!(safari_h.target_path, "computer_use.update");
    assert_eq!(safari_h.handoff_id, expected_safari_id.as_str());
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "res-safari-1".into(),
        client_request_id: "res-safari-key-1".into(),
        thread_id: tid.clone(),
        request_id: expected_safari_id,
        outcome: RequestOutcome::Accept,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
    assert_eq!(
        desk.answer(&tid, &caller.run_id, "com.apple.Safari").await,
        Some(AppAnswer::AllowOnce)
    );
}

#[tokio::test]
async fn launched_by_lineage_authorizes_extra_dispatch_after_restart() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (launcher_tid, caller) = start_thread(&host, &codex, "launcher-thread", &cwd).await;

    let make_engine = || EngineConfig {
        additional_workspace_roots: None,
        interaction_mode: None,
        provider_instance_id: "codex".into(),
        model_selection: ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        },
        runtime_mode: RuntimeMode::FullAccess,
        cwd: cwd.clone(),
    };

    // Persisted local launch (card.launched_by with environment_id: None) WITHOUT any
    // live entry in host.remote_dispatch(), simulating authorization after host restart.
    let launched = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            title: "Launched by launcher".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(launcher_tid.as_str()).unwrap(),
                environment_id: None,
                environment_label: None,
                thread_title: Some("Launcher".into()),
                via: Some(LaunchLineageVia::ThreadLaunch),
                work_kind: None,
                run_id: None,
            }),
            side_chat_of: None,
            engine: make_engine(),
            bot_work_kind: None,
        },
    )
    .unwrap();

    // Remote-origin thread with matching thread_id but non-null environment_id must NOT be authorized.
    let remote_origin = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            title: "Remote origin launch".into(),
            bot_id: None,
            parent: None,
            launched_by: Some(LaunchLineage {
                kind: LaunchLineageKind::Launch,
                thread_id: ProjectText::parse(launcher_tid.as_str()).unwrap(),
                environment_id: Some(ProjectText::parse("peer-remote").unwrap()),
                environment_label: Some("Peer Remote".into()),
                thread_title: Some("Launcher".into()),
                via: Some(LaunchLineageVia::SshThreadLaunch),
                work_kind: None,
                run_id: None,
            }),
            side_chat_of: None,
            engine: make_engine(),
            bot_work_kind: None,
        },
    )
    .unwrap();

    // pull_request.link + pull_request.list + queue.list + review_findings.export all authorize `launched`.
    let linked = handle_host(
        &host,
        &caller,
        "pull_request.link",
        json!({
            "threadId": launched.id,
            "url": "https://github.com/acme/repo/pull/55"
        }),
    )
    .await
    .unwrap();
    assert!(linked.is_ok(), "launched_by PR link failed: {linked:?}");

    let pr_list = handle_host(&host, &caller, "pull_request.list", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: prv, .. } = pr_list else {
        panic!("expected ok pull_request.list: {pr_list:?}");
    };
    assert_eq!(prv["total"], json!(1));
    assert_eq!(prv["pullRequests"][0]["threadId"], json!(launched.id));

    let q_list = handle_host(
        &host,
        &caller,
        "queue.list",
        json!({ "threadId": launched.id }),
    )
    .await
    .unwrap();
    assert!(q_list.is_ok(), "launched_by queue.list failed: {q_list:?}");

    let rev_exp = handle_host(
        &host,
        &caller,
        "review_findings.export",
        json!({ "taskId": launched.id }),
    )
    .await
    .unwrap();
    assert!(
        rev_exp.is_ok(),
        "launched_by review_findings.export failed: {rev_exp:?}"
    );

    // Remote-origin lineage is refused with not_your_child.
    let denied = handle_host(
        &host,
        &caller,
        "queue.list",
        json!({ "threadId": remote_origin.id }),
    )
    .await
    .unwrap();
    assert!(matches!(
        denied,
        SurfaceResult::Error { ref error } if error.reason == "not_your_child"
    ));
}

#[test]
fn ssh_host_status_rejects_ambiguous_display_name_collision() {
    let machines = vec![
        json!({ "status": { "machine": { "nodeId": "node-a", "name": "Build Box" } } }),
        json!({ "status": { "machine": { "nodeId": "node-b", "name": "build box" } } }),
        json!({ "status": { "machine": { "nodeId": "node-c", "name": "Unique Host" } } }),
    ];

    // Colliding display name fails closed with ambiguous_host.
    let err = *select_ssh_host_match("Build Box", &machines).unwrap_err();
    assert!(matches!(
        err,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::InvalidRequest && error.reason == "ambiguous_host"
    ));

    // Unique display name resolves cleanly (case-insensitively).
    let unique = select_ssh_host_match("unique host", &machines)
        .unwrap()
        .expect("unique host match");
    assert_eq!(unique["status"]["machine"]["nodeId"], json!("node-c"));

    // Exact nodeId disambiguates colliding display names.
    let exact = select_ssh_host_match("node-b", &machines)
        .unwrap()
        .expect("exact nodeId match");
    assert_eq!(exact["status"]["machine"]["nodeId"], json!("node-b"));
}

#[tokio::test]
async fn ssh_host_list_and_thread_launch_bridge() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (_, caller) = start_thread(&host, &codex, "ssh-thread", &cwd).await;

    let list = handle_host(&host, &caller, "ssh.host_list", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: lv, .. } = list else {
        panic!("expected ok ssh.host_list: {list:?}");
    };
    assert!(lv.get("hosts").and_then(Value::as_array).is_some());
    assert_eq!(lv["thisMachine"]["nodeId"], json!("local-dev"));

    // ssh.thread_launch bridges to thread.launch and reports unknown peer cleanly.
    let launched = handle_host(
        &host,
        &caller,
        "ssh.thread_launch",
        json!({
            "host": "nonexistent-peer",
            "cwd": cwd,
            "title": "Remote check"
        }),
    )
    .await
    .unwrap();
    assert!(matches!(launched, SurfaceResult::Error { .. }));
}

#[tokio::test]
async fn ssh_host_prepare_mcp_enforces_validation_auth_and_runs_transport() {
    use crate::ssh::host_prepare::{SshExecOutput, SshTransport, SshTransportError};
    use std::path::Path;

    struct ReadyTransport;

    #[async_trait::async_trait]
    impl SshTransport for ReadyTransport {
        async fn exec(
            &self,
            _host: &str,
            remote_cmd: &str,
            _timeout: Duration,
        ) -> Result<SshExecOutput, SshTransportError> {
            if remote_cmd.contains("uname -s") {
                return Ok(SshExecOutput {
                    exit_code: 0,
                    stdout: [
                        "OS=Linux",
                        "ARCH=x86_64",
                        "BIN=/home/ubuntu/.local/bin/goat2-host",
                        "VERSION=0.2.0",
                        "HEALTHY=yes",
                        "WRITABLE=yes",
                    ]
                    .join("\n"),
                    stderr: String::new(),
                });
            }
            Ok(SshExecOutput {
                exit_code: 0,
                stdout: "PROVIDER\tcodex\t1\t/usr/local/bin/codex\t1\t0.167.2\nPROVIDER\tocx\t1\t/usr/local/bin/ocx\t1\t2.98.0\n".into(),
                stderr: String::new(),
            })
        }

        async fn upload_file(
            &self,
            _host: &str,
            _local_path: &Path,
            _remote_path: &str,
            _timeout: Duration,
        ) -> Result<(), SshTransportError> {
            Ok(())
        }
    }

    // Verify Debug redacts joinCode.
    let dbg = format!(
        "{:?}",
        SshHostPrepareArgs {
            host: "build-1".into(),
            archive: None,
            binary: None,
            sha256: None,
            base_url: None,
            version: None,
            data_dir: None,
            join_code: Some("super-secret-join-code".into()),
            port: None,
            force_upgrade: None,
            client_request_id: "req-1".into(),
        }
    );
    assert!(!dbg.contains("super-secret-join-code"));
    assert!(dbg.contains("[REDACTED]"));

    let (host, codex, dir) = make_host().await;
    host.set_ssh_transport(Arc::new(ReadyTransport));
    let cwd = dir.path().display().to_string();
    let (_, owner_caller) = start_thread(&host, &codex, "ssh-prepare-owner", &cwd).await;

    // 1. Metacharacter host is rejected fail-closed.
    let bad = handle_host(
        &host,
        &owner_caller,
        "ssh.host_prepare",
        json!({
            "host": "evil;rm -rf /",
            "clientRequestId": "ssh-prep-bad"
        }),
    )
    .await
    .unwrap();
    assert!(matches!(bad, SurfaceResult::Error { .. }), "{bad:?}");

    // 2. Worker/child caller is refused fail-closed.
    let mut worker_caller = owner_caller.clone();
    worker_caller.kind = ThreadKind::Worker;
    let denied = handle_host(
        &host,
        &worker_caller,
        "ssh.host_prepare",
        json!({
            "host": "build-1",
            "clientRequestId": "ssh-prep-worker"
        }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            denied,
            SurfaceResult::Error { ref error, .. }
                if error.code == ErrorCode::PermissionDenied
        ),
        "worker caller must be denied: {denied:?}"
    );

    // 3. Top-level owner thread succeeds with structured result.
    let ok = handle_host(
        &host,
        &owner_caller,
        "ssh.host_prepare",
        json!({
            "host": "build-1",
            "port": 3773,
            "clientRequestId": "ssh-prep-ok"
        }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value, .. } = ok else {
        panic!("expected ok ssh.host_prepare: {ok:?}");
    };
    assert_eq!(value["host"], json!("build-1"));
    assert_eq!(value["status"], json!("ready"));
    assert_eq!(value["stage"], json!("complete"));
    assert_eq!(value["serverHealthy"], json!(true));
}

#[tokio::test]
async fn docs_search_and_docs_read_work_through_host_and_block_traversal() {
    let (host, codex, _host_dir) = make_host().await;
    // Keep the workspace outside host's private data_dir so PrivateData allows workspace docs.
    let ws_container = tempfile::tempdir().unwrap();
    let workspace = ws_container.path().join("ws");
    let docs_dir = workspace.join("docs");
    std::fs::create_dir_all(&docs_dir).unwrap();
    std::fs::write(
        docs_dir.join("architecture.md"),
        "# Architecture Overview\nGOAT uses isolated worktrees.\n## Details\nLine four details.\n",
    )
    .unwrap();
    std::fs::write(docs_dir.join("script.sh"), "#!/bin/sh\necho blocked\n").unwrap();
    std::fs::write(docs_dir.join("config.json"), "{\"blocked\": true}\n").unwrap();
    let outside = ws_container.path().join("outside.txt");
    std::fs::write(&outside, "SECRET_OUTSIDE_CONTENT").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, docs_dir.join("leak.md")).unwrap();
        std::os::unix::fs::symlink(
            docs_dir.join("architecture.md"),
            docs_dir.join("internal-link.md"),
        )
        .unwrap();
    }
    // Windows: a symlink needs the create-symlink privilege (elevated, or Developer Mode). Without it
    // there is no symlink to refuse, so the two symlink cases are left out below; reading a file that
    // does not exist is a plain NotFound.
    #[cfg(windows)]
    let symlinks_made = std::os::windows::fs::symlink_file(&outside, docs_dir.join("leak.md"))
        .is_ok()
        && std::os::windows::fs::symlink_file(
            docs_dir.join("architecture.md"),
            docs_dir.join("internal-link.md"),
        )
        .is_ok();
    #[cfg(not(windows))]
    let symlinks_made = cfg!(unix);

    let cwd = workspace.display().to_string();
    let (_, caller) = start_thread(&host, &codex, "docs-thread", &cwd).await;

    // Bundled + workspace search via handle_host, plus cursor pagination.
    let search = handle_host(
        &host,
        &caller,
        "docs.search",
        json!({ "query": "Architecture Overview", "scope": "all", "limit": 5 }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: sv, .. } = search else {
        panic!("expected ok docs.search: {search:?}");
    };
    let matches = sv["matches"].as_array().unwrap();
    assert!(!matches.is_empty());
    assert_eq!(matches[0]["path"], "docs/architecture.md");
    assert_eq!(matches[0]["source"], "workspace");
    assert!(sv.get("nextCursor").is_some());

    let search_p1 = handle_host(
        &host,
        &caller,
        "docs.search",
        json!({ "query": "GOAT", "scope": "bundled", "limit": 2 }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: sp1, .. } = search_p1 else {
        panic!("expected ok paged docs.search: {search_p1:?}");
    };
    assert_eq!(sp1["truncated"], true);
    let search_cursor = sp1["nextCursor"].as_str().unwrap().to_owned();
    let search_p2 = handle_host(
        &host,
        &caller,
        "docs.search",
        json!({ "query": "GOAT", "scope": "bundled", "limit": 2, "cursor": search_cursor }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: sp2, .. } = search_p2 else {
        panic!("expected ok second page docs.search: {search_p2:?}");
    };
    assert_ne!(sp1["matches"][0]["path"], sp2["matches"][0]["path"]);

    // docs.read {} without path lists bundled + workspace guides.
    let listed = handle_host(&host, &caller, "docs.read", json!({}))
        .await
        .unwrap();
    let SurfaceResult::Ok { value: lv, .. } = listed else {
        panic!("expected ok docs.read listing: {listed:?}");
    };
    let guides = lv["guides"].as_array().unwrap();
    assert!(guides.iter().any(|g| g["path"] == "bundled/worktrees.md"));
    assert!(guides.iter().any(|g| g["path"] == "docs/architecture.md"));
    assert!(!guides.iter().any(|g| g["path"] == "docs/script.sh"));

    // Bundled read via `page` alias + `section` jump through handle_host.
    let bundled = handle_host(
        &host,
        &caller,
        "docs.read",
        json!({ "page": "bundled/worktrees.md", "section": "goat.json Fields", "maxLines": 10 }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: bv, .. } = bundled else {
        panic!("expected ok bundled docs.read: {bundled:?}");
    };
    assert_eq!(bv["source"], "bundled");
    assert!(bv["content"].as_str().unwrap().contains("goat.json"));

    // Workspace read bounded by startLine / maxLines, then continued with nextCursor.
    let ws_read = handle_host(
        &host,
        &caller,
        "docs.read",
        json!({ "path": "docs/architecture.md", "startLine": 2, "maxLines": 1 }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: wv, .. } = ws_read else {
        panic!("expected ok workspace docs.read: {ws_read:?}");
    };
    assert_eq!(wv["source"], "workspace");
    assert_eq!(wv["content"], "GOAT uses isolated worktrees.");
    assert_eq!(wv["truncated"], true);
    let next_cursor = wv["nextCursor"].as_str().unwrap().to_owned();

    let ws_cont = handle_host(
        &host,
        &caller,
        "docs.read",
        json!({ "path": "docs/architecture.md", "cursor": next_cursor, "maxLines": 10 }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: wcv, .. } = ws_cont else {
        panic!("expected ok continued workspace docs.read: {ws_cont:?}");
    };
    assert_eq!(wcv["startLine"], 3);
    assert_eq!(wcv["truncated"], false);
    assert!(wcv["nextCursor"].is_null());
    assert!(
        wcv["content"]
            .as_str()
            .unwrap()
            .contains("Line four details.")
    );

    // Path traversal (both separators, on every OS), disallowed extensions, and symlink opens are
    // rejected without leaking paths.
    for bad in [
        "../outside.txt",
        "..\\outside.txt",
        "docs\\..\\..\\outside.txt",
        "/etc/passwd",
        "docs/leak.md",
        "docs/internal-link.md",
        "docs/script.sh",
        "docs/config.json",
    ] {
        if !symlinks_made && matches!(bad, "docs/leak.md" | "docs/internal-link.md") {
            continue;
        }
        let res = handle_host(&host, &caller, "docs.read", json!({ "path": bad }))
            .await
            .unwrap();
        let SurfaceResult::Error { error } = res else {
            panic!("expected rejection for {bad}, got {res:?}");
        };
        assert!(
            matches!(
                error.code,
                ErrorCode::InvalidRequest | ErrorCode::PermissionDenied
            ),
            "unexpected error code for {bad:?}: {error:?}"
        );
        assert!(!error.message.contains("SECRET_OUTSIDE_CONTENT"));
        assert!(
            !error
                .message
                .contains(&ws_container.path().display().to_string())
        );
    }
}

#[tokio::test]
async fn environment_read_reports_host_runtime_toolchains_without_secrets() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (_, caller) = start_thread(&host, &codex, "env-thread", &cwd).await;

    // Deterministic prober verifies schema, OS, runtime, workspace, and toolchains.
    let probed = super::super::environment::execute_with_prober(
        &host,
        &caller,
        super::super::environment::EnvironmentReadArgs {
            include_toolchains: Some(true),
        },
        |name| async move {
            super::super::environment::ToolchainInfo {
                name: name.to_owned(),
                available: name == "git" || name == "rustc",
                version: match name {
                    "git" => Some("git version 2.45.0".to_owned()),
                    "rustc" => Some("rustc 1.95.0".to_owned()),
                    _ => None,
                },
            }
        },
    )
    .await;
    let SurfaceResult::Ok { value: pv, .. } = probed else {
        panic!("expected ok environment.read: {probed:?}");
    };
    assert_eq!(pv["os"]["name"], std::env::consts::OS);
    assert_eq!(pv["os"]["arch"], std::env::consts::ARCH);
    assert_eq!(pv["runtime"]["hostVersion"], env!("CARGO_PKG_VERSION"));
    assert!(pv["runtime"]["cpuCount"].as_u64().unwrap() >= 1);
    assert_eq!(pv["runtime"]["dataDirConfigured"], true);
    assert_eq!(pv["runtime"]["workspace"]["hasWorkspace"], true);

    let toolchains = pv["toolchains"].as_array().unwrap();
    assert_eq!(
        toolchains.len(),
        super::super::environment::ALLOWED_TOOLCHAINS.len()
    );
    assert_eq!(toolchains[0]["name"], "git");
    assert_eq!(toolchains[0]["available"], true);
    assert_eq!(toolchains[0]["version"], "git version 2.45.0");

    // Zero secrets or private host paths leaked anywhere in JSON output.
    let rendered = serde_json::to_string(&pv).unwrap();
    assert!(!rendered.contains(&host.options().data_dir.display().to_string()));
    assert!(!rendered.contains("TOKEN"));
    assert!(!rendered.contains("SECRET"));
    assert!(!rendered.contains("PASSWORD"));

    // includeToolchains: false via handle_host omits toolchains cleanly and skips probing.
    let minimal = handle_host(
        &host,
        &caller,
        "environment.read",
        json!({ "includeToolchains": false }),
    )
    .await
    .unwrap();
    let SurfaceResult::Ok { value: mv, .. } = minimal else {
        panic!("expected ok minimal environment.read: {minimal:?}");
    };
    assert!(mv.get("toolchains").is_none());
    assert_eq!(mv["os"]["name"], std::env::consts::OS);
}

#[tokio::test]
async fn approval_required_gates_all_extra_write_paths_without_mutating_until_approved() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (foreign_tid, _) = start_thread(&host, &codex, "appr-foreign", &cwd).await;

    let count_grant_requests = |tid: &ThreadId| -> usize {
        host.store()
            .read_after(tid, 0)
            .unwrap()
            .into_iter()
            .filter(|l| {
                matches!(
                    &l.event,
                    LogEvent::RequestOpened(o)
                        if crate::grants::is_grant_request(&o.request_id)
                )
            })
            .count()
    };

    // 1) Pre-approval validation refuses bad args / foreign threads without opening any card.
    let (val_tid, val_caller) = start_thread_with_parent_and_mode(
        &host,
        &codex,
        "appr-validate",
        &cwd,
        None,
        "hello",
        RuntimeMode::ApprovalRequired,
    )
    .await;
    assert!(is_approval_gated_write_path("pull_request.link"));
    assert!(is_approval_gated_write_path("queue.edit"));
    assert!(is_approval_gated_write_path("queue.cancel"));
    assert!(is_approval_gated_write_path("queue.reorder"));
    assert!(is_approval_gated_write_path("queue.resume"));
    assert!(is_approval_gated_write_path("review_findings.record"));
    assert!(is_approval_gated_write_path("task.cancel"));
    assert!(!is_approval_gated_write_path("queue.list"));

    for (path, bad_args, expected_reason) in [
        (
            "pull_request.link",
            json!({ "url": "not-a-url" }),
            "invalid_params",
        ),
        (
            "pull_request.link",
            json!({ "threadId": foreign_tid, "url": "https://github.com/acme/repo/pull/1" }),
            "not_your_child",
        ),
        (
            "queue.edit",
            json!({ "queuedRunId": "inp_1", "text": "   " }),
            "invalid_params",
        ),
        (
            "queue.cancel",
            json!({ "threadId": foreign_tid, "queuedRunId": "inp_1" }),
            "not_your_child",
        ),
        (
            "queue.reorder",
            json!({ "queuedRunId": "inp_1", "beforeRunId": "inp_1" }),
            "invalid_params",
        ),
        (
            "queue.resume",
            json!({ "threadId": foreign_tid }),
            "not_your_child",
        ),
        (
            "review_findings.record",
            json!({
                "taskId": val_tid,
                "entries": [{
                    "kind": "decision",
                    "findingId": "f-1",
                    "severity": "low",
                    "cites": "src/lib.rs:1",
                    "summary": "s",
                    "decision": "accepted",
                    "evidence": null
                }]
            }),
            "not_a_review_task",
        ),
        (
            "task.cancel",
            json!({ "taskId": val_tid, "reason": "   " }),
            "invalid_params",
        ),
        (
            "task.cancel",
            json!({ "taskId": val_tid }),
            "not_your_child",
        ),
    ] {
        let res = authorize_extra_write(&host, &val_caller, path, &bad_args)
            .await
            .expect_err("invalid precheck must fail");
        assert!(
            matches!(res, SurfaceResult::Error { ref error } if error.reason == expected_reason),
            "{path} expected {expected_reason}, got {res:?}"
        );
    }
    assert_eq!(
        count_grant_requests(&val_tid),
        0,
        "invalid args or unauthorized targets must never open approval cards"
    );

    // 2) Decline path: pull_request.link (pr.open), queue.edit (threads.launch), review_findings.record.
    let (dec_tid, dec_caller) = start_thread_with_parent_and_mode(
        &host,
        &codex,
        "appr-decline",
        &cwd,
        None,
        "hello",
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (dec_review_tid, _) = start_thread_with_parent_and_mode(
        &host,
        &codex,
        "appr-decline-rev",
        &cwd,
        Some(dec_tid.clone()),
        "Act as the review sub-agent for this task. Review changes.",
        RuntimeMode::FullAccess,
    )
    .await;

    let pr_args = json!({ "url": "https://github.com/acme/repo/pull/77" });
    let pr_nh = handle_host(&host, &dec_caller, "pull_request.link", pr_args.clone())
        .await
        .unwrap();
    let SurfaceResult::NeedsHuman {
        handoff: pr_h,
        next: pr_next,
        ..
    } = pr_nh
    else {
        panic!("expected NeedsHuman for pull_request.link, got {pr_nh:?}");
    };
    assert!(pr_h.handoff_id.starts_with("grant_"));
    assert_eq!(pr_h.target_path, "pull_request.link");
    assert_eq!(pr_next.as_ref().map(|n| n.after.as_str()), Some("approval"));
    assert!(
        !load_pr_links(&host.options().data_dir)
            .unwrap()
            .contains_key(dec_tid.as_str()),
        "PR link must not be persisted before approval"
    );
    resolve_approval(
        &host,
        &dec_tid,
        &pr_h.handoff_id,
        RequestOutcome::Decline,
        "dec-pr",
    )
    .await;
    let pr_denied = handle_host(&host, &dec_caller, "pull_request.link", pr_args)
        .await
        .unwrap();
    assert!(matches!(
        pr_denied,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "capability_denied"
    ));

    let rev_args = json!({
        "taskId": dec_review_tid,
        "entries": [{
            "kind": "decision",
            "findingId": "f-dec",
            "severity": "low",
            "cites": "src/lib.rs:1",
            "summary": "Finding",
            "decision": "accepted",
            "evidence": null
        }],
        "clientRequestId": "rev-dec-1"
    });
    let rev_nh = handle_host(
        &host,
        &dec_caller,
        "review_findings.record",
        rev_args.clone(),
    )
    .await
    .unwrap();
    let SurfaceResult::NeedsHuman { handoff: rev_h, .. } = rev_nh else {
        panic!("expected NeedsHuman for review_findings.record, got {rev_nh:?}");
    };
    assert!(rev_h.handoff_id.starts_with("grant_"));
    let rev_path = host
        .options()
        .data_dir
        .join(REVIEW_FINDINGS_DIR)
        .join(safe_review_task_filename(dec_review_tid.as_str()).unwrap());
    assert!(
        !rev_path.exists(),
        "review ledger must not be written before approval"
    );
    resolve_approval(
        &host,
        &dec_tid,
        &rev_h.handoff_id,
        RequestOutcome::Decline,
        "dec-rev",
    )
    .await;
    let rev_denied = handle_host(&host, &dec_caller, "review_findings.record", rev_args)
        .await
        .unwrap();
    assert!(matches!(
        rev_denied,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "capability_denied"
    ));

    let tc_nh = McpHost::task_cancel(
        host.mcp(),
        &dec_caller,
        api::TaskCancelArgs {
            task_id: dec_review_tid.clone(),
            reason: Some("stop".to_owned()),
            client_request_id: Some("tc-dec-1".to_owned()),
            host: None,
        },
    )
    .await;
    let SurfaceResult::NeedsHuman { handoff: tc_h, .. } = tc_nh else {
        panic!("expected NeedsHuman for task.cancel, got {tc_nh:?}");
    };
    assert!(tc_h.handoff_id.starts_with("grant_"));
    assert!(
        host.runtime_of(&dec_review_tid).is_some_and(|rt| rt.busy),
        "child task must remain running before approval"
    );
    resolve_approval(
        &host,
        &dec_tid,
        &tc_h.handoff_id,
        RequestOutcome::Decline,
        "dec-tc",
    )
    .await;
    let tc_denied = McpHost::task_cancel(
        host.mcp(),
        &dec_caller,
        api::TaskCancelArgs {
            task_id: dec_review_tid.clone(),
            reason: Some("stop".to_owned()),
            client_request_id: Some("tc-dec-1".to_owned()),
            host: None,
        },
    )
    .await;
    assert!(matches!(
        tc_denied,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::PermissionDenied && error.reason == "capability_denied"
    ));

    // 3) Accept path: verify all 7 paths gate first, then execute cleanly after Accept.
    let (acc_tid, acc_caller) = start_thread_with_parent_and_mode(
        &host,
        &codex,
        "appr-accept",
        &cwd,
        None,
        "hello",
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (acc_review_tid, _) = start_thread_with_parent_and_mode(
        &host,
        &codex,
        "appr-accept-rev",
        &cwd,
        Some(acc_tid.clone()),
        "Act as the review sub-agent for this task. Review changes.",
        RuntimeMode::FullAccess,
    )
    .await;
    for (i, text) in ["queued one", "queued two"].into_iter().enumerate() {
        host.command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("aq-{i}"),
            client_request_id: format!("aqk-{i}"),
            thread_id: acc_tid.clone(),
            text: text.to_owned(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    }
    let SurfaceResult::Ok { value: qlist, .. } =
        handle_host(&host, &acc_caller, "queue.list", json!({}))
            .await
            .unwrap()
    else {
        panic!("expected queue.list ok");
    };
    let q1 = qlist["queuedRuns"][0]["inputId"]
        .as_str()
        .unwrap()
        .to_owned();
    let q2 = qlist["queuedRuns"][1]["inputId"]
        .as_str()
        .unwrap()
        .to_owned();

    // 3a) pull_request.link -> NeedsHuman -> Accept -> Ok.
    let pr_ok_args = json!({ "url": "https://github.com/acme/repo/pull/88" });
    let SurfaceResult::NeedsHuman {
        handoff: pr_acc_h, ..
    } = handle_host(&host, &acc_caller, "pull_request.link", pr_ok_args.clone())
        .await
        .unwrap()
    else {
        panic!("expected NeedsHuman for pull_request.link");
    };
    resolve_approval(
        &host,
        &acc_tid,
        &pr_acc_h.handoff_id,
        RequestOutcome::Accept,
        "acc-pr",
    )
    .await;
    let pr_done = handle_host(&host, &acc_caller, "pull_request.link", pr_ok_args)
        .await
        .unwrap();
    assert!(pr_done.is_ok(), "{pr_done:?}");

    // 3b) review_findings.record -> NeedsHuman -> Accept -> Ok.
    let rev_ok_args = json!({
        "taskId": acc_review_tid,
        "entries": [{
            "kind": "decision",
            "findingId": "f-acc",
            "severity": "low",
            "cites": "src/lib.rs:2",
            "summary": "Approved finding",
            "decision": "accepted",
            "evidence": null
        }],
        "clientRequestId": "rev-acc-1"
    });
    let SurfaceResult::NeedsHuman {
        handoff: rev_acc_h, ..
    } = handle_host(
        &host,
        &acc_caller,
        "review_findings.record",
        rev_ok_args.clone(),
    )
    .await
    .unwrap()
    else {
        panic!("expected NeedsHuman for review_findings.record");
    };
    resolve_approval(
        &host,
        &acc_tid,
        &rev_acc_h.handoff_id,
        RequestOutcome::Accept,
        "acc-rev",
    )
    .await;
    let rev_done = handle_host(&host, &acc_caller, "review_findings.record", rev_ok_args)
        .await
        .unwrap();
    assert!(rev_done.is_ok(), "{rev_done:?}");

    // 3c) queue.{edit,reorder,cancel,resume} + task.cancel (all threads.launch scope).
    // Before approval, every one of them returns NeedsHuman without mutating queue state.
    for (path, payload) in [
        (
            "queue.edit",
            json!({ "queuedRunId": q1.clone(), "text": "edited" }),
        ),
        (
            "queue.reorder",
            json!({ "queuedRunIds": [q2.clone(), q1.clone()] }),
        ),
        ("queue.cancel", json!({ "queuedRunId": q2.clone() })),
        ("queue.resume", json!({})),
    ] {
        let res = handle_host(&host, &acc_caller, path, payload)
            .await
            .unwrap();
        assert!(
            matches!(
                res,
                SurfaceResult::NeedsHuman { ref handoff, .. }
                    if handoff.target_path == path && handoff.handoff_id.starts_with("grant_")
            ),
            "{path} expected NeedsHuman, got {res:?}"
        );
    }
    let SurfaceResult::Ok {
        value: qlist_before,
        ..
    } = handle_host(&host, &acc_caller, "queue.list", json!({}))
        .await
        .unwrap()
    else {
        panic!("expected queue.list ok");
    };
    assert_eq!(qlist_before["queuedRuns"].as_array().unwrap().len(), 2);
    assert_eq!(qlist_before["queuedRuns"][0]["text"], json!("queued one"));

    let SurfaceResult::NeedsHuman {
        handoff: tl_acc_h, ..
    } = McpHost::task_cancel(
        host.mcp(),
        &acc_caller,
        api::TaskCancelArgs {
            task_id: acc_review_tid.clone(),
            reason: Some("done".to_owned()),
            client_request_id: Some("tc-acc-1".to_owned()),
            host: None,
        },
    )
    .await
    else {
        panic!("expected NeedsHuman for task.cancel");
    };
    resolve_approval(
        &host,
        &acc_tid,
        &tl_acc_h.handoff_id,
        RequestOutcome::Accept,
        "acc-tl",
    )
    .await;

    assert!(
        handle_host(
            &host,
            &acc_caller,
            "queue.edit",
            json!({ "queuedRunId": q1.clone(), "text": "edited after approve" }),
        )
        .await
        .unwrap()
        .is_ok()
    );
    assert!(
        handle_host(
            &host,
            &acc_caller,
            "queue.reorder",
            json!({ "queuedRunIds": [q2.clone(), q1.clone()] }),
        )
        .await
        .unwrap()
        .is_ok()
    );
    assert!(
        handle_host(
            &host,
            &acc_caller,
            "queue.cancel",
            json!({ "queuedRunId": q2.clone() }),
        )
        .await
        .unwrap()
        .is_ok()
    );
    assert!(
        handle_host(&host, &acc_caller, "queue.resume", json!({}))
            .await
            .unwrap()
            .is_ok()
    );
    let tc_done = McpHost::task_cancel(
        host.mcp(),
        &acc_caller,
        api::TaskCancelArgs {
            task_id: acc_review_tid,
            reason: Some("done".to_owned()),
            client_request_id: Some("tc-acc-1".to_owned()),
            host: None,
        },
    )
    .await;
    assert!(tc_done.is_ok(), "{tc_done:?}");
}

#[tokio::test]
async fn approval_required_extra_writes_inside_code_cell_attach_meta_and_are_single_call_scoped() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread_with_parent_and_mode(
        &host,
        &codex,
        "appr-codecell",
        &cwd,
        None,
        "hello",
        RuntimeMode::ApprovalRequired,
    )
    .await;

    let cell0 = sample_code_cell("pull_request.link", 0, "fp-step-0");
    let args0 = json!({ "url": "https://github.com/acme/repo/pull/101" });
    let res0 = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
        .scope(cell0.clone(), async {
            handle_host(&host, &caller, "pull_request.link", args0.clone())
                .await
                .unwrap()
        })
        .await;
    let SurfaceResult::NeedsHuman { handoff: h0, .. } = res0 else {
        panic!("expected NeedsHuman inside code cell, got {res0:?}");
    };
    assert!(h0.handoff_id.starts_with("grant_"));

    let opened0 = host
        .store()
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestOpened(o) if o.request_id.as_str() == h0.handoff_id.as_str() => {
                Some(o)
            }
            _ => None,
        })
        .expect("code cell RequestOpened must be persisted");
    let meta0 = opened0
        .code_cell_approval
        .as_ref()
        .expect("code_cell_approval must be populated inside code cell");
    assert_eq!(meta0.cell_id, "cell-0");
    assert_eq!(meta0.lineage_id, "lineage-test-1");
    assert_eq!(meta0.blocked_step, 0);
    assert_eq!(meta0.blocked_path, "pull_request.link");
    assert!(meta0.script_blob_id.is_some());

    let item0 = opened0.item.as_ref().expect("approval item");
    let TurnItemBody::ApprovalRequest { options, .. } = &item0.body else {
        panic!("expected ApprovalRequest item body");
    };
    let decisions: Vec<ApprovalDecision> = options
        .as_ref()
        .unwrap()
        .iter()
        .map(|o| o.decision.clone())
        .collect();
    assert!(decisions.contains(&ApprovalDecision::Accept));
    assert!(decisions.contains(&ApprovalDecision::Decline));
    assert!(
        !decisions.contains(&ApprovalDecision::AcceptForSession),
        "code cell approvals must omit AcceptForSession"
    );

    // Approving step 0 allows ONLY step 0 (same lineage/step/fingerprint).
    resolve_approval(&host, &tid, &h0.handoff_id, RequestOutcome::Accept, "cc-0").await;
    let ok0 = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
        .scope(cell0, async {
            handle_host(&host, &caller, "pull_request.link", args0)
                .await
                .unwrap()
        })
        .await;
    assert!(
        ok0.is_ok(),
        "approved code cell step 0 must succeed: {ok0:?}"
    );

    // A different step / fingerprint MUST still require its own fresh approval.
    let cell1 = sample_code_cell("pull_request.link", 1, "fp-step-1");
    let args1 = json!({ "url": "https://github.com/acme/repo/pull/102" });
    let res1 = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
        .scope(cell1, async {
            handle_host(&host, &caller, "pull_request.link", args1)
                .await
                .unwrap()
        })
        .await;
    let SurfaceResult::NeedsHuman { handoff: h1, .. } = res1 else {
        panic!("expected fresh NeedsHuman for step 1, got {res1:?}");
    };
    assert_ne!(h1.handoff_id, h0.handoff_id);
}

#[tokio::test]
async fn computer_use_request_and_update_enforce_triple_guard() {
    // (c) Host without desk (!WsHost::serves_computer_use_apps) -> computer_use_unavailable.
    {
        let (host, codex, dir) = make_host().await;
        let cwd = dir.path().display().to_string();
        let (_, caller) = start_thread_with_mode(
            &host,
            &codex,
            "cua-no-desk",
            &cwd,
            RuntimeMode::ApprovalRequired,
        )
        .await;
        assert!(!WsHost::serves_computer_use_apps(&host));

        let req = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({ "purpose": "Check app", "apps": ["com.apple.TextEdit"] }),
        )
        .await
        .unwrap();
        assert!(matches!(
            req,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::Unavailable
                    && error.reason == "computer_use_unavailable"
        ));

        let upd = handle_host(
            &host,
            &caller,
            "computer_use.update",
            json!({ "apps": ["com.apple.TextEdit"] }),
        )
        .await
        .unwrap();
        assert!(matches!(
            upd,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::Unavailable
                    && error.reason == "computer_use_unavailable"
        ));
    }

    // (a) computer_use_enabled = false & (b1) host.emergency_stop_computer_use (without app_engine).
    {
        let desk = Arc::new(HostDesk::default());
        let (host, codex, dir) = make_host_with_desk(Some(desk)).await;
        let cwd = dir.path().display().to_string();
        let (tid, caller) = start_thread_with_mode(
            &host,
            &codex,
            "cua-guard-host",
            &cwd,
            RuntimeMode::ApprovalRequired,
        )
        .await;

        // Pre-approve TextEdit so we also verify already-approved apps are blocked when disabled/stopped.
        let SurfaceResult::NeedsHuman { handoff, .. } = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({ "purpose": "Approve first", "apps": ["com.apple.TextEdit"] }),
        )
        .await
        .unwrap() else {
            panic!("expected NeedsHuman");
        };
        resolve_approval(
            &host,
            &tid,
            &handoff.handoff_id,
            RequestOutcome::AcceptForSession,
            "cua-pre",
        )
        .await;

        // Disable in Settings -> refused with computer_use_disabled even for already-approved TextEdit.
        host.settings_store()
            .update(|s| s.computer_use_enabled = false)
            .unwrap();
        for (path, payload) in [
            (
                "computer_use.request",
                json!({ "purpose": "Use approved", "apps": ["com.apple.TextEdit"] }),
            ),
            (
                "computer_use.update",
                json!({ "revokeApps": ["com.apple.TextEdit"] }),
            ),
        ] {
            let res = handle_host(&host, &caller, path, payload).await.unwrap();
            assert!(
                matches!(
                    res,
                    SurfaceResult::Error { ref error }
                        if error.code == ErrorCode::FailedPrecondition
                            && error.reason == "computer_use_disabled"
                ),
                "{path} expected computer_use_disabled, got {res:?}"
            );
        }

        // Re-enable in Settings, then trigger host emergency stop.
        host.settings_store()
            .update(|s| s.computer_use_enabled = true)
            .unwrap();
        let _ = host.emergency_stop_computer_use("Esc pressed").await;
        for (path, payload) in [
            (
                "computer_use.request",
                json!({ "purpose": "Use while stopped", "apps": ["com.apple.TextEdit"] }),
            ),
            (
                "computer_use.update",
                json!({ "apps": ["com.apple.Safari"] }),
            ),
        ] {
            let res = handle_host(&host, &caller, path, payload).await.unwrap();
            assert!(
                matches!(
                    res,
                    SurfaceResult::Error { ref error }
                        if error.code == ErrorCode::Unavailable
                            && error.reason == "computer_use_emergency_stopped"
                ),
                "{path} expected computer_use_emergency_stopped, got {res:?}"
            );
        }

        // Resuming restores access.
        assert!(host.resume_computer_use_emergency_stop().await);
        let resumed = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({ "purpose": "After resume", "apps": ["com.apple.TextEdit"] }),
        )
        .await
        .unwrap();
        assert!(resumed.is_ok(), "{resumed:?}");
    }

    // (b2) Real CuaAppEngine whose control_state().emergency_stopped == true.
    {
        let desk = Arc::new(HostDesk::default());
        let engine = Arc::new(crate::cua::engine::CuaAppEngine::new(
            None,
            None,
            desk.clone(),
        ));
        let (host, codex, dir) = make_host_with_desk_and_engine(
            Some(desk),
            Some(engine.clone() as Arc<dyn crate::screen::app_port::AppEngine>),
        )
        .await;
        let cwd = dir.path().display().to_string();
        let (_, caller) = start_thread_with_mode(
            &host,
            &codex,
            "cua-guard-engine",
            &cwd,
            RuntimeMode::ApprovalRequired,
        )
        .await;

        let _ = engine.emergency_stop_all("engine stop").await;
        assert!(engine.control_state().emergency_stopped);

        for (path, payload) in [
            (
                "computer_use.request",
                json!({ "purpose": "Engine stopped", "apps": ["com.apple.TextEdit"] }),
            ),
            (
                "computer_use.update",
                json!({ "apps": ["com.apple.Safari"] }),
            ),
        ] {
            let res = handle_host(&host, &caller, path, payload).await.unwrap();
            assert!(
                matches!(
                    res,
                    SurfaceResult::Error { ref error }
                        if error.code == ErrorCode::Unavailable
                            && error.reason == "computer_use_emergency_stopped"
                ),
                "{path} expected computer_use_emergency_stopped from AppEngine, got {res:?}"
            );
        }

        assert!(engine.resume_from_emergency_stop());
        let after_resume = handle_host(
            &host,
            &caller,
            "computer_use.request",
            json!({ "purpose": "Resumed", "apps": ["com.apple.TextEdit"] }),
        )
        .await
        .unwrap();
        assert!(
            matches!(after_resume, SurfaceResult::NeedsHuman { .. }),
            "expected NeedsHuman after engine resume, got {after_resume:?}"
        );
    }
}

#[tokio::test]
async fn computer_use_request_and_update_attach_code_cell_approval_on_initial_and_retry() {
    let desk = Arc::new(HostDesk::default());
    let (host, codex, dir) = make_host_with_desk(Some(desk)).await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread_with_mode(
        &host,
        &codex,
        "cua-codecell",
        &cwd,
        RuntimeMode::ApprovalRequired,
    )
    .await;

    let find_opened = |req_id: &str| -> RequestOpened {
        host.store()
            .read_after(&tid, 0)
            .unwrap()
            .into_iter()
            .find_map(|l| match l.event {
                LogEvent::RequestOpened(o) if o.request_id.as_str() == req_id => Some(o),
                _ => None,
            })
            .expect("RequestOpened must exist")
    };

    // 1) computer_use.request: initial (None) + retry after Cancel (ClosedAt(0)).
    let req_cell0 = sample_code_cell("computer_use.request", 0, "cua-req-0");
    let SurfaceResult::NeedsHuman {
        handoff: req_h0, ..
    } = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
        .scope(req_cell0, async {
            handle_host(
                &host,
                &caller,
                "computer_use.request",
                json!({ "purpose": "Read TextEdit", "apps": ["com.apple.TextEdit"] }),
            )
            .await
            .unwrap()
        })
        .await
    else {
        panic!("expected NeedsHuman for initial computer_use.request");
    };
    let req_meta0 = find_opened(&req_h0.handoff_id)
        .code_cell_approval
        .expect("initial computer_use.request must attach code_cell_approval");
    assert_eq!(req_meta0.cell_id, "cell-0");
    assert_eq!(req_meta0.blocked_path, "computer_use.request");

    resolve_approval(
        &host,
        &tid,
        &req_h0.handoff_id,
        RequestOutcome::Cancel,
        "cua-req-cancel",
    )
    .await;

    let req_cell1 = sample_code_cell("computer_use.request", 1, "cua-req-1");
    let SurfaceResult::NeedsHuman {
        handoff: req_h1, ..
    } = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
        .scope(req_cell1, async {
            handle_host(
                &host,
                &caller,
                "computer_use.request",
                json!({ "purpose": "Retry TextEdit", "apps": ["com.apple.TextEdit"] }),
            )
            .await
            .unwrap()
        })
        .await
    else {
        panic!("expected NeedsHuman for retry computer_use.request");
    };
    assert_ne!(req_h1.handoff_id, req_h0.handoff_id);
    let req_meta1 = find_opened(&req_h1.handoff_id)
        .code_cell_approval
        .expect("retry computer_use.request (ClosedAt) must attach code_cell_approval");
    assert_eq!(req_meta1.cell_id, "cell-1");
    assert_eq!(req_meta1.blocked_step, 1);

    // 2) computer_use.update: initial (None) + retry after Cancel (ClosedAt(0)).
    let upd_cell2 = sample_code_cell("computer_use.update", 2, "cua-upd-2");
    let SurfaceResult::NeedsHuman {
        handoff: upd_h0, ..
    } = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
        .scope(upd_cell2, async {
            handle_host(
                &host,
                &caller,
                "computer_use.update",
                json!({ "apps": ["com.apple.Safari"] }),
            )
            .await
            .unwrap()
        })
        .await
    else {
        panic!("expected NeedsHuman for initial computer_use.update");
    };
    let upd_meta0 = find_opened(&upd_h0.handoff_id)
        .code_cell_approval
        .expect("initial computer_use.update must attach code_cell_approval");
    assert_eq!(upd_meta0.cell_id, "cell-2");
    assert_eq!(upd_meta0.blocked_path, "computer_use.update");

    resolve_approval(
        &host,
        &tid,
        &upd_h0.handoff_id,
        RequestOutcome::Cancel,
        "cua-upd-cancel",
    )
    .await;

    let upd_cell3 = sample_code_cell("computer_use.update", 3, "cua-upd-3");
    let SurfaceResult::NeedsHuman {
        handoff: upd_h1, ..
    } = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
        .scope(upd_cell3, async {
            handle_host(
                &host,
                &caller,
                "computer_use.update",
                json!({ "apps": ["com.apple.Safari"] }),
            )
            .await
            .unwrap()
        })
        .await
    else {
        panic!("expected NeedsHuman for retry computer_use.update");
    };
    assert_ne!(upd_h1.handoff_id, upd_h0.handoff_id);
    let upd_meta1 = find_opened(&upd_h1.handoff_id)
        .code_cell_approval
        .expect("retry computer_use.update (ClosedAt) must attach code_cell_approval");
    assert_eq!(upd_meta1.cell_id, "cell-3");
    assert_eq!(upd_meta1.blocked_step, 3);
}

#[tokio::test]
async fn persisted_review_ledger_bounds_applied_requests_and_migrates_legacy_json() {
    let make_decision = |idx: usize| -> ReviewEntryInput {
        serde_json::from_value(json!({
            "kind": "decision",
            "findingId": format!("f-{idx}"),
            "severity": "low",
            "cites": "src/lib.rs:1",
            "summary": format!("Finding {idx}"),
            "decision": "accepted",
            "evidence": null
        }))
        .unwrap()
    };

    // 1) Recording MAX_APPLIED_REVIEW_REQUESTS + 10 keys keeps both structures strictly bounded
    //    at MAX_APPLIED_REVIEW_REQUESTS and evicts the oldest 10 keys.
    let mut ledger = PersistedReviewLedger {
        task_id: "task-bound".to_owned(),
        ..Default::default()
    };
    let total = MAX_APPLIED_REVIEW_REQUESTS + 10;
    for i in 0..total {
        ledger.record_applied_request(format!("req-{i:04}"), vec![make_decision(i)]);
    }
    assert_eq!(ledger.applied_requests.len(), MAX_APPLIED_REVIEW_REQUESTS);
    assert_eq!(
        ledger.applied_request_order.len(),
        MAX_APPLIED_REVIEW_REQUESTS
    );
    for i in 0..10 {
        assert!(
            !ledger.applied_requests.contains_key(&format!("req-{i:04}")),
            "oldest key req-{i:04} should have been evicted"
        );
    }
    for i in 10..total {
        assert_eq!(
            ledger.applied_requests.get(&format!("req-{i:04}")),
            Some(&vec![make_decision(i)])
        );
    }

    // 2) Legacy JSON without `appliedRequestOrder` deserializes cleanly and prunes properly.
    let mut legacy_map = BTreeMap::new();
    for i in 0..MAX_APPLIED_REVIEW_REQUESTS {
        legacy_map.insert(format!("legacy-{i:04}"), vec![make_decision(i)]);
    }
    let legacy_json = serde_json::to_string(&json!({
        "taskId": "task-legacy",
        "entries": [],
        "appliedRequests": legacy_map,
    }))
    .unwrap();
    let mut legacy: PersistedReviewLedger = serde_json::from_str(&legacy_json).unwrap();
    assert!(legacy.applied_request_order.is_empty());
    assert_eq!(legacy.applied_requests.len(), MAX_APPLIED_REVIEW_REQUESTS);

    legacy.record_applied_request("req-fresh".to_owned(), vec![make_decision(9999)]);
    assert_eq!(legacy.applied_requests.len(), MAX_APPLIED_REVIEW_REQUESTS);
    assert_eq!(
        legacy.applied_request_order.len(),
        MAX_APPLIED_REVIEW_REQUESTS
    );
    assert!(!legacy.applied_requests.contains_key("legacy-0000"));
    assert!(legacy.applied_requests.contains_key("legacy-0001"));
    assert!(legacy.applied_requests.contains_key("req-fresh"));

    // 3) End-to-end replay and mismatch detection still work for the newest keys after pruning.
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (parent_tid, caller) = start_thread(&host, &codex, "bound-parent", &cwd).await;
    let (review_tid, _) = start_thread_with_text(
        &host,
        &codex,
        "bound-child",
        &cwd,
        Some(parent_tid),
        "Act as the review sub-agent for this task. Review changes.",
    )
    .await;
    let fname = safe_review_task_filename(review_tid.as_str()).unwrap();
    let ledger_path = host
        .options()
        .data_dir
        .join(REVIEW_FINDINGS_DIR)
        .join(fname);
    let seeded = PersistedReviewLedger {
        task_id: review_tid.to_string(),
        entries: Vec::new(),
        applied_requests: legacy_map,
        applied_request_order: VecDeque::new(),
        proofs: BTreeMap::new(),
    };
    atomic_write_json(&ledger_path, &seeded).unwrap();

    let fresh_payload = json!({
        "taskId": review_tid,
        "entries": [{
            "kind": "decision",
            "findingId": "f-newest",
            "severity": "low",
            "cites": "src/lib.rs:9",
            "summary": "Newest finding",
            "decision": "accepted",
            "evidence": null
        }],
        "clientRequestId": "req-newest"
    });
    let first = handle_host(
        &host,
        &caller,
        "review_findings.record",
        fresh_payload.clone(),
    )
    .await
    .unwrap();
    assert!(first.is_ok(), "{first:?}");

    // Persisted file stays bounded at MAX_APPLIED_REVIEW_REQUESTS.
    let reloaded = load_review_ledger(&ledger_path, review_tid.as_str()).unwrap();
    assert_eq!(reloaded.applied_requests.len(), MAX_APPLIED_REVIEW_REQUESTS);
    assert_eq!(
        reloaded.applied_request_order.len(),
        MAX_APPLIED_REVIEW_REQUESTS
    );
    assert!(!reloaded.applied_requests.contains_key("legacy-0000"));
    assert!(reloaded.applied_requests.contains_key("req-newest"));

    // Exact replay of newest key succeeds without duplicating entries.
    let replay = handle_host(&host, &caller, "review_findings.record", fresh_payload)
        .await
        .unwrap();
    let SurfaceResult::Ok { value: rv, .. } = replay else {
        panic!("expected ok replay: {replay:?}");
    };
    assert_eq!(rv["reviewLedger"].as_array().unwrap().len(), 1);

    // Mismatch on newest key returns Conflict / idempotency_mismatch.
    let mismatch = handle_host(
        &host,
        &caller,
        "review_findings.record",
        json!({
            "taskId": review_tid,
            "entries": [{
                "kind": "decision",
                "findingId": "f-different",
                "severity": "low",
                "cites": "src/lib.rs:10",
                "summary": "Different finding",
                "decision": "accepted",
                "evidence": null
            }],
            "clientRequestId": "req-newest"
        }),
    )
    .await
    .unwrap();
    assert!(matches!(
        mismatch,
        SurfaceResult::Error { ref error }
            if error.code == ErrorCode::Conflict && error.reason == "idempotency_mismatch"
    ));
}

#[tokio::test]
async fn cua_code_cell_approvals_disallow_accept_for_session_escalation() {
    let desk = Arc::new(HostDesk::default());
    let (host, codex, dir) = make_host_with_desk(Some(desk.clone())).await;
    let cwd = dir.path().display().to_string();
    let (tid, caller) = start_thread_with_mode(
        &host,
        &codex,
        "cua-codecell-no-session",
        &cwd,
        RuntimeMode::ApprovalRequired,
    )
    .await;

    let cell0 = sample_code_cell("computer_use.request", 0, "cua-no-sess-0");
    let SurfaceResult::NeedsHuman { handoff: h0, .. } = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
        .scope(cell0, async {
            handle_host(
                &host,
                &caller,
                "computer_use.request",
                json!({ "purpose": "Inspect window", "apps": ["com.apple.TextEdit"] }),
            )
            .await
            .unwrap()
        })
        .await
    else {
        panic!("expected NeedsHuman for goat_run computer_use.request");
    };

    let opened = host
        .store()
        .read_after(&tid, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestOpened(o) if o.request_id.as_str() == h0.handoff_id.as_str() => {
                Some(o)
            }
            _ => None,
        })
        .expect("RequestOpened must exist");
    assert!(opened.code_cell_approval.is_some());
    assert!(
        !opened
            .context
            .as_deref()
            .unwrap_or_default()
            .contains("Always allow"),
        "goat_run CUA approval context must not offer Always allow: {:?}",
        opened.context
    );
    let item = opened
        .item
        .as_ref()
        .expect("goat_run CUA approval must carry explicit ApprovalRequest options");
    let TurnItemBody::ApprovalRequest { options, .. } = &item.body else {
        panic!("expected ApprovalRequest item body");
    };
    let decisions: Vec<ApprovalDecision> = options
        .as_ref()
        .unwrap()
        .iter()
        .map(|o| o.decision.clone())
        .collect();
    assert!(decisions.contains(&ApprovalDecision::Accept));
    assert!(decisions.contains(&ApprovalDecision::Decline));
    assert!(
        !decisions.contains(&ApprovalDecision::AcceptForSession),
        "goat_run CUA approval must disallow AcceptForSession option: {decisions:?}"
    );

    // Even if a legacy/malicious client resolves the request with AcceptForSession, the
    // host refuses the outcome for a code-cell card; it must NEVER escalate to session-wide
    // AlwaysAllow or authorize the call.
    let escalation = host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "req-cua-sess-esc".to_owned(),
            client_request_id: "ckey-cua-sess-esc".to_owned(),
            thread_id: tid.clone(),
            request_id: RequestId::new(&h0.handoff_id),
            outcome: RequestOutcome::AcceptForSession,
            text: None,
            answers: None,
            option_id: None,
        })
        .await;
    assert!(
        escalation.is_err(),
        "AcceptForSession on a goat_run code-cell approval must be refused, got {escalation:?}"
    );
    assert!(
        desk.always_allowed_apps(&tid).unwrap().is_empty(),
        "goat_run CUA approval must never populate always_allowed_apps"
    );
    assert!(
        !desk.always_allowed(&tid, "com.apple.TextEdit").await,
        "goat_run CUA approval must never grant always_allowed"
    );
    assert_eq!(
        desk.answer(&tid, &caller.run_id, "com.apple.TextEdit")
            .await,
        None,
        "AcceptForSession on goat_run CUA approval must not authorize the app"
    );

    let retry = crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
        .scope(
            sample_code_cell("computer_use.request", 1, "cua-no-sess-1"),
            async {
                handle_host(
                    &host,
                    &caller,
                    "computer_use.request",
                    json!({ "purpose": "Retry inspect", "apps": ["com.apple.TextEdit"] }),
                )
                .await
                .unwrap()
            },
        )
        .await;
    // The refused outcome leaves the card open, so the retry still needs a person (the
    // still-open card or a fresh one); it is never authorized.
    assert!(
        matches!(retry, SurfaceResult::NeedsHuman { ref handoff, .. } if handoff.kind == "approval"),
        "disallowed AcceptForSession must leave the call needing approval, got {retry:?}"
    );
}

#[tokio::test]
async fn html_preview_file_access_follows_thread_runtime_mode() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (_, full) =
        start_thread_with_mode(&host, &codex, "html-full", &cwd, RuntimeMode::FullAccess).await;
    let (_, supervised) = start_thread_with_mode(
        &host,
        &codex,
        "html-supervised",
        &cwd,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    // The checkout has no target/ of its own when Cargo builds into another folder.
    let scratch_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    std::fs::create_dir_all(&scratch_root).unwrap();
    let scratch = tempfile::tempdir_in(scratch_root).unwrap();
    let image = scratch.path().join("private.png");
    std::fs::write(&image, b"\x89PNG\r\n\x1a\ncontents").unwrap();
    let image = image.to_str().unwrap();
    let args: crate::html_render::preview::PreviewArgs =
        serde_json::from_value(json!({"html":format!("<script>const src='{image}'</script>")}))
            .unwrap();
    let (supervised_page, missing) = prepare_html_preview(&host, &supervised, &args)
        .await
        .unwrap();
    assert_eq!(missing, [image]);
    assert!(!supervised_page.contains("data:image/png;base64,"));
    let (full_page, missing) = prepare_html_preview(&host, &full, &args).await.unwrap();
    assert!(missing.is_empty());
    assert!(full_page.contains("data:image/png;base64,"));
    let path: crate::html_render::preview::PreviewArgs =
        serde_json::from_value(json!({"path":"/test.html"})).unwrap();
    assert!(
        matches!(*prepare_html_preview(&host, &supervised, &path).await.unwrap_err(), SurfaceResult::Error { error } if error.code == ErrorCode::PermissionDenied && error.reason == "capability_denied")
    );
}

#[tokio::test]
async fn plan_mode_hard_refuses_cua_and_write_actions_with_plan_mode_read_only() {
    let desk = Arc::new(HostDesk::default());
    let (host, codex, dir) = make_host_with_desk(Some(desk)).await;
    codex.set_supports_plan_mode(true);
    let cwd = dir.path().display().to_string();
    let plan_opts = Some(vec![goat2_contracts::ProviderOptionSelection {
        id: "interactionMode".to_owned(),
        value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".to_owned()),
    }]);
    let (tid, caller) = start_thread_with_options(
        &host,
        &codex,
        "plan-mode-thread",
        &cwd,
        RuntimeMode::FullAccess,
        plan_opts,
        Some(goat2_contracts::ProviderInteractionMode::Plan),
    )
    .await;

    let write_calls = [
        (
            "computer_use.request",
            json!({ "purpose": "Click button", "apps": ["com.apple.calculator"] }),
        ),
        (
            "computer_use.update",
            json!({ "apps": ["com.apple.TextEdit"] }),
        ),
        (
            "pull_request.link",
            json!({ "url": "https://github.com/acme/repo/pull/77" }),
        ),
        ("queue.resume", json!({})),
        ("html.preview", json!({"html": "<p>hello</p>"})),
    ];
    for (path, payload) in write_calls {
        let res = handle_host(&host, &caller, path, payload).await.unwrap();
        assert!(
            matches!(
                res,
                SurfaceResult::Error { ref error }
                    if error.code == ErrorCode::PermissionDenied
                        && error.reason == "plan_mode_read_only"
            ),
            "{path} in Plan mode must hard-refuse with plan_mode_read_only, got {res:?}"
        );
    }

    let cancel_auth = authorize_task_cancel(&host, &caller).await;
    assert!(
        matches!(
            cancel_auth,
            Err(SurfaceResult::Error { ref error })
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "plan_mode_read_only"
        ),
        "task.cancel in Plan mode must hard-refuse with plan_mode_read_only, got {cancel_auth:?}"
    );

    // Read-only paths remain allowed in Plan mode.
    let pr_list = handle_host(&host, &caller, "pull_request.list", json!({}))
        .await
        .unwrap();
    assert!(
        pr_list.is_ok(),
        "read-only pull_request.list should succeed in Plan mode: {pr_list:?}"
    );

    // Explicit Plan remains read-only alongside legacy provider options.
    let (_tid2, caller2) = start_thread_with_options(
        &host,
        &codex,
        "plan-flag-mode",
        &cwd,
        RuntimeMode::FullAccess,
        Some(vec![goat2_contracts::ProviderOptionSelection {
            id: "planMode".to_owned(),
            value: goat2_contracts::ProviderOptionSelectionValue::Flag(true),
        }]),
        Some(goat2_contracts::ProviderInteractionMode::Plan),
    )
    .await;
    let cua_plan = handle_host(
        &host,
        &caller2,
        "computer_use.request",
        json!({ "purpose": "Check", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            cua_plan,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == "plan_mode_read_only"
        ),
        "planMode: true must hard-refuse with plan_mode_read_only, got {cua_plan:?}"
    );

    // Forward-compatible `RuntimeMode::Unknown("plan")` card is also detected as Plan mode.
    let mut unknown_plan_card = host.store().card(&tid).unwrap();
    unknown_plan_card.engine.interaction_mode = None;
    unknown_plan_card.engine.model_selection.options = None;
    unknown_plan_card.engine.runtime_mode = RuntimeMode::Unknown("plan".to_owned());
    assert!(crate::core::is_plan_mode_card(&unknown_plan_card));

    assert!(
        host.store().fold(&tid).unwrap().open_requests.is_empty(),
        "Plan mode refusals must open 0 approval cards"
    );
}

#[tokio::test]
async fn full_access_computer_use_respects_explicit_deny_person_started_and_post_fence_checks() {
    let desk = Arc::new(HostDesk::default());
    let (host, codex, dir) = make_host_with_desk(Some(desk)).await;
    let cwd = dir.path().display().to_string();

    // 1) Explicit AppAnswer::Deny in the current run is respected even in FullAccess.
    let (tid, caller) = start_thread_with_mode(
        &host,
        &codex,
        "fa-explicit-deny",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;
    let deny_req_id = cua_app_request_id(&tid, &caller.run_id, "com.apple.TextEdit");
    host.append(
        &tid,
        vec![
            LogEvent::RequestOpened(RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                code_cell_approval: None,
                computer_use_app: Some(ComputerUseApp {
                    app: "com.apple.TextEdit".to_owned(),
                }),
                opened_at: None,
                request_id: deny_req_id.clone(),
                run_id: Some(caller.run_id.clone()),
                item_id: None,
                kind: RequestKind::Approval,
                summary: "Allow GOAT to use com.apple.TextEdit?".to_owned(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: Some(RequestOrigin::Engine),
                expires_at: None,
                secret: None,
                handoff: None,
            }),
            LogEvent::RequestResolved(RequestResolved {
                request_id: deny_req_id,
                outcome: RequestOutcome::Decline,
                option_id: None,
                text: None,
                answers: None,
            }),
        ],
    )
    .unwrap();

    let denied_req = handle_host(
        &host,
        &caller,
        "computer_use.request",
        json!({ "purpose": "Edit text", "apps": ["com.apple.TextEdit"] }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            denied_req,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
        ),
        "FullAccess computer_use.request must respect explicit AppAnswer::Deny, got {denied_req:?}"
    );

    let denied_upd = handle_host(
        &host,
        &caller,
        "computer_use.update",
        json!({ "apps": ["com.apple.TextEdit"] }),
    )
    .await
    .unwrap();
    assert!(
        matches!(
            denied_upd,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied && error.reason == "app_denied"
        ),
        "FullAccess computer_use.update must respect explicit AppAnswer::Deny, got {denied_upd:?}"
    );

    // 2) Worker child thread under a non-FullAccess parent does NOT auto-admit even if the child
    //    itself has FullAccess; worker child under FullAccess parent is still !person_started
    //    (does not inherit AlwaysAllow) while FullAccess auto-admission applies only when the
    //    entire ancestry stays FullAccess.
    let (ar_parent_tid, _) = start_thread_with_mode(
        &host,
        &codex,
        "ar-parent-no-auto",
        &cwd,
        RuntimeMode::ApprovalRequired,
    )
    .await;
    let (_worker_tid, worker_caller) = start_thread_with_parent_and_mode(
        &host,
        &codex,
        "fa-worker-no-auto",
        &cwd,
        Some(ar_parent_tid),
        "do work",
        RuntimeMode::FullAccess,
    )
    .await;
    assert!(
        !caller_person_started(&host, &worker_caller).await,
        "worker child run must not be person_started"
    );
    let worker_req = handle_host(
        &host,
        &worker_caller,
        "computer_use.request",
        json!({ "purpose": "Worker CUA", "apps": ["com.apple.calculator"] }),
    )
    .await
    .unwrap();
    assert!(
        matches!(worker_req, SurfaceResult::NeedsHuman { .. }),
        "worker under non-FullAccess parent must require approval (NeedsHuman), got {worker_req:?}"
    );

    // 3) Post-fence TOCTOU check: holding the thread fence while emergency stop fires
    //    after pre-fence checks must refuse once the fence is acquired.
    let (toctou_tid, toctou_caller) = start_thread_with_mode(
        &host,
        &codex,
        "fa-toctou-fence",
        &cwd,
        RuntimeMode::FullAccess,
    )
    .await;
    let held_fence = host.fence_lock(&toctou_tid).lock_owned().await;
    let host_clone = host.clone();
    let caller_clone = toctou_caller.clone();
    let in_flight = tokio::spawn(async move {
        handle_host(
            &host_clone,
            &caller_clone,
            "computer_use.request",
            json!({ "purpose": "TOCTOU race", "apps": ["com.apple.calculator"] }),
        )
        .await
        .unwrap()
    });
    // Give the spawned task time to pass pre-fence checks and block on host.fence().
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !in_flight.is_finished(),
        "FullAccess computer_use.request must wait on the run fence"
    );
    // Flip emergency stop while the caller is waiting for the fence.
    let _ = host.emergency_stop_computer_use("TOCTOU stop").await;
    drop(held_fence);

    let raced_res = in_flight.await.unwrap();
    assert!(
        matches!(
            raced_res,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::Unavailable
                    && error.reason == "computer_use_emergency_stopped"
        ),
        "post-fence check must catch emergency stop racing FullAccess, got {raced_res:?}"
    );
}

#[tokio::test]
async fn skill_list_uses_worktree_cwd_and_ignores_main_checkout_when_removed() {
    let (host, codex, _tmp) = make_host().await;
    let scratch = tempfile::tempdir().unwrap();
    let main_checkout = scratch.path().join("main-repo");
    let worktree_dir = scratch.path().join("wt-repo");
    std::fs::create_dir_all(main_checkout.join(".agents/skills/main-only-skill")).unwrap();
    std::fs::write(
        main_checkout.join(".agents/skills/main-only-skill/SKILL.md"),
        "---\nname: Main Only Skill\ndescription: Lives only in main checkout\n---\nMAIN_BODY",
    )
    .unwrap();
    std::fs::create_dir_all(worktree_dir.join(".agents/skills/wt-only-skill")).unwrap();
    std::fs::write(
        worktree_dir.join(".agents/skills/wt-only-skill/SKILL.md"),
        "---\nname: Worktree Only Skill\ndescription: Lives only in worktree\n---\nWT_BODY",
    )
    .unwrap();

    let main_cwd = main_checkout.to_string_lossy().into_owned();
    let wt_cwd = worktree_dir.to_string_lossy().into_owned();
    let (_main_tid, main_caller) =
        start_thread_with_text(&host, &codex, "skill-main", &main_cwd, None, "hi").await;
    let (wt_tid, wt_caller) =
        start_thread_with_text(&host, &codex, "skill-wt", &main_cwd, None, "hi").await;
    host.append(
        &wt_tid,
        vec![crate::worktree::wiring::workspace_changed(
            goat2_contracts::ThreadWorkspace {
                mode: goat2_contracts::ThreadEnvMode::Worktree,
                root: main_cwd.clone(),
                worktree_path: Some(wt_cwd.clone()),
                branch: Some("goat/skill-wt".into()),
                base_ref: Some("HEAD".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            },
        )],
    )
    .unwrap();

    let skill_names = |res: Option<SurfaceResult>| -> Vec<String> {
        match res.expect("skill.list handled") {
            SurfaceResult::Ok { value, .. } => value["globalSkills"]
                .as_array()
                .expect("globalSkills array")
                .iter()
                .filter_map(|entry| entry["name"].as_str().map(ToOwned::to_owned))
                .collect(),
            other => panic!("expected Ok from skill.list, got {other:?}"),
        }
    };

    let main_skills = skill_names(
        crate::mcp::control_extended::handle_host(
            &host,
            &main_caller,
            "skill.list",
            json!({ "scope": "global", "includeBuiltIn": false }),
        )
        .await,
    );
    assert!(
        main_skills.iter().any(|n| n == "main-only-skill"),
        "main thread should see main-only-skill, got {main_skills:?}"
    );
    assert!(
        !main_skills.iter().any(|n| n == "wt-only-skill"),
        "main thread should not see wt-only-skill, got {main_skills:?}"
    );

    let wt_skills = skill_names(
        crate::mcp::control_extended::handle_host(
            &host,
            &wt_caller,
            "skill.list",
            json!({ "scope": "global", "includeBuiltIn": false }),
        )
        .await,
    );
    assert!(
        wt_skills.iter().any(|n| n == "wt-only-skill"),
        "worktree thread should see wt-only-skill, got {wt_skills:?}"
    );
    assert!(
        !wt_skills.iter().any(|n| n == "main-only-skill"),
        "worktree thread should not see main-only-skill, got {wt_skills:?}"
    );

    // Removing the worktree directory must NOT fall back to main_checkout's skills.
    std::fs::remove_dir_all(&worktree_dir).unwrap();
    let after_remove = skill_names(
        crate::mcp::control_extended::handle_host(
            &host,
            &wt_caller,
            "skill.list",
            json!({ "scope": "global", "includeBuiltIn": false }),
        )
        .await,
    );
    assert!(
        !after_remove.iter().any(|n| n == "wt-only-skill"),
        "removed worktree skill must not appear, got {after_remove:?}"
    );
    assert!(
        !after_remove.iter().any(|n| n == "main-only-skill"),
        "removed worktree must not leak main-only-skill from main checkout, got {after_remove:?}"
    );
}

#[tokio::test]
async fn pr_link_watch_and_detail_refuse_missing_worktree_and_wiring_checks_preparing_and_unreadable()
 {
    let (host, codex, _tmp) = make_host().await;
    let scratch = tempfile::tempdir().unwrap();
    let main_checkout = scratch.path().join("main-repo");
    let existing_wt = scratch.path().join("existing-wt");
    let missing_wt = scratch.path().join("missing-wt");
    std::fs::create_dir_all(&main_checkout).unwrap();
    std::fs::create_dir_all(&existing_wt).unwrap();
    std::fs::create_dir_all(&missing_wt).unwrap();

    let main_cwd = main_checkout.to_string_lossy().into_owned();
    let existing_wt_cwd = existing_wt.to_string_lossy().into_owned();
    let missing_wt_cwd = missing_wt.to_string_lossy().into_owned();

    // 1) Existing worktree thread links the PR with the worktree cwd, not main_checkout.
    let (ok_tid, ok_caller) =
        start_thread_with_text(&host, &codex, "pr-wt-ok", &main_cwd, None, "hi").await;
    host.append(
        &ok_tid,
        vec![crate::worktree::wiring::workspace_changed(
            goat2_contracts::ThreadWorkspace {
                mode: goat2_contracts::ThreadEnvMode::Worktree,
                root: main_cwd.clone(),
                worktree_path: Some(existing_wt_cwd.clone()),
                branch: Some("goat/pr-wt-ok".into()),
                base_ref: Some("HEAD".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            },
        )],
    )
    .unwrap();
    let linked = handle_host(
        &host,
        &ok_caller,
        "pull_request.link",
        json!({ "url": "https://github.com/acme/repo/pull/42" }),
    )
    .await;
    assert!(
        matches!(linked, Some(SurfaceResult::Ok { .. })),
        "pull_request.link should succeed for existing worktree, got {linked:?}"
    );
    let stored = lookup_linked_pr(&host, &ok_tid)
        .await
        .expect("lookup_linked_pr")
        .expect("persisted link");
    assert_eq!(stored.0, existing_wt);

    // 2) Removed worktree thread refuses link, watch, read, checks, and activity fail-closed.
    let (missing_tid, missing_caller) =
        start_thread_with_text(&host, &codex, "pr-wt-missing", &main_cwd, None, "hi").await;
    host.append(
        &missing_tid,
        vec![crate::worktree::wiring::workspace_changed(
            goat2_contracts::ThreadWorkspace {
                mode: goat2_contracts::ThreadEnvMode::Worktree,
                root: main_cwd.clone(),
                worktree_path: Some(missing_wt_cwd.clone()),
                branch: Some("goat/pr-wt-missing".into()),
                base_ref: Some("HEAD".into()),
                managed: true,
                preparation: None,
                note: None,
                repository: None,
                same_repository: None,
            },
        )],
    )
    .unwrap();
    std::fs::remove_dir_all(&missing_wt).unwrap();

    for path in [
        "pull_request.link",
        "pull_request.watch",
        "pull_request.read",
        "pull_request.checks",
        "pull_request.activity",
    ] {
        let res = handle_host(
            &host,
            &missing_caller,
            path,
            json!({ "url": "https://github.com/acme/repo/pull/43" }),
        )
        .await;
        assert!(
            matches!(
                res,
                Some(SurfaceResult::Error { ref error })
                    if error.code == ErrorCode::Unavailable
                        && error.reason == "worktree_missing"
            ),
            "{path} must fail closed with worktree_missing when worktree is removed, got {res:?}"
        );
    }

    // 3) Direct resolver checks: WorktreePreparing and WorktreeUnreadable.
    let mut card = host.store().card(&missing_tid).expect("missing_tid card");
    card.workspace = Some(goat2_contracts::ThreadWorkspace {
        mode: goat2_contracts::ThreadEnvMode::Worktree,
        root: main_cwd.clone(),
        worktree_path: None,
        branch: None,
        base_ref: Some("HEAD".into()),
        managed: true,
        preparation: Some(goat2_contracts::WorktreePreparation::Preparing),
        note: None,
        repository: None,
        same_repository: None,
    });
    assert_eq!(
        crate::worktree::wiring::resolve_existing_thread_cwd(&card),
        Err(crate::worktree::wiring::WorktreeCwdError::WorktreePreparing)
    );

    let regular_file = scratch.path().join("not-a-dir.txt");
    std::fs::write(&regular_file, "file").unwrap();
    card.workspace = Some(goat2_contracts::ThreadWorkspace {
        mode: goat2_contracts::ThreadEnvMode::Worktree,
        root: main_cwd,
        worktree_path: Some(regular_file.to_string_lossy().into_owned()),
        branch: Some("goat/unreadable".into()),
        base_ref: Some("HEAD".into()),
        managed: true,
        preparation: None,
        note: None,
        repository: None,
        same_repository: None,
    });
    assert!(matches!(
        crate::worktree::wiring::resolve_existing_thread_cwd(&card),
        Err(crate::worktree::wiring::WorktreeCwdError::WorktreeUnreadable { .. })
    ));

    // 4) Sending a follow-up message while the worktree is removed refuses with the typed
    //    missing-worktree reason rather than launching a turn that fails with "cwd unavailable".
    let send_err = host
        .command(ClientFrame::SendInput {
            machine: None,
            req_id: "send-missing-wt".into(),
            client_request_id: "send-missing-wt-1".into(),
            thread_id: missing_tid.clone(),
            text: "follow up while worktree is gone".into(),
            mode: InputMode::Followup,
            workspace_strategy: None,
            attachments: None,
            context_records: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .expect_err("SendInput must refuse when the worktree folder is missing");
    assert_eq!(
        send_err.code,
        goat2_contracts::AgentSurfaceErrorCode::Unavailable
    );
    assert_eq!(send_err.reason, "worktree_missing");
    assert!(!send_err.retryable);
    assert!(
        send_err.message.contains("no longer exists")
            && send_err.message.contains("recreate or restore"),
        "SendInput refusal should explain the missing worktree and recovery path, got: {}",
        send_err.message
    );

    // 5) Child results arriving while the parent's worktree is missing must still be recorded
    //    (`LogEvent::ChildReported`) rather than silently dropped by the actor.
    let child_id = ThreadId::new("child-done-while-parent-wt-missing");
    host.send(
        &missing_tid,
        crate::core::actor::Msg::ChildResult {
            outcome: crate::core::ChildOutcome {
                child_thread_id: child_id.clone(),
                child_run_id: None,
                status: goat2_contracts::ChildResultStatus::Completed,
                summary: "child finished cleanly".into(),
                cursor: goat2_contracts::ThreadCursor {
                    epoch: goat2_contracts::Epoch::new("1"),
                    seq: 1,
                },
            },
            only_if_running: false,
        },
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut recorded_child_report = false;
    while Instant::now() < deadline {
        if host
            .store()
            .read_after(&missing_tid, 0)
            .unwrap()
            .iter()
            .any(|line| {
                matches!(
                    &line.event,
                    goat2_contracts::LogEvent::ChildReported(rep)
                        if rep.child_thread_id == child_id
                )
            })
        {
            recorded_child_report = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        recorded_child_report,
        "ChildReported must be persisted on parent even when parent worktree is missing"
    );
}

#[tokio::test]
async fn pr_create_is_dispatched_and_refuses_plan_before_git() {
    let (host, codex, dir) = make_host().await;
    codex.set_supports_plan_mode(true);
    let (_, caller) = start_thread_with_options(
        &host,
        &codex,
        "pr-create-plan",
        &dir.path().display().to_string(),
        RuntimeMode::FullAccess,
        None,
        Some(goat2_contracts::ProviderInteractionMode::Plan),
    )
    .await;
    let args = json!({"title":"Fix drift", "clientRequestId":"create-plan"});
    let res = handle_host(&host, &caller, "pull_request.create", args)
        .await
        .expect("served");
    assert!(
        matches!(&res, SurfaceResult::Error { error } if error.reason == "plan_mode_read_only"),
        "{res:?}"
    );
}

#[test]
fn masked_command_evidence_is_refused_and_doubtful_evidence_is_only_recorded() {
    use super::review_findings::command_proof;
    use goat2_contracts::ReviewEvidence;
    use goat2_host_kit::harness::{ReceiptRefusal, WorkspaceStamp};
    let evidence = |kind: &str, command: &str, exit: Option<i64>| -> ReviewEvidence {
        let mut value = json!({"kind": kind, "ref": command});
        if let Some(exit) = exit {
            value["exitCode"] = json!(exit);
        }
        serde_json::from_value(value).unwrap()
    };
    let quiet = WorkspaceStamp::of_folder("/w", None, 0);
    for command in ["cargo test || true", "cargo test | tail -5"] {
        let why = command_proof(Some(&evidence("command", command, Some(0))), &quiet).unwrap_err();
        assert!(why.contains("proves nothing"), "{why}");
        // A reported failure hides nothing.
        assert!(command_proof(Some(&evidence("command", command, Some(1))), &quiet).is_ok());
    }
    let shared = WorkspaceStamp::of_folder("/w", None, 1);
    for (command, workspace, refusal) in [
        ("cargo test", &quiet, None),
        ("cargo test", &shared, Some(ReceiptRefusal::SharedWorkspace)),
        (
            "git diff --stat; cargo test",
            &quiet,
            Some(ReceiptRefusal::UnprovenExit { index: 0 }),
        ),
    ] {
        let proof = command_proof(Some(&evidence("command", command, Some(0))), workspace)
            .unwrap()
            .unwrap();
        assert_eq!(proof.refusal, refusal, "{command}");
    }
    for other in [
        None,
        Some(evidence("location", "src/lib.rs:1", None)),
        Some(evidence("command", "cargo test || true", None)),
    ] {
        assert!(command_proof(other.as_ref(), &quiet).unwrap().is_none());
    }
}

#[tokio::test]
async fn a_masked_command_refuses_the_whole_record_and_stores_nothing() {
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let (parent, caller) = start_thread(&host, &codex, "proof-parent", &cwd).await;
    let (review, _) = start_thread_with_text(
        &host,
        &codex,
        "proof-child",
        &cwd,
        Some(parent),
        "Act as the review sub-agent for this task. Review changes.",
    )
    .await;
    let record = |command: &str, request: &str| {
        json!({
            "taskId": review,
            "entries": [{
                "kind": "decision", "findingId": "f-1", "severity": "high", "cites": "src/lib.rs:10",
                "summary": "A bug.", "decision": "rebutted",
                "evidence": {"kind": "command", "ref": command, "exitCode": 0}
            }],
            "clientRequestId": request
        })
    };
    let run = |args: Value| handle_host(&host, &caller, "review_findings.record", args);
    let refused = run(record("cargo test || true", "req-1")).await.unwrap();
    assert!(
        matches!(&refused, SurfaceResult::Error { error }
            if error.reason == "invalid_params" && error.message.contains("proves nothing")),
        "{refused:?}"
    );
    // The request id is still free, so the honest record goes through with it.
    let accepted = run(record("cargo test", "req-1")).await.unwrap();
    assert!(matches!(accepted, SurfaceResult::Ok { .. }), "{accepted:?}");
}

fn opened_card(host: &Host, thread: &ThreadId, id: &str) -> RequestOpened {
    host.store()
        .read_after(thread, 0)
        .unwrap()
        .into_iter()
        .find_map(|l| match l.event {
            LogEvent::RequestOpened(o) if o.request_id.as_str() == id => Some(o),
            _ => None,
        })
        .expect("the card")
}

/// Both texts of a card a person may read: the request's own and its item's.
fn card_texts(card: &RequestOpened) -> Vec<String> {
    let mut texts = vec![card.context.clone().unwrap()];
    if let Some(TurnItemBody::ApprovalRequest { reason, .. }) = card.item.as_ref().map(|i| &i.body)
    {
        texts.push(reason.clone().unwrap());
    }
    texts
}

fn assert_scope_stays(card: &RequestOpened, scope: &str) {
    for text in card_texts(card) {
        assert!(text.ends_with(scope), "{scope:?} is gone");
        assert!(text.contains('…'), "nothing says that the text was cut");
        // At the limit the web app takes the end for missing and offers no Approve.
        assert!(text.chars().count() < REQUEST_CONTEXT_MAX_CHARS);
        assert!(!text.contains("abcdefgh"), "part of a secret came through");
    }
}

/// Words of an agent that alone fill a card, with a secret where they are cut.
fn long_words() -> Vec<String> {
    (3_600..3_760)
        .step_by(20)
        .map(|n| {
            format!(
                "{} sk-abcdefgh12345678abcdefgh12345678 {}",
                "가".repeat(n),
                "나".repeat(4_000)
            )
        })
        .collect()
}

/// However long an agent's purpose is, both computer use cards still say what Approve covers.
#[tokio::test]
async fn a_long_purpose_never_pushes_out_what_approve_covers() {
    let once = "Approve: this exact single call only. Decline: not in this run.";
    let run = "Approve: this run only. Always allow this session: this conversation from now on, until revoked. Decline: not in this run.";
    let foreground = "Approve: this run only (can bring windows to the front and use foreground input); if the run has ended, the run your answer starts. Decline: not in that run.";
    let (host, codex, dir) = make_host_with_desk(Some(Arc::new(HostDesk::default()))).await;
    let cwd = dir.path().display().to_string();
    let mode = RuntimeMode::ApprovalRequired;
    let (tid, caller) = start_thread_with_mode(&host, &codex, "cua-long", &cwd, mode).await;
    for (n, purpose) in long_words().into_iter().enumerate() {
        for (in_cell, args, scope) in [
            (
                false,
                json!({"purpose": purpose, "apps": ["com.apple.TextEdit"], "minutes": 5}),
                run,
            ),
            (
                true,
                json!({"purpose": purpose, "apps": ["com.apple.Safari"], "minutes": 5}),
                once,
            ),
            (
                false,
                json!({"purpose": purpose, "foreground": true, "minutes": 5}),
                foreground,
            ),
        ] {
            let ask = handle_host(&host, &caller, "computer_use.request", args);
            let asked = if in_cell {
                let cell = sample_code_cell("computer_use.request", 0, "long");
                crate::mcp::code_run::ACTIVE_CODE_CELL_CALL
                    .scope(cell, ask)
                    .await
            } else {
                ask.await
            };
            let Some(SurfaceResult::NeedsHuman { handoff, .. }) = asked else {
                panic!("{asked:?}")
            };
            let card = opened_card(&host, &tid, &handoff.handoff_id);
            assert_scope_stays(&card, scope);
            assert!(card.context.unwrap().contains("expires in 5 minute(s)."));
            let key = format!("long-{n}-{in_cell}-{}", scope.len());
            resolve_approval(
                &host,
                &tid,
                &handoff.handoff_id,
                RequestOutcome::Cancel,
                &key,
            )
            .await;
        }
    }
}

/// The same for the gates whose cards name what an agent asked for before they say what Approve covers.
#[tokio::test]
async fn a_long_detail_never_pushes_out_what_approve_covers() {
    let once = "Approve: this exact single call only. Decline: not in this run.";
    let (host, codex, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    let mode = RuntimeMode::ApprovalRequired;
    let (tid, caller) = start_thread_with_mode(&host, &codex, "gate-long", &cwd, mode).await;
    for (n, detail) in long_words().into_iter().enumerate() {
        let policy = ExtraWritePolicy {
            scope: format!("test.long:{n}"),
            allow_session: false,
            summary: "Open a pull request?".into(),
            detail: detail.clone(),
            handoff_title: "Ask".into(),
        };
        let asked =
            extra_write_standing_or_open(&host, &tid, &caller.run_id, &policy, None).unwrap();
        let ExtraWriteStanding::Pending(id) = asked else {
            panic!("{asked:?}")
        };
        assert_scope_stays(&opened_card(&host, &tid, id.as_str()), once);

        let target = format!("sha:{n}\n{detail}");
        let asked = crate::control::gate::fence_and_authorize_write(
            &host,
            &caller,
            "workflow.run",
            Some(&target),
        )
        .await
        .map(|_| ());
        let Err(SurfaceResult::NeedsHuman { handoff, .. }) = asked else {
            panic!("{asked:?}")
        };
        assert_scope_stays(&opened_card(&host, &tid, &handoff.handoff_id), once);
    }
}
