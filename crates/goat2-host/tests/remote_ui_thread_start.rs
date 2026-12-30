//! Remote UI thread starts and project operations over the real Pen 2 peer routers.

#[path = "support/attachment_peers.rs"]
pub mod attachment_peers;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use attachment_peers::{Loopback, Node, Profile, legacy_peer, open_node, peer, test_model};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{ClientFrame, MachineRef, ProviderInteractionMode, RuntimeMode, ThreadKind};
use goat2_host::api::WsHost;
use goat2_host::core::Host;
use goat2_host::mcp::remote_dispatch::{
    OpenedPeerStream, PeerDialer, PeerRpcBody, PeerRpcRequest, RemoteDialError, UiListRefsRequest,
    handle_peer_rpc, handle_peer_rpc_with_access,
};
use goat2_host::ws::peer::peer_io;

const LEGACY_START_CAPS: &[&str] = &["remote_dispatch/1", "ui_start_thread/1"];

struct PausedDialer {
    inner: Arc<Loopback>,
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[async_trait]
impl PeerDialer for PausedDialer {
    fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
        self.inner.resolve_ui_device(device_id)
    }
    async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
        self.started.notify_one();
        self.release.notified().await;
        self.inner.open_rpc_stream(host).await
    }
}

async fn make_peer(node_id: &str, members: &[&str]) -> Node {
    open_node(
        tempfile::tempdir().unwrap(),
        node_id,
        members,
        Profile::Ui {
            publish_machine: true,
        },
    )
    .await
}

async fn unpublished_peer() -> Node {
    open_node(
        tempfile::tempdir().unwrap(),
        "unused",
        &[],
        Profile::Ui {
            publish_machine: false,
        },
    )
    .await
}

async fn peers() -> (Node, Node) {
    let a = make_peer("peer-a", &["peer-b"]).await;
    let b = make_peer("peer-b", &["peer-a"]).await;
    (a, b)
}

fn ui_dialer() -> Arc<Loopback> {
    Loopback::new("peer-a", "peer-b", attachment_peers::Route::UiStart)
}

fn connect(a: &Node, b: &Node) -> Arc<Loopback> {
    let dialer = ui_dialer();
    dialer.register(b);
    a.host.set_peer_dialer(dialer.clone());
    dialer
}

#[tokio::test]
async fn remote_ui_start_creates_thread_on_peer() {
    let (peer_a, peer_b) = peers().await;
    let before = peer_b.host.store().cards().len();
    connect(&peer_a, &peer_b);
    let result = peer_a
        .host
        .command(start("peer-b", "ui-start", "hello"))
        .await
        .expect("remote start succeeds");
    let id = result.thread_id.expect("thread id");
    let card = peer_b.host.store().card(&id).unwrap();
    assert!(card.launched_by.is_none());
    assert_eq!(peer_b.host.store().cards().len(), before + 1);
    let lines = peer_b.host.store().read_after(&id, 0).unwrap();
    let input = lines
        .iter()
        .find_map(|line| match &line.event {
            goat2_contracts::LogEvent::InputAccepted(input) => Some(input),
            _ => None,
        })
        .expect("first input recorded");
    assert_eq!(input.from, goat2_contracts::InputSource::User);
    assert_eq!(input.text, "hello");
    assert!(input.created_by.is_none());
    assert!(input.sender_thread_id.is_none());
    assert!(input.creation_source.is_none());
    assert_eq!(input.client_request_id, "peer-a:ui:ui-start");
}

#[tokio::test]
async fn remote_start_in_a_project_the_peer_lost_names_the_machine() {
    let (peer_a, peer_b) = peers().await;
    connect(&peer_a, &peer_b);
    let mut frame = start("peer-b", "lost-project", "hello");
    if let ClientFrame::StartThread { project_id, .. } = &mut frame {
        *project_id = Some(serde_json::from_value(serde_json::json!("project-gone")).unwrap());
    }
    let error = peer_a.host.command(frame).await.unwrap_err();
    assert_eq!(error.reason, "project_not_found");
    assert!(
        error.message.contains("no longer has that project"),
        "{}",
        error.message
    );
    assert!(!error.message.contains("project-gone"), "{}", error.message);
}

#[tokio::test]
async fn remote_ui_plan_is_preserved_and_unsupported_provider_is_refused() {
    use goat2_contracts::{
        ProviderProbeResult, ServerProviderAuth, ServerProviderAuthStatus, ServerProviderState,
    };
    let (a, b) = peers().await;
    b.fake.set_supports_plan_mode(true);
    b.fake.set_probe(Ok(ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: Some("1.0.0".into()),
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Ready,
        auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
        provider_sources: None,
        models: vec![],
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: "2026-12-01T00:00:00Z".into(),
        message: None,
    }));
    b.host
        .command(ClientFrame::RefreshProviders {
            req_id: "probe".into(),
            client_request_id: "probe-plan-ui".into(),
            instance_id: None,
            refresh_models: Some(true),
            cwd: None,
            machine: None,
        })
        .await
        .unwrap();
    connect(&a, &b);
    let request = plan_start("plan-ui");
    let id = a.host.command(request).await.unwrap().thread_id.unwrap();
    assert_eq!(
        b.host.store().card(&id).unwrap().engine.interaction_mode,
        Some(ProviderInteractionMode::Plan)
    );
    b.fake.set_supports_plan_mode(false);
    let request = plan_start("unsupported-plan-ui");
    let err = a.host.command(request).await.unwrap_err();
    assert_eq!(err.reason, "not_allowed");
    assert!(!err.message.is_empty());
}

