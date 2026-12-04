//! `--help` and `--version` answer before the bridge reads its environment: the release smoke test runs
//! `goat2-acp-mcp-bridge --help` on a bare Ubuntu 22.04 (goat2-release.yml "Smoke-test Linux binaries"), where
//! GOAT_ACP_MCP_ENDPOINT/AUTHORIZATION are unset; nightly .5 (run 47385966405) failed there with exit 2.

use std::process::{Command, Stdio};

fn run(arg: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_goat2-acp-mcp-bridge"))
        .arg(arg)
        .env_clear()
        .stdin(Stdio::null())
        .output()
        .expect("run goat2-acp-mcp-bridge")
}

#[test]
fn help_prints_usage_and_exits_zero_without_the_bridge_environment() {
    for arg in ["--help", "-h"] {
        let out = run(arg);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{arg}: {:?} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            stdout.contains("Usage: goat2-acp-mcp-bridge"),
            "{arg}: {stdout}"
        );
        assert!(stdout.contains("acp-mcp-call"), "{arg}: {stdout}");
    }
}

#[test]
fn version_prints_the_binary_name_and_version_and_exits_zero() {
    let out = run("--version");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let line = stdout.trim_end();
    assert!(
        line.starts_with("goat2-acp-mcp-bridge ") && line.len() > "goat2-acp-mcp-bridge ".len(),
        "{stdout}"
    );
}
