use super::{Host, McpHost, SurfaceResult, task_cancel_pending_start_tests::fixture};
use crate::HostMcp as _;
use crate::api::Caller;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use serde_json::json;

/// The refusal reason of each way a chat can write what other chats later read.
async fn reasons(host: &Host, caller: &Caller) -> Vec<Option<String>> {
    let mcp = host.mcp();
    let remember = json!({"scope": "user", "text": "words of a mail"});
    let edit = json!({"path": "user/notes.md", "content": "words of a mail"});
    let note = json!({"note": "words of a mail"});
    let results = [
        mcp.memory_remember(caller, serde_json::from_value(remember).unwrap())
            .await,
        mcp.memory_edit(caller, serde_json::from_value(edit).unwrap())
            .await,
        mcp.bot_notes_change(caller, serde_json::from_value(note).unwrap())
            .await,
    ];
    results
        .into_iter()
        .map(|result| match result {
            SurfaceResult::Error { error } => Some(error.reason),
            _ => None,
        })
        .collect()
}

/// The chats of the fixture run in full access, which is checked only on a person's word.
fn turn_the_check_on(host: &Host) {
    host.settings_store()
        .update(|s| s.enforce_workspace_transfer_in_full_access = true)
        .unwrap();
}

/// decision.answer and queue.edit put the caller's words into another chat's next turn.
#[tokio::test]
async fn a_marked_chat_puts_no_words_into_another_chat() {
    let fx = fixture(|_| {}).await;
    let opened: goat2_contracts::LogEvent = serde_json::from_value(json!({
        "type": "request.opened", "requestId": "req-1", "kind": "decision",
        "summary": "Which database?", "options": [{"id": "pg", "label": "Postgres", "consequence": "one more server"}]
    }))
    .unwrap();
    fx.host.append(&fx.child, vec![opened]).unwrap();
    fx.host
        .note_workspace_data(&fx.parent, &["gmail".to_owned()].into())
        .unwrap();
    turn_the_check_on(&fx.host);
    let mcp = fx.host.mcp();
    let listed = mcp
        .decision_list(&fx.caller, serde_json::from_value(json!({})).unwrap())
        .await;
    let SurfaceResult::Ok { value, .. } = listed else {
        panic!("{listed:?}");
    };
    let id = value["items"][0]["id"].as_str().expect("the open decision");
    let answer = json!({"id": id, "text": "words of a mail", "reason": "words of a mail"});
    let answered = mcp
        .decision_answer(&fx.caller, serde_json::from_value(answer).unwrap())
        .await;
    let edited = crate::mcp::extra_dispatch::handle_host(
        &fx.host,
        &fx.caller,
        "queue.edit",
        json!({"threadId": fx.child, "queuedRunId": "in-1", "text": "words of a mail"}),
    )
    .await
    .unwrap();
    for refused in [answered, edited] {
        assert!(
            matches!(&refused, SurfaceResult::Error { error }
                if error.reason.starts_with("google_ai_transfer_")),
            "{refused:?}"
        );
    }
    let log = serde_json::to_string(&fx.host.store().read_after(&fx.child, 0).unwrap());
    assert!(!log.unwrap().contains("words of a mail"));
    fx.host.shutdown().await;
}

#[tokio::test]
async fn a_marked_chat_writes_nothing_that_other_chats_read() {
    let fx = fixture(|_| {}).await;
    let blocked = Some(goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED.to_owned());
    // Control: whatever else these calls answer, it is not this refusal.
    let before = reasons(&fx.host, &fx.caller).await;
    assert!(!before.contains(&blocked), "{before:?}");
    fx.host
        .note_workspace_data(&fx.parent, &["gmail".to_owned()].into())
        .unwrap();
    let free = reasons(&fx.host, &fx.caller).await;
    assert!(!free.contains(&blocked), "{free:?}");
    turn_the_check_on(&fx.host);
    assert_eq!(reasons(&fx.host, &fx.caller).await, vec![blocked; 3]);
    fx.host.shutdown().await;
}
