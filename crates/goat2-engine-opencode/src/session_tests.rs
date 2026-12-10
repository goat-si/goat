//! [NativeSession] over a scripted backend: gating, steer bookkeeping, timeouts, scrubbing, exit.

use std::sync::Mutex;

use goat2_contracts::{
    BlobRef, ChatAttachment, InputId, ModelSelection, ProviderInstanceId, RuntimeMode,
};
use goat2_engine_api::{EngineEvent, EngineInputKind, SendRefused, SteerStatus};
use goat2_engine_sdk::helper_redaction::HelperRedaction;
use tokio::sync::mpsc;

use super::*;

#[derive(Default)]
struct Script {
    calls: Mutex<Vec<String>>,
    inputs: Mutex<Vec<Input>>,
    steer: Mutex<Option<SteerResult>>,
    hang: AtomicBool,
    fail_with: Mutex<Option<String>>,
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
        ProviderInstanceId::from("opencode"),
        HelperRedaction::from_server_password(Some("hunter2-password"), None),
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
    let inputs = script.inputs.lock().unwrap();
    let paths: Vec<Option<String>> = inputs[0]
        .attachments
        .iter()
        .map(|(_, path)| path.as_ref().map(|p| p.to_string_lossy().into_owned()))
        .collect();
    assert_eq!(paths, [Some("/saved/a.png".to_owned()), None]);
    drop(inputs);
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
    let (sink, _rx) = EventSink::new(
        ThreadId::new("t"),
        ProviderInstanceId::from("opencode"),
        HelperRedaction::default(),
    );
    let dynamic: Arc<dyn Sink> = sink;
    dynamic.log(crate::seam::LogLevel::Info, "ok");
}
