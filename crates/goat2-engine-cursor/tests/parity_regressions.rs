//! Regressions of the Cursor flavor against cursor-agent 2026.12.23's protocol: the parameterized
//! model picker, launch flags and workspace trust, questions asked through the permission method,
//! background subagents, diffs and generated images, failures reported as reply text, and the
//! session files of one-answer sessions.
use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, ModelSelection, ProviderInteractionMode,
    ProviderOptionSelection, ProviderOptionSelectionValue, RequestOutcome, RuntimeMode,
    TurnItemBody, TurnItemStatus,
};
use goat2_engine_acp::flavor::ExtRequest;
use goat2_engine_acp::{AcpFlavor, FlavorEvent};
use goat2_engine_api::{
    EngineError, EngineEvent, EngineFactory, EngineHandle, EngineInput, EngineInputKind,
    LaunchSpec, McpEndpoint, ProviderTarget, RequestAnswer, SessionSpec, TextGenerationRequest,
    TurnOutcome, TurnSettings, TurnStartResult,
};
use goat2_engine_cursor::factory::CursorFactory;
use goat2_engine_cursor::flavor::Cursor;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FAKE: &str = env!("CARGO_BIN_EXE_goat2-fake-cursor-acp");
const SESSION: &str = "6f0c1c52-7c1e-4d0b-9a35-1f0f3f1f7a11";

fn selection(model: &str, options: &[(&str, ProviderOptionSelectionValue)]) -> ModelSelection {
    ModelSelection {
        instance_id: "cursor".into(),
        model: model.into(),
        options: (!options.is_empty()).then(|| {
            options
                .iter()
                .map(|(id, value)| ProviderOptionSelection {
                    id: (*id).into(),
                    value: value.clone(),
                })
                .collect()
        }),
    }
}

fn text(value: &str) -> ProviderOptionSelectionValue {
    ProviderOptionSelectionValue::Text(value.into())
}

