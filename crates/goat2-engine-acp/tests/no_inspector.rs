//! No Node inspector in an ACP probe child (owner 2026-11-30): the probe helpers take any program
//! and arguments (a registry agent's command), so an inspector flag for a Node program is dropped
//! before the spawn, as for every other child the host starts (goat2_engine_api::node_inspector).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

fn real_node() -> PathBuf {
    let out = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .env_remove("NODE_OPTIONS")
        .env_remove("ELECTRON_RUN_AS_NODE")
        .output()
        .expect("node is on PATH on lane machines");
    PathBuf::from(String::from_utf8(out.stdout).unwrap().trim())
}

fn child_env() -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    env.insert("PATH".into(), "/usr/bin:/bin".into());
    // Node does not start on Windows without SystemRoot (its CSPRNG init asserts). The host hands
    // probes its own environment, which has it (probe::support::instance_environment).
    #[cfg(windows)]
    for name in ["SystemRoot", "PATH"] {
        if let Ok(value) = std::env::var(name) {
            env.insert(name.into(), value);
        }
    }
    env
}

const SAYS: &str =
    "console.log(require('node:inspector').url() === undefined ? 'no-inspector' : 'inspector')";

#[tokio::test]
async fn the_probe_command_runner_drops_inspector_argv_for_node() {
    let args: Vec<String> = ["--inspect-brk=127.0.0.1:0", "-e", SAYS]
        .map(String::from)
        .to_vec();
    let result = goat2_engine_acp::probe::support::spawn_and_collect(
        &real_node(),
        &args,
        &child_env(),
        None,
        Duration::from_secs(20),
    )
    .await
    .unwrap()
    .expect("the child finished: it did not pause on an inspector");
    assert_eq!(
        result.stdout.trim(),
        "no-inspector",
        "stderr: {}",
        result.stderr
    );
    assert!(!result.stderr.contains("Debugger listening"));
}

#[tokio::test]
async fn node_inspect_subcommand_is_not_run_as_the_debugger_client() {
    let args: Vec<String> = ["inspect", "-e", SAYS].map(String::from).to_vec();
    let result = goat2_engine_acp::probe::support::spawn_and_collect(
        &real_node(),
        &args,
        &child_env(),
        None,
        Duration::from_secs(20),
    )
    .await
    .unwrap()
    .expect("the child finished: the debugger client did not take over");
    assert_eq!(
        result.stdout.trim(),
        "no-inspector",
        "stderr: {}",
        result.stderr
    );
}

#[tokio::test]
async fn the_acp_initialize_probe_drops_inspector_argv_for_node() {
    // A one-line ACP agent: answers initialize with whether an inspector is open.
    let agent = "process.stdin.once('data', () => { console.log(JSON.stringify({jsonrpc: '2.0', id: 1, result: {inspector: require('node:inspector').url() !== undefined}})); setTimeout(() => process.exit(0), 50); });";
    let args: Vec<String> = ["--inspect-brk=127.0.0.1:0", "-e", agent]
        .map(String::from)
        .to_vec();
    let result = tokio::time::timeout(
        Duration::from_secs(20),
        goat2_engine_acp::probe::grok::acp_initialize_only(
            &real_node(),
            &args,
            &child_env(),
            None,
            serde_json::json!({}),
        ),
    )
    .await
    .expect("initialize answered: the agent did not pause on an inspector")
    .unwrap();
    assert_eq!(result["inspector"], false, "{result}");
}
