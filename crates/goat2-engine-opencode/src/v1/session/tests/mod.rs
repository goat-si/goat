//! Session scenarios against a mock OpenCode 1.x server ([mock]), ported from the helper's
//! `apps/engine-helper/test/opencode*.test.ts` and the OpenCode 1 part of `withdraw-memory.test.ts`.
//! A [RecordingSink] stands in for the core; tests wait for routed events and recorded output
//! (bounded), never for a fixed time, except to let spawned work run before a negative check.

mod admission;
mod background;
mod lifecycle;
mod mock;
mod policy;
mod resume;
mod schema_failures;
mod steering;
mod turns;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use goat2_contracts::{
    ContentStreamKind, InputId, ModelSelection, ProviderInstanceId, ProviderInteractionMode,
    RequestKind, RuntimeMode, ThreadId, ThreadTokenUsageSnapshot, TurnItemStatus,
};
use goat2_engine_api::{
    EngineError, McpEndpoint, SessionSkills, SteerResult, SteerStatus, TurnOutcome, TurnStartResult,
};
use serde_json::Value;
use tokio::{sync::watch, task::JoinHandle};

use super::Session;
use crate::{
    runtime::{http::Http, server::Server},
    seam::{Backend, Input, LogLevel, Settings, Sink, StartParams},
};
use mock::Fake;

const WAIT: Duration = Duration::from_secs(5);
const NOW: &str = "2026-01-01T00:00:00Z";

/// One recorded sink call.
#[derive(Debug, Clone, PartialEq)]
enum Ev {
    Text {
        turn: String,
        item: String,
        text: String,
    },
    Content {
        turn: String,
        item: String,
        kind: ContentStreamKind,
        text: String,
    },
    Item {
        turn: String,
        item: Value,
    },
    Opened {
        turn: String,
        key: String,
        kind: RequestKind,
        item: Option<Value>,
    },
    Closed {
        key: String,
    },
    SessionOpened {
        key: String,
        kind: RequestKind,
        item: Option<Value>,
    },
    Offer {
        key: String,
    },
    Withdrawn {
        key: String,
    },
    Auth {
        turn: Option<String>,
    },
    UsageLimited {
        turn: Option<String>,
        message: String,
        reset_at: Option<String>,
    },
    Retry {
        turn: String,
        code: Option<String>,
    },
    Usage {
        turn: Option<String>,
        usage: Box<ThreadTokenUsageSnapshot>,
    },
    Subagent {
        turn: Option<String>,
        id: String,
        status: TurnItemStatus,
    },
    Finished {
        turn: String,
        outcome: TurnOutcome,
    },
    Steer {
        turn: String,
        inputs: Vec<InputId>,
        status: SteerStatus,
    },
    Exited {
        reason: String,
    },
}

/// The sink double: records every call in order.
#[derive(Default)]
struct RecordingSink {
    accounts: Mutex<Vec<goat2_engine_api::AccountSignal>>,
    events: Mutex<Vec<Ev>>,
    logs: Mutex<Vec<(LogLevel, String)>>,
    secrets: Mutex<Vec<String>>,
    changed: watch::Sender<u64>,
}

impl RecordingSink {
    fn record(&self, event: Ev) {
        self.events.lock().unwrap().push(event);
        self.changed.send_modify(|count| *count += 1);
    }

    fn events(&self) -> Vec<Ev> {
        self.events.lock().unwrap().clone()
    }

    fn logs(&self) -> Vec<(LogLevel, String)> {
        self.logs.lock().unwrap().clone()
    }

    fn secrets(&self) -> Vec<String> {
        self.secrets.lock().unwrap().clone()
    }

    fn count(&self, matches: impl Fn(&Ev) -> bool) -> usize {
        self.events().iter().filter(|event| matches(event)).count()
    }

    fn position(&self, matches: impl Fn(&Ev) -> bool) -> Option<usize> {
        self.events().iter().position(matches)
    }

    /// Wait until `done` holds for the recorded events.
    async fn wait(&self, done: impl Fn(&[Ev]) -> bool) {
        let mut changed = self.changed.subscribe();
        let wait = async {
            loop {
                if done(&self.events()) {
                    return;
                }
                let _ = changed.changed().await;
            }
        };
        tokio::time::timeout(WAIT, wait)
            .await
            .unwrap_or_else(|_| panic!("timed out; events: {:#?}", self.events()));
    }

