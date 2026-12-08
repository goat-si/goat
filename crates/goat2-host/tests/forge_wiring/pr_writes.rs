use super::*;

struct WriteBackend {
    calls: Mutex<Vec<String>>,
    permission: bool,
    started: Arc<tokio::sync::Notify>,
}

impl ScopedForgeBackend for WriteBackend {
    fn dispatch(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: &SecretValue,
    ) -> Result<BoxFuture<'static, Result<PullRequestSummary, ForgeBackendError>>, ForgeBackendError>
    {
        Err(Box::new(goat2_host::forge::ForgeError::Unavailable))
    }
    fn dispatch_operation(
        &self,
        _: &PullRequestRef,
        _: &ExecutionContext,
        _: &CredentialIdentity,
        _: Option<&SecretValue>,
        _: DispatchFence,
    ) -> Result<BoxFuture<'static, Result<ForgeRead, ForgeBackendError>>, ForgeBackendError> {
        let detail = sample_detail(PullRequestChecksState::Passing, "success");
        Ok(Box::pin(async move { Ok(ForgeRead::Detail(detail)) }))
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
        let value = match method {
            "issue.capabilities" => {
                json!({"accountId":"viewer-1","create":self.permission,"comment":self.permission,"update":self.permission,"close":self.permission,"reopen":self.permission,"metadata":self.permission})
            }
            "issue.candidates" => json!({"labels":["bug"],"assignees":["alice"],"truncated":false}),
            "issue.create" => {
                self.calls.lock().unwrap().push(method.to_owned());
                json!({"number":8,"url":"https://github.com/owner/repo/issues/8"})
            }
            "pr.routing_identity" => json!({"viewer":"octocat","accountId":"42"}),
            "pr.capabilities" => {
                json!({"capabilities":{"diff":true,"comment":self.permission,"actions":["close","approve-workflows"],"mergeMethods":[],"search":false,"reactions":true,"viewedFiles":"host","labels":true,"milestone":true,"edit":{"changeRequest":true,"comment":true},"review":{"inlineComment":true,"reply":true,"resolve":true,"verdicts":["comment"]},"reviewers":{"request":true,"listCandidates":true}},"viewerPermissions":{"actions":["close","approve-workflows"],"comment":self.permission,"resolve":true,"verdicts":["comment"],"requestReviewers":true,"labels":true,"milestone":true,"editChangeRequest":true},"accountId":"42","autoMergeEnabled":false,"autoMergeMethod":"squash","workflowApprovalsRequired":0})
            }
            "pr.base_candidates" => json!({"candidates":["main","release"],"truncated":false}),
            "pr.milestone_candidates"
                if input.get("query").and_then(Value::as_str) == Some("later") =>
            {
                json!({"candidates":[{"number":99,"title":"Later","description":null,"dueOn":null,"isCurrent":false}],"truncated":false})
            }
            "pr.reviewer_candidates" | "pr.label_candidates" | "pr.milestone_candidates" => {
                json!({"candidates":[],"truncated":false})
            }
            _ => {
                let count = {
                    let mut calls = self.calls.lock().unwrap();
                    calls.push(method.to_owned());
                    calls.len()
                };
                if input.get("body").and_then(Value::as_str) == Some("block") && count == 1 {
                    let started = self.started.clone();
                    return Ok(Box::pin(async move {
                        started.notify_one();
                        std::future::pending().await
                    }));
                }
                if input.get("body").and_then(Value::as_str) == Some("unknown") {
                    return Ok(Box::pin(async {
                        Err(Box::new(goat2_host::forge::ForgeError::Timeout) as ForgeBackendError)
                    }));
                }
                if input.get("body").and_then(Value::as_str) == Some("bad-response") {
                    json!({"unexpected":true})
                } else {
                    json!({})
                }
            }
        };
        Ok(Box::pin(async move {
            fence.run(|| ()).unwrap();
            Ok(value)
        }))
    }
}

