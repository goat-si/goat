//! Port of the OpenCode 2 parts of `apps/engine-helper/test/text-generation.test.ts` (the helper's
//! `scriptedRuntime` becomes a 2.x mock behind a fake owned server) plus each fixed outcome of
//! `textGeneration.ts`.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    extract::{Path, State},
    http::{Method, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::{delete, post},
};
use goat2_engine_api::{EngineError, RefusalReason};
use serde_json::{Value, json};
use tokio::{sync::Notify, time::Instant};

use super::{
    BAD_MODEL, EMPTY, EXITED, FAILED, INTERACTIVE, LOST, NO_TEXT, PROMPT_FAILED, SCRATCH_PREFIX,
    STOPPED, TIMED_OUT, TOOLS_REFUSED, classify_call, classify_record, generate_with, with_runtime,
};
use crate::{
    seam::{ExternalServer, TextParams},
    v2::{
        runtime::{Options, Startup, classify, connect_with},
        sdk_call::CallError,
        test_support::{FakeServer, Mock, PASSWORD, Started, launcher},
    },
};

/// What the session routes answer and what they saw.
#[derive(Default)]
struct Script {
    calls: Vec<(String, String, Value)>,
    /// Held prompt answers: released when the test fires the sender.
    prompt_gate: Option<tokio::sync::oneshot::Receiver<()>>,
    prompt_answer: Option<(StatusCode, Value)>,
    create_answer: Option<(StatusCode, Value)>,
}

#[derive(Clone)]
struct Shared {
    script: Arc<Mutex<Script>>,
    prompted: Arc<Notify>,
}

fn record(shared: &Shared, method: &Method, uri: &Uri, body: Option<Value>) {
    shared.script.lock().unwrap().calls.push((
        method.to_string(),
        uri.to_string(),
        body.unwrap_or(Value::Null),
    ));
}

async fn create(
    State(shared): State<Shared>,
    method: Method,
    uri: Uri,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(&shared, &method, &uri, Some(body));
    let answer = shared.script.lock().unwrap().create_answer.clone();
    match answer {
        Some((status, body)) => (status, axum::Json(body)).into_response(),
        None => axum::Json(json!({"data": {"id": "session-v2"}})).into_response(),
    }
}

async fn prompt(
    State(shared): State<Shared>,
    method: Method,
    uri: Uri,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(&shared, &method, &uri, Some(body));
    let gate = shared.script.lock().unwrap().prompt_gate.take();
    shared.prompted.notify_one();
    if let Some(gate) = gate {
        let _ = gate.await;
    }
    let answer = shared.script.lock().unwrap().prompt_answer.clone();
    match answer {
        Some((status, body)) => (status, axum::Json(body)).into_response(),
        None => axum::Json(json!({"data": {}})).into_response(),
    }
}

async fn reply(
    State(shared): State<Shared>,
    method: Method,
    uri: Uri,
    axum::Json(body): axum::Json<Value>,
) -> StatusCode {
    record(&shared, &method, &uri, Some(body));
    StatusCode::NO_CONTENT
}

async fn no_content(State(shared): State<Shared>, method: Method, uri: Uri) -> StatusCode {
    record(&shared, &method, &uri, None);
    StatusCode::NO_CONTENT
}

async fn interrupt(
    State(shared): State<Shared>,
    method: Method,
    uri: Uri,
    Path(_id): Path<String>,
) -> Response {
    record(&shared, &method, &uri, None);
    axum::Json(json!({})).into_response()
}

struct Fixture {
    mock: Mock,
    shared: Shared,
    server: Arc<FakeServer>,
    started: Arc<Mutex<Vec<Started>>>,
}

