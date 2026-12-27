//! Host formatting and selected Claude-instance skills at the actual stream-json boundary.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;
use std::{collections::BTreeMap, path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use goat2_contracts::{
    BotFace, ClientFrame, InputMode, ModelSelection, ProviderCapabilities, ProviderProbeResult,
    ThreadId,
};
use goat2_engine_api::{EngineError, EngineFactory, EngineHandle, SessionSpec};
use goat2_engine_claude::{ClaudeEngineFactory, ClaudeEngineOptions};
use goat2_host::{
    api::{McpHost, SurfaceResult, WsHost, thread_start_input, thread_start_target},
    core::{Host, HostOptions},
    engine::fake::{FakeCall, FakeEngine, FakeScript},
    stall::StallRecorder,
    store::LaneAStore,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

struct ClaudeWithProbe(ClaudeEngineFactory);
#[async_trait]
impl EngineFactory for ClaudeWithProbe {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.0.start(spec).await
    }
    fn capabilities(&self) -> ProviderCapabilities {
        self.0.capabilities()
    }
    async fn probe(&self) -> Result<ProviderProbeResult, EngineError> {
        Ok(serde_json::from_value(json!({"installed":true,"version":"1.0","status":"ready","auth":{"status":"authenticated"},"models":[{"slug":"claude-sonnet-5-5","name":"Claude","isCustom":false,"isDefault":true}],"checkedAt":"2026-12-01T00:00:00Z"})).unwrap())
    }
}

struct World {
    host: Host,
    parent: FakeEngine,
    frames: mpsc::UnboundedReceiver<Value>,
    dir: tempfile::TempDir,
}
impl World {
    async fn new() -> Self {
        Self::new_with_discovery(true).await
    }
    async fn new_with_discovery(discovery: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let workspace = root.join("workspace");
        let private = root.join("data/provider-homes/claude-private");
        std::fs::create_dir_all(workspace.join(".agents/skills/review")).unwrap();
        std::fs::write(
            workspace.join(".agents/skills/review/SKILL.md"),
            "---\nname: review\n---\nHOST_REVIEW_SHOULD_NOT_APPEAR",
        )
        .unwrap();
        std::fs::create_dir_all(private.join("skills/review")).unwrap();
        std::fs::write(
            private.join("skills/review/SKILL.md"),
            "---\nname: review\ndisable-model-invocation: true\n---\nPRIVATE_REVIEW",
        )
        .unwrap();
        std::fs::create_dir_all(private.join("skills/finish")).unwrap();
        std::fs::write(
            private.join("skills/finish/SKILL.md"),
            "---\nname: finish\n---\nFINISH",
        )
        .unwrap();
        let script = root.join("wire.ndjson");
        std::fs::write(
            &script,
            concat!(
                "{\"type\":\"transcript_start\",\"scenario\":\"host_skill\"}\n",
                "{\"type\":\"expect_wire\",\"label\":\"prompt\",\"frame\":{\"type\":\"user\"}}\n",
                "{\"type\":\"expect_wire\",\"label\":\"hold\",\"frame\":{\"type\":\"user\"}}\n"
            ),
        )
        .unwrap();
        let binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-host-fake-claude"));
        let (tx, frames) = mpsc::unbounded_channel();
        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = binary;
        options.launch.env = vec![(
            "GOAT2_FAKE_CLAUDE_SCRIPT".into(),
            script.display().to_string(),
        )];
        if !discovery {
            options.launch.env.push(("HOME".into(), String::new()));
            options
                .launch
                .env
                .push(("USERPROFILE".into(), String::new()));
        }
        options.write_hook = Some(Arc::new(move |line| {
            if let Ok(v) = serde_json::from_str(line) {
                let _ = tx.send(v);
            }
        }));
        let parent = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..Default::default()
        });
        parent.set_probe(Ok(serde_json::from_value(json!({"installed":true,"version":"1.0","status":"ready","auth":{"status":"authenticated"},"models":[{"slug":"gpt-6.1-terra","name":"Codex","isCustom":false,"isDefault":true}],"checkedAt":"2026-12-01T00:00:00Z"})).unwrap()));
        let data = root.join("data");
        let (store, _) = LaneAStore::open(&data).unwrap();
        let mut opts = HostOptions::new(
            data.clone(),
            1,
            "token".into(),
            workspace.display().to_string(),
        );
        opts.bot_runtime = Some(goat2_host::bot::runtime::BotService::FACTORY);
        opts.skills_home_dir = Some(root.join("host-home"));
        opts.bot_guards.ack_after = Duration::from_secs(300);
        opts.bot_guards.fixed_after = Duration::from_secs(600);
        let host = Host::open_with_factories(
            opts,
            Arc::new(store),
            BTreeMap::from([
                (
                    "claudeAgent".into(),
                    Arc::new(ClaudeWithProbe(ClaudeEngineFactory::new(options)))
                        as Arc<dyn EngineFactory>,
                ),
                (
                    "codex".into(),
                    Arc::new(parent.clone()) as Arc<dyn EngineFactory>,
                ),
            ]),
            StallRecorder::open(&data).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        host.command(ClientFrame::SetProviderInstance {
            create_only: false,
            machine: None,
            req_id: "provider".into(),
            client_request_id: "private".into(),
            instance_id: "claude-private".into(),
            driver: "claudeAgent".into(),
            acp_agent_id: None,
            enabled: true,
            display_name: None,
            config: Default::default(),
            environment: vec![],
        })
        .await
        .unwrap();
        host.command(ClientFrame::RefreshProviders {
            machine: None,
            cwd: None,
            req_id: "refresh".into(),
            client_request_id: "refresh".into(),
            instance_id: None,
            refresh_models: Some(true),
        })
        .await
        .unwrap();
        Self {
            host,
            parent,
            frames,
            dir,
        }
    }
    async fn bot(&self, instance: &str, model: &str) -> ThreadId {
        self.host
            .command(ClientFrame::CreateBot {
                runtime_mode: None,
                machine: None,
                req_id: "bot".into(),
                client_request_id: "bot".into(),
                name: "Test Bot".into(),
                purpose: "test".into(),
                face: BotFace {
                    shape: "circle".into(),
                    color: "blue".into(),
                    goat: false,
                    image_url: None,
                    image_crop: None,
                },
                model_selection: ModelSelection {
                    instance_id: instance.into(),
                    model: model.into(),
                    options: None,
                },
                approved_fallbacks: None,
                final_confirm: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap()
    }
    async fn send(&self, id: &ThreadId, text: &str) {
        self.host
            .command(ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "send".into(),
                client_request_id: "send".into(),
                thread_id: id.clone(),
                text: text.into(),
                attachments: None,
                mode: InputMode::Followup,
                workspace_strategy: None,
                expected_pool_owner: None,
                model_override: None,
                quoted_message: None,
            })
            .await
            .unwrap();
    }
    async fn wire(&mut self) -> Value {
        // initialize is evidence that the child has started before the prompt deadline begins.
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let frame = self.frames.recv().await.unwrap();
                if frame["request"]["subtype"] == "initialize" {
                    break;
                }
            }
        })
        .await
        .expect("fake did not initialize");
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let frame = self.frames.recv().await.unwrap();
                if frame["type"] == "user" {
                    break frame["message"]["content"].clone();
                }
            }
        })
        .await
        .expect("fake did not receive prompt")
    }
    fn assert_wire(&self, content: &Value) {
        let blocks = content.as_array().expect("native command blocks");
        assert_eq!(blocks.last().unwrap()["text"], "/finish");
        let leading = blocks[0]["text"].as_str().unwrap();
        assert!(
            leading.contains(&format!(
                "/review [The user invoked this skill. Follow the instructions at: {}]",
                self.dir
                    .path()
                    .join("data/provider-homes/claude-private/skills/review/SKILL.md")
                    .display()
            )),
            "{leading}"
        );
        assert!(
            !leading.contains("HOST_REVIEW_SHOULD_NOT_APPEAR"),
            "{leading}"
        );
        assert!(leading.contains("한글"), "{leading}");
    }
}