#[tokio::test]
async fn remote_ui_plan_refuses_peer_without_ui_interaction_capability() {
    let a = make_peer("peer-a", &[]).await;
    let sent = legacy_peer(&a.host, Some("old"), LEGACY_START_CAPS);
    let request = plan_start("legacy-plan");
    let err = a.host.command(request).await.unwrap_err();
    assert_eq!(err.reason, "not_allowed");
    assert!(err.message.contains("interaction mode"));
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));
}

/// A legacy Plan option with no interactionMode still needs a peer that keeps the mode on a start.
#[tokio::test]
async fn remote_ui_legacy_plan_option_refuses_peer_without_ui_interaction_capability() {
    let a = make_peer("peer-a", &[]).await;
    let sent = legacy_peer(&a.host, Some("old"), LEGACY_START_CAPS);
    let mut request = start("peer-b", "legacy-plan-option", "hello");
    if let ClientFrame::StartThread {
        model_selection: Some(selection),
        ..
    } = &mut request
    {
        selection.options = Some(vec![goat2_contracts::ProviderOptionSelection {
            id: "mode".into(),
            value: goat2_contracts::ProviderOptionSelectionValue::Text("plan-mode".into()),
        }]);
    }
    let err = a.host.command(request).await.unwrap_err();
    assert_eq!(err.reason, "not_allowed");
    assert!(err.message.contains("interaction mode"), "{}", err.message);
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));
}

fn start(target: &str, key: &str, text: &str) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        attachments: None,
        context_records: None,
        machine: Some(MachineRef {
            node_id: target.into(),
            name: target.into(),
        }),
        req_id: "request".into(),
        client_request_id: key.into(),
        kind: ThreadKind::User,
        title: None,
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(test_model()),
        runtime_mode: Some(RuntimeMode::FullAccess),
        cwd: None,
        text: Some(text.into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
    }
}

fn plan_start(key: &str) -> ClientFrame {
    let mut request = start("peer-b", key, "hello");
    if let ClientFrame::StartThread {
        interaction_mode, ..
    } = &mut request
    {
        *interaction_mode = Some(ProviderInteractionMode::Plan);
    }
    request
}

fn options(target: &str) -> ClientFrame {
    ClientFrame::GetMachineNewThreadOptions {
        req_id: "request".into(),
        client_request_id: format!("options-{target}"),
        machine: MachineRef {
            node_id: target.into(),
            name: format!("Machine {target}"),
        },
    }
}

