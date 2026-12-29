//! P0-01.8 (GOAT 1 #3973): every ACP write that carries GOAT memory goes out under the host's send
//! gate. The session's instructions reach the agent in session/new, session/load or
//! session/resume (an ACP system prompt or the flavor's session meta) or, for an agent without
//! either, as a preamble in front of the first session/prompt; a turn's recalled memory in its
//! session/prompt. The fake agent logs every message it reads (GOAT_ACP_REQUEST_LOG_PATH), so these
//! tests assert what the agent really received.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, ModelSelection, ProviderInstanceId, RuntimeMode,
    ThreadId,
};
use goat2_engine_acp::{AcpEngineFactory, AcpFlavor, AcpTimeouts, LaunchCommand, McpBridgeCommand};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, Instructions, McpEndpoint,
    SEND_REFUSED_MEMORY_WITHDRAWN, SendGate, SendPermit, SendRefused, SessionSpec, TurnOutcome,
    TurnSettings, TurnStartResult,
};
use serde_json::Value;
use tokio::sync::{RwLock, Semaphore};

const MEMORY: &str = "<goat_memory>Prefers Rust</goat_memory>";
const RECALL: &str = "<recalled_memories>Likes tea</recalled_memories>";

struct Flavor {
    env: Vec<(String, String)>,
    retries: usize,
    stderr_url: bool,
}

impl Flavor {
    fn new(env: &[(&str, &str)]) -> Self {
        Self {
            env: env
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            retries: 0,
            stderr_url: false,
        }
    }
}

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
        let mut command = LaunchCommand::new(
            env!("CARGO_BIN_EXE_goat2-acp-mock-agent"),
            Vec::<String>::new(),
        );
        command.env = self.env.clone();
        Ok(command)
    }
    fn transient_open_retries(&self) -> usize {
        self.retries
    }
    fn stderr_auth_url(&self, line: &str) -> Option<String> {
        self.stderr_url
            .then(|| line.strip_prefix("LOGIN ").map(str::to_owned))
            .flatten()
    }
    fn session_mode_for(
        &self,
        mode: RuntimeMode,
        _modes: Option<&goat2_engine_acp::wire::ModeState>,
    ) -> Option<String> {
        Some(
            match mode {
                RuntimeMode::ApprovalRequired => "ask",
                _ => "code",
            }
            .into(),
        )
    }
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new("mock"),
        model: "mock-default".into(),
        options: None,
    }
}

/// A session whose instructions carry frozen memory (the host gates such a start).
fn memory_spec(cwd: &std::path::Path) -> SessionSpec {
    SessionSpec {
        instructions: Some(Instructions {
            append_system_prompt: Some(format!("GOAT bot brief\n\n{MEMORY}")),
            first_message_preamble: None,
        }),
        ..SessionSpec::new(
            ThreadId::new("thread-1"),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::new("mock"),
                model_selection: selection(),
                runtime_mode: RuntimeMode::FullAccess,
                cwd: cwd.to_string_lossy().into_owned(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:9/mcp".into(),
                bearer_token: "test-token".into(),
            },
        )
    }
}

fn settings(mode: RuntimeMode) -> TurnSettings {
    TurnSettings::new(selection(), mode)
}

fn input(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        kind: goat2_engine_api::EngineInputKind::Prompt,
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        input_id: goat2_contracts::InputId::new("in-1"),
        text: text.into(),
        attachments: vec![],
    }]
}

fn factory(flavor: Flavor) -> AcpEngineFactory {
    AcpEngineFactory::new(Arc::new(flavor))
        .with_mcp_bridge(McpBridgeCommand::new(
            "/goat2-test/bin/goat2-acp-mcp-bridge",
            Vec::<String>::new(),
        ))
        .with_timeouts(AcpTimeouts {
            request: Duration::from_secs(30),
            session_load: Duration::from_secs(30),
            cancel: Duration::from_secs(2),
        })
}

/// What one acquisition does before the fence decides.
enum Step {
    Allow,
    Refuse,
    /// Wait for a permit of this semaphore first (the test releases it).
    Hold(Arc<Semaphore>),
}

/// The host's gate in miniature: a shared hold of `fence` per permit (the memory pause takes
/// it exclusively), and `*fence` is whether memory may still be sent. Every step is logged.
struct TestGate {
    fence: Arc<RwLock<bool>>,
    script: Mutex<VecDeque<Step>>,
    acquisitions: AtomicUsize,
    held: Arc<AtomicUsize>,
    events: Arc<Mutex<Vec<String>>>,
}