impl Fixture {
    async fn new() -> Self {
        let shared = Shared {
            script: Arc::new(Mutex::new(Script::default())),
            prompted: Arc::new(Notify::new()),
        };
        let extra = Router::new()
            .route("/api/session", post(create))
            .route("/api/session/{id}/prompt", post(prompt))
            .route("/api/session/{id}/interrupt", post(interrupt))
            .route("/api/session/{id}", delete(no_content))
            .route("/api/session/{id}/form/{form}", delete(no_content))
            .route("/api/session/{id}/permission/{request}/reply", post(reply))
            .with_state(shared.clone());
        let mock = Mock::start(extra).await;
        mock.state.lock().unwrap().password = None;
        let server = FakeServer::new(&mock.url, "");
        Self {
            mock,
            shared,
            server,
            started: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn startup(&self) -> Startup {
        Startup {
            launcher: Some(launcher(self.server.clone(), self.started.clone())),
            ..Startup::default()
        }
    }

    async fn runtime(&self) -> crate::v2::runtime::Runtime {
        connect_with(
            Options {
                cwd: PathBuf::from("/tmp/oc2-test"),
                launch: None,
                external: None,
                skill_dirs: vec![],
                session: false,
            },
            classify,
            self.startup(),
        )
        .await
        .unwrap()
    }

    fn hold_prompt(&self) -> tokio::sync::oneshot::Sender<()> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.shared.script.lock().unwrap().prompt_gate = Some(rx);
        tx
    }

    fn calls(&self) -> Vec<(String, String, Value)> {
        self.shared.script.lock().unwrap().calls.clone()
    }

    fn called(&self, method: &str, path: &str) -> bool {
        self.calls()
            .iter()
            .any(|(m, p, _)| m == method && p.split('?').next() == Some(path))
    }

    fn emit(&self, kind: &str, data: Value) {
        self.mock.emit(json!({"type": kind, "data": data}));
    }
}

fn params(model: &str, timeout: Duration) -> TextParams {
    TextParams {
        model: model.into(),
        reasoning_effort: None,
        prompt: "Title please".into(),
        timeout,
        launch: None,
        instance_id: "opencode".into(),
        external: None,
    }
}

/// Run one generation over a started runtime while `drive` plays the server's side once the
/// prompt arrived.
async fn generate_over(
    fixture: &Fixture,
    timeout: Duration,
    drive: impl std::future::Future<Output = ()>,
) -> Result<Value, EngineError> {
    let runtime = fixture.runtime().await;
    let request = params("openai/gpt-5", timeout);
    let deadline = Instant::now() + timeout;
    let (result, ()) = tokio::join!(
        with_runtime(
            runtime,
            &request,
            std::path::Path::new("/tmp/oc2-test"),
            deadline
        ),
        async {
            fixture.shared.prompted.notified().await;
            drive.await;
        }
    );
    result
}

fn transport(error: &EngineError) -> &str {
    match error {
        EngineError::Transport(message) => message,
        other => panic!("not a transport error: {other:?}"),
    }
}

#[tokio::test]
async fn collects_text_events_rejects_permissions_and_closes() {
    let fixture = Fixture::new().await;
    let gate = fixture.hold_prompt();
    let result = generate_over(&fixture, Duration::from_secs(30), async {
        fixture.emit("permission.asked", json!({"sessionID": "session-v2", "id": "perm-1"}));
        fixture.emit("session.text.ended", json!({"sessionID": "other", "assistantMessageID": "x", "ordinal": 0, "text": "not ours"}));
        fixture.emit("session.text.ended", json!({"sessionID": "session-v2", "assistantMessageID": "a1", "ordinal": 0, "text": "draft"}));
        fixture.emit("session.text.ended", json!({"sessionID": "session-v2", "assistantMessageID": "a1", "ordinal": 0, "text": "{\"title\":\"OpenCode 2 Title\","}));
        fixture.emit("session.text.ended", json!({"sessionID": "session-v2", "assistantMessageID": "a1", "ordinal": 1, "text": "\"needsRefinement\":false}"}));
        fixture.emit("session.execution.succeeded", json!({"sessionID": "session-v2"}));
        gate.send(()).unwrap();
    })
    .await;
    assert_eq!(
        result.unwrap(),
        json!({"title": "OpenCode 2 Title", "needsRefinement": false})
    );
    let calls = fixture.calls();
    let (_, _, created) = calls
        .iter()
        .find(|(m, p, _)| m == "POST" && p == "/api/session")
        .unwrap();
    assert_eq!(
        created,
        &json!({
            "title": "GOAT text generation",
            "location": {"directory": "/tmp/oc2-test"},
            "model": {"providerID": "openai", "id": "gpt-5"},
            "permissions": [{"action": "*", "resource": "*", "effect": "ask"}],
        })
    );
    let (_, _, prompted) = calls
        .iter()
        .find(|(_, p, _)| p == "/api/session/session-v2/prompt")
        .unwrap();
    assert!(prompted["id"].as_str().unwrap().starts_with("msg_"));
    assert_eq!(prompted["text"], "Title please");
    let (_, _, replied) = calls
        .iter()
        .find(|(_, p, _)| p == "/api/session/session-v2/permission/perm-1/reply")
        .unwrap();
    assert_eq!(
        replied,
        &json!({"decision": "reject", "message": TOOLS_REFUSED})
    );
    assert!(fixture.called("POST", "/api/session/session-v2/interrupt"));
    assert!(fixture.called("DELETE", "/api/session/session-v2"));
    assert_eq!(fixture.server.closes(), 1);
}

#[tokio::test]
async fn a_timeout_interrupts_and_closes() {
    let fixture = Fixture::new().await;
    let _gate = fixture.hold_prompt();
    let error = generate_over(&fixture, Duration::from_millis(300), async {})
        .await
        .unwrap_err();
    assert_eq!(transport(&error), TIMED_OUT);
    assert!(fixture.called("POST", "/api/session/session-v2/interrupt"));
    assert_eq!(fixture.server.closes(), 1);
}

#[tokio::test]
async fn an_invalid_model_never_starts_a_server_and_a_started_runtime_is_closed() {
    let fixture = Fixture::new().await;
    for model in ["invalid-no-slash", "/model", "provider/", " "] {
        let error = generate_with(params(model, Duration::from_secs(5)), fixture.startup())
            .await
            .unwrap_err();
        assert_eq!(transport(&error), BAD_MODEL);
    }
    assert!(fixture.started.lock().unwrap().is_empty());
    assert!(fixture.mock.requests().is_empty());
    let runtime = fixture.runtime().await;
    let error = with_runtime(
        runtime,
        &params("no-slash", Duration::from_secs(5)),
        std::path::Path::new("/tmp/oc2-test"),
        Instant::now() + Duration::from_secs(5),
    )
    .await
    .unwrap_err();
    assert_eq!(transport(&error), BAD_MODEL);
    assert_eq!(fixture.server.closes(), 1);
}

#[tokio::test]
async fn failed_executions_are_classified_without_leaking_their_text() {
    for (status, secret, reason) in [
        (401, "SECRET_401_TOKEN", RefusalReason::Auth),
        (429, "SECRET_429_QUOTA", RefusalReason::Quota),
    ] {
        let fixture = Fixture::new().await;
        let gate = fixture.hold_prompt();
        let error = generate_over(&fixture, Duration::from_secs(30), async {
            fixture.emit(
                "session.execution.failed",
                json!({"sessionID": "session-v2", "error": {"type": "provider", "status": status, "message": secret}}),
            );
            gate.send(()).unwrap();
        })
        .await
        .unwrap_err();
        match &error {
            EngineError::Refused {
                reason: got,
                message,
            } => {
                assert_eq!(*got, reason);
                assert!(!message.contains(secret));
            }
            other => panic!("{other:?}"),
        }
        assert!(fixture.called("DELETE", "/api/session/session-v2"));
        assert_eq!(fixture.server.closes(), 1);
    }
    let fixture = Fixture::new().await;
    let gate = fixture.hold_prompt();
    let error = generate_over(&fixture, Duration::from_secs(30), async {
        fixture.emit(
            "session.execution.failed",
            json!({"sessionID": "session-v2", "error": {"type": "unknown", "message": "SECRET boom"}}),
        );
        gate.send(()).unwrap();
    })
    .await
    .unwrap_err();
    assert_eq!(transport(&error), NO_TEXT);
}

#[tokio::test]
async fn forms_interruptions_lost_streams_and_exits_end_with_fixed_texts() {
    type Drive = fn(&Fixture);
    let cases: [(Drive, &str); 4] = [
        (
            |fixture| {
                fixture.emit(
                    "form.created",
                    json!({"form": {"id": "form-1", "sessionID": "session-v2"}}),
                )
            },
            INTERACTIVE,
        ),
        (
            |fixture| {
                fixture.emit(
                    "session.execution.interrupted",
                    json!({"sessionID": "session-v2"}),
                )
            },
            STOPPED,
        ),
        (|fixture| fixture.mock.end(0), LOST),
        (|fixture| fixture.server.exit(), EXITED),
    ];
    for (drive, expected) in cases {
        let fixture = Fixture::new().await;
        let _gate = fixture.hold_prompt();
        let error = generate_over(&fixture, Duration::from_secs(30), async { drive(&fixture) })
            .await
            .unwrap_err();
        assert_eq!(transport(&error), expected);
        if expected == INTERACTIVE {
            assert!(fixture.called("DELETE", "/api/session/session-v2/form/form-1"));
        }
        assert_eq!(fixture.server.closes(), 1);
    }
}

#[tokio::test]
async fn prompt_failures_are_classified_and_empty_or_invalid_output_fails() {
    let fixture = Fixture::new().await;
    fixture.shared.script.lock().unwrap().prompt_answer = Some((
        StatusCode::UNAUTHORIZED,
        json!({"_tag": "Unauthorized", "message": "invalid api key"}),
    ));
    let error = generate_over(&fixture, Duration::from_secs(30), async {})
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            EngineError::Refused {
                reason: RefusalReason::Auth,
                ..
            }
        ),
        "{error:?}"
    );

    let fixture = Fixture::new().await;
    fixture.shared.script.lock().unwrap().prompt_answer = Some((
        StatusCode::INTERNAL_SERVER_ERROR,
        json!({"message": "rate limit exceeded"}),
    ));
    let error = generate_over(&fixture, Duration::from_secs(30), async {})
        .await
        .unwrap_err();
    assert_eq!(
        transport(&error),
        PROMPT_FAILED,
        "an undeclared status is not classified"
    );

    for (text, expected) in [
        ("  ", EMPTY),
        (
            "no json here",
            "OpenCode returned invalid structured output.",
        ),
    ] {
        let fixture = Fixture::new().await;
        let gate = fixture.hold_prompt();
        let error = generate_over(&fixture, Duration::from_secs(30), async {
            fixture.emit(
                "session.text.ended",
                json!({"sessionID": "session-v2", "text": text}),
            );
            fixture.emit(
                "session.execution.succeeded",
                json!({"sessionID": "session-v2"}),
            );
            gate.send(()).unwrap();
        })
        .await
        .unwrap_err();
        assert_eq!(transport(&error), expected);
    }
}

