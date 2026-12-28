//! How a prompt that ends badly ends its turn: a content policy stop, and the one error text that is
//! sent again.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    EngineConfig, EngineDriver, ModelSelection, ProviderFailure, ProviderInstanceId, RunId,
    RuntimeMode, ThreadId, TurnItemBody,
};
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, McpEndpoint,
    POLICY_REFUSAL, SendGate, SendPermit, SendRefused, SessionSpec, SteerResult, TurnOutcome,
    TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};

const CATCH_ALL: &str = "ConnectError: [invalid_argument] Error";

struct Flavor(Vec<(String, String)>);

impl AcpFlavor for Flavor {
    fn driver(&self) -> &str {
        "acpRegistry"
    }
    fn engine_driver(&self) -> EngineDriver {
        EngineDriver::AcpRegistry {
            agent_id: "mock".into(),
        }
    }
    fn launch(&self, _spec: &SessionSpec) -> Result<LaunchCommand, EngineError> {
        let program = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");
        let mut command = LaunchCommand::new(program, Vec::<String>::new());
        command.env = self.0.clone();
        Ok(command)
    }
    fn steers_with_prompt(&self, _init: &goat2_engine_acp::wire::InitializeInfo) -> bool {
        true
    }
}

/// Answers each write with the next verdict, then allows.
struct Gate(Mutex<VecDeque<bool>>);

/// Allows the first write, says when the second asks, and never answers it.
#[derive(Default)]
struct Stuck {
    asked: AtomicUsize,
    second: tokio::sync::Notify,
}

#[async_trait]
impl SendGate for Stuck {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        if self.asked.fetch_add(1, Ordering::SeqCst) == 0 {
            return Ok(SendPermit::new(()));
        }
        self.second.notify_one();
        std::future::pending().await
    }
}

#[async_trait]
impl SendGate for Gate {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        match self.0.lock().unwrap().pop_front() {
            Some(false) => Err(SendRefused),
            _ => Ok(SendPermit::new(())),
        }
    }
}

struct Agent {
    handle: EngineHandle,
    log: PathBuf,
    _dir: tempfile::TempDir,
}

/// What one turn showed.
struct Seen {
    events: Vec<EngineEvent>,
    outcome: TurnOutcome,
}

impl Seen {
    fn failures(&self) -> Vec<&ProviderFailure> {
        let bodies = self.events.iter().filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => Some(&item.body),
            _ => None,
        });
        bodies
            .filter_map(|body| match body {
                TurnItemBody::Error { failure, .. } => Some(failure),
                _ => None,
            })
            .collect()
    }

    fn count(&self, wanted: fn(&EngineEvent) -> bool) -> usize {
        self.events.iter().filter(|event| wanted(event)).count()
    }

    fn retries(&self) -> usize {
        self.count(|event| matches!(event, EngineEvent::ProviderRetry { .. }))
    }
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("mock"),
        model: "mock-default".into(),
        options: None,
    }
}

fn prompts(log: &Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["method"] == "session/prompt")
        .map(|message| message["params"].clone())
        .collect()
}

fn prompt(text: &str) -> EngineInput {
    EngineInput {
        kind: goat2_engine_api::EngineInputKind::Prompt,
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        input_id: goat2_contracts::InputId::new("in-1"),
        text: text.into(),
        attachments: vec![],
    }
}

