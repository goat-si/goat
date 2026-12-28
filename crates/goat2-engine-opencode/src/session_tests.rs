//! [NativeSession] over a scripted backend: gating, steer bookkeeping, timeouts, scrubbing, exit.

use std::sync::Mutex;

use goat2_contracts::{
    BlobRef, ChatAttachment, InputId, ModelSelection, ProviderInstanceId, RuntimeMode,
};
use goat2_engine_api::{
    EngineEvent, EngineInputKind, ProgramStatus, RunningProgram, SendRefused, SteerStatus,
    SubagentDetail,
};
use goat2_engine_sdk::event_redaction::EngineRedaction;
use tokio::sync::mpsc;

use super::*;

#[derive(Default)]
struct Script {
    calls: Mutex<Vec<String>>,
    inputs: Mutex<Vec<Input>>,
    steer: Mutex<Option<SteerResult>>,
    hang: AtomicBool,
    fail_with: Mutex<Option<String>>,
    background: AtomicBool,
    program: Mutex<Option<RunningProgram>>,
    detail: Mutex<Option<SubagentDetail>>,
}

struct FakeBackend(Arc<Script>);

#[async_trait]
impl Backend for FakeBackend {
    fn engine_ref(&self) -> String {
        "ses_fake".into()
    }
    fn process_group_id(&self) -> Option<i32> {
        None
    }
    fn has_pending_background_work(&self) -> bool {
        self.0.background.load(Ordering::SeqCst)
    }
    fn running_program(&self) -> Option<RunningProgram> {
        self.0.program.lock().unwrap().clone()
    }
    fn program_status(&self) -> ProgramStatus {
        ProgramStatus::Stale
    }
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<SubagentDetail>, EngineError> {
        match self.0.fail_with.lock().unwrap().clone() {
            Some(message) => Err(EngineError::Transport(message)),
            None if item_id == "child-item" => Ok(self.0.detail.lock().unwrap().clone()),
            None => Ok(None),
        }
    }
    async fn stop_subagent(&self, item_id: &str) -> Result<(), EngineError> {
        self.0.calls.lock().unwrap().push(format!("stop {item_id}"));
        Ok(())
    }
    async fn goal_control(
        &self,
        _action: goat2_contracts::GoalControlAction,
    ) -> Result<goat2_engine_api::EngineGoalControlResult, EngineError> {
        Ok(goat2_engine_api::EngineGoalControlResult {
            goal: Some(secret_goal()),
            cleared: false,
            resumed_turn_id: None,
        })
    }
    async fn start_turn(&self, inputs: Vec<Input>, _settings: Settings) -> TurnStartResult {
        self.0.calls.lock().unwrap().push("start_turn".into());
        self.0.inputs.lock().unwrap().extend(inputs);
        if self.0.hang.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        TurnStartResult::Accepted {
            turn_id: "turn".into(),
        }
    }
    async fn steer(&self, _turn_id: &str, _inputs: Vec<Input>) -> SteerResult {
        self.0.calls.lock().unwrap().push("steer".into());
        self.0
            .steer
            .lock()
            .unwrap()
            .clone()
            .unwrap_or(SteerResult::Accepted)
    }
    async fn interrupt(&self, _turn_id: &str) -> Result<(), EngineError> {
        self.0.calls.lock().unwrap().push("interrupt".into());
        match self.0.fail_with.lock().unwrap().clone() {
            Some(message) => Err(EngineError::Transport(message)),
            None => Ok(()),
        }
    }
    async fn answer_request(&self, _key: &str, _answer: RequestAnswer) -> Result<(), EngineError> {
        Ok(())
    }
    async fn set_config(&self, _settings: Settings) -> Result<(), EngineError> {
        Err(EngineError::Unsupported("set_config".into()))
    }
    async fn start_continuation(
        &self,
        _key: &str,
        _inputs: Vec<Input>,
        _settings: Settings,
    ) -> TurnStartResult {
        self.0.calls.lock().unwrap().push("continue".into());
        TurnStartResult::Declined {
            reason: "no continuation".into(),
        }
    }
    async fn withdraw_memory(
        &self,
        _instructions: Option<Instructions>,
    ) -> Result<(), EngineError> {
        std::future::pending::<()>().await;
        Ok(())
    }
    async fn shutdown(&self) {
        self.0.calls.lock().unwrap().push("shutdown".into());
    }
    async fn force_shutdown(&self) {
        self.0.calls.lock().unwrap().push("force_shutdown".into());
        if self.0.hang.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
    }
}

