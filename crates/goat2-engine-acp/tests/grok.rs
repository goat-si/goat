//! Grok flavor integration tests against `goat2-acp-mock-agent`.
use goat2_contracts::{
    ApprovalDecision as Dec, EngineConfig, ModelSelection, ProviderInstanceId,
    ProviderOptionSelection, ProviderOptionSelectionValue, RequestKind, RequestOutcome as ReqOut,
    RuntimeMode, TurnItem, TurnItemBody as Body, TurnItemStatus as St,
};
use goat2_engine_acp::{
    AcpEngineFactory, McpBridgeCommand,
    agents::{grok::Grok, grok_tools},
};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineInputKind,
    Instructions, LaunchSpec, McpEndpoint, ProviderTarget, RequestAnswer, SessionSpec,
    TurnOutcome as Out, TurnSettings, TurnStartResult,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");
const HANG: (&str, &str) = ("GOAT_ACP_EMIT_XAI_PROMPT_COMPLETE_THEN_HANG", "1");
const MODELS: (&str, &str) = ("GOAT_ACP_GROK_MODELS", "1");
const SCENARIO: &str = "GOAT_ACP_GROK_SCENARIO";

struct Session {
    handle: EngineHandle,
    settings: TurnSettings,
    _dir: tempfile::TempDir,
    log: PathBuf,
}

impl Session {
    async fn try_start(
        env: &[(&str, &str)],
        mode: RuntimeMode,
        selection: ModelSelection,
        debounce: Duration,
        instructions: Option<Instructions>,
    ) -> Result<Self, (EngineError, tempfile::TempDir, PathBuf)> {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("requests.jsonl");
        let mut launch_env: BTreeMap<String, String> = env
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        launch_env.insert(
            "GOAT_ACP_REQUEST_LOG_PATH".into(),
            log.to_string_lossy().into(),
        );
        let spec = SessionSpec {
            instructions,
            instance: Some(ProviderTarget {
                instance_id: ProviderInstanceId::new("test"),
                launch: Some(LaunchSpec {
                    binary: Some(MOCK.into()),
                    args: vec![],
                    env: launch_env,
                }),
                home: None,
                shared_home: None,
                server_url: None,
                server_password: None,
            }),
            ..SessionSpec::new(
                "t".into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "grok".into(),
                    model_selection: selection.clone(),
                    runtime_mode: mode.clone(),
                    cwd: dir.path().to_string_lossy().into(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:9/mcp".into(),
                    bearer_token: "fake".into(),
                },
            )
        };
        let factory = AcpEngineFactory::new(Arc::new(Grok::default()))
            .with_mcp_bridge(McpBridgeCommand::new(
                "/goat2-test/bin/goat2-acp-mcp-bridge",
                Vec::<String>::new(),
            ))
            .with_deferred_finalize(debounce);
        match factory.start(spec).await {
            Ok(handle) => Ok(Self {
                handle,
                settings: TurnSettings::new(selection, mode),
                _dir: dir,
                log,
            }),
            Err(err) => Err((err, dir, log)),
        }
    }

    async fn start(env: &[(&str, &str)]) -> Self {
        Self::try_start(
            env,
            RuntimeMode::ApprovalRequired,
            sel(None),
            Duration::ZERO,
            None,
        )
        .await
        .unwrap_or_else(|(e, _, _)| panic!("start grok: {e}"))
    }

    fn prompt_input(text: &str) -> EngineInput {
        EngineInput {
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            kind: EngineInputKind::Prompt,
            input_id: "i".into(),
            text: text.into(),
            attachments: vec![],
        }
    }

    async fn send(&self, text: &str) -> String {
        match self
            .handle
            .session
            .start_turn(vec![Self::prompt_input(text)], &self.settings)
            .await
        {
            TurnStartResult::Accepted { turn_id } => turn_id,
            other => panic!("{other:?}"),
        }
    }

    async fn steer(&self, tid: &str, text: &str) -> goat2_engine_api::SteerResult {
        let inp = vec![Self::prompt_input(text)];
        self.handle.session.steer(tid, inp).await
    }

    async fn next(&mut self) -> EngineEvent {
        tokio::time::timeout(Duration::from_secs(10), self.handle.events.recv())
            .await
            .expect("event in time")
            .expect("event")
    }

