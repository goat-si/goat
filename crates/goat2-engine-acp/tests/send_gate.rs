//! Every ACP write carrying GOAT memory is checked through the host send gate.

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

fn request_log_flavor(log: &std::path::Path) -> Flavor {
    Flavor::new(&[("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap())])
}

fn system_prompt_flavor(log: &std::path::Path) -> Flavor {
    Flavor::new(&[
        ("GOAT_ACP_SYSTEM_PROMPT", "1"),
        ("GOAT_ACP_REQUEST_LOG_PATH", log.to_str().unwrap()),
    ])
}

async fn start_memory(flavor: Flavor, cwd: &std::path::Path) -> EngineHandle {
    factory(flavor)
        .start(memory_spec(cwd))
        .await
        .expect("start")
}

async fn start_memory_gated(
    flavor: Flavor,
    cwd: &std::path::Path,
    send_gate: &Arc<TestGate>,
) -> EngineHandle {
    factory(flavor)
        .start_gated(memory_spec(cwd), gate(send_gate))
        .await
        .expect("start")
}

async fn start_turn(handle: &EngineHandle, text: &str, mode: RuntimeMode) -> TurnStartResult {
    handle
        .session
        .start_turn(input(text), &settings(mode))
        .await
}

async fn start_gated_turn(
    handle: &EngineHandle,
    text: &str,
    mode: RuntimeMode,
    send_gate: &Arc<TestGate>,
) -> TurnStartResult {
    handle
        .session
        .start_turn_gated(input(text), &settings(mode), gate(send_gate))
        .await
}

async fn wait_for_acquire(gate: &Arc<TestGate>, number: usize, what: &str) {
    let event = format!("acquire {number}");
    wait_for(what, || gate.events().contains(&event)).await;
}

enum Step {
    Allow,
    Refuse,
    Hold(Arc<Semaphore>),
}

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

fn accepted(result: &TurnStartResult) {
    assert!(
        matches!(result, TurnStartResult::Accepted { .. }),
        "{result:?}"
    );
}

fn declined(result: &TurnStartResult) {
    assert!(
        matches!(result, TurnStartResult::Declined { .. }),
        "{result:?}"
    );
}

fn assert_stopped(result: &TurnStartResult) {
    assert!(
        matches!(result, TurnStartResult::Declined { reason } if reason.contains("stopped")),
        "{result:?}"
    );
}

fn no_prompts(log: &std::path::Path) {
    assert!(prompt_texts(log).is_empty(), "{:?}", read_log(log));
}

fn no_turn_started(handle: &mut EngineHandle) {
    while let Ok(event) = handle.events.try_recv() {
        assert!(
            !matches!(event, EngineEvent::TurnStarted { .. }),
            "{event:?}"
        );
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

#[tokio::test]
async fn a_refused_start_spawns_nothing_and_is_not_allowed() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let factory = factory(system_prompt_flavor(&log));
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

#[tokio::test]
async fn a_refused_turn_writes_no_prompt_and_keeps_the_preamble_for_the_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut handle = start_memory_gated(
        request_log_flavor(&log),
        dir.path(),
        &Arc::new(TestGate::new(true)),
    )
    .await;
    assert!(!logged(&log, "session/new")[0].to_string().contains(MEMORY));
    let refusing = Arc::new(TestGate::new(false));
    let refused_settings = settings(RuntimeMode::FullAccess)
        .with_run_id(Some(goat2_contracts::RunId::from("refused-run")));
    let refused = handle
        .session
        .start_turn_gated(input(RECALL), &refused_settings, gate(&refusing))
        .await;
    declined_refused(&refused);
    no_turn_started(&mut handle);
    assert_eq!(refusing.events(), vec!["acquire 1", "refused 1"]);
    no_prompts(&log);
    let allowing = Arc::new(TestGate::new(true));
    let started = start_gated_turn(&handle, "one", RuntimeMode::FullAccess, &allowing).await;
    accepted(&started);
    assert_eq!(until_finished(&mut handle).await, TurnOutcome::Done);
    let prompts = prompt_texts(&log);
    assert_eq!(prompts.len(), 1, "{prompts:?}");
    assert!(prompts[0].contains(MEMORY), "{prompts:?}");
    assert!(prompts[0].contains("one"), "{prompts:?}");
    assert!(!prompts[0].contains("Likes tea"), "{prompts:?}");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_first_prompt_with_the_preamble_goes_through_the_session_gate() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let session_gate = Arc::new(TestGate::scripted(vec![Step::Allow, Step::Refuse]));
    let handle = start_memory_gated(request_log_flavor(&log), dir.path(), &session_gate).await;
    let refused = start_turn(&handle, "hi", RuntimeMode::FullAccess).await;
    declined_refused(&refused);
    no_prompts(&log);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn an_ungated_frame_is_written_while_a_gated_prompt_waits_for_its_permit() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut handle = start_memory(request_log_flavor(&log), dir.path()).await;
    let hold = Arc::new(Semaphore::new(0));
    let turn_gate = Arc::new(TestGate::scripted(vec![Step::Hold(Arc::clone(&hold))]));
    let turn_settings = settings(RuntimeMode::FullAccess);
    let turn = handle
        .session
        .start_turn_gated(input(RECALL), &turn_settings, gate(&turn_gate));
    let other = async {
        wait_for_acquire(&turn_gate, 1, "the prompt to wait for its permit").await;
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
        no_prompts(&log);
        hold.add_permits(1);
    };
    let (started, ()) =
        tokio::time::timeout(Duration::from_secs(30), async { tokio::join!(turn, other) })
            .await
            .expect("the turn starts once the permit is given");
    accepted(&started);
    assert_eq!(until_finished(&mut handle).await, TurnOutcome::Done);
    assert_eq!(prompt_texts(&log).len(), 1);
    handle.session.shutdown().await;
}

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
    let result = factory(system_prompt_flavor(&log))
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
    accepted(&started);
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

#[tokio::test]
async fn a_stop_while_a_gated_prompt_waits_writes_nothing_and_does_not_hang() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut handle = start_memory(request_log_flavor(&log), dir.path()).await;
    let hold = Arc::new(Semaphore::new(0));
    let turn_gate = Arc::new(TestGate::scripted(vec![Step::Hold(Arc::clone(&hold))]));
    let turn_settings = settings(RuntimeMode::FullAccess)
        .with_run_id(Some(goat2_contracts::RunId::from("stopped-run")));
    let turn = handle
        .session
        .start_turn_gated(input(RECALL), &turn_settings, gate(&turn_gate));
    let stop = async {
        wait_for_acquire(&turn_gate, 1, "the prompt to wait for its permit").await;
        handle.session.shutdown().await;
    };
    let (started, ()) =
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(turn, stop) })
            .await
            .expect("the stop and the turn end while the permit is still withheld");
    declined(&started);
    no_prompts(&log);
    assert_eq!(turn_gate.events(), vec!["acquire 1"]);
    no_turn_started(&mut handle);
}

#[tokio::test]
async fn a_stop_during_a_start_withdraws_the_prompt_when_its_permit_comes() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let mut handle = start_memory(request_log_flavor(&log), dir.path()).await;
    let hold = Arc::new(Semaphore::new(0));
    let turn_gate = Arc::new(TestGate::scripted(vec![Step::Hold(Arc::clone(&hold))]));
    let turn_settings = settings(RuntimeMode::FullAccess)
        .with_run_id(Some(goat2_contracts::RunId::from("stopped-while-starting")));
    let turn = handle
        .session
        .start_turn_gated(input(RECALL), &turn_settings, gate(&turn_gate));
    let stop = async {
        wait_for_acquire(&turn_gate, 1, "the prompt to wait for its permit").await;
        handle.session.interrupt("").await.expect("stop");
        hold.add_permits(1);
    };
    let (started, ()) =
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(turn, stop) })
            .await
            .expect("the start ends once the permit comes");
    assert_stopped(&started);
    no_prompts(&log);
    no_turn_started(&mut handle);
    handle.session.shutdown().await;
}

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
    let first = start_turn(&handle, "hi", RuntimeMode::FullAccess).await;
    declined(&first);
    std::fs::write(&signed_in, "").unwrap();
    let refused = start_turn(&handle, "hi", RuntimeMode::FullAccess).await;
    declined_refused(&refused);
    assert_eq!(logged(&log, "initialize").len(), 1, "{:?}", read_log(&log));
    assert!(prompt_texts(&log).is_empty());
    handle.session.shutdown().await;
}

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
    let first = start_turn(&handle, "hi", RuntimeMode::FullAccess).await;
    declined(&first);
    std::fs::write(&signed_in, "").unwrap();
    let run = settings(RuntimeMode::FullAccess).with_run_id(Some(goat2_contracts::RunId::from(
        "stopped-while-signing-in",
    )));
    let turn = handle.session.start_turn(input("hi"), &run);
    let stop = async {
        wait_for_acquire(
            &session_gate,
            2,
            "the restarted agent to wait for its session permit",
        )
        .await;
        handle.session.interrupt("").await.expect("stop");
        hold.add_permits(1);
    };
    let (stopped, ()) =
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(turn, stop) })
            .await
            .expect("the start ends once the agent is up");
    assert_stopped(&stopped);
    no_prompts(&log);
    no_turn_started(&mut handle);
    handle.session.interrupt("").await.expect("late stop");
    let next = settings(RuntimeMode::FullAccess)
        .with_run_id(Some(goat2_contracts::RunId::from("after-a-late-stop")));
    let started = handle.session.start_turn(input("again"), &next).await;
    accepted(&started);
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
    let handle = start_memory(flavor, dir.path()).await;
    assert!(handle.session.live_capabilities().is_none());
    let first = start_turn(&handle, "hi", RuntimeMode::FullAccess).await;
    declined(&first);
    std::fs::write(&signed_in, "").unwrap();
    let second = start_turn(&handle, "hi", RuntimeMode::FullAccess).await;
    accepted(&second);
    assert!(handle.session.live_capabilities().is_some());
    handle.session.shutdown().await;
}

