//! Content read through a Google Workspace connector stays out of long-term memory: the answer that
//! repeats it is never extracted, in that run or any later one, while the person's own words still
//! are. An ordinary answer is extracted as before.

use super::*;
use goat2_contracts::{ItemId, TurnItemBody};
use goat2_host::engine::{EngineEvent, fake::assistant_item};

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
    let mut item = assistant_item(id, &ItemId::new("tool-1"), &turn, "x");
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
