//! End-to-end integration tests for the `goat2` CLI binary against a real in-process `goat2-host`.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::Value;

const TEST_UI_TOKEN: &str = "cli-secret-token-xyz-999";

fn private_tempdir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("create tempdir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .expect("chmod 0700 tempdir");
    }
    dir
}

async fn start_test_host(dir: &Path) -> goat2_host::server::Running {
    let cfg = HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some(TEST_UI_TOKEN.into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let started = std::time::Instant::now();
    loop {
        match goat2_host::server::start_with_engine(
            cfg.clone(),
            Some(Arc::new(FakeEngine::new(FakeScript::default()))),
        )
        .await
        {
            Ok(running) => return running,
            Err(goat2_host::server::StartError::AlreadyRunning { .. })
                if started.elapsed() < Duration::from_secs(30) =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(err) => panic!("failed to start test host: {err}"),
        }
    }
}

struct CmdRun {
    code: i32,
    stdout: String,
    stderr: String,
}

async fn run_goat2(args: &[&str]) -> CmdRun {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_goat2"))
        .args(args)
        .output()
        .await
        .expect("spawn goat2 binary");
    CmdRun {
        code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn parse_stdout_json(run: &CmdRun) -> Value {
    serde_json::from_str(run.stdout.trim()).unwrap_or_else(|err| {
        panic!(
            "expected valid JSON on stdout, got err={err}\nstdout={}\nstderr={}",
            run.stdout, run.stderr
        )
    })
}

fn assert_no_secret_leak(run: &CmdRun, secret: &str) {
    assert!(
        !run.stdout.contains(secret),
        "stdout leaked secret: {}",
        run.stdout
    );
    assert!(
        !run.stderr.contains(secret),
        "stderr leaked secret: {}",
        run.stderr
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_controls_running_host_without_leaking_credentials() {
    let dir = private_tempdir();
    let data_dir = dir.path().to_str().expect("utf-8 tempdir path");
    let running = start_test_host(dir.path()).await;

    // 1. computer-use off -> exit 0, computerUseEnabled: false, no token leak.
    let res = run_goat2(&["computer-use", "off", "--json", "--data-dir", data_dir]).await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "ok", "{body}");
    assert_eq!(body["computerUseEnabled"], false, "{body}");

    // 2. settings get computerUseEnabled -> exit 0, value: false.
    let res = run_goat2(&[
        "settings",
        "get",
        "computerUseEnabled",
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "ok", "{body}");
    assert_eq!(body["key"], "computerUseEnabled", "{body}");
    assert_eq!(body["value"], false, "{body}");

    // 3. settings set computerUseEnabled true -> exit 0, reads back true.
    let res = run_goat2(&[
        "settings",
        "set",
        "computerUseEnabled",
        "true",
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "ok", "{body}");
    assert_eq!(body["key"], "computerUseEnabled", "{body}");
    assert_eq!(body["value"], true, "{body}");

    let verify = run_goat2(&[
        "settings",
        "get",
        "computerUseEnabled",
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(
        verify.code, 0,
        "stdout={} stderr={}",
        verify.stdout, verify.stderr
    );
    assert_eq!(parse_stdout_json(&verify)["value"], true);

    // 4. settings set mcpServers -> exit 1, code setting_not_allowed, never leaks secret or token.
    let res = run_goat2(&[
        "settings",
        "set",
        "mcpServers",
        r#"{"x":"secret-leak-check"}"#,
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, "secret-leak-check");
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "error", "{body}");
    assert_eq!(body["code"], "setting_not_allowed", "{body}");

    // 5. provider list -> exit 0, providers array, never prints token.
    let res = run_goat2(&["provider", "list", "--json", "--data-dir", data_dir]).await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "ok", "{body}");
    assert!(body["providers"].is_array(), "{body}");

    // 6. machines status -> exit 0, local machine present in machines array.
    let res = run_goat2(&["machines", "status", "--json", "--data-dir", data_dir]).await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "ok", "{body}");
    let machines = body["machines"]
        .as_array()
        .expect("machines should be an array");
    assert!(!machines.is_empty(), "expected local machine in {body}");

    running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cli_returns_structured_error_when_host_not_running() {
    let empty_dir = private_tempdir();
    let data_dir = empty_dir.path().to_str().expect("utf-8 tempdir path");

    let res = run_goat2(&["settings", "get", "--json", "--data-dir", data_dir]).await;
    assert_eq!(res.code, 1, "stdout={} stderr={}", res.stdout, res.stderr);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "error", "{body}");
    assert_eq!(body["code"], "host_not_running", "{body}");
    assert!(
        body["message"].as_str().is_some_and(|m| !m.is_empty()),
        "{body}"
    );
}