#[tokio::test]
async fn a_failed_session_create_fails_without_cleanup_calls() {
    let fixture = Fixture::new().await;
    fixture.shared.script.lock().unwrap().create_answer =
        Some((StatusCode::NOT_FOUND, json!({"message": "no location"})));
    let runtime = fixture.runtime().await;
    let error = with_runtime(
        runtime,
        &params("openai/gpt-5", Duration::from_secs(5)),
        std::path::Path::new("/tmp/oc2-test"),
        Instant::now() + Duration::from_secs(5),
    )
    .await
    .unwrap_err();
    assert_eq!(transport(&error), FAILED);
    assert!(!fixture.called("POST", "/api/session/session-v2/interrupt"));
    assert_eq!(fixture.server.closes(), 1);
}

/// The created session's location: the private scratch folder.
fn location(fixture: &Fixture) -> PathBuf {
    let calls = fixture.calls();
    let (_, _, created) = calls
        .iter()
        .find(|(m, p, _)| m == "POST" && p == "/api/session")
        .unwrap();
    PathBuf::from(created["location"]["directory"].as_str().unwrap())
}

#[tokio::test]
async fn a_full_generation_runs_in_a_private_scratch_folder_that_is_removed() {
    let fixture = Fixture::new().await;
    fixture.mock.state.lock().unwrap().password = Some(PASSWORD.into());
    let gate = fixture.hold_prompt();
    let mut request = params("openai/gpt-5", Duration::from_secs(30));
    request.reasoning_effort = Some(" high ".into());
    request.external = Some(ExternalServer {
        url: fixture.mock.url.clone(),
        password: PASSWORD.into(),
    });
    let (result, ()) = tokio::join!(generate_with(request, Startup::default()), async {
        fixture.shared.prompted.notified().await;
        let scratch = location(&fixture);
        assert!(
            scratch.is_dir(),
            "the scratch folder exists while generating"
        );
        assert!(scratch.starts_with(std::env::temp_dir()));
        assert!(
            scratch
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(SCRATCH_PREFIX)
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&scratch).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        fixture.emit(
            "session.text.ended",
            json!({"sessionID": "session-v2", "text": "{\"ok\":true}"}),
        );
        fixture.emit(
            "session.execution.succeeded",
            json!({"sessionID": "session-v2"}),
        );
        gate.send(()).unwrap();
    });
    assert_eq!(result.unwrap(), json!({"ok": true}));
    let calls = fixture.calls();
    let (_, _, created) = calls
        .iter()
        .find(|(m, p, _)| m == "POST" && p == "/api/session")
        .unwrap();
    assert_eq!(
        created["model"],
        json!({"providerID": "openai", "id": "gpt-5", "variant": "high"})
    );
    assert!(
        !location(&fixture).exists(),
        "the scratch folder is removed"
    );
}