    /// Wait for the first `turn_finished` and return its outcome.
    async fn finished(&self) -> TurnOutcome {
        self.wait(|events| {
            events
                .iter()
                .any(|event| matches!(event, Ev::Finished { .. }))
        })
        .await;
        self.outcomes()[0].clone()
    }

    fn outcomes(&self) -> Vec<TurnOutcome> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                Ev::Finished { outcome, .. } => Some(outcome),
                _ => None,
            })
            .collect()
    }

    /// Completed items of `kind`.
    fn items(&self, kind: &str) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                Ev::Item { item, .. } if item["type"] == kind => Some(item),
                _ => None,
            })
            .collect()
    }

    fn text(&self) -> String {
        self.events()
            .into_iter()
            .filter_map(|event| match event {
                Ev::Text { text, .. } => Some(text),
                _ => None,
            })
            .collect()
    }
}

impl Sink for RecordingSink {
    fn text_delta(&self, turn_id: &str, item_id: &str, text: &str) {
        self.record(Ev::Text {
            turn: turn_id.into(),
            item: item_id.into(),
            text: text.into(),
        });
    }
    fn content_delta(&self, turn_id: &str, item_id: &str, kind: ContentStreamKind, text: &str) {
        self.record(Ev::Content {
            turn: turn_id.into(),
            item: item_id.into(),
            kind,
            text: text.into(),
        });
    }
    fn item_completed(&self, turn_id: &str, item: Value, locator: Option<(String, String)>) {
        assert_eq!(
            locator
                .as_ref()
                .map(|(turn, id)| (turn.as_str(), id.as_str())),
            Some((turn_id, item["id"].as_str().unwrap_or(""))),
        );
        self.record(Ev::Item {
            turn: turn_id.into(),
            item,
        });
    }
    fn request_opened(
        &self,
        turn_id: &str,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        summary: &str,
        item: Option<Value>,
    ) {
        assert_eq!(item_id, Some(key));
        assert!(!summary.is_empty());
        self.record(Ev::Opened {
            turn: turn_id.into(),
            key: key.into(),
            kind,
            item,
        });
    }
    fn request_closed(&self, key: &str) {
        self.record(Ev::Closed { key: key.into() });
    }
    fn session_request_opened(
        &self,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        _summary: &str,
        item: Option<Value>,
    ) {
        assert_eq!(item_id, Some(key));
        self.record(Ev::SessionOpened {
            key: key.into(),
            kind,
            item,
        });
    }
    fn continuation_requested(&self, key: &str, text: &str) {
        assert_eq!(text, "OpenCode background work");
        self.record(Ev::Offer { key: key.into() });
    }
    fn continuation_withdrawn(&self, key: &str) {
        self.record(Ev::Withdrawn { key: key.into() });
    }
    fn auth_required(
        &self,
        turn_id: Option<&str>,
        url: Option<&str>,
        message: &str,
        key: Option<&str>,
    ) {
        assert_eq!(
            (url, key, message),
            (None, None, "OpenCode provider sign-in required")
        );
        self.record(Ev::Auth {
            turn: turn_id.map(str::to_owned),
        });
    }
    fn usage_limited(&self, turn_id: Option<&str>, message: &str, reset_at: Option<&str>) {
        self.record(Ev::UsageLimited {
            turn: turn_id.map(str::to_owned),
            message: message.into(),
            reset_at: reset_at.map(str::to_owned),
        });
    }
    fn provider_retry(
        &self,
        turn_id: &str,
        failure: goat2_contracts::ProviderFailure,
        _retry: goat2_contracts::ProviderRetry,
    ) {
        self.record(Ev::Retry {
            turn: turn_id.to_owned(),
            code: failure.code,
        });
    }
    fn account_signal(&self, signal: goat2_engine_api::AccountSignal) {
        self.accounts.lock().unwrap().push(signal);
    }
    fn token_usage(&self, turn_id: Option<&str>, usage: ThreadTokenUsageSnapshot) {
        self.record(Ev::Usage {
            turn: turn_id.map(str::to_owned),
            usage: Box::new(usage),
        });
    }
    fn subagent_update(
        &self,
        turn_id: Option<&str>,
        subagent_id: &str,
        status: TurnItemStatus,
        _title: Option<&str>,
        _progress: Option<&str>,
    ) {
        self.record(Ev::Subagent {
            turn: turn_id.map(str::to_owned),
            id: subagent_id.into(),
            status,
        });
    }
    fn goal_updated(&self, _goal: Option<goat2_contracts::ProviderGoal>) {}
    fn turn_finished(&self, turn_id: &str, outcome: TurnOutcome) {
        self.record(Ev::Finished {
            turn: turn_id.into(),
            outcome,
        });
    }
    fn steer_updated(&self, turn_id: &str, input_ids: Vec<InputId>, status: SteerStatus) {
        self.record(Ev::Steer {
            turn: turn_id.into(),
            inputs: input_ids,
            status,
        });
    }
    fn exited(&self, reason: &str) {
        self.record(Ev::Exited {
            reason: reason.into(),
        });
    }
    fn log(&self, level: LogLevel, message: &str) {
        self.logs.lock().unwrap().push((level, message.into()));
    }
    fn add_secrets(&self, secrets: &[String]) {
        self.secrets.lock().unwrap().extend_from_slice(secrets);
    }
    fn now(&self) -> String {
        NOW.into()
    }
}

