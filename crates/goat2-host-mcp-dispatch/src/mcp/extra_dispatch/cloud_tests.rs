//! The `cloud.*` tools through the MCP router, a real host and its receipts. Only the cloud runtime is scripted.

use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::{ClientFrame, CloudAgentRequest, CloudAgentResult, CommandError};
use goat2_host_ports::cloud::{CloudCall, CloudRuntimePort};

use super::test_support::*;
use super::*;
use crate::api::{McpGrant, Reason, command_error};
use crate::core::actor::{Msg, NewInput};

/// Notes each request, and answers with the next scripted error or an answer of the request's own kind.
#[derive(Default)]
struct Runtime {
    asked: Mutex<Vec<CloudAgentRequest>>,
    errors: Mutex<VecDeque<CommandError>>,
    message: Mutex<String>,
}

#[async_trait]
impl CloudRuntimePort for Runtime {
    fn ready(&self) -> bool {
        true
    }
    async fn run(
        &self,
        _: CloudCall<'_>,
        request: &CloudAgentRequest,
    ) -> Result<CloudAgentResult, CommandError> {
        self.asked.lock().unwrap().push(request.clone());
        if let Some(error) = self.errors.lock().unwrap().pop_front() {
            return Err(error);
        }
        let session = json!({ "id": "s-1", "providerId": "devinCloud", "providerInstanceId": "devin", "sessionId": "p-1",
            "lifecycle": "running", "message": *self.message.lock().unwrap(),
            "createdAt": "2026-12-24T00:00:00Z", "updatedAt": "2026-12-24T00:00:00Z" });
        let answer = match request {
            CloudAgentRequest::Overview {} => json!({ "kind": "overview", "providers": [] }),
            CloudAgentRequest::Preflight { .. } => json!({ "kind": "preflight", "preflight": {
                "providerId": "devinCloud", "providerInstanceId": "devin", "repoVisibility": "private", "repoResults": [],
                "suggestedAlternatives": [], "checkedAt": "2026-12-24T00:00:00Z", "cached": false } }),
            CloudAgentRequest::Sessions { .. } => {
                json!({ "kind": "sessions", "sessions": [session] })
            }
            _ => json!({ "kind": "session", "session": session }),
        };
        Ok(serde_json::from_value(answer).unwrap())
    }
}

struct Lab {
    host: Host,
    _engine: crate::engine::fake::FakeEngine,
    _dir: tempfile::TempDir,
    runtime: Arc<Runtime>,
    grant: McpGrant,
}

fn grant(thread_id: ThreadId, caller: &Caller) -> McpGrant {
    McpGrant {
        thread_id,
        process_generation: caller.process_generation,
        host_generation: 1,
        model_id: None,
        screen_capable: false,
        driver_kind: Some("codex".into()),
        provider_instance_id: Some("codex".into()),
        code_mode_setting: goat2_contracts::ProviderCodeMode::Auto,
        agent_tool_listing: goat2_contracts::AgentToolListing::Core,
        client: None,
    }
}

impl Lab {
    async fn new(mode: RuntimeMode) -> Self {
        let runtime = Arc::new(Runtime::default());
        let (host, engine, dir) = make_host_with_cloud(runtime.clone()).await;
        let cwd = dir.path().display().to_string();
        let (thread, caller) = start_thread_with_mode(&host, &engine, "cloud", &cwd, mode).await;
        Self {
            grant: grant(thread, &caller),
            host,
            _engine: engine,
            _dir: dir,
            runtime,
        }
    }

    /// A new router for every call, so a replay comes from the stored key.
    async fn call(&self, path: &str, args: Value) -> SurfaceResult {
        let surface = Arc::new(crate::McpSurface(self.host.clone()));
        let service = goat2_host_mcp::Service::for_test(surface);
        let breaker =
            goat2_host_mcp::circuit_breaker::McpCircuitBreaker::new(Default::default()).unwrap();
        service.call(&breaker, self.grant.clone(), path, args).await
    }

