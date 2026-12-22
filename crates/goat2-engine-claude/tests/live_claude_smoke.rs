//! The two confined launches against the real `claude` CLI. Ignored by default. It needs Claude Code
//! 2.1.355 or later on PATH, no sign-in, and makes no model call. Run with
//! `GOAT2_LIVE_CLAUDE_SMOKE=1 cargo test -p goat2-engine-claude --test live_claude_smoke -- --ignored`.

use std::time::Duration;

use goat2_contracts::ModelSelection;
use goat2_engine_claude::launch::{
    CompiledModel, LaunchOptions, LaunchRequest, PermissionMode, SessionIdentity, SubagentPolicy,
    build_bot_api_confined_launch, build_strict_mcp_launch,
};
use goat2_engine_claude::process::{ChildProcess, Launch};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const MIN_VERSION: [u32; 3] = [2, 1, 355];

fn installed_version() -> [u32; 3] {
    let out = std::process::Command::new("claude")
        .arg("--version")
        .output()
        .expect("run claude --version");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut parts = text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.parse().unwrap_or_else(|_| panic!("version {text:?}")));
    std::array::from_fn(|_| parts.next().unwrap_or(0))
}

/// Starts the launch, sends `initialize` and returns Claude's answer. A flag this CLI refuses ends
/// the process before it answers.
async fn initialize(name: &str, launch: &Launch) -> Value {
    let mut child = ChildProcess::spawn(launch).expect("spawn claude");
    let mut stdin = child.take_stdin().expect("stdin");
    let mut lines = BufReader::new(child.take_stdout().expect("stdout")).lines();
    let request = json!({
        "type": "control_request",
        "request_id": "smoke-1",
        "request": {"subtype": "initialize", "hooks": {}}
    });
    stdin
        .write_all(format!("{request}\n").as_bytes())
        .await
        .expect("write initialize");
    let answer = tokio::time::timeout(Duration::from_secs(60), async {
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(frame) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if frame["type"] == "control_response" {
                return Some(frame["response"].clone());
            }
        }
        None
    })
    .await;
    let stderr = child.stderr_tail();
    child.shutdown().await;
    answer
        .unwrap_or_else(|_| panic!("{name}: no answer in 60 s, stderr: {stderr}"))
        .unwrap_or_else(|| panic!("{name}: claude ended without an answer, stderr: {stderr}"))
}

#[tokio::test]
#[ignore = "requires live claude 2.1.355 binary"]
async fn live_claude_accepts_the_strict_and_confined_launches() {
    if std::env::var("GOAT2_LIVE_CLAUDE_SMOKE").as_deref() != Ok("1") {
        return;
    }
    let version = installed_version();
    assert!(version >= MIN_VERSION, "claude {version:?} is too old");
    let scratch = tempfile::tempdir().expect("scratch folder");
    let home = scratch.path().join("claude-home");
    let work = scratch.path().join("work");
    std::fs::create_dir_all(&home).expect("home");
    std::fs::create_dir_all(&work).expect("work");
    let options = LaunchOptions {
        env: vec![("CLAUDE_CONFIG_DIR".into(), home.display().to_string())],
        ..LaunchOptions::default()
    };
    let cwd = work.display().to_string();
    let model = CompiledModel::compile(&ModelSelection {
        instance_id: "claudeAgent".into(),
        model: "claude-opus-5-6".into(),
        options: None,
    });
    assert!(model.mandatory_thinking);
    for name in ["strict", "bot api"] {
        let identity = SessionIdentity::New(uuid::Uuid::new_v4().to_string());
        let request = LaunchRequest {
            cwd: &cwd,
            model: &model,
            permission_mode: PermissionMode::BypassPermissions,
            identity: &identity,
            mcp_url: None,
            subagents: SubagentPolicy::Off,
        };
        let (launch, _, mode) = if name == "strict" {
            build_strict_mcp_launch(&options, &request, &["memory_list".into()])
        } else {
            build_bot_api_confined_launch(&options, &request)
        }
        .expect("launch");
        assert_eq!(mode, PermissionMode::Default);
        let answer = initialize(name, &launch).await;
        assert_eq!(answer["subtype"], "success", "{name}: {answer}");
        assert_eq!(answer["request_id"], "smoke-1", "{name}: {answer}");
    }
}
