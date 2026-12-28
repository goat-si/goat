//! End-to-end integration tests for the `goat2` CLI binary against a real in-process `goat2-host`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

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
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_goat2"));
    command.args(args);
    // The CLI never inherits the identity of a GOAT host this test runs under (AGENTS.md,
    // self-hosting isolation); each call names its scratch data dir with --data-dir.
    goat2_engine_api::process::scrub_host_runtime_env(&mut command);
    let output = tokio::process::Command::from(command)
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

    // 4. settings set mcpServers with malformed payload -> exit 1, invalid_setting_value,
    // never leaks secret or token.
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
    assert_eq!(body["code"], "invalid_setting_value", "{body}");

    // 4b. Human-privileged settings set works for person-only keys.
    let res = run_goat2(&[
        "settings",
        "set",
        "goatBotAlerts",
        "off",
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "ok", "{body}");
    assert_eq!(body["key"], "goatBotAlerts", "{body}");
    assert_eq!(body["value"], "off", "{body}");

    let res = run_goat2(&[
        "settings",
        "set",
        "keepAwakeWhileAgentsWork",
        "false",
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_eq!(parse_stdout_json(&res)["value"], false);

    for args in [
        vec!["settings", "set", "defaultExecutionMachine", "desk-1"],
        vec!["settings", "get", "defaultExecutionMachine"],
    ] {
        let mut args = args;
        args.extend(["--json", "--data-dir", data_dir]);
        let res = run_goat2(&args).await;
        assert_eq!(res.code, 0, "{}", res.stderr);
        assert_eq!(parse_stdout_json(&res)["value"], "desk-1");
    }

    // 4c. config keys & config export.
    let res = run_goat2(&["config", "keys", "--json", "--data-dir", data_dir]).await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "ok", "{body}");
    // `config keys` lists every known setting; a new key must not need an edit here.
    assert_eq!(
        body["keys"].as_array().map(Vec::len),
        Some(goat2_host_ports::control::settings::known_setting_keys().count()),
        "{body}"
    );
    assert!(
        body["keys"].as_array().is_some_and(|keys| keys
            .iter()
            .any(|k| k["key"] == "enableAgentBrowserAccess" && k["scope"] == "person_only")),
        "{body}"
    );

    let res = run_goat2(&["config", "export", "--json", "--data-dir", data_dir]).await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["status"], "ok", "{body}");
    assert_eq!(body["settings"]["goatBotAlerts"], "off", "{body}");
    assert_eq!(
        body["settings"]["keepAwakeWhileAgentsWork"], false,
        "{body}"
    );

    // 4d. mcp add / list / disable / enable / remove without leaking env secrets or mangling
    // output on short env values (F4 regression guard: DEBUG=1 must not scrub "1" in "python31").
    let mcp_secret = "mcp-env-secret-canary-424242";
    let res = run_goat2(&[
        "mcp",
        "add",
        "local-tools",
        "--stdio",
        "python31",
        "--arg",
        "ok",
        "--env",
        "DEBUG=1",
        "--env",
        &format!("API_KEY={mcp_secret}"),
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, mcp_secret);
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["server"]["command"], "python31", "{body}");

    let res = run_goat2(&["mcp", "list", "--json", "--data-dir", data_dir]).await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_no_secret_leak(&res, mcp_secret);
    assert_no_secret_leak(&res, TEST_UI_TOKEN);
    let body = parse_stdout_json(&res);
    assert_eq!(body["servers"].as_array().map(Vec::len), Some(1), "{body}");

    let res = run_goat2(&[
        "mcp",
        "disable",
        "local-tools",
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_eq!(parse_stdout_json(&res)["enabled"], false);

    let res = run_goat2(&[
        "mcp",
        "remove",
        "local-tools",
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(res.code, 0, "stdout={} stderr={}", res.stdout, res.stderr);
    assert_eq!(parse_stdout_json(&res)["removed"], true);

    // 4e. bot list, ssh list, channel list/status, schedule list/status.
    for cmd in [
        &["bot", "list", "--json", "--data-dir", data_dir][..],
        &["ssh", "list", "--json", "--data-dir", data_dir][..],
        &["channel", "list", "--json", "--data-dir", data_dir][..],
        &["channel", "status", "--json", "--data-dir", data_dir][..],
        &["schedule", "list", "--json", "--data-dir", data_dir][..],
        &["schedule", "status", "--json", "--data-dir", data_dir][..],
    ] {
        let res = run_goat2(cmd).await;
        assert_eq!(
            res.code, 0,
            "cmd={cmd:?} stdout={} stderr={}",
            res.stdout, res.stderr
        );
        assert_no_secret_leak(&res, TEST_UI_TOKEN);
        assert_eq!(parse_stdout_json(&res)["status"], "ok");
    }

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

/// #5542: host-backed commands answer a running host instead of overflowing the stack. Windows
/// gives a process's main thread 1 MiB, and `goat2` ran the whole CLI there: in a debug build
/// `goat2 --json connect status` needed about 1.8 MiB and `mcp list`, `bot list`, `ssh list` and
/// `channel list` about 2.5 MiB (measured with copies relinked to larger stacks), so each died with
/// STATUS_STACK_OVERFLOW before printing anything. Linux and macOS give the main thread 8 MiB.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_backed_commands_answer_json_instead_of_overflowing_the_stack() {
    let dir = private_tempdir();
    let data_dir = dir.path().to_str().expect("utf-8 tempdir path");
    let running = start_test_host(dir.path()).await;

    for command in [
        &["connect", "status"][..],
        &["mcp", "list"],
        &["bot", "list"],
        &["ssh", "list"],
        &["channel", "list"],
    ] {
        let mut args = vec!["--json"];
        args.extend_from_slice(command);
        args.extend_from_slice(&["--data-dir", data_dir]);
        let res = run_goat2(&args).await;
        assert!(
            !res.stderr.contains("overflowed its stack"),
            "goat2 {command:?} overflowed its stack: code={} stderr={}",
            res.code,
            res.stderr
        );
        assert_eq!(
            res.code, 0,
            "goat2 {command:?}: stdout={} stderr={}",
            res.stdout, res.stderr
        );
        let body = parse_stdout_json(&res);
        assert_eq!(body["status"], "ok", "goat2 {command:?}: {body}");
    }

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
