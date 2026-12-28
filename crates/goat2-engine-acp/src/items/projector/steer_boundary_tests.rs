//! A steer that arrives while the agent is still writing (live QA #3): the reply in flight stays one
//! item until its model step ends, and the answer to the steer is an item of its own.

use std::collections::HashSet;
use std::sync::Arc;

use goat2_contracts::{AssistantMessagePhase, ItemId, ThreadId, TurnItemBody, TurnItemStatus};
use goat2_engine_api::EngineEvent;
use serde_json::{Value, json};

use super::TurnProjector;
use crate::agents::antigravity::Antigravity;

const FINAL: Option<AssistantMessagePhase> = Some(AssistantMessagePhase::FinalAnswer);

fn plain_projector() -> TurnProjector {
    TurnProjector::new(
        ThreadId::new("thread-1"),
        "antigravity",
        "sess-1",
        "turn-1",
        0,
    )
}

fn antigravity_projector() -> TurnProjector {
    plain_projector().with_flavor(Arc::new(Antigravity::default()), vec![])
}

fn text(text: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}})
}

fn named_text(message_id: &str, text: &str) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "messageId": message_id,
        "content": {"type": "text", "text": text}})
}

fn thought(text: &str) -> Value {
    json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": text}})
}

fn tool(id: &str, status: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": "Read", "kind": "read",
        "status": status})
}

/// A steer is written to the agent (or a superseded prompt ends cleanly).
fn boundary(projector: &mut TurnProjector, out: &mut Vec<EngineEvent>) {
    projector.close_segments_for_prompt_boundary(&HashSet::new(), out);
}

/// The model step ends, as the engine projects it in a steered turn.
fn step_end(projector: &mut TurnProjector, out: &mut Vec<EngineEvent>) {
    projector.apply(
        &json!({"sessionUpdate": "usage_update", "used": 1200, "size": 1_000_000}),
        out,
    );
    projector.close_reply_at_step_end(&HashSet::new(), out);
}