impl TestGate {
    fn new(allowed: bool) -> Self {
        Self {
            fence: Arc::new(RwLock::new(allowed)),
            script: Mutex::new(VecDeque::new()),
            acquisitions: AtomicUsize::new(0),
            held: Arc::new(AtomicUsize::new(0)),
            events: Arc::default(),
        }
    }

    fn scripted(steps: Vec<Step>) -> Self {
        let gate = Self::new(true);
        *gate.script.lock().unwrap() = steps.into();
        gate
    }

    fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    fn log(&self, event: String) {
        self.events.lock().unwrap().push(event);
    }
}

struct Held {
    _guard: tokio::sync::OwnedRwLockReadGuard<bool>,
    n: usize,
    held: Arc<AtomicUsize>,
    events: Arc<Mutex<Vec<String>>>,
}

impl Drop for Held {
    fn drop(&mut self) {
        self.held.fetch_sub(1, Ordering::SeqCst);
        self.events
            .lock()
            .unwrap()
            .push(format!("release {}", self.n));
    }
}

#[async_trait]
impl SendGate for TestGate {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        let n = self.acquisitions.fetch_add(1, Ordering::SeqCst) + 1;
        self.log(format!("acquire {n}"));
        let step = self.script.lock().unwrap().pop_front();
        if let Some(Step::Hold(semaphore)) = &step {
            semaphore.acquire().await.unwrap().forget();
        }
        let guard = Arc::clone(&self.fence).read_owned().await;
        let allowed = match step {
            Some(Step::Allow) => true,
            Some(Step::Refuse) => false,
            _ => *guard,
        };
        if !allowed {
            self.log(format!("refused {n}"));
            return Err(SendRefused);
        }
        self.held.fetch_add(1, Ordering::SeqCst);
        self.log(format!("permit {n}"));
        Ok(SendPermit::new(Held {
            _guard: guard,
            n,
            held: Arc::clone(&self.held),
            events: Arc::clone(&self.events),
        }))
    }
}

fn gate(gate: &Arc<TestGate>) -> Option<Arc<dyn SendGate>> {
    Some(Arc::clone(gate) as Arc<dyn SendGate>)
}

