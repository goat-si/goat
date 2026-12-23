//! Content read through a Google Workspace connector stays out of long-term memory: the answer that
//! repeats it is never extracted, in that run or any later one, while the person's own words still
//! are. An ordinary answer is extracted as before.

use super::*;
use goat2_contracts::{ItemId, TurnItemBody};
use goat2_host::engine::{EngineEvent, fake::assistant_item};
use goat2_host::mcp::circuit_breaker::{CircuitBreakerConfig, McpCircuitBreaker};

const CALENDAR: &str = "mcp__google-calendar__list_events";

/// Everything long-term memory holds on disk.
fn memory(dir: &std::path::Path) -> String {
    let mut text = String::new();
    let mut open = vec![dir.join("memory")];
    while let Some(folder) = open.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                open.push(path);
            } else if path.extension().is_some_and(|ext| ext == "md") {
                text.push_str(&std::fs::read_to_string(path).unwrap_or_default());
            }
        }
    }
    text
}

/// Emits a finished call of tool on the running turn and waits until it is stored.
async fn use_tool(t: &T, id: &ThreadId, tool: &str) {
    let turn = t.fake.active_turn(id).unwrap();
    let mut item = assistant_item(id, &ItemId::new(format!("tool-{tool}")), &turn, "x");
    item.body = TurnItemBody::DynamicTool {
        tool_name: Some(tool.into()),
        input: serde_json::json!({}),
        output: Some(serde_json::json!({"summary": "Falcon review"})),
        output_omitted: None,
        tool_summary: None,
        output_meta: None,
    };
    let stored = count(t, id, "item.completed");
    assert!(t.fake.emit(
        id,
        EngineEvent::ItemCompleted {
            turn_id: turn,
            item: Box::new(item),
            locator: None,
        },
    ));
    eventually("tool item stored", || {
        count(t, id, "item.completed") > stored
    })
    .await;
}

/// Ends the running turn and waits for what the person said in it to be in memory. The digest is
/// written in one piece, so an extracted answer would be there too.
async fn finish(t: &T, dir: &std::path::Path, id: &ThreadId, answer: &str, said: &str) {
    assert!(t.fake.finish_turn(id, answer));
    eventually("the person's words are in memory", || {
        memory(dir).contains(said)
    })
    .await;
}

async fn follow_up(t: &T, id: &ThreadId, key: &str, text: &str) {
    eventually("idle", || !running(t, id)).await;
    send(t, id, key, text, InputMode::Followup).await;
    eventually("running again", || running(t, id)).await;
}

/// One `goat_call` by a running thread through the whole MCP router.
async fn goat_call(t: &T, id: &ThreadId, path: &str, args: serde_json::Value) -> SurfaceResult {
    let _ = caller(t, id).await;
    let token = (t.fake.calls().into_iter().rev())
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        })
        .expect("engine started");
    let grant = t.host.mcp().grant(&token).expect("token valid");
    let surface = goat2_host_mcp_dispatch::McpSurface(t.host.clone());
    let service = goat2_host::mcp::Service::for_test(Arc::new(surface));
    let breaker = McpCircuitBreaker::new(CircuitBreakerConfig::default()).unwrap();
    let call = serde_json::json!({"path": path, "args": args});
    service.call(&breaker, grant, "surface.call", call).await
}

fn marked(t: &T, id: &ThreadId) -> bool {
    let connectors = t.host.mcp_state().connectors().expect("connectors open");
    connectors.has_private_output(id.as_str())
}

/// Starts an ordinary thread, lets it make one call, ends it, and says whether it is marked.
async fn marked_by(t: &T, key: &str, path: &str, args: serde_json::Value) -> bool {
    let id = start_user_thread(t, key, Some("go")).await;
    eventually("running", || running(t, &id)).await;
    assert!(!marked(t, &id));
    let result = goat_call(t, &id, path, args).await;
    assert!(
        matches!(result, SurfaceResult::Ok { .. }),
        "{path}: {result:?}"
    );
    let marked = marked(t, &id);
    t.fake.finish_turn(&id, "ok");
    eventually("idle", || count(t, &id, "run.finished") == 1).await;
    marked
}

