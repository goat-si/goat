//! A fake CLI answers each prompt with the next step of a plan; the tests read back what it was sent.

use super::*;
use goat2_contracts::{EngineConfig, ModelSelection, ProviderInstanceId, RuntimeMode};
use goat2_engine_api::{EngineInput, EngineInputKind, McpEndpoint};

const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, sys
if "--version" in sys.argv:
    print("2.1.348 (Claude Code)")
    sys.exit()
plan = os.environ["FAKE_PLAN"].split(",")
reports = os.environ.get("FAKE_LIFECYCLE", "1") == "1"
seen = []
def out(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()
def life(uuid, state):
    if reports:
        out({"type": "command_lifecycle", "command_uuid": uuid, "state": state})
def model(content, stop="end_turn", name="claude-opus-5-6"):
    out({"type": "assistant", "message": {"id": "msg_%d" % len(seen), "model": name, "content": content, "stop_reason": stop}})
def result(uuids, text="", **more):
    out({"type": "result", "subtype": "success", "is_error": False, "result": text, "stop_reason": "end_turn", "user_message_uuids": uuids, **more})
def event(event):
    out({"type": "stream_event", "event": event})
def thinks(count, text=""):
    event({"type": "message_start", "message": {"id": "msg_%d" % len(seen)}})
    for index in range(count):
        event({"type": "content_block_start", "index": index, "content_block": {"type": "thinking", "thinking": ""}})
        event({"type": "content_block_delta", "index": index, "delta": {"type": "thinking_delta", "thinking": text}})
        event({"type": "content_block_delta", "index": index, "delta": {"type": "signature_delta", "signature": "c2ln"}})
        event({"type": "content_block_stop", "index": index})
held = None
for line in sys.stdin:
    message = json.loads(line)
    if message.get("type") == "control_request":
        sub = message["request"]["subtype"]
        if sub == "interrupt" and "refuse-stop" in plan:
            out({"type": "control_response", "response": {"subtype": "error", "request_id": message["request_id"], "error": "not now"}})
            model([])
            result([held])
            continue
        out({"type": "control_response", "response": {"subtype": "success", "request_id": message["request_id"], "response": {}}})
        continue
    if message.get("type") != "user":
        continue
    uuid = message["uuid"]
    seen.append(uuid)
    with open(os.environ["FAKE_LOG"], "a", encoding="utf-8") as log:
        log.write(json.dumps(message["message"]["content"]) + "\n")
    step = plan[len(seen) - 1] if len(seen) <= len(plan) else "answer"
    life(uuid, "queued")
    if step == "cancelled":
        life(uuid, "cancelled")
        continue
    if step == "exit":
        sys.exit(1)
    if step == "queued":
        continue
    if step == "drops-follow-up":
        life(seen[-2], "cancelled")
        life(uuid, "started")
        model([{"type": "text", "text": "the answer"}])
        result([uuid], "the answer")
        continue
    if step == "drops-after-start":
        life(uuid, "started")
        life(seen[-2], "cancelled")
        life(seen[-2], "completed")
        model([{"type": "text", "text": "the answer"}])
        result([uuid], "the answer")
        continue
    if step == "never-started":
        life(uuid, "completed")
        continue
    if step == "wake":
        # Background work ends first: Claude's own empty turn comes before it starts the prompt.
        model([])
        result(["another"], origin={"kind": "task-notification"})
        life(uuid, "started")
        model([{"type": "text", "text": "the answer"}])
        result([uuid], "the answer")
        continue
    life(uuid, "started")
    if step in ("hold", "refuse-stop"):
        held = uuid
    elif step == "steered":
        if held is None:
            held = uuid
        else:
            model([])
            result([held, uuid])
    elif step == "empty":
        model([])
        result([uuid])
    elif step == "late-echo":
        model([])
        result([seen[0]])
    elif step == "thinking":
        model([{"type": "thinking", "thinking": "hm"}])
        result([uuid])
    elif step == "blank":
        model([{"type": "text", "text": " \n"}])
        result([uuid], " \n")
    elif step == "tool":
        model([{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "true"}}], "tool_use")
        out({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]}})
        model([])
        result([uuid])
    elif step == "refusal":
        model([], "refusal")
        result([uuid])
    elif step == "refused-result":
        model([{"type": "text", "text": "I can"}])
        result([uuid], "I can", stop_reason="refusal")
    elif step == "refused-stream":
        event({"type": "message_start", "message": {"id": "m1"}})
        event({"type": "message_delta", "delta": {"stop_reason": "refusal"}, "usage": {"output_tokens": 1}})
        model([], None)
        result([uuid], stop_reason=None)
    elif step == "refused-after-retry":
        out({"type": "system", "subtype": "api_retry", "attempt": 1, "max_retries": 3, "retry_delay_ms": 1, "error_status": 429, "error": "rate_limit_error"})
        model([], "refusal")
        result([uuid], stop_reason="refusal")
    elif step == "refused-then-answer":
        event({"type": "message_start", "message": {"id": "m1"}})
        event({"type": "message_delta", "delta": {"stop_reason": "refusal"}})
        event({"type": "message_start", "message": {"id": "m2"}})
        model([{"type": "text", "text": "the answer"}], None)
        result([uuid], "the answer")
    elif step == "thinking-loop":
        thinks(100)
    elif step == "thinking-moves-on":
        for block in ({"type": "tool_use", "id": "t1", "name": "Bash"}, {"type": "text", "text": ""}):
            thinks(99)
            event({"type": "content_block_start", "index": 99, "content_block": block})
            if block["type"] == "text":
                event({"type": "content_block_delta", "index": 99, "delta": {"type": "text_delta", "text": "so"}})
        thinks(99)
        thinks(1, "hm")
        thinks(99)
        model([{"type": "text", "text": "the answer"}])
        result([uuid], "the answer")
    elif step == "blocked":
        result([uuid])
    elif step == "local":
        model([], name="<synthetic>")
        result([uuid])
    elif step == "structured":
        model([])
        result([uuid], structured_output={"a": 1})
    else:
        model([{"type": "text", "text": "the answer"}])
        result([uuid], "the answer")
