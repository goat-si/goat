//! The native Muse driver against `goat2-fake-muse`, through the public engine traits.

mod agents;
mod commands;
mod goals;
mod lifecycle;
mod modes;
mod skills;

use std::path::PathBuf;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, InputId, ModelSelection, RunId, RuntimeMode, ThreadId, TurnItem, TurnItemBody,
};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineInputKind, LaunchSpec,
    McpEndpoint, ProviderTarget, SessionSpec, TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};

use super::MuseFactory;

const WAIT: Duration = Duration::from_secs(10);

fn fake_muse() -> PathBuf {
    let test = std::env::current_exe().unwrap();
    test.parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(if cfg!(windows) {
            "goat2-fake-muse.exe"
        } else {
            "goat2-fake-muse"
        })
}

/// One scripted fake Muse in its own folder, removed at the end.
struct Fixture {
    root: PathBuf,
    binary: PathBuf,
    args: Vec<String>,
}

impl Fixture {
    /// The params of every `method` request the driver wrote.
    fn sent(&self, method: &str) -> Vec<Value> {
        (std::fs::read_to_string(self.root.join("frames.jsonl"))
            .unwrap()
            .lines())
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|frame| frame["method"] == method)
        .map(|mut frame| frame["params"].take())
        .collect()
    }

    fn new(scenario: Value) -> Self {
        let root = std::env::temp_dir().join(format!("muse-msp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("scenario.json"), scenario.to_string()).unwrap();
        Self {
            root,
            binary: fake_muse(),
            args: Vec::new(),
        }
    }

    fn target(&self) -> ProviderTarget {
        let path = |name: &str| self.root.join(name).to_string_lossy().into_owned();
        ProviderTarget {
            instance_id: "muse".into(),
            launch: Some(LaunchSpec {
                binary: Some(self.binary.clone()),
                args: self.args.clone(),
                env: [
                    ("GOAT2_FAKE_MUSE_SCENARIO".into(), path("scenario.json")),
                    ("GOAT2_FAKE_MUSE_LOG".into(), path("frames.jsonl")),
                    ("MUSE_TEST_TOKEN".into(), SECRET.into()),
                ]
                .into(),
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }

    fn engine(&self, mode: RuntimeMode) -> EngineConfig {
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "muse".into(),
            model_selection: model("muse-a"),
            runtime_mode: mode,
            cwd: self.root.to_string_lossy().into_owned(),
        }
    }

    fn spec(&self, mode: RuntimeMode) -> SessionSpec {
        let mcp = McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "mcp-bearer-token".into(),
        };
        SessionSpec::new(ThreadId::from("thread"), self.engine(mode), mcp)
            .with_instance(Some(self.target()))
    }

    async fn start(&self, mode: RuntimeMode) -> EngineHandle {
        MuseFactory::new().start(self.spec(mode)).await.unwrap()
    }

    /// The params of every logged frame of `method`.
    fn frames(&self, method: &str) -> Vec<Value> {
        std::fs::read_to_string(self.root.join("frames.jsonl"))
            .unwrap_or_default()
            .split_inclusive('\n')
            .filter(|line| line.ends_with('\n'))
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|frame| frame["method"] == method)
            .map(|mut frame| frame["params"].take())
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// In the launch environment, so every event must hide it.
const SECRET: &str = "launch-secret-8842";

fn model(id: &str) -> ModelSelection {
    ModelSelection {
        instance_id: "muse".into(),
        model: id.into(),
        options: None,
    }
}

fn settings(mode: RuntimeMode) -> TurnSettings {
    TurnSettings::new(model("muse-a"), mode).with_run_id(Some(RunId::from("run-1")))
}

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: InputId::from("input"),
        text: text.into(),
        attachments: vec![],
    }]
}

fn frame(method: &str, params: Value) -> Value {
    let mut all = json!({ "sessionId": "$sessionId", "turnId": "$turnId" });
    all.as_object_mut()
        .unwrap()
        .extend(params.as_object().unwrap().clone());
    json!({ "method": method, "params": all })
}

fn item(method: &str, id: &str, kind: &str, status: &str, revision: u32, extra: Value) -> Value {
    let mut item = json!({
        "itemId": id, "turnId": "$turnId", "kind": kind, "status": status, "revision": revision,
    });
    item.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    frame(method, json!({ "item": item }))
}

fn completed() -> Value {
    frame("turn/completed", json!({ "terminal": "completed" }))
}

async fn start_turn(handle: &EngineHandle, text: &str, mode: RuntimeMode) -> String {
    match handle
        .session
        .start_turn(input(text), &settings(mode))
        .await
    {
        TurnStartResult::Accepted { turn_id } => turn_id,
        other => panic!("turn was not accepted: {other:?}"),
    }
}

/// Every event up to and including the first that `last` accepts.
async fn until(handle: &mut EngineHandle, last: impl Fn(&EngineEvent) -> bool) -> Vec<EngineEvent> {
    let mut events = Vec::new();
    loop {
        let next = tokio::time::timeout(WAIT, handle.events.recv()).await;
        let Ok(Some(event)) = next else {
            panic!("the expected event never came, after {events:#?}");
        };
        let done = last(&event);
        events.push(event);
        if done {
            return events;
        }
    }
}

fn finished(event: &EngineEvent) -> bool {
    matches!(event, EngineEvent::TurnFinished { .. })
}

fn started_item(event: &EngineEvent) -> Option<&TurnItem> {
    match event {
        EngineEvent::ItemStarted { item, .. } => Some(item),
        _ => None,
    }
}

fn completed_item(event: &EngineEvent) -> Option<&TurnItem> {
    match event {
        EngineEvent::ItemCompleted { item, .. } => Some(item),
        _ => None,
    }
}

fn subagent_id(item: &TurnItem) -> Option<&str> {
    match &item.body {
        TurnItemBody::Subagent { subagent_id, .. } => Some(subagent_id.as_str()),
        _ => None,
    }
}