#[tokio::test]
async fn bot_private_instance_collision_and_formatter_reach_claude_wire() {
    let mut w = World::new().await;
    let bot = w.bot("claude-private", "claude-sonnet-5-5").await;
    w.send(&bot, "## 한글 $review $finish").await;
    let content = w.wire().await;
    w.assert_wire(&content);
    let leading = content[0]["text"].as_str().unwrap();
    assert!(
        leading.contains("## Current message\n\\## 한글 /review"),
        "{leading}"
    );
    w.host.shutdown().await;
}

#[tokio::test]
async fn bot_padded_authored_text_reaches_claude_normally() {
    let mut w = World::new().await;
    let bot = w.bot("claude-private", "claude-sonnet-5-5").await;
    w.send(&bot, "  plain 한글 message \n").await;
    let content = w.wire().await;
    let text = content.as_str().expect("ordinary bot message remains text");
    assert!(text.contains("plain 한글 message"));
    w.host.shutdown().await;
}

#[tokio::test]
async fn punctuation_and_currency_follow_shared_dispatch_grammar() {
    let mut w = World::new().await;
    let bot = w.bot("claude-private", "claude-sonnet-5-5").await;
    w.send(&bot, "$review. €finish").await;
    let content = w.wire().await;
    let blocks = content.as_array().unwrap();
    assert_eq!(blocks.last().unwrap()["text"], "/finish");
    let leading = blocks[0]["text"].as_str().unwrap();
    assert!(leading.contains("HOST_REVIEW_SHOULD_NOT_APPEAR"));
    assert!(leading.contains("$review."));
    w.host.shutdown().await;
}