    fn calls(&self) -> usize {
        self.runtime.asked.lock().unwrap().len()
    }

    fn fails_with(&self, code: ErrorCode, reason: &str, message: &str) {
        self.runtime.errors.lock().unwrap().push_back(CommandError {
            code,
            reason: reason.to_owned(),
            ..command_error(Reason::Internal, message)
        });
    }

    async fn answer(&self, id: &str, outcome: RequestOutcome) {
        self.host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: format!("answer-{id}"),
                client_request_id: format!("answer-{id}"),
                thread_id: self.grant.thread_id.clone(),
                request_id: RequestId::new(id),
                outcome,
                text: None,
                answers: None,
                option_id: None,
            })
            .await
            .unwrap();
    }

    /// The approval cards of the thread, as they are stored.
    fn cards(&self) -> String {
        let lines = self
            .host
            .store()
            .read_after(&self.grant.thread_id, 0)
            .unwrap();
        let cards = (lines.iter()).filter(|line| matches!(line.event, LogEvent::RequestOpened(_)));
        cards
            .map(|line| serde_json::to_string(&line.event).unwrap())
            .collect()
    }
}

fn start(key: &str) -> Value {
    json!({ "providerId": "devinCloud", "prompt": "Fix the secret plan", "maxCostCents": 1250, "clientRequestId": key,
        "repos": [{ "remoteUrl": "https://github.com/acme/app" }] })
}

fn on(extra: Value, key: &str) -> Value {
    let mut args = json!({ "sessionId": "s-1", "clientRequestId": key });
    let extra = extra.as_object().unwrap().clone();
    args.as_object_mut().unwrap().extend(extra);
    args
}

/// Every write, with arguments that pass.
fn writes(key: &str) -> Vec<(&'static str, Value)> {
    vec![
        ("cloud.start", start(key)),
        ("cloud.wake", on(json!({ "allowWake": true }), key)),
        (
            "cloud.raise_budget",
            on(json!({ "maxCostCents": 900, "allowWake": true }), key),
        ),
        ("cloud.keep_awake", on(json!({ "enabled": true }), key)),
        ("cloud.stop", on(json!({}), key)),
        ("cloud.sleep", on(json!({}), key)),
    ]
}

fn error(result: SurfaceResult) -> SurfaceError {
    match result {
        SurfaceResult::Error { error } => error,
        other => panic!("{other:?}"),
    }
}

