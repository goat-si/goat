//! Native fork (EngineFactory::fork) for ACP agents against a fake agent process: an agent that
//! advertises sessionCapabilities.fork and can reopen sessions gets one session/fork and nothing
//! else; every other case is Unsupported before a session request is written, so the host's
//! portable fork is a safe fallback.
#![cfg(unix)]

#[path = "support/script.rs"]
mod test_script;

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, EngineTurnRef, ModelSelection, ProviderInstanceId,
    RuntimeMode, ThreadId,
};
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::{AcpEngineFactory, LaunchCommand};
use goat2_engine_api::{EngineError, EngineFactory, NativeForkSpec, ProviderTarget};
use serde_json::Value;

/// A fake ACP agent (Python): initialize answers the capabilities in argv[1], every request is
/// logged to argv[2], and session/fork answers by argv[3]: ok (a new session id), missing
/// (method not found) or error (an internal error).
const AGENT: &str = r#"import json, sys
caps = json.loads(sys.argv[1])
log = open(sys.argv[2], "a")
mode = sys.argv[3]
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if req_id is None:
        continue
    params = msg.get("params") or {}
    log.write(json.dumps({"method": method, "params": params}) + "\n")
    log.flush()
    result, error = {}, None
    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": caps, "authMethods": []}
    elif method == "session/fork":
        if mode == "missing":
            error = {"code": -32601, "message": "Method not found"}
        elif mode == "error":
            error = {"code": -32603, "message": "fork failed"}
        else:
            result = {"sessionId": "fork-of-" + params["sessionId"]}
    elif method == "session/new":
        result = {"sessionId": "fresh"}
    reply = {"jsonrpc": "2.0", "id": req_id}
    if error is None:
        reply["result"] = result
    else:
        reply["error"] = error
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()
"#;

const AGENT_ID: &str = "fake-fork";
const FORKABLE: &str = r#"{"loadSession": true, "sessionCapabilities": {"fork": {}}}"#;

fn agent(
    dir: &Path,
    caps: &str,
    mode: &str,
) -> (AcpEngineFactory, ProviderTarget, std::path::PathBuf) {
    // The agent's launch environment is not this test's, so the interpreter is named in full.
    let python = std::process::Command::new("sh")
        .args(["-c", "command -v python3"])
        .output()
        .unwrap();
    let python = String::from_utf8(python.stdout).unwrap();
    let script = dir.join("fake-acp");
    test_script::write_script(&script, &format!("#!{}\n{AGENT}", python.trim()));
    let log = dir.join("requests.log");
    let flavor = RegistryAgentFlavor::new(
        AGENT_ID,
        LaunchCommand::new(
            &script,
            [caps.to_owned(), log.display().to_string(), mode.to_owned()],
        ),
        true,
    );
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("fork-inst"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    (AcpEngineFactory::new(Arc::new(flavor)), target, log)
}

fn requests(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn methods(log: &Path) -> Vec<String> {
    requests(log)
        .iter()
        .map(|r| r["method"].as_str().unwrap().to_owned())
        .collect()
}

fn driver() -> EngineDriver {
    EngineDriver::AcpRegistry {
        agent_id: AGENT_ID.into(),
    }
}

fn spec(dir: &Path, target: &ProviderTarget, turn: Option<&str>) -> NativeForkSpec {
    NativeForkSpec {
        request_id: "fork-1".into(),
        source: EngineRef {
            driver: driver(),
            id: "src-1".into(),
        },
        source_turn: turn.map(|id| EngineTurnRef {
            driver: driver(),
            id: id.into(),
        }),
        target_thread_id: ThreadId::new("goat-fork-target"),
        target_engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("fork-inst"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::new("fork-inst"),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: dir.display().to_string(),
        },
        target_instance: target.clone(),
    }
}

#[tokio::test]
async fn an_agent_with_session_fork_forks_once_and_nothing_else_is_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, target, log) = agent(dir.path(), FORKABLE, "ok");
    assert!(
        !factory.capabilities().threads.can_fork_thread,
        "no native fork before the agent advertised one"
    );
    let forked = factory.fork(spec(dir.path(), &target, None)).await;
    assert_eq!(
        forked.expect("native fork"),
        EngineRef {
            driver: driver(),
            id: "fork-of-src-1".into()
        }
    );
    assert_eq!(methods(&log), ["initialize", "session/fork"]);
    let fork = requests(&log).pop().unwrap();
    assert_eq!(fork["params"]["sessionId"], "src-1");
    assert_eq!(fork["params"]["cwd"], dir.path().display().to_string());
    assert!(fork["params"]["mcpServers"].is_array());
    let caps = factory.capabilities();
    assert!(
        caps.threads.can_fork_thread,
        "backed by the advertised session/fork"
    );
    assert!(
        !caps.threads.can_fork_from_turn,
        "ACP forks whole sessions only"
    );
}

#[tokio::test]
async fn an_agent_without_session_fork_is_unsupported_before_any_session_request() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, target, log) = agent(dir.path(), r#"{"loadSession": true}"#, "ok");
    let forked = factory.fork(spec(dir.path(), &target, None)).await;
    assert!(
        matches!(forked, Err(EngineError::Unsupported(_))),
        "{forked:?}"
    );
    assert_eq!(methods(&log), ["initialize"]);
    assert!(!factory.capabilities().threads.can_fork_thread);
}

#[tokio::test]
async fn a_fork_the_agent_cannot_reopen_is_unsupported() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, target, log) = agent(
        dir.path(),
        r#"{"loadSession": false, "sessionCapabilities": {"fork": {}}}"#,
        "ok",
    );
    let forked = factory.fork(spec(dir.path(), &target, None)).await;
    assert!(
        matches!(forked, Err(EngineError::Unsupported(_))),
        "{forked:?}"
    );
    assert_eq!(methods(&log), ["initialize"]);
    assert!(!factory.capabilities().threads.can_fork_thread);
}

#[tokio::test]
async fn a_turn_fork_or_a_foreign_source_never_starts_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, target, log) = agent(dir.path(), FORKABLE, "ok");
    let forked = factory
        .fork(spec(dir.path(), &target, Some("turn-3")))
        .await;
    assert!(
        matches!(forked, Err(EngineError::Unsupported(_))),
        "{forked:?}"
    );
    let mut foreign = spec(dir.path(), &target, None);
    foreign.source.driver = EngineDriver::Codex;
    let forked = factory.fork(foreign).await;
    assert!(
        matches!(forked, Err(EngineError::Unsupported(_))),
        "{forked:?}"
    );
    assert!(methods(&log).is_empty(), "the agent never started");
}

#[tokio::test]
async fn method_not_found_is_unsupported_and_an_error_answer_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, target, _) = agent(dir.path(), FORKABLE, "missing");
    let forked = factory.fork(spec(dir.path(), &target, None)).await;
    assert!(
        matches!(forked, Err(EngineError::Unsupported(_))),
        "{forked:?}"
    );

    let dir = tempfile::tempdir().unwrap();
    let (factory, target, _) = agent(dir.path(), FORKABLE, "error");
    let forked = factory.fork(spec(dir.path(), &target, None)).await;
    assert!(
        matches!(forked, Err(ref e) if !matches!(e, EngineError::Unsupported(_))),
        "an answered error leaves the outcome to the host: {forked:?}"
    );
}