#[tokio::test]
async fn remote_options_return_peer_projects_and_enabled_providers() {
    let (a, b) = peers().await;
    connect(&a, &b);
    assert!(
        a.host
            .command(options("peer-b"))
            .await
            .unwrap()
            .machine_new_thread_options
            .unwrap()
            .projects
            .is_empty()
    );
    let repo = b.dir.path().join("repo");
    let plain = b.dir.path().join("plain");
    std::fs::create_dir(&repo).unwrap();
    std::fs::create_dir(&plain).unwrap();
    assert!(
        goat2_host_testkit::git()
            .arg("init")
            .arg("-q")
            .arg(&repo)
            .status()
            .unwrap()
            .success()
    );
    let mut ids = Vec::new();
    for (title, path) in [("repo", &repo), ("plain", &plain)] {
        let value = b
            .host
            .command(ClientFrame::CreateProject {
                req_id: title.into(),
                client_request_id: title.into(),
                title: goat2_contracts::ProjectText::parse(title).unwrap(),
                workspace_root: Some(
                    goat2_contracts::ProjectText::parse(&path.to_string_lossy()).unwrap(),
                ),
                create_workspace_root_if_missing: None,
                default_model_selection: None,
                scripts: None,
                machine: None,
            })
            .await
            .unwrap();
        ids.push(value.project_created.unwrap().project.id);
    }
    let result = a.host.command(options("peer-b")).await.expect("options");
    let actual = result.machine_new_thread_options.expect("options value");
    assert_eq!(serde_json::to_value(&actual).unwrap()["prTemplates"], true);
    assert_eq!(
        serde_json::to_value(&actual).unwrap()["repositoryParent"],
        true
    );
    assert_eq!(serde_json::to_value(&actual).unwrap()["createPrFork"], true);
    assert_eq!(
        actual.projects,
        b.host.watch_projects().unwrap().borrow().clone()
    );
    assert_eq!(actual.worktree_project_ids, vec![ids[0].clone()]);
    let expected = b
        .host
        .watch_providers()
        .borrow()
        .clone()
        .expect("providers loaded");
    assert_eq!(
        actual.providers,
        expected
            .into_iter()
            .filter(|p| p.enabled)
            .collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn remote_options_refuse_unknown_device_and_older_peer() {
    let a = make_peer("peer-a", &[]).await;
    a.host.set_peer_dialer(ui_dialer());
    let err = a.host.command(options("missing")).await.unwrap_err();
    assert_eq!(err.reason, "not_available");
    assert!(err.message.contains("Machine missing"));
    let sent = legacy_peer(&a.host, Some("old"), &["remote_dispatch/1"]);
    let err = a.host.command(options("peer-b")).await.unwrap_err();
    assert_eq!(err.reason, "not_available");
    assert!(err.message.contains("Machine peer-b") && err.message.contains("older"));
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn retry_reuses_thread_and_rejects_changed_payload() {
    let (a, b) = peers().await;
    let before = b.host.store().cards().len();
    connect(&a, &b);
    let first = a
        .host
        .command(start("peer-b", "same", "hello"))
        .await
        .unwrap();
    let second = a
        .host
        .command(start("peer-b", "same", "hello"))
        .await
        .unwrap();
    assert_eq!(first.thread_id, second.thread_id);
    assert_eq!(b.host.store().cards().len(), before + 1);
    let err = a
        .host
        .command(start("peer-b", "same", "different"))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "idempotency_conflict");
}

#[tokio::test]
async fn retry_from_new_origin_replays_receiver_receipt() {
    let (a, b) = peers().await;
    let before = b.host.store().cards().len();
    let dialer = connect(&a, &b);
    let first = a
        .host
        .command(start("peer-b", "receipt", "hello"))
        .await
        .unwrap();
    let restarted = make_peer("peer-a", &["peer-b"]).await;
    restarted.host.set_peer_dialer(dialer);
    let second = restarted
        .host
        .command(start("peer-b", "receipt", "hello"))
        .await
        .unwrap();
    assert_eq!(first.thread_id, second.thread_id);
    assert_eq!(b.host.store().cards().len(), before + 1);
    let err = restarted
        .host
        .command(start("peer-b", "receipt", "changed"))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "idempotency_conflict");
}

#[tokio::test]
async fn local_target_uses_local_start() {
    let a = make_peer("peer-a", &[]).await;
    let value = a
        .host
        .command(start("peer-a", "local", "hello"))
        .await
        .unwrap();
    assert!(a.host.store().card(&value.thread_id.unwrap()).is_some());
}

#[tokio::test]
async fn local_target_uses_persisted_identity_before_machine_publication() {
    let a = unpublished_peer().await;
    let id =
        std::fs::read_to_string(a.dir.path().join(goat2_fleet::identity::DEVICE_ID_FILE)).unwrap();
    let id = id.trim();
    let value = a
        .host
        .command(start(id, "local-startup", "hello"))
        .await
        .unwrap();
    assert!(a.host.store().card(&value.thread_id.unwrap()).is_some());
}

#[tokio::test]
async fn offline_and_wrong_device_fail_before_launch() {
    let a = make_peer("peer-a", &["peer-b"]).await;
    let b = make_peer("wrong-device", &["peer-a"]).await;
    connect(&a, &b);
    assert_eq!(
        a.host
            .command(start("missing", "missing", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    assert_eq!(
        a.host
            .command(start("peer-b", "mismatch", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
}

#[tokio::test]
async fn unsupported_options_fail_before_dial() {
    let a = make_peer("peer-a", &[]).await;
    let mut frame = start("peer-b", "unsupported", "hello");
    if let ClientFrame::StartThread { kind, .. } = &mut frame {
        *kind = ThreadKind::Worker;
    }
    assert_eq!(
        a.host.command(frame).await.unwrap_err().reason,
        "invalid_request"
    );
}

#[tokio::test]
async fn legacy_peer_is_refused_before_operation_is_sent() {
    let a = make_peer("peer-a", &[]).await;
    let sent = legacy_peer(&a.host, Some("old"), &["remote_dispatch/1"]);
    assert_eq!(
        a.host
            .command(start("peer-b", "legacy", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
async fn receiver_cordon_refuses_and_retry_succeeds_after_uncordon() {
    let (a, b) = peers().await;
    goat2_host::control::machine::cordon_machine(&b.host, "peer-b");
    connect(&a, &b);
    assert_eq!(
        a.host
            .command(start("peer-b", "cordon", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    goat2_host::control::machine::uncordon_machine(&b.host, "peer-b");
    assert!(
        a.host
            .command(start("peer-b", "cordon", "hello"))
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn failed_reservation_persistence_refuses_without_starting() {
    let (a, b) = peers().await;
    std::fs::write(b.dir.path().join("remote-dispatch"), b"not a directory").unwrap();
    connect(&a, &b);
    assert_eq!(
        a.host
            .command(start("peer-b", "storage", "hello"))
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
}

#[tokio::test]
async fn remote_dial_does_not_hold_command_lock_and_cancel_retry_recontacts() {
    let (a, b) = peers().await;
    let inner = ui_dialer();
    inner.register(&b);
    let dialer = Arc::new(PausedDialer {
        inner: inner.clone(),
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    a.host.set_peer_dialer(dialer.clone());
    let host = a.host.clone();
    let task = tokio::spawn(async move { host.command(start("peer-b", "paused", "hello")).await });
    tokio::time::timeout(Duration::from_secs(5), dialer.started.notified())
        .await
        .unwrap();
    let local = tokio::time::timeout(
        Duration::from_secs(5),
        a.host.command(start("peer-a", "other", "local")),
    )
    .await
    .unwrap();
    assert!(local.is_ok());
    task.abort();
    let _ = task.await;
    let changed = a
        .host
        .command(start("peer-b", "paused", "changed"))
        .await
        .unwrap_err();
    assert_eq!(changed.reason, "idempotency_conflict");
    a.host.set_peer_dialer(inner);
    assert!(
        a.host
            .command(start("peer-b", "paused", "hello"))
            .await
            .is_ok()
    );
}

fn init_test_repo(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    let run = |args: &[&str]| {
        let status = goat2_host_testkit::git()
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", dir.join(".no-global"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env_remove("GIT_DIR")
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    run(&["init", "-q", "-b", "main"]);
    run(&[
        "-c",
        "user.name=T",
        "-c",
        "user.email=t@goat.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-q",
        "-m",
        "init",
    ]);
    // Set up origin refs + origin/HEAD -> main, then check out a feature branch so default != current.
    run(&[
        "remote",
        "add",
        "origin",
        "https://example.invalid/repo.git",
    ]);
    run(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    run(&["update-ref", "refs/remotes/origin/release/v2", "HEAD"]);
    run(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    run(&["checkout", "-q", "-b", "feature/remote-ui"]);
}

async fn bind_ws(host: Host) -> (String, tokio::task::JoinHandle<()>) {
    let app = goat2_host::ws::router(Arc::new(host));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (
        format!("ws://127.0.0.1:{}/ws?token=ui-token", addr.port()),
        server,
    )
}

async fn send_and_read_ws(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    frame: serde_json::Value,
) -> serde_json::Value {
    let expected_req_id = frame["reqId"].as_str().map(str::to_owned);
    ws.send(tokio_tungstenite::tungstenite::Message::Text(
        frame.to_string().into(),
    ))
    .await
    .unwrap();
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            if (value["type"] == "command_result" || value["type"] == "error")
                && (expected_req_id.is_none()
                    || value["reqId"].as_str() == expected_req_id.as_deref())
            {
                return value;
            }
        }
    }
}

#[tokio::test]
async fn remote_list_refs_over_ws_and_two_hosts_returns_peer_branches() {
    let (a, b) = peers().await;
    let dialer = connect(&a, &b);

    let remote_repo = b.dir.path().join("remote-repo");
    init_test_repo(&remote_repo);
    let remote_plain = b.dir.path().join("plain");
    std::fs::create_dir(&remote_plain).unwrap();
    for (title, path) in [
        ("remote-repo", &remote_repo),
        ("remote-plain", &remote_plain),
    ] {
        b.host
            .command(ClientFrame::CreateProject {
                req_id: format!("reg-{title}"),
                client_request_id: format!("reg-{title}"),
                title: goat2_contracts::ProjectText::parse(title).unwrap(),
                workspace_root: Some(
                    goat2_contracts::ProjectText::parse(&path.to_string_lossy()).unwrap(),
                ),
                create_workspace_root_if_missing: None,
                default_model_selection: None,
                scripts: None,
                machine: None,
            })
            .await
            .unwrap();
    }
    let local_repo = a.dir.path().join("local-repo");
    init_test_repo(&local_repo);

    let (ws_url, _ws_server) = bind_ws(a.host.clone()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();

    let cwd = remote_repo.to_string_lossy().into_owned();
    let list_refs = |suffix: &str, cwd: &str| {
        serde_json::json!({
            "type": "list_refs",
            "reqId": format!("r{suffix}"),
            "clientRequestId": format!("c{suffix}"),
            "cwd": cwd,
            "machine": on_studio(),
        })
    };
    let reply = send_and_read_ws(&mut ws, list_refs("1", &cwd)).await;
    assert_eq!(reply["ok"], true, "{reply}");
    assert_eq!(dialer.dialed_hosts(), vec!["peer-b"]);
    let list = &reply["value"]["listRefs"];
    assert_eq!(list["isRepo"], true);
    assert_eq!(list["hasPrimaryRemote"], true);
    let refs = list["refs"].as_array().unwrap();
    assert!(
        refs.iter()
            .any(|r| r["name"] == "main" && r["isDefault"] == true && r["current"] == false),
        "expected default branch main: {refs:?}"
    );
    assert!(
        refs.iter()
            .any(|r| r["name"] == "feature/remote-ui" && r["current"] == true),
        "expected current branch feature/remote-ui: {refs:?}"
    );
    assert!(
        refs.iter()
            .any(|r| r["name"] == "origin/release/v2" && r["isRemote"] == true),
        "expected remote ref origin/release/v2: {refs:?}"
    );

    let page = |suffix: &str| {
        let mut request = list_refs(suffix, &cwd);
        request["limit"] = 1.into();
        request["includeMatchingRemoteRefs"] = true.into();
        request
    };
    let page1 = send_and_read_ws(&mut ws, page("2a")).await;
    assert_eq!(page1["ok"], true, "{page1}");
    let next_cursor = page1["value"]["listRefs"]["nextCursor"]
        .as_u64()
        .expect("nextCursor");
    assert_eq!(next_cursor, 1);
    let mut next = page("2b");
    next["cursor"] = next_cursor.into();
    let page2 = send_and_read_ws(&mut ws, next).await;
    assert_eq!(page2["ok"], true, "{page2}");
    assert_ne!(
        page1["value"]["listRefs"]["refs"][0]["name"],
        page2["value"]["listRefs"]["refs"][0]["name"]
    );
    let mut filtered = list_refs("2c", &cwd);
    filtered["query"] = "release".into();
    filtered["refKind"] = "remote".into();
    filtered["limit"] = 1.into();
    let remote_only = send_and_read_ws(&mut ws, filtered).await;
    assert_eq!(remote_only["ok"], true, "{remote_only}");
    assert_eq!(
        remote_only["value"]["listRefs"]["refs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["origin/release/v2"]
    );

    let non_repo = send_and_read_ws(&mut ws, list_refs("3", &remote_plain.to_string_lossy())).await;
    assert_eq!(non_repo["ok"], true, "{non_repo}");
    assert_eq!(non_repo["value"]["listRefs"]["isRepo"], false);
    assert!(
        non_repo["value"]["listRefs"]["refs"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let rel = send_and_read_ws(&mut ws, list_refs("4", "relative/repo")).await;
    assert_eq!(rel["ok"], false, "{rel}");
    assert_eq!(rel["error"]["reason"], "invalid_request");

    // Machine ref naming this local host resolves locally without dialing a peer.
    let dials_before_local = dialer.dialed_hosts().len();
    let local_reply = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "list_refs",
            "reqId": "r5",
            "clientRequestId": "c5",
            "cwd": local_repo.to_string_lossy(),
            "machine": {"nodeId": "peer-a", "name": "Local"}
        }),
    )
    .await;
    assert_eq!(local_reply["ok"], true, "{local_reply}");
    assert_eq!(dialer.dialed_hosts().len(), dials_before_local);
    assert_eq!(local_reply["value"]["listRefs"]["isRepo"], true);
    assert!(
        local_reply["value"]["listRefs"]["refs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["name"] == "main" && r["isDefault"] == true)
    );
}

#[tokio::test]
async fn remote_list_refs_refuses_unknown_mismatch_legacy_no_dialer_and_unauthorized_peer() {
    let studio = |id: &str| MachineRef {
        node_id: id.into(),
        name: "Studio".into(),
    };
    let req = || goat2_host::vcs_refs::ListRefsRequest {
        cwd: "/remote/repo".into(),
        ..Default::default()
    };
    let solo = unpublished_peer().await;
    let no_dialer_err = solo
        .host
        .remote_list_refs(&studio("peer-b"), req())
        .await
        .unwrap_err();
    assert_eq!(no_dialer_err.reason, "not_available");
    assert!(no_dialer_err.retryable);

    // Self-routing via persisted environment-id before set_machine works locally with no dialer.
    let solo_repo = solo.dir.path().join("solo-repo");
    init_test_repo(&solo_repo);
    let persisted_id =
        std::fs::read_to_string(solo.dir.path().join(goat2_fleet::identity::DEVICE_ID_FILE))
            .unwrap();
    let self_ok = solo
        .host
        .remote_list_refs(
            &MachineRef {
                node_id: persisted_id.trim().to_owned(),
                name: "Local".into(),
            },
            goat2_host::vcs_refs::ListRefsRequest {
                cwd: solo_repo.to_string_lossy().into_owned(),
                ..Default::default()
            },
        )
        .await
        .expect("persisted self id resolves locally");
    assert!(self_ok.is_repo);

    // The receiver does not list the caller as a member.
    let a = make_peer("peer-a", &["peer-b"]).await;
    let strict_b = make_peer("peer-b", &[]).await;
    connect(&a, &strict_b);
    let unauth_err = a
        .host
        .remote_list_refs(&studio("peer-b"), req())
        .await
        .unwrap_err();
    assert_eq!(unauth_err.reason, "not_available");

    // Unknown device and identity mismatch.
    let wrong = make_peer("wrong-device", &["peer-a"]).await;
    connect(&a, &wrong);

    let missing_err = a
        .host
        .remote_list_refs(&studio("missing"), req())
        .await
        .unwrap_err();
    assert_eq!(missing_err.reason, "not_available");
    assert!(missing_err.retryable);
    assert!(
        missing_err.message.contains("Studio"),
        "{}",
        missing_err.message
    );

    let mismatch_err = a
        .host
        .remote_list_refs(&studio("peer-b"), req())
        .await
        .unwrap_err();
    assert_eq!(mismatch_err.reason, "not_available");
    assert!(!mismatch_err.retryable);
    assert!(
        mismatch_err.message.contains("identity"),
        "{}",
        mismatch_err.message
    );

    // A peer missing ui_list_refs/1 must receive no RPC.
    let sent = legacy_peer(&a.host, Some("old"), &["remote_dispatch/1"]);
    let legacy_err = a
        .host
        .remote_list_refs(&studio("peer-b"), req())
        .await
        .unwrap_err();
    assert_eq!(legacy_err.reason, "not_available");
    assert!(
        legacy_err.message.contains("Studio") && legacy_err.message.contains("older"),
        "{}",
        legacy_err.message
    );
    assert!(!legacy_err.retryable);
    assert!(!sent.load(std::sync::atomic::Ordering::SeqCst));

    // Check denied access separately from invalid parameters on an authorized stream.
    let caller = peer("peer-a");
    let list_refs = || UiListRefsRequest {
        cwd: "/remote/repo".into(),
        query: None,
        cursor: None,
        include_matching_remote_refs: false,
        ref_kind: None,
        limit: None,
    };
    let rpc = |id: &str, request| PeerRpcRequest::new(id, PeerRpcBody::UiListRefs { request });
    let no_access_resp =
        handle_peer_rpc(&wrong.host, &caller, rpc("no-access-req", list_refs())).await;
    assert!(!no_access_resp.ok);
    assert_eq!(no_access_resp.error.unwrap().reason, "not_allowed");

    for bad in [
        UiListRefsRequest {
            cwd: "   ".into(),
            ..list_refs()
        },
        UiListRefsRequest {
            limit: Some(0),
            ..list_refs()
        },
        UiListRefsRequest {
            limit: Some(201),
            ..list_refs()
        },
        UiListRefsRequest {
            query: Some("  ".into()),
            ..list_refs()
        },
        UiListRefsRequest {
            query: Some("a".repeat(257)),
            ..list_refs()
        },
    ] {
        let resp = handle_peer_rpc_with_access(
            &wrong.host,
            &caller,
            rpc("bad-req", bad),
            Some(&wrong.access),
        )
        .await;
        assert!(!resp.ok);
        assert_eq!(resp.error.unwrap().reason, "invalid_request");
    }
}

fn local_parent(key: &str) -> ClientFrame {
    let mut frame = start("peer-b", key, "parent question");
    if let ClientFrame::StartThread { machine, .. } = &mut frame {
        *machine = None;
    }
    frame
}

fn side_chat(key: &str, parent: &goat2_contracts::ThreadId, title: &str) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        interaction_mode: None,
        attachments: None,
        context_records: None,
        machine: Some(MachineRef {
            node_id: "peer-b".into(),
            name: "peer-b".into(),
        }),
        req_id: "request".into(),
        client_request_id: key.into(),
        kind: ThreadKind::User,
        title: Some(title.into()),
        bot_id: None,
        parent: None,
        side_chat_of: Some(parent.clone()),
        model_selection: None,
        runtime_mode: None,
        cwd: None,
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    }
}

/// A restarted origin replays a peer-scoped side chat receipt. The owner stays running.
#[tokio::test]
async fn a_remote_side_chat_start_replays_from_a_persisted_peer_scoped_receipt() {
    let (a, b) = peers().await;
    let parent = b
        .host
        .command(local_parent("parent"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let dialer = connect(&a, &b);
    let first = a
        .host
        .command(side_chat("side", &parent, "Side 1"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(
        b.host.store().card(&first).unwrap().side_chat_of.as_ref(),
        Some(&parent)
    );
    let cards = b.host.store().cards().len();
    // The reply was lost: the same key again is the same side chat.
    let again = a
        .host
        .command(side_chat("side", &parent, "Side 1"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(again, first);
    let err = a
        .host
        .command(side_chat("side", &parent, "Side 2"))
        .await
        .unwrap_err();
    assert_eq!(err.reason, "idempotency_conflict");
    // A local start on the owner with the same client key is its own request (no replay of A's).
    let local = b
        .host
        .command(local_parent("side"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_ne!(local, first);
    let cards = cards + 1;
    // The origin restarted.
    let restarted_a = make_peer("peer-a", &["peer-b"]).await;
    restarted_a.host.set_peer_dialer(dialer.clone());
    let replay = restarted_a
        .host
        .command(side_chat("side", &parent, "Side 1"))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(replay, first);
    // The owner keeps the outcome in its persisted UI start receipts (the store a launch from
    // another machine uses), under a key scoped to the sender.
    let receipts = std::fs::read_to_string(b.dir.path().join("remote-dispatch").join("state.json"))
        .unwrap_or_default();
    assert!(
        receipts.contains("peer-a:ui-side:side"),
        "persisted receipt: {receipts}"
    );
    assert_eq!(b.host.store().cards().len(), cards, "no second side chat");
}

/// GOAT 1 #3148 (P1-03.4): a phone's start of a thread on another machine, with its first message, is checked when the
/// frame arrives and sent after the dial. A phone whose access ended meanwhile creates nothing there.
#[tokio::test]
async fn a_remote_start_from_a_caller_whose_authority_ended_creates_nothing() {
    use goat2_host_mesh::caller_authority::CallerAuthority;
    let (peer_a, peer_b) = peers().await;
    let before = peer_b.host.store().cards().len();
    connect(&peer_a, &peer_b);
    let refused = CallerAuthority::new(|| false)
        .scope(
            peer_a
                .host
                .command(start("peer-b", "ui-start-revoked", "from a removed phone")),
        )
        .await
        .expect_err("refused");
    assert_eq!(refused.reason, "not_allowed", "{refused:?}");
    assert_eq!(peer_b.host.store().cards().len(), before);
    // Still allowed: the start goes through.
    CallerAuthority::new(|| true)
        .scope(
            peer_a
                .host
                .command(start("peer-b", "ui-start-allowed", "from a listed phone")),
        )
        .await
        .expect("allowed start");
    assert_eq!(peer_b.host.store().cards().len(), before + 1);
}

fn on_studio() -> serde_json::Value {
    serde_json::json!({"nodeId": "peer-b", "name": "Studio"})
}

#[tokio::test]
async fn remote_add_project_browses_opens_and_creates_on_the_chosen_machine() {
    let (a, b) = peers().await;
    let _dialer = connect(&a, &b);

    // The person's host tells its UI that peer-b takes Add project, from peer-b's own hello.
    let options = a.host.command(options("peer-b")).await.unwrap();
    assert!(options.machine_new_thread_options.unwrap().add_project);

    let existing = b.dir.path().join("existing-app");
    std::fs::create_dir(&existing).unwrap();
    let local_before = a.host.watch_projects().unwrap().borrow().len();
    let (ws_url, _ws_server) = bind_ws(a.host.clone()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();

    // Browse lists peer-b's folders (this machine's UI socket routes it before the local browse).
    let browse = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "browse_directory", "reqId": "rb", "clientRequestId": "cb",
            "partialPath": format!("{}/", b.dir.path().display()), "machine": on_studio()
        }),
    )
    .await;
    assert_eq!(browse["ok"], true, "{browse}");
    let names: Vec<&str> = browse["value"]["directoryBrowse"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["name"].as_str())
        .collect();
    assert!(names.contains(&"existing-app"), "{browse}");

    // Opening a folder there makes peer-b's project, never one here.
    let opened = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "open_project_folder", "reqId": "ro", "clientRequestId": "co",
            "workspaceRoot": existing.to_string_lossy(), "machine": on_studio()
        }),
    )
    .await;
    assert_eq!(opened["ok"], true, "{opened}");
    assert_eq!(opened["value"]["projectOpened"]["created"], true);
    let opened_id = opened["value"]["projectOpened"]["project"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        b.host
            .watch_projects()
            .unwrap()
            .borrow()
            .iter()
            .any(|p| p.id.as_str() == opened_id)
    );

    // A new folder (Create & Add) is made on peer-b, through the command path too.
    let fresh = b.dir.path().join("fresh-app");
    let created = a
        .host
        .command(ClientFrame::CreateProject {
            req_id: "rc".into(),
            client_request_id: "cc".into(),
            title: goat2_contracts::ProjectText::parse("fresh-app").unwrap(),
            workspace_root: Some(
                goat2_contracts::ProjectText::parse(&fresh.to_string_lossy()).unwrap(),
            ),
            create_workspace_root_if_missing: Some(true),
            default_model_selection: None,
            scripts: None,
            machine: Some(MachineRef {
                node_id: "peer-b".into(),
                name: "Studio".into(),
            }),
        })
        .await
        .expect("create on peer-b");
    let created = created.project_created.expect("projectCreated");
    assert!(fresh.is_dir(), "the folder is made on peer-b");
    assert!(
        b.host
            .watch_projects()
            .unwrap()
            .borrow()
            .iter()
            .any(|p| p.id == created.project.id)
    );
    assert_eq!(
        a.host.watch_projects().unwrap().borrow().len(),
        local_before
    );
}

#[tokio::test]
async fn remote_add_project_is_refused_in_place_for_an_older_machine_before_anything_is_sent() {
    let a = make_peer("peer-a", &[]).await;
    let sent = legacy_peer(&a.host, Some("old"), LEGACY_START_CAPS);
    let err = a
        .host
        .command(ClientFrame::OpenProjectFolder {
            req_id: "r".into(),
            client_request_id: "c".into(),
            workspace_root: goat2_contracts::ProjectText::parse("/srv/app").unwrap(),
            machine: Some(MachineRef {
                node_id: "peer-b".into(),
                name: "Studio".into(),
            }),
        })
        .await
        .unwrap_err();
    assert_eq!(err.reason, "remote_outdated", "{err:?}");
    assert!(
        err.message.contains("Studio") && err.message.contains("update it from Fleet"),
        "{}",
        err.message
    );
    assert!(
        !sent.load(std::sync::atomic::Ordering::SeqCst),
        "nothing reaches an older machine"
    );
    assert!(
        a.host.watch_projects().unwrap().borrow().is_empty(),
        "nothing is added here instead"
    );
}

/// Add project's New folder on another machine: the UI socket sends it to peer-b, which makes the folder in the
/// folder being browsed there (never here) and answers its full path; a taken name is refused there.
#[tokio::test]
async fn remote_add_project_new_folder_is_made_on_the_chosen_machine() {
    let (a, b) = peers().await;
    let _dialer = connect(&a, &b);
    let browsed = tempfile::tempdir().unwrap();
    let parent = std::fs::canonicalize(browsed.path()).unwrap();
    let (ws_url, _ws_server) = bind_ws(a.host.clone()).await;
    let (mut ws, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
    let frame = |req: &str, key: &str, name: &str| {
        serde_json::json!({
            "type": "create_directory", "reqId": req, "clientRequestId": key,
            "parentPath": format!("{}/", parent.display()), "name": name, "machine": on_studio()
        })
    };
    let made = send_and_read_ws(&mut ws, frame("rn", "cn", "fresh-app")).await;
    assert_eq!(made["ok"], true, "{made}");
    assert_eq!(made["value"]["directoryCreated"]["name"], "fresh-app");
    assert_eq!(
        made["value"]["directoryCreated"]["fullPath"],
        parent.join("fresh-app").to_string_lossy().as_ref()
    );
    assert!(parent.join("fresh-app").is_dir());
    let taken = send_and_read_ws(&mut ws, frame("rt", "ct", "fresh-app")).await;
    assert_eq!(taken["ok"], false, "{taken}");
    assert_eq!(taken["error"]["reason"], "already_exists", "{taken}");
    // Into peer-b's own data folder: refused there.
    let protected = send_and_read_ws(
        &mut ws,
        serde_json::json!({
            "type": "create_directory", "reqId": "rp", "clientRequestId": "cp",
            "parentPath": b.dir.path().to_string_lossy(), "name": "x", "machine": on_studio()
        }),
    )
    .await;
    assert_eq!(
        protected["error"]["reason"], "protected_location",
        "{protected}"
    );
    assert!(!b.dir.path().join("x").exists());
}

/// P1-5: `UiStartThread`, direct `StartThread`, and `SendMessage` enforce repo-source placement
/// rules and the `remote_dispatch.repo_bootstrap/1` peer capability gate before sending frames or
/// persisting ownership.
#[tokio::test]
async fn ui_start_and_send_message_enforce_repo_source_placement_and_capability_gate() {
    use goat2_contracts::{GithubRepoSlug, HostFrame, MeshHello, WorkspaceStrategy};
    use tokio_tungstenite::tungstenite::Message;

    let a = make_peer("peer-a", &["peer-legacy"]).await;

    // 1. Direct local StartThread combining cwd + githubRepo is refused.
    let mut bad_local = start("peer-a", "bad-local-cwd", "hello");
    if let ClientFrame::StartThread {
        machine,
        cwd,
        workspace_strategy,
        ..
    } = &mut bad_local
    {
        *machine = None;
        *cwd = Some("/tmp".into());
        *workspace_strategy = Some(WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: None,
            submodules: None,
            repo_url: None,
            github_repo: Some(GithubRepoSlug::parse("owner/repo").unwrap()),
        });
    }
    let err = a.host.command(bad_local).await.unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");

    // 2. SendMessage carrying githubRepo is refused.
    let mut ok_local = start("peer-a", "plain-local", "");
    if let ClientFrame::StartThread {
        machine, text, cwd, ..
    } = &mut ok_local
    {
        *machine = None;
        *text = None;
        *cwd = Some(a.dir.path().to_string_lossy().into_owned());
    }
    let tid = a
        .host
        .command(ok_local)
        .await
        .expect("plain local start succeeds")
        .thread_id
        .expect("thread id");
    let send_repo: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "send_input",
        "reqId": "r-send-repo",
        "clientRequestId": "c-send-repo",
        "threadId": tid,
        "text": "hello",
        "mode": "followup",
        "workspaceStrategy": { "type": "worktree", "githubRepo": "owner/repo" }
    }))
    .unwrap();
    let err = a.host.command(send_repo).await.unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");

    // 3. Remote UI start with githubRepo targeting a peer that advertises ui_start/1 but lacks
    //    remote_dispatch.repo_bootstrap/1 is refused BEFORE sending any RPC frame.
    let sent_frame = Arc::new(Mutex::new(false));
    struct LegacyUiPeerDialer {
        sent_frame: Arc<Mutex<bool>>,
    }
    #[async_trait]
    impl PeerDialer for LegacyUiPeerDialer {
        fn resolve_ui_device(&self, device_id: &str) -> Option<String> {
            (device_id == "peer-legacy").then(|| "peer-legacy".to_owned())
        }
        async fn open_rpc_stream(&self, host: &str) -> Result<OpenedPeerStream, RemoteDialError> {
            let (client, server) = tokio::io::duplex(1 << 16);
            let sent = self.sent_frame.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(server).await.unwrap();
                let hello = HostFrame::MeshHello {
                    hello: MeshHello {
                        protocol_version: 1,
                        min_protocol_version: 1,
                        capabilities: vec![
                            goat2_host::ws::peer::MESH_CAP_REMOTE_DISPATCH.into(),
                            goat2_host::ws::peer::MESH_CAP_UI_START_THREAD.into(),
                        ],
                        host_version: "0.0.0-legacy".into(),
                    },
                    machine: serde_json::from_value(serde_json::json!({
                        "nodeId": "peer-legacy",
                        "name": "Legacy UI Peer"
                    }))
                    .unwrap(),
                };
                ws.send(Message::Text(serde_json::to_string(&hello).unwrap().into()))
                    .await
                    .unwrap();
                if let Some(Ok(Message::Text(_))) = ws.next().await {
                    *sent.lock().unwrap() = true;
                }
            });
            Ok(OpenedPeerStream {
                stream: peer_io(Vec::new(), client),
                peer_node_id: "peer-legacy".into(),
                peer_name: host.to_owned(),
                expect_device: Some("peer-legacy".into()),
            })
        }
    }
    a.host.set_peer_dialer(Arc::new(LegacyUiPeerDialer {
        sent_frame: sent_frame.clone(),
    }));
    let mut remote_repo_start = start("peer-legacy", "ui-repo-legacy", "hello");
    if let ClientFrame::StartThread {
        workspace_strategy,
        cwd,
        project_id,
        ..
    } = &mut remote_repo_start
    {
        *cwd = None;
        *project_id = None;
        *workspace_strategy = Some(WorkspaceStrategy::Worktree {
            base_ref: None,
            branch: None,
            start_from_origin: None,
            submodules: None,
            repo_url: None,
            github_repo: Some(GithubRepoSlug::parse("owner/repo").unwrap()),
        });
    }
    let err = a.host.command(remote_repo_start).await.unwrap_err();
    assert_eq!(err.reason, "not_available", "{err:?}");
    assert!(
        err.message.contains("cannot bootstrap repositories"),
        "{}",
        err.message
    );
    assert!(
        !*sent_frame.lock().unwrap(),
        "UiStartThread with repo source must not reach a peer lacking remote_dispatch.repo_bootstrap/1"
    );

    // 4. Remote send_input carrying githubRepo is rejected at origin BEFORE sending any frame (P1-4).
    let remote_send_repo: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "send_input",
        "reqId": "r-remote-send-repo",
        "clientRequestId": "c-remote-send-repo",
        "threadId": "thr_remote_1",
        "machine": { "nodeId": "peer-legacy", "name": "Legacy UI Peer" },
        "text": "hello",
        "mode": "followup",
        "workspaceStrategy": { "type": "worktree", "githubRepo": "owner/repo" }
    }))
    .unwrap();
    let err = a.host.command(remote_send_repo).await.unwrap_err();
    assert_eq!(err.reason, "invalid_request", "{err:?}");
    assert!(
        !*sent_frame.lock().unwrap(),
        "remote send_input with repo source must be refused locally before RPC transmission"
    );
}