/// A server handle whose exit the test controls (the TS fake's `crashServer`).
struct TestServer {
    url: String,
    password: String,
    external: bool,
    exit: watch::Sender<bool>,
    closed: Mutex<u32>,
}

impl TestServer {
    fn crash(&self) {
        self.exit.send_replace(true);
    }

    fn closes(&self) -> u32 {
        *self.closed.lock().unwrap()
    }
}

#[async_trait]
impl Server for TestServer {
    fn url(&self) -> &str {
        &self.url
    }
    fn password(&self) -> &str {
        &self.password
    }
    fn is_external(&self) -> bool {
        self.external
    }
    async fn exited(&self) {
        let mut exit = self.exit.subscribe();
        let _ = exit.wait_for(|exited| *exited).await;
    }
    async fn close(&self) {
        *self.closed.lock().unwrap() += 1;
    }
}

fn settings() -> Settings {
    settings_for("test/model", RuntimeMode::FullAccess)
}

fn settings_for(model: &str, mode: RuntimeMode) -> Settings {
    Settings {
        model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("opencode"),
            model: model.into(),
            options: None,
        },
        runtime_mode: mode,
        interaction_mode: ProviderInteractionMode::Default,
    }
}

/// The admission tests' params: no GOAT MCP endpoint, no instructions.
fn params() -> StartParams {
    StartParams {
        thread_id: ThreadId::new("admission-test"),
        cwd: std::env::temp_dir(),
        resume: None,
        settings: settings(),
        mcp: McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
        instructions: None,
        launch: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: SessionSkills::default(),
        instance_id: "opencode".into(),
        external: None,
        additional_workspace_roots: Vec::new(),
    }
}

fn input(text: &str) -> Vec<Input> {
    input_id("i", text)
}

