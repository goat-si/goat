//! `GOAT2_AUTO_SETTLE_AFTER_SECS` reaches the auto-settle sweep of the real `goat2-host` binary
//! (lane D's parity scenario `auto_settle_at_host_start`, docs/parity/thread-actions.md): a
//! thread that went quiet longer than the setting settles in the start sweep of the next host.
//! The first host runs in this process with the 7-day default; the restarted host is the binary
//! with the setting in its launch environment (this process never changes its own environment).
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, ModelSelection, SettledOverride, ThreadId, ThreadKind, ThreadStatus,
};
use goat2_host::api::WsHost;
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};

fn cfg(dir: &std::path::Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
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

async fn start(dir: &std::path::Path) -> goat2_host::server::Running {
    let fake = FakeEngine::new(FakeScript::default());
    goat2_host::server::start_with_engine(cfg(dir), Some(Arc::new(fake)))
        .await
        .unwrap()
}

fn serve(dir: &std::path::Path, quiet: &str) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_goat2-host"));
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.args(["serve", "--port", "0", "--data-dir"])
        .arg(dir)
        .env("GOAT2_ENGINE", "fake")
        .env("GOAT2_AUTO_SETTLE_AFTER_SECS", quiet)
        .stdin(Stdio::null())
        .stdout(Stdio::null());
    cmd
}

/// `settledOverride` in the thread's card.json (a cache the store writes after each change).
fn card_file_settled(dir: &std::path::Path, id: &ThreadId) -> bool {
    std::fs::read(dir.join("threads").join(id.to_string()).join("card.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice::<serde_json::Value>(&raw).ok())
        .is_some_and(|v| v["card"]["settledOverride"] == "settled")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_quiet_thread_settles_at_the_next_host_start_after_the_set_quiet_time() {
    let dir = tempfile::tempdir().unwrap();
    let running = start(dir.path()).await;
    let id = running
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r1".into(),
            client_request_id: "c1".into(),
            kind: ThreadKind::User,
            title: Some("quiet".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("go".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let card = running.host.store().card(&id).unwrap();
        if card.status == ThreadStatus::Idle && card.latest_run_completed_at.is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the turn never finished: {card:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    running.shutdown().await;

    // Quiet for longer than the setting, then the binary starts with it and sweeps.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let restarted_at = now_ms();
    let mut host = serve(dir.path(), "1")
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while goat2_host::server::status(dir.path())["running"] != true {
        assert!(Instant::now() < deadline, "the server never answered");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while !card_file_settled(dir.path(), &id) && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let report = goat2_host::server::request_stop(dir.path()).unwrap();
    assert_eq!(report["stopped"], true, "{report}");
    let _ = host.wait();

    // The log decides: read the card back with the default quiet time (which settles nothing).
    let running = start(dir.path()).await;
    let card = running.host.store().card(&id).unwrap();
    assert_eq!(
        card.settled_override,
        Some(SettledOverride::Settled),
        "not settled at host start: {card:?}"
    );
    let settled_at = card.settled_at.clone().expect("settledAt");
    assert!(
        parse_ms(&settled_at) < restarted_at,
        "settledAt {settled_at} is the quiet thread's last activity, before the restart"
    );
    running.shutdown().await;
}

#[test]
fn an_invalid_quiet_time_stops_the_host_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    let out = serve(dir.path(), "7d")
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr
            .contains("GOAT2_AUTO_SETTLE_AFTER_SECS: expected a positive number of seconds or off"),
        "{stderr}"
    );
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn parse_ms(rfc3339: &str) -> i64 {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .unwrap()
        .timestamp_millis()
}