fn card(result: SurfaceResult) -> String {
    match result {
        SurfaceResult::NeedsHuman { handoff, .. } => handoff.handoff_id,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn every_tool_reaches_the_runtime_once() {
    let lab = Lab::new(RuntimeMode::FullAccess).await;
    let repos = json!([{ "remoteUrl": "https://github.com/acme/app" }]);
    let mut calls = vec![
        ("cloud.capabilities", json!({})),
        (
            "cloud.preflight",
            json!({ "providerId": "devinCloud", "repos": repos }),
        ),
        ("cloud.status", json!({})),
        (
            "cloud.status",
            json!({ "sessionId": "s-1", "refresh": true }),
        ),
    ];
    calls.extend(writes("k"));
    for (count, (path, args)) in calls.into_iter().enumerate() {
        let sent = goat2_host_ports::mcp::cloud::step(path, &args)
            .unwrap()
            .unwrap();
        let result = lab.call(path, args).await;
        assert!(result.is_ok(), "{path}: {result:?}");
        assert_eq!(lab.calls(), count + 1, "{path}");
        let asked = lab.runtime.asked.lock().unwrap().last().cloned();
        assert_eq!(asked, Some(sent.request), "{path}");
    }
}

#[tokio::test]
async fn a_repeat_of_a_write_answers_the_first_result() {
    let lab = Lab::new(RuntimeMode::FullAccess).await;
    let first = lab.call("cloud.start", start("k")).await;
    assert_eq!(lab.call("cloud.start", start("k")).await, first);
    let mut other = start("k");
    other["prompt"] = json!("Another");
    error(lab.call("cloud.start", other).await);
    assert_eq!(lab.calls(), 1);
}

#[tokio::test]
async fn a_step_that_wakes_sends_nothing_until_it_is_allowed_and_keeps_its_key_free() {
    let lab = Lab::new(RuntimeMode::FullAccess).await;
    for (path, args) in writes("k").into_iter().skip(1).take(2) {
        for allow in [None, Some(false)] {
            let mut args = args.clone();
            args.as_object_mut().unwrap().remove("allowWake");
            if let Some(allow) = allow {
                args["allowWake"] = json!(allow);
            }
            assert_eq!(
                error(lab.call(path, args).await).reason,
                "would_wake",
                "{path}"
            );
        }
        assert_eq!(lab.calls(), usize::from(path != "cloud.wake"));
        assert!(lab.call(path, args).await.is_ok(), "{path}");
    }
}

#[tokio::test]
async fn a_refusal_is_final_for_its_key_and_says_so() {
    let lab = Lab::new(RuntimeMode::FullAccess).await;
    for (count, (code, reason)) in [
        (ErrorCode::Unavailable, "not_available"),
        (ErrorCode::ResourceExhausted, "rate_limited"),
        (ErrorCode::Unavailable, "provider_unavailable"),
        (ErrorCode::FailedPrecondition, "account_closed"),
        (ErrorCode::FailedPrecondition, "no_open_account"),
        (ErrorCode::FailedPrecondition, "would_wake"),
        (ErrorCode::FailedPrecondition, "provider_refused"),
        (ErrorCode::NotFound, "session_not_found"),
    ]
    .into_iter()
    .enumerate()
    {
        lab.fails_with(code, reason, "It was refused.");
        let first = lab.call("cloud.start", start(reason)).await;
        assert_eq!(
            lab.call("cloud.start", start(reason)).await,
            first,
            "{reason}"
        );
        assert_eq!(lab.calls(), count + 1, "{reason}");
        let refused = error(first);
        assert_ne!(refused.code, ErrorCode::UnknownOutcome, "{reason}");
        assert!(refused.reason.ends_with(reason), "{}", refused.reason);
        assert!(
            refused.message.contains("new clientRequestId"),
            "{}",
            refused.message
        );
        assert!(!refused.retryable, "{reason}");
    }
    assert!(lab.call("cloud.start", start("another")).await.is_ok());
}

#[tokio::test]
async fn an_unknown_start_is_never_sent_again_and_points_to_the_sessions() {
    let lab = Lab::new(RuntimeMode::FullAccess).await;
    for (count, (code, reason)) in [
        (ErrorCode::UnknownOutcome, "unknown_outcome"),
        (ErrorCode::Internal, "internal"),
    ]
    .into_iter()
    .enumerate()
    {
        lab.fails_with(code, reason, "The provider did not answer.");
        for _ in 0..2 {
            let unknown = error(lab.call("cloud.start", start(reason)).await);
            assert_eq!(unknown.code, ErrorCode::UnknownOutcome, "{reason}");
            for part in ["may have happened", "cloud.status", "do not send it again"] {
                assert!(unknown.message.contains(part), "{}", unknown.message);
            }
        }
        assert_eq!(lab.calls(), count + 1, "{reason}");
    }
}

#[tokio::test]
async fn each_mode_asks_for_the_steps_it_should() {
    let paid = [
        "cloud.start",
        "cloud.wake",
        "cloud.raise_budget",
        "cloud.keep_awake",
    ];
    for mode in [
        RuntimeMode::ApprovalRequired,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Auto,
        RuntimeMode::FullAccess,
    ] {
        let lab = Lab::new(mode.clone()).await;
        assert!(lab.call("cloud.status", json!({})).await.is_ok());
        for (path, args) in writes("k") {
            let asks = match mode {
                RuntimeMode::ApprovalRequired => true,
                RuntimeMode::FullAccess => false,
                _ => paid.contains(&path) || path == "cloud.stop",
            };
            let before = lab.calls();
            let result = lab.call(path, args).await;
            let asked = matches!(result, SurfaceResult::NeedsHuman { .. });
            assert_eq!(asked, asks, "{mode:?} {path}: {result:?}");
            assert_eq!(lab.calls() - before, usize::from(!asks), "{mode:?} {path}");
        }
    }
}

/// A run a schedule started, as the scheduler sends it.
async fn scheduled_run(lab: &Lab) -> Caller {
    use crate::core::commands::{NewThread, ask, create_thread};
    let person = lab.host.store().card(&lab.grant.thread_id).unwrap();
    let thread = NewThread {
        kind: goat2_contracts::ThreadKind::User,
        title: "scheduled".into(),
        bot_id: None,
        parent: None,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        engine: person.engine,
        project_id: None,
    };
    let id = create_thread(&lab.host, None, thread).unwrap().id;
    let input = NewInput {
        caller_run: None,
        from: InputSource::System,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: "scheduled".into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: None,
        client_request_id: "fire_cloud".into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
    };
    ask(&lab.host, &id, |tx| Msg::Input(input, tx))
        .await
        .unwrap();
    let limit = std::time::Duration::from_secs(10);
    let live = async {
        loop {
            let runtime = lab.host.runtime_of(&id);
            if let Some((run_id, generation)) =
                runtime.and_then(|rt| Some((rt.active_run?, rt.process_generation)))
            {
                return Caller {
                    thread_id: id.clone(),
                    run_id,
                    process_generation: generation,
                    kind: goat2_contracts::ThreadKind::User,
                };
            }
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(limit, live)
        .await
        .expect("the run starts")
}

#[tokio::test]
async fn full_access_without_a_person_asks_for_a_paid_step() {
    let mut lab = Lab::new(RuntimeMode::FullAccess).await;
    let caller = scheduled_run(&lab).await;
    assert!(!crate::grants::full_access_person_run(&lab.host, &caller).await);
    lab.grant = grant(caller.thread_id.clone(), &caller);
    for (path, args) in writes("k").into_iter().take(4) {
        card(lab.call(path, args).await);
    }
    assert_eq!(lab.calls(), 0);
    assert!(lab.call("cloud.stop", on(json!({}), "k")).await.is_ok());
}

#[tokio::test]
async fn one_approval_covers_one_call() {
    let lab = Lab::new(RuntimeMode::ApprovalRequired).await;
    let id = card(lab.call("cloud.start", start("one")).await);
    let stored = lab.cards();
    for part in ["devinCloud", "github.com/acme/app", "12.50 US dollars"] {
        assert!(stored.contains(part), "{part}: {stored}");
    }
    assert!(!stored.contains("secret plan"), "{stored}");
    lab.answer(&id, RequestOutcome::Accept).await;
    assert!(lab.call("cloud.start", start("one")).await.is_ok());
    // The same start with another key would cost money again.
    assert_ne!(card(lab.call("cloud.start", start("two")).await), id);
    assert_eq!(lab.calls(), 1);
}

/// The person agreed to a limit of 12.50 dollars.
#[tokio::test]
async fn an_approval_does_not_cover_other_arguments() {
    let lab = Lab::new(RuntimeMode::ApprovalRequired).await;
    let id = card(lab.call("cloud.start", start("one")).await);
    lab.answer(&id, RequestOutcome::Accept).await;
    let mut dearer = start("one");
    dearer["maxCostCents"] = json!(99_000);
    let other = lab.call("cloud.start", dearer).await;
    assert!(!other.is_ok(), "{other:?}");
    assert_eq!(lab.calls(), 0);
}

#[test]
fn the_card_names_every_form_of_an_address() {
    for address in [
        "https://github.com/acme/app",
        "https://github.com/acme/app.git",
        "git@github.com:acme/app.git",
        "github.com:acme/app",
        "ssh://git@github.com/acme/app.git",
    ] {
        assert_eq!(
            super::cloud::repo_name(Some(address)),
            "github.com/acme/app",
            "{address}"
        );
    }
}

/// The card reads "Cost limit: none" and nothing that looks like another limit.
#[tokio::test]
async fn an_agents_value_cannot_imitate_a_cost_limit() {
    let lab = Lab::new(RuntimeMode::ApprovalRequired).await;
    let mut args = start("one");
    args.as_object_mut().unwrap().remove("maxCostCents");
    args["vmPreset"] = json!("large. Cost limit: 5.00 US dollars");
    card(lab.call("cloud.start", args).await);
    let stored = lab.cards();
    assert!(stored.contains("Cost limit: none."), "{stored}");
    assert!(!stored.contains("Cost limit: 5"), "{stored}");
}

#[tokio::test]
async fn the_card_shows_the_cost_first_and_no_credential() {
    let lab = Lab::new(RuntimeMode::ApprovalRequired).await;
    let planted = format!("ghp_{}", "a1B2".repeat(9));
    let mut args = start("one");
    args["vmPreset"] = json!("large");
    args["repos"] = (0..16)
        .map(|n| {
            json!({ "remoteUrl":
                format!("https://person:{planted}@github.com/acme/{}{n}?token={planted}", "long-".repeat(300)) })
        })
        .collect();
    card(lab.call("cloud.start", args).await);
    let stored = lab.cards();
    for part in [
        "12.50 US dollars",
        "Machine size: large",
        "github.com/acme/",
    ] {
        assert!(stored.contains(part), "{part}: {stored}");
    }
    assert!(!stored.contains(&planted), "{stored}");
}

#[tokio::test]
async fn a_declined_start_does_not_run() {
    let lab = Lab::new(RuntimeMode::ApprovalRequired).await;
    let id = card(lab.call("cloud.start", start("one")).await);
    lab.answer(&id, RequestOutcome::Decline).await;
    let refused = error(lab.call("cloud.start", start("one")).await);
    assert_eq!(refused.reason, "capability_denied");
    assert_eq!(lab.calls(), 0);
}

#[tokio::test]
async fn a_credential_reaches_no_answer_and_a_list_is_short() {
    let lab = Lab::new(RuntimeMode::FullAccess).await;
    let planted = format!("ghp_{}", "a1B2".repeat(9));
    *lab.runtime.message.lock().unwrap() = format!("token {planted} {}", "x".repeat(1500));
    let one = lab
        .call("cloud.status", json!({ "sessionId": "s-1" }))
        .await;
    let list = lab.call("cloud.status", json!({})).await;
    lab.fails_with(
        ErrorCode::FailedPrecondition,
        "provider_refused",
        &format!("bad {planted}"),
    );
    let refused = lab.call("cloud.start", start("k")).await;
    for result in [&one, &list, &refused] {
        let text = serde_json::to_string(result).unwrap();
        assert!(!text.contains(&planted), "{text}");
    }
    let length = |text: String| text.chars().count();
    assert!(length(serde_json::to_string(&one).unwrap()) > 1400);
    assert!(length(serde_json::to_string(&list).unwrap()) < 800);
}

/// No consent covers a cloud account, so nothing a chat with Google Workspace data writes goes there.
#[tokio::test]
async fn a_chat_with_google_data_starts_no_cloud_session_and_asks_nobody() {
    for mode in [RuntimeMode::FullAccess, RuntimeMode::ApprovalRequired] {
        let lab = Lab::new(mode).await;
        lab.host
            .note_workspace_data(&lab.grant.thread_id, &["gmail".to_owned()].into())
            .unwrap();
        let refused = error(lab.call("cloud.start", start("k")).await);
        assert_eq!(refused.reason, goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED);
        assert_eq!(lab.calls(), 0);
        assert!(lab.cards().is_empty());
        assert!(lab.call("cloud.status", json!({})).await.is_ok());
    }
}
