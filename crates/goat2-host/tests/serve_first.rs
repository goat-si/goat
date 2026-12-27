//! P4-B serve-first startup over the real server: `/health` and reads answer without waiting for
//! restart recovery (`ListenerReady`) and report where it is (`startup`); a recovery that fails
//! leaves the listener serving reads while writes stay refused (`OperationalReady` never comes).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use goat2_contracts::{ClientFrame, InputMode};
use goat2_host::api::WsHost;
use goat2_host::config::{EngineChoice, HostConfig};

fn cfg(dir: &std::path::Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: None,
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    }
}

async fn health(port: u16) -> serde_json::Value {
    let url = format!("http://127.0.0.1:{port}/health");
    let response = reqwest::get(url).await.expect("/health answers");
    assert_eq!(response.status(), 200);
    response.json().await.unwrap()
}

/// `/health` once restart recovery ended (the startup barrier opened or failed closed).
async fn health_after_recovery(running: &goat2_host::server::Running) -> serde_json::Value {
    let _ = running.host.scheduler().startup.wait_operational().await;
    health(running.ready.port).await
}

#[tokio::test]
async fn a_healthy_start_reports_operational_on_health() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let body = health_after_recovery(&running).await;
    assert_eq!(body["ok"], true);
    assert_eq!(
        body["startup"],
        serde_json::json!({ "phase": "operational" })
    );
    running.shutdown().await;
}

#[cfg(windows)]
#[tokio::test]
async fn windows_host_reopens_databases_in_long_data_dirs() {
    use std::os::windows::ffi::OsStrExt;

    let dir = tempfile::tempdir().unwrap();
    let root = goat2_engine_api::verbatim::plain_path(dir.path()).join("데이터 [QA]");
    let parent = root.join("a".repeat(112));
    let parent_len = parent.as_os_str().encode_wide().count();
    // At 234 units the root and the card index fit, but the scheduled-task WAL does not.
    for length in [234, 298] {
        let data_dir = parent.join("b".repeat(length - parent_len - 1));
        assert_eq!(data_dir.as_os_str().encode_wide().count(), length);
        let first = goat2_host::server::start(cfg(&data_dir)).await.unwrap();
        let generation = first.ready.generation;
        assert_eq!(
            health_after_recovery(&first).await["startup"]["phase"],
            "operational"
        );
        for filename in ["cards.sqlite", "search.sqlite", "scheduled-tasks.sqlite"] {
            assert!(data_dir.join(filename).is_file(), "missing {filename}");
        }
        first.shutdown().await;

        let second = goat2_host::server::start(cfg(&data_dir)).await.unwrap();
        assert_eq!(
            health_after_recovery(&second).await["startup"]["phase"],
            "operational"
        );
        assert_eq!(second.ready.generation, generation + 1);
        second.shutdown().await;
    }
}

