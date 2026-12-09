//! P4-B serve-first startup over the real server: `/health` and reads answer without waiting for
//! restart recovery (`ListenerReady`) and report where it is (`startup`); a recovery that fails
//! leaves the listener serving reads while writes stay refused (`OperationalReady` never comes).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::time::{Duration, Instant};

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

/// `/health` until its startup phase is `phase` (bounded).
async fn health_once(port: u16, phase: &str) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let body = health(port).await;
        if body["startup"]["phase"] == phase {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "startup never reached {phase}: {body}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_healthy_start_reports_operational_on_health() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let body = health_once(running.ready.port, "operational").await;
    assert_eq!(body["ok"], true);
    assert_eq!(
        body["startup"],
        serde_json::json!({ "phase": "operational" })
    );
    running.shutdown().await;
}

/// P4-B (a) and (b): recovery fails (the bot profiles folder is a file, so the main bot cannot be
/// made), yet the server is up: `/health` answers with the failure, the cards read, and a write is
/// refused with the recovery error instead of running before recovery.
#[tokio::test]
async fn a_failed_recovery_keeps_the_listener_serving_reads_and_refusing_writes() {
    let dir = tempfile::tempdir().unwrap();
    // A first start makes the main bot and its thread.
    let first = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    health_once(first.ready.port, "operational").await;
    first.shutdown().await;
    std::fs::remove_dir_all(dir.path().join("bots")).unwrap();
    std::fs::write(dir.path().join("bots"), b"not a folder").unwrap();

    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let body = health_once(running.ready.port, "failed").await;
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
            model_override: None,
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