fn signin_flavor(log: &std::path::Path, signed_in: &std::path::Path) -> Flavor {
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
    flavor
}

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

fn prompt_turn_ids(log: &std::path::Path) -> Vec<Option<String>> {
    logged(log, "session/prompt")
        .iter()
        .map(|req| {
            req.pointer("/params/_meta/goatTurn")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
        })
        .collect()
}

#[tokio::test]
async fn signin_pending_binds_and_cleans_up_goat_turn_without_leaking_across_turns() {
    let dir = tempfile::tempdir().unwrap();
    let (log, signed_in) = (dir.path().join("log.jsonl"), dir.path().join("signed-in"));
    let hold = Arc::new(Semaphore::new(0));
    let session_gate = Arc::new(TestGate::scripted(vec![
        Step::Allow,
        Step::Hold(Arc::clone(&hold)),
        Step::Allow,
        Step::Allow,
    ]));
    let mut handle =
        start_memory_gated(signin_flavor(&log, &signed_in), dir.path(), &session_gate).await;
    let full = settings(RuntimeMode::FullAccess);

    handle
        .session
        .set_goat_turn(Some("goat-turn-declined-before-signin".into()));
    let declined = handle
        .session
        .start_turn(input("before-signin"), &full)
        .await;
    assert!(
        matches!(declined, TurnStartResult::Declined { .. }),
        "{declined:?}"
    );
    assert!(logged(&log, "session/prompt").is_empty());

    std::fs::write(&signed_in, "").unwrap();
    handle
        .session
        .set_goat_turn(Some("goat-turn-stopped-during-restart".into()));
    let run = full.clone().with_run_id(Some(goat2_contracts::RunId::from(
        "stopped-signin-goat-turn",
    )));
    let turn = handle.session.start_turn(input("stopped"), &run);
    let stop = async {
        wait_for_acquire(
            &session_gate,
            2,
            "restarted agent to wait for session permit",
        )
        .await;
        handle.session.interrupt("").await.expect("stop");
        hold.add_permits(1);
    };
    let (stopped, ()) =
        tokio::time::timeout(Duration::from_secs(20), async { tokio::join!(turn, stop) })
            .await
            .expect("stopped start finishes");
    assert_stopped(&stopped);
    assert!(logged(&log, "session/prompt").is_empty());

    for (label, turn_id) in [
        ("no-turn-id", None),
        (
            "with-turn-id",
            Some(Some("goat-turn-live-after-signin".into())),
        ),
        ("cleared-turn-id", Some(None)),
    ] {
        if let Some(id) = turn_id {
            handle.session.set_goat_turn(id);
        }
        let res = handle.session.start_turn(input(label), &full).await;
        assert!(matches!(res, TurnStartResult::Accepted { .. }), "{res:?}");
        wait_turn_done(&mut handle.events).await;
    }

    assert_eq!(
        prompt_turn_ids(&log),
        vec![None, Some("goat-turn-live-after-signin".to_owned()), None]
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn signin_pending_forwards_goat_turn_on_restart_turn_after_signin() {
    let dir = tempfile::tempdir().unwrap();
    let (log, signed_in) = (dir.path().join("log.jsonl"), dir.path().join("signed-in"));
    let mut handle = start_memory(signin_flavor(&log, &signed_in), dir.path()).await;
    let full = settings(RuntimeMode::FullAccess);

    handle
        .session
        .set_goat_turn(Some("goat-turn-declined".into()));
    let first = handle.session.start_turn(input("first"), &full).await;
    declined(&first);

    std::fs::write(&signed_in, "").unwrap();
    handle
        .session
        .set_goat_turn(Some("goat-turn-restarted".into()));
    let second = handle.session.start_turn(input("second"), &full).await;
    accepted(&second);
    wait_turn_done(&mut handle.events).await;

    let third = handle.session.start_turn(input("third"), &full).await;
    accepted(&third);
    wait_turn_done(&mut handle.events).await;

    assert_eq!(
        prompt_turn_ids(&log),
        vec![Some("goat-turn-restarted".to_owned()), None]
    );
    handle.session.shutdown().await;
}
