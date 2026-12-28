//! One thread's fake agent (`src/bin/acp_mock_agent.rs`) that plays a script, for tests of a session's requests.
#![allow(dead_code)] // reason: each test binary uses its own part

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    EngineConfig, EngineRef, ModelSelection, RequestOutcome, RuntimeMode, ThreadId, TurnItemBody,
};
use goat2_engine_acp::registry::RegistryAgentFlavor;
use goat2_engine_acp::{AcpEngineFactory, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{
    EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineInputKind, McpEndpoint,
    RequestAnswer, SessionSpec, TurnOutcome, TurnSettings,
};
use serde_json::{Value, json};

pub const PERMISSION: &str = "session/request_permission";
pub const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");

/// One thread's agent, whose script can change between two of its processes.
pub struct Agent {
    pub dir: tempfile::TempDir,
    pub factory: AcpEngineFactory,
    pub mode: RuntimeMode,
}

impl Agent {
    pub fn new(agent_id: &str, mode: RuntimeMode) -> Self {
        Self::with(agent_id, mode, |flavor| flavor)
    }

    pub fn with(
        agent_id: &str,
        mode: RuntimeMode,
        flavor: impl FnOnce(RegistryAgentFlavor) -> RegistryAgentFlavor,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let command = LaunchCommand::new(MOCK, Vec::<String>::new())
            .env(
                "GOAT_ACP_SCRIPT",
                dir.path().join("script").to_str().unwrap(),
            )
            .env(
                "GOAT_ACP_REQUEST_LOG_PATH",
                dir.path().join("log").to_str().unwrap(),
            );
        let flavor = flavor(RegistryAgentFlavor::new(agent_id, command, false));
        let factory = AcpEngineFactory::new(Arc::new(flavor)).with_mcp_bridge(
            McpBridgeCommand::new("/goat2-test/bridge", Vec::<String>::new()),
        );
        Self { dir, factory, mode }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub fn plays(&self, steps: &[Value]) {
        let lines: Vec<String> = steps.iter().map(Value::to_string).collect();
        std::fs::write(self.path("script"), lines.join("\n")).unwrap();
    }

    pub async fn start(&self, resume: Option<EngineRef>) -> EngineHandle {
        let mut spec = SessionSpec::new(
            ThreadId::new("thread"),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "agent".into(),
                model_selection: selection(),
                runtime_mode: self.mode.clone(),
                cwd: self.dir.path().display().to_string(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "test-token".into(),
            },
        );
        spec.resume = resume;
        self.factory.start(spec).await.expect("start")
    }

    pub async fn go(&self, handle: &EngineHandle) {
        let input = EngineInput {
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            kind: EngineInputKind::Prompt,
            input_id: "in-1".into(),
            text: "go".into(),
            attachments: vec![],
        };
        handle
            .session
            .start_turn(
                vec![input],
                &TurnSettings::new(selection(), self.mode.clone()),
            )
            .await;
    }

    /// The first process asks `request`, and ends while it is open. Its key and session.
    pub async fn ends_while_asking(&self, method: &str, request: &Value) -> (String, EngineRef) {
        let go = self.path("asked");
        self.plays(&[
            json!({"requestAsync": method, "params": request, "silent": true}),
            json!({"waitFor": go.to_str().unwrap()}),
            json!({"exit": 3}),
        ]);
        let mut handle = self.start(None).await;
        let session = handle.engine_ref.clone();
        self.go(&handle).await;
        let key = until(&mut handle, |event| match event {
            EngineEvent::RequestOpened { key, .. } => Some(key.clone()),
            _ => None,
        })
        .await;
        std::fs::write(&go, "").unwrap();
        until(&mut handle, |event| {
            matches!(event, EngineEvent::Exited { .. }).then_some(())
        })
        .await;
        (key, session)
    }
}

pub fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: "agent".into(),
        model: "default".into(),
        options: None,
    }
}

pub async fn next(handle: &mut EngineHandle) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(20), handle.events.recv())
        .await
        .expect("event in time")
        .expect("event")
}

pub async fn until<T>(
    handle: &mut EngineHandle,
    mut found: impl FnMut(&EngineEvent) -> Option<T>,
) -> T {
    loop {
        if let Some(value) = found(&next(handle).await) {
            return value;
        }
    }
}

pub async fn rest(handle: &mut EngineHandle) -> (Vec<EngineEvent>, TurnOutcome) {
    let mut events = Vec::new();
    loop {
        let event = next(handle).await;
        let outcome = match &event {
            EngineEvent::TurnFinished { outcome, .. } => Some(outcome.clone()),
            _ => None,
        };
        events.push(event);
        if let Some(outcome) = outcome {
            return (events, outcome);
        }
    }
}

pub fn text(events: &[EngineEvent]) -> String {
    let deltas = events.iter().filter_map(|event| match event {
        EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
        _ => None,
    });
    deltas.collect()
}

pub fn notices(events: &[EngineEvent]) -> Vec<String> {
    let items = events.iter().filter_map(|event| match event {
        EngineEvent::ItemCompleted { item, .. } => match &item.body {
            TurnItemBody::SystemNotice { message, .. } => Some(message.clone()),
            _ => None,
        },
        _ => None,
    });
    items.collect()
}

pub fn opened(event: &EngineEvent) -> Option<String> {
    match event {
        EngineEvent::RequestOpened { key, .. } | EngineEvent::SessionRequestOpened { key, .. } => {
            Some(key.clone())
        }
        _ => None,
    }
}

pub fn closed(events: &[EngineEvent], wanted: &str) -> bool {
    events
        .iter()
        .any(|event| matches!(event, EngineEvent::RequestClosed { key } if key == wanted))
}

pub fn answer(outcome: RequestOutcome) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: None,
    }
}

pub fn command_request(call: &str, command: &str) -> Value {
    json!({
        "sessionId": "$SESSION",
        "toolCall": {"toolCallId": call, "title": "Run it", "kind": "execute",
            "rawInput": {"command": command}},
        "options": [
            {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
            {"optionId": "no", "name": "Reject", "kind": "reject_once"}
        ]
    })
}
