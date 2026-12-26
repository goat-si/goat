//! Streaming and role reconciliation, interrupts across native descendants, and child policies
//! (`opencode-admission-lifecycle.test.ts`).

use goat2_engine_api::EngineEvent;
use serde_json::json;

use super::*;

impl Harness {
    async fn part(&self, id: &str, message: &str, kind: &str, text: &str) {
        let session = self.engine_ref();
        self.send("message.part.updated", json!({"sessionID": session, "time": 1, "part": {"id": id, "sessionID": session, "messageID": message, "type": kind, "text": text}})).await;
    }

    async fn delta(&self, part: &str, message: &str, delta: &str) {
        self.send("message.part.delta", json!({"sessionID": self.engine_ref(), "messageID": message, "partID": part, "field": "text", "delta": delta})).await;
    }

    async fn role(&self, id: &str, role: &str, completed: bool) {
        let session = self.engine_ref();
        let time = if completed {
            json!({"completed": 2})
        } else {
            json!({"created": 1})
        };
        self.send("message.updated", json!({"sessionID": session, "info": {"id": id, "sessionID": session, "role": role, "time": time}})).await;
    }

    fn history_part(&self, text: &str) -> serde_json::Value {
        json!([{"info": {"id": "assistant-early", "role": "assistant"}, "parts": [{"id": "part-early", "sessionID": self.engine_ref(), "messageID": "assistant-early", "type": "text", "text": text}]}])
    }

    /// An early `delta`, then the part's snapshot `text` and its assistant role, all while the
    /// turn's prompt is held; the turn is admitted afterwards. The turn id.
    async fn early_delta_turn(&self, delta: &str, text: &str) -> String {
        let gate = self.fake.hold_prompt();
        let starting = self.spawn_turn("hold");
        gate.reached().await;
        self.delta("part-early", "assistant-early", delta).await;
        self.part("part-early", "assistant-early", "text", text)
            .await;
        self.role("assistant-early", "assistant", false).await;
        gate.release();
        match starting.await.unwrap() {
            TurnStartResult::Accepted { turn_id } => turn_id,
            other => panic!("not admitted: {other:?}"),
        }
    }

    fn aborted(&self) -> Vec<String> {
        self.fake
            .calls_of("abort")
            .iter()
            .map(|args| args["sessionID"].as_str().unwrap_or("").to_owned())
            .collect()
    }
}

#[tokio::test]
async fn reasoning_streams_on_its_item_only_once_the_assistant_role_is_known() {
    let h = start().await;
    h.turn("hold").await;
    h.settle().await;
    h.part("r", "assistant", "reasoning", "Think").await;
    assert_eq!(h.sink.count(|event| matches!(event, Ev::Content { .. })), 0);
    h.role("assistant", "assistant", false).await;
    h.delta("r", "assistant", " more").await;
    h.role("assistant", "assistant", true).await;
    h.idle().await;
    h.sink.finished().await;
    let deltas: Vec<(String, ContentStreamKind, String)> = h
        .sink
        .events()
        .into_iter()
        .filter_map(|event| match event {
            Ev::Content {
                item, kind, text, ..
            } => Some((item, kind, text)),
            _ => None,
        })
        .collect();
    assert!(
        deltas
            .iter()
            .all(|(item, kind, _)| item == "r" && *kind == ContentStreamKind::ReasoningText)
    );
    assert_eq!(
        deltas
            .iter()
            .map(|(_, _, text)| text.as_str())
            .collect::<String>(),
        "Think more"
    );
    let last = h.sink.position(|event| matches!(event, Ev::Content { .. }));
    let completed = h.sink.position(|event| matches!(event, Ev::Item { item, .. } if item["id"] == "r" && item["type"] == "reasoning"));
    assert!(completed > last);
    assert_eq!(h.sink.items("reasoning")[0]["text"], "Think more");
    h.shutdown().await;
}