/// A milestone wait (bounded, 30 s): never a fixed sleep.
async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(30);
    while !ready() {
        assert!(Instant::now() < until, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn read_log(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn logged(path: &std::path::Path, method: &str) -> Vec<Value> {
    read_log(path)
        .into_iter()
        .filter(|m| m.get("method").and_then(Value::as_str) == Some(method))
        .collect()
}

/// The text the agent received in each session/prompt.
fn prompt_texts(path: &std::path::Path) -> Vec<String> {
    logged(path, "session/prompt")
        .iter()
        .map(|m| {
            m["params"]["prompt"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|block| block["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        })
        .collect()
}

fn method_of(line: &str) -> Option<String> {
    serde_json::from_str::<Value>(line)
        .ok()?
        .get("method")?
        .as_str()
        .map(str::to_owned)
}

fn refused_start(result: Result<EngineHandle, EngineError>) {
    match result {
        Err(EngineError::NotAllowed(reason)) => assert_eq!(reason, SEND_REFUSED_MEMORY_WITHDRAWN),
        Err(other) => panic!("expected NotAllowed(SEND_REFUSED), got {other:?}"),
        Ok(_) => panic!("a start the gate refused started a session"),
    }
}

fn declined_refused(result: &TurnStartResult) {
    match result {
        TurnStartResult::Declined { reason } => {
            assert_eq!(reason, SEND_REFUSED_MEMORY_WITHDRAWN)
        }
        other => panic!("expected Declined(SEND_REFUSED), got {other:?}"),
    }
}

async fn next(handle: &mut EngineHandle) -> EngineEvent {
    tokio::time::timeout(Duration::from_secs(30), handle.events.recv())
        .await
        .expect("event in time")
        .expect("event")
}

async fn until_finished(handle: &mut EngineHandle) -> TurnOutcome {
    loop {
        if let EngineEvent::TurnFinished { outcome, .. } = next(handle).await {
            return outcome;
        }
    }
}

/// (a) A start the gate refuses up front starts no agent process and creates no session.
#[tokio::test]
async fn a_refused_start_spawns_nothing_and_is_not_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let factory = factory(Flavor::new(&[
        ("GOAT_ACP_SYSTEM_PROMPT", "1"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ]));
    assert!(factory.send_gate_support());
    let refusing = Arc::new(TestGate::new(false));
    refused_start(
        factory
            .start_gated(memory_spec(dir.path()), gate(&refusing))
            .await,
    );
    assert!(!log.exists(), "the agent read {:?}", read_log(&log));
    assert_eq!(refusing.events(), vec!["acquire 1", "refused 1"]);
}

/// (b) A start refused when its session/new (which carries the instructions as the ACP system
/// prompt) is about to be written: nothing with memory reaches the agent, the start is
/// NotAllowed(SEND_REFUSED) and is not retried, even by a flavor that retries transient failures.
#[tokio::test]
async fn a_start_refused_at_session_new_writes_no_memory_and_is_not_retried() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut flavor = Flavor::new(&[
        ("GOAT_ACP_SYSTEM_PROMPT", "1"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ]);
    flavor.retries = 2;
    let session_gate = Arc::new(TestGate::scripted(vec![Step::Allow, Step::Refuse]));
    refused_start(
        factory(flavor)
            .start_gated(memory_spec(dir.path()), gate(&session_gate))
            .await,
    );
    assert_eq!(logged(&log, "initialize").len(), 1, "{:?}", read_log(&log));
    assert!(
        logged(&log, "session/new").is_empty(),
        "{:?}",
        read_log(&log)
    );
    assert!(!std::fs::read_to_string(&log).unwrap().contains(MEMORY));
    assert_eq!(
        session_gate.events(),
        vec![
            "acquire 1",
            "permit 1",
            "release 1",
            "acquire 2",
            "refused 2"
        ]
    );
}

/// (c) An allowed start writes its session/new under a permit, held across that write and its
/// flush only; ungated setup frames (initialize, session/set_mode) take no permit.
#[tokio::test]
async fn an_allowed_start_writes_session_new_under_a_permit_and_drops_it_after() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let session_gate = Arc::new(TestGate::new(true));
    let events = Arc::clone(&session_gate.events);
    let held = Arc::clone(&session_gate.held);
    let factory = factory(Flavor::new(&[
        ("GOAT_ACP_SYSTEM_PROMPT", "1"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ]))
    .with_write_hook(Arc::new(move |line: &str| {
        if let Some(method) = method_of(line) {
            events.lock().unwrap().push(format!(
                "written {method} held={}",
                held.load(Ordering::SeqCst)
            ));
        }
    }));
    let handle = factory
        .start_gated(memory_spec(dir.path()), gate(&session_gate))
        .await
        .expect("start");
    assert!(handle.session.send_gate_support());
    assert_eq!(
        session_gate.events(),
        vec![
            "acquire 1",
            "permit 1",
            "release 1",
            "written initialize held=0",
            "acquire 2",
            "permit 2",
            "written session/new held=1",
            "release 2",
            "written session/set_mode held=0",
        ]
    );
    let new = logged(&log, "session/new");
    assert_eq!(new.len(), 1);
    assert!(new[0].to_string().contains("Prefers Rust"), "{new:?}");
    handle.session.shutdown().await;
}

/// (d) A turn whose recalled memory was withdrawn before its session/prompt was written: nothing
/// is written, the turn is Declined(SEND_REFUSED) with no retry, and the session's preamble (its
/// instructions, for an agent without a system prompt) still goes in front of the next prompt.
#[tokio::test]
async fn a_refused_turn_writes_no_prompt_and_keeps_the_preamble_for_the_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let factory = factory(Flavor::new(&[(
        "GOAT_ACP_REQUEST_LOG_PATH",
        log.to_str().unwrap(),
    )]));
    let mut handle = factory
        .start_gated(
            memory_spec(dir.path()),
            gate(&Arc::new(TestGate::new(true))),
        )
        .await
        .expect("start");
    // No system prompt: session/new carries no instructions.
    assert!(!logged(&log, "session/new")[0].to_string().contains(MEMORY));
    let refusing = Arc::new(TestGate::new(false));
    let refused_settings = settings(RuntimeMode::FullAccess)
        .with_run_id(Some(goat2_contracts::RunId::from("refused-run")));
    let refused = handle
        .session
        .start_turn_gated(input(RECALL), &refused_settings, gate(&refusing))
        .await;
    declined_refused(&refused);
    while let Ok(event) = handle.events.try_recv() {
        assert!(!matches!(event, EngineEvent::TurnStarted { .. }));
    }
    assert_eq!(refusing.events(), vec!["acquire 1", "refused 1"]);
    assert!(prompt_texts(&log).is_empty(), "{:?}", read_log(&log));
    let allowing = Arc::new(TestGate::new(true));
    let started = handle
        .session
        .start_turn_gated(
            input("one"),
            &settings(RuntimeMode::FullAccess),
            gate(&allowing),
        )
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    assert_eq!(until_finished(&mut handle).await, TurnOutcome::Done);
    let prompts = prompt_texts(&log);
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert!(prompts[0].contains(MEMORY), "{prompts:?}");
    assert!(prompts[0].contains("one"), "{prompts:?}");
    assert!(!prompts[0].contains("Likes tea"), "{prompts:?}");
    handle.session.shutdown().await;
}

/// (d') The first prompt carries the session's instructions as a preamble: it goes through the
/// session's own gate even when the turn has none (an ungated start_turn).
#[tokio::test]
async fn a_first_prompt_with_the_preamble_goes_through_the_session_gate() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let session_gate = Arc::new(TestGate::scripted(vec![Step::Allow, Step::Refuse]));
    let handle = factory(Flavor::new(&[(
        "GOAT_ACP_REQUEST_LOG_PATH",
        log.to_str().unwrap(),
    )]))
    .start_gated(memory_spec(dir.path()), gate(&session_gate))
    .await
    .expect("start");
    let refused = handle
        .session
        .start_turn(input("hi"), &settings(RuntimeMode::FullAccess))
        .await;
    declined_refused(&refused);
    assert!(prompt_texts(&log).is_empty(), "{:?}", read_log(&log));
    handle.session.shutdown().await;
}

/// (e) While a gated session/prompt waits for its permit, an ungated frame (a mode change) is
/// written and answered.
#[tokio::test]
async fn an_ungated_frame_is_written_while_a_gated_prompt_waits_for_its_permit() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut handle = factory(Flavor::new(&[(
        "GOAT_ACP_REQUEST_LOG_PATH",
        log.to_str().unwrap(),
    )]))
    .start(memory_spec(dir.path()))
    .await
    .expect("start");
    let hold = Arc::new(Semaphore::new(0));
    let turn_gate = Arc::new(TestGate::scripted(vec![Step::Hold(Arc::clone(&hold))]));
    let turn_settings = settings(RuntimeMode::FullAccess);
    let turn = handle
        .session
        .start_turn_gated(input(RECALL), &turn_settings, gate(&turn_gate));
    let other = async {
        wait_for("the prompt to wait for its permit", || {
            turn_gate.events().contains(&"acquire 1".to_string())
        })
        .await;
        handle
            .session
            .set_config(&settings(RuntimeMode::ApprovalRequired))
            .await
            .expect("the mode change is answered while the prompt waits");
        assert!(
            logged(&log, "session/set_mode")
                .iter()
                .any(|m| m["params"]["modeId"] == "ask"),
            "{:?}",
            read_log(&log)
        );
        assert!(prompt_texts(&log).is_empty(), "{:?}", read_log(&log));
        hold.add_permits(1);
    };
    let (started, ()) =
        tokio::time::timeout(Duration::from_secs(30), async { tokio::join!(turn, other) })
            .await
            .expect("the turn starts once the permit is given");
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    assert_eq!(until_finished(&mut handle).await, TurnOutcome::Done);
    assert_eq!(prompt_texts(&log).len(), 1);
    handle.session.shutdown().await;
}

/// (f) A gated session/load whose deadline passes while it waits for its permit is never written,
/// even once the permit would be given.
#[tokio::test]
async fn a_gated_request_past_its_deadline_is_never_written() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let hold = Arc::new(Semaphore::new(0));
    let session_gate = Arc::new(TestGate::scripted(vec![
        Step::Allow,
        Step::Hold(Arc::clone(&hold)),
    ]));
    let mut spec = memory_spec(dir.path());
    spec.resume = Some(EngineRef {
        driver: EngineDriver::AcpRegistry {
            agent_id: "mock".into(),
        },
        id: "mock-session-1".into(),
    });
    // The load's deadline only covers the gate wait: the agent proved it runs by answering
    // initialize (under the long request deadline) before the load is sent.
    let result = factory(Flavor::new(&[
        ("GOAT_ACP_SYSTEM_PROMPT", "1"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ]))
    .with_timeouts(AcpTimeouts {
        request: Duration::from_secs(30),
        session_load: Duration::from_millis(300),
        cancel: Duration::from_secs(2),
    })
    .start_gated(spec, gate(&session_gate))
    .await;
    assert!(result.is_err(), "the load past its deadline started");
    hold.add_permits(1);
    assert_eq!(logged(&log, "initialize").len(), 1);
    assert!(
        logged(&log, "session/load").is_empty(),
        "{:?}",
        read_log(&log)
    );
    assert!(!std::fs::read_to_string(&log).unwrap().contains(MEMORY));
}

/// (g) A memory pause that begins while a gated write is blocked (the agent is not reading a
/// 4 MiB prompt) queues behind it, waits for that write and its flush, then gets through
/// (bounded: no deadlock).
#[tokio::test]
async fn a_memory_pause_waits_for_a_slow_gated_write() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let release = dir.path().join("release");
    let turn_gate = Arc::new(TestGate::new(true));
    let events = Arc::clone(&turn_gate.events);
    let written = Arc::clone(&events);
    let mut handle = factory(Flavor::new(&[
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
        ("GOAT_ACP_HOLD_STDIN_AFTER", "session/set_mode"),
        ("GOAT_ACP_HOLD_STDIN_RELEASE", release.to_str().unwrap()),
    ]))
    .with_write_hook(Arc::new(move |line: &str| {
        if line.len() > 1 << 20 {
            written.lock().unwrap().push("written".into());
        }
    }))
    .start(memory_spec(dir.path()))
    .await
    .expect("start");
    wait_for("the agent to stop reading", || {
        read_log(&log).iter().any(|l| l["hold"] == true)
    })
    .await;
    let big = "x".repeat(4 << 20);
    let turn_settings = settings(RuntimeMode::FullAccess);
    let turn = handle
        .session
        .start_turn_gated(input(&big), &turn_settings, gate(&turn_gate));
    let fence = Arc::clone(&turn_gate.fence);
    let held = Arc::clone(&turn_gate.held);
    let pause = async {
        wait_for("the gated write to hold its permit", || {
            held.load(Ordering::SeqCst) == 1
        })
        .await;
        assert!(
            fence.try_write().is_err(),
            "the memory pause must queue behind the permit the gated write holds"
        );
        events.lock().unwrap().push("pause requested".into());
        let pausing = async {
            let guard = tokio::time::timeout(Duration::from_secs(30), fence.write())
                .await
                .expect("the memory pause got through");
            events.lock().unwrap().push(format!(
                "pause acquired held={}",
                held.load(Ordering::SeqCst)
            ));
            drop(guard);
        };
        let release = async {
            std::fs::write(&release, "").unwrap();
        };
        tokio::join!(pausing, release);
    };
    let (started, ()) = tokio::join!(turn, pause);
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    assert_eq!(
        turn_gate.events(),
        vec![
            "acquire 1",
            "permit 1",
            "pause requested",
            "written",
            "release 1",
            "pause acquired held=0",
        ]
    );
    assert_eq!(until_finished(&mut handle).await, TurnOutcome::Done);
    handle.session.shutdown().await;
}

/// (h) A stop while a gated session/prompt waits for its permit: the prompt is never written, the
/// turn is Declined (nothing reached the agent), and neither the stop nor the turn waits for the
/// permit.
#[tokio::test]
async fn a_stop_while_a_gated_prompt_waits_writes_nothing_and_does_not_hang() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut handle = factory(Flavor::new(&[(
        "GOAT_ACP_REQUEST_LOG_PATH",
        log.to_str().unwrap(),
    )]))
    .start(memory_spec(dir.path()))
    .await
    .expect("start");
    let hold = Arc::new(Semaphore::new(0));
    let turn_gate = Arc::new(TestGate::scripted(vec![Step::Hold(Arc::clone(&hold))]));
    let turn_settings = settings(RuntimeMode::FullAccess)
        .with_run_id(Some(goat2_contracts::RunId::from("stopped-run")));
    let turn = handle
        .session
        .start_turn_gated(input(RECALL), &turn_settings, gate(&turn_gate));
    let stop = async {
        wait_for("the prompt to wait for its permit", || {
            turn_gate.events().contains(&"acquire 1".to_string())
        })
        .await;
        handle.session.shutdown().await;
    };
    let (started, ()) =
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(turn, stop) })
            .await
            .expect("the stop and the turn end while the permit is still withheld");
    assert!(
        matches!(started, TurnStartResult::Declined { .. }),
        "{started:?}"
    );
    assert!(prompt_texts(&log).is_empty(), "{:?}", read_log(&log));
    assert_eq!(turn_gate.events(), vec!["acquire 1"]);
    while let Ok(event) = handle.events.try_recv() {
        assert!(!matches!(event, EngineEvent::TurnStarted { .. }));
    }
}

