//! An ACP client that talks to the bridge in this process.

use std::path::{Path, PathBuf};

use goat2_aside_acp::config::{AsideAcpConfig, DEFAULT_ASIDE_API_URL};
use goat2_aside_acp::server::run_server;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// A CLI without an account, a token or a data folder.
pub fn cli_config(dir: &Path, aside_bin: PathBuf) -> AsideAcpConfig {
    AsideAcpConfig {
        aside_bin,
        api_token: None,
        api_url: DEFAULT_ASIDE_API_URL.to_owned(),
        account: None,
        profile: None,
        host: None,
        caller_agent: "other".to_owned(),
        state_dir: dir.join("state"),
        models_config_path: dir.join("missing-models.toml"),
        aside_home: None,
        local_app: None,
    }
}

/// What GOAT asks every CLI first.
#[cfg(unix)]
const VERSION: &str = r#"case "$*" in --version) exec echo 2.26.1229.110 ;; "usage --help") exec echo "Usage: aside usage" ;; esac"#;

#[cfg(unix)]
#[allow(dead_code)]
pub fn fake_cli(dir: &Path, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("fake-aside");
    std::fs::write(&path, format!("#!/bin/sh\n{VERSION}\n{body}\n")).expect("write script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

pub struct TestClient {
    writer: tokio::io::DuplexStream,
    reader: tokio::io::Lines<BufReader<tokio::io::DuplexStream>>,
    server_task: tokio::task::JoinHandle<std::io::Result<()>>,
    next_id: u64,
}

impl TestClient {
    pub fn start(config: AsideAcpConfig) -> Self {
        let (client_to_srv, srv_from_client) = tokio::io::duplex(128 * 1024);
        let (srv_to_client, client_from_srv) = tokio::io::duplex(128 * 1024);
        let server_task = tokio::spawn(async move {
            run_server(config, BufReader::new(srv_from_client), srv_to_client).await
        });
        Self {
            writer: client_to_srv,
            reader: BufReader::new(client_from_srv).lines(),
            server_task,
            next_id: 1,
        }
    }

    pub async fn send_raw(&mut self, msg: Value) {
        let mut line = serde_json::to_string(&msg).expect("serialize");
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .await
            .expect("write rpc");
        self.writer.flush().await.expect("flush rpc");
    }

    pub async fn send_request(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send_raw(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params
        }))
        .await;
        id
    }

    pub async fn read_msg(&mut self) -> Value {
        let line =
            tokio::time::timeout(std::time::Duration::from_secs(15), self.reader.next_line())
                .await
                .expect("rpc read timeout")
                .expect("rpc io")
                .expect("rpc eof");
        serde_json::from_str(&line).expect("parse rpc json")
    }

    /// Wait for response matching `expected_id`, collecting notifications and auto-answering
    /// inbound permission/elicitation requests via `on_request`.
    pub async fn call_with_handler<F>(
        &mut self,
        method: &str,
        params: Value,
        mut on_request: F,
    ) -> (Value, Vec<Value>)
    where
        F: FnMut(&str, &Value) -> Value,
    {
        let id = self.send_request(method, params).await;
        let mut notifications = Vec::new();
        loop {
            let msg = self.read_msg().await;
            if msg.get("method").is_none() && msg.get("id") == Some(&json!(id)) {
                return (msg, notifications);
            }
            if let Some(m) = msg.get("method").and_then(Value::as_str) {
                if let Some(req_id) = msg.get("id").cloned() {
                    let result = on_request(m, msg.get("params").unwrap_or(&Value::Null));
                    self.send_raw(json!({
                        "jsonrpc": "2.0",
                        "id": req_id,
                        "result": result
                    }))
                    .await;
                } else {
                    notifications.push(msg);
                }
            }
        }
    }

    pub async fn call(&mut self, method: &str, params: Value) -> (Value, Vec<Value>) {
        self.call_with_handler(method, params, |_, _| json!({}))
            .await
    }

    pub async fn shutdown(self) {
        drop(self.writer);
        let wait = std::time::Duration::from_secs(5);
        if let Ok(ended) = tokio::time::timeout(wait, self.server_task).await {
            ended.expect("join").expect("server");
        }
    }
}
