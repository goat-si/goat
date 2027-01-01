//! A whole host with a fake Aside and a fake Codex, and real HTTP /mcp as Aside uses it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, EngineDriver, InputMode, ModelSelection, ProjectText, ProviderConfigPatch,
    RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::auth::{ClientTokenMode, CreateClientTokenRequest};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineFactory;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_mcp_dispatch::{McpDispatch, McpSurface};
use serde_json::{Value, json};

pub struct Rig {
    pub host: Host,
    pub aside: FakeEngine,
    pub codex: FakeEngine,
    pub url: String,
    pub http: reqwest::Client,
    dir: Arc<tempfile::TempDir>,
    server: tokio::task::JoinHandle<()>,
}

/// What a tool answered: its result, and what GOAT told the caller beside it.
pub struct Answer {
    pub value: Value,
    pub notes: Vec<String>,
}

pub async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "timed out: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll (15 s cap) of host state; no fake child or deadline under test
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn engine(driver: EngineDriver) -> FakeEngine {
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    fake.set_driver(driver);
    fake
}

impl Rig {
    pub async fn new() -> Self {
        // The own temp folder of a Mac user is in /private/var, where the host makes no project.
        let root = if cfg!(unix) {
            "/tmp".into()
        } else {
            std::env::temp_dir()
        };
        Self::open(Arc::new(tempfile::tempdir_in(root).unwrap())).await
    }

    /// A host whose Aside account shares its threads, and a full token.
    pub async fn shared() -> (Self, String) {
        let rig = Self::new().await;
        let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
        rig.share(Some("true")).await;
        (rig, token)
    }