#[cfg(windows)]
#[tokio::test]
async fn windows_service_keeps_its_registered_long_junction_path() {
    use goat2_engine_api::process::scrub_host_runtime_env;
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    use goat2_host::config::HostOwner;
    use goat2_host_service::host_process::service_host;
    use std::os::windows::ffi::OsStrExt;
    use std::time::Duration;

    let dir = tempfile::tempdir().unwrap();
    let root = goat2_engine_api::verbatim::plain_path(dir.path());
    let target = root.join("target");
    let junction = root.join("junction");
    std::fs::create_dir(&target).unwrap();
    let mut command = std::process::Command::new("cmd");
    scrub_host_runtime_env(&mut command);
    let linked = command
        .no_console_window()
        .args(["/D", "/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&target)
        .output()
        .unwrap();
    assert!(linked.status.success(), "mklink /J failed");

    let tail = std::path::PathBuf::from("a".repeat(116)).join("b".repeat(130));
    let registered = junction.join(&tail);
    assert!(registered.as_os_str().encode_wide().count() > 260);
    let mut config = cfg(&registered);
    config.owner = HostOwner::Service;
    let running = goat2_host::server::start(config).await.unwrap();
    assert!(target.join(tail).join("cards.sqlite").is_file());
    let status =
        tokio::task::spawn_blocking(move || service_host(&registered, Duration::from_secs(3)))
            .await
            .unwrap();
    assert_eq!(status["owner"], "service", "{status}");
    assert_eq!(status["running"], true, "{status}");
    running.shutdown().await;
}

/// P4-B (a) and (b): recovery fails (the bot profiles folder is a file, so the main bot cannot be
/// made), yet the server is up: `/health` answers with the failure, the cards read, and a write is
/// refused with the recovery error instead of running before recovery.
#[tokio::test]
async fn a_failed_recovery_keeps_the_listener_serving_reads_and_refusing_writes() {
    let dir = tempfile::tempdir().unwrap();
    // A first start makes the main bot and its thread (its shutdown waits for that recovery).
    let first = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    first.shutdown().await;
    std::fs::remove_dir_all(dir.path().join("bots")).unwrap();
    std::fs::write(dir.path().join("bots"), b"not a folder").unwrap();

    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let body = health_after_recovery(&running).await;
    assert_eq!(body["startup"]["phase"], "failed", "{body}");
    assert_eq!(body["ok"], true, "the listener stays up: {body}");
    let error = body["startup"]["error"].as_str().unwrap().to_owned();
    assert!(error.starts_with("recovery: "), "{error}");

    let cards = WsHost::store(&running.host).cards();
    let card = cards
        .first()
        .expect("the cards read after a failed recovery")
        .clone();
    let refused = running
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r-after-failed-recovery".into(),
            client_request_id: "after-failed-recovery".into(),
            thread_id: card.id.clone(),
            text: "hello".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .expect_err("a write is refused while recovery failed");
    assert_eq!(refused.message, error);
    let lines = WsHost::store(&running.host)
        .read_after(&card.id, 0)
        .unwrap();
    assert!(
        !lines.iter().any(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(i) if i.client_request_id == "after-failed-recovery")),
        "the refused write left nothing in the log"
    );
    running.shutdown().await;
}

/// Agents reach their tools on their own port and nothing else there, so the main port can be closed to them.
#[tokio::test]
async fn the_agent_listener_serves_what_agents_need_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let main = format!("http://127.0.0.1:{}", running.ready.port);
    let agents = running
        .agent_mcp_url()
        .strip_suffix("/mcp")
        .unwrap()
        .to_owned();
    assert_ne!(agents, main);
    let token = running.ui_token.clone();
    let client = reqwest::Client::new();
    let status = async |base: &str, path: &str| {
        let sent = client
            .get(format!("{base}{path}"))
            .bearer_auth(&token)
            .send();
        sent.await.unwrap().status().as_u16()
    };
    for path in ["/mcp", "/mcp/gateway/x", "/api/attachments/upload/x"] {
        assert_eq!(
            status(&agents, path).await,
            status(&main, path).await,
            "{path}"
        );
    }
    // Known there: the upload address only takes PUT and POST.
    assert_eq!(status(&agents, "/api/attachments/upload/x").await, 405);
    assert_ne!(status(&agents, "/mcp").await, 404);
    for path in [
        "/ws",
        "/health",
        "/diagnostics",
        "/help/docs",
        "/api/account/status",
        "/api/connectors/snapshot",
        "/api/fleet/drain-state",
        "/v1/bots/b/messages",
    ] {
        assert_ne!(
            status(&main, path).await,
            404,
            "{path} exists on the main port"
        );
        assert_eq!(status(&agents, path).await, 404, "{path}");
    }
    let from_elsewhere = async |base: &str| {
        let sent = client
            .get(format!("{base}/mcp"))
            .header("host", "evil.example")
            .send();
        sent.await.unwrap().status()
    };
    let refused = from_elsewhere(&agents).await;
    assert!(refused.is_client_error());
    assert_eq!(refused, from_elsewhere(&main).await);
    running.shutdown().await;
    assert!(client.get(format!("{agents}/mcp")).send().await.is_err());
}

/// A program outside GOAT keeps its token where agents can read it.
#[tokio::test]
async fn a_token_of_a_program_outside_does_not_count_on_the_port_for_agents_behind_the_fence() {
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let main = format!("http://127.0.0.1:{}/mcp", running.ready.port);
    let agents = running.agent_mcp_url().to_owned();
    let asked = goat2_host_kit::auth::CreateClientTokenRequest {
        label: "outside".into(),
        mode: Some(goat2_host_kit::auth::ClientTokenMode::FullAccess),
        scopes: None,
        ttl_secs: None,
    };
    let tokens = running.host.secrets_state().client_tokens();
    let token = tokens.create(asked).unwrap().token;
    let client = reqwest::Client::new();
    let status = async |url: &str, token: &str| {
        let sent = client
            .post(url)
            .bearer_auth(token)
            .json(&serde_json::json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/list"
            }));
        sent.send().await.unwrap().status().as_u16()
    };
    {
        let _none = fence_for_this_thread(None);
        assert_ne!(status(&agents, &token).await, 403);
    }
    let _on = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    assert_eq!(status(&agents, &token).await, 403);
    assert_ne!(status(&main, &token).await, 403);
    assert_ne!(status(&agents, "another").await, 403);
    running.shutdown().await;
}