#[tokio::test]
async fn a_user_part_arriving_before_its_role_never_becomes_assistant_output() {
    let h = start().await;
    let gate = h.fake.hold_prompt();
    let starting = h.spawn_turn("hold");
    gate.reached().await;
    h.part("user-part", "user-message", "text", "private user input")
        .await;
    h.role("user-message", "user", false).await;
    gate.release();
    let TurnStartResult::Accepted { turn_id } = starting.await.unwrap() else {
        panic!("not admitted")
    };
    h.session.interrupt(&turn_id).await.unwrap();
    h.sink.finished().await;
    assert!(!format!("{:?}", h.sink.events()).contains("private user input"));
    h.shutdown().await;
}

#[tokio::test]
async fn an_assistant_part_is_recovered_from_history_or_fails_visibly() {
    for recover in [true, false] {
        let fake = Fake::start().await;
        let history = if recover {
            json!([{"info": {"id": "assistant-late", "role": "assistant"}}])
        } else {
            json!([])
        };
        fake.set_history(history);
        let h = start_with(&fake, params()).await;
        h.turn("hold").await;
        h.busy().await;
        h.part("late-part", "assistant-late", "text", "Recovered")
            .await;
        h.idle().await;
        let outcome = h.sink.finished().await;
        if recover {
            assert_eq!(outcome, TurnOutcome::Done);
        } else {
            assert_eq!(
                outcome,
                TurnOutcome::Failed {
                    reason: "OpenCode message role could not be determined".into()
                }
            );
        }
        let recovered = h
            .sink
            .items("assistant_message")
            .iter()
            .any(|item| item["text"] == "Recovered");
        assert_eq!(recovered, recover);
        h.settle().await;
        assert_eq!(h.sink.count(is_finished), 1);
        h.shutdown().await;
    }
}

#[tokio::test]
async fn a_text_delta_before_its_part_survives_until_the_role_is_known() {
    let fake = Fake::start().await;
    let h = start_with(&fake, params()).await;
    fake.set_history(h.history_part("Hello world"));
    let turn = h.early_delta_turn(" world", "Hello").await;
    h.session.interrupt(&turn).await.unwrap();
    h.sink.finished().await;
    assert_eq!(h.sink.text(), "Hello world");
    assert!(
        h.sink
            .items("assistant_message")
            .iter()
            .any(|item| item["text"] == "Hello world")
    );
    h.shutdown().await;
}

#[tokio::test]
async fn an_early_delta_inside_a_later_snapshot_is_not_duplicated() {
    let fake = Fake::start().await;
    let h = start_with(&fake, params()).await;
    fake.set_history(h.history_part("Hello world!"));
    let turn = h.early_delta_turn(" world", "Hello world!").await;
    h.session.interrupt(&turn).await.unwrap();
    h.sink.finished().await;
    assert_eq!(h.sink.text(), "Hello world!");
    assert!(
        h.sink
            .items("assistant_message")
            .iter()
            .any(|item| item["text"] == "Hello world!")
    );
    h.shutdown().await;
}

#[tokio::test]
async fn a_repeated_early_delta_is_recovered_from_native_history() {
    let fake = Fake::start().await;
    let h = start_with(&fake, params()).await;
    fake.set_history(h.history_part("cat dog cat"));
    h.early_delta_turn("cat", "cat dog ").await;
    h.busy().await;
    h.idle().await;
    assert_eq!(h.sink.finished().await, TurnOutcome::Done);
    assert_eq!(h.sink.text(), "cat dog cat");
    assert!(
        h.sink
            .items("assistant_message")
            .iter()
            .any(|item| item["text"] == "cat dog cat")
    );
    h.shutdown().await;
}

#[tokio::test]
async fn an_ambiguous_early_delta_fails_visibly_without_native_history() {
    let h = start().await;
    h.early_delta_turn("cat", "cat dog ").await;
    h.busy().await;
    h.idle().await;
    assert!(failed(&h.sink.finished().await));
    assert_eq!(h.sink.count(|event| matches!(event, Ev::Text { .. })), 0);
    assert!(h.sink.items("assistant_message").is_empty());
    h.shutdown().await;
}

