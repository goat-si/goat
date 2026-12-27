//! An answer held back for its files keeps its place in the log.

use super::stream_retry_recovery_tests::{
    assistant_completed_item, retry_fixture, start_turn_and_get_turn_id, wait_run_finished,
};
use super::*;
use crate::core::commands::ask;
use crate::engine::fake::FakeEngine;

/// A turn with one file waiting for its answer.
async fn turn_with_a_file(host: &Host, fake: &FakeEngine, id: &ThreadId) -> String {
    host.start(&[]).await.unwrap();
    let turn = start_turn_and_get_turn_id(host, fake, id, "make it").await;
    let run = host.runtime_of(id).unwrap().active_run.unwrap();
    let file = serde_json::from_value(serde_json::json!({
        "type": "file", "id": "att_1", "name": "report.docx",
        "mimeType": "application/octet-stream", "sizeBytes": 3,
    }))
    .unwrap();
    host.runtime_update(id, |rt| rt.reply_files.add(&run, vec![file]));
    turn
}

fn said(fake: &FakeEngine, id: &ThreadId, turn: &str, item: &str, text: &str) {
    assert!(fake.emit(
        id,
        EngineEvent::ItemCompleted {
            turn_id: turn.to_owned(),
            item: assistant_completed_item(id, turn, item, text),
            locator: None,
        },
    ));
}

/// What the log holds after the run started: the text of messages, the names of the rest, and the files.
async fn log(host: &Host, fake: &FakeEngine, id: &ThreadId, turn: &str) -> Vec<String> {
    assert!(fake.emit(
        id,
        EngineEvent::TurnFinished {
            turn_id: turn.to_owned(),
            outcome: TurnOutcome::Done,
        },
    ));
    wait_run_finished(host, id).await;
    let lines = host.inner.store.read_after(id, 0).unwrap();
    lines
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(input) => Some(format!("person: {}", input.text)),
            LogEvent::ItemCompleted(done) => Some(match done.item.body {
                TurnItemBody::AssistantMessage {
                    text, attachments, ..
                } => format!("{text} +{}", attachments.unwrap_or_default().len()),
                other => other.type_tag().to_owned(),
            }),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn work_without_a_start_event_stays_after_the_message_that_announced_it() {
    let (_dir, host, fake, id) = retry_fixture("reply-files-work");
    let turn = turn_with_a_file(&host, &fake, &id).await;
    said(&fake, &id, &turn, "note", "Now the changelog.");
    let mut work = assistant_completed_item(&id, &turn, "work", "");
    work.body = serde_json::from_value(serde_json::json!({
        "type": "reasoning", "text": "thinking", "streaming": false,
    }))
    .unwrap();
    assert!(fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: work,
            locator: None,
        },
    ));
    said(&fake, &id, &turn, "answer", "Both are done.");
    assert_eq!(
        log(&host, &fake, &id, &turn).await,
        [
            "person: make it",
            "Now the changelog. +0",
            "reasoning",
            "Both are done. +1"
        ]
    );
    host.shutdown().await;
}

/// ACP closes the plan of a turn after its answer.
#[tokio::test]
async fn a_plan_closed_after_the_answer_leaves_the_files_with_it() {
    let (_dir, host, fake, id) = retry_fixture("reply-files-plan");
    let turn = turn_with_a_file(&host, &fake, &id).await;
    said(&fake, &id, &turn, "answer", "The report is ready.");
    let mut plan = assistant_completed_item(&id, &turn, "plan", "");
    plan.body = serde_json::from_value(serde_json::json!({
        "type": "todo_list", "planId": "plan", "steps": [],
    }))
    .unwrap();
    assert!(fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: plan,
            locator: None,
        },
    ));
    let lines = log(&host, &fake, &id, &turn).await;
    assert!(
        lines.contains(&"The report is ready. +1".to_owned()),
        "{lines:?}"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn a_message_from_the_person_stays_after_the_answer_they_had_seen() {
    let (_dir, host, fake, id) = retry_fixture("reply-files-person");
    let turn = turn_with_a_file(&host, &fake, &id).await;
    said(&fake, &id, &turn, "answer", "The report is ready.");
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while host
            .runtime_of(&id)
            .is_none_or(|rt| rt.last_answer != "The report is ready.")
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the answer reached the actor");
    let input = NewInput {
        caller_run: None,
        from: InputSource::User,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        text: "Thanks, one more".into(),
        attachments: Vec::new(),
        context_records: Vec::new(),
        mode: Some(InputMode::Followup),
        client_request_id: "second".into(),
        kind: None,
        source: None,
        request_hash: None,
        target_boundary: None,
        model_override: None,
        quoted_message: None,
        trigger: None,
    };
    ask(&host, &id, |tx| Msg::Input(input, tx)).await.unwrap();
    assert_eq!(
        log(&host, &fake, &id, &turn).await,
        [
            "person: make it",
            "The report is ready. +0",
            "person: Thanks, one more",
            " +1"
        ]
    );
    host.shutdown().await;
}