#[tokio::test]
async fn the_scratch_folder_is_removed_on_timeout_and_when_the_caller_gives_up() {
    let fixture = Fixture::new().await;
    fixture.mock.state.lock().unwrap().password = Some(PASSWORD.into());
    let external = Some(ExternalServer {
        url: fixture.mock.url.clone(),
        password: PASSWORD.into(),
    });
    let _gate = fixture.hold_prompt();
    let mut request = params("openai/gpt-5", Duration::from_millis(1500));
    request.external = external.clone();
    let error = generate_with(request, Startup::default())
        .await
        .unwrap_err();
    assert_eq!(transport(&error), TIMED_OUT);
    assert!(!location(&fixture).exists());

    let dropped = Fixture::new().await;
    dropped.mock.state.lock().unwrap().password = Some(PASSWORD.into());
    let _gate = dropped.hold_prompt();
    let mut request = params("openai/gpt-5", Duration::from_secs(30));
    request.external = Some(ExternalServer {
        url: dropped.mock.url.clone(),
        password: PASSWORD.into(),
    });
    let task = tokio::spawn(generate_with(request, Startup::default()));
    dropped.shared.prompted.notified().await;
    let scratch = location(&dropped);
    assert!(scratch.is_dir());
    task.abort();
    let _ = task.await;
    // The cleanup runs on a spawned task: interrupt, remove, close, then the folder.
    let cleaned = eventually(|| {
        dropped.called("POST", "/api/session/session-v2/interrupt")
            && dropped.called("DELETE", "/api/session/session-v2")
            && !scratch.exists()
    })
    .await;
    assert!(
        cleaned,
        "dropping the generation interrupts and removes its session and removes its folder: {:?}",
        dropped.calls()
    );
}