#[tokio::test]
async fn shutdown_fails_a_turn_whose_text_cannot_be_reconciled() {
    let h = start().await;
    h.early_delta_turn("cat", "cat dog ").await;
    h.settle().await;
    h.shutdown().await;
    assert_eq!(
        h.sink.outcomes(),
        vec![TurnOutcome::Failed {
            reason: "OpenCode message could not be reconciled during shutdown".into()
        }]
    );
}

#[tokio::test]
async fn a_failed_history_reconciliation_waits_for_descendant_cleanup() {
    let h = start().await;
    h.fake.set_children(&h.engine_ref(), &["child-1"]);
    let history = h.fake.hold_history();
    let child = h.fake.hold_abort("child-1");
    let turn = h.early_delta_turn("cat", "cat dog ").await;
    h.busy().await;
    h.idle().await;
    history.reached().await;
    let stopping = h.spawn_interrupt(&turn);
    child.reached().await;
    history.fail();
    history.finished().await;
    h.settle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    child.release();
    stopping.await.unwrap().unwrap();
    assert_eq!(
        h.sink.finished().await,
        TurnOutcome::Failed {
            reason: "OpenCode message role could not be determined".into()
        }
    );
    h.shutdown().await;
}

#[tokio::test]
async fn interrupt_stops_native_descendants_before_reporting_completion() {
    let h = start().await;
    let session = h.engine_ref();
    h.fake.set_children(&session, &["child-1"]);
    h.fake.set_children("child-1", &["grandchild-1"]);
    let child = h.fake.hold_abort("child-1");
    let turn = h.turn("hold").await;
    h.settle().await;
    let stopping = h.spawn_interrupt(&turn);
    child.reached().await;
    h.idle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    child.release();
    stopping.await.unwrap().unwrap();
    assert_eq!(h.sink.finished().await, TurnOutcome::Interrupted);
    assert_eq!(h.aborted(), [session.as_str(), "child-1", "grandchild-1"]);
    h.shutdown().await;
}

#[tokio::test]
async fn a_descendant_abort_failure_fails_the_session_instead_of_claiming_interruption() {
    let h = start().await;
    h.fake.set_children(&h.engine_ref(), &["child-1"]);
    h.fake.fail_abort("child-1");
    let turn = h.turn("hold").await;
    let error = h.session.interrupt(&turn).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "engine transport failed: OpenCode interrupt failed"
    );
    let exits: Vec<Ev> = h
        .sink
        .events()
        .into_iter()
        .filter(|event| matches!(event, Ev::Exited { .. }))
        .collect();
    assert_eq!(
        exits,
        [Ev::Exited {
            reason: "OpenCode interrupt could not be confirmed".into()
        }]
    );
    assert_eq!(
        h.sink.outcomes(),
        vec![TurnOutcome::Failed {
            reason: "OpenCode interrupt could not be confirmed".into()
        }]
    );
    h.shutdown().await;
}

#[tokio::test]
async fn a_provider_failure_during_descendant_stop_stays_failed() {
    let h = start().await;
    h.fake.set_children(&h.engine_ref(), &["child-1"]);
    let child = h.fake.hold_abort("child-1");
    let turn = h.turn("hold").await;
    h.busy().await;
    let stopping = h.spawn_interrupt(&turn);
    child.reached().await;
    h.send("session.error", json!({"sessionID": h.engine_ref(), "error": {"name": "UnknownError", "data": {"message": "synthetic"}}})).await;
    h.idle().await;
    assert_eq!(h.sink.count(is_finished), 0);
    child.release();
    stopping.await.unwrap().unwrap();
    assert_eq!(
        h.sink.finished().await,
        TurnOutcome::Failed {
            reason: "OpenCode turn failed".into()
        }
    );
    h.shutdown().await;
}