#[tokio::test]
async fn a_connector_is_known_by_the_name_engines_see() {
    let t = setup(manual()).await;
    // Engines see a connector as `<settings name>_goat`.
    let preset = start_user_thread(&t, "preset", Some("go")).await;
    eventually("preset running", || running(&t, &preset)).await;
    use_tool(&t, &preset, "gmail_goat.search_messages").await;
    assert!(marked(&t, &preset));

    // A name the person chose says nothing about Google, so its address decides.
    let renamed = start_user_thread(&t, "renamed", Some("go")).await;
    eventually("renamed running", || running(&t, &renamed)).await;
    let http = |url: &str| goat2_contracts::McpServerConfig::Http {
        enabled: true,
        url: url.into(),
        headers: Default::default(),
    };
    t.host
        .settings_store()
        .update(|s| {
            let google = http("https://calendarmcp.googleapis.com/mcp/v1");
            s.mcp_servers.insert("work".into(), google);
            let other = http("https://mcp.example.com/mcp");
            s.mcp_servers.insert("wiki".into(), other);
        })
        .unwrap();
    use_tool(&t, &renamed, "wiki_goat.search").await;
    assert!(!marked(&t, &renamed));
    use_tool(&t, &renamed, "mcp__work_goat__list_events").await;
    assert!(marked(&t, &renamed));

    // OpenCode spells MCP tools as `<server>_<tool>` (e.g. `work_goat_list_events` or `work_list_events`).
    let opencode_goat = start_user_thread(&t, "opencode-goat", Some("go")).await;
    eventually("opencode_goat running", || running(&t, &opencode_goat)).await;
    use_tool(&t, &opencode_goat, "wiki_goat_search").await;
    use_tool(&t, &opencode_goat, "worker_list_events").await;
    assert!(!marked(&t, &opencode_goat));
    use_tool(&t, &opencode_goat, "work_goat_list_events").await;
    assert!(marked(&t, &opencode_goat));

    let opencode_plain = start_user_thread(&t, "opencode-plain", Some("go")).await;
    eventually("opencode_plain running", || running(&t, &opencode_plain)).await;
    use_tool(&t, &opencode_plain, "work_list_events").await;
    assert!(marked(&t, &opencode_plain));
}

#[tokio::test]
async fn content_moved_between_threads_moves_the_mark() {
    let t = setup(manual()).await;
    let list = serde_json::json!({"allProjects": true});
    assert!(!marked_by(&t, "before", "thread.list", list.clone()).await);

    let source = start_user_thread(&t, "source", Some("go")).await;
    eventually("source running", || running(&t, &source)).await;
    use_tool(&t, &source, CALENDAR).await;
    assert!(marked(&t, &source));

    let named = serde_json::json!({"threadId": source});
    assert!(marked_by(&t, "status", "thread.status", named.clone()).await);
    assert!(marked_by(&t, "read", "thread.read", named).await);
    assert!(marked_by(&t, "list", "thread.list", list).await);
    let short_wait = serde_json::json!({"threadId": source, "timeoutMs": 50});
    assert!(marked_by(&t, "wait", "thread.wait", short_wait).await);
    // A list of bots names threads and shows none of their content.
    assert!(!marked_by(&t, "bots", "bot.list", serde_json::json!({})).await);

    // The replies resource is read outside the tool dispatcher.
    let reader = start_user_thread(&t, "resource", Some("go")).await;
    eventually("reader running", || running(&t, &reader)).await;
    let me = caller(&t, &reader).await;
    let read = t.host.mcp().thread_replies_read(&me, source.clone()).await;
    assert!(matches!(read, SurfaceResult::Ok { .. }), "{read:?}");
    assert!(marked(&t, &reader));

    // A wait that moved to the background delivers its result later, as a wake.
    let waiter = start_user_thread(&t, "waiter", Some("go")).await;
    eventually("waiter running", || running(&t, &waiter)).await;
    let answer = serde_json::json!({"latestAnswer": "Falcon review"});
    t.host.wake_wait_completion(&waiter, &source, answer).await;
    assert!(marked(&t, &waiter));
    t.fake.finish_turn(&reader, "ok");
    t.fake.finish_turn(&waiter, "ok");

    // A message carries it to the thread that gets it, and a refused one marks nothing.
    let target = start_user_thread(&t, "target", Some("go")).await;
    eventually("target running", || running(&t, &target)).await;
    let message = |to: &ThreadId, key: &str| serde_json::json!({"threadId": to, "text": "about the review", "clientRequestId": key});
    let sent = goat_call(&t, &source, "thread.send", message(&target, "s-1")).await;
    assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
    assert!(marked(&t, &target));
    let unknown = ThreadId::new("thr_unknown");
    let refused = goat_call(&t, &source, "thread.send", message(&unknown, "s-2")).await;
    assert!(!matches!(refused, SurfaceResult::Ok { .. }), "{refused:?}");
    assert!(!marked(&t, &unknown));
}

