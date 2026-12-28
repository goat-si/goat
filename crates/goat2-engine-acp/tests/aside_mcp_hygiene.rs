//! Aside ACP MCP bridge hygiene & negotiated capability honesty integration tests.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    EngineConfig, EngineDriver, ModelSelection, ProviderInstanceId, RuntimeMode, ThreadId,
};
use goat2_engine_acp::agents::aside::Aside;
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{EngineError, EngineSession, McpEndpoint, SessionSpec};
use serde_json::{Value, json};

fn write_fake_aside_acp(dir: &Path, log_path: &Path, mcp_http: bool) -> std::path::PathBuf {
    let bin = dir.join("fake-aside-acp");
    let init_caps = if mcp_http {
        r#"{"loadSession":false,"mcpCapabilities":{"http":true},"sessionCapabilities":{"resume":{},"delete":{}}}"#
    } else {
        r#"{"loadSession":false,"sessionCapabilities":{"resume":{},"delete":{}}}"#
    };
    let script = format!(
        r#"#!/bin/sh
log="{}"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$log"
  id=$(printf '%s\n' "$line" | awk -F'"id":' '{{split($2,a,/[,}}]/); print a[1]}}')
  [ -n "$id" ] || continue
  case "$line" in
    *'"initialize"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1,"agentInfo":{{"name":"aside-acp","version":"0.1.0"}},"agentCapabilities":{},"authMethods":[]}}}}\n' "$id"
      ;;
    *'"session/new"'*)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{"sessionId":"acp_aside_1","modes":{{"currentModeId":"full-access","availableModes":[{{"id":"guard","name":"Guard"}},{{"id":"full-access","name":"Full Access"}}]}},"configOptions":[{{"id":"model","name":"Model","category":"model","type":"select","currentValue":"aside/normal","options":[{{"value":"aside/normal","name":"Normal"}}]}}]}}}}\n' "$id"
      ;;
    *)
      printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"
      ;;
  esac
done
"#,
        log_path.display(),
        init_caps
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    bin
}

fn aside_spec(cwd: &Path) -> SessionSpec {
    SessionSpec::new(
        ThreadId::from("thr-aside-mcp-1"),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("aside"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("aside"),
                model: "aside/normal".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:4242/mcp".into(),
            bearer_token: "aside-test-token-0123456789".into(),
        },
    )
}

fn read_session_new_mcp_servers(log_path: &Path) -> Value {
    let content = std::fs::read_to_string(log_path).unwrap();
    for line in content.lines() {
        if let Ok(val) = serde_json::from_str::<Value>(line)
            && val.get("method").and_then(Value::as_str) == Some("session/new")
        {
            return val["params"]["mcpServers"].clone();
        }
    }
    panic!("session/new request not found in log:\n{content}");
}

#[tokio::test]
async fn aside_starts_without_mcp_bridge_and_reports_honest_mcp_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let fake_aside = write_fake_aside_acp(dir.path(), &log, false);

    let factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(fake_aside),
        ..Aside::default()
    }))
    .without_mcp_bridge();

    let started = factory
        .start_acp(aside_spec(dir.path()))
        .await
        .expect("Aside session must start cleanly without goat2-acp-mcp-bridge");

    assert_eq!(read_session_new_mcp_servers(&log), json!([]));
    assert!(
        !started
            .session
            .negotiated_capabilities()
            .tools
            .supports_mcp_tools,
        "Aside without HTTP/ACP MCP transport must not falsely advertise supports_mcp_tools"
    );

    started.session.shutdown().await;
}

#[tokio::test]
async fn aside_does_not_inject_stdio_bridge_even_when_bridge_binary_exists() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let fake_aside = write_fake_aside_acp(dir.path(), &log, false);

    let factory = AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(fake_aside),
        ..Aside::default()
    }))
    .with_mcp_bridge(McpBridgeCommand::new(
        "/goat2-test/bin/goat2-acp-mcp-bridge",
        Vec::<String>::new(),
    ));

    let started = factory
        .start_acp(aside_spec(dir.path()))
        .await
        .expect("Aside session with bridge binary available must start cleanly");

    assert_eq!(read_session_new_mcp_servers(&log), json!([]));
    assert!(
        !started
            .session
            .negotiated_capabilities()
            .tools
            .supports_mcp_tools,
        "Aside must not claim supports_mcp_tools solely because goat2-acp-mcp-bridge exists"
    );

    started.session.shutdown().await;
}

struct AsideOptInHttpFlavor {
    bin: std::path::PathBuf,
}

impl AcpFlavor for AsideOptInHttpFlavor {
    fn driver(&self) -> &str {
        "aside"
    }

    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::Aside
    }

    fn prefers_http_mcp(&self) -> bool {
        true
    }

    fn launch(&self, _spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        Ok(LaunchCommand::new(self.bin.clone(), Vec::<String>::new()))
    }
}

#[tokio::test]
async fn aside_opt_in_http_mcp_works_without_stdio_bridge_and_sets_supports_mcp_tools() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("requests.jsonl");
    let fake_aside = write_fake_aside_acp(dir.path(), &log, true);

    let factory = AcpEngineFactory::new(Arc::new(AsideOptInHttpFlavor { bin: fake_aside }))
        .without_mcp_bridge();

    let started = factory
        .start_acp(aside_spec(dir.path()))
        .await
        .expect("Aside opt-in HTTP MCP must start without goat2-acp-mcp-bridge");

    assert_eq!(
        read_session_new_mcp_servers(&log),
        json!([{
            "type": "http",
            "name": "goat",
            "url": "http://127.0.0.1:4242/mcp",
            "headers": [{"name": "Authorization", "value": "Bearer aside-test-token-0123456789"}],
        }])
    );
    assert!(
        started
            .session
            .negotiated_capabilities()
            .tools
            .supports_mcp_tools,
        "Aside with negotiated HTTP MCP transport must report supports_mcp_tools = true"
    );

    started.session.shutdown().await;
}