#[tokio::test]
async fn ws_issue_create_is_admitted_and_replayed_once() {
    let (_repo, _data, work, backend, host, mut ws, server) = setup(true).await;
    run_git(
        &work,
        &[
            "remote",
            "set-url",
            "origin",
            "https://github.com/owner/repo.git",
        ],
    );
    let thread = start_thread(&host, &work).await;
    for (req, input, expected_account_id) in [
        ("issue-capabilities", json!({"kind":"capabilities"}), None),
        (
            "issue-candidates",
            json!({"kind":"candidates"}),
            Some("viewer-1"),
        ),
    ] {
        let mut frame = json!({"type":"issue_write","reqId":req,"clientRequestId":req,"cwd":work,"threadId":thread,"issue":{"host":"github.com","repository":"owner/repo","number":1},"input":input});
        if let Some(account) = expected_account_id {
            frame["expectedAccountId"] = json!(account);
        }
        send_json(&mut ws, frame).await;
        let reply = recv_until(&mut ws, |value| value["reqId"] == req).await;
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply["value"]["issueWrite"].is_object());
    }
    let frame = json!({"type":"issue_write","reqId":"issue-create","clientRequestId":"issue-create","cwd":work,"threadId":thread,"issue":{"host":"github.com","repository":"owner/repo","number":1},"expectedAccountId":"viewer-1","input":{"kind":"create","title":"Bug","body":"details","labels":["bug"]}});
    for _ in 0..2 {
        send_json(&mut ws, frame.clone()).await;
        let reply = recv_until(&mut ws, |value| value["reqId"] == "issue-create").await;
        assert_eq!(reply["ok"], true, "{reply}");
        assert_eq!(reply["value"]["issueWrite"]["number"], 8);
    }
    assert_eq!(backend.calls.lock().unwrap().as_slice(), ["issue.create"]);
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn ws_milestones_read_and_write_replay() {
    let (_repo, _data, work, backend, host, mut ws, server) = setup(true).await;
    let thread = start_thread(&host, &work).await;
    for (kind, input) in [
        (
            "pull_request_milestone_candidates",
            json!({"query":"later"}),
        ),
        ("pull_request_set_milestone", json!({"milestone":null})),
    ] {
        let frame = json!({"type":kind,"reqId":kind,"clientRequestId":kind,"cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":input});
        for _ in 0..2 {
            send_json(&mut ws, frame.clone()).await;
            let reply = recv_until(&mut ws, |v| v["reqId"] == kind).await;
            assert_eq!(reply["ok"], true, "{reply}");
            if kind == "pull_request_milestone_candidates" {
                assert_eq!(
                    reply["value"]["pullRequestMilestoneCandidates"],
                    json!({"candidates":[{"number":99,"title":"Later","description":null,"dueOn":null,"isCurrent":false}],"truncated":false})
                );
            }
        }
    }
    assert_eq!(*backend.calls.lock().unwrap(), vec!["pr.set_milestone"]);
    host.shutdown().await;
    server.abort();
}

async fn setup(
    permission: bool,
) -> (
    TempDir,
    TempDir,
    PathBuf,
    Arc<WriteBackend>,
    Host,
    Ws,
    tokio::task::JoinHandle<()>,
) {
    let (repo, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(data.path().join("forge-credentials")).unwrap();
    store
        .create(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some("octocat".into()),
                secret_kind: None,
            },
            CredentialMaterial::Value(SecretValue::new("fake")),
        )
        .unwrap();
    let backend = Arc::new(WriteBackend {
        calls: Mutex::new(vec![]),
        permission,
        started: Arc::new(tokio::sync::Notify::new()),
    });
    let (host, ws, server) = start_ws_host_with_config(
        data.path(),
        Some(ForgeHostConfig {
            service: Some(ForgeService::with_credentials(backend.clone())),
            ..Default::default()
        }),
    )
    .await;
    (repo, data, work, backend, host, ws, server)
}

