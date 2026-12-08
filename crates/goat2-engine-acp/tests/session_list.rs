//! ACP `session/list` against a fake agent process (v1 probeManagement.ts:183-260): a capable agent
//! is asked once per agent page and its pages are sliced to the contract's 256 sessions; an agent
//! that does not advertise `sessionCapabilities.list` is never asked.
#![cfg(unix)]

#[path = "support/script.rs"]
mod test_script;

use std::path::Path;
use std::sync::{Arc, Mutex};

use goat2_contracts::ProviderInstanceId;
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::registry::session_list::{ListSessionsError, list_sessions};
use goat2_engine_acp::registry::session_pages::SessionPageStore;
use goat2_engine_acp::{AcpEngineFactory, LaunchCommand};
use goat2_engine_api::ProviderTarget;
use serde_json::Value;

/// A fake ACP agent (Python, its interpreter line added by [agent]): answers `initialize` with `agentCapabilities` from its first argument, logs
/// every request to its second, and lists 300 sessions then 2 more behind `agent-2`.
const AGENT: &str = r#"import json, sys
caps = json.loads(sys.argv[1])
log = open(sys.argv[2], "a")
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    msg = json.loads(line)
    req_id = msg.get("id")
    method = msg.get("method")
    if req_id is None:
        continue
    log.write(json.dumps({"method": method, "params": msg.get("params")}) + "\n")
    log.flush()
    error = None
    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": caps, "authMethods": []}
    elif method == "session/list":
        params = msg.get("params") or {}
        cursor = params.get("cursor")
        if params.get("cwd", "").endswith("broken"):
            result, error = None, {"code": -32603, "message": "list failed"}
        elif cursor is None:
            result = {"sessions": [{"sessionId": "s-%d" % i, "cwd": params["cwd"], "title": "T%d" % i} for i in range(300)], "nextCursor": "agent-2"}
        elif cursor == "agent-2":
            result = {"sessions": [{"sessionId": "t-%d" % i, "cwd": params["cwd"]} for i in range(2)]}
        else:
            result, error = None, {"code": -32602, "message": "bad cursor"}
    elif method == "session/new":
        result = {"sessionId": "probe"}
    else:
        result = {}
    reply = {"jsonrpc": "2.0", "id": req_id}
    if error is None:
        reply["result"] = result
    else:
        reply["error"] = error
    sys.stdout.write(json.dumps(reply) + "\n")
    sys.stdout.flush()
"#;

fn agent(dir: &Path, caps: &str) -> (AcpEngineFactory, ProviderTarget, std::path::PathBuf) {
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
        "fake-list",
        LaunchCommand::new(&script, [caps.to_owned(), log.display().to_string()]),
        true,
    );
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("list-inst"),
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

fn count(log: &Path, method: &str) -> usize {
    requests(log)
        .iter()
        .filter(|r| r["method"] == method)
        .count()
}

#[tokio::test]
async fn lists_sessions_in_contract_pages_without_asking_again_for_a_stored_slice() {
    let dir = tempfile::tempdir().unwrap();
    let (factory, target, log) = agent(
        dir.path(),
        r#"{"loadSession": true, "sessionCapabilities": {"list": {}, "delete": {}}}"#,
    );
    let store = Mutex::new(SessionPageStore::default());
    let cwd = dir.path();

    let page1 = list_sessions(&factory, &target, cwd, None, &store)
        .await
        .unwrap();
    assert_eq!(page1.sessions.len(), 256);
    assert_eq!(page1.sessions[0].session_id, "s-0");
    assert_eq!(page1.sessions[0].title.as_deref(), Some("T0"));
    assert!((page1.can_load, page1.can_resume, page1.can_delete) == (true, false, true));
    let continuation = page1.next_cursor.clone().unwrap();
    assert_ne!(continuation, "agent-2");
    let listed = requests(&log)
        .into_iter()
        .filter(|r| r["method"] == "session/list")
        .collect::<Vec<_>>();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["params"]["cwd"], cwd.display().to_string());
    assert!(listed[0]["params"].get("cursor").is_none());
    // Only initialize, then session/list: no session is opened for a listing.
    assert_eq!(count(&log, "session/new"), 0);

    // The rest of the agent's first page comes from the store: no new process.
    let page2 = list_sessions(&factory, &target, cwd, Some(&continuation), &store)
        .await
        .unwrap();
    assert_eq!(page2.sessions.len(), 44);
    assert_eq!(page2.sessions[0].session_id, "s-256");
    assert_eq!(page2.next_cursor.as_deref(), Some("agent-2"));
    assert_eq!(count(&log, "initialize"), 1);

    // The agent's own cursor asks the agent again, with that cursor.
    let page3 = list_sessions(&factory, &target, cwd, Some("agent-2"), &store)
        .await
        .unwrap();
    assert_eq!(
        page3
            .sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect::<Vec<_>>(),
        ["t-0", "t-1"]
    );
    assert_eq!(page3.next_cursor, None);
    let last = requests(&log)
        .into_iter()
        .filter(|r| r["method"] == "session/list")
        .last()
        .unwrap();
    assert_eq!(last["params"]["cursor"], "agent-2");

    // A stored slice belongs to its folder.
    let other = dir.path().join("other");
    assert!(matches!(
        list_sessions(&factory, &target, &other, Some(&continuation), &store).await,
        Err(ListSessionsError::Page(_))
    ));
}

#[tokio::test]
async fn an_agent_without_session_list_is_never_asked() {
    for caps in [
        r#"{"loadSession": true}"#,
        r#"{"sessionCapabilities": {"resume": {}}}"#,
        r#"{"sessionCapabilities": {"list": null}}"#,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (factory, target, log) = agent(dir.path(), caps);
        let store = Mutex::new(SessionPageStore::default());
        let listed = list_sessions(&factory, &target, dir.path(), None, &store).await;
        assert_eq!(listed, Err(ListSessionsError::Unsupported), "{caps}");
        assert_eq!(count(&log, "initialize"), 1, "{caps}");
        assert_eq!(count(&log, "session/list"), 0, "{caps}");
        assert_eq!(
            ListSessionsError::Unsupported.to_string(),
            "This ACP agent does not list its sessions."
        );
    }
}

#[tokio::test]
async fn an_agent_error_is_reported_with_its_message() {
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken");
    std::fs::create_dir(&broken).unwrap();
    let (factory, target, _log) = agent(dir.path(), r#"{"sessionCapabilities": {"list": {}}}"#);
    let store = Mutex::new(SessionPageStore::default());
    match list_sessions(&factory, &target, &broken, None, &store).await {
        Err(ListSessionsError::Agent(detail)) => {
            assert!(
                detail.contains("Could not list the ACP agent's sessions."),
                "{detail}"
            );
            assert!(detail.contains("list failed"), "{detail}");
        }
        other => panic!("expected an agent error, got {other:?}"),
    }
}