fn secret_goal() -> goat2_contracts::ProviderGoal {
    serde_json::from_value(serde_json::json!({
        "objective": "log in with hunter2-password", "status": "paused",
        "lastCheck": "hunter2-password was refused",
    }))
    .unwrap()
}

struct Gate {
    refuse: bool,
    acquired: Mutex<u32>,
}

#[async_trait]
impl SendGate for Gate {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        if self.refuse {
            return Err(SendRefused);
        }
        *self.acquired.lock().unwrap() += 1;
        Ok(SendPermit::new(()))
    }
}

fn session(
    gate: Option<Arc<dyn SendGate>>,
    inbox: bool,
) -> (
    NativeSession,
    Arc<Script>,
    mpsc::UnboundedReceiver<EngineEvent>,
) {
    let script = Arc::new(Script::default());
    let (sink, rx) = EventSink::new(
        ThreadId::new("t1"),
        EngineRedaction::from_server_password(Some("hunter2-password"), None),
    );
    if inbox {
        sink.track_unread_steers();
    }
    let resolver: AttachmentResolver = Arc::new(|thread, attachment| {
        (thread.as_str() == "t1" && attachment.id == "known").then(|| "/saved/a.png".into())
    });
    let session = NativeSession::new(
        Arc::new(FakeBackend(Arc::clone(&script))),
        sink,
        ThreadId::new("t1"),
        Some(resolver),
        gate,
    );
    (session, script, rx)
}

fn attachment(id: &str, kind: &str) -> ChatAttachment {
    serde_json::from_value(serde_json::json!({
        "type": kind, "id": id, "name": "a.png", "mimeType": "image/png", "sizeBytes": 1,
        "blob": BlobRef { path: "blobs/a.png".into(), size_bytes: 1 },
    }))
    .unwrap()
}

fn input(id: &str, attachments: Vec<ChatAttachment>) -> EngineInput {
    EngineInput {
        kind: EngineInputKind::Prompt,
        input_id: InputId::from(id),
        text: "hello".into(),
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        attachments,
    }
}

fn turn_settings() -> TurnSettings {
    TurnSettings::new(
        ModelSelection {
            instance_id: ProviderInstanceId::from("opencode"),
            model: "opencode/m".into(),
            options: None,
        },
        RuntimeMode::FullAccess,
    )
}

fn drain(rx: &mut mpsc::UnboundedReceiver<EngineEvent>) -> Vec<EngineEvent> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        out.push(event);
    }
    out
}