#[tokio::test]
async fn native_children_keep_their_restrictions_under_the_parent_policy() {
    let fake = Fake::start().await;
    let h = start_with(
        &fake,
        StartParams {
            settings: settings_for("test/model", RuntimeMode::ApprovalRequired),
            ..params()
        },
    )
    .await;
    h.send("session.created", json!({"sessionID": "child-1", "info": {"id": "child-1", "parentID": h.engine_ref(), "permission": [{"permission": "bash", "pattern": "*", "action": "allow"}, {"permission": "edit", "pattern": "/private/*", "action": "deny"}]}})).await;
    let update = &fake.updates_of("child-1")[0];
    let rules = update["permission"].as_array().unwrap();
    assert!(
        rules
            .iter()
            .any(|rule| rule["permission"] == "read" && rule["action"] == "allow")
    );
    assert!(
        !rules
            .iter()
            .any(|rule| rule["permission"] == "bash" && rule["action"] == "allow")
    );
    assert_eq!(
        rules.last().unwrap(),
        &json!({"permission": "edit", "pattern": "/private/*", "action": "deny"})
    );
    assert_eq!(update["metadata"]["goatSubagentDeny"], false);
    // A second notice of the same child does not rewrite its policy.
    h.send("session.updated", json!({"sessionID": "child-1", "info": {"id": "child-1", "parentID": h.engine_ref(), "permission": []}})).await;
    assert_eq!(fake.updates_of("child-1").len(), 1);
    h.shutdown().await;
}

#[tokio::test]
async fn a_child_policy_that_cannot_be_read_breaks_the_session() {
    let h = start().await;
    h.send("session.created", json!({"sessionID": "child-1", "info": {"id": "child-1", "parentID": h.engine_ref(), "permission": [{"permission": "bash"}]}})).await;
    assert_eq!(
        h.sink.events(),
        vec![Ev::Exited {
            reason: "OpenCode could not apply the child session policy".into()
        }]
    );
    h.shutdown().await;
}

#[tokio::test]
async fn a_malformed_bus_event_ends_the_session() {
    let h = start().await;
    let turn = h.turn("hold").await;
    h.settle().await;
    // A bus event that is not an object with properties is a stream failure.
    h.fake.push("ignored", json!(null));
    h.sink
        .wait(|events| {
            events
                .iter()
                .any(|event| matches!(event, Ev::Exited { .. }))
        })
        .await;
    assert_eq!(
        h.sink.outcomes(),
        vec![TurnOutcome::Failed {
            reason: "OpenCode event stream failed".into()
        }]
    );
    assert!(matches!(
        h.session.steer(&turn, input("late")).await,
        SteerResult::Declined { .. }
    ));
    h.shutdown().await;
}

#[tokio::test]
async fn an_ended_event_stream_ends_the_session() {
    let h = start().await;
    h.turn("hold").await;
    h.settle().await;
    h.fake.end_events();
    h.sink
        .wait(|events| {
            events
                .iter()
                .any(|event| matches!(event, Ev::Exited { .. }))
        })
        .await;
    assert_eq!(
        h.sink.outcomes(),
        vec![TurnOutcome::Failed {
            reason: "OpenCode event stream ended".into()
        }]
    );
    assert_eq!(
        h.sink.events().last(),
        Some(&Ev::Exited {
            reason: "OpenCode event stream ended".into()
        })
    );
    h.shutdown().await;
}

/// Review R2 P1: OpenCode 1.x replays nothing after a dropped stream, so an approval or idle sent
/// in the gap would be lost. A stream that fails mid-turn breaks the session (the turn fails, the
/// host is told once) instead of reconnecting silently; the next start resumes and reconciles.
#[tokio::test]
async fn a_stream_that_fails_mid_turn_breaks_the_session() {
    let h = start().await;
    let turn = h.turn("hello").await;
    h.fake.fail_events();
    let outcome = h.sink.finished().await;
    assert_eq!(
        outcome,
        TurnOutcome::Failed {
            reason: "OpenCode event stream failed".into()
        },
        "turn {turn}"
    );
    h.sink
        .wait(|events| {
            events.iter().any(|event| {
                matches!(event, Ev::Exited { reason } if reason == "OpenCode event stream failed")
            })
        })
        .await;
    assert_eq!(
        h.fake.count("subscribe"),
        1,
        "subscribed once, no silent resubscription"
    );
    h.shutdown().await;
}