#[tokio::test]
async fn an_answer_that_repeats_calendar_content_is_never_extracted() {
    let keep = tempfile::tempdir().unwrap();
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 1).await;

    let plain = start_user_thread(&t, "plain", Some("Always use metric units.")).await;
    eventually("running", || running(&t, &plain)).await;
    use_tool(&t, &plain, "mcp__notion__search").await;
    let answer = "We decided to use Rust for ORDINARY_ANSWER.";
    finish(&t, keep.path(), &plain, answer, "metric units").await;
    assert!(
        memory(keep.path()).contains("ORDINARY_ANSWER"),
        "an ordinary answer is still extracted"
    );

    let private = start_user_thread(&t, "private", Some("Always use short summaries.")).await;
    eventually("running", || running(&t, &private)).await;
    use_tool(&t, &private, CALENDAR).await;
    let answer = "We decided to move the Falcon review: EVENT_CANARY.";
    finish(&t, keep.path(), &private, answer, "short summaries").await;

    // A later run calls no tool, but its context still holds the events.
    follow_up(&t, &private, "again", "Always use bullet points.").await;
    finish(&t, keep.path(), &private, answer, "bullet points").await;
    assert!(!memory(keep.path()).contains("EVENT_CANARY"));
}

#[test]
fn the_mark_holds_after_a_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), move |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "private", None).await;
            send(&t, &id, "first", "What is on today?", InputMode::Followup).await;
            eventually("running", || running(&t, &id)).await;
            use_tool(&t, &id, CALENDAR).await;
            t.fake.finish_turn(&id, "One event.");
            eventually("idle", || count(&t, &id, "run.finished") == 1).await;
            id
        })
    });
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(async move {
            let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
            follow_up(&t, &id, "again", "Always use bullet points.").await;
            let answer = "We decided to move the Falcon review: EVENT_CANARY.";
            finish(&t, &path, &id, answer, "bullet points").await;
            assert!(!memory(&path).contains("EVENT_CANARY"));
        });
}

#[tokio::test]
async fn content_a_child_or_a_read_brought_in_counts_too() {
    let keep = tempfile::tempdir().unwrap();
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 1).await;
    let answer = "We decided to move the Falcon review: EVENT_CANARY.";

    let parent = start_user_thread(&t, "parent", Some("Always use short summaries.")).await;
    eventually("parent running", || running(&t, &parent)).await;
    let me = caller(&t, &parent).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "read the calendar".into(),
                ..thread_start_input("")
            },
        )
        .await;
    let child = child_id(&started);
    eventually("child running", || running(&t, &child)).await;
    use_tool(&t, &child, CALENDAR).await;
    finish(&t, keep.path(), &parent, answer, "short summaries").await;
    assert!(!memory(keep.path()).contains("EVENT_CANARY"));

    let reader = start_user_thread(&t, "reader", Some("Always use bullet points.")).await;
    eventually("reader running", || running(&t, &reader)).await;
    let me = caller(&t, &reader).await;
    let args = serde_json::from_value(serde_json::json!({"threadId": child})).unwrap();
    let read = t.host.mcp().thread_read(&me, args).await;
    assert!(matches!(read, SurfaceResult::Ok { .. }), "{read:?}");
    finish(&t, keep.path(), &reader, answer, "bullet points").await;
    assert!(!memory(keep.path()).contains("EVENT_CANARY"));
}