#[tokio::test]
async fn viewed_file_write_is_dispatched_once_for_a_reader() {
    let (_repo, _data, work, backend, host, mut ws, server) = setup(false).await;
    let thread = start_thread(&host, &work).await;
    let frame = json!({"type":"pull_request_set_file_viewed","reqId":"viewed","clientRequestId":"viewed","cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":{"path":"src/a.ts","viewed":true}});
    send_json(&mut ws, frame.clone()).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "viewed").await;
    assert_eq!(reply["ok"], true, "{reply}");
    send_json(&mut ws, frame).await;
    let replay = recv_until(&mut ws, |v| v["reqId"] == "viewed").await;
    assert_eq!(replay["ok"], true, "{replay}");
    assert_eq!(
        backend.calls.lock().unwrap().as_slice(),
        ["pr.set_file_viewed"]
    );
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn ws_pr_writes_dispatch_once_and_reject_conflicting_replay() {
    let (_repo, _data, work, backend, host, mut ws, server) = setup(true).await;
    let thread = start_thread(&host, &work).await;
    let inputs = [
        ("run_action", json!({"action":"close"})),
        ("update", json!({"title":"new"})),
        ("comment", json!({"body":"hello"})),
        (
            "update_comment",
            json!({"commentId":"c","kind":"issue-comment","body":"hello"}),
        ),
        (
            "submit_review",
            json!({"verdict":"comment","body":"hello","comments":[]}),
        ),
        (
            "reply_thread",
            json!({"threadId":"review-1","body":"hello"}),
        ),
        (
            "set_thread_resolution",
            json!({"threadId":"review-1","resolved":true}),
        ),
        (
            "set_reaction",
            json!({"content":"thumbs-up","reacted":true}),
        ),
        (
            "request_reviewers",
            json!({"reviewers":[{"id":"a","kind":"user"}],"requested":true}),
        ),
        ("set_labels", json!({"labels":["a"],"applied":true})),
    ];
    for (method, input) in inputs {
        let kind = format!("pull_request_{method}");
        let frame = json!({"type":kind,"reqId":method,"clientRequestId":method,"cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":input});
        send_json(&mut ws, frame.clone()).await;
        let reply = recv_until(&mut ws, |v| v["reqId"] == method).await;
        assert_eq!(reply["ok"], true, "{method}: {reply}");
        send_json(&mut ws, frame).await;
        let replay = recv_until(&mut ws, |v| v["reqId"] == method).await;
        assert_eq!(replay["ok"], true, "{method}: {replay}");
    }
    assert_eq!(backend.calls.lock().unwrap().len(), 10);
    send_json(&mut ws,json!({"type":"pull_request_comment","reqId":"conflict","clientRequestId":"comment","cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":{"body":"different"}})).await;
    let conflict = recv_until(&mut ws, |v| v["reqId"] == "conflict").await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_conflict",
        "{conflict}"
    );
    assert_eq!(backend.calls.lock().unwrap().len(), 10);
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn ws_pr_write_refuses_permission_and_expected_account_and_reports_unknown() {
    let (_repo, _data, work, backend, host, mut ws, server) = setup(false).await;
    let thread = start_thread(&host, &work).await;
    for (id, input) in [
        ("permission", json!({"body":"hello"})),
        (
            "account",
            json!({"body":"hello","expectedAccountId":"wrong"}),
        ),
    ] {
        send_json(&mut ws,json!({"type":"pull_request_comment","reqId":id,"clientRequestId":id,"cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":input})).await;
        let reply = recv_until(&mut ws, |v| v["reqId"] == id).await;
        assert_eq!(reply["error"]["reason"], "failed_precondition", "{reply}");
        assert_eq!(reply["error"]["retryable"], false, "{reply}");
    }
    assert!(backend.calls.lock().unwrap().is_empty());
    host.shutdown().await;
    server.abort();
    let (_repo, _data, work, backend, host, mut ws, server) = setup(true).await;
    let thread = start_thread(&host, &work).await;
    let frame = json!({"type":"pull_request_comment","reqId":"unknown","clientRequestId":"unknown","cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":{"body":"unknown"}});
    for _ in 0..2 {
        send_json(&mut ws, frame.clone()).await;
        let reply = recv_until(&mut ws, |v| v["reqId"] == "unknown").await;
        assert_eq!(reply["error"]["reason"], "unknown_outcome", "{reply}");
        assert_eq!(reply["error"]["retryable"], false, "{reply}");
    }
    assert_eq!(backend.calls.lock().unwrap().len(), 1);
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn cancelled_pr_write_reserves_unknown_outcome() {
    let (_repo, _data, work, backend, host, _ws, server) = setup(true).await;
    let thread = start_thread(&host, &work).await;
    let frame: ClientFrame = serde_json::from_value(json!({"type":"pull_request_comment","reqId":"cancel","clientRequestId":"cancel","cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":{"body":"block"}})).unwrap();
    let owned = host.clone();
    let copy = frame.clone();
    let task = tokio::spawn(async move { owned.command(copy).await });
    tokio::time::timeout(Duration::from_secs(10), backend.started.notified())
        .await
        .expect("fake backend started");
    task.abort();
    let _ = task.await;
    let error = tokio::time::timeout(Duration::from_secs(10), host.command(frame))
        .await
        .expect("replay answered")
        .unwrap_err();
    assert_eq!(error.reason, "unknown_outcome");
    assert!(!error.retryable);
    assert_eq!(backend.calls.lock().unwrap().len(), 1);
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn malformed_success_after_pr_mutation_is_unknown_outcome() {
    let (_repo, _data, work, backend, host, mut ws, server) = setup(true).await;
    let thread = start_thread(&host, &work).await;
    send_json(&mut ws,json!({"type":"pull_request_comment","reqId":"malformed","clientRequestId":"malformed","cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":{"body":"bad-response"}})).await;
    let reply = recv_until(&mut ws, |v| v["reqId"] == "malformed").await;
    assert_eq!(reply["error"]["reason"], "unknown_outcome", "{reply}");
    assert_eq!(reply["error"]["retryable"], false, "{reply}");
    assert_eq!(backend.calls.lock().unwrap().len(), 1);
    host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn ws_pr_capabilities_and_candidates_dispatch_as_reads() {
    let (_repo, _data, work, backend, host, mut ws, server) = setup(true).await;
    let thread = start_thread(&host, &work).await;
    for (kind, payload, field) in [
        (
            "pull_request_capabilities",
            json!({"expectedAccountId":"42"}),
            "pullRequestCapabilities",
        ),
        (
            "pull_request_reviewer_candidates",
            json!({"input":{"query":"a"}}),
            "pullRequestReviewerCandidates",
        ),
        (
            "pull_request_label_candidates",
            json!({"input":{}}),
            "pullRequestLabelCandidates",
        ),
        (
            "pull_request_base_candidates",
            json!({"input":{}}),
            "pullRequestBaseCandidates",
        ),
    ] {
        let mut frame = json!({"type":kind,"reqId":kind,"clientRequestId":kind,"cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1}});
        frame
            .as_object_mut()
            .unwrap()
            .extend(payload.as_object().unwrap().clone());
        send_json(&mut ws, frame).await;
        let reply = recv_until(&mut ws, |v| v["reqId"] == kind).await;
        assert_eq!(reply["ok"], true, "{reply}");
        assert!(reply["value"].get(field).is_some(), "{reply}");
        if kind == "pull_request_capabilities" {
            let value = &reply["value"][field];
            assert_eq!(value["accountId"], "42");
            assert_eq!(value["autoMergeEnabled"], false);
            assert_eq!(value["autoMergeMethod"], "squash");
            assert_eq!(value["workflowApprovalsRequired"], 0);
        }
    }
    assert!(backend.calls.lock().unwrap().is_empty());
    host.shutdown().await;
    server.abort();
}

fn comment_frame(work: &Path, thread: &str, key: &str, body: &str) -> ClientFrame {
    serde_json::from_value(json!({"type":"pull_request_comment","reqId":"r","clientRequestId":key,"cwd":work,"threadId":thread,"pullRequest":{"host":"github.com","repository":"owner/repo","number":1},"input":{"body":body}})).unwrap()
}

async fn open_durable_host(data: &Path, backend: Arc<WriteBackend>) -> Host {
    let (store, _) = LaneAStore::open(data).unwrap();
    let mut opts = HostOptions::new(
        data.to_path_buf(),
        1,
        "ui-secret".into(),
        data.to_string_lossy().into_owned(),
    );
    opts.forge = Some(ForgeHostConfig {
        service: Some(ForgeService::with_credentials(backend)),
        ..Default::default()
    });
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(data).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    host
}
async fn durable_setup() -> (TempDir, TempDir, PathBuf, Arc<WriteBackend>, Host) {
    let (repo, _bare, work) = init_repo_with_origin();
    let data = tempfile::tempdir().unwrap();
    let store = CredentialStore::open(data.path().join("forge-credentials")).unwrap();
    store
        .create(
            CredentialMetadata {
                provider: "github".into(),
                origin: "https://github.com".into(),
                account: Some("octocat".into()),
                secret_kind: None,
            },
            CredentialMaterial::Value(SecretValue::new("fake")),
        )
        .unwrap();
    let backend = Arc::new(WriteBackend {
        calls: Mutex::new(vec![]),
        permission: true,
        started: Arc::new(tokio::sync::Notify::new()),
    });
    let host = open_durable_host(data.path(), backend.clone()).await;
    (repo, data, work, backend, host)
}

#[tokio::test]
async fn pr_write_receipt_replays_and_conflicts_after_restart() {
    let (_repo, data, work, backend, host) = durable_setup().await;
    let thread = start_thread(&host, &work).await;
    let frame = comment_frame(&work, &thread, "restart-key", "hello");
    host.command(frame.clone()).await.unwrap();
    host.shutdown().await;
    drop(host);
    let host = open_durable_host(data.path(), backend.clone()).await;
    let conflict = host
        .command(comment_frame(&work, &thread, "restart-key", "different"))
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
    host.command(frame).await.unwrap();
    assert_eq!(backend.calls.lock().unwrap().len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn pr_write_receipt_survives_memory_cache_eviction() {
    let (_repo, _data, work, backend, host) = durable_setup().await;
    let thread = start_thread(&host, &work).await;
    let frame = comment_frame(&work, &thread, "eviction-key", "hello");
    host.command(frame.clone()).await.unwrap();
    for i in 0..4100 {
        let invalid = comment_frame(
            Path::new("/does-not-exist"),
            &thread,
            &format!("evict-{i}"),
            "hello",
        );
        let _ = host.command(invalid).await;
    }
    host.command(frame).await.unwrap();
    assert_eq!(backend.calls.lock().unwrap().len(), 1);
    host.shutdown().await;
}

#[tokio::test]
async fn pr_write_crash_after_dispatch_replays_unknown_after_restart() {
    let (_repo, data, work, backend, host) = durable_setup().await;
    let thread = start_thread(&host, &work).await;
    let frame = comment_frame(&work, &thread, "crash-key", "block");
    let owned = host.clone();
    let copy = frame.clone();
    let task = tokio::spawn(async move { owned.command(copy).await });
    tokio::time::timeout(Duration::from_secs(10), backend.started.notified())
        .await
        .expect("backend started");
    let db =
        rusqlite::Connection::open(data.path().join("mcp-keys").join("mcp-keys.sqlite")).unwrap();
    let raw: String = db
        .query_row("SELECT reply FROM command_receipts", [], |row| row.get(0))
        .unwrap();
    let reservation: goat2_host::api::CommandReply = serde_json::from_str(&raw).unwrap();
    let error = reservation.unwrap_err();
    assert_eq!(error.reason, "unknown_outcome");
    assert!(!error.retryable);
    drop(db);
    task.abort();
    let _ = task.await;
    host.shutdown().await;
    drop(host);
    let host = open_durable_host(data.path(), backend.clone()).await;
    let err = host.command(frame).await.unwrap_err();
    assert_eq!(err.reason, "unknown_outcome");
    assert!(!err.retryable);
    assert_eq!(backend.calls.lock().unwrap().len(), 1);
    host.shutdown().await;
}