fn replies(out: &[EngineEvent]) -> Vec<(String, Option<AssistantMessagePhase>)> {
    out.iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. } => {
                    Some((text.clone(), phase.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn thoughts(out: &[EngineEvent]) -> Vec<String> {
    out.iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::Reasoning { text, .. } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn live_items(out: &[EngineEvent]) -> HashSet<ItemId> {
    out.iter()
        .filter_map(|event| match event {
            EngineEvent::TextDelta { item_id, .. } => Some(item_id.clone()),
            _ => None,
        })
        .collect()
}

/// A reply cut by a steer at `before` and continued with `after` in the same model step.
fn steered_reply(before: &str, after: &str) -> Vec<EngineEvent> {
    let mut projector = antigravity_projector();
    let mut out = Vec::new();
    projector.apply(&text(before), &mut out);
    boundary(&mut projector, &mut out);
    projector.apply(&text(after), &mut out);
    step_end(&mut projector, &mut out);
    projector.apply(&text("Answer to the steer."), &mut out);
    projector.finish(TurnItemStatus::Completed, &mut out);
    out
}

#[test]
fn a_steer_never_cuts_a_korean_numbered_list_inside_a_word_or_a_sentence() {
    // The two cuts reproduced live: "연속 / 된 번호" and "각 항목 / 이 정확히".
    for (before, after) in [
        (
            "1. 첫 항목입니다.\n2. 연속",
            "된 번호를 확인합니다.\n3. 셋째 항목입니다.",
        ),
        (
            "1. 첫 항목입니다.\n2. 각 항목",
            "이 정확히 한 줄입니다.\n3. 셋째 항목입니다.",
        ),
    ] {
        let out = steered_reply(before, after);
        assert_eq!(
            replies(&out),
            vec![
                (format!("{before}{after}"), FINAL),
                ("Answer to the steer.".to_owned(), FINAL),
            ]
        );
        assert_eq!(live_items(&out).len(), 2, "one live item per reply");
    }
}

#[test]
fn a_steer_keeps_the_reply_whole_wherever_the_stream_can_still_continue() {
    for (before, after) in [
        // Inside a word, between words, and after a comma or a colon.
        ("The cache is sta", "le."),
        ("The cache is", " stale."),
        ("Two causes:", " the cache and the lock."),
        // Between list items: the rest of the list belongs to the same list.
        ("1. The cache is stale.", "\n2. The lock is held."),
        ("- The cache is stale.", "\n- The lock is held."),
        (
            "1. The cache is stale.\n   It never expires.",
            "\n2. The lock.",
        ),
        // A list marker, a decimal, a file name, a version and an ellipsis are no sentence end.
        ("Steps:\n1.", " Clear the cache."),
        ("It takes 3.", "5 seconds."),
        ("Look at src/lib.", "rs first."),
        ("Look at Antigravity_flavor.", "rs first."),
        ("Well..", ". it depends."),
        // Whitespace after a sentence: the agent is already writing the next one.
        ("The cache is stale. ", "The lock is held."),
        ("The cache is stale.\n\n", "The lock is held."),
        // Unfinished markdown.
        ("```rust\nfn main() {}", "\n```\nDone."),
        ("See [the docs", "](https://example.com)."),
        ("| a | b |\n|---|---|\n| 1 | 2 |", "\n| 3 | 4 |"),
        ("## Findings", "\nThe cache is stale."),
        // Text the echo guard still holds back is part of the reply.
        ("The cache is stale.\nus", "ers see old data."),
    ] {
        assert_eq!(
            replies(&steered_reply(before, after)),
            vec![
                (format!("{before}{after}"), FINAL),
                ("Answer to the steer.".to_owned(), FINAL),
            ],
            "cut at {before:?}"
        );
    }
}

#[test]
fn several_boundaries_in_one_step_keep_the_reply_whole() {
    let mut projector = antigravity_projector();
    let mut out = Vec::new();
    // The steer, the clean end of the prompt it superseded, and a second steer.
    for part in ["1. 연속", "된 번호", "가 유지", "됩니다."] {
        projector.apply(&text(part), &mut out);
        if part != "됩니다." {
            boundary(&mut projector, &mut out);
        }
    }
    assert!(replies(&out).is_empty(), "{out:?}");
    step_end(&mut projector, &mut out);
    assert_eq!(
        replies(&out),
        vec![("1. 연속된 번호가 유지됩니다.".to_owned(), FINAL)]
    );
}

#[test]
fn a_reply_that_ends_its_sentence_closes_at_the_boundary() {
    for reply in [
        "First completed reply.",
        "첫 번째 답변입니다.",
        "Is that right?",
        "了解しました。",
        "**Done.**",
        "It is \"stale.\"",
        "1. One.\n2. Two.\n\nThat is the whole list.",
    ] {
        let mut projector = antigravity_projector();
        let mut out = Vec::new();
        projector.apply(&text(reply), &mut out);
        boundary(&mut projector, &mut out);
        assert_eq!(replies(&out), vec![(reply.to_owned(), FINAL)]);
    }
}

#[test]
fn a_step_that_already_ended_closes_its_reply_at_the_boundary_whatever_its_last_character() {
    for (reply, phase) in [
        ("Done", FINAL),
        ("1. One\n2. Two", FINAL),
        ("```rust\nfn x()", None),
    ] {
        let mut projector = antigravity_projector();
        let mut out = Vec::new();
        projector.apply(&text(reply), &mut out);
        // Before the first steer the engine only projects the update.
        projector.apply(&json!({"sessionUpdate": "usage_update"}), &mut out);
        assert!(replies(&out).is_empty());
        boundary(&mut projector, &mut out);
        projector.apply(&text("Answer to the steer."), &mut out);
        projector.finish(TurnItemStatus::Completed, &mut out);
        assert_eq!(
            replies(&out),
            vec![
                (reply.to_owned(), phase),
                ("Answer to the steer.".to_owned(), FINAL),
            ]
        );
    }
}

#[test]
fn text_of_a_new_step_reopens_the_step_for_the_boundary() {
    let mut projector = antigravity_projector();
    let mut out = Vec::new();
    projector.apply(&text("Step one. "), &mut out);
    projector.apply(&json!({"sessionUpdate": "usage_update"}), &mut out);
    projector.apply(&text("Step tw"), &mut out);
    boundary(&mut projector, &mut out);
    projector.apply(&text("o."), &mut out);
    step_end(&mut projector, &mut out);
    assert_eq!(
        replies(&out),
        vec![("Step one. Step two.".to_owned(), FINAL)]
    );
}

#[test]
fn a_kept_reply_with_unfinished_markdown_still_ends_with_its_step() {
    let out = steered_reply("```rust\nfn x()", " {");
    assert_eq!(
        replies(&out),
        vec![
            ("```rust\nfn x() {".to_owned(), None),
            ("Answer to the steer.".to_owned(), FINAL),
        ],
        "the answer to the steer never lands inside the cut code block"
    );
}

#[test]
fn a_new_message_after_the_boundary_is_a_new_item() {
    let mut projector = antigravity_projector();
    let mut out = Vec::new();
    projector.apply(&named_text("step-1", "연속"), &mut out);
    boundary(&mut projector, &mut out);
    projector.apply(&named_text("step-1", "된 번호"), &mut out);
    projector.apply(&named_text("step-2", "Answer to the steer."), &mut out);
    // Without another boundary consecutive messages still coalesce.
    projector.apply(&named_text("step-3", " More of it."), &mut out);
    projector.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(
        replies(&out),
        vec![
            ("연속된 번호".to_owned(), None),
            ("Answer to the steer. More of it.".to_owned(), FINAL),
        ]
    );
}

#[test]
fn a_tool_and_a_thought_still_end_a_kept_reply() {
    for next in [tool("t1", "in_progress"), thought("Reading the steer.")] {
        let mut projector = antigravity_projector();
        let mut out = Vec::new();
        projector.apply(&text("Checking the ca"), &mut out);
        boundary(&mut projector, &mut out);
        projector.apply(&text("che"), &mut out);
        projector.apply(&next, &mut out);
        assert_eq!(replies(&out), vec![("Checking the cache".to_owned(), None)]);
    }
}

#[test]
fn a_boundary_never_cuts_a_thought_and_the_next_steps_thought_is_its_own() {
    let mut projector = antigravity_projector();
    let mut out = Vec::new();
    projector.apply(&thought("사용자가 연속"), &mut out);
    boundary(&mut projector, &mut out);
    projector.apply(&thought("된 번호를 원한다"), &mut out);
    step_end(&mut projector, &mut out);
    projector.apply(&thought("Now the steer."), &mut out);
    projector.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(
        thoughts(&out),
        vec!["사용자가 연속된 번호를 원한다", "Now the steer."]
    );
}

#[test]
fn an_agent_that_reports_no_step_end_closes_at_the_boundary() {
    // Nothing later would tell the answer to the steer from the reply it interrupted.
    let mut projector = plain_projector();
    let mut out = Vec::new();
    projector.apply(&text("Partial answ"), &mut out);
    boundary(&mut projector, &mut out);
    projector.apply(&text("Answer to the steer."), &mut out);
    projector.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(
        replies(&out),
        vec![
            ("Partial answ".to_owned(), FINAL),
            ("Answer to the steer.".to_owned(), FINAL),
        ]
    );
}

/// Antigravity's error step is known by the line breaks around it (#7517).
#[test]
fn the_last_message_keeps_its_line_breaks_after_an_echoed_prompt() {
    let mut projector = antigravity_projector();
    let mut out = Vec::new();
    let echo = "NO_REPLY\nuser\n<USER_REQUEST>hi</USER_REQUEST>\n";
    projector.apply(&named_text("step-1", echo), &mut out);
    projector.apply(&named_text("step-2", "\n⚠ Stopped.\n"), &mut out);
    assert_eq!(projector.last_reply(), Some("\n⚠ Stopped.\n"));
}

#[test]
fn the_last_message_keeps_a_line_break_that_comes_alone() {
    let mut projector = antigravity_projector();
    let mut out = Vec::new();
    projector.apply(&named_text("step-1", "Before."), &mut out);
    projector.apply(&tool("call-1", "completed"), &mut out);
    assert_eq!(projector.last_reply(), None);
    projector.apply(&named_text("step-2", "\n"), &mut out);
    projector.apply(&named_text("step-2", "⚠ Stopped.\n"), &mut out);
    assert_eq!(projector.last_reply(), Some("\n⚠ Stopped.\n"));
}