#[tokio::test]
async fn child_and_side_chat_first_turn_thread_send_carries_mark_to_recipient() {
    let keep = tempfile::tempdir().unwrap();
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 1).await;

    // Parent reads private Google Workspace output.
    let parent = start_user_thread(&t, "parent", Some("Check calendar.")).await;
    eventually("parent running", || running(&t, &parent)).await;
    use_tool(&t, &parent, CALENDAR).await;
    assert!(marked(&t, &parent));

    // (1) Child thread started by marked parent sends to an unrelated thread during its first turn
    //     (before the child has finished and settled its own mark).
    let me = caller(&t, &parent).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "summarize for ops".into(),
                ..thread_start_input("")
            },
        )
        .await;
    let child = child_id(&started);
    eventually("child running", || running(&t, &child)).await;

    let recipient_child =
        start_user_thread(&t, "rec-child", Some("Always use metric units.")).await;
    eventually("recipient_child running", || running(&t, &recipient_child)).await;
    t.fake.finish_turn(&recipient_child, "Initial reply.");
    eventually("recipient_child idle", || !running(&t, &recipient_child)).await;

    let sent = goat_call(
        &t,
        &child,
        "thread.send",
        serde_json::json!({
            "threadId": recipient_child,
            "text": "Passing along Falcon review details",
            "clientRequestId": "child-send-1",
        }),
    )
    .await;
    assert!(matches!(sent, SurfaceResult::Ok { .. }), "{sent:?}");
    assert!(marked(&t, &child), "child sender must be marked on send");
    assert!(
        marked(&t, &recipient_child),
        "recipient of child's first-turn send must be marked"
    );

    eventually("recipient_child running again", || {
        running(&t, &recipient_child)
    })
    .await;
    t.fake
        .finish_turn(&recipient_child, "We decided on EVENT_CANARY_CHILD.");
    eventually("recipient_child done", || {
        count(&t, &recipient_child, "run.finished") == 2
    })
    .await;
    follow_up(
        &t,
        &recipient_child,
        "rec-child-2",
        "Always use short bullet points.",
    )
    .await;
    finish(
        &t,
        keep.path(),
        &recipient_child,
        "We decided on EVENT_CANARY_CHILD.",
        "short bullet points",
    )
    .await;
    assert!(
        !memory(keep.path()).contains("EVENT_CANARY_CHILD"),
        "child first-turn thread.send must not leak EVENT_CANARY_CHILD to episodic memory"
    );

    // (2) Side chat of marked parent sends to an unrelated thread during its first turn.
    let side_reply = t
        .host
        .command(
            serde_json::from_value(serde_json::json!({
                "type": "start_thread",
                "reqId": "side-1",
                "clientRequestId": "side-1",
                "kind": "user",
                "sideChatOf": parent,
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let side = side_reply.thread_id.unwrap();
    send(
        &t,
        &side,
        "side-in-1",
        "Forward to ops",
        InputMode::Followup,
    )
    .await;
    eventually("side running", || running(&t, &side)).await;

    let recipient_side = start_user_thread(&t, "rec-side", Some("Always use ISO dates.")).await;
    eventually("recipient_side running", || running(&t, &recipient_side)).await;
    t.fake.finish_turn(&recipient_side, "Initial reply.");
    eventually("recipient_side idle", || !running(&t, &recipient_side)).await;

    let sent_side = goat_call(
        &t,
        &side,
        "thread.send",
        serde_json::json!({
            "threadId": recipient_side,
            "text": "Side chat forwarding Falcon review",
            "clientRequestId": "side-send-1",
        }),
    )
    .await;
    assert!(
        matches!(sent_side, SurfaceResult::Ok { .. }),
        "{sent_side:?}"
    );
    assert!(marked(&t, &side), "side chat sender must be marked on send");
    assert!(
        marked(&t, &recipient_side),
        "recipient of side chat's first-turn send must be marked"
    );

    eventually("recipient_side running again", || {
        running(&t, &recipient_side)
    })
    .await;
    t.fake
        .finish_turn(&recipient_side, "We decided on EVENT_CANARY_SIDE.");
    eventually("recipient_side done", || {
        count(&t, &recipient_side, "run.finished") == 2
    })
    .await;
    follow_up(
        &t,
        &recipient_side,
        "rec-side-2",
        "Always use concise tables.",
    )
    .await;
    finish(
        &t,
        keep.path(),
        &recipient_side,
        "We decided on EVENT_CANARY_SIDE.",
        "concise tables",
    )
    .await;
    assert!(
        !memory(keep.path()).contains("EVENT_CANARY_SIDE"),
        "side chat first-turn thread.send must not leak EVENT_CANARY_SIDE to episodic memory"
    );
}

#[tokio::test]
async fn transient_unreadable_mark_file_skips_memory_without_polluting_clean_threads() {
    let keep = tempfile::tempdir().unwrap();
    let mark_path = keep.path().join("connector-private-output-threads.log");
    // Simulate a transient unreadable mark file (directory in its place).
    std::fs::create_dir(&mark_path).unwrap();
    let t = open_at(keep.path(), None, FakeEngine::new(manual()), 1).await;

    let plain = start_user_thread(&t, "plain-transient", Some("Always use SI units.")).await;
    eventually("plain running", || running(&t, &plain)).await;
    finish(
        &t,
        keep.path(),
        &plain,
        "We decided on DURING_UNREADABLE.",
        "SI units",
    )
    .await;
    assert!(
        !memory(keep.path()).contains("DURING_UNREADABLE"),
        "unreadable mark file must fail closed and skip automatic answer extraction"
    );

    // Recover the mark file (remove blocking directory).
    std::fs::remove_dir(&mark_path).unwrap();
    assert!(
        !marked(&t, &plain),
        "transient read failure must not permanently mark an ordinary thread"
    );

    // Subsequent ordinary turn after recovery extracts normally again.
    follow_up(
        &t,
        &plain,
        "plain-after-recovery",
        "Always use plain headings.",
    )
    .await;
    finish(
        &t,
        keep.path(),
        &plain,
        "We decided on AFTER_RECOVERY.",
        "plain headings",
    )
    .await;
    assert!(
        memory(keep.path()).contains("AFTER_RECOVERY"),
        "after mark file recovery, ordinary threads must resume normal memory extraction"
    );
}