    async fn finish(
        &mut self,
        reply: impl Fn(&EngineEvent) -> Option<(String, RequestAnswer)>,
    ) -> (Vec<EngineEvent>, Out) {
        let mut events = Vec::new();
        loop {
            let ev = self.next().await;
            if let Some((key, ans)) = reply(&ev) {
                self.handle.session.answer_request(&key, ans).await.unwrap();
            }
            let done = match &ev {
                EngineEvent::TurnFinished { outcome, .. } => Some(outcome.clone()),
                _ => None,
            };
            events.push(ev);
            if let Some(outcome) = done {
                return (events, outcome);
            }
        }
    }

    async fn until_text(&mut self, needle: &str) {
        loop {
            if let EngineEvent::TextDelta { text, .. } = self.next().await
                && text.contains(needle)
            {
                return;
            }
        }
    }

    async fn shutdown_log(self) -> Vec<Value> {
        self.handle.session.shutdown().await;
        read_log(&self.log)
    }
}

fn sel(effort: Option<&str>) -> ModelSelection {
    ModelSelection {
        instance_id: "grok".into(),
        model: "grok-build".into(),
        options: effort.map(|e| {
            vec![ProviderOptionSelection {
                id: "reasoningEffort".into(),
                value: ProviderOptionSelectionValue::Text(e.into()),
            }]
        }),
    }
}

fn answer(outcome: ReqOut) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: None,
    }
}

fn reply_on(
    want: RequestKind,
    build: impl Fn(&Body) -> RequestAnswer,
) -> impl Fn(&EngineEvent) -> Option<(String, RequestAnswer)> {
    move |ev| match ev {
        EngineEvent::RequestOpened {
            key, kind, item, ..
        } => {
            assert_eq!(*kind, want);
            Some((
                key.clone(),
                build(&item.as_ref().expect("request item").body),
            ))
        }
        _ => None,
    }
}

async fn open_and_log(env: &[(&str, &str)], selection: ModelSelection) -> Vec<Value> {
    Session::try_start(
        env,
        RuntimeMode::ApprovalRequired,
        selection,
        Duration::ZERO,
        None,
    )
    .await
    .unwrap_or_else(|(e, _, _)| panic!("start grok: {e}"))
    .shutdown_log()
    .await
}

async fn run_turn(
    env: &[(&str, &str)],
    reply: impl Fn(&EngineEvent) -> Option<(String, RequestAnswer)>,
) -> (Vec<EngineEvent>, Out) {
    let mut s = Session::start(env).await;
    s.send("hello").await;
    let res = s.finish(reply).await;
    s.handle.session.shutdown().await;
    res
}

async fn script_turn(
    extra: &[(&str, &str)],
    steps: &[Value],
    prompt: &str,
    reply: impl Fn(&EngineEvent) -> Option<(String, RequestAnswer)>,
) -> (Vec<EngineEvent>, Out) {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("script.jsonl");
    let lines: Vec<String> = steps.iter().map(Value::to_string).collect();
    std::fs::write(&script, lines.join("\n")).unwrap();
    let mut env = extra.to_vec();
    env.push(("GOAT_ACP_SCRIPT", script.to_str().unwrap()));
    let mut s = Session::start(&env).await;
    s.send(prompt).await;
    let res = s.finish(reply).await;
    s.handle.session.shutdown().await;
    res
}

async fn done_events(env: &[(&str, &str)]) -> Vec<EngineEvent> {
    let (events, outcome) = run_turn(env, |_| None).await;
    assert_eq!(outcome, Out::Done, "{env:?}");
    events
}

fn items(events: &[EngineEvent]) -> impl Iterator<Item = &TurnItem> {
    events.iter().filter_map(|e| match e {
        EngineEvent::ItemCompleted { item, .. } => Some(item.as_ref()),
        _ => None,
    })
}

fn native_items<'a>(events: &'a [EngineEvent], id: &str) -> Vec<&'a TurnItem> {
    items(events)
        .filter(|i| {
            i.native_item_ref
                .as_ref()
                .and_then(|r| r.native_id.as_deref())
                == Some(id)
        })
        .collect()
}

fn single_native<'a>(events: &'a [EngineEvent], id: &str) -> &'a TurnItem {
    let found = native_items(events, id);
    assert_eq!(found.len(), 1, "expected 1 native item {id:?}");
    found[0]
}