/// A Stop while the turn's prompt still waits for its permit reaches the session as the host's
/// stop during a start, which names no turn yet. When the permit comes the prompt is withdrawn:
/// nothing is written, no TurnStarted is sent and the start is declined.
#[tokio::test]
async fn a_stop_during_a_start_withdraws_the_prompt_when_its_permit_comes() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut handle = factory(Flavor::new(&[(
        "GOAT_ACP_REQUEST_LOG_PATH",
        log.to_str().unwrap(),
    )]))
    .start(memory_spec(dir.path()))
    .await
    .expect("start");
    let hold = Arc::new(Semaphore::new(0));
    let turn_gate = Arc::new(TestGate::scripted(vec![Step::Hold(Arc::clone(&hold))]));
    let turn_settings = settings(RuntimeMode::FullAccess)
        .with_run_id(Some(goat2_contracts::RunId::from("stopped-while-starting")));
    let turn = handle
        .session
        .start_turn_gated(input(RECALL), &turn_settings, gate(&turn_gate));
    let stop = async {
        wait_for("the prompt to wait for its permit", || {
            turn_gate.events().contains(&"acquire 1".to_string())
        })
        .await;
        handle.session.interrupt("").await.expect("stop");
        hold.add_permits(1);
    };
    let (started, ()) =
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(turn, stop) })
            .await
            .expect("the start ends once the permit comes");
    assert!(
        matches!(&started, TurnStartResult::Declined { reason } if reason.contains("stopped")),
        "{started:?}"
    );
    assert!(prompt_texts(&log).is_empty(), "{:?}", read_log(&log));
    while let Ok(event) = handle.events.try_recv() {
        assert!(
            !matches!(event, EngineEvent::TurnStarted { .. }),
            "{event:?}"
        );
    }
    handle.session.shutdown().await;
}