/// Review R1 P1-2: a session whose first event subscription fails is never handed out (a turn
/// accepted without a live stream could lose its terminal and approval events); the start fails,
/// creates no OpenCode session and leaves the server to the caller to close.
#[tokio::test]
async fn a_failed_first_event_subscription_fails_the_start() {
    let fake = Fake::start().await;
    fake.refuse_events();
    let Err((error, _sink, _server)) = try_start(&fake, params(), "", false).await else {
        panic!("the start must fail without a live event stream");
    };
    assert!(matches!(error, EngineError::StartFailed(_)), "{error:?}");
    assert_eq!(fake.count("create"), 0, "no OpenCode session was created");
}
/// The owned server of a [Live] session: it records how it was stopped.
struct LiveServer {
    url: String,
    stops: Mutex<Vec<&'static str>>,
}

#[async_trait]
impl Server for LiveServer {
    fn url(&self) -> &str {
        &self.url
    }
    fn password(&self) -> &str {
        ""
    }
    fn is_external(&self) -> bool {
        false
    }
    async fn exited(&self) {
        std::future::pending::<()>().await;
    }
    async fn close(&self) {
        self.stops.lock().unwrap().push("close");
    }
    fn force_close(&self) {
        self.stops.lock().unwrap().push("force_close");
    }
    fn running_program(&self) -> Option<goat2_engine_api::RunningProgram> {
        Some(goat2_engine_api::RunningProgram {
            path: "/opt/opencode".into(),
            version: Some("1.17.0".into()),
        })
    }
    fn program_status(&self) -> goat2_engine_api::ProgramStatus {
        goat2_engine_api::ProgramStatus::Current
    }
}

/// A session reporting through the core's real sink, so the events are the ones the host gets.
struct Live {
    fake: Fake,
    server: Arc<LiveServer>,
    session: Session,
    events: Mutex<tokio::sync::mpsc::UnboundedReceiver<EngineEvent>>,
}

impl Live {
    async fn start() -> Self {
        let fake = Fake::start().await;
        let (sink, events) = crate::sink::EventSink::new(ThreadId::new("live"), Default::default());
        let server = Arc::new(LiveServer {
            url: fake.url.clone(),
            stops: Mutex::default(),
        });
        let http = Http::new(&fake.url, Some("")).unwrap();
        let shared: Arc<dyn Server> = server.clone();
        let session = Session::create(shared, http, params(), sink).await.unwrap();
        Self {
            fake,
            server,
            session,
            events: Mutex::new(events),
        }
    }

    async fn routed(&self) {
        let mut routed = self.session.inner.routed.subscribe();
        let pushed = self.fake.pushed();
        tokio::time::timeout(WAIT, routed.wait_for(|count| *count >= pushed))
            .await
            .expect("events not routed")
            .expect("session gone");
    }

    /// Start a turn the prompt "hold" keeps open; its id.
    async fn turn(&self) -> String {
        let started = self.session.start_turn(input("hold"), settings()).await;
        let TurnStartResult::Accepted { turn_id } = started else {
            panic!("turn not accepted: {started:?}");
        };
        self.routed().await;
        turn_id
    }

    async fn tool(&self, id: &str, tool: &str, state: serde_json::Value) {
        let session = self.session.engine_ref();
        self.fake.push("message.part.updated", json!({"sessionID": session, "part": {"id": id, "sessionID": session, "messageID": "assistant", "type": "tool", "tool": tool, "callID": "call", "state": state}}));
        self.routed().await;
    }

    /// The item events so far, as (started, item).
    fn items(&self) -> Vec<(bool, goat2_contracts::TurnItem)> {
        let mut events = self.events.lock().unwrap();
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                EngineEvent::ItemStarted { item, .. } => Some((true, *item)),
                EngineEvent::ItemCompleted { item, .. } => Some((false, *item)),
                _ => None,
            })
            .collect()
    }
}