impl Agent {
    async fn start(env: &[(&str, &str)]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("requests.jsonl");
        let mut env: Vec<_> = env
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        env.push((
            "GOAT_ACP_REQUEST_LOG_PATH".into(),
            log.display().to_string(),
        ));
        let spec = SessionSpec::new(
            ThreadId::new("thread-1"),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("mock"),
                model_selection: selection(),
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "test-token".into(),
            },
        );
        let bridge = McpBridgeCommand::new("/goat2-test/bin/bridge", Vec::<String>::new());
        let handle = AcpEngineFactory::new(Arc::new(Flavor(env)))
            .with_mcp_bridge(bridge)
            .start(spec)
            .await
            .expect("the agent starts");
        Self {
            handle,
            log,
            _dir: dir,
        }
    }

    async fn start_turn(&self, gate: Option<Arc<dyn SendGate>>) -> String {
        let input = prompt("hello");
        let mut settings = TurnSettings::new(selection(), RuntimeMode::FullAccess);
        settings.run_id = Some(RunId::from("run-1"));
        let session = &self.handle.session;
        let started = match gate {
            Some(gate) => {
                session
                    .start_turn_gated(vec![input], &settings, Some(gate))
                    .await
            }
            None => session.start_turn(vec![input], &settings).await,
        };
        match started {
            TurnStartResult::Accepted { turn_id } => turn_id,
            other => panic!("{other:?}"),
        }
    }

    async fn turn(&mut self, gate: Option<Arc<dyn SendGate>>) -> Seen {
        self.start_turn(gate).await;
        self.finished().await
    }

    async fn finished(&mut self) -> Seen {
        let mut events = Vec::new();
        loop {
            let next = tokio::time::timeout(Duration::from_secs(15), self.handle.events.recv());
            let event = next.await.expect("the turn ends").expect("an event");
            events.push(event.clone());
            if let EngineEvent::TurnFinished { outcome, .. } = event {
                return Seen { events, outcome };
            }
        }
    }
}