/// (i) A start that failed with a sign-in link keeps the session's gate: the later turn that
/// starts the agent again is refused before it starts a process.
#[tokio::test]
async fn a_signin_restart_goes_through_the_session_gate() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let signed_in = dir.path().join("signed-in");
    let mut flavor = Flavor::new(&[
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
        (
            "GOAT_ACP_STDERR_LINE",
            "LOGIN https://example.invalid/device",
        ),
        ("GOAT_ACP_AUTH_REQUIRED", "1"),
        ("GOAT_ACP_AUTH_STATE_PATH", signed_in.to_str().unwrap()),
    ]);
    flavor.stderr_url = true;
    let session_gate = Arc::new(TestGate::scripted(vec![Step::Allow, Step::Refuse]));
    let handle = factory(flavor)
        .start_gated(memory_spec(dir.path()), gate(&session_gate))
        .await
        .expect("a start that needs sign-in hands back a pending session");
    assert!(handle.session.send_gate_support());
    let first = handle
        .session
        .start_turn(input("hi"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(first, TurnStartResult::Declined { .. }),
        "{first:?}"
    );
    std::fs::write(&signed_in, "").unwrap();
    let refused = handle
        .session
        .start_turn(input("hi"), &settings(RuntimeMode::FullAccess))
        .await;
    declined_refused(&refused);
    assert_eq!(logged(&log, "initialize").len(), 1, "{:?}", read_log(&log));
    assert!(prompt_texts(&log).is_empty());
    handle.session.shutdown().await;
}