#[tokio::test]
async fn a_running_tool_is_shown_once_per_change_and_completes_in_its_place() {
    let live = Live::start().await;
    live.turn().await;
    let running = |output: &str| json!({"status": "running", "input": {"command": "sleep 9"}, "title": "Wait", "metadata": {"output": output}, "time": {"start": 1_767_225_600_000u64}});
    live.tool(
        "t1",
        "bash",
        json!({"status": "pending", "input": {}, "raw": ""}),
    )
    .await;
    assert!(live.items().is_empty(), "nothing to show before its input");
    live.tool("t1", "bash", running("")).await;
    live.tool(
        "t2",
        "grep",
        json!({"status": "running", "input": {"token": "abc"}, "time": {"start": 1}}),
    )
    .await;
    // Only its output grows, which a started item never carries.
    live.tool("t1", "bash", running("a")).await;
    live.tool("t1", "bash", running("ab")).await;
    live.tool(
        "ask",
        "question",
        json!({"status": "running", "input": {}, "time": {"start": 1}}),
    )
    .await;
    live.tool("t1", "bash", json!({"status": "completed", "input": {"command": "sleep 9"}, "output": "ab", "title": "Wait", "metadata": {"exit": 0}, "time": {"start": 1_767_225_600_000u64, "end": 1_767_225_609_000u64}}))
        .await;
    // A snapshot that arrives late never reopens the row.
    live.tool("t1", "bash", running("ab")).await;
    let items = live.items();
    let seen: Vec<(bool, &str, u32)> = items
        .iter()
        .map(|(started, item)| (*started, item.id.as_str(), item.ordinal))
        .collect();
    assert_eq!(seen, [(true, "t1", 0), (true, "t2", 1), (false, "t1", 0)]);
    let row = serde_json::to_value(&items[0].1).unwrap();
    assert_eq!(row["type"], "command_execution");
    assert_eq!(row["input"], "sleep 9");
    assert_eq!(row["title"], "Wait");
    assert_eq!(row["status"], "running");
    assert_eq!(row["startedAt"], "2026-01-01T00:00:00.000Z");
    assert_eq!(row["completedAt"], serde_json::Value::Null);
    assert!(row.get("output").is_none(), "{row}");
    assert_eq!(
        serde_json::to_value(&items[1].1).unwrap()["input"],
        json!(null)
    );
    live.session.shutdown().await;
}

#[tokio::test]
async fn a_background_task_stays_a_running_row_after_its_call_returned() {
    let live = Live::start().await;
    live.turn().await;
    live.tool("task", "task", json!({"status": "completed", "input": {"description": "Look", "prompt": "research"}, "output": "", "title": "Look", "metadata": {"sessionId": "child", "background": true}, "time": {"start": 1, "end": 2}}))
        .await;
    let items = live.items();
    assert_eq!(items.len(), 1, "{items:?}");
    assert!(items[0].0);
    let row = serde_json::to_value(&items[0].1).unwrap();
    assert_eq!(
        (&row["type"], &row["status"]),
        (&json!("subagent"), &json!("running"))
    );
    assert_eq!(
        (&row["subagentId"], &row["prompt"]),
        (&json!("task"), &json!("research"))
    );
    live.fake
        .push("session.idle", json!({"sessionID": "child"}));
    live.routed().await;
    let items = live.items();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!((items[0].0, items[0].1.ordinal), (false, 0));
    live.session.shutdown().await;
}