fn answer_text(events: &[EngineEvent]) -> String {
    items(events)
        .filter_map(|i| match &i.body {
            Body::AssistantMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn assert_answer_has(events: &[EngineEvent], needle: &str) {
    let text = answer_text(events);
    assert!(text.contains(needle), "missing {needle:?} in {text}");
}

fn subagent_items(events: &[EngineEvent]) -> Vec<(St, String, Option<String>)> {
    items(events)
        .filter_map(|i| match &i.body {
            Body::Subagent { prompt, result, .. } => {
                Some((i.status.clone(), prompt.clone(), result.clone()))
            }
            _ => None,
        })
        .collect()
}

fn read_log(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

fn logged<'a>(log: &'a [Value], method: &str) -> Vec<&'a Value> {
    log.iter()
        .filter(|m| m.get("method").and_then(Value::as_str) == Some(method))
        .collect()
}

#[tokio::test]
async fn ask_user_question_waits_for_the_answer() {
    let (events, outcome) = run_turn(
        &[HANG, ("GOAT_ACP_EMIT_XAI_ASK_USER_QUESTION", "1")],
        reply_on(RequestKind::Question, |body| {
            let Body::UserInputRequest { questions, .. } = body else {
                panic!("question item")
            };
            assert_eq!(questions[0].question, "Which color?");
            RequestAnswer {
                outcome: ReqOut::Answered,
                text: None,
                answers: Some(json!({"Which color?": "Blue"}).as_object().unwrap().clone()),
            }
        }),
    )
    .await;
    assert_eq!(outcome, Out::Done);
    assert_answer_has(
        &events,
        r#"xai question: {"outcome":"accepted","answers":{"Which color?":["Blue"]}}"#,
    );
}

#[tokio::test]
async fn plan_capture_and_plan_file_fallback() {
    let events = done_events(&[HANG, ("GOAT_ACP_EMIT_XAI_EXIT_PLAN_MODE", "1")]).await;
    assert!(items(&events).any(|i| matches!(
        &i.body,
        Body::ProposedPlan { markdown, .. } if markdown == "# Plan\n\n1. Do it"
    )));
    for s in [
        "xai plan: {",
        "The client captured your proposed plan.",
        r#""outcome":"abandoned""#,
    ] {
        assert_answer_has(&events, s);
    }

    let events = done_events(&[(SCENARIO, "plan-file")]).await;
    let plans: Vec<&str> = items(&events)
        .filter_map(|i| match &i.body {
            Body::ProposedPlan { markdown, .. } => Some(markdown.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(plans, ["# File plan\n\n- step one"]);
    assert_answer_has(&events, r#""outcome":"abandoned""#);
    single_native(&events, "write-plan");
}

#[tokio::test]
async fn prompt_complete_outcomes_match_stop_reason() {
    let fail = |r: &str| Out::Failed { reason: r.into() };
    type Case<'a> = (&'a str, &'a [(&'a str, &'a str)], Out);
    let cases: &[Case<'_>] = &[
        ("done", &[], Out::Done),
        (
            "rate_limit",
            &[("GOAT_ACP_XAI_STOP_REASON", "rate_limit")],
            fail("Grok usage limit reached. Try again later."),
        ),
        (
            "error with result",
            &[
                ("GOAT_ACP_XAI_STOP_REASON", "error"),
                ("GOAT_ACP_XAI_AGENT_RESULT", "model overloaded"),
            ],
            fail("model overloaded"),
        ),
        (
            "error fallback",
            &[("GOAT_ACP_XAI_STOP_REASON", "error")],
            fail("Grok ended the turn with an error."),
        ),
    ];
    for (label, extra, expected) in cases {
        let mut env = vec![HANG];
        env.extend_from_slice(extra);
        assert_eq!(run_turn(&env, |_| None).await.1, *expected, "{label}");
    }
}

#[tokio::test]
async fn subagent_hydration_and_completion_notifications() {
    let events = done_events(&[(SCENARIO, "subagent-hydrate")]).await;
    let updates: Vec<St> = events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::SubagentUpdate {
                subagent_id,
                status,
                title,
                ..
            } => {
                assert_eq!(subagent_id, "spawn-1");
                assert_eq!(title.as_deref(), Some("File counter"));
                Some(status.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(updates.first(), Some(&St::Running));
    assert_eq!(updates.last(), Some(&St::Completed));
    assert_eq!(updates.iter().filter(|s| **s == St::Completed).count(), 1);
    assert_eq!(
        subagent_items(&events),
        [(
            St::Completed,
            "Count the files".into(),
            Some("42 files".into())
        )]
    );
    assert!(native_items(&events, "poll-1").is_empty());
    single_native(&events, "spawn-1");

    for (name, needle, result) in [
        (
            "subagent-finished",
            Some("after answer"),
            Some("done counting"),
        ),
        ("subagent-notice", None, None),
    ] {
        let events = done_events(&[(SCENARIO, name)]).await;
        if let Some(needle) = needle {
            assert_answer_has(&events, needle);
        }
        assert_eq!(
            subagent_items(&events),
            [(
                St::Completed,
                "Count the files".into(),
                result.map(str::to_owned)
            )],
            "{name}"
        );
    }
}

#[tokio::test]
async fn background_and_monitor_tasks_hold_turn_until_done() {
    let events = done_events(&[(SCENARIO, "background")]).await;
    assert_answer_has(&events, "after answer");
    let tool = single_native(&events, "bg-1");
    assert_eq!(tool.status, St::Completed);
    assert!(matches!(&tool.body, Body::CommandExecution { input, .. } if input == "npm run build"));

    let events = done_events(&[(SCENARIO, "monitor")]).await;
    assert_answer_has(&events, "after answer");
    let monitor = single_native(&events, "monitor-1");
    assert_eq!(monitor.status, St::Completed);
    assert_eq!(monitor.title.as_deref(), Some("Monitor: watch build"));

    let events = done_events(&[(SCENARIO, "monitor-persistent")]).await;
    assert!(!answer_text(&events).contains("after answer"));
    single_native(&events, "monitor-1");
}

#[tokio::test]
async fn wake_turn_finishes_the_run_without_joining_it() {
    // 60s debounce proves the wake turn ends the run immediately rather than waiting out debounce.
    let mut s = Session::try_start(
        &[(SCENARIO, "wake")],
        RuntimeMode::ApprovalRequired,
        sel(None),
        Duration::from_secs(60),
        None,
    )
    .await
    .unwrap_or_else(|(e, _, _)| panic!("start grok: {e}"));
    s.send("hello").await;
    let (events, outcome) = s.finish(|_| None).await;
    s.handle.session.shutdown().await;
    assert_eq!(outcome, Out::Done);
    assert!(!answer_text(&events).contains("wake report"));
    assert_eq!(single_native(&events, "bg-1").status, St::Completed);
}

#[tokio::test]
async fn kill_ends_the_background_command_in_every_v1_shape() {
    for (shape, status) in [
        ("killed", St::Completed),
        ("already_exited", St::Completed),
        ("known_failure", St::Failed),
        ("output_only", St::Completed),
        ("variant_only", St::Completed),
    ] {
        let events = done_events(&[("GOAT_ACP_GROK_KILL_TASK_SHAPE", shape)]).await;
        assert_eq!(
            single_native(&events, "kill-target-command").status,
            status,
            "{shape}"
        );
        assert_eq!(single_native(&events, "kill-command").status, St::Completed);
    }
}

#[tokio::test]
async fn polled_monitor_and_background_tasks_complete_without_subagents() {
    let events = done_events(&[("GOAT_ACP_EMIT_GROK_MONITOR_POST_TURN_POLL", "1")]).await;
    assert_eq!(
        single_native(&events, "call-monitor-1").status,
        St::Completed
    );
    single_native(&events, "call-monitor-poll-1");
    assert!(subagent_items(&events).is_empty());
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, EngineEvent::SubagentUpdate { .. }))
    );

    let events = done_events(&[("GOAT_ACP_GROK_BACKGROUND_TASK_COMPLETION", "poll")]).await;
    assert_answer_has(&events, "The background command finished.");
    let cmd = single_native(&events, "call-fb9d0000-0000-0000-0000-000000000026-29");
    assert_eq!(cmd.status, St::Completed);
    assert!(subagent_items(&events).is_empty());
}

#[tokio::test]
async fn interrupt_after_the_answer_keeps_grok_running() {
    let mut s = Session::start(&[(SCENARIO, "hold")]).await;
    let turn_id = s.send("hello").await;
    s.until_text("waiting").await;
    s.handle.session.interrupt(&turn_id).await.unwrap();
    assert_eq!(s.finish(|_| None).await.1, Out::Interrupted);
    s.send("again").await;
    s.until_text("waiting").await;
    let log = s.shutdown_log().await;
    assert!(logged(&log, "session/cancel").is_empty());
    assert_eq!(logged(&log, "session/prompt").len(), 2);
}

#[tokio::test]
async fn auto_mode_permission_asks_with_grok_choices() {
    let mut s = Session::try_start(
        &[("GOAT_ACP_PERMISSION_REQUEST_COUNT", "1")],
        RuntimeMode::Auto,
        sel(None),
        Duration::ZERO,
        None,
    )
    .await
    .unwrap_or_else(|(e, _, _)| panic!("start grok: {e}"));
    s.send("hello").await;
    let (events, outcome) = s
        .finish(reply_on(RequestKind::Approval, |body| {
            let Body::ApprovalRequest { options, .. } = body else {
                panic!("approval item")
            };
            let got: Vec<Dec> = options
                .as_ref()
                .unwrap()
                .iter()
                .map(|o| o.decision.clone())
                .collect();
            assert_eq!(got, [Dec::Cancel, Dec::Decline, Dec::Accept]);
            answer(ReqOut::Accept)
        }))
        .await;
    s.handle.session.shutdown().await;
    assert_eq!(outcome, Out::Done);
    assert_answer_has(&events, r#""optionId":"allow-once""#);
}

#[tokio::test]
async fn effort_rides_on_set_model_handles_refusal_and_mid_session_change() {
    let log = open_and_log(&[MODELS], sel(Some("high"))).await;
    let w = logged(&log, "session/set_model");
    assert_eq!(w.len(), 1);
    assert_eq!(w[0]["params"]["modelId"], "grok-4.6");
    assert_eq!(w[0]["params"]["_meta"], json!({"reasoningEffort": "high"}));

    let refused = [MODELS, ("GOAT_ACP_REJECT_SET_MODEL_META", "1")];
    let log = open_and_log(&refused, sel(Some("high"))).await;
    let w = logged(&log, "session/set_model");
    assert_eq!(w.len(), 1);
    assert!(w[0]["params"].get("_meta").is_some());

    let fast = ModelSelection {
        model: "grok-fast".into(),
        ..sel(Some("high"))
    };
    let log = open_and_log(&refused, fast).await;
    let w = logged(&log, "session/set_model");
    assert_eq!(w.len(), 2);
    assert_eq!(w[0]["params"]["_meta"], json!({"reasoningEffort": "high"}));
    assert!(w[1]["params"].get("_meta").is_none());
    assert_eq!(w[1]["params"]["modelId"], "grok-fast");

    let log = open_and_log(&[MODELS], sel(Some("max"))).await;
    assert!(logged(&log, "session/set_model").is_empty());

    let mut s = Session::try_start(
        &[MODELS, HANG],
        RuntimeMode::ApprovalRequired,
        sel(Some("high")),
        Duration::ZERO,
        None,
    )
    .await
    .unwrap_or_else(|(e, _, _)| panic!("start grok: {e}"));
    s.settings = TurnSettings::new(sel(Some("low")), RuntimeMode::ApprovalRequired);
    s.send("hello").await;
    assert_eq!(s.finish(|_| None).await.1, Out::Done);
    let log = s.shutdown_log().await;
    let w = logged(&log, "session/set_model");
    assert_eq!(w.len(), 2, "{w:?}");
    assert_eq!(w[1]["params"]["modelId"], "grok-4.6");
    assert_eq!(w[1]["params"]["_meta"], json!({"reasoningEffort": "low"}));
}

#[tokio::test]
async fn command_titles_and_split_mcp_calls_are_normalized() {
    let events = done_events(&[(SCENARIO, "tools")]).await;
    let command = format!("echo {}", "a".repeat(100));
    let long = single_native(&events, "long-1");
    assert_eq!(
        long.title,
        Some(grok_tools::truncate_command_title(&command))
    );
    assert!(long.title.as_deref().unwrap().ends_with("..."));
    let mcp = single_native(&events, "mcp-1");
    assert_eq!(mcp.status, St::Completed);
    assert!(
        matches!(&mcp.body, Body::DynamicTool { tool_name: Some(n), input, .. }
            if n == "goat.thread_read" && input.is_null()),
        "{:?}",
        mcp.body
    );
}

#[tokio::test]
async fn skill_mentions_become_slash_commands() {
    let inspect = r#"{"skills": [{"name": "deploy", "source": {"path": "/s/deploy"}},
        {"name": "hidden", "source": {"path": "/s/hidden"}, "userInvocable": false}]}"#;
    let mut s = Session::start(&[HANG, ("GOAT_ACP_GROK_INSPECT_JSON", inspect)]).await;
    for text in ["$deploy ship it", "$hidden now", "$25 please"] {
        s.send(text).await;
        assert_eq!(s.finish(|_| None).await.1, Out::Done);
    }
    let log = s.shutdown_log().await;
    let sent: Vec<&str> = logged(&log, "session/prompt")
        .iter()
        .map(|m| m["params"]["prompt"][0]["text"].as_str().unwrap())
        .collect();
    assert_eq!(sent, ["/deploy ship it", "$hidden now", "$25 please"]);
}

#[tokio::test]
async fn stop_settles_a_wedged_prompt_at_once() {
    let mut s = Session::start(&[
        ("GOAT_ACP_HANG_PROMPT_FOREVER", "1"),
        ("GOAT_ACP_IGNORE_CANCEL", "1"),
    ])
    .await;
    let turn_id = s.send("hello").await;
    s.until_text("partial before stall").await;
    tokio::time::timeout(Duration::from_secs(5), s.handle.session.interrupt(&turn_id))
        .await
        .expect("interrupt returns without the cancel timeout")
        .unwrap();
    assert_eq!(s.finish(|_| None).await.1, Out::Interrupted);
    s.handle.session.shutdown().await;
}

#[tokio::test]
async fn session_approval_answers_the_session_scoped_option() {
    let (events, outcome) = script_turn(
        &[],
        &[json!({
            "request": "session/request_permission",
            "params": {
                "sessionId": "$SESSION",
                "toolCall": {
                    "toolCallId": "edit-1", "kind": "edit", "title": "Write a.txt",
                    "locations": [{"path": "/tmp/goat2-a.txt"}]
                },
                "options": [
                    {"optionId": "allow-project-edits", "name": "Always allow edits in this project", "kind": "allow_always"},
                    {"optionId": "allow-edits-session", "name": "Yes, allow all edits during this session", "kind": "allow_always"},
                    {"optionId": "allow-once", "name": "Yes", "kind": "allow_once"},
                    {"optionId": "reject-once", "name": "No", "kind": "reject_once"}
                ]
            }
        })],
        "hello",
        reply_on(RequestKind::Approval, |_| answer(ReqOut::AcceptForSession)),
    )
    .await;
    assert_eq!(outcome, Out::Done);
    assert_answer_has(&events, r#""optionId":"allow-edits-session""#);
}

#[tokio::test]
async fn a_prompt_completion_for_another_session_does_not_settle_the_turn() {
    let (_, outcome) = script_turn(
        &[],
        &[
            json!({"notify": "_x.ai/session/prompt_complete", "params": {"sessionId": "another-session", "stopReason": "end_turn"}}),
            json!({"notify": "_x.ai/session/prompt_complete", "params": {"sessionId": "$SESSION", "stopReason": "rate_limit"}}),
            json!({"hang": true}),
        ],
        "hello",
        |_| None,
    )
    .await;
    assert_eq!(
        outcome,
        Out::Failed {
            reason: "Grok usage limit reached. Try again later.".into()
        }
    );
}

#[tokio::test]
async fn on_acp_v2_effort_is_the_thought_level_option() {
    let base = [MODELS, ("GOAT_ACP_THOUGHT_LEVEL", "1")];
    let v2 = [base[0], base[1], ("GOAT_ACP_PROTOCOL_VERSION", "2")];

    let log = open_and_log(&v2, sel(Some("high"))).await;
    assert_eq!(
        logged(&log, "initialize")[0]["params"]["protocolVersion"],
        2
    );
    let w = logged(&log, "session/set_config_option");
    assert!(
        w.iter()
            .any(|w| w["params"]["configId"] == "effort" && w["params"]["value"] == "high"),
        "{w:?}"
    );
    assert!(
        logged(&log, "session/set_model")
            .iter()
            .all(|w| w["params"].get("_meta").is_none())
    );

    let log = open_and_log(&base, sel(Some("high"))).await;
    assert_eq!(
        logged(&log, "initialize")[0]["params"]["protocolVersion"],
        2
    );
    assert_eq!(
        logged(&log, "session/set_model")[0]["params"]["_meta"],
        json!({"reasoningEffort": "high"})
    );
}

#[tokio::test]
async fn v2_echoed_prompt_is_dropped_while_real_injected_user_chunk_applies() {
    const TASK_ID: &str = "11111111-1111-4111-8111-111111111111";
    let prompt_text =
        format!("<monitor-event task_id=\"{TASK_ID}\">echoed-prompt-must-drop</monitor-event>");
    let real_text =
        format!("<monitor-event task_id=\"{TASK_ID}\">real-monitor-output</monitor-event>");
    let upd =
        |u| json!({"notify": "session/update", "params": {"sessionId": "$SESSION", "update": u}});
    let (events, outcome) = script_turn(
        &[("GOAT_ACP_PROTOCOL_VERSION", "2")],
        &[
            upd(json!({"sessionUpdate": "tool_call", "toolCallId": "mon-1", "name": "monitor", "title": "Monitor", "kind": "execute", "status": "in_progress", "rawOutput": {"type": "monitor", "task_id": TASK_ID}})),
            upd(json!({"sessionUpdate": "user_message", "messageId": "echo-msg-1", "content": [{"type": "text", "text": prompt_text}]})),
            upd(json!({"sessionUpdate": "user_message_chunk", "messageId": "echo-msg-1", "content": {"type": "text", "text": prompt_text}})),
            upd(json!({"sessionUpdate": "user_message_chunk", "messageId": "injected-msg-2", "content": {"type": "text", "text": real_text}})),
            json!({"notify": "_x.ai/task_completed", "params": {"sessionId": "$SESSION", "update": {"sessionUpdate": "task_completed", "task_id": TASK_ID, "tool_call_id": "mon-1"}}}),
        ],
        &prompt_text,
        |_| None,
    )
    .await;
    assert_eq!(outcome, Out::Done);
    let output = match &single_native(&events, "mon-1").body {
        Body::CommandExecution { output, .. } => output.clone(),
        Body::DynamicTool { output, .. } => output.as_ref().map(Value::to_string),
        _ => None,
    }
    .unwrap_or_default();
    assert!(output.contains("real-monitor-output"), "{output:?}");
    assert!(
        !output.contains("echoed-prompt-must-drop"),
        "echoed v2 prompt leaked: {output:?}"
    );
}

#[tokio::test]
async fn initialize_rejects_protocol_version_above_two() {
    let (error, _dir, log) = Session::try_start(
        &[("GOAT_ACP_FORCE_PROTOCOL_VERSION", "3")],
        RuntimeMode::ApprovalRequired,
        sel(None),
        Duration::ZERO,
        None,
    )
    .await
    .err()
    .expect("protocol version 3 must be refused");
    assert!(
        error
            .to_string()
            .contains("unsupported ACP protocol version 3"),
        "{error}"
    );
    let log = read_log(&log);
    assert_eq!(logged(&log, "initialize").len(), 1, "{log:?}");
    assert!(logged(&log, "session/new").is_empty(), "{log:?}");
    assert!(logged(&log, "authenticate").is_empty(), "{log:?}");
}

#[tokio::test]
async fn grok_session_receives_search_tool_and_acp_mcp_call_fallback_hint() {
    let orch =
        "## GOAT orchestration\n\nFind GOAT paths with `goat_describe`; run them via `goat_call`.";
    let mut s = Session::try_start(
        &[],
        RuntimeMode::FullAccess,
        sel(None),
        Duration::ZERO,
        Some(Instructions {
            append_system_prompt: Some(orch.into()),
            first_message_preamble: None,
        }),
    )
    .await
    .unwrap_or_else(|(e, _, _)| panic!("start grok: {e}"));
    s.send("hello").await;
    s.finish(|_| None).await;
    let entries = s.shutdown_log().await;
    let prompt = logged(&entries, "session/prompt")[0]["params"]["prompt"][0]["text"]
        .as_str()
        .unwrap();
    assert!(
        prompt.contains(
            "With tool search (Grok), `search_tool` finds `goat_describe` and `goat_call`."
        ),
        "missing Grok search_tool hint: {prompt}"
    );
    assert!(
        prompt.contains("\"$GOAT_ACP_MCP_CALL\" acp-mcp-call <path> '<json>'"),
        "missing acp-mcp-call hint: {prompt}"
    );
}

#[tokio::test]
async fn interject_hook_denied_retry_notice_nested_spawn_and_usage_reset() {
    use goat2_engine_acp::agents::grok::INTERJECT_METHOD;
    use goat2_engine_api::{EngineEvent as Ev, SteerResult as Sr, SteerStatus as Ss};
    const HANG_F: (&str, &str) = ("GOAT_ACP_HANG_PROMPT_FOREVER", "1");
    let mut s = Session::start(&[HANG_F]).await;
    let caps = s.handle.session.live_capabilities().unwrap();
    assert!(caps.turns.supports_active_steering);
    let tid = s.send("start").await;
    s.until_text("partial before stall").await;
    assert_eq!(s.steer(&tid, "pivot").await, Sr::Accepted);
    let (mut ok_st, mut ok_tx) = (false, false);
    for _ in 0..10 {
        match s.next().await {
            Ev::SteerUpdated {
                status: Ss::Completed,
                ..
            } => ok_st = true,
            Ev::TextDelta { text, .. } if text.contains("interjected: pivot") => ok_tx = true,
            _ => {}
        }
        if ok_st && ok_tx {
            break;
        }
    }
    assert!(ok_st && ok_tx && logged(&s.shutdown_log().await, INTERJECT_METHOD).len() == 1);

    let mut u = Session::start(&[HANG_F, ("GOAT_ACP_NO_INTERJECT", "1")]).await;
    let tid = u.send("go").await;
    u.until_text("partial before stall").await;
    let (d1, d2) = (u.steer(&tid, "a").await, u.steer(&tid, "b").await);
    assert!(matches!(d1, Sr::Declined { .. }) && matches!(d2, Sr::Declined { .. }));
    let ucaps = u.handle.session.live_capabilities().unwrap();
    assert!(!ucaps.turns.supports_active_steering);
    assert_eq!(logged(&u.shutdown_log().await, INTERJECT_METHOD).len(), 1);

    let (ev, out) = script_turn(&[], &[
        json!({"notify": "_x.ai/session_notification", "params": {"sessionId": "$SESSION", "update": {"sessionUpdate": "retry_state", "status": "failed", "attempt": 2, "maxAttempts": 2, "code": "503", "error": "unavailable"}}}),
        json!({"respond": {"stopReason": "cancelled", "cancelReason": "HookDenied", "agentResult": "Blocked by hook"}}),
    ], "run", |_| None).await;
    assert!(matches!(&out, Out::Failed { reason } if reason == "Blocked by hook"));
    assert!(items(&ev).any(|i| matches!(&i.body, Body::SystemNotice { message, .. } if message.contains("2/2") && message.contains("503"))));

    const C: &str = "11111111-2222-3333-4444-555555555555";
    let (ev, out) = script_turn(&[], &[
        json!({"notify": "session/update", "params": {"sessionId": "$SESSION", "update": {"sessionUpdate": "tool_call", "toolCallId": "spawn-1", "title": "Task", "status": "pending", "rawInput": {"prompt": "outer"}}}}),
        json!({"notify": "session/update", "params": {"sessionId": "$SESSION", "update": {"sessionUpdate": "tool_call_update", "toolCallId": "spawn-1", "status": "completed", "rawOutput": {"text": format!("Subagent started in background.\nsubagent_id: {C}")}}}}),
        json!({"notify": "session/update", "params": {"sessionId": C, "update": {"sessionUpdate": "tool_call_update", "toolCallId": "spawn-1", "title": "Task", "status": "failed", "rawInput": {"prompt": "nested"}}}}),
        json!({"notify": "_x.ai/session_notification", "params": {"sessionId": "$SESSION", "update": {"sessionUpdate": "subagent_finished", "child_session_id": C, "status": "completed", "output": "outer ok"}}}),
    ], "run", |_| None).await;
    let sub = subagent_items(&ev);
    assert!(out == Out::Done && sub == [(St::Completed, "outer".into(), Some("outer ok".into()))]);

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("u.jsonl");
    let env = [
        MODELS,
        ("GOAT_ACP_GROK_CONTEXT_TOKENS", "256000"),
        ("GOAT_ACP_SCRIPT", script.to_str().unwrap()),
    ];
    let mut s = Session::start(&env).await;
    for (inp, out_t, cached, want) in [
        (35_271, 93, Some(23_424), Some(23_424)),
        (1_200, 80, None, Some(0)),
        (3_000, 100, Some(1_200), Some(1_200)),
    ] {
        let mut usage =
            json!({"inputTokens": inp, "outputTokens": out_t, "totalTokens": inp + out_t});
        if let Some(c) = cached {
            usage["cachedReadTokens"] = json!(c);
        }
        let line = json!({"respond": {"stopReason": "end_turn", "usage": usage}}).to_string();
        std::fs::write(&script, line).unwrap();
        s.send("turn").await;
        let ev = s.finish(|_| None).await.0;
        let got = ev.iter().find_map(|e| match e {
            Ev::TokenUsage { usage: u, .. } => Some((u.max_tokens, u.cached_input_tokens)),
            _ => None,
        });
        assert_eq!(got, Some((Some(256_000), want)));
    }
    s.handle.session.shutdown().await;
}