"#;

struct Fake {
    session: ClaudeSession,
    events: mpsc::UnboundedReceiver<EngineEvent>,
    log: PathBuf,
    _dir: tempfile::TempDir,
}

/// One finished turn as the host sees it.
struct Seen {
    outcome: TurnOutcome,
    texts: Vec<String>,
    notices: Vec<String>,
    failures: Vec<goat2_contracts::ProviderFailure>,
}

fn prompt(text: &str) -> Vec<EngineInput> {
    vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: EngineInputKind::Prompt,
        input_id: InputId::from(util::uuid()),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::from("claude"),
        model: "claude-opus-5-6".into(),
        options: None,
    }
}

impl Fake {
    async fn start(plan: &str) -> Self {
        Self::start_with(plan, "1", None).await
    }

    async fn start_with(plan: &str, lifecycle: &str, subagents: Option<u32>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("prompts.jsonl");
        let mut options = ClaudeEngineOptions::default();
        options.launch.binary = dir.path().join("fake-claude");
        crate::test_script::write_script(&options.launch.binary, FAKE);
        for (name, value) in [
            ("CLAUDE_CONFIG_DIR", dir.path().display().to_string()),
            ("FAKE_PLAN", plan.to_owned()),
            ("FAKE_LIFECYCLE", lifecycle.to_owned()),
            ("FAKE_LOG", log.display().to_string()),
        ] {
            options.launch.env.push((name.to_owned(), value));
        }
        let mut spec = SessionSpec::new(
            ThreadId::from(format!("thr-empty-{}", util::uuid())),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: ProviderInstanceId::from("claude"),
                model_selection: selection(),
                runtime_mode: RuntimeMode::FullAccess,
                cwd: dir.path().display().to_string(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "goat-session-token-0123456789".into(),
            },
        );
        spec.native_subagent_limit = subagents;
        let (session, events, _) = ClaudeEngineFactory::new(options)
            .start_claude_session(spec)
            .await
            .unwrap();
        Self {
            session,
            events,
            log,
            _dir: dir,
        }
    }

    async fn send(&self, text: &str) -> String {
        let settings = TurnSettings::new(selection(), RuntimeMode::FullAccess);
        match self.session.start_turn(prompt(text), &settings).await {
            TurnStartResult::Accepted { turn_id } => turn_id,
            other => panic!("{other:?}"),
        }
    }

    async fn finished(&mut self) -> Seen {
        let (mut texts, mut notices, mut failures) = (Vec::new(), Vec::new(), Vec::new());
        loop {
            let event = tokio::time::timeout(Duration::from_secs(15), self.events.recv())
                .await
                .expect("the turn ends")
                .expect("events");
            match event {
                EngineEvent::ItemCompleted { item, .. } => match item.body {
                    TurnItemBody::AssistantMessage { text, .. } => texts.push(text),
                    TurnItemBody::SystemNotice { message, .. } => notices.push(message),
                    TurnItemBody::Error { failure, .. } => failures.push(failure),
                    _ => {}
                },
                EngineEvent::TurnFinished { outcome, .. } => {
                    return Seen {
                        outcome,
                        texts,
                        notices,
                        failures,
                    };
                }
                _ => {}
            }
        }
    }