fn input_id(id: &str, text: &str) -> Vec<Input> {
    vec![Input {
        input_id: InputId::new(id),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

/// One session on a mock server.
struct Harness {
    fake: Fake,
    sink: Arc<RecordingSink>,
    server: Arc<TestServer>,
    session: Arc<Session>,
}

/// Start a session on `fake` (owned, empty password unless given).
async fn try_start(
    fake: &Fake,
    params: StartParams,
    password: &str,
    external: bool,
) -> Result<Harness, (EngineError, Arc<RecordingSink>, Arc<TestServer>)> {
    let sink = Arc::new(RecordingSink::default());
    let server = Arc::new(TestServer {
        url: fake.url.clone(),
        password: password.into(),
        external,
        exit: watch::channel(false).0,
        closed: Mutex::new(0),
    });
    let http = Http::new(&fake.url, Some(password)).unwrap();
    let shared: Arc<dyn Server> = server.clone();
    match Session::create(shared, http, params, sink.clone()).await {
        Ok(session) => Ok(Harness {
            fake: fake.clone(),
            sink,
            server,
            session: Arc::new(session),
        }),
        Err(error) => Err((error, sink, server)),
    }
}

async fn start_with(fake: &Fake, params: StartParams) -> Harness {
    match try_start(fake, params, "", false).await {
        Ok(harness) => harness,
        Err((error, _, _)) => panic!("start failed: {error}"),
    }
}

async fn start() -> Harness {
    start_with(&Fake::start().await, params()).await
}

impl Harness {
    fn engine_ref(&self) -> String {
        self.session.engine_ref()
    }

    /// Wait until the session routed every event the fake pushed (the TS `sendEvent` promise).
    async fn routed(&self) {
        let mut routed = self.session.inner.routed.subscribe();
        let pushed = self.fake.pushed();
        tokio::time::timeout(WAIT, routed.wait_for(|count| *count >= pushed))
            .await
            .expect("events not routed")
            .expect("session gone");
    }

    /// Push one event and wait until it was routed.
    async fn send(&self, kind: &str, properties: Value) {
        self.fake.push(kind, properties);
        self.routed().await;
    }

    /// Let spawned work (the TS `setImmediate` callbacks) run.
    async fn settle(&self) {
        self.routed().await;
        tokio::time::sleep(Duration::from_millis(40)).await; // discipline-allow: test-fixed-sleep only precedes checks that nothing more arrived; positive results use eventually
        self.routed().await;
    }

    /// Wait (bounded) until `done` holds: for results of spawned work.
    async fn eventually(&self, done: impl Fn(&Harness) -> bool) {
        let wait = async {
            while !done(self) {
                tokio::time::sleep(Duration::from_millis(5)).await; // discipline-allow: test-fixed-sleep poll interval inside the bounded WAIT timeout
            }
        };
        tokio::time::timeout(WAIT, wait)
            .await
            .unwrap_or_else(|_| panic!("condition not reached; events: {:#?}", self.sink.events()));
    }

    async fn start_turn(&self, text: &str) -> TurnStartResult {
        self.session.start_turn(input(text), settings()).await
    }

    /// Start a turn that must be accepted; its id.
    async fn turn(&self, text: &str) -> String {
        match self.start_turn(text).await {
            TurnStartResult::Accepted { turn_id } => turn_id,
            other => panic!("turn not accepted: {other:?}"),
        }
    }

    fn spawn_turn(&self, text: &str) -> JoinHandle<TurnStartResult> {
        let session = Arc::clone(&self.session);
        let inputs = input(text);
        tokio::spawn(async move { session.start_turn(inputs, settings()).await })
    }

    fn spawn_steer(&self, turn: &str, id: &str, text: &str) -> JoinHandle<SteerResult> {
        let session = Arc::clone(&self.session);
        let (turn, inputs) = (turn.to_owned(), input_id(id, text));
        tokio::spawn(async move { session.steer(&turn, inputs).await })
    }

    fn spawn_interrupt(&self, turn: &str) -> JoinHandle<Result<(), EngineError>> {
        let session = Arc::clone(&self.session);
        let turn = turn.to_owned();
        tokio::spawn(async move { session.interrupt(&turn).await })
    }

    /// Bring a turn's native session to busy as the TS tests did before steering.
    async fn busy(&self) {
        let session = self.engine_ref();
        self.send(
            "session.status",
            serde_json::json!({"sessionID": session, "status": {"type": "busy"}}),
        )
        .await;
        self.settle().await;
    }

    async fn idle(&self) {
        let session = self.engine_ref();
        self.send("session.idle", serde_json::json!({"sessionID": session}))
            .await;
    }

    /// The `messageID` of the latest prompt.
    fn last_prompt_id(&self) -> String {
        self.fake
            .calls_of("prompt")
            .last()
            .and_then(|args| args["messageID"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    async fn shutdown(&self) {
        self.session.shutdown().await;
    }
}

fn failed(outcome: &TurnOutcome) -> bool {
    matches!(outcome, TurnOutcome::Failed { .. })
}

fn is_finished(event: &Ev) -> bool {
    matches!(event, Ev::Finished { .. })
}

fn is_steer(event: &Ev) -> bool {
    matches!(event, Ev::Steer { .. })
}