#[tokio::test]
async fn a_content_policy_stop_is_one_failure_whatever_the_agent_calls_it() {
    for stop in ["refusal", "content_filter", "sensitive", "SAFETY"] {
        let mut agent = Agent::start(&[("GOAT_ACP_STOP_REASON", stop)]).await;
        let seen = agent.turn(None).await;
        let failures = seen.failures();
        assert_eq!(failures.len(), 1, "{stop}");
        assert_eq!(failures[0].code.as_deref(), Some(POLICY_REFUSAL), "{stop}");
        assert_eq!(failures[0].retryable, Some(false), "{stop}");
        let reason = failures[0].message.clone();
        assert_eq!(seen.outcome, TurnOutcome::Failed { reason }, "{stop}");
        assert_eq!(prompts(&agent.log).len(), 1, "{stop}");
        agent.handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn the_catch_all_error_is_sent_again_once() {
    for details in ["0", "1"] {
        let mut agent = Agent::start(&[
            ("GOAT_ACP_PROMPT_ERROR", CATCH_ALL),
            ("GOAT_ACP_PROMPT_ERROR_COUNT", "1"),
            ("GOAT_ACP_PROMPT_ERROR_DETAILS", details),
        ])
        .await;
        let seen = agent.turn(None).await;
        assert_eq!(seen.outcome, TurnOutcome::Done);
        assert_eq!(seen.retries(), 1);
        let started = seen.count(|event| matches!(event, EngineEvent::TurnStarted { .. }));
        assert_eq!(started, 1, "one turn, however often its prompt was sent");
        let sent = prompts(&agent.log);
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0]["prompt"], sent[1]["prompt"]);
        agent.handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_second_catch_all_error_fails_the_turn() {
    let mut agent = Agent::start(&[("GOAT_ACP_PROMPT_ERROR", CATCH_ALL)]).await;
    let seen = agent.turn(None).await;
    assert!(matches!(&seen.outcome, TurnOutcome::Failed { reason } if reason.contains(CATCH_ALL)));
    assert_eq!(prompts(&agent.log).len(), 2);
    // The next turn has a retry of its own.
    agent.turn(None).await;
    assert_eq!(prompts(&agent.log).len(), 4);
    agent.handle.session.shutdown().await;
}

#[tokio::test]
async fn a_specific_error_is_never_sent_again() {
    for error in [
        "ConnectError: [invalid_argument] Error: unknown model",
        "ConnectError: [invalid_argument] model is required",
        "ConnectError: [internal] Error",
        "[invalid_argument] Error",
        "invalid_argument",
        "The tool said ConnectError: [invalid_argument] Error",
    ] {
        let mut agent = Agent::start(&[("GOAT_ACP_PROMPT_ERROR", error)]).await;
        let seen = agent.turn(None).await;
        assert!(matches!(seen.outcome, TurnOutcome::Failed { .. }));
        assert_eq!(prompts(&agent.log).len(), 1, "{error}");
        assert_eq!(seen.retries(), 0, "{error}");
        agent.handle.session.shutdown().await;
    }
    // A reason in either place is a reason.
    for (error, wrapper) in [
        (CATCH_ALL, "The model is not available"),
        ("the model is unknown", CATCH_ALL),
    ] {
        let mut agent = Agent::start(&[
            ("GOAT_ACP_PROMPT_ERROR", error),
            ("GOAT_ACP_PROMPT_ERROR_DETAILS", wrapper),
        ])
        .await;
        agent.turn(None).await;
        assert_eq!(prompts(&agent.log).len(), 1, "{wrapper}: {error}");
        agent.handle.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_prompt_that_already_did_something_is_never_sent_again() {
    let text =
        |kind: &str| json!({"sessionUpdate": kind, "content": {"type": "text", "text": "x"}});
    for update in [
        text("agent_message_chunk"),
        text("agent_thought_chunk"),
        json!({"sessionUpdate": "tool_call", "toolCallId": "t1", "title": "Run", "status": "pending"}),
        json!({"sessionUpdate": "plan", "entries": [{"content": "a", "priority": "low", "status": "pending"}]}),
    ] {
        let mut agent = Agent::start(&[
            ("GOAT_ACP_PROMPT_ERROR", CATCH_ALL),
            ("GOAT_ACP_PROMPT_ERROR_AFTER", &update.to_string()),
        ])
        .await;
        let seen = agent.turn(None).await;
        assert!(matches!(seen.outcome, TurnOutcome::Failed { .. }));
        assert_eq!(prompts(&agent.log).len(), 1, "{update}");
        agent.handle.session.shutdown().await;
    }
}

/// Memory turned off after the first write must not go out with the second.
#[tokio::test]
async fn the_second_write_asks_the_send_gate_again() {
    let mut agent = Agent::start(&[("GOAT_ACP_PROMPT_ERROR", CATCH_ALL)]).await;
    let gate = Gate(Mutex::new(VecDeque::from([true, false])));
    let seen = agent.turn(Some(Arc::new(gate))).await;
    assert!(matches!(seen.outcome, TurnOutcome::Failed { .. }));
    assert_eq!(prompts(&agent.log).len(), 1);
    agent.handle.session.shutdown().await;
}

#[tokio::test]
async fn a_request_of_the_agent_is_work_too() {
    let mut agent = Agent::start(&[
        ("GOAT_ACP_PROMPT_ERROR", CATCH_ALL),
        ("GOAT_ACP_PROMPT_ERROR_AFTER_REQUEST", "1"),
    ])
    .await;
    let seen = agent.turn(None).await;
    assert!(matches!(seen.outcome, TurnOutcome::Failed { .. }));
    assert_eq!(prompts(&agent.log).len(), 1);
    agent.handle.session.shutdown().await;
}

/// While the second write waits for its permit, a steer may not overtake it and a stop ends the turn.
#[tokio::test]
async fn a_steer_waits_for_the_second_write_and_a_stop_prevents_it() {
    let mut agent = Agent::start(&[("GOAT_ACP_PROMPT_ERROR", CATCH_ALL)]).await;
    let gate = Arc::new(Stuck::default());
    let turn = agent.start_turn(Some(gate.clone())).await;
    let second = gate.second.notified();
    tokio::time::timeout(Duration::from_secs(15), second)
        .await
        .expect("the second write asks");
    let steered = agent.handle.session.steer(&turn, vec![prompt("and")]).await;
    assert!(
        matches!(&steered, SteerResult::Declined { reason } if reason.contains("sent again")),
        "{steered:?}"
    );
    // Whatever the agent makes of the cancel, the turn ends as stopped.
    let _ = agent.handle.session.interrupt(&turn).await;
    let seen = agent.finished().await;
    assert_eq!(seen.outcome, TurnOutcome::Interrupted);
    assert_eq!(prompts(&agent.log).len(), 1);
    agent.handle.session.shutdown().await;
}