/// Poll `done` for up to 5 s.
async fn eventually(done: impl Fn() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if done() {
            return true;
        }
        // discipline-allow: test-fixed-sleep bounded poll until the condition holds or the deadline passes
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    done()
}

#[tokio::test]
async fn dropping_a_generation_on_an_owned_server_closes_it_after_cleaning_the_session() {
    let fixture = Fixture::new().await;
    let _gate = fixture.hold_prompt();
    let request = params("openai/gpt-5", Duration::from_secs(30));
    let task = tokio::spawn(generate_with(request, fixture.startup()));
    fixture.shared.prompted.notified().await;
    let scratch = location(&fixture);
    assert_eq!(fixture.started.lock().unwrap()[0].cwd, scratch);
    assert_eq!(fixture.server.closes(), 0);
    task.abort();
    let _ = task.await;
    let cleaned = eventually(|| {
        fixture.server.closes() == 1
            && fixture.called("DELETE", "/api/session/session-v2")
            && !scratch.exists()
    })
    .await;
    assert!(
        cleaned,
        "the owned server is closed once and the session removed: closes={} calls={:?}",
        fixture.server.closes(),
        fixture.calls()
    );
}

#[test]
fn failures_classify_by_status_name_type_and_text() {
    let refused = |record: Value| match classify_record(&record, "fallback") {
        EngineError::Refused { reason, .. } => Some(reason),
        _ => None,
    };
    assert_eq!(refused(json!({"status": 403})), Some(RefusalReason::Auth));
    assert_eq!(
        refused(json!({"statusCode": 401})),
        Some(RefusalReason::Auth)
    );
    assert_eq!(
        refused(json!({"_tag": "ProviderAuthError"})),
        Some(RefusalReason::Auth)
    );
    assert_eq!(
        refused(json!({"type": "provider.quota"})),
        Some(RefusalReason::Quota)
    );
    assert_eq!(
        refused(json!({"message": "x", "response": {"body": "rate limit exceeded"}})),
        Some(RefusalReason::Quota)
    );
    assert_eq!(
        refused(json!({"data": {"message": "invalid api key"}})),
        Some(RefusalReason::Auth)
    );
    match classify_record(&json!({"status": 402, "message": "SECRET"}), "fallback") {
        EngineError::Transport(message) => {
            assert_eq!(
                message,
                "OpenCode stopped: the provider account needs billing or credits."
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(
        matches!(classify_record(&json!("text"), "fallback"), EngineError::Transport(m) if m == "fallback")
    );
    assert!(
        matches!(classify_call(&CallError::Failed, "fallback"), EngineError::Transport(m) if m == "fallback")
    );
}

#[tokio::test]
async fn a_schema_failure_is_tried_again_at_most_three_times() {
    let ended = |finish: Value| ("session.step.ended", finish);
    for (failures, (kind, data)) in [
        (
            2,
            (
                "session.execution.failed",
                json!({"error": {"type": "provider", "code": "schema_enforcement_failed", "message": "SECRET"}}),
            ),
        ),
        (
            4,
            (
                "session.execution.failed",
                json!({"error": {"type": "provider", "code": "schema_enforcement_failed", "message": "SECRET"}}),
            ),
        ),
        (
            4,
            ended(json!({"finish": "unknown", "rawFinish": "schema_enforcement_failed"})),
        ),
        // The execution then fails with an error that says nothing.
        (
            4,
            ended(json!({"finish": "schema_enforcement_failed", "generic": true})),
        ),
    ] {
        let fixture = Fixture::new().await;
        fixture.mock.state.lock().unwrap().password = Some(PASSWORD.into());
        let mut request = params("openai/gpt-5", Duration::from_secs(30));
        request.external = Some(ExternalServer {
            url: fixture.mock.url.clone(),
            password: PASSWORD.into(),
        });
        let own = |mut data: Value| {
            data["sessionID"] = json!("session-v2");
            data
        };
        let drive = async {
            for _ in 0..failures {
                fixture.shared.prompted.notified().await;
                fixture.emit(kind, own(data.clone()));
                if data["generic"] == true {
                    let error = json!({"error": {"type": "unknown", "message": "SECRET"}});
                    fixture.emit("session.execution.failed", own(error));
                } else if kind == "session.step.ended" {
                    fixture.emit("session.execution.succeeded", own(json!({})));
                }
            }
            if failures < 4 {
                fixture.shared.prompted.notified().await;
                fixture.emit("session.text.ended", own(json!({"text": "{\"ok\":true}"})));
                fixture.emit("session.execution.succeeded", own(json!({})));
            }
            std::future::pending::<()>().await
        };
        let result = tokio::select! {
            result = super::generate(request) => result,
            () = drive => unreachable!(),
        };
        if failures < 4 {
            assert_eq!(result.unwrap(), json!({"ok": true}));
        } else {
            let error = result.unwrap_err();
            assert!(
                matches!(error, EngineError::SchemaEnforcement { .. }),
                "{error:?}"
            );
            assert!(!error.to_string().contains("SECRET"));
        }
        let count = |method: &str, path: &str| {
            let calls = fixture.calls();
            calls
                .iter()
                .filter(|(m, p, _)| m == method && p == path)
                .count()
        };
        let runs = if failures < 4 { failures + 1 } else { 4 };
        assert_eq!(count("POST", "/api/session"), runs);
        assert_eq!(count("DELETE", "/api/session/session-v2"), runs);
    }
}
