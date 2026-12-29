//! Shared loopback server and authenticated callers for the HTTP MCP suites.
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BotId, ClientFrame, ModelSelection, ProjectId, RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host::api::{McpHost, WsHost};
use goat2_host::core::Host;
use goat2_host::engine::fake::{FakeCall, FakeEngine};
use goat2_host::http_guard::McpChallengeStore;
use goat2_host_mcp_dispatch::HostMcp as _;
use serde_json::{Value, json};
use tokio::net::TcpListener;

pub struct McpServer {
    pub host: Host,
    pub fake: FakeEngine,
    mcp_url: String,
    server_task: tokio::task::JoinHandle<()>,
    token_timeout_message: &'static str,
}

impl McpServer {
    pub async fn serve(host: Host, fake: FakeEngine, token_timeout_message: &'static str) -> Self {
        let router = goat2_host::mcp::router_with_challenge_store(
            Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())),
            Arc::new(McpChallengeStore::new()),
            false,
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mcp_url = format!("http://{addr}/mcp");
        host.set_mcp_url(mcp_url.clone());
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        host.start(&[]).await.unwrap();
        Self {
            host,
            fake,
            mcp_url,
            server_task,
            token_timeout_message,
        }
    }

    pub async fn client(&self, id: &ThreadId) -> McpClient {
        let token = live_token(&self.host, &self.fake, id, self.token_timeout_message).await;
        McpClient {
            url: self.mcp_url.clone(),
            token,
        }
    }

    pub async fn shutdown(self) {
        self.server_task.abort();
        let _ = self.server_task.await;
        self.host.shutdown().await;
    }
}

pub struct ThreadSpec {
    pub kind: ThreadKind,
    pub title: String,
    pub bot_id: Option<BotId>,
    pub parent: Option<ThreadId>,
    pub project_id: Option<ProjectId>,
}

impl ThreadSpec {
    pub fn user(key: &str) -> Self {
        Self {
            kind: ThreadKind::User,
            title: format!("thread-{key}"),
            bot_id: None,
            parent: None,
            project_id: None,
        }
    }

    pub async fn start(
        self,
        host: &Host,
        req_id: &str,
        cwd: &Path,
        runtime_mode: Option<RuntimeMode>,
    ) -> ThreadId {
        let resp = host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: req_id.into(),
                client_request_id: format!("start-{req_id}"),
                kind: self.kind,
                title: Some(self.title),
                bot_id: self.bot_id,
                parent: self.parent,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6-astra".into(),
                    options: None,
                }),
                runtime_mode,
                cwd: Some(cwd.display().to_string()),
                text: Some("boot".into()),
                mode: None,
                workspace_strategy: None,
                project_id: self.project_id,
            })
            .await
            .unwrap();
        resp.thread_id.expect("threadId")
    }
}

pub async fn live_token(
    host: &Host,
    fake: &FakeEngine,
    id: &ThreadId,
    timeout_message: &str,
) -> String {
    let start = Instant::now();
    loop {
        if let Some(token) = fake.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        }) && let Some(grant) = host.mcp().grant(&token)
            && host.mcp().caller(&grant).await.is_ok()
        {
            return token;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{timeout_message}"
        );
        // discipline-allow: test-fixed-sleep poll for the in-process engine token and active host grant
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[derive(Clone)]
pub struct McpClient {
    url: String,
    pub token: String,
}

impl McpClient {
    pub async fn rpc(&self, method: &str, params: Value) -> Value {
        let res = reqwest::Client::new()
            .post(&self.url)
            .bearer_auth(&self.token)
            .header("accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": method,
                "params": params
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(res.status().as_u16(), 200);
        let body: Value = res.json().await.unwrap();
        assert!(body.get("error").is_none(), "JSON-RPC error: {body}");
        body["result"].clone()
    }

    async fn tool(&self, name: &str, arguments: Value) -> Value {
        let result = self
            .rpc(
                "tools/call",
                json!({ "name": name, "arguments": arguments }),
            )
            .await;
        let text = result["content"][0]["text"]
            .as_str()
            .expect("MCP tool text response");
        serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text))
            .expect("JSON surface envelope")
    }

    pub async fn call(&self, path: &str, args: Value) -> Value {
        self.tool("goat_call", json!({ "path": path, "args": args }))
            .await
    }

    pub async fn describe(&self, args: Value) -> Value {
        self.tool("goat_describe", args).await
    }
}