/// The host's stop during a start reaches the sign-in session while it is still starting the
/// agent (its session/new waits for a permit): once the agent is up the start is declined as
/// stopped, with no prompt and no TurnStarted. A stop sent while no start is in flight belongs
/// to no start: the next turn runs.
#[tokio::test]
async fn a_signin_start_stopped_while_the_agent_starts_writes_no_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let signed_in = dir.path().join("signed-in");
    let mut flavor = Flavor::new(&[
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
        (
            "GOAT_ACP_STDERR_LINE",
            "LOGIN https://example.invalid/device",
        ),
        ("GOAT_ACP_AUTH_REQUIRED", "1"),
        ("GOAT_ACP_AUTH_STATE_PATH", signed_in.to_str().unwrap()),
    ]);
    flavor.stderr_url = true;
    let hold = Arc::new(Semaphore::new(0));
    let session_gate = Arc::new(TestGate::scripted(vec![
        Step::Allow,
        Step::Hold(Arc::clone(&hold)),
        Step::Allow,
        Step::Allow,
    ]));
    let mut handle = factory(flavor)
        .start_gated(memory_spec(dir.path()), gate(&session_gate))
        .await
        .expect("a start that needs sign-in hands back a pending session");
    let first = handle
        .session
        .start_turn(input("hi"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(first, TurnStartResult::Declined { .. }),
        "{first:?}"
    );
    std::fs::write(&signed_in, "").unwrap();
    let run = settings(RuntimeMode::FullAccess).with_run_id(Some(goat2_contracts::RunId::from(
        "stopped-while-signing-in",
    )));
    let turn = handle.session.start_turn(input("hi"), &run);
    let stop = async {
        wait_for("the restarted agent to wait for its session permit", || {
            session_gate.events().contains(&"acquire 2".to_string())
        })
        .await;
        handle.session.interrupt("").await.expect("stop");
        hold.add_permits(1);
    };
    let (stopped, ()) =
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(turn, stop) })
            .await
            .expect("the start ends once the agent is up");
    assert!(
        matches!(&stopped, TurnStartResult::Declined { reason } if reason.contains("stopped")),
        "{stopped:?}"
    );
    assert!(prompt_texts(&log).is_empty(), "{:?}", read_log(&log));
    while let Ok(event) = handle.events.try_recv() {
        assert!(
            !matches!(event, EngineEvent::TurnStarted { .. }),
            "{event:?}"
        );
    }
    // A late stop, with no start in flight, does not stop the next start.
    handle.session.interrupt("").await.expect("late stop");
    let next = settings(RuntimeMode::FullAccess)
        .with_run_id(Some(goat2_contracts::RunId::from("after-a-late-stop")));
    let started = handle.session.start_turn(input("again"), &next).await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn pending_signin_exposes_capabilities_only_after_a_live_session_is_installed() {
    let dir = tempfile::tempdir().unwrap();
    let signed_in = dir.path().join("signed-in");
    let mut flavor = Flavor::new(&[
        (
            "GOAT_ACP_STDERR_LINE",
            "LOGIN https://example.invalid/device",
        ),
        ("GOAT_ACP_AUTH_REQUIRED", "1"),
        ("GOAT_ACP_AUTH_STATE_PATH", signed_in.to_str().unwrap()),
    ]);
    flavor.stderr_url = true;
    let handle = factory(flavor)
        .start(memory_spec(dir.path()))
        .await
        .unwrap();
    assert!(handle.session.live_capabilities().is_none());
    let first = handle
        .session
        .start_turn(input("hi"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(first, TurnStartResult::Declined { .. }),
        "{first:?}"
    );
    std::fs::write(&signed_in, "").unwrap();
    let second = handle
        .session
        .start_turn(input("hi"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(second, TurnStartResult::Accepted { .. }),
        "{second:?}"
    );
    assert!(handle.session.live_capabilities().is_some());
    handle.session.shutdown().await;
}

#[tokio::test]
async fn signin_pending_binds_and_cleans_up_goat_turn_without_leaking_across_turns() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let signed_in = dir.path().join("signed-in");
    let mut flavor = Flavor::new(&[
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
        (
            "GOAT_ACP_STDERR_LINE",
            "LOGIN https://example.invalid/device",
        ),
        ("GOAT_ACP_AUTH_REQUIRED", "1"),
        ("GOAT_ACP_AUTH_STATE_PATH", signed_in.to_str().unwrap()),
    ]);
    flavor.stderr_url = true;
    let hold = Arc::new(Semaphore::new(0));
    let session_gate = Arc::new(TestGate::scripted(vec![
        Step::Allow,
        Step::Hold(Arc::clone(&hold)),
        Step::Allow,
        Step::Allow,
    ]));
    let mut handle = factory(flavor)
        .start_gated(memory_spec(dir.path()), gate(&session_gate))
        .await
        .expect("a start that needs sign-in hands back a pending session");

    // 1. Declined first turn (waiting for sign-in): goatTurn must never be sent or retained.
    handle
        .session
        .set_goat_turn(Some("goat-turn-declined-before-signin".into()));
    let declined = handle
        .session
        .start_turn(input("before-signin"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(declined, TurnStartResult::Declined { .. }),
        "{declined:?}"
    );
    assert!(
        logged(&log, "session/prompt").is_empty(),
        "declined sign-in turn must not send session/prompt"
    );

    // 2. Sign-in finishes, then a restart turn is stopped while starting: its goatTurn must not be sent or leaked.
    std::fs::write(&signed_in, "").unwrap();
    handle
        .session
        .set_goat_turn(Some("goat-turn-stopped-during-restart".into()));
    let run = settings(RuntimeMode::FullAccess).with_run_id(Some(goat2_contracts::RunId::from(
        "stopped-signin-goat-turn",
    )));
    let turn = handle.session.start_turn(input("stopped"), &run);
    let stop = async {
        wait_for("restarted agent to wait for session permit", || {
            session_gate.events().contains(&"acquire 2".to_string())
        })
        .await;
        handle.session.interrupt("").await.expect("stop");
        hold.add_permits(1);
    };
    let (stopped, ()) =
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(turn, stop) })
            .await
            .expect("stopped start finishes");
    assert!(
        matches!(&stopped, TurnStartResult::Declined { reason } if reason.contains("stopped")),
        "{stopped:?}"
    );
    assert!(
        logged(&log, "session/prompt").is_empty(),
        "stopped restart must not send session/prompt"
    );

    // 3. Subsequent turn WITHOUT calling set_goat_turn must NOT inherit either declined/stopped turn's ID.
    async fn wait_turn_done(events: &mut tokio::sync::mpsc::UnboundedReceiver<EngineEvent>) {
        tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(ev) = events.recv().await {
                if matches!(ev, EngineEvent::TurnFinished { .. }) {
                    return;
                }
            }
            panic!("event stream closed before TurnFinished");
        })
        .await
        .expect("TurnFinished");
    }
    let third = handle
        .session
        .start_turn(input("no-turn-id"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(third, TurnStartResult::Accepted { .. }),
        "{third:?}"
    );
    wait_turn_done(&mut handle.events).await;

    // 4. Next turn with an explicit goatTurn forwards it cleanly.
    handle
        .session
        .set_goat_turn(Some("goat-turn-live-after-signin".into()));
    let fourth = handle
        .session
        .start_turn(input("with-turn-id"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(fourth, TurnStartResult::Accepted { .. }),
        "{fourth:?}"
    );
    wait_turn_done(&mut handle.events).await;

    // 5. Clearing goatTurn (e.g. sharing turned off) removes it cleanly on the next turn.
    handle.session.set_goat_turn(None);
    let fifth = handle
        .session
        .start_turn(input("cleared-turn-id"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(fifth, TurnStartResult::Accepted { .. }),
        "{fifth:?}"
    );
    wait_turn_done(&mut handle.events).await;

    let prompts = logged(&log, "session/prompt");
    let turn_ids: Vec<Option<String>> = prompts
        .iter()
        .map(|req| {
            req.pointer("/params/_meta/goatTurn")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(
        turn_ids,
        vec![None, Some("goat-turn-live-after-signin".to_owned()), None,],
        "prompts: {prompts:?}"
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn signin_pending_forwards_goat_turn_on_restart_turn_after_signin() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let signed_in = dir.path().join("signed-in");
    let mut flavor = Flavor::new(&[
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
        (
            "GOAT_ACP_STDERR_LINE",
            "LOGIN https://example.invalid/device",
        ),
        ("GOAT_ACP_AUTH_REQUIRED", "1"),
        ("GOAT_ACP_AUTH_STATE_PATH", signed_in.to_str().unwrap()),
    ]);
    flavor.stderr_url = true;
    let mut handle = factory(flavor)
        .start(memory_spec(dir.path()))
        .await
        .expect("pending signin handle");

    // First turn declined while awaiting sign-in.
    handle
        .session
        .set_goat_turn(Some("goat-turn-declined".into()));
    let first = handle
        .session
        .start_turn(input("first"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(first, TurnStartResult::Declined { .. }),
        "{first:?}"
    );

    // Sign-in completes; second turn sets a fresh goatTurn and restarts the live agent.
    std::fs::write(&signed_in, "").unwrap();
    handle
        .session
        .set_goat_turn(Some("goat-turn-restarted".into()));
    let second = handle
        .session
        .start_turn(input("second"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(second, TurnStartResult::Accepted { .. }),
        "{second:?}"
    );
    tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(ev) = handle.events.recv().await {
            if matches!(ev, EngineEvent::TurnFinished { .. }) {
                return;
            }
        }
        panic!("event stream closed before TurnFinished");
    })
    .await
    .expect("TurnFinished");

    // Third turn without set_goat_turn must not leak goat-turn-restarted.
    let third = handle
        .session
        .start_turn(input("third"), &settings(RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(third, TurnStartResult::Accepted { .. }),
        "{third:?}"
    );
    tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(ev) = handle.events.recv().await {
            if matches!(ev, EngineEvent::TurnFinished { .. }) {
                return;
            }
        }
        panic!("event stream closed before TurnFinished");
    })
    .await
    .expect("TurnFinished");

    let prompts = logged(&log, "session/prompt");
    let turn_ids: Vec<Option<String>> = prompts
        .iter()
        .map(|req| {
            req.pointer("/params/_meta/goatTurn")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
        .collect();
    assert_eq!(
        turn_ids,
        vec![Some("goat-turn-restarted".to_owned()), None],
        "prompts: {prompts:?}"
    );
    handle.session.shutdown().await;
}
