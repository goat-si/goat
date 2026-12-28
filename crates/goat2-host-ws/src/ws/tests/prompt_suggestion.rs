//! `prompt_suggestion` over the client socket: after the replay, on a change, and after dropped frames.

use super::*;
use goat2_contracts::PromptSuggestion;

fn publish(host: &Fake, text: Option<&str>) {
    let suggestion = text.map(|text| PromptSuggestion {
        text: text.into(),
        source_run_id: "r1".into(),
        generated_at: "2026-12-28T00:00:00Z".into(),
    });
    host.suggestion.lock().unwrap().clone_from(&suggestion);
    let _ = host
        .lines
        .send(ThreadLive::PromptSuggestion(suggestion.map(Box::new)));
}

async fn next(ws: &mut Socket) -> Value {
    let frame = read_until(ws, |frame| frame["type"] == "prompt_suggestion").await;
    frame["suggestion"]["text"].clone()
}

#[tokio::test]
async fn a_client_that_missed_the_withdrawal_is_told_after_the_resume() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    subscribe_to_snapshot(&mut ws).await;
    publish(&host, Some("Run the tests"));
    assert_eq!(next(&mut ws).await, "Run the tests");
    // The frame that withdraws it is lost with a lagged feed. The sends do not yield, so the feed cannot read
    // between them.
    publish(&host, None);
    for _ in 0..300 {
        let item_id = goat2_contracts::ItemId::new("none");
        host.lines.send(ThreadLive::TextDone { item_id }).unwrap();
    }
    assert_eq!(next(&mut ws).await, Value::Null);
}

#[tokio::test]
async fn a_client_that_reconnects_after_its_cursor_is_told_and_a_fresh_one_gets_no_frame() {
    let (_dir, host, url) = setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"fresh","threadId":"t"}),
    )
    .await;
    let caught = read_until(&mut ws, |frame| {
        assert_ne!(frame["type"], "prompt_suggestion", "{frame}");
        frame["type"] == "thread_caught_up"
    })
    .await;
    // The first suggestion frame the fresh view gets is a real one.
    publish(&host, Some("Run the tests"));
    assert_eq!(next(&mut ws).await, "Run the tests");
    drop(ws);
    publish(&host, None);
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"again","threadId":"t","after":caught["cursor"]}),
    )
    .await;
    assert_eq!(next(&mut ws).await, Value::Null);
}