    /// The host again, with what the last one saved.
    pub async fn restart(self) -> Self {
        self.host.shutdown().await;
        self.server.abort();
        let Self {
            host, dir, server, ..
        } = self;
        let _ = server.await;
        drop(host);
        // The last tasks of the old host let go of the folder a moment later.
        let lock = Instant::now();
        loop {
            match LaneAStore::open(dir.path()) {
                Ok(store) => break drop(store),
                Err(error) => assert!(lock.elapsed() < Duration::from_secs(15), "{error:?}"),
            }
            // discipline-allow: test-fixed-sleep bounded poll (15 s cap) for the data folder's lock
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Self::open(dir).await
    }

    async fn open(dir: Arc<tempfile::TempDir>) -> Self {
        let path = dir.path().to_path_buf();
        let cwd = path.join("work");
        std::fs::create_dir_all(&cwd).unwrap();
        let options = HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            cwd.display().to_string(),
        )
        .with_peer_tools(Arc::new(McpDispatch));
        let (store, _) = LaneAStore::open(&path).unwrap();
        let (aside, codex) = (engine(EngineDriver::Aside), engine(EngineDriver::Codex));
        let factories = BTreeMap::from([
            (
                "aside".to_owned(),
                Arc::new(aside.clone()) as Arc<dyn EngineFactory>,
            ),
            (
                "codex".to_owned(),
                Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
            ),
        ]);
        let stall = StallRecorder::open(&path).unwrap();
        let host = Host::open_with_factories(options, Arc::new(store), factories, stall).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        host.set_mcp_url(url.clone());
        // Agents get another address than the programs outside GOAT, and Aside is one of those.
        host.set_agent_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.sandbox_probe().wait_settled().await; // Windows lists goat_run only after it.
        let app = goat2_host::mcp::router(Arc::new(McpSurface(host.clone())))
            .into_make_service_with_connect_info::<std::net::SocketAddr>();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            host,
            aside,
            codex,
            url,
            http: (reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .build())
            .unwrap(),
            dir,
            server,
        }
    }

    pub fn token(&self, mode: ClientTokenMode, scopes: Option<Vec<String>>) -> (String, String) {
        let made = (self.host.client_tokens())
            .create(CreateClientTokenRequest {
                label: "Aside".into(),
                mode: Some(mode),
                scopes,
                ttl_secs: Some(3600),
            })
            .unwrap();
        let id = self
            .host
            .client_tokens()
            .verify(&made.token)
            .unwrap()
            .token_id;
        (made.token, id)
    }

    /// The saved setting that lets Aside act as its thread.
    pub fn shares(&self) -> Option<String> {
        let account = self.host.provider_registry().instance("aside").unwrap();
        account.config.get("shareActiveThreadMcp").cloned()
    }

    /// Waits until Settings shows it as on or off.
    pub async fn shown(&self, on: bool) {
        eventually("the setting is shown", || {
            let list = self.host.current_providers();
            let entry = list.and_then(|list| list.into_iter().find(|e| e.driver == "aside"));
            entry.is_some_and(|entry| {
                let named = entry.config.iter().any(|key| key == "shareActiveThreadMcp");
                (entry.share_active_thread_mcp, named) == (on, on)
            })
        })
        .await;
    }

    pub async fn share(&self, value: Option<&str>) {
        self.set_account("aside", "shareActiveThreadMcp", value)
            .await;
    }

    /// Saves one setting of an Aside account as Settings > Providers does. It adds an account that is not there.
    pub async fn set_account(&self, account: &str, key: &str, value: Option<&str>) {
        let config = BTreeMap::from([(key.to_owned(), value.map(str::to_owned))]);
        self.host
            .command(ClientFrame::SetProviderInstance {
                req_id: "r".into(),
                client_request_id: goat2_host::util::new_token(),
                instance_id: account.into(),
                driver: "aside".into(),
                acp_agent_id: None,
                enabled: true,
                display_name: None,
                config: ProviderConfigPatch(config),
                environment: Vec::new(),
                create_only: false,
                machine: None,
            })
            .await
            .unwrap();
    }

    pub async fn start(&self, instance: &str, key: &str) -> ThreadId {
        let id = self
            .host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                project_id: None,
                req_id: "r".into(),
                client_request_id: format!("start-{key}"),
                kind: ThreadKind::User,
                title: Some(key.into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: instance.into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some(self.dir.path().join("work").display().to_string()),
                text: Some("go".into()),
                mode: None,
                workspace_strategy: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();
        self.runs(&id).await;
        id
    }

    /// An Aside worker as GOAT makes one: a Codex agent dispatches it with task.create.
    pub async fn worker(&self, key: &str) -> ThreadId {
        let parent = self.start("codex", &format!("parent-{key}")).await;
        self.worker_of(&parent, "aside", key).await
    }

    pub async fn worker_of(&self, parent: &ThreadId, account: &str, key: &str) -> ThreadId {
        let task = json!({
            "task": "look",
            "target": { "providerInstanceId": account, "model": "test-model" },
            "clientRequestId": key,
        });
        let child = self
            .call(&agent_token(&self.codex, parent), "task.create", task)
            .await;
        assert_eq!(child["status"], "ok", "{child}");
        let child = ThreadId::from(child["value"]["childThreadId"].as_str().unwrap());
        self.runs(&child).await;
        child
    }

    pub async fn say(&self, thread: &ThreadId, text: &str, mode: InputMode) {
        self.host
            .command(ClientFrame::SendInput {
                req_id: "r".into(),
                client_request_id: goat2_host::util::new_token(),
                thread_id: thread.clone(),
                text: text.into(),
                mode,
                attachments: None,
                context_records: None,
                machine: None,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await
            .unwrap();
    }

    pub async fn project(&self) -> String {
        let root = self.dir.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let made = self
            .host
            .command(ClientFrame::CreateProject {
                req_id: "r".into(),
                client_request_id: "project".into(),
                title: ProjectText::parse("Project").unwrap(),
                workspace_root: Some(ProjectText::parse(&root.display().to_string()).unwrap()),
                create_workspace_root_if_missing: Some(false),
                default_model_selection: None,
                scripts: None,
                machine: None,
            })
            .await
            .unwrap();
        made.project_created.unwrap().project.id.to_string()
    }

    /// Changes host settings by their saved names.
    pub fn update_settings(&self, change: impl FnOnce(&mut goat2_contracts::HostSettings)) {
        self.host.settings_store().update(change).unwrap();
    }

    pub fn data_dir(&self) -> std::path::PathBuf {
        self.dir.path().to_path_buf()
    }

    pub fn active_run(&self, id: &ThreadId) -> Option<String> {
        let runtime = self.host.runtime_of(id)?;
        runtime.active_run.map(|run| run.to_string())
    }

    pub async fn runs(&self, id: &ThreadId) {
        eventually("the turn runs", || self.active_run(id).is_some()).await;
    }

    pub async fn finish(&self, id: &ThreadId) {
        assert!(self.aside.finish_turn(id, "done"));
        eventually("the turn ended", || self.active_run(id).is_none()).await;
    }

    /// What the thread reported to its parent.
    pub fn reported(&self, id: &ThreadId) -> Option<String> {
        Some(self.host.runtime_of(id)?.report?.1)
    }

    /// The id GOAT gave the running turn of this thread, as Aside has it from its message.
    pub fn goat_turn(&self, thread: &ThreadId) -> String {
        self.aside.goat_turn(thread).expect("the turn has an id")
    }

    /// Any request, as Aside sends it. Answers the session id GOAT gave and the JSON body.
    pub async fn rpc(
        &self,
        token: &str,
        method: &str,
        params: Value,
        headers: &[(&str, &str)],
    ) -> (Option<String>, Value) {
        let mut request = self
            .http
            .post(&self.url)
            .bearer_auth(token)
            .header("accept", "application/json, text/event-stream")
            .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params }));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let answer = request.send().await.unwrap();
        let session = answer.headers().get("mcp-session-id");
        let session = session.map(|id| id.to_str().unwrap().to_owned());
        (session, answer.json().await.unwrap())
    }

    pub async fn tool(
        &self,
        token: &str,
        tool: &str,
        arguments: Value,
        headers: &[(&str, &str)],
    ) -> Answer {
        let params = json!({ "name": tool, "arguments": arguments });
        let (_, answer) = self.rpc(token, "tools/call", params, headers).await;
        let content = answer["result"]["content"].as_array().expect("content");
        let texts: Vec<&str> = content.iter().filter_map(|c| c["text"].as_str()).collect();
        let value = goat2_contracts::untrusted::untrusted_tool_json_text(texts[0]);
        Answer {
            value: serde_json::from_str(value).unwrap(),
            notes: texts[1..].iter().map(|note| (*note).to_owned()).collect(),
        }
    }

    /// A call that names no turn.
    pub async fn call(&self, token: &str, path: &str, args: Value) -> Value {
        let arguments = json!({ "path": path, "args": args });
        self.tool(token, "goat_call", arguments, &[]).await.value
    }

    /// A call that names a turn.
    pub async fn call_in(&self, token: &str, goat_turn: &str, path: &str, args: Value) -> Value {
        let arguments = json!({ "path": path, "args": args, "goatTurn": goat_turn });
        self.tool(token, "goat_call", arguments, &[]).await.value
    }

    /// [Self::call_in] for a call that works.
    pub async fn ok_in(&self, token: &str, goat_turn: &str, path: &str, args: Value) -> Value {
        let ok = self.call_in(token, goat_turn, path, args).await;
        assert_eq!(ok["status"], "ok", "{path}: {ok}");
        ok
    }

    pub async fn reports(&self, token: &str, goat_turn: &str, summary: &str) {
        self.ok_in(token, goat_turn, "thread.report_result", report(summary))
            .await;
    }

    /// Opens a connection as this client and answers the session id GOAT gave it.
    pub async fn connect(&self, token: &str, client: &str) -> Option<String> {
        let params = json!({ "protocolVersion": "2025-11-25", "capabilities": {},
            "clientInfo": { "name": client, "version": "1" } });
        self.rpc(token, "initialize", params, &[]).await.0
    }

    pub async fn tools(&self, token: &str, session: Option<&str>) -> Vec<Value> {
        let session: Vec<_> = (session.into_iter())
            .map(|id| ("mcp-session-id", id))
            .collect();
        let (_, answer) = self.rpc(token, "tools/list", json!({}), &session).await;
        answer["result"]["tools"].as_array().unwrap().clone()
    }

    /// Every tool that needs a thread is refused as it is for any program outside GOAT.
    pub async fn is_outside(&self, token: &str, when: &str) {
        self.is_outside_with(token, None, &[], when).await;
    }

    pub async fn is_outside_with(
        &self,
        token: &str,
        goat_turn: Option<&str>,
        headers: &[(&str, &str)],
        when: &str,
    ) {
        for (path, args) in [
            ("thread.report_result", report("outside")),
            (
                "task.create",
                json!({ "task": "x", "clientRequestId": "outside" }),
            ),
            ("code.run", json!({ "code": "return 1" })),
            ("screen.run", json!({ "code": "1 + 1" })),
        ] {
            let mut arguments = json!({ "path": path, "args": args });
            if let Some(id) = goat_turn {
                arguments["goatTurn"] = json!(id);
            }
            let refused = self.tool(token, "goat_call", arguments, headers).await;
            assert_eq!(
                refused.value["error"]["reason"], "thread_credential_required",
                "{when}: {path}: {}",
                refused.value
            );
        }
    }

    /// The id names no running turn: nothing runs, and the answer names no other id.
    pub async fn is_no_turn(&self, token: &str, goat_turn: Value, when: &str) {
        let threads = self.host.store().cards().len();
        for (path, args) in [
            ("provider.list", json!({})),
            ("thread.report_result", report("no turn")),
            (
                "thread.launch",
                json!({ "title": "no turn", "clientRequestId": "no-turn" }),
            ),
            ("code.run", json!({ "code": "return 1" })),
        ] {
            let arguments = json!({ "path": path, "args": args, "goatTurn": goat_turn });
            let refused = self.tool(token, "goat_call", arguments, &[]).await.value;
            assert_eq!(
                refused["error"]["reason"], "goat_turn_invalid",
                "{when}: {path}: {refused}"
            );
            assert!(!refused.to_string().contains("goat-turn-"), "{refused}");
        }
        assert_eq!(self.host.store().cards().len(), threads, "{when}");
    }
}

/// The per-thread token the host gave the agent of this thread.
pub fn agent_token(engine: &FakeEngine, id: &ThreadId) -> String {
    let token = engine.calls().into_iter().find_map(|call| match call {
        FakeCall::Start {
            thread_id,
            mcp_token,
            ..
        } if thread_id == *id => Some(mcp_token),
        _ => None,
    });
    token.expect("the thread's engine started")
}

pub fn report(summary: &str) -> Value {
    json!({ "outcome": "succeeded", "summary": summary })
}