#[tokio::test]
async fn attachments_resolve_to_saved_files_and_unknown_kinds_are_declined() {
    let (session, script, _rx) = session(None, false);
    let accepted = session
        .start_turn(
            vec![input(
                "i1",
                vec![attachment("known", "image"), attachment("lost", "image")],
            )],
            &turn_settings(),
        )
        .await;
    assert!(matches!(accepted, TurnStartResult::Accepted { .. }));
    let paths: Vec<Option<String>> = script.inputs.lock().unwrap()[0]
        .attachments
        .iter()
        .map(|(_, path)| path.as_ref().map(|p| p.to_string_lossy().into_owned()))
        .collect();
    assert_eq!(paths, [Some("/saved/a.png".to_owned()), None]);
    let declined = session
        .start_turn(
            vec![input("i2", vec![attachment("x", "hologram")])],
            &turn_settings(),
        )
        .await;
    assert_eq!(
        declined,
        TurnStartResult::Declined {
            reason: "Unsupported attachment type: hologram".into()
        }
    );
    assert_eq!(script.calls.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_refusing_gate_sends_nothing_and_an_open_one_is_taken_per_write() {
    let refusing: Arc<dyn SendGate> = Arc::new(Gate {
        refuse: true,
        acquired: Mutex::new(0),
    });
    let (session, script, _rx) = session(Some(refusing), false);
    let declined = session
        .start_turn(vec![input("i1", vec![])], &turn_settings())
        .await;
    assert_eq!(
        declined,
        TurnStartResult::Declined {
            reason: SEND_REFUSED_MEMORY_WITHDRAWN.into()
        }
    );
    assert!(matches!(
        session.steer("turn", vec![input("i2", vec![])]).await,
        SteerResult::Declined { .. }
    ));
    assert!(script.calls.lock().unwrap().is_empty());

    let open = Arc::new(Gate {
        refuse: false,
        acquired: Mutex::new(0),
    });
    let (session, _script, _rx) = self::session(Some(open.clone()), false);
    session
        .start_turn(vec![input("i1", vec![])], &turn_settings())
        .await;
    session.steer("turn", vec![input("i2", vec![])]).await;
    assert_eq!(*open.acquired.lock().unwrap(), 2);
    let declined_continuation = session
        .start_continuation("bg", vec![], &turn_settings())
        .await;
    assert!(matches!(
        declined_continuation,
        TurnStartResult::Declined { .. }
    ));
    assert_eq!(
        *open.acquired.lock().unwrap(),
        2,
        "continuations are not gated"
    );
}

#[tokio::test]
async fn an_inbox_engine_reports_accepted_unread_steers_cancelled_at_exit() {
    let (session, script, mut rx) = session(None, true);
    assert_eq!(
        session.steer("turn", vec![input("kept", vec![])]).await,
        SteerResult::Accepted
    );
    *script.steer.lock().unwrap() = Some(SteerResult::Declined {
        reason: "busy".into(),
    });
    assert!(matches!(
        session.steer("turn", vec![input("refused", vec![])]).await,
        SteerResult::Declined { .. }
    ));
    session.shutdown().await;
    session.shutdown().await;
    let events = drain(&mut rx);
    assert_eq!(events.len(), 2, "{events:?}");
    assert!(matches!(
        &events[0],
        EngineEvent::SteerUpdated { input_ids, status: SteerStatus::Cancelled { .. }, .. }
            if input_ids == &vec![InputId::from("kept")]
    ));
    assert!(matches!(&events[1], EngineEvent::Exited { reason } if reason == SHUTDOWN_REASON));
    assert!(session.is_exited());
    let calls = script.calls.lock().unwrap();
    assert_eq!(calls.iter().filter(|c| *c == "shutdown").count(), 1);
}

#[tokio::test(start_paused = true)]
async fn calls_are_bounded() {
    let (session, script, _rx) = session(None, false);
    script.hang.store(true, Ordering::SeqCst);
    assert!(matches!(
        session
            .start_turn(vec![input("i1", vec![])], &turn_settings())
            .await,
        TurnStartResult::Unknown { .. }
    ));
    assert!(matches!(
        session.withdraw_memory(None).await,
        Err(EngineError::Transport(m)) if m.contains("memory withdrawal")
    ));
}

#[tokio::test]
async fn errors_are_scrubbed_and_unsupported_stays_unsupported() {
    let (session, script, _rx) = session(None, false);
    *script.fail_with.lock().unwrap() = Some("abort failed for hunter2-password".into());
    let error = session.interrupt("turn").await.unwrap_err();
    assert!(!error.to_string().contains("hunter2-password"), "{error}");
    assert!(matches!(
        session.set_config(&turn_settings()).await,
        Err(EngineError::Unsupported(_))
    ));
    assert!(session.is_resumable());
    assert!(session.send_gate_support());
    assert_eq!(session.process_group_id(), None);
    assert!(!session.uses_os_group_rss());
}

#[test]
fn unknown_runtime_modes_run_as_approval_required() {
    assert_eq!(
        safe_runtime_mode(&RuntimeMode::Unknown("weird".into())),
        RuntimeMode::ApprovalRequired
    );
    assert_eq!(
        safe_runtime_mode(&RuntimeMode::FullAccess),
        RuntimeMode::FullAccess
    );
}

#[test]
fn the_sink_trait_object_is_usable_from_backends() {
    let (sink, _rx) = EventSink::new(ThreadId::new("t"), EngineRedaction::default());
    let dynamic: Arc<dyn Sink> = sink;
    dynamic.log(crate::seam::LogLevel::Warn, "ok");
}

#[tokio::test]
async fn the_host_sees_background_work_and_the_running_program_without_its_private_home() {
    let script = Arc::new(Script::default());
    let home = std::path::Path::new("/private/instances/opencode-home");
    let (sink, _rx) = EventSink::new(
        ThreadId::new("t1"),
        EngineRedaction::from_server_password(None, Some(home)),
    );
    let session = NativeSession::new(
        Arc::new(FakeBackend(Arc::clone(&script))),
        sink,
        ThreadId::new("t1"),
        None,
        None,
    );
    assert!(!session.has_pending_background_work());
    script.background.store(true, Ordering::SeqCst);
    assert!(session.has_pending_background_work());
    assert_eq!(session.running_program(), None);
    *script.program.lock().unwrap() = Some(RunningProgram {
        path: "/private/instances/opencode-home/bin/opencode".into(),
        version: Some("1.17.0".into()),
    });
    let program = session.running_program().expect("a program");
    assert_eq!(program.path, "<instance home>/bin/opencode");
    assert_eq!(program.version.as_deref(), Some("1.17.0"));
    assert_eq!(session.program_status(), ProgramStatus::Stale);
}

#[tokio::test(start_paused = true)]
async fn a_forced_shutdown_is_bounded_ends_with_its_reason_and_leaves_nothing_to_stop() {
    let (session, script, mut rx) = session(None, false);
    script.hang.store(true, Ordering::SeqCst);
    let started = tokio::time::Instant::now();
    session.force_shutdown("stopped by hunter2-password").await;
    assert!(started.elapsed() <= Duration::from_secs(2));
    session.shutdown().await;
    assert_eq!(*script.calls.lock().unwrap(), ["force_shutdown"]);
    let events = drain(&mut rx);
    assert_eq!(events.len(), 1, "{events:?}");
    assert!(
        matches!(&events[0], EngineEvent::Exited { reason }
            if reason.starts_with("stopped by") && !reason.contains("hunter2")),
        "{events:?}"
    );
    assert!(session.is_exited());
}

fn step(text: String) -> goat2_contracts::SubagentStep {
    goat2_contracts::SubagentStep {
        kind: goat2_contracts::SubagentStepKind::Model,
        at: None,
        model: Some("test\u{2028}model\n".into()),
        text: Some(text),
        tools: Some(vec!["ba\nsh".into(); 20]),
        error: None,
    }
}

fn detail(steps: Vec<goat2_contracts::SubagentStep>) -> SubagentDetail {
    SubagentDetail {
        activity: goat2_contracts::SubagentActivity {
            steps,
            truncated: false,
        },
        result: Some("done with hunter2-password".into()),
        model: Some("test/model".into()),
        duration_ms: Some(5),
    }
}

#[tokio::test]
async fn a_subagent_detail_is_scrubbed_before_it_is_cut_to_the_contract_limits() {
    use goat2_contracts::limits::{
        SUBAGENT_ACTIVITY_MAX_BYTES, SUBAGENT_ACTIVITY_MAX_STEPS, SUBAGENT_STEP_TEXT_MAX_UTF16,
    };
    let (session, script, _rx) = session(None, false);
    assert_eq!(
        session.read_subagent_detail("child-item").await.unwrap(),
        None
    );

    // The password straddles the cut: cutting first would leave half of it readable.
    let straddling = format!(
        "{}hunter2-password{}",
        "x".repeat(SUBAGENT_STEP_TEXT_MAX_UTF16 - 20),
        "y".repeat(100)
    );
    *script.detail.lock().unwrap() = Some(detail(vec![step("short".into()), step(straddling)]));
    let read = session
        .read_subagent_detail("child-item")
        .await
        .unwrap()
        .expect("a detail");
    let wire = serde_json::to_string(&read.activity).expect("within the contract");
    assert!(!wire.contains("hunter2"), "{wire}");
    assert!(!read.result.unwrap().contains("hunter2-password"));
    assert!(read.activity.truncated);
    assert_eq!(read.activity.steps[0].text.as_deref(), Some("short"));
    assert_eq!(read.activity.steps[0].model.as_deref(), Some("test model"));
    assert_eq!(
        read.activity.steps[0].tools.as_ref().map(Vec::len),
        Some(16)
    );
    assert_eq!(read.activity.steps[0].tools.as_ref().unwrap()[0], "ba sh");
    assert_eq!(read.duration_ms, Some(5));

    // The final answer is bounded too, on a character boundary.
    let mut long = detail(Vec::new());
    long.result = Some("\u{d55c}".repeat(200_000));
    *script.detail.lock().unwrap() = Some(long);
    let read = session.read_subagent_detail("child-item").await.unwrap();
    let result = read.unwrap().result.unwrap();
    assert!(result.len() <= goat2_contracts::limits::TOOL_OUTPUT_BLOB_MAX_BYTES);
    assert!(result.ends_with(TOOL_OUTPUT_TRUNCATED_MARKER));

    // Too many steps: the newest stay, oldest first.
    let many = (0..SUBAGENT_ACTIVITY_MAX_STEPS + 7).map(|n| step(format!("step {n}")));
    *script.detail.lock().unwrap() = Some(detail(many.collect()));
    let read = session.read_subagent_detail("child-item").await.unwrap();
    let activity = read.unwrap().activity;
    assert_eq!(activity.steps.len(), SUBAGENT_ACTIVITY_MAX_STEPS);
    assert_eq!(activity.steps[0].text.as_deref(), Some("step 7"));
    assert!(activity.truncated);

    // Too many bytes.
    let wide = (0..150).map(|_| step("\u{d55c}".repeat(SUBAGENT_STEP_TEXT_MAX_UTF16)));
    *script.detail.lock().unwrap() = Some(detail(wide.collect()));
    let read = session.read_subagent_detail("child-item").await.unwrap();
    let activity = read.unwrap().activity;
    let bytes = serde_json::to_vec(&activity).expect("within the contract");
    assert!(bytes.len() <= SUBAGENT_ACTIVITY_MAX_BYTES);
    assert!(activity.truncated && activity.steps.len() > 1);

    assert_eq!(session.read_subagent_detail("other").await.unwrap(), None);
    *script.fail_with.lock().unwrap() = Some("no answer for hunter2-password".into());
    let error = session.read_subagent_detail("child-item").await;
    assert!(!error.unwrap_err().to_string().contains("hunter2"));
}

/// Neither generation streams a running tool's output, so the flag must not promise it.
#[test]
fn the_static_capabilities_promise_started_tools_but_no_streamed_output() {
    let capabilities = goat2_engine_sdk::capabilities::opencode();
    assert!(capabilities.tools.emits_tool_started);
    assert!(!capabilities.streaming.streams_tool_output);
}

#[tokio::test]
async fn a_subagent_stop_and_a_goal_change_reach_the_backend_and_the_goal_is_scrubbed() {
    let (session, script, mut rx) = session(None, false);
    session.stop_subagent("child-item").await.unwrap();
    assert_eq!(*script.calls.lock().unwrap(), ["stop child-item"]);
    let action = goat2_contracts::GoalControlAction::Pause;
    let done = session.goal_control(action, None).await.unwrap();
    session.sink.goal_updated(Some(secret_goal()));
    let printed = format!("{done:?} {:?}", drain(&mut rx));
    assert_eq!(printed.matches("log in with").count(), 2, "{printed}");
    assert!(!printed.contains("hunter2"), "{printed}");
}