    fn sent(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .map(|content| content.as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// Waits until the CLI has read `count` prompts.
    async fn read(&self, count: usize) {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while self.sent().len() < count {
            // discipline-allow: test-wall-clock upper bound of a readiness wait for the fake CLI
            assert!(std::time::Instant::now() < until, "{:?}", self.sent());
            // discipline-allow: test-fixed-sleep poll interval of that bounded readiness wait
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test]
async fn an_empty_reply_is_followed_up_in_the_same_turn() {
    for first in ["empty", "thinking", "blank"] {
        let mut fake = Fake::start(&format!("{first},answer")).await;
        fake.send("hello").await;
        let seen = fake.finished().await;
        assert_eq!(seen.outcome, TurnOutcome::Done, "{first}");
        assert_eq!(seen.texts, ["the answer"], "{first}");
        assert!(seen.notices.is_empty());
        assert_eq!(fake.sent(), ["hello", FOLLOW_UP], "{first}");
        fake.session.shutdown().await;
    }
}

#[tokio::test]
async fn follow_ups_stop_after_two_and_say_so() {
    let mut fake = Fake::start("empty,empty,empty,empty,empty").await;
    fake.send("hello").await;
    let seen = fake.finished().await;
    assert_eq!(seen.outcome, TurnOutcome::Done);
    assert!(seen.texts.is_empty());
    assert_eq!(seen.notices, [GAVE_UP]);
    assert_eq!(fake.sent(), ["hello", FOLLOW_UP, FOLLOW_UP]);
    // The next message starts with a fresh count.
    fake.send("again").await;
    assert_eq!(fake.finished().await.texts, ["the answer"]);
    assert_eq!(
        fake.sent(),
        ["hello", FOLLOW_UP, FOLLOW_UP, "again", FOLLOW_UP, FOLLOW_UP]
    );
    fake.session.shutdown().await;
}

/// A late echo of the first prompt still belongs to this turn.
#[tokio::test]
async fn a_result_that_echoes_the_first_prompt_ends_the_turn() {
    let mut fake = Fake::start("empty,late-echo,late-echo").await;
    fake.send("hello").await;
    assert_eq!(fake.finished().await.outcome, TurnOutcome::Done);
    fake.session.shutdown().await;
}

#[tokio::test]
async fn other_empty_results_are_left_alone() {
    for (step, text) in [
        ("tool", "hello"),
        ("blocked", "hello"),
        ("local", "hello"),
        ("structured", "hello"),
        ("empty", "/compact"),
        ("empty", "/home/me/notes.md"),
    ] {
        let mut fake = Fake::start(step).await;
        fake.send(text).await;
        let seen = fake.finished().await;
        assert_eq!(seen.outcome, TurnOutcome::Done, "{step} {text}");
        assert!(seen.notices.is_empty(), "{step} {text}");
        assert_eq!(fake.sent().len(), 1, "{step} {text}");
        fake.session.shutdown().await;
    }
}

/// Claude ends a refused turn as a success, so only the stop reason tells it from an answer.
#[tokio::test]
async fn a_refused_turn_fails_with_the_policy_failure() {
    for step in [
        "refusal",
        "refused-result",
        "refused-stream",
        "refused-after-retry",
    ] {
        let mut fake = Fake::start(step).await;
        fake.send("hello").await;
        let seen = fake.finished().await;
        let failure = goat2_engine_api::policy_refusal_failure(
            goat2_engine_api::policy_refusal_message("Claude"),
        );
        assert_eq!(
            seen.outcome,
            TurnOutcome::Failed {
                reason: failure.message.clone()
            },
            "{step}"
        );
        assert_eq!(seen.failures, [failure], "{step}");
        assert_eq!(fake.sent(), ["hello"], "{step}");
        // The session goes on.
        fake.send("again").await;
        assert_eq!(fake.finished().await.outcome, TurnOutcome::Done, "{step}");
        fake.session.shutdown().await;
    }
}

#[tokio::test]
async fn an_answer_after_a_refused_message_is_an_answer() {
    let mut fake = Fake::start("refused-then-answer").await;
    fake.send("hello").await;
    let seen = fake.finished().await;
    assert_eq!(seen.outcome, TurnOutcome::Done);
    assert_eq!(seen.texts, ["the answer"]);
    assert!(seen.failures.is_empty());
    fake.session.shutdown().await;
}

/// The fake never ends this turn: only the driver can.
#[tokio::test]
async fn a_loop_of_empty_thinking_ends_the_turn_and_the_process() {
    let mut fake = Fake::start("thinking-loop").await;
    fake.send("hello").await;
    let seen = fake.finished().await;
    let failure = goat2_engine_api::empty_thinking_failure("Claude");
    assert_eq!(
        seen.outcome,
        TurnOutcome::Failed {
            reason: failure.message.clone()
        }
    );
    assert_eq!(seen.failures, [failure]);
    let ended = async {
        while let Some(event) = fake.events.recv().await {
            if matches!(event, EngineEvent::Exited { .. }) {
                return;
            }
        }
        panic!("the process ends");
    };
    tokio::time::timeout(Duration::from_secs(15), ended)
        .await
        .expect("the process ends");
    fake.session.shutdown().await;
}

#[tokio::test]
async fn thinking_that_moves_on_is_not_a_loop() {
    let mut fake = Fake::start("thinking-moves-on").await;
    fake.send("hello").await;
    let seen = fake.finished().await;
    assert_eq!(seen.outcome, TurnOutcome::Done);
    assert!(seen.failures.is_empty());
    fake.session.shutdown().await;
}

#[tokio::test]
async fn a_background_wake_is_not_an_empty_reply() {
    let mut fake = Fake::start("wake").await;
    fake.send("hello").await;
    let seen = fake.finished().await;
    assert_eq!(seen.texts, ["the answer"]);
    assert_eq!(fake.sent(), ["hello"]);
    fake.session.shutdown().await;
}

/// A bot may be told to end without a message, and a CLI without lifecycle frames does not say which
/// prompt a result answers.
#[tokio::test]
async fn bots_and_old_clis_are_not_followed_up() {
    for (lifecycle, subagents) in [("1", Some(0)), ("0", None)] {
        let mut fake = Fake::start_with("empty", lifecycle, subagents).await;
        fake.send("hello").await;
        assert_eq!(fake.finished().await.outcome, TurnOutcome::Done);
        assert_eq!(fake.sent(), ["hello"]);
        fake.session.shutdown().await;
    }
}

/// The turn ends with its empty result instead of waiting for a follow-up that never runs.
#[tokio::test]
async fn a_follow_up_claude_does_not_run_ends_the_turn() {
    for verdict in ["cancelled", "never-started", "exit"] {
        let mut fake = Fake::start(&format!("empty,{verdict}")).await;
        fake.send("hello").await;
        assert_eq!(
            fake.finished().await.outcome,
            TurnOutcome::Done,
            "{verdict}"
        );
        assert_eq!(fake.sent().len(), 2, "{verdict}");
        fake.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_steer_outlives_a_follow_up_claude_drops() {
    for drop in ["drops-follow-up", "drops-after-start"] {
        let mut fake = Fake::start(&format!("empty,queued,{drop}")).await;
        let turn = fake.send("hello").await;
        fake.read(2).await;
        let steer = fake.session.steer(&turn, prompt("and this")).await;
        assert_eq!(steer, SteerResult::Accepted);
        let seen = fake.finished().await;
        assert_eq!(seen.outcome, TurnOutcome::Done, "{drop}");
        assert_eq!(seen.texts, ["the answer"], "{drop}");
        assert_eq!(fake.sent(), ["hello", FOLLOW_UP, "and this"]);
        fake.session.shutdown().await;
    }
}

#[tokio::test]
async fn a_stop_during_a_follow_up_ends_the_turn() {
    let mut fake = Fake::start("empty,hold").await;
    let turn = fake.send("hello").await;
    fake.read(2).await;
    fake.session.interrupt(&turn).await.unwrap();
    assert_eq!(fake.finished().await.outcome, TurnOutcome::Interrupted);
    assert_eq!(fake.sent().len(), 2);
    fake.session.shutdown().await;
}

#[tokio::test]
async fn a_refused_stop_is_not_followed_up() {
    let mut fake = Fake::start("refuse-stop").await;
    let turn = fake.send("hello").await;
    fake.read(1).await;
    assert!(fake.session.interrupt(&turn).await.is_err());
    fake.finished().await;
    assert_eq!(fake.sent(), ["hello"]);
    fake.session.shutdown().await;
}

#[tokio::test]
async fn a_steered_turn_is_not_followed_up() {
    let mut fake = Fake::start("steered,steered").await;
    let turn = fake.send("hello").await;
    fake.read(1).await;
    let steer = fake.session.steer(&turn, prompt("and this")).await;
    assert_eq!(steer, SteerResult::Accepted);
    assert_eq!(fake.finished().await.outcome, TurnOutcome::Done);
    assert_eq!(fake.sent(), ["hello", "and this"]);
    fake.session.shutdown().await;
}