#[tokio::test]
async fn unavailable_discovery_keeps_host_skill_and_ordinary_bot_message() {
    let mut w = World::new_with_discovery(false).await;
    let bot = w.bot("claude-private", "claude-sonnet-5-5").await;
    w.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: Some(vec![goat2_contracts::ComposerContextRecord::App {
                mention_id: "context-test".into(),
                app_bundle_id: "example.context-test".into(),
                name: None,
            }]),
            req_id: "send".into(),
            client_request_id: "send".into(),
            thread_id: bot.clone(),
            text: "ordinary $review".into(),
            attachments: None,
            mode: InputMode::Followup,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let content = w.wire().await;
    let text = content.as_str().expect("ordinary text frame");
    assert!(text.contains("HOST_REVIEW_SHOULD_NOT_APPEAR"));
    assert!(text.contains("ordinary $review"));
    assert!(text.contains("example.context-test"));
    w.host.shutdown().await;
}

#[tokio::test]
async fn worker_brief_preserves_authored_skill_range_on_claude_wire() {
    let mut w = World::new().await;
    let bot = w.bot("codex", "gpt-6.1-terra").await;
    w.send(&bot, "delegate").await;
    let token = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Some(token) = w.parent.calls().into_iter().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == bot => Some(mcp_token),
                _ => None,
            }) {
                break token;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let grant = w.host.mcp().grant(&token).unwrap();
    let caller = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(c) = w.host.mcp().caller(&grant).await {
                break c;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let mut args = thread_start_input("한글 $review $finish\n");
    let mut target = thread_start_target();
    target.provider_instance_id = Some("claude-private".into());
    target.model = Some("claude-sonnet-5-5".into());
    args.target = Some(target);
    let started = w.host.mcp().thread_start(&caller, args).await;
    assert!(matches!(started, SurfaceResult::Ok { .. }), "{started:?}");
    let content = w.wire().await;
    w.assert_wire(&content);
    let leading = content[0]["text"].as_str().unwrap();
    assert!(
        leading.contains("This work came in through GOAT"),
        "{leading}"
    );
    w.host.shutdown().await;
}
