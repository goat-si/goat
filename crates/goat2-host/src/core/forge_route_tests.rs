use super::*;
use crate::api::WsHost;
use crate::forge::{ForgeBackend, ForgeBackendError, ForgeService, PullRequestRef};
use crate::store::{LaneAStore, ThreadStore};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    FollowUpMode, PullRequestState, PullRequestSummary, ThreadCreated, ThreadKind,
};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Backend(
    AtomicUsize,
    std::sync::Mutex<Option<Arc<Gate>>>,
    std::sync::atomic::AtomicBool,
    /// Every read fails (a provider error whose text must never reach the client).
    std::sync::atomic::AtomicBool,
);

struct Gate {
    started: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
    dropped: AtomicUsize,
}

struct ReadDrop(Arc<Gate>);
impl Drop for ReadDrop {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl ForgeBackend for Backend {
    async fn read_pull_request(
        &self,
        r: &PullRequestRef,
    ) -> Result<PullRequestSummary, ForgeBackendError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        let gate = self.1.lock().unwrap().clone();
        if let Some(gate) = gate {
            let _drop = ReadDrop(gate.clone());
            gate.started.add_permits(1);
            gate.release.acquire().await.unwrap().forget();
        }
        if self.3.load(Ordering::SeqCst) {
            return Err(std::io::Error::other("PROVIDER_SECRET_TEXT").into());
        }
        Ok(PullRequestSummary {
            host: r.host.clone(),
            repository: r.repository.clone(),
            number: r.number,
            url: "https://example.test/pr".into(),
            state: PullRequestState::Open,
            title: if self.2.load(Ordering::SeqCst) {
                "changed"
            } else {
                "test"
            }
            .into(),
            head_branch: "head".into(),
            base_branch: "main".into(),
            is_draft: false,
            updated_at: None,
            synced_at: "2026-11-29T00:00:00Z".into(),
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
    async fn read_detail(
        &self,
        r: &PullRequestRef,
    ) -> Result<crate::forge::protocol::PullRequestDetail, ForgeBackendError> {
        Ok(crate::forge::protocol::PullRequestDetail {
            summary: self.read_pull_request(r).await?,
            body: None,
            head_sha: None,
            reviewers: None,
            checks: None,
            merge_capabilities: None,
        })
    }
    async fn read_providers(
        &self,
        _r: &PullRequestRef,
    ) -> Result<Vec<crate::forge::protocol::ForgeProviderStatus>, ForgeBackendError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(vec![crate::forge::protocol::ForgeProviderStatus {
            kind: "github".into(),
            label: "GitHub".into(),
            executable: Some("gh".into()),
            status: "available".into(),
            version: Some("2.0".into()),
            install_hint: "install gh".into(),
            detail: None,
            auth: crate::forge::protocol::ProviderAuth {
                status: "authenticated".into(),
                account: Some("alice".into()),
                host: Some("github.com".into()),
                detail: None,
                accounts: None,
            },
        }])
    }
}

#[tokio::test]
async fn fake_reads_are_scoped_and_fresh_reads_bypass_cache() {
    use crate::engine::fake::{FakeEngine, FakeScript};
    let dir = tempfile::tempdir().unwrap();
    let mut projects: serde_json::Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/projects_file/example.json"
    ))
    .unwrap();
    let mut other = projects["projects"][0].clone();
    other["id"] = "prj_other".into();
    other["repositoryIdentity"]["canonicalKey"] = "github.com/different/repository".into();
    projects["projects"].as_array_mut().unwrap().push(other);
    let mut case_project = projects["projects"][0].clone();
    case_project["id"] = "prj_case".into();
    case_project["repositoryIdentity"]["canonicalKey"] = "forge.example/Owner/Repo".into();
    projects["projects"]
        .as_array_mut()
        .unwrap()
        .push(case_project);
    let mut malformed = projects["projects"][0].clone();
    malformed["id"] = "prj_malformed".into();
    malformed["repositoryIdentity"]["canonicalKey"] = "github.com//repo".into();
    projects["projects"].as_array_mut().unwrap().push(malformed);
    let mut missing = projects["projects"][0].clone();
    missing["id"] = "prj_missing".into();
    missing["repositoryIdentity"] = serde_json::Value::Null;
    projects["projects"].as_array_mut().unwrap().push(missing);
    std::fs::write(
        dir.path().join("projects.json"),
        serde_json::to_vec(&projects).unwrap(),
    )
    .unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let example: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    for (id, project) in [
        ("t", "prj_goat"),
        ("other", "prj_mono"),
        ("different", "prj_other"),
        ("case", "prj_case"),
        ("malformed", "prj_malformed"),
        ("missing", "prj_missing"),
    ] {
        store
            .create(
                &ThreadId::new(id),
                ThreadCreated {
                    kind: ThreadKind::User,
                    title: "test".into(),
                    project_id: Some(goat2_contracts::ProjectId::new(project)),
                    bot_id: None,
                    parent: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: example.engine.clone(),
                    follow_up_mode: FollowUpMode::Followup,
                },
            )
            .unwrap();
    }
    let backend = Arc::new(Backend::default());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    let mut forge = ForgeService::new(backend.clone());
    forge.use_tokio_clock();
    opts.forge = Some(forge);
    let host = Host::open(
        opts,
        store.clone(),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let command = |thread: &str, repository: &str| {
        serde_json::from_value(serde_json::json!({
            "type":"pr_get", "reqId":"r", "clientRequestId":"k", "threadId":thread,
            "pullRequest":{"host":"GitHub.com", "repository":repository, "number":1}, "fresh":true
        }))
        .unwrap()
    };
    for (thread, project) in [("malformed", "prj_malformed"), ("missing", "prj_missing")] {
        let err = host
            .command(command(thread, "goat-si/goat"))
            .await
            .unwrap_err();
        assert_eq!(err.reason, "not_allowed");
        assert_eq!(err.message, "connect this project to its repository");
        let providers = serde_json::from_value(serde_json::json!({"type":"forge_providers", "reqId":"invalid", "clientRequestId":format!("invalid-{project}"), "projectId":project})).unwrap();
        let err = host.command(providers).await.unwrap_err();
        assert_eq!(err.reason, "not_allowed");
        assert_eq!(err.message, "connect this project to its repository");
    }
    assert_eq!(backend.0.load(Ordering::SeqCst), 0);
    let no_project = ThreadCreated {
        kind: ThreadKind::User,
        title: "test".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: example.engine.clone(),
        follow_up_mode: FollowUpMode::Followup,
    };
    store
        .create(&ThreadId::new("no_project"), no_project)
        .unwrap();
    assert_eq!(
        host.command(command("no_project", "goat-si/goat"))
            .await
            .unwrap_err()
            .message,
        "thread has no project"
    );
    let pr_ref = |repository: &str| {
        serde_json::from_value(
            serde_json::json!({"host":"FORGE.EXAMPLE", "repository":repository, "number":1}),
        )
        .unwrap()
    };
    assert!(
        host.authorize_pull_request(&ThreadId::new("case"), &pr_ref("Owner/Repo"))
            .is_ok()
    );
    assert!(
        host.authorize_pull_request(&ThreadId::new("case"), &pr_ref("owner/repo"))
            .is_err()
    );
    let archive = serde_json::from_value(serde_json::json!({"type":"archive_thread", "reqId":"archive", "clientRequestId":"archive", "threadId":"case", "archived":true})).unwrap();
    host.command(archive).await.unwrap();
    // Archived cards remain accessible; archive is not a revocation policy.
    assert!(
        host.authorize_pull_request(&ThreadId::new("case"), &pr_ref("Owner/Repo"))
            .is_ok()
    );
    let mismatch = host
        .command(command("different", "goat-si/goat"))
        .await
        .unwrap_err();
    assert_eq!(mismatch.reason, "not_allowed");
    assert_eq!(mismatch.message, "pull request is not in this project");
    assert!(host.command(command("t", "other/repo")).await.is_err());
    assert!(
        host.command(command("other", "goat-si/goat"))
            .await
            .is_err()
    );
    assert_eq!(backend.0.load(Ordering::SeqCst), 0);
    let providers = serde_json::from_value(serde_json::json!({"type":"forge_providers", "reqId":"r", "clientRequestId":"k", "projectId":"prj_goat"})).unwrap();
    let values = host
        .command(providers)
        .await
        .unwrap()
        .forge_providers
        .unwrap();
    let value = serde_json::to_value(&values[0]).unwrap();
    assert_eq!(value["kind"], "github");
    assert_eq!(value["status"], "available");
    assert_eq!(value["auth"]["status"], "authenticated");
    assert_eq!(value["auth"]["account"], "alice");
    assert_eq!(backend.0.load(Ordering::SeqCst), 1);
    for _ in 0..2 {
        assert_eq!(
            host.command(command("t", "GOAT-SI/GOAT"))
                .await
                .unwrap()
                .pull_request
                .unwrap()
                .summary
                .title,
            "test"
        );
    }
    assert_eq!(backend.0.load(Ordering::SeqCst), 3);
    let service = host.inner.forge.clone().unwrap();
    // Even an initial frame too large for the connection queue reaches the client once it has
    // caught up: the subscription never stays silently behind.
    let capped_listener = crate::ws::test_listener();
    let capped_address = capped_listener.local_addr().unwrap();
    let capped_router = crate::ws::router_with(
        Arc::new(host.clone()),
        crate::ws::WsOptions {
            queue_cap_bytes: 1,
            ..Default::default()
        },
    );
    let capped_server =
        tokio::spawn(async move { axum::serve(capped_listener, capped_router).await.unwrap() });
    let (mut capped, _) =
        tokio_tungstenite::connect_async(format!("ws://{capped_address}/ws?token=token"))
            .await
            .unwrap();
    capped
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"subscribe_pull_request", "subId":"overflow", "threadId":"t",
            "pullRequest":{"host":"github.com", "repository":"goat-si/goat", "number":1}})
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let overflow = tokio::time::timeout(Duration::from_secs(5), capped.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let overflow: serde_json::Value = serde_json::from_str(overflow.to_text().unwrap()).unwrap();
    assert_eq!(overflow["subId"], "overflow", "{overflow}");
    assert_eq!(overflow["type"], "pr_changed", "{overflow}");
    assert_eq!(
        overflow["pullRequest"]["summary"]["number"], 1,
        "{overflow}"
    );
    capped.close(None).await.unwrap();
    capped_server.abort();
    let listener = crate::ws::test_listener();
    let address = listener.local_addr().unwrap();
    let router = crate::ws::router_with(
        Arc::new(host.clone()),
        crate::ws::WsOptions {
            ping_interval: Duration::from_secs(3600),
            ..Default::default()
        },
    );
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut socket, _) =
        tokio_tungstenite::connect_async(format!("ws://{address}/ws?token=token"))
            .await
            .unwrap();
    let subscribe = serde_json::json!({"type":"subscribe_pull_request", "subId":"s", "threadId":"t",
        "pullRequest":{"host":"github.com", "repository":"goat-si/goat", "number":1}});
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            subscribe.to_string().into(),
        ))
        .await
        .unwrap();
    let frame = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let frame: serde_json::Value = serde_json::from_str(frame.to_text().unwrap()).unwrap();
    assert_eq!(frame["type"], "pr_changed");
    assert_eq!(frame["pullRequest"]["summary"]["title"], "test");
    assert_eq!(service.visible_surface_count(), 1);
    backend.2.store(true, Ordering::SeqCst);
    let public_ref = serde_json::from_value(subscribe["pullRequest"].clone()).unwrap();
    let request = host
        .authorize_pull_request(&ThreadId::new("t"), &public_ref)
        .unwrap();
    service.invalidate(&request);
    let changed = tokio::time::timeout(Duration::from_secs(2), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let changed: serde_json::Value = serde_json::from_str(changed.to_text().unwrap()).unwrap();
    assert_eq!(changed["type"], "pr_changed");
    assert_eq!(changed["pullRequest"]["summary"]["title"], "changed");
    // An identical invalidated result is read once but never sent twice.
    let calls = backend.0.load(Ordering::SeqCst);
    service.invalidate(&request);
    service.invalidate(&request);
    service.invalidate(&request);
    tokio::time::timeout(Duration::from_secs(5), async {
        while backend.0.load(Ordering::SeqCst) == calls {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(100), socket.next())
            .await
            .is_err()
    );
    assert_eq!(backend.0.load(Ordering::SeqCst), calls + 1);
    tokio::time::pause();
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(59)).await;
    tokio::task::yield_now().await;
    assert_eq!(backend.0.load(Ordering::SeqCst), calls + 1);
    tokio::time::advance(Duration::from_secs(1)).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while backend.0.load(Ordering::SeqCst) == calls + 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(backend.0.load(Ordering::SeqCst), calls + 2);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), socket.next())
            .await
            .is_err()
    );
    // A storm of invalidations costs at most two reads: one after the minimum gap and at most
    // one follow-up; never one read per invalidation.
    let before_storm = backend.0.load(Ordering::SeqCst);
    for _ in 0..10 {
        service.invalidate(&request);
        tokio::time::advance(Duration::from_millis(50)).await;
    }
    for _ in 0..40 {
        tokio::time::advance(Duration::from_millis(100)).await;
    }
    let storm_reads = backend.0.load(Ordering::SeqCst) - before_storm;
    assert!(
        (1..=2).contains(&storm_reads),
        "{storm_reads} reads for 10 invalidations"
    );
    // An invalidation during a read never cancels the subscription's read loop: the fenced read
    // is followed by exactly one more read.
    let gate = Arc::new(Gate {
        started: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
        dropped: AtomicUsize::new(0),
    });
    *backend.1.lock().unwrap() = Some(gate.clone());
    let before_inflight = backend.0.load(Ordering::SeqCst);
    service.invalidate(&request);
    for _ in 0..20 {
        tokio::time::advance(Duration::from_millis(100)).await;
    }
    tokio::time::timeout(Duration::from_secs(5), gate.started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    service.invalidate(&request);
    service.invalidate(&request);
    gate.release.add_permits(1);
    for _ in 0..20 {
        tokio::time::advance(Duration::from_millis(100)).await;
    }
    tokio::time::timeout(Duration::from_secs(5), gate.started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    *backend.1.lock().unwrap() = None;
    gate.release.add_permits(1);
    for _ in 0..30 {
        tokio::time::advance(Duration::from_millis(100)).await;
    }
    assert_eq!(backend.0.load(Ordering::SeqCst), before_inflight + 2);
    // A failed refresh sends one fixed error without provider text and retries only at the TTL.
    backend.3.store(true, Ordering::SeqCst);
    service.invalidate(&request);
    let failed = loop {
        tokio::time::advance(Duration::from_millis(100)).await;
        if let Ok(Some(frame)) =
            tokio::time::timeout(Duration::from_millis(10), socket.next()).await
        {
            break frame.unwrap();
        }
    };
    let failed: serde_json::Value = serde_json::from_str(failed.to_text().unwrap()).unwrap();
    assert_eq!(failed["type"], "error", "{failed}");
    assert_eq!(failed["subId"], "s");
    assert_eq!(failed["message"], "pull request read failed");
    assert!(!failed.to_string().contains("PROVIDER_SECRET_TEXT"));
    let after_failure = backend.0.load(Ordering::SeqCst);
    for _ in 0..58 {
        tokio::time::advance(Duration::from_secs(1)).await;
    }
    assert_eq!(
        backend.0.load(Ordering::SeqCst),
        after_failure,
        "retried before the TTL"
    );
    backend.3.store(false, Ordering::SeqCst);
    let recovered = loop {
        tokio::time::advance(Duration::from_millis(500)).await;
        if let Ok(Some(frame)) =
            tokio::time::timeout(Duration::from_millis(10), socket.next()).await
        {
            break frame.unwrap();
        }
    };
    let recovered: serde_json::Value = serde_json::from_str(recovered.to_text().unwrap()).unwrap();
    assert_eq!(recovered["type"], "pr_changed", "{recovered}");
    assert_eq!(backend.0.load(Ordering::SeqCst), after_failure + 1);
    tokio::time::resume();
    for rejected in [
        serde_json::json!({"type":"subscribe_terminal", "subId":"s", "terminalId":"missing", "cols":0, "rows":24}),
        serde_json::json!({"type":"subscribe_workspace", "subId":"s", "cwd":"/tmp", "directories":vec![""; goat2_contracts::limits::WORKSPACE_WATCH_DIRS_MAX + 1]}),
    ] {
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                rejected.to_string().into(),
            ))
            .await
            .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
        assert_eq!(reply["type"], "error");
        tokio::time::timeout(Duration::from_secs(5), async {
            while service.visible_surface_count() != 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        socket
            .send(tokio_tungstenite::tungstenite::Message::Text(
                subscribe.to_string().into(),
            ))
            .await
            .unwrap();
        let next = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let next: serde_json::Value = serde_json::from_str(next.to_text().unwrap()).unwrap();
        assert_eq!(next["type"], "pr_changed");
    }
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"unsubscribe", "subId":"s"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"subscribe_settings", "subId":"unsub_barrier"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let barrier = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let barrier: serde_json::Value = serde_json::from_str(barrier.to_text().unwrap()).unwrap();
    assert_eq!(barrier["subId"], "unsub_barrier");
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.visible_surface_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let calls_after_unsubscribe = backend.0.load(Ordering::SeqCst);
    service.invalidate(&request);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(120)).await;
    tokio::task::yield_now().await;
    tokio::time::resume();
    assert_eq!(backend.0.load(Ordering::SeqCst), calls_after_unsubscribe);
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            subscribe.to_string().into(),
        ))
        .await
        .unwrap();
    let next = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let next: serde_json::Value = serde_json::from_str(next.to_text().unwrap()).unwrap();
    assert_eq!(next["type"], "pr_changed");
    // A different subscription kind using the same ID must retire the PR feed.
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"subscribe_settings", "subId":"s"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let replacement = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let replacement: serde_json::Value =
        serde_json::from_str(replacement.to_text().unwrap()).unwrap();
    assert_eq!(replacement["type"], "settings");
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.visible_surface_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"unsubscribe", "subId":"s"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.visible_surface_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            subscribe.to_string().into(),
        ))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(service.visible_surface_count(), 1);
    host.delete_thread(&ThreadId::new("t")).await.unwrap();
    let revoked = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let revoked: serde_json::Value = serde_json::from_str(revoked.to_text().unwrap()).unwrap();
    assert_eq!(revoked["type"], "error");
    assert_eq!(revoked["subId"], "s");
    assert_eq!(revoked["code"], "not_allowed");
    assert_eq!(
        revoked["message"],
        "pull request access is no longer available"
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.visible_surface_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"subscribe_settings", "subId":"barrier"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let barrier = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let barrier: serde_json::Value = serde_json::from_str(barrier.to_text().unwrap()).unwrap();
    assert_eq!(barrier["type"], "settings");
    assert_eq!(barrier["subId"], "barrier");
    // An in-flight backend result must not be disclosed after the thread is deleted.
    store
        .create(
            &ThreadId::new("inflight"),
            ThreadCreated {
                kind: ThreadKind::User,
                title: "test".into(),
                project_id: Some(goat2_contracts::ProjectId::new("prj_goat")),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: example.engine.clone(),
                follow_up_mode: FollowUpMode::Followup,
            },
        )
        .unwrap();
    let gate = Arc::new(Gate {
        started: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
        dropped: AtomicUsize::new(0),
    });
    socket.send(tokio_tungstenite::tungstenite::Message::Text(
        serde_json::json!({"type":"subscribe_pull_request", "subId":"inflight", "threadId":"inflight",
            "pullRequest":{"host":"github.com", "repository":"goat-si/goat", "number":2}}).to_string().into(),
    )).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let first: serde_json::Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
    assert_eq!(first["type"], "pr_changed");
    *backend.1.lock().unwrap() = Some(gate.clone());
    let mut inflight_request = request.clone();
    inflight_request.number = 2.try_into().unwrap();
    service.invalidate(&inflight_request);
    tokio::time::timeout(Duration::from_secs(5), gate.started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    host.delete_thread(&ThreadId::new("inflight"))
        .await
        .unwrap();
    gate.release.add_permits(1);
    let revoked = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let revoked: serde_json::Value = serde_json::from_str(revoked.to_text().unwrap()).unwrap();
    assert_eq!(revoked["type"], "error");
    assert_eq!(revoked["subId"], "inflight");
    assert_eq!(revoked["code"], "not_allowed");
    assert_eq!(
        revoked["message"],
        "pull request access is no longer available"
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.visible_surface_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"subscribe_settings", "subId":"barrier"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let barrier = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let barrier: serde_json::Value = serde_json::from_str(barrier.to_text().unwrap()).unwrap();
    assert_eq!(barrier["type"], "settings");
    assert_eq!(barrier["subId"], "barrier");
    store
        .create(
            &ThreadId::new("command_inflight"),
            ThreadCreated {
                kind: ThreadKind::User,
                title: "test".into(),
                project_id: Some(goat2_contracts::ProjectId::new("prj_goat")),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: example.engine.clone(),
                follow_up_mode: FollowUpMode::Followup,
            },
        )
        .unwrap();
    let gate = Arc::new(Gate {
        started: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
        dropped: AtomicUsize::new(0),
    });
    *backend.1.lock().unwrap() = Some(gate.clone());
    let command_host = host.clone();
    let inflight = tokio::spawn(async move {
        let frame = serde_json::from_value(serde_json::json!({"type":"pr_get", "reqId":"revoked", "clientRequestId":"revoked", "threadId":"command_inflight", "pullRequest":{"host":"github.com", "repository":"goat-si/goat", "number":77}, "fresh":true})).unwrap();
        command_host.command(frame).await
    });
    tokio::time::timeout(Duration::from_secs(5), gate.started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    host.delete_thread(&ThreadId::new("command_inflight"))
        .await
        .unwrap();
    gate.release.add_permits(1);
    let refusal = tokio::time::timeout(Duration::from_secs(5), inflight)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(refusal.reason, "not_allowed");
    assert_eq!(
        refusal.message,
        "pull request access is no longer available"
    );
    socket.close(None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.visible_surface_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    *backend.1.lock().unwrap() = None;
    store
        .create(
            &ThreadId::new("slots"),
            ThreadCreated {
                kind: ThreadKind::User,
                title: "test".into(),
                project_id: Some(goat2_contracts::ProjectId::new("prj_goat")),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: example.engine.clone(),
                follow_up_mode: FollowUpMode::Followup,
            },
        )
        .unwrap();
    let (mut full, _) = tokio_tungstenite::connect_async(format!("ws://{address}/ws?token=token"))
        .await
        .unwrap();
    let (mut other, _) = tokio_tungstenite::connect_async(format!("ws://{address}/ws?token=token"))
        .await
        .unwrap();
    for n in 1..=64 {
        let frame = serde_json::json!({"type":"subscribe_pull_request", "subId":format!("slot{n}"), "threadId":"slots", "pullRequest":{"host":"github.com", "repository":"goat-si/goat", "number":n}});
        full.send(tokio_tungstenite::tungstenite::Message::Text(
            frame.to_string().into(),
        ))
        .await
        .unwrap();
        let reply = tokio::time::timeout(Duration::from_secs(5), full.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let reply: serde_json::Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
        assert_eq!(reply["type"], "pr_changed");
    }
    assert_eq!(service.visible_surface_count(), 64);
    let frame = serde_json::json!({"type":"subscribe_pull_request", "subId":"extra", "threadId":"slots", "pullRequest":{"host":"github.com", "repository":"goat-si/goat", "number":65}});
    other
        .send(tokio_tungstenite::tungstenite::Message::Text(
            frame.to_string().into(),
        ))
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), other.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
    assert_eq!(reply["code"], "busy");
    assert_eq!(reply["message"], "pull request surface is unavailable");
    full.close(None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.visible_surface_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    other
        .send(tokio_tungstenite::tungstenite::Message::Text(
            frame.to_string().into(),
        ))
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), other.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
    assert_eq!(reply["type"], "pr_changed");
    assert_eq!(service.visible_surface_count(), 1);
    other.close(None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.visible_surface_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();

    let gate = Arc::new(Gate {
        started: tokio::sync::Semaphore::new(0),
        release: tokio::sync::Semaphore::new(0),
        dropped: AtomicUsize::new(0),
    });
    *backend.1.lock().unwrap() = Some(gate.clone());
    let (mut pending, _) =
        tokio_tungstenite::connect_async(format!("ws://{address}/ws?token=token"))
            .await
            .unwrap();
    let frame = serde_json::json!({"type":"subscribe_pull_request", "subId":"pending", "threadId":"slots", "pullRequest":{"host":"github.com", "repository":"goat-si/goat", "number":999}});
    pending
        .send(tokio_tungstenite::tungstenite::Message::Text(
            frame.to_string().into(),
        ))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), gate.started.acquire())
        .await
        .unwrap()
        .unwrap()
        .forget();
    assert_eq!(service.visible_surface_count(), 1);
    pending.close(None).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while service.visible_surface_count() != 0 || gate.dropped.load(Ordering::SeqCst) != 1 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    server.abort();
    let calls = backend.0.load(Ordering::SeqCst);
    assert!(host.command(command("t", "goat-si/goat")).await.is_err());
    let unknown = serde_json::from_value(serde_json::json!({"type":"forge_providers", "reqId":"r", "clientRequestId":"k", "projectId":"unknown"})).unwrap();
    assert!(host.command(unknown).await.is_err());
    assert_eq!(backend.0.load(Ordering::SeqCst), calls);
}

#[test]
fn malformed_repository_identities_are_refused() {
    let projects: serde_json::Value = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/projects_file/example.json"
    ))
    .unwrap();
    for key in [
        "github.com",
        "/owner/repo",
        "github.com/",
        "github.com/owner/",
        "github.com//repo",
        "github.com/../repo",
        "github.com/owner/repo extra",
    ] {
        let mut value = projects["projects"][0].clone();
        value["repositoryIdentity"]["canonicalKey"] = key.into();
        let project: goat2_contracts::Project = serde_json::from_value(value).unwrap();
        let error = super::commands::forge_repository_identity(&project).unwrap_err();
        assert_eq!(error.reason, "not_allowed");
        assert_eq!(error.message, "connect this project to its repository");
    }
    let mut value = projects["projects"][0].clone();
    value["repositoryIdentity"]["canonicalKey"] = "".into();
    assert!(serde_json::from_value::<goat2_contracts::Project>(value).is_err());
    let mut value = projects["projects"][0].clone();
    value["repositoryIdentity"] = serde_json::Value::Null;
    let project: goat2_contracts::Project = serde_json::from_value(value).unwrap();
    assert_eq!(
        super::commands::forge_repository_identity(&project)
            .unwrap_err()
            .message,
        "connect this project to its repository"
    );
}

#[tokio::test]
async fn production_subscription_refuses_without_calling_an_uninjected_backend() {
    use crate::engine::fake::{FakeEngine, FakeScript};
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
    let backend = Arc::new(Backend::default());
    let _uninjected = ForgeService::new(backend.clone());
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let listener = crate::ws::test_listener();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, crate::ws::router(Arc::new(host)))
            .await
            .unwrap()
    });
    let (mut socket, _) =
        tokio_tungstenite::connect_async(format!("ws://{address}/ws?token=token"))
            .await
            .unwrap();
    socket
        .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({"type":"subscribe_pull_request", "subId":"s", "threadId":"t",
            "pullRequest":{"host":"github.com", "repository":"goat-si/goat", "number":1}})
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let reply: serde_json::Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
    assert_eq!(reply["type"], "error");
    assert_eq!(reply["subId"], "s");
    assert_eq!(reply["code"], "not_available");
    assert_eq!(reply["message"], "pull requests are not available yet");
    assert_eq!(backend.0.load(Ordering::SeqCst), 0);
    socket.close(None).await.unwrap();
    server.abort();
}