struct Case {
    scenario: &'static str,
    mode: RuntimeMode,
    model: ModelSelection,
    args: Vec<String>,
    env: Vec<(&'static str, String)>,
}

impl Case {
    fn new(scenario: &'static str) -> Self {
        Self {
            scenario,
            mode: RuntimeMode::FullAccess,
            model: selection("default", &[]),
            args: Vec::new(),
            env: Vec::new(),
        }
    }
    fn mode(mut self, mode: RuntimeMode) -> Self {
        self.mode = mode;
        self
    }
    fn model(mut self, model: ModelSelection) -> Self {
        self.model = model;
        self
    }
    fn args(mut self, args: &[&str]) -> Self {
        self.args = args.iter().map(|a| (*a).to_owned()).collect();
        self
    }
    fn env(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.env.push((name, value.into()));
        self
    }
    fn target(&self, dir: &Path) -> ProviderTarget {
        let mut env: BTreeMap<String, String> = self
            .env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect();
        env.insert("FAKE_CURSOR_SCENARIO".into(), self.scenario.into());
        env.insert(
            "FAKE_CURSOR_LOG".into(),
            dir.join("log").to_string_lossy().into_owned(),
        );
        ProviderTarget {
            instance_id: "cursor".into(),
            launch: Some(LaunchSpec {
                binary: Some(FAKE.into()),
                args: self.args.clone(),
                env,
            }),
            home: Some(dir.join("home")),
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }
    fn spec(&self, dir: &Path) -> SessionSpec {
        let cwd = dir.join("ws");
        std::fs::create_dir_all(&cwd).unwrap();
        SessionSpec {
            instance: Some(self.target(dir)),
            ..SessionSpec::new(
                "t".into(),
                EngineConfig {
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "cursor".into(),
                    model_selection: self.model.clone(),
                    runtime_mode: self.mode.clone(),
                    cwd: cwd.to_string_lossy().into_owned(),
                },
                McpEndpoint {
                    url: "http://127.0.0.1:9/mcp".into(),
                    bearer_token: "fake".into(),
                },
            )
        }
    }
    async fn start(self) -> Result<Run, EngineError> {
        let dir = tempfile::tempdir().unwrap();
        let handle = factory().start(self.spec(dir.path())).await?;
        Ok(Run {
            handle,
            settings: TurnSettings::new(self.model.clone(), self.mode.clone()),
            dir,
        })
    }
}

fn factory() -> CursorFactory {
    CursorFactory::new(None).with_mcp_bridge(goat2_engine_acp::McpBridgeCommand::new(
        "/goat2-test/bin/goat2-acp-mcp-bridge",
        Vec::<String>::new(),
    ))
}

struct Run {
    handle: EngineHandle,
    settings: TurnSettings,
    dir: tempfile::TempDir,
}

fn logged(dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

impl Run {
    async fn send(&self) -> TurnStartResult {
        let input = EngineInput {
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            kind: EngineInputKind::Prompt,
            input_id: "i".into(),
            text: "go".into(),
            attachments: vec![],
        };
        self.handle
            .session
            .start_turn(vec![input], &self.settings)
            .await
    }
    async fn turn(
        &mut self,
        answer: Option<(RequestOutcome, Option<Value>)>,
    ) -> (Vec<EngineEvent>, TurnOutcome) {
        let started = self.send().await;
        assert!(
            matches!(started, TurnStartResult::Accepted { .. }),
            "{started:?}"
        );
        let mut events = Vec::new();
        loop {
            let event = tokio::time::timeout(Duration::from_secs(20), self.handle.events.recv())
                .await
                .unwrap_or_else(|_| panic!("the turn never finished: {events:#?}"))
                .expect("event");
            if let (EngineEvent::RequestOpened { key, .. }, Some((outcome, answers))) =
                (&event, &answer)
            {
                self.handle
                    .session
                    .answer_request(
                        key,
                        RequestAnswer {
                            outcome: outcome.clone(),
                            text: None,
                            answers: answers.as_ref().and_then(|a| a.as_object().cloned()),
                        },
                    )
                    .await
                    .unwrap();
            }
            if let EngineEvent::TurnFinished { outcome, .. } = &event {
                let outcome = outcome.clone();
                events.push(event);
                return (events, outcome);
            }
            events.push(event);
        }
    }
    fn logged(&self) -> Vec<Value> {
        logged(self.dir.path())
    }
    /// The values the agent accepted, in order: (option, value).
    fn config_writes(&self) -> Vec<(String, String)> {
        self.logged()
            .iter()
            .filter(|l| l["method"] == "session/set_config_option")
            .map(|l| {
                let field = |name: &str| l["params"][name].as_str().unwrap_or_default().to_owned();
                (field("configId"), field("value"))
            })
            .collect()
    }
    fn acp_launches(&self) -> Vec<Value> {
        self.logged()
            .into_iter()
            .filter(|l| l.get("argv").is_some())
            .map(|l| l["argv"].clone())
            .collect()
    }
    fn reply(&self) -> Value {
        self.logged()
            .into_iter()
            .find(|l| l["id"] == 900 && l.get("method").is_none())
            .map(|l| l["result"].clone())
            .unwrap_or(Value::Null)
    }
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(a, b)| ((*a).to_owned(), (*b).to_owned()))
        .collect()
}

// 1. Parameterized model and option writing.

/// GOAT's picker holds the CLI's composite names; the ACP picker lists base models with parameters.
#[tokio::test]
async fn a_composite_slug_becomes_a_base_model_and_its_parameters() {
    let mut run = Case::new("models")
        .model(selection("gpt-5.1-xhigh-fast", &[]))
        .start()
        .await
        .expect("a composite slug starts");
    let (_, outcome) = run.turn(None).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(
        run.config_writes(),
        pairs(&[
            ("model", "gpt-5.1"),
            ("effort", "extra-high"),
            ("fast", "true")
        ])
    );
}

#[tokio::test]
async fn selected_options_are_written_after_the_model_as_cursors_own_ids_and_values() {
    let run = Case::new("models")
        .model(selection(
            "claude-opus-4-8",
            &[
                ("reasoning", text("extra-high")),
                ("thinking", ProviderOptionSelectionValue::Flag(true)),
                ("contextWindow", text("1m")),
                ("fastMode", ProviderOptionSelectionValue::Flag(true)),
            ],
        ))
        .start()
        .await
        .unwrap();
    // Opus lists no fast mode, so that option is not sent at all.
    assert_eq!(
        run.config_writes(),
        pairs(&[
            ("model", "claude-opus-4-8"),
            ("reasoning", "xhigh"),
            ("thinking", "true"),
            ("context", "1m")
        ])
    );
}

#[tokio::test]
async fn auto_is_cursors_default_model() {
    let mut run = Case::new("models")
        .model(selection("gpt-5.1", &[]))
        .start()
        .await
        .unwrap();
    run.settings.model_selection = selection("auto", &[]);
    run.turn(None).await;
    assert_eq!(
        run.config_writes(),
        pairs(&[("model", "gpt-5.1"), ("model", "default")])
    );
}

/// A name whose parts the model does not offer is refused, never run as another variant.
#[tokio::test]
async fn an_unknown_model_or_variant_is_refused() {
    for slug in ["gpt-5.1-turbo", "gpt-6", "gpt-5.1-max"] {
        let refused = Case::new("models")
            .model(selection(slug, &[]))
            .start()
            .await;
        let Err(error) = refused else {
            panic!("{slug} must not start")
        };
        assert!(error.to_string().contains(slug), "{slug}: {error}");
    }
}

// 2. Launch flags and workspace trust.

#[tokio::test]
async fn launch_arguments_keep_the_acp_subcommand() {
    let run = Case::new("")
        .mode(RuntimeMode::ApprovalRequired)
        .args(&["--endpoint", "https://example.test"])
        .start()
        .await
        .unwrap();
    assert_eq!(
        run.acp_launches(),
        [json!([
            "--endpoint",
            "https://example.test",
            "--disable-auto-update",
            "acp"
        ])]
    );
}

#[tokio::test]
async fn full_access_trusts_the_workspace_and_asking_modes_do_not() {
    let run = Case::new("")
        .env("FAKE_CURSOR_REQUIRE_TRUST", "1")
        .start()
        .await
        .expect("full access starts in a folder Cursor does not know");
    assert_eq!(
        run.acp_launches(),
        [json!(["--disable-auto-update", "--trust", "acp"])]
    );
    let refused = Case::new("")
        .mode(RuntimeMode::ApprovalRequired)
        .env("FAKE_CURSOR_REQUIRE_TRUST", "1")
        .start()
        .await;
    let Err(error) = refused else {
        panic!("an asking mode must leave the trust decision to the person")
    };
    assert!(
        error.to_string().contains("Workspace Trust Required"),
        "{error}"
    );
}

#[tokio::test]
async fn a_cli_without_trust_is_started_again_without_it() {
    let mut run = Case::new("")
        .env("FAKE_CURSOR_REJECT_TRUST", "1")
        .start()
        .await
        .expect("an older CLI still starts");
    assert_eq!(
        run.acp_launches(),
        [
            json!(["--disable-auto-update", "--trust", "acp"]),
            json!(["--disable-auto-update", "acp"])
        ]
    );
    assert_eq!(run.turn(None).await.1, TurnOutcome::Done);
}

/// The second start is for `--trust` only: a thread whose session is gone says so, and never goes on
/// in an empty one without its history.
#[tokio::test]
async fn a_lost_session_is_not_replaced_by_an_empty_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = Case::new("")
        .env("FAKE_CURSOR_LOST_SESSION", "1")
        .spec(dir.path());
    spec.resume = Some(EngineRef {
        driver: EngineDriver::Cursor,
        id: SESSION.into(),
    });
    let Err(error) = factory().start(spec).await else {
        panic!("a lost session was replaced")
    };
    assert!(error.to_string().contains("Session not found"), "{error}");
    let lines = logged(dir.path());
    assert!(lines.iter().any(|l| l["method"] == "session/load"));
    assert!(!lines.iter().any(|l| l["method"] == "session/new"));
}

// 3. A question asked through the permission method.

#[tokio::test]
async fn a_question_sent_as_a_permission_is_asked_in_every_mode() {
    for mode in [
        RuntimeMode::FullAccess,
        RuntimeMode::Auto,
        RuntimeMode::ApprovalRequired,
    ] {
        for (answers, expected) in [
            (
                (RequestOutcome::Answered, Some("Stable")),
                json!({"outcome":"selected","optionId":"stable"}),
            ),
            (
                (RequestOutcome::Answered, None),
                json!({"outcome":"selected","optionId":"__ask_question_skip__"}),
            ),
            (
                (RequestOutcome::Cancel, None),
                json!({"outcome":"cancelled"}),
            ),
        ] {
            let mut run = Case::new("ask-fallback")
                .mode(mode.clone())
                .start()
                .await
                .unwrap();
            let (outcome, choice) = answers;
            let reply = match (&outcome, choice) {
                (RequestOutcome::Cancel, _) => None,
                (_, Some(choice)) => Some(json!({"permission-question":choice})),
                (_, None) => Some(json!({})),
            };
            let (events, _) = run.turn(Some((outcome, reply))).await;
            let asked = events.iter().find_map(|e| match e {
                EngineEvent::RequestOpened {
                    item: Some(item), ..
                } => match &item.body {
                    TurnItemBody::UserInputRequest { questions, .. } => Some(questions.clone()),
                    _ => None,
                },
                _ => None,
            });
            let asked = asked.unwrap_or_else(|| panic!("{mode:?}: nobody was asked"));
            assert_eq!(asked[0].question, "Which channel?");
            assert_eq!(asked[0].header, "Release plan");
            let labels: Vec<_> = asked[0].options.iter().map(|o| o.label.as_str()).collect();
            assert_eq!(labels, ["Nightly", "Stable"]);
            assert_eq!(run.reply()["outcome"], expected, "{mode:?}");
        }
    }
}

// 4. Background subagents.

fn subagent_items(events: &[EngineEvent]) -> Vec<(TurnItemStatus, Option<String>, Option<String>)> {
    events
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::Subagent { model, .. } => {
                    Some((item.status.clone(), item.title.clone(), model.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_background_subagent_holds_the_turn_until_it_ends() {
    let mut run = Case::new("background").start().await.unwrap();
    let (events, outcome) = run.turn(None).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(
        subagent_items(&events),
        [(
            TurnItemStatus::Completed,
            Some("Explore".into()),
            Some("composer-2".into())
        )],
        "{events:#?}"
    );
}

/// A CLI without the child stream never says when a background subagent ends: the turn must not
/// wait for it.
#[tokio::test]
async fn a_background_subagent_nobody_reports_on_does_not_hold_the_turn() {
    let mut run = Case::new("background")
        .env("FAKE_CURSOR_NO_CHILD_FRAMES", "1")
        .start()
        .await
        .unwrap();
    let (events, outcome) = run.turn(None).await;
    assert_eq!(outcome, TurnOutcome::Done);
    assert_eq!(subagent_items(&events).len(), 1, "{events:#?}");
}

#[test]
fn subagent_capabilities_match_the_child_stream() {
    let caps = Cursor::default().capabilities();
    assert!(caps.approvals.approvals_can_originate_from_subagents);
    assert!(caps.subagents.exposes_subagent_thread_ids);
}

/// The flavor of one session in `dir/ws` whose Cursor data lives in `dir/data`, launched.
fn session_flavor(dir: &Path) -> std::sync::Arc<dyn AcpFlavor> {
    let case = Case::new("").env("CURSOR_DATA_DIR", dir.join("data").to_string_lossy());
    let spec = case.spec(dir);
    let flavor = Cursor::default()
        .with_target(spec.instance.as_ref().unwrap())
        .unwrap()
        .unwrap();
    flavor.launch(&spec).unwrap();
    flavor
}

const CHILD: &str = "0b9a7a3e-52f7-4c55-8a53-0d6a5a1c2f77";

fn transcript_file(dir: &Path) -> PathBuf {
    let ws = dir.join("ws").canonicalize().unwrap();
    let mut slug = String::new();
    for c in ws.to_str().unwrap().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    dir.join("data/projects")
        .join(slug)
        .join("agent-transcripts")
        .join(SESSION)
        .join("subagents")
        .join(format!("{CHILD}.jsonl"))
}

fn spawned(flavor: &dyn AcpFlavor, child: &str) {
    flavor.normalize_update(
        json!({"sessionId":SESSION,"update":{"sessionUpdate":"subagent_spawned",
        "subagentSessionId":child,"name":"explore","task":"Look","capabilities":{},
        "_meta":{"cursor":{"toolCallId":"task-1","agentId":CHILD}}}}),
    );
}

#[test]
fn a_subagents_transcript_is_read_and_scrubbed() {
    let dir = tempfile::tempdir().unwrap();
    let flavor = session_flavor(dir.path());
    let path = transcript_file(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        concat!(
            r#"{"role":"user","message":{"content":[{"type":"text","text":"Find it with TOKEN-1"}]}}"#,
            "\n",
            r#"{"role":"assistant","message":{"content":[{"type":"text","text":"Reading"},{"type":"tool_use","name":"Read","input":{"path":"secret-path"}}]}}"#,
            "\nnot json\n",
            r#"{"role":"assistant","message":{"content":[{"type":"text","text":"It is main.rs"}]}}"#,
            "\n",
            r#"{"type":"turn_ended","status":"success"}"#,
            "\n",
        ),
    )
    .unwrap();
    // A second run of one agent is streamed as `<agent>.2` and written to the same file.
    let run = format!("{CHILD}.2");
    spawned(flavor.as_ref(), &run);
    let scrub = |text: &str| text.replace("TOKEN-1", "[gone]");
    let transcript = flavor.subagent_transcript(&run, &scrub).expect("read");
    assert_eq!(transcript.final_response.as_deref(), Some("It is main.rs"));
    let texts: Vec<_> = transcript.steps.iter().map(|s| s.text.as_deref()).collect();
    assert_eq!(
        texts,
        [
            Some("Find it with [gone]"),
            Some("Reading"),
            Some("It is main.rs")
        ]
    );
    assert_eq!(transcript.steps[1].tools, ["Read"]);
    assert!(!format!("{transcript:?}").contains("secret-path"));
}

#[cfg(unix)]
#[test]
fn a_transcript_outside_cursors_folder_is_not_read() {
    let dir = tempfile::tempdir().unwrap();
    let flavor = session_flavor(dir.path());
    let path = transcript_file(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let outside = dir.path().join("outside.jsonl");
    std::fs::write(
        &outside,
        r#"{"role":"assistant","message":{"content":[{"type":"text","text":"outside"}]}}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&outside, &path).unwrap();
    spawned(flavor.as_ref(), CHILD);
    let same = |text: &str| text.to_owned();
    assert!(flavor.subagent_transcript(CHILD, &same).is_none(), "link");
    // A linked folder on the way is refused as well.
    std::fs::remove_file(&path).unwrap();
    let folder = path.parent().unwrap();
    std::fs::remove_dir(folder).unwrap();
    let elsewhere = dir.path().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::copy(&outside, elsewhere.join(format!("{CHILD}.jsonl"))).unwrap();
    std::os::unix::fs::symlink(&elsewhere, folder).unwrap();
    assert!(flavor.subagent_transcript(CHILD, &same).is_none(), "folder");
    assert!(flavor.subagent_transcript("../outside", &same).is_none());
}

// 5. Diffs, extension payloads, images, modes and slash commands.

fn diff_of(flavor: &dyn AcpFlavor, call: &str, entry: Value) -> Value {
    let frame = flavor.normalize_update(
        json!({"sessionId":"s","update":{"sessionUpdate":"tool_call_update",
        "toolCallId":call,"status":"completed","content":[entry]}}),
    );
    frame["update"]["content"][0].clone()
}

#[test]
fn diffs_lose_the_file_headers_cursor_leaves_in_them() {
    let flavor = Cursor::default();
    flavor.normalize_update(
        json!({"sessionId":"s","update":{"sessionUpdate":"tool_call",
        "toolCallId":"e","kind":"edit","title":"Edit `a.rs`"}}),
    );
    let new_file = diff_of(
        &flavor,
        "e",
        json!({"type":"diff","path":"/w/a.rs","oldText":"-- /dev/null","newText":"++ b/w/a.rs\nfn main() {}"}),
    );
    assert_eq!(
        new_file,
        json!({"type":"diff","path":"/w/a.rs","oldText":null,"newText":"fn main() {}"})
    );
    let edited = diff_of(
        &flavor,
        "e",
        json!({"type":"diff","path":"/w/a.rs","oldText":null,"newText":"x"}),
    );
    assert_eq!(edited["oldText"], "");
    // Nothing known of the call: a missing old text stays a new file.
    let unknown = diff_of(
        &flavor,
        "other",
        json!({"type":"diff","path":"/w/b.rs","oldText":null,"newText":"x"}),
    );
    assert_eq!(unknown["oldText"], Value::Null);
}

#[test]
fn plans_and_questions_keep_what_cursor_sent() {
    let flavor = Cursor::default();
    let plan = json!({"toolCallId":"p","name":"Ship it","overview":"Two steps","plan":"",
        "todos":[{"id":"1","content":"Build","status":"completed"},{"id":"2","content":"Test","status":"pending"}]});
    let ask = |answers: Value| {
        let ExtRequest::ReviewPlan {
            markdown,
            questions,
            answer,
            ..
        } = flavor.ext_request_action("cursor/create_plan", &plan)
        else {
            panic!("a plan waits for review")
        };
        (markdown, questions, answer(answers.as_object()))
    };
    let (markdown, questions, accepted) = ask(json!({"plan-approval":"accept"}));
    let markdown = markdown.expect("the overview stands in for the plan");
    assert!(markdown.contains("Two steps"), "{markdown}");
    assert!(markdown.contains("- [x] Build\n- [ ] Test"), "{markdown}");
    assert_eq!(questions[0].header, "Ship it");
    assert_eq!(accepted, json!({"outcome":{"outcome":"accepted"}}));
    let (_, _, rejected) = ask(json!({"plan-approval":["reject","Test first"]}));
    assert_eq!(
        rejected,
        json!({"outcome":{"outcome":"rejected","reason":"Test first"}})
    );

    let question = |header: Option<&str>| {
        let mut q = json!({"id":"q","prompt":"Which?","options":[{"id":"a","label":"A"}]});
        if let Some(header) = header {
            q["header"] = json!(header);
        }
        q
    };
    let params = json!({"title":"Scope","questions":[question(Some("Files")), question(None)]});
    let ExtRequest::AskUser { questions, .. } =
        flavor.ext_request_action("cursor/ask_question", &params)
    else {
        panic!("a question")
    };
    assert_eq!(questions[0].header, "Files");
    assert_eq!(questions[1].header, "Scope");
    assert_eq!(questions[0].allow_custom_answer, Some(true));
    let many: Vec<Value> = (0..100).map(|_| question(None)).collect();
    let ExtRequest::Respond(skipped) =
        flavor.ext_request_action("cursor/ask_question", &json!({"questions":many}))
    else {
        panic!("too many questions are skipped")
    };
    assert_eq!(
        skipped,
        json!({"outcome":{"outcome":"skipped","reason":"too many questions"}})
    );
}

#[test]
fn a_finished_task_report_names_the_model_of_its_call() {
    let flavor = Cursor::default();
    let params = json!({"toolCallId":"task-1","description":"Look","prompt":"Look around",
        "subagentType":{"custom":"reviewer"},"model":"composer-2","agentId":CHILD});
    let ExtRequest::RespondWithEvents { response, events } =
        flavor.ext_request_action("cursor/task", &params)
    else {
        panic!("answered with events")
    };
    assert_eq!(response, json!({}));
    assert!(events.is_empty(), "no call was seen: {events:?}");
    flavor.normalize_update(
        json!({"sessionId":"root","update":{"sessionUpdate":"tool_call",
        "toolCallId":"task-1","rawInput":{"_toolName":"task","prompt":"Look around"}}}),
    );
    let ExtRequest::RespondWithEvents { events, .. } =
        flavor.ext_request_action("cursor/task", &params)
    else {
        panic!("answered with events")
    };
    let [FlavorEvent::SessionUpdate(update)] = events.as_slice() else {
        panic!("{events:?}")
    };
    assert_eq!(update["sessionId"], "root");
    assert_eq!(update["update"]["rawInput"]["model"], "composer-2");
}

/// Plan, back to work, and Plan again, on the config option the CLI itself reports.
#[tokio::test]
async fn plan_mode_can_be_left_and_entered_again() {
    for no_modes in [false, true] {
        let mut case = Case::new("models");
        if no_modes {
            case = case.env("FAKE_CURSOR_NO_MODES", "1");
        }
        let mut run = case.start().await.unwrap();
        for mode in [
            ProviderInteractionMode::Plan,
            ProviderInteractionMode::Default,
            ProviderInteractionMode::Plan,
        ] {
            run.settings.interaction_mode = mode;
            assert_eq!(run.turn(None).await.1, TurnOutcome::Done);
        }
        assert_eq!(
            run.config_writes(),
            pairs(&[("mode", "plan"), ("mode", "agent"), ("mode", "plan")]),
            "no_modes={no_modes}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_generated_image_in_the_workspace_is_shown_and_others_are_not() {
    let png = b"\x89PNG\r\n\x1a\n0000IHDR";
    for inside in [true, false] {
        let files = tempfile::tempdir().unwrap();
        let path = if inside {
            "art/goat.png".to_owned()
        } else {
            let path = files.path().join("goat.png");
            std::fs::write(&path, png).unwrap();
            path.to_string_lossy().into_owned()
        };
        let mut run = Case::new("image")
            .env("FAKE_CURSOR_IMAGE_PATH", path)
            .start()
            .await
            .unwrap();
        let art = run.dir.path().join("ws/art");
        std::fs::create_dir_all(&art).unwrap();
        std::fs::write(art.join("goat.png"), png).unwrap();
        let (events, _) = run.turn(None).await;
        let rows: Vec<String> = events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. }
                    if item.title.as_deref() == Some("Generate Image: A goat...") =>
                {
                    Some(serde_json::to_string(&item.body).unwrap())
                }
                _ => None,
            })
            .collect();
        assert_eq!(rows.len(), 1, "one row for one image: {rows:?}");
        assert_eq!(rows[0].contains("image/png"), inside, "{rows:?}");
    }
}

#[test]
fn untrusted_text_cannot_start_a_cursor_command() {
    let flavor = Cursor::default();
    assert!(flavor.defuses_untrusted_slash_commands());
    assert!(
        flavor
            .untrusted_slash_command_fallbacks()
            .contains(&"copy-request-id")
    );
}

// 6. Failures the CLI reports as reply text.

#[tokio::test]
async fn a_failed_run_reported_as_text_fails_the_turn() {
    for (error, expected) in [
        (
            "\n\nPlease sign in to continue",
            "Please sign in to continue",
        ),
        (
            "\n\nUpgrade your plan to continue",
            "Upgrade your plan to continue",
        ),
        (
            "\n\nAdd a payment method to continue",
            "Add a payment method to continue",
        ),
        (
            "\n\nCheck your settings to continue",
            "Check your settings to continue",
        ),
        (
            "\n\nError: RetriableError: [unavailable] upstream sent api_key=sk-proj-abcdefghijklmnopqrstuvwxyz0123456789",
            "RetriableError: [unavailable]",
        ),
    ] {
        let mut run = Case::new("error-chunk")
            .env("FAKE_CURSOR_TEXT_BEFORE", "Working on it.")
            .env("FAKE_CURSOR_ERROR_TEXT", error)
            .start()
            .await
            .unwrap();
        let (_, outcome) = run.turn(None).await;
        let TurnOutcome::Failed { reason } = outcome else {
            panic!("{error:?} ended as {outcome:?}")
        };
        assert!(reason.contains(expected), "{reason}");
        assert!(!reason.contains("sk-proj-abcdef"), "{reason}");
    }
}

#[tokio::test]
async fn a_reply_that_only_mentions_an_error_is_a_reply() {
    for (before, last) in [
        ("The dialog says:", " Please sign in to continue"),
        ("Please sign in to continue", " is what the button says."),
        ("The log has", "\n\nError: something the program printed"),
    ] {
        let mut run = Case::new("error-chunk")
            .env("FAKE_CURSOR_TEXT_BEFORE", before)
            .env("FAKE_CURSOR_ERROR_TEXT", last)
            .start()
            .await
            .unwrap();
        assert_eq!(run.turn(None).await.1, TurnOutcome::Done, "{last:?}");
    }
}

// 7. Terminal resume and one-answer sessions.

/// `cursor-agent --resume` reads the CLI's own chats; an ACP session is not one of them.
#[test]
fn an_acp_session_is_not_offered_in_the_terminal() {
    let dir = tempfile::tempdir().unwrap();
    let spec = Case::new("").spec(dir.path());
    let session = EngineRef {
        driver: EngineDriver::Cursor,
        id: SESSION.into(),
    };
    let refused =
        factory().terminal_resume(spec.instance.as_ref().unwrap(), &session, &spec.engine);
    assert!(matches!(refused, Err(EngineError::Unsupported(_))));
}

async fn title(case: Case, dir: &Path) {
    let request = TextGenerationRequest {
        thread_id: None,
        model: "default".into(),
        reasoning_effort: None,
        prompt: "Title".into(),
        output_schema: json!({"type":"object"}),
        cwd: dir.to_path_buf(),
        timeout: Duration::from_secs(20),
    };
    // The fixture never answers with JSON; what counts is what the session leaves behind.
    let _ = factory().generate_text(&case.target(dir), request).await;
}

#[tokio::test]
async fn a_one_answer_session_leaves_nothing_and_a_threads_session_stays() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join("home/cursor/acp-sessions");
    let case = || {
        Case::new("")
            .env("FAKE_CURSOR_STORE", "1")
            .env("FAKE_CURSOR_REQUIRE_TRUST", "1")
            .env("CURSOR_DATA_DIR", dir.path().join("data").to_string_lossy())
    };
    let other = "11111111-2222-4333-8444-555555555555";
    std::fs::create_dir_all(sessions.join(other)).unwrap();
    title(case().env("FAKE_CURSOR_SESSION_ID", SESSION), dir.path()).await;
    let lines = logged(dir.path());
    assert!(
        lines.iter().any(|l| l["method"] == "session/prompt"),
        "GOAT's own empty folder is trusted: {lines:?}"
    );
    assert!(!sessions.join(SESSION).exists(), "the session's files stay");
    assert!(sessions.join(other).exists());

    let handle = factory()
        .start(
            case()
                .env("FAKE_CURSOR_SESSION_ID", SESSION)
                .spec(dir.path()),
        )
        .await
        .unwrap();
    handle.session.shutdown().await;
    assert!(sessions.join(SESSION).join("store.db").exists());
}

/// A folder that was there before the session is somebody's: an agent naming it removes nothing.
#[tokio::test]
async fn an_older_or_unsafe_session_folder_is_never_removed() {
    let dir = tempfile::tempdir().unwrap();
    let sessions = dir.path().join("home/cursor/acp-sessions");
    let older = sessions.join(SESSION);
    std::fs::create_dir_all(&older).unwrap();
    let age = || {
        let born = std::fs::metadata(&older).and_then(|meta| meta.created());
        born.unwrap().elapsed().unwrap_or_default()
    };
    while age() < Duration::from_millis(200) {
        // discipline-allow: test-fixed-sleep the step of a poll on the folder's own birth time
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    title(
        Case::new("").env("FAKE_CURSOR_SESSION_ID", SESSION),
        dir.path(),
    )
    .await;
    assert!(older.exists(), "an older session was removed");
    let victim = dir.path().join("home/cursor/victim");
    std::fs::create_dir_all(&victim).unwrap();
    title(
        Case::new("").env("FAKE_CURSOR_SESSION_ID", "../victim"),
        dir.path(),
    )
    .await;
    assert!(victim.exists(), "a session id walked out of its folder");
}