#[tokio::test]
async fn a_subagents_transcript_is_read_from_its_own_child_session_only() {
    let live = Live::start().await;
    live.turn().await;
    assert_eq!(
        live.session.read_subagent_detail("task").await.unwrap(),
        None
    );
    live.tool("task", "task", json!({"status": "running", "input": {"prompt": "research"}, "metadata": {"sessionId": "child"}, "time": {"start": 1}}))
        .await;
    live.tool("t1", "bash", json!({"status": "running", "input": {"command": "x"}, "metadata": {"sessionId": "foreign"}, "time": {"start": 1}}))
        .await;
    live.fake.set_history(json!([
        {"info": {"id": "m1", "role": "user", "time": {"created": 1_767_225_600_000u64}}, "parts": [{"type": "text", "text": "research"}, {"type": "text", "text": "internal", "synthetic": true}]},
        {"info": {"id": "m2", "role": "assistant", "modelID": "small", "finish": "tool-calls", "time": {"created": 1_767_225_601_000u64, "completed": 1_767_225_603_000u64}}, "parts": [
            {"type": "reasoning", "text": "hidden thoughts"},
            {"type": "text", "text": "looking"},
            {"type": "tool", "tool": "bash", "state": {"status": "completed", "input": {"command": "cat argument"}, "output": "a file", "time": {"start": 1_767_225_601_000u64, "end": 1_767_225_602_000u64}}},
            {"type": "tool", "tool": "read", "state": {"status": "error", "input": {}, "error": "missing", "time": {"start": 1, "end": 1_767_225_603_000u64}}},
            {"type": "tool", "tool": "gmail_goat_search", "state": {"status": "completed", "input": {}, "output": "private mail", "time": {"start": 1, "end": 1_767_225_603_000u64}}}
        ]},
        {"info": {"id": "m3", "role": "assistant", "modelID": "small", "finish": "stop", "time": {"created": 1_767_225_604_000u64, "completed": 1_767_225_605_000u64}}, "parts": [{"type": "text", "text": "the answer"}]}
    ]));
    let detail = live
        .session
        .read_subagent_detail("task")
        .await
        .unwrap()
        .expect("a transcript");
    let steps = serde_json::to_value(&detail.activity).unwrap()["steps"].clone();
    assert_eq!(
        steps,
        json!([
            {"kind": "input", "at": "2026-01-01T00:00:00.000Z", "text": "research"},
            {"kind": "model", "at": "2026-01-01T00:00:01.000Z", "model": "small", "text": "looking", "tools": ["bash", "read", "gmail_goat_search"]},
            {"kind": "tool_output", "at": "2026-01-01T00:00:02.000Z", "text": "a file", "tools": ["bash"]},
            {"kind": "tool_output", "at": "2026-01-01T00:00:03.000Z", "text": "missing", "tools": ["read"], "error": true},
            {"kind": "tool_output", "at": "2026-01-01T00:00:03.000Z", "tools": ["gmail_goat_search"]},
            {"kind": "model", "at": "2026-01-01T00:00:04.000Z", "model": "small", "text": "the answer"}
        ])
    );
    assert_eq!(detail.result.as_deref(), Some("the answer"));
    assert_eq!(detail.model.as_deref(), Some("small"));
    assert_eq!(detail.duration_ms, Some(5000));
    // Only a task's own item names a child; another tool's metadata does not.
    let reads = live.fake.count("messages");
    assert_eq!(live.session.read_subagent_detail("t1").await.unwrap(), None);
    assert_eq!(
        live.session.read_subagent_detail("child").await.unwrap(),
        None
    );
    assert_eq!(live.fake.count("messages"), reads);
    // Still working: what it said so far is no result.
    live.fake.set_history(json!([{"info": {"id": "m2", "role": "assistant", "time": {"created": 1}}, "parts": [{"type": "text", "text": "partial"}]}]));
    let detail = live.session.read_subagent_detail("task").await.unwrap();
    assert_eq!(detail.expect("a transcript").result, None);
    live.session.shutdown().await;
}

#[tokio::test]
async fn a_forced_shutdown_ends_the_turn_and_kills_the_server() {
    let live = Live::start().await;
    let turn = live.turn().await;
    assert_eq!(
        live.session.running_program().map(|program| program.path),
        Some("/opt/opencode".into())
    );
    assert_eq!(
        live.session.program_status(),
        goat2_engine_api::ProgramStatus::Current
    );
    live.session.force_shutdown().await;
    assert!(live.server.stops.lock().unwrap().contains(&"force_close"));
    let finished: Vec<EngineEvent> = {
        let mut events = live.events.lock().unwrap();
        std::iter::from_fn(|| events.try_recv().ok())
            .filter(|event| matches!(event, EngineEvent::TurnFinished { .. }))
            .collect()
    };
    assert_eq!(finished.len(), 1, "{finished:?}");
    assert!(
        matches!(&finished[0], EngineEvent::TurnFinished { turn_id, outcome: TurnOutcome::Interrupted } if *turn_id == turn)
    );
}
