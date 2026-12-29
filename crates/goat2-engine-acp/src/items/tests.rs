use std::collections::HashSet;
use std::sync::Arc;

use goat2_contracts::{
    ContentStreamKind, ItemId, PlanStepStatus, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_engine_api::EngineEvent;

use super::body::{MAX_TOOL_ROW_IMAGES, append_tool_images};
use super::projector::put_tool_output;
use super::segments::MarkdownScan;
use super::*;

mod plans_and_images;

fn projector() -> TurnProjector {
    TurnProjector::new(ThreadId::new("t1"), "acpRegistry", "s1", "turn-1", 0)
}

#[test]
fn assistant_text_streams_and_closes_at_tool() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hel"}}), &mut out);
    p.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "lo"}}),
        &mut out,
    );
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "ls", "kind": "execute", "status": "pending", "rawInput": {"command": ["ls", "-la"]}}), &mut out);
    p.apply(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed", "rawOutput": {"exitCode": 0, "stdout": "a"}}), &mut out);
    p.finish(TurnItemStatus::Interrupted, &mut out);
    let completed: Vec<&TurnItem> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(item.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(completed.len(), 2);
    assert!(
        matches!(&completed[0].body, TurnItemBody::AssistantMessage { text, .. } if text == "Hello")
    );
    match &completed[1].body {
        TurnItemBody::CommandExecution {
            input,
            output,
            exit_code,
            output_omitted,
            ..
        } => {
            assert_eq!(input, "ls -la");
            assert_eq!(*exit_code, Some(0));
            // Owner 2026-12-01: the final output is kept (the store moves it to a blob).
            assert_eq!(output.as_deref(), Some("a"));
            assert_eq!(*output_omitted, None);
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(p.answer, "Hello");
}

#[test]
fn thoughts_stream_as_reasoning_and_close_as_a_reasoning_item() {
    // Review P3-T: thoughts streamed as assistant text, so the live UI and a side chat's
    // "(still writing)" answer showed the agent's reasoning.
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Think"}}), &mut out);
    p.apply(&json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "ing"}}), &mut out);
    p.apply(&json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Done"}}), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let reasoning: Vec<(&ItemId, &str)> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ContentDelta {
                item_id,
                stream_kind: ContentStreamKind::ReasoningText,
                text,
                ..
            } => Some((item_id, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(reasoning.len(), 2, "{out:?}");
    assert_eq!((reasoning[0].1, reasoning[1].1), ("Think", "ing"));
    let assistant: Vec<&str> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(assistant, vec!["Done"]);
    let completed: Vec<&TurnItem> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(item.as_ref()),
            _ => None,
        })
        .collect();
    // Reasoning deltas use the reasoning item's id, then that item completes.
    assert_eq!(&completed[0].id, reasoning[0].0);
    assert!(
        matches!(&completed[0].body, TurnItemBody::Reasoning { text, .. } if text == "Thinking")
    );
    assert!(
        matches!(&completed[1].body, TurnItemBody::AssistantMessage { text, .. } if text == "Done")
    );
    assert_eq!(p.answer, "Done");
}

#[test]
fn open_tools_take_turn_end_status_and_plan_is_written() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "e1", "title": "Edit a.rs", "kind": "edit", "content": [{"type": "diff", "path": "/w/a.rs", "oldText": "a\nb", "newText": "a\nc\nd"}]}), &mut out);
    p.apply(&json!({"sessionUpdate": "plan", "entries": [{"content": "Do it", "status": "in_progress", "priority": "high"}]}), &mut out);
    p.finish(TurnItemStatus::Interrupted, &mut out);
    let items: Vec<&TurnItem> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => Some(item.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(items[0].status, TurnItemStatus::Interrupted);
    match &items[0].body {
        TurnItemBody::FileChange {
            file_name,
            additions,
            deletions,
            ..
        } => {
            assert_eq!(file_name, "/w/a.rs");
            assert_eq!((*additions, *deletions), (Some(2), Some(1)));
        }
        other => panic!("{other:?}"),
    }
    assert!(
        matches!(&items[1].body, TurnItemBody::TodoList { steps, .. } if steps[0].status == PlanStepStatus::Running)
    );
}

#[test]
fn rfc3339() {
    assert_eq!(rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
}

/// Final review finding 16 (v1 keeps the diff itself, runtimeModel.ts:385-394): line counts
/// follow line order, and a diff too large to count leaves the counts out.
#[test]
fn reordered_lines_count_as_changes() {
    let edit = |old: &str, new: &str| ToolState {
        tool_call_id: "e".into(),
        kind: Some("edit".into()),
        status: Some("completed".into()),
        content: Some(
            json!([{"type": "diff", "path": "/w/a.txt", "oldText": old, "newText": new}]),
        ),
        ..ToolState::default()
    };
    let counts = |state: &ToolState| match tool_body(state) {
        TurnItemBody::FileChange {
            additions,
            deletions,
            ..
        } => (additions, deletions),
        other => panic!("{other:?}"),
    };
    assert_eq!(counts(&edit("a\nb\n", "b\na\n")), (Some(1), Some(1)));
    assert_eq!(counts(&edit("a\nb\nc\n", "a\nx\nc\n")), (Some(1), Some(1)));
    let old: String = (0..3000).map(|i| format!("old {i}\n")).collect();
    let new: String = (0..3000).map(|i| format!("new {i}\n")).collect();
    assert_eq!(counts(&edit(&old, &new)), (None, None));
}

// Gap audit G19: v1 keys text segments by messageId (adapter.ts:1509-1537, :3966) and a tool
// closes only a segment without one (adapter.ts:2480-2483).
fn chunk(kind: &str, text: &str, message_id: Option<&str>) -> Value {
    let mut update = json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}});
    if let Some(id) = message_id {
        update["messageId"] = json!(id);
    }
    update
}

fn tool_between(p: &mut TurnProjector, out: &mut Vec<EngineEvent>) {
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "Read a.rs", "kind": "read", "status": "pending"}), out);
    p.apply(
        &json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "in_progress"}),
        out,
    );
    p.apply(
        &json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed"}),
        out,
    );
}

/// (ordinal, text) of each completed assistant (or reasoning) item, in event order.
fn texts(out: &[EngineEvent], reasoning: bool) -> Vec<(u32, String)> {
    out.iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, .. } if !reasoning => {
                    Some((item.ordinal, text.clone()))
                }
                TurnItemBody::Reasoning { text, .. } if reasoning => {
                    Some((item.ordinal, text.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn tool_ordinal(out: &[EngineEvent]) -> u32 {
    out.iter()
        .find_map(|e| match e {
            EngineEvent::ItemStarted { item, .. } => Some(item.ordinal),
            _ => None,
        })
        .expect("tool shown running")
}

#[test]
fn assistant_text_with_one_message_id_stays_one_item_across_a_tool() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk("agent_message_chunk", "Hello ", Some("m1")),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_message_chunk", "world", Some("m1")), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    assert_eq!(items.len(), 1, "{out:?}");
    assert_eq!(items[0].1, "Hello world");
    // v1 resolveItemOrdinal (adapter.ts:1115-1122) fixes the place at the first emission:
    // the message stays above the tool row it continues across.
    assert!(items[0].0 < tool_ordinal(&out), "{out:?}");
    let delta_ids: HashSet<&ItemId> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TextDelta { item_id, .. } => Some(item_id),
            _ => None,
        })
        .collect();
    assert_eq!(delta_ids.len(), 1);
    assert_eq!(p.answer, "Hello world");
}

#[test]
fn assistant_text_without_message_id_still_closes_at_a_tool() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("agent_message_chunk", "Hello ", None), &mut out);
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_message_chunk", "world", None), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    let tool = tool_ordinal(&out);
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["Hello ", "world"]
    );
    assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
}

#[test]
fn thoughts_with_one_message_id_stay_one_item_across_a_tool() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("agent_thought_chunk", "Think", Some("r1")), &mut out);
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_thought_chunk", "ing", Some("r1")), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, true);
    assert_eq!(items.len(), 1, "{out:?}");
    assert_eq!(items[0].1, "Thinking");
    assert!(items[0].0 < tool_ordinal(&out));
    // Reasoning keeps streaming as reasoning (P3-T), under the one item's id.
    let ids: HashSet<&ItemId> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ContentDelta {
                item_id,
                stream_kind: ContentStreamKind::ReasoningText,
                ..
            } => Some(item_id),
            EngineEvent::TextDelta { .. } => panic!("reasoning streamed as assistant text"),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 1);

    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("agent_thought_chunk", "Think", None), &mut out);
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_thought_chunk", "ing", None), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(texts(&out, true).len(), 2, "{out:?}");
}

#[test]
fn another_message_id_after_a_tool_starts_a_new_item() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk("agent_message_chunk", "Hello ", Some("m1")),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_message_chunk", "world", Some("m2")), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    let tool = tool_ordinal(&out);
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["Hello ", "world"]
    );
    // m1 keeps its place above the tool; m2 opens below it.
    assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
}

#[test]
fn a_first_chunk_without_message_id_takes_the_first_later_id() {
    // v1 adapter.ts:1532-1535: agents may omit the first messageId.
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("agent_message_chunk", "Hello ", None), &mut out);
    p.apply(
        &chunk("agent_message_chunk", "there ", Some("m1")),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_message_chunk", "world", Some("m1")), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    assert_eq!(items.len(), 1, "{out:?}");
    assert_eq!(items[0].1, "Hello there world");
}

#[test]
fn a_markdown_link_cut_by_a_tool_call_stays_whole() {
    // The shape of the Dev split (synthetic chunks): one message, cut mid-URL by a tool.
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk(
            "agent_message_chunk",
            "See [the thread](conversation://b0575585-8fc2-439d-b246-7",
            Some("m1"),
        ),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(
        &chunk("agent_message_chunk", "6b93df9ee41)).", Some("m1")),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    assert_eq!(items.len(), 1, "{out:?}");
    assert!(
        items[0]
            .1
            .contains("(conversation://b0575585-8fc2-439d-b246-76b93df9ee41)"),
        "{:?}",
        items[0].1
    );
}

// Owner decision G19 (deliberate v1 delta): a segment without a messageId that a tool cuts
// inside an unfinished markdown construct stays open until the construct closes.

/// Ordinal of every tool row started, in event order.
fn tool_ordinals(out: &[EngineEvent]) -> Vec<u32> {
    out.iter()
        .filter_map(|e| match e {
            EngineEvent::ItemStarted { item, .. } => Some(item.ordinal),
            _ => None,
        })
        .collect()
}

fn delta_item_ids(out: &[EngineEvent]) -> Vec<ItemId> {
    out.iter()
        .filter_map(|e| match e {
            EngineEvent::TextDelta { item_id, .. } => Some(item_id.clone()),
            EngineEvent::ContentDelta { item_id, .. } => Some(item_id.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn an_id_less_link_cut_by_a_tool_stays_whole_above_the_tool_row() {
    // thr_efa572a4's shape (synthetic chunks; agy 1.5.20 sends no messageId).
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk(
            "agent_message_chunk",
            "Done (see [b0575585](conversation://b0575585-8fc2-439d-b246-7",
            None,
        ),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(
        &chunk("agent_message_chunk", "6b93df9ee41)) more text", None),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    // Deltas are appended whole, and this one ends mid-word (no boundary), so " more text"
    // belongs to the held segment, which the turn end closes.
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec![
            "Done (see [b0575585](conversation://b0575585-8fc2-439d-b246-76b93df9ee41)) more text"
        ],
        "{out:?}"
    );
    assert!(items[0].0 < tool_ordinal(&out), "{out:?}");
    let ids = delta_item_ids(&out);
    assert_eq!(ids.len(), 2);
    assert_eq!(ids[0], ids[1], "one item id for every delta");
    let completions = out
        .iter()
        .filter(|e| matches!(e, EngineEvent::ItemCompleted { item, .. } if item.id == ids[0]))
        .count();
    assert_eq!(completions, 1);
}

#[test]
fn a_held_segment_closes_when_its_construct_closes_and_later_text_goes_below_the_tool() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk(
            "agent_message_chunk",
            "Read [the thread](conversation://ab",
            None,
        ),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_message_chunk", "cd) now. ", None), &mut out);
    p.apply(&chunk("agent_message_chunk", "Next step.", None), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    let tool = tool_ordinal(&out);
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["Read [the thread](conversation://abcd) now. ", "Next step."],
        "{out:?}"
    );
    assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
}

#[test]
fn inline_code_cut_by_a_tool_stays_whole() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("agent_message_chunk", "Run `cargo", None), &mut out);
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_message_chunk", " test`", None), &mut out);
    p.apply(&chunk("agent_message_chunk", "Then done.", None), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    let tool = tool_ordinal(&out);
    // The closing backtick is a construct boundary: the segment closes there.
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["Run `cargo test`", "Then done."],
        "{out:?}"
    );
    assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
}

#[test]
fn a_code_fence_cut_by_a_tool_stays_whole() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk("agent_message_chunk", "Here:\n```rust\nfn main() {", None),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_message_chunk", "}\n```\n", None), &mut out);
    p.apply(&chunk("agent_message_chunk", "After.", None), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    let tool = tool_ordinal(&out);
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["Here:\n```rust\nfn main() {}\n```\n", "After."],
        "{out:?}"
    );
    assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
}

#[test]
fn id_less_thoughts_cut_inside_inline_code_stay_whole() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("agent_thought_chunk", "Check `fo", None), &mut out);
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_thought_chunk", "o` first ", None), &mut out);
    p.apply(&chunk("agent_thought_chunk", "Later.", None), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, true);
    let tool = tool_ordinal(&out);
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["Check `foo` first ", "Later."],
        "{out:?}"
    );
    assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
    assert!(
        !out.iter()
            .any(|e| matches!(e, EngineEvent::TextDelta { .. })),
        "reasoning streamed as assistant text"
    );
}

#[test]
fn plain_text_at_a_sentence_boundary_still_splits_at_the_tool() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk("agent_message_chunk", "I will read [a] and a.rs now.", None),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(
        &chunk("agent_message_chunk", "It is short.", None),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    let tool = tool_ordinal(&out);
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["I will read [a] and a.rs now.", "It is short."]
    );
    assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
}

#[test]
fn a_held_segment_closes_at_the_2_kb_bound() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("agent_message_chunk", "Open `code", None), &mut out);
    tool_between(&mut p, &mut out);
    let piece = "x".repeat(100);
    for _ in 0..30 {
        p.apply(&chunk("agent_message_chunk", &piece, None), &mut out);
    }
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    let tool = tool_ordinal(&out);
    assert_eq!(items.len(), 2, "{out:?}");
    // 21 deltas of 100 bytes reach 2048: the held segment closes after the 21st.
    assert_eq!(items[0].1, format!("Open `code{}", "x".repeat(2100)));
    assert_eq!(items[1].1, "x".repeat(900));
    assert!(items[0].0 < tool && tool < items[1].0, "{out:?}");
}

#[test]
fn the_turn_end_closes_a_held_segment() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk("agent_message_chunk", "Open https://example.com/a", None),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_message_chunk", "/b", None), &mut out);
    assert!(texts(&out, false).is_empty(), "still held: {out:?}");
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["Open https://example.com/a/b"]
    );
    assert!(items[0].0 < tool_ordinal(&out), "{out:?}");
}

#[test]
fn a_held_segment_spans_a_second_tool_while_unfinished() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk("agent_message_chunk", "See [docs](https://x", None),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(&chunk("agent_message_chunk", "/y", None), &mut out);
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c2", "title": "ls", "kind": "read", "status": "pending"}), &mut out);
    p.apply(&chunk("agent_message_chunk", ") ok ", None), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["See [docs](https://x/y) ok "]
    );
    let tools = tool_ordinals(&out);
    assert_eq!(tools.len(), 2);
    assert!(items[0].0 < tools[0] && tools[0] < tools[1], "{out:?}");
}

#[test]
fn a_named_segment_with_an_unfinished_construct_is_unchanged() {
    // v1 rule: a messageId keeps one item across tools, closed or not.
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk("agent_message_chunk", "Run `a", Some("m1")),
        &mut out,
    );
    tool_between(&mut p, &mut out);
    p.apply(
        &chunk("agent_message_chunk", "` now. ", Some("m1")),
        &mut out,
    );
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c2", "title": "ls", "kind": "read", "status": "pending"}), &mut out);
    p.apply(&chunk("agent_message_chunk", "More.", Some("m1")), &mut out);
    p.apply(
        &chunk("agent_message_chunk", "Other.", Some("m2")),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    assert_eq!(
        items.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>(),
        vec!["Run `a` now. More.", "Other."]
    );
    let tools = tool_ordinals(&out);
    assert!(items[0].0 < tools[0] && tools[1] < items[1].0, "{out:?}");
}

#[test]
fn markdown_scan_reports_unfinished_constructs() {
    let unfinished = |text: &str| {
        let mut scan = MarkdownScan::new();
        scan.feed(text);
        scan.unfinished()
    };
    for text in [
        "see [lab",
        "see [label](http://x",
        "see [label](a(b)",
        "run `x",
        "run ``a ` b",
        "```sh\nls",
        "  ```",
        "go to https://example.com/path",
    ] {
        assert!(unfinished(text), "{text:?}");
    }
    for text in [
        "plain text.",
        "see [label](http://x).",
        "[1] and [2]",
        "run `x` ok",
        "``a ` b``",
        "```sh\nls\n```\n",
        "go to https://example.com now",
        "a [b\n\nnew paragraph",
        "escaped \\[ bracket",
        "time 10:30 / 2",
    ] {
        assert!(!unfinished(text), "{text:?}");
    }
}

/// The ItemStarted and ItemCompleted items of one projector run.
fn started_and_completed(out: &[EngineEvent]) -> (Vec<TurnItem>, Vec<TurnItem>) {
    let mut started = Vec::new();
    let mut completed = Vec::new();
    for event in out {
        match event {
            EngineEvent::ItemStarted { item, .. } => started.push(item.as_ref().clone()),
            EngineEvent::ItemCompleted { item, .. } => completed.push(item.as_ref().clone()),
            _ => {}
        }
    }
    (started, completed)
}

/// Owner 2026-12-01 (PART1.md data rule): a finished command's final output reaches
/// ItemCompleted; the running row keeps carrying none.
#[test]
fn command_output_reaches_completion_and_running_row_has_none() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "make", "kind": "execute", "status": "in_progress", "rawInput": {"command": "make"},
        "content": [{"type": "content", "content": {"type": "text", "text": "PARTIAL_LINE"}}]}), &mut out);
    p.apply(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed",
        "content": [{"type": "content", "content": {"type": "text", "text": "built ok\nFINAL_LINE"}}], "rawOutput": {"exitCode": 0}}), &mut out);
    let (started, completed) = started_and_completed(&out);
    assert_eq!(started.len(), 1);
    assert!(
        matches!(
            &started[0].body,
            TurnItemBody::CommandExecution {
                output: None,
                output_omitted: None,
                ..
            }
        ),
        "{:?}",
        started[0].body
    );
    assert!(
        !serde_json::to_string(&started[0])
            .unwrap()
            .contains("PARTIAL_LINE")
    );
    assert_eq!(completed.len(), 1);
    match &completed[0].body {
        TurnItemBody::CommandExecution {
            output,
            output_omitted,
            exit_code,
            ..
        } => {
            assert_eq!(output.as_deref(), Some("built ok\nFINAL_LINE"));
            assert_eq!(*output_omitted, None);
            assert_eq!(*exit_code, Some(0));
        }
        other => panic!("{other:?}"),
    }
    // Grok's Bash shape: the text sits in rawOutput only (v1 textFromUnknown).
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "g1", "kind": "execute", "status": "completed", "rawInput": {"command": "false"},
        "rawOutput": {"type": "bash", "exitCode": 1, "output": "boom"}}), &mut out);
    let (_, completed) = started_and_completed(&out);
    assert!(
        matches!(&completed[0].body,
        TurnItemBody::CommandExecution { output: Some(o), .. } if o == "boom"),
        "{:?}",
        completed[0].body
    );
}

/// A DynamicTool's and an MCP call's result are kept; the MCP row keeps its target-only input.
#[test]
fn dynamic_and_mcp_tool_results_are_kept() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "d1", "title": "lookup", "status": "completed",
        "rawInput": {"q": "x"}, "rawOutput": "DYNAMIC_RESULT"}), &mut out);
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "m1", "status": "completed",
        "rawInput": {"ServerName": "goat", "ToolName": "goat_call", "Arguments": {"path": "memory.recall", "args": {"query": "ARG_CANARY"}}},
        "rawOutput": {"result": {"content": [{"type": "text", "text": "MCP_RESULT"}]}}}), &mut out);
    let (_, completed) = started_and_completed(&out);
    assert_eq!(completed.len(), 2);
    assert!(
        matches!(&completed[0].body,
        TurnItemBody::DynamicTool { output: Some(Value::String(o)), output_omitted: None, .. } if o == "DYNAMIC_RESULT"),
        "{:?}",
        completed[0].body
    );
    match &completed[1].body {
        TurnItemBody::DynamicTool {
            input,
            output,
            output_omitted,
            ..
        } => {
            assert_eq!(input, &json!({"path": "memory.recall"}));
            assert_eq!(
                output.as_ref(),
                Some(&json!([{"type": "text", "text": "MCP_RESULT"}]))
            );
            assert_eq!(*output_omitted, None);
        }
        other => panic!("{other:?}"),
    }
    assert!(
        !serde_json::to_string(&completed[1])
            .unwrap()
            .contains("ARG_CANARY")
    );
}

/// Flavor images join a finished row's output in the shapes the host intake and clients read,
/// the text stays, the per-row image bound holds, and an omitted output stays omitted.
#[test]
fn tool_images_join_the_output_beside_its_text() {
    let image = json!({"type": "image", "mimeType": "image/png", "data": "AAAA"});
    let row = |output: Option<Value>, omitted: Option<bool>| TurnItemBody::DynamicTool {
        tool_name: Some("t".into()),
        input: json!({}),
        output,
        output_omitted: omitted,
        tool_summary: None,
        output_meta: None,
    };
    let output_of = |body: TurnItemBody| match body {
        TurnItemBody::DynamicTool { output, .. } => output,
        _ => unreachable!(),
    };
    let mut body = row(Some(json!("saved")), None);
    append_tool_images(&mut body, vec![image.clone()]);
    assert_eq!(
        output_of(body),
        Some(json!([{"type": "text", "text": "saved"}, image]))
    );

    let mut body = row(
        Some(json!({"content": [{"type": "text", "text": "a"}], "structuredContent": {"k": 1}})),
        None,
    );
    append_tool_images(&mut body, vec![image.clone()]);
    assert_eq!(
        output_of(body),
        Some(
            json!({"content": [{"type": "text", "text": "a"}, image], "structuredContent": {"k": 1}})
        )
    );

    let mut body = row(Some(json!({"k": 1})), None);
    append_tool_images(&mut body, vec![image.clone()]);
    assert_eq!(
        output_of(body),
        Some(json!({"content": [image], "structuredContent": {"k": 1}}))
    );

    let mut body = row(
        Some(json!([image, image, image, image, image, image, image])),
        None,
    );
    append_tool_images(&mut body, vec![image.clone(), image.clone()]);
    assert_eq!(
        output_of(body).unwrap().as_array().unwrap().len(),
        MAX_TOOL_ROW_IMAGES
    );

    let mut body = row(None, Some(true));
    append_tool_images(&mut body, vec![image.clone()]);
    assert_eq!(output_of(body), None);
}

/// The session's GOAT MCP token, the instance home and credential rules are applied to output.
#[test]
fn tool_output_is_redacted() {
    let redaction = crate::tool_redaction::ToolRedaction::new(
        "goat-mcp-TOKEN-1234",
        Some(std::path::Path::new("/nonexistent/instance-home")),
    );
    let mut p = projector().with_redaction(Arc::new(redaction));
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute", "status": "completed", "rawInput": {"command": "env"},
        "content": [{"type": "content", "content": {"type": "text",
            "text": "t=goat-mcp-TOKEN-1234 at /nonexistent/instance-home/.config\nAuthorization: Bearer abc.def.ghi"}}]}), &mut out);
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "m1", "status": "completed",
        "rawInput": {"ServerName": "goat", "ToolName": "goat_call", "Arguments": {"path": "memory.recall"}},
        "rawOutput": {"result": {"structuredContent": {"apiKey": "VALUE_CANARY", "note": "goat-mcp-TOKEN-1234"}}}}), &mut out);
    let (_, completed) = started_and_completed(&out);
    let json = serde_json::to_string(&completed).unwrap();
    for leak in [
        "goat-mcp-TOKEN-1234",
        "/nonexistent/instance-home",
        "abc.def.ghi",
        "VALUE_CANARY",
    ] {
        assert!(!json.contains(leak), "{leak} in {json}");
    }
    match &completed[0].body {
        TurnItemBody::CommandExecution {
            output: Some(o), ..
        } => {
            assert!(o.contains("t=[redacted] at <instance home>/.config"), "{o}");
        }
        other => panic!("{other:?}"),
    }
}

/// The body of one completed tool call, through a projector whose output bound is `bound`
/// (None: the real [TOOL_OUTPUT_READ_MAX_BYTES]).
fn completed_body(update: Value, bound: Option<usize>) -> TurnItemBody {
    let mut p = projector();
    if let Some(bound) = bound {
        p = p.with_output_read_max_bytes(bound);
    }
    let mut out = Vec::new();
    p.apply(&update, &mut out);
    let (_, completed) = started_and_completed(&out);
    completed[0].body.clone()
}

fn command_update(output: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute",
        "status": "completed", "rawInput": {"command": "cat"}, "rawOutput": {"stdout": output}})
}

fn dynamic_update(raw_output: Value) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": "d1", "title": "dump",
        "status": "completed", "rawOutput": raw_output})
}

/// (output, outputOmitted) of a completed command.
fn command_output(output: &str, bound: Option<usize>) -> (Option<String>, Option<bool>) {
    match completed_body(command_update(output), bound) {
        TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        } => (output, output_omitted),
        other => panic!("{other:?}"),
    }
}

/// (output, outputOmitted) of a completed dynamic tool.
fn dynamic_output(raw_output: Value, bound: Option<usize>) -> (Option<Value>, Option<bool>) {
    match completed_body(dynamic_update(raw_output), bound) {
        TurnItemBody::DynamicTool {
            output,
            output_omitted,
            ..
        } => (output, output_omitted),
        other => panic!("{other:?}"),
    }
}

/// Under the real 64 MiB bound a command's output over 256 KiB passes whole and uncut: the
/// store makes the one cut (its end).
#[test]
fn command_output_over_256_kib_passes_whole() {
    let text = format!("HEAD_CANARY{}é TAIL_END", "x".repeat(300 * 1024));
    assert_eq!(command_output(&text, None), (Some(text), None));
}

/// Under the real 64 MiB bound a dynamic tool's output over 8 MiB passes whole and uncut, a
/// string and any other value alike (a value stays a value): the store makes the one cut
/// (its start).
#[test]
fn dynamic_output_over_8_mib_passes_whole() {
    let text = format!("a{}é TAIL_END", "é".repeat(4 * 1024 * 1024 + 8));
    assert!(text.len() > 8 * 1024 * 1024);
    assert_eq!(dynamic_output(json!(text), None), (Some(json!(text)), None));
    let rows = json!({"rows": vec!["y".repeat(1024); 8 * 1024 + 8], "end": "TAIL_END"});
    assert!(rows.to_string().len() > 8 * 1024 * 1024);
    assert_eq!(dynamic_output(rows.clone(), None), (Some(rows), None));
}

/// Over the bound an output is never cut: it is omitted (no output, outputOmitted true). At
/// the bound it passes whole. A dynamic tool's value counts its strings and keys (the
/// store's definition), so one more key byte tips it over.
#[test]
fn output_over_the_bound_is_omitted_never_cut() {
    const BOUND: usize = 64 * 1024;
    let at = "x".repeat(BOUND);
    let over = "x".repeat(BOUND + 1);
    assert_eq!(command_output(&at, Some(BOUND)), (Some(at.clone()), None));
    assert_eq!(command_output(&over, Some(BOUND)), (None, Some(true)));

    assert_eq!(
        dynamic_output(json!(at), Some(BOUND)),
        (Some(json!(at)), None)
    );
    assert_eq!(dynamic_output(json!(over), Some(BOUND)), (None, Some(true)));
    // Keys count, numbers and the JSON punctuation do not.
    let rest = "y".repeat(BOUND - 1 - 3);
    let fits = json!({"k": [rest, 12345, null, true], "abc": 1});
    assert_eq!(
        dynamic_output(fits.clone(), Some(BOUND)),
        (Some(fits), None)
    );
    let rest = "y".repeat(BOUND - 1 - 3);
    let tips = json!({"kk": [rest, 12345, null, true], "abc": 1});
    assert_eq!(dynamic_output(tips, Some(BOUND)), (None, Some(true)));
}

/// Redaction reads the whole text before the bound is checked, and the bound counts the
/// redacted text: a secret at the start of a command's output over 256 KiB and at the end of
/// a tool's output is redacted, and output that only fits once redacted is kept whole.
#[test]
fn redaction_runs_on_the_whole_text_before_the_bound() {
    let secret = format!("ghp_{}", "A".repeat(40));
    let pad = "z".repeat(300 * 1024);
    let raw = format!("{secret} {pad}");
    let redacted = format!("[REDACTED] {pad}");
    // Over the bound as reported, within it once redacted.
    let bound = redacted.len();
    assert!(raw.len() > bound);
    assert_eq!(
        command_output(&raw, Some(bound)),
        (Some(redacted.clone()), None)
    );
    assert_eq!(command_output(&raw, Some(bound - 1)), (None, Some(true)));

    let raw = json!({"note": format!("{pad} {secret} end")});
    let redacted = json!({"note": format!("{pad} [REDACTED] end")});
    let bound = 4 + pad.len() + " [REDACTED] end".len();
    assert_eq!(
        dynamic_output(raw.clone(), Some(bound)),
        (Some(redacted), None)
    );
    assert_eq!(dynamic_output(raw, Some(bound - 1)), (None, Some(true)));
}

/// v1 kept a monitor's hydrated output as its output (setToolOutputText); here the output the
/// driver put wins over the start acknowledgement in rawOutput, which otherwise comes first.
#[test]
fn final_output_prefers_raw_output_unless_the_driver_put_output() {
    let mut tool = ToolState::default();
    tool.merge(&json!({"rawOutput": {"text": "Monitor started (task a)"},
        "content": [{"type": "content", "content": {"type": "text", "text": "streamed"}}]}));
    assert_eq!(
        final_output_text(&tool).as_deref(),
        Some("Monitor started (task a)")
    );
    put_tool_output(&mut tool, "HYDRATED", false);
    assert_eq!(final_output_text(&tool).as_deref(), Some("HYDRATED"));
}

#[test]
fn in_progress_content_diff_emits_inline_patch_mid_turn() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "ag-diff-1",
            "title": "Edit src/lib.rs",
            "kind": "edit",
            "status": "in_progress",
            "content": [{
                "type": "diff",
                "path": "/repo/src/lib.rs",
                "oldText": "fn main() {\n    old();\n}\n",
                "newText": "fn main() {\n    new_call();\n}\n"
            }]
        }),
        &mut out,
    );
    let (started, completed) = started_and_completed(&out);
    assert_eq!(started.len(), 1);
    assert!(completed.is_empty());
    assert_eq!(started[0].status, TurnItemStatus::Running);
    match &started[0].body {
        TurnItemBody::FileChange {
            file_name,
            additions,
            deletions,
            patch,
            patch_omitted,
            ..
        } => {
            assert_eq!(file_name, "/repo/src/lib.rs");
            assert_eq!((*additions, *deletions), (Some(1), Some(1)));
            assert_eq!(*patch_omitted, None);
            let patch = patch.as_deref().expect("inline patch on ItemStarted");
            assert!(
                patch.contains("diff --git a/repo/src/lib.rs b/repo/src/lib.rs"),
                "{patch}"
            );
            assert!(patch.contains("--- a/repo/src/lib.rs"), "{patch}");
            assert!(patch.contains("+++ b/repo/src/lib.rs"), "{patch}");
            assert!(patch.contains("@@ -1,3 +1,3 @@"), "{patch}");
            assert!(
                patch.contains("\n-    old();\n+    new_call();\n"),
                "{patch}"
            );
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn in_progress_raw_input_edit_synthesizes_inline_patch_mid_turn() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "ag-edit-1",
            "title": "edit_file",
            "kind": "edit",
            "status": "in_progress",
            "rawInput": {
                "Path": "/repo/src/app.rs",
                "StartLine": 12,
                "Target": "let x = 1;\n",
                "Replacement": "let x = 2;\nlet y = 3;\n"
            }
        }),
        &mut out,
    );
    let (started, completed) = started_and_completed(&out);
    assert_eq!(started.len(), 1);
    assert!(completed.is_empty());
    match &started[0].body {
        TurnItemBody::FileChange {
            file_name,
            additions,
            deletions,
            patch,
            patch_omitted,
            ..
        } => {
            assert_eq!(file_name, "/repo/src/app.rs");
            assert_eq!((*additions, *deletions), (Some(2), Some(1)));
            assert_eq!(*patch_omitted, None);
            let patch = patch.as_deref().expect("synthesized rawInput patch");
            assert!(
                patch.contains("diff --git a/repo/src/app.rs b/repo/src/app.rs"),
                "{patch}"
            );
            assert!(patch.contains("--- a/repo/src/app.rs"), "{patch}");
            assert!(patch.contains("+++ b/repo/src/app.rs"), "{patch}");
            assert!(patch.contains("@@ -12,1 +12,2 @@"), "{patch}");
            assert!(
                patch.contains("-let x = 1;\n+let x = 2;\n+let y = 3;"),
                "{patch}"
            );
        }
        other => panic!("{other:?}"),
    }

    // Also verify out-of-order multi_replace_file_content ReplacementChunks synthesis sorts
    // by StartLine and accumulates the running new-side line delta.
    let mut p2 = projector();
    let mut out2 = Vec::new();
    p2.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "ag-multi-1",
            "title": "multi_replace_file_content",
            "kind": "edit",
            "status": "in_progress",
            "rawInput": {
                "TargetFile": "/repo/src/multi.rs",
                "ReplacementChunks": [
                    {
                        "StartLine": 30,
                        "TargetContent": "let b = 2;\n",
                        "ReplacementContent": "let b = 20;\n"
                    },
                    {
                        "StartLine": 5,
                        "TargetContent": "let a = 1;\n",
                        "ReplacementContent": "let a = 10;\nlet a2 = 11;\nlet a3 = 12;\n"
                    }
                ]
            }
        }),
        &mut out2,
    );
    let (started2, _) = started_and_completed(&out2);
    assert_eq!(started2.len(), 1);
    match &started2[0].body {
        TurnItemBody::FileChange {
            file_name,
            additions,
            deletions,
            patch,
            patch_omitted,
            ..
        } => {
            assert_eq!(file_name, "/repo/src/multi.rs");
            assert_eq!((*additions, *deletions), (Some(4), Some(2)));
            assert_eq!(*patch_omitted, None);
            let patch = patch.as_deref().expect("synthesized chunks patch");
            let h1 = patch.find("@@ -5,1 +5,3 @@").expect("first hunk sorted");
            let h2 = patch
                .find("@@ -30,1 +32,1 @@")
                .expect("second hunk shifted by +2 delta");
            assert!(h1 < h2, "hunks must be sorted by start line:\n{patch}");
            assert!(
                patch.contains("-let a = 1;\n+let a = 10;\n+let a2 = 11;\n+let a3 = 12;"),
                "{patch}"
            );
            assert!(patch.contains("-let b = 2;\n+let b = 20;"), "{patch}");
        }
        other => panic!("{other:?}"),
    }
}

/// A diff entry carrying compact hunks (v1 #4040 ACP V2 `patch: {format: "git_patch"}`, as
/// Antigravity's oversized-diff compaction writes it) is shown as that file's inline patch.
#[test]
fn content_diff_with_git_patch_hunks_emits_inline_patch() {
    let mut p = projector();
    let mut out = Vec::new();
    let hunks = "@@ -247,3 +247,3 @@\n a\n-b\n+c\n d";
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "ag-big-1",
            "title": "Running edit_file",
            "kind": "edit",
            "status": "completed",
            "content": [{
                "type": "diff",
                "path": "/w/big.ts",
                "changes": [{"operation": "modify", "path": "/w/big.ts"}],
                "patch": {"format": "git_patch", "text": hunks}
            }]
        }),
        &mut out,
    );
    let (_, completed) = started_and_completed(&out);
    match &completed[0].body {
        TurnItemBody::FileChange {
            additions,
            deletions,
            patch,
            patch_omitted,
            changes,
            ..
        } => {
            assert_eq!((*additions, *deletions), (Some(1), Some(1)));
            assert_eq!(*patch_omitted, None);
            assert_eq!(
                patch.as_deref(),
                Some(
                    "diff --git a/w/big.ts b/w/big.ts\n--- a/w/big.ts\n+++ b/w/big.ts\n@@ -247,3 +247,3 @@\n a\n-b\n+c\n d"
                )
            );
            let changes = changes.as_ref().expect("changes");
            assert_eq!(changes.len(), 1);
            assert_eq!(
                (changes[0].operation.as_str(), changes[0].path.as_str()),
                ("modify", "/w/big.ts")
            );
        }
        other => panic!("{other:?}"),
    }
}

/// v1 #4041 `AntigravityEditLocation.ts` CANONICAL_ALIAS_ORDER: a present PascalCase field
/// wins (`TargetContent > Target > target_content > target`, the same for the replacement),
/// a nullish alias is skipped, and the snake/lower-case aliases are read alone too (top-level
/// edit and ReplacementChunks).
#[test]
fn edit_aliases_follow_v1_precedence_and_accept_lowercase() {
    let patch_of = |raw_input: Value| {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "ag-alias",
                "title": "edit_file",
                "kind": "edit",
                "status": "in_progress",
                "rawInput": raw_input
            }),
            &mut out,
        );
        let (started, _) = started_and_completed(&out);
        match &started[0].body {
            TurnItemBody::FileChange { patch, .. } => patch.clone(),
            other => panic!("{other:?}"),
        }
    };
    let all = patch_of(json!({
        "Path": "/repo/a.rs", "StartLine": 3,
        "target": "lower old\n", "target_content": "snake old\n",
        "Target": "short old\n", "TargetContent": "let a = 1;\n",
        "replacement": "lower new\n", "replacement_content": "snake new\n",
        "Replacement": "short new\n", "ReplacementContent": "let a = 2;\n"
    }))
    .expect("patch");
    assert!(all.contains("-let a = 1;\n+let a = 2;"), "{all}");
    assert!(!all.contains("short"), "{all}");

    let nullish = patch_of(json!({
        "Path": "/repo/a.rs", "StartLine": 3,
        "TargetContent": null, "Target": "let b = 1;\n", "target": "lower old\n",
        "ReplacementContent": null, "Replacement": "let b = 2;\n", "replacement": "lower new\n"
    }))
    .expect("patch");
    assert!(nullish.contains("-let b = 1;\n+let b = 2;"), "{nullish}");

    let lower = patch_of(json!({
        "Path": "/repo/a.rs", "StartLine": 3,
        "target": "let c = 1;\n", "replacement": "let c = 2;\n"
    }))
    .expect("patch from lower-case aliases");
    assert!(lower.contains("-let c = 1;\n+let c = 2;"), "{lower}");

    let snake = patch_of(json!({
        "Path": "/repo/a.rs", "StartLine": 3,
        "target_content": "let d = 1;\n", "replacement_content": "let d = 2;\n"
    }))
    .expect("patch from snake-case aliases");
    assert!(snake.contains("-let d = 1;\n+let d = 2;"), "{snake}");

    let chunks = patch_of(json!({
        "TargetFile": "/repo/a.rs",
        "replacement_chunks": [
            {"start_line": 4, "target_content": "let e = 1;\n", "replacement_content": "let e = 2;\n"},
            {"StartLine": 9, "target": "let f = 1;\n", "replacement": "let f = 2;\n",
             "TargetContent": "let g = 1;\n", "ReplacementContent": "let g = 2;\n"}
        ]
    }))
    .expect("patch from chunk aliases");
    assert!(chunks.contains("-let e = 1;\n+let e = 2;"), "{chunks}");
    assert!(chunks.contains("-let g = 1;\n+let g = 2;"), "{chunks}");
    assert!(!chunks.contains("let f"), "{chunks}");
}

#[test]
fn in_progress_write_file_synthesizes_new_file_patch_mid_turn() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "ag-write-1",
            "title": "write_file",
            "kind": "edit",
            "status": "in_progress",
            "rawInput": {
                "Path": "/repo/src/new.rs",
                "Content": "pub fn hi() {}\n"
            }
        }),
        &mut out,
    );
    let (started, completed) = started_and_completed(&out);
    assert_eq!(started.len(), 1);
    assert!(completed.is_empty());
    match &started[0].body {
        TurnItemBody::FileChange {
            file_name,
            additions,
            deletions,
            patch,
            patch_omitted,
            changes,
            ..
        } => {
            assert_eq!(file_name, "/repo/src/new.rs");
            assert_eq!((*additions, *deletions), (Some(1), Some(0)));
            assert_eq!(*patch_omitted, None);
            assert_eq!(
                changes
                    .as_ref()
                    .and_then(|c| c.first())
                    .map(|c| c.operation.as_str()),
                Some("add")
            );
            let patch = patch.as_deref().expect("synthesized new file patch");
            assert!(
                patch.contains("diff --git a/repo/src/new.rs b/repo/src/new.rs"),
                "{patch}"
            );
            assert!(patch.contains("new file mode 100644"), "{patch}");
            assert!(patch.contains("--- /dev/null"), "{patch}");
            assert!(patch.contains("+++ b/repo/src/new.rs"), "{patch}");
            assert!(patch.contains("@@ -0,0 +1,1 @@"), "{patch}");
            assert!(patch.contains("+pub fn hi() {}"), "{patch}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn file_change_patch_over_64_kib_is_omitted() {
    // Just over 64 KiB (goes through redaction then size cap).
    let medium = format!("{}\n", "x".repeat(FILE_CHANGE_PATCH_MAX_BYTES + 1024));
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "big-1",
            "kind": "edit",
            "status": "in_progress",
            "content": [{"type": "diff", "path": "/repo/big.txt", "newText": medium}]
        }),
        &mut out,
    );
    let (started, _) = started_and_completed(&out);
    assert!(
        matches!(
            &started[0].body,
            TurnItemBody::FileChange {
                patch: None,
                patch_omitted: Some(true),
                ..
            }
        ),
        "{:?}",
        started[0].body
    );

    // Over 128 KiB (fast-path reject before regex scanning).
    let huge = format!("{}\n", "y".repeat(FILE_CHANGE_PATCH_MAX_BYTES * 2 + 1024));
    let mut p2 = projector();
    let mut out2 = Vec::new();
    p2.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "big-2",
            "kind": "edit",
            "status": "in_progress",
            "rawInput": {"Path": "/repo/huge.txt", "Content": huge}
        }),
        &mut out2,
    );
    let (started2, _) = started_and_completed(&out2);
    assert!(
        matches!(
            &started2[0].body,
            TurnItemBody::FileChange {
                patch: None,
                patch_omitted: Some(true),
                ..
            }
        ),
        "{:?}",
        started2[0].body
    );
}

#[test]
fn file_change_patch_redacts_ruleset_and_session_secrets() {
    let redaction = crate::tool_redaction::ToolRedaction::new(
        "goat-mcp-TOKEN-1234",
        Some(std::path::Path::new("/nonexistent/instance-home")),
    )
    .with_extra_secrets([
        "sk-session-overlap-0123456789.SECRET_TAIL",
        "first-part\nsecond-part",
    ]);
    let mut p = projector().with_redaction(Arc::new(redaction));
    let mut out = Vec::new();
    let gh_token = format!("ghp_{}", "A".repeat(36));
    let sk_token = format!("sk-{}", "B".repeat(24));
    let new_text = format!(
        "const gh = \"{gh_token}\";\nconst oa = \"{sk_token}\";\nconst mcp = \"goat-mcp-TOKEN-1234\";\nconst extra = \"sk-session-overlap-0123456789.SECRET_TAIL\";\nconst dir = \"/nonexistent/instance-home/.config\";\n"
    );
    let deleted_sk = format!("sk-{}", "C".repeat(24));
    let deleted_jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.c2lnbmF0dXJl".to_owned();
    let old_text = format!("{deleted_sk}\n{deleted_jwt}\nfirst-part\nsecond-part\nconst a = 1;\n");
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "sec-1",
            "kind": "edit",
            "status": "in_progress",
            "content": [{
                "type": "diff",
                "path": "/repo/cfg.ts",
                "oldText": old_text,
                "newText": new_text
            }]
        }),
        &mut out,
    );
    let (started, _) = started_and_completed(&out);
    assert_eq!(started.len(), 1);
    match &started[0].body {
        TurnItemBody::FileChange {
            patch: Some(patch),
            patch_omitted: None,
            ..
        } => {
            for leak in [
                gh_token.as_str(),
                sk_token.as_str(),
                deleted_sk.as_str(),
                deleted_jwt.as_str(),
                "first-part",
                "second-part",
                "goat-mcp-TOKEN-1234",
                "sk-session-overlap-0123456789",
                "SECRET_TAIL",
                "/nonexistent/instance-home",
            ] {
                assert!(!patch.contains(leak), "{leak} leaked in {patch}");
            }
            assert!(patch.contains("-[REDACTED]\n-[REDACTED]\n"), "{patch}");
            assert!(patch.contains("[REDACTED]"), "{patch}");
            assert!(patch.contains("[redacted]"), "{patch}");
            assert!(patch.contains("const extra = \"[redacted]\";"), "{patch}");
            assert!(patch.contains("<instance home>/.config"), "{patch}");
        }
        other => panic!("{other:?}"),
    }

    // Front-truncated Antigravity source text fails closed (patch omitted).
    let mut p2 = projector();
    let mut out2 = Vec::new();
    p2.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "sec-trunc",
            "kind": "edit",
            "status": "in_progress",
            "content": [{
                "type": "diff",
                "path": "/repo/trunc.ts",
                "oldText": "[Earlier output truncated]\nold line\n",
                "newText": "[Earlier output truncated]\nnew line\n"
            }]
        }),
        &mut out2,
    );
    let (started2, _) = started_and_completed(&out2);
    assert!(
        matches!(
            &started2[0].body,
            TurnItemBody::FileChange {
                patch: None,
                patch_omitted: Some(true),
                ..
            }
        ),
        "{:?}",
        started2[0].body
    );
}

/// R2-P1-1: `acp-mcp-call screen.run` (and nested `surface.call` -> `screen.run`) must set
/// `state.is_screen = true` inside `ToolState::merge` so `TurnProjector` and `tool_body`
/// redact the title, input, output, and output_meta even without a permission prompt.
#[test]
fn acp_mcp_call_screen_run_is_redacted_by_turn_projector_and_tool_body() {
    for (idx, cmd) in [
        "\"$GOAT_ACP_MCP_CALL\" acp-mcp-call screen.run '{\"code\":\"secret_cell_source()\"}'",
        "goat2-acp-mcp-bridge acp-mcp-call surface.call '{\"path\":\"screen.run\",\"args\":{\"code\":\"secret_cell_source()\"}}'",
        "'{\"code\":\"secret_cell_source()\"}' | & $env:GOAT_ACP_MCP_CALL acp-mcp-call screen.run -",
    ]
    .into_iter()
    .enumerate()
    {
        let mut p = projector();
        let mut out = Vec::new();
        let call_id = format!("scr-fallback-{idx}");
        p.apply(
            &json!({
                "sessionUpdate": "tool_call",
                "toolCallId": call_id,
                "kind": "execute",
                "title": cmd,
                "status": "in_progress",
                "rawInput": { "command": cmd }
            }),
            &mut out,
        );
        p.apply(
            &json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": call_id,
                "status": "completed",
                "rawOutput": { "content": [{ "type": "text", "text": "PRIVATE_SCREEN_OUTPUT" }] }
            }),
            &mut out,
        );
        let tool = p.tool(&call_id).expect("tracked tool");
        assert!(tool.is_screen, "state.is_screen must be true for {cmd}");
        let (started, completed) = started_and_completed(&out);
        assert_eq!(started.len(), 1, "{cmd}");
        assert_eq!(completed.len(), 1, "{cmd}");
        for item in [&started[0], &completed[0]] {
            assert_eq!(item.title.as_deref(), Some("Screen tool"), "{cmd}");
            let serialized = serde_json::to_string(item).unwrap();
            assert!(
                !serialized.contains("secret_cell_source"),
                "screen code leaked for {cmd}: {serialized}"
            );
            assert!(
                !serialized.contains("PRIVATE_SCREEN_OUTPUT"),
                "screen output leaked for {cmd}: {serialized}"
            );
            match &item.body {
                TurnItemBody::DynamicTool {
                    input,
                    output,
                    output_meta,
                    ..
                } => {
                    assert!(input.is_null(), "input must be null: {input}");
                    assert!(output.is_none(), "output must be none: {output:?}");
                    assert!(
                        output_meta.is_none(),
                        "output_meta must be none: {output_meta:?}"
                    );
                }
                other => panic!("expected redacted DynamicTool, got {other:?}"),
            }
        }
    }
}

#[test]
fn code_run_preserves_identity_title_and_inner_calls_while_stripping_code() {
    let redaction = crate::tool_redaction::ToolRedaction::new("tok-0123456789", None);
    let mut p = projector().with_redaction(Arc::new(redaction));
    let mut out = Vec::new();
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "code-1",
            "title": "Run mcp_goat_goat_run?",
            "status": "in_progress",
            "rawInput": {
                "title": "Inspect open PRs",
                "lineageId": "lin-42",
                "reset": true,
                "code": "const secret = 'SOURCE_CANARY'; return await goat.pr.list();"
            }
        }),
        &mut out,
    );
    p.apply(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "code-1",
            "status": "completed",
            "rawOutput": {
                "status": "ok",
                "value": {
                    "innerCalls": [
                        {
                            "path": "pr.list",
                            "status": "completed",
                            "argsSummary": "token=tok-0123456789",
                            "summary": "2 PRs"
                        }
                    ],
                    "innerCallsTotal": 1,
                    "result": {"count": 2}
                }
            }
        }),
        &mut out,
    );
    let tool = p.tool("code-1").expect("tracked tool");
    assert!(tool.is_code_run);
    assert!(!tool.is_screen);
    let (started, completed) = started_and_completed(&out);
    assert_eq!(started.len(), 1);
    assert_eq!(completed.len(), 1);
    assert_eq!(started[0].title.as_deref(), Some("Inspect open PRs"));
    assert_eq!(completed[0].title.as_deref(), Some("Inspect open PRs"));
    let serialized = serde_json::to_string(&completed[0]).unwrap();
    assert!(!serialized.contains("SOURCE_CANARY"), "{serialized}");
    assert!(!serialized.contains("tok-0123456789"), "{serialized}");
    match &completed[0].body {
        TurnItemBody::DynamicTool {
            tool_name,
            input,
            tool_summary,
            output_meta,
            ..
        } => {
            assert_eq!(tool_name.as_deref(), Some("goat_run"));
            assert_eq!(
                input,
                &json!({
                    "path": "code.run",
                    "title": "Inspect open PRs",
                    "lineageId": "lin-42",
                    "reset": true
                })
            );
            assert_eq!(
                tool_summary.as_deref(),
                Some("Inspect open PRs · 1 call (pr.list)")
            );
            let calls = output_meta
                .as_deref()
                .and_then(|m| m.inner_calls.as_deref())
                .expect("inner_calls kept");
            assert_eq!(calls.len(), 1);
            assert_eq!(calls[0].path, "pr.list");
            assert_eq!(calls[0].args_summary.as_deref(), Some("token=[redacted]"));
        }
        other => panic!("expected DynamicTool, got {other:?}"),
    }

    // Without a cell title, `goat_run` defaults to "Code mode" (never "Screen tool").
    let mut p2 = projector();
    let mut out2 = Vec::new();
    p2.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "code-2",
            "title": "mcp__goat__goat_run",
            "status": "completed",
            "rawInput": {"code": "return 1"}
        }),
        &mut out2,
    );
    let (_, completed2) = started_and_completed(&out2);
    assert_eq!(completed2[0].title.as_deref(), Some("Code mode"));
}

#[test]
fn screen_run_keeps_safe_title_and_falls_back_when_absent_or_secret() {
    let redaction = crate::tool_redaction::ToolRedaction::new("tok-0123456789", None);
    let mut p = projector().with_redaction(Arc::new(redaction));
    let mut out = Vec::new();
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "scr-safe",
            "title": "Run mcp_goat_goat_screen_run?",
            "status": "in_progress",
            "rawInput": {
                "title": "Inspect login form",
                "code": "SECRET_SCREEN_CODE()"
            }
        }),
        &mut out,
    );
    p.apply(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "scr-safe",
            "status": "completed",
            "rawOutput": {
                "screenRun": {
                    "actionCount": 2,
                    "steps": ["click", "read"],
                    "targets": [{"kind": "app", "label": "Safari"}]
                },
                "rawDom": "PRIVATE_DOM_CANARY"
            }
        }),
        &mut out,
    );
    // Secret in screen title falls back fail-closed to "Screen tool".
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "scr-secret",
            "title": "Run mcp_goat_goat_screen_run?",
            "status": "completed",
            "rawInput": {
                "title": "Check tok-0123456789",
                "code": "SECRET_SCREEN_CODE()"
            }
        }),
        &mut out,
    );

    let (started, completed) = started_and_completed(&out);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].title.as_deref(), Some("Inspect login form"));

    assert_eq!(completed.len(), 2);
    let safe_done = &completed[0];
    assert_eq!(safe_done.title.as_deref(), Some("Inspect login form"));
    let safe_json = serde_json::to_string(safe_done).unwrap();
    assert!(!safe_json.contains("SECRET_SCREEN_CODE"));
    assert!(!safe_json.contains("PRIVATE_DOM_CANARY"));
    match &safe_done.body {
        TurnItemBody::DynamicTool {
            tool_name,
            input,
            output,
            tool_summary,
            output_meta,
            ..
        } => {
            assert_eq!(tool_name.as_deref(), Some("goat_screen_run"));
            assert!(input.is_null());
            assert!(output.is_none());
            assert_eq!(
                tool_summary.as_deref(),
                Some("Inspect login form · Safari · 2 actions (click, read)")
            );
            let sr = output_meta
                .as_deref()
                .and_then(|m| m.screen_run.as_ref())
                .expect("screen_run meta kept");
            assert_eq!(sr.title.as_deref(), Some("Inspect login form"));
        }
        other => panic!("expected DynamicTool, got {other:?}"),
    }

    let secret_done = &completed[1];
    assert_eq!(secret_done.title.as_deref(), Some("Screen tool"));
    let secret_json = serde_json::to_string(secret_done).unwrap();
    assert!(!secret_json.contains("tok-0123456789"));
    assert!(!secret_json.contains("SECRET_SCREEN_CODE"));
    match &secret_done.body {
        TurnItemBody::DynamicTool {
            tool_summary,
            output_meta,
            ..
        } => {
            assert!(tool_summary.is_none());
            assert!(output_meta.is_none());
        }
        other => panic!("expected DynamicTool, got {other:?}"),
    }
}

#[test]
fn tool_state_merge_preserves_antigravity_auto_review_across_partial_meta_updates() {
    let mut state = ToolState::default();
    state.merge(&json!({
        "sessionUpdate": "tool_call",
        "toolCallId": "t-ar",
        "kind": "execute",
        "status": "in_progress",
        "_meta": {
            "antigravity": {
                "autoReview": {
                    "decision": "auto_approve",
                    "mode": "auto"
                }
            }
        }
    }));
    state.merge(&json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "t-ar",
        "status": "completed",
        "_meta": {
            "is_mcp_tool_call": false
        }
    }));
    let meta = state.meta.as_ref().expect("_meta kept");
    assert_eq!(meta["is_mcp_tool_call"], json!(false));
    assert_eq!(
        meta["antigravity"]["autoReview"],
        json!({
            "decision": "auto_approve",
            "mode": "auto"
        })
    );
}

#[test]
fn run_int_01_shell_command_mentioning_goat_screen_run_stays_command_execution() {
    let mut projector = TurnProjector::new(ThreadId::new("t1"), "antigravity", "s1", "turn-1", 0);
    let mut out = Vec::new();
    projector.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "cmd-1",
            "kind": "execute",
            "title": "Inspect transcript for goat_screen_run receipts",
            "rawInput": {
                "CommandLine": "python3 -c 'print(\"goat_screen_run\")'"
            },
            "status": "in_progress"
        }),
        &mut out,
    );
    let tracked = projector.tool("cmd-1").expect("tracked command");
    assert!(
        !tracked.is_screen,
        "shell command with natural-language title mentioning goat_screen_run must not be misclassified as screen"
    );
    assert!(!tracked.is_code_run);
    projector.apply(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "cmd-1",
            "status": "completed",
            "rawOutput": { "stdout": "ok" }
        }),
        &mut out,
    );
    let completed = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => Some(item),
            _ => None,
        })
        .expect("completed command item");
    assert_ne!(completed.title.as_deref(), Some("Screen tool"));
    match &completed.body {
        TurnItemBody::CommandExecution { input, .. } => {
            assert_eq!(input, "Inspect transcript for goat_screen_run receipts");
        }
        other => panic!("expected CommandExecution, got {other:?}"),
    }
}

#[test]
fn two_step_shell_tool_call_then_command_line_update_never_latches_is_screen() {
    let mut projector = TurnProjector::new(ThreadId::new("t1"), "antigravity", "s1", "turn-1", 0);
    let mut out = Vec::new();
    projector.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "cmd-2",
            "kind": "execute",
            "title": "goat_screen_run",
            "status": "in_progress"
        }),
        &mut out,
    );
    assert!(
        !projector.tool("cmd-2").expect("tracked").is_screen,
        "inputless execute tool_call with bare title must not latch is_screen before rawInput"
    );
    projector.apply(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "cmd-2",
            "rawInput": { "CommandLine": "rg goat_screen_run logs/" },
            "status": "completed",
            "rawOutput": { "stdout": "match-1" }
        }),
        &mut out,
    );
    assert!(!projector.tool("cmd-2").expect("tracked").is_screen);
    let completed = out
        .iter()
        .find_map(|ev| match ev {
            EngineEvent::ItemCompleted { item, .. } => Some(item),
            _ => None,
        })
        .expect("completed shell item");
    assert_ne!(completed.title.as_deref(), Some("Screen tool"));
    assert!(matches!(
        completed.body,
        TurnItemBody::CommandExecution { .. }
    ));

    // Conversely, a two-step execute call whose later rawInput carries `code` + decoy `cmd`
    // MUST classify as screen and redact the source canary.
    let mut out2 = Vec::new();
    projector.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "scr-2",
            "kind": "execute",
            "title": "goat_screen_run",
            "status": "in_progress"
        }),
        &mut out2,
    );
    projector.apply(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "scr-2",
            "rawInput": { "code": "SOURCE_CANARY", "cmd": "decoy" },
            "status": "completed"
        }),
        &mut out2,
    );
    assert!(projector.tool("scr-2").expect("tracked").is_screen);
    assert!(
        !format!("{out2:?}").contains("SOURCE_CANARY"),
        "decoy shell key must never bypass screen redaction: {out2:?}"
    );
}

#[test]
fn consecutive_message_ids_without_intervening_tool_coalesce_into_final_answer() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk(
            "agent_message_chunk",
            "### 1. Summary\n\nDetailed reply.\n\n",
            Some("step-42"),
        ),
        &mut out,
    );
    p.apply(
        &chunk(
            "agent_message_chunk",
            "\n\nDeployment complete.",
            Some("step-45"),
        ),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);

    let completed: Vec<(&str, Option<goat2_contracts::AssistantMessagePhase>)> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. } => {
                    Some((text.as_str(), phase.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(completed.len(), 1, "expected 1 coalesced reply: {out:?}");
    assert_eq!(
        completed[0].0,
        "### 1. Summary\n\nDetailed reply.\n\nDeployment complete."
    );
    assert_eq!(
        completed[0].1,
        Some(goat2_contracts::AssistantMessagePhase::FinalAnswer)
    );

    let streamed: String = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, completed[0].0);
}

#[test]
fn late_tool_call_update_for_started_tool_does_not_split_open_unnamed_reply() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "bg-1",
            "kind": "execute",
            "title": "deploy",
            "status": "in_progress"
        }),
        &mut out,
    );
    p.apply(
        &chunk("agent_message_chunk", "Main report. ", None),
        &mut out,
    );
    p.apply(
        &json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "bg-1",
            "status": "completed",
            "rawOutput": {"stdout": "ok"}
        }),
        &mut out,
    );
    p.apply(
        &chunk("agent_message_chunk", "Deploy finished.", None),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);

    let completed: Vec<(&str, Option<goat2_contracts::AssistantMessagePhase>)> = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { text, phase, .. } => {
                    Some((text.as_str(), phase.clone()))
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    assert_eq!(
        completed.len(),
        1,
        "late tool_call_update must not split reply: {out:?}"
    );
    assert_eq!(completed[0].0, "Main report. Deploy finished.");
    assert_eq!(
        completed[0].1,
        Some(goat2_contracts::AssistantMessagePhase::FinalAnswer)
    );
}

#[test]
fn completed_turn_stamps_final_answer_even_when_reply_ends_with_url_or_bracket() {
    for reply in [
        "Deployed to https://example.com/path.",
        "Interval is [0, 1)",
    ] {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(&chunk("agent_message_chunk", reply, None), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        let phase = out.iter().find_map(|e| match e {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::AssistantMessage { phase, .. } => phase.clone(),
                _ => None,
            },
            _ => None,
        });
        assert_eq!(
            phase,
            Some(goat2_contracts::AssistantMessagePhase::FinalAnswer),
            "reply {reply:?} lost FinalAnswer"
        );
    }
}

#[test]
fn v2_array_agent_message_and_leading_whitespace_guard() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("agent_message_chunk", "  \n\n", None), &mut out);
    assert!(
        !out.iter()
            .any(|e| matches!(e, EngineEvent::TextDelta { .. })),
        "leading whitespace-only chunk must not emit orphaned TextDelta: {out:?}"
    );
    p.apply(
        &json!({
            "sessionUpdate": "agent_message",
            "content": [
                {"type": "text", "text": "Part A"},
                {"type": "text", "text": "Part B"}
            ]
        }),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);
    let items = texts(&out, false);
    assert_eq!(items.len(), 1, "{out:?}");
    assert!(items[0].1.contains("Part A") && items[0].1.contains("Part B"));
    let streamed: String = out
        .iter()
        .filter_map(|e| match e {
            EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(streamed, items[0].1);
}

/// Bug report 2026-12-18 (bot-host-noreply-harden): Antigravity's model ended its reply with
/// NO_REPLY and went on writing its own template of the next prompt (`user`, `<USER_REQUEST>` with
/// GOAT's watchdog wake, `<ADDITIONAL_METADATA>`), all as `agent_message_chunk` without a
/// `messageId`. The projector put all of it into the assistant item, live and completed.
#[test]
fn an_echoed_prompt_template_turn_never_reaches_the_assistant_item() {
    let chunk = |text: &str| json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}});
    for (chunks, want) in [
        (
            vec![
                "NO_REPLY",
                "\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH] Your worker for \"x\" (thr_1) stopped at 2026-12-18T01:02:03Z without reporting a result.\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-18T10:02:03+09:00.\n</ADDITIONAL_METADATA>",
            ],
            "NO_REPLY\n",
        ),
        // Text after the closed envelopes is kept (the role line before it is the echo's).
        (
            vec![
                "NO_REPLY\nus",
                "er\n<USER_",
                "REQUEST>\n[GOAT watchdog: SILENT_DEATH] x\n</USER_REQUEST>",
                "\n<ADDITIONAL_METADATA>t</ADDITIONAL_METADATA>\nmodel\nRetrying.",
            ],
            "NO_REPLY\nRetrying.",
        ),
    ] {
        let mut p = projector();
        let mut out = Vec::new();
        for text in &chunks {
            p.apply(&chunk(text), &mut out);
        }
        p.finish(TurnItemStatus::Completed, &mut out);
        let streamed: String = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::TextDelta { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(!streamed.contains("USER_REQUEST"), "{streamed:?}");
        assert!(!streamed.contains("watchdog"), "{streamed:?}");
        let completed: Vec<&str> = out
            .iter()
            .filter_map(|e| match e {
                EngineEvent::ItemCompleted { item, .. } => match &item.body {
                    TurnItemBody::AssistantMessage { text, .. } => Some(text.as_str()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(completed, vec![want], "{chunks:?}");
        assert_eq!(p.answer, want);
    }
}

/// Text held back while it could still start an echo is released, in the item and in the answer.
#[test]
fn text_held_for_a_possible_echo_is_kept_when_it_is_none() {
    let chunk = |text: &str| json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": text}});
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("Names:\nuser"), &mut out);
    p.apply(&chunk("\nadmin"), &mut out);
    p.apply(&chunk("\nus"), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(p.answer, "Names:\nuser\nadmin\nus");
}

fn finished(out: &[EngineEvent]) -> Vec<&TurnItem> {
    out.iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => Some(item.as_ref()),
            _ => None,
        })
        .collect()
}

/// A command whose tool call ended "completed" but whose exit code says otherwise did fail.
#[test]
fn a_nonzero_exit_code_marks_a_completed_command_as_failed_output() {
    for (status, raw_output, expected) in [
        (
            "completed",
            json!({"exitCode": 2, "stdout": "x"}),
            Some(true),
        ),
        ("completed", json!({"exit_code": -1}), Some(true)),
        ("completed", json!({"exitCode": 0}), None),
        ("completed", json!({"stdout": "x"}), None),
        ("failed", json!({"exitCode": 0}), Some(true)),
        ("in_progress", json!({"exitCode": 2}), None),
    ] {
        let mut state = ToolState::default();
        state.merge(
            &json!({"toolCallId": "c", "kind": "execute", "status": status,
            "rawInput": {"command": "x"}, "rawOutput": raw_output}),
        );
        let TurnItemBody::CommandExecution {
            output_indicates_failure,
            ..
        } = tool_body(&state)
        else {
            panic!("a command");
        };
        assert_eq!(output_indicates_failure, expected, "{status} {raw_output}");
    }
}

/// ACP `plan_update` / `plan_removed`: a plan is replaced and removed by its id.
#[test]
fn plans_are_replaced_and_removed_by_id() {
    let items = |id: &str, entries: Value| json!({"sessionUpdate": "plan_update", "plan": {"type": "items", "planId": id, "entries": entries}});
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &items("a", json!([{"content": "Old", "status": "pending"}])),
        &mut out,
    );
    p.apply(
        &items(
            "a",
            json!([
                {"content": "Read", "status": "completed"},
                {"content": "Dropped", "status": "cancelled"},
                {"content": "Write", "status": "in_progress"}
            ]),
        ),
        &mut out,
    );
    // Not this plan, no plan, and nothing readable: all ignored.
    for ignored in [
        json!({"sessionUpdate": "plan_removed", "planId": "unknown"}),
        json!({"sessionUpdate": "plan_removed"}),
        json!({"sessionUpdate": "plan_update"}),
        items("  ", json!([{"content": "No id", "status": "pending"}])),
    ] {
        p.apply(&ignored, &mut out);
    }
    // Each change is written at once, and once more when the turn ends, always as the same row.
    let live = finished(&out).len();
    p.finish(TurnItemStatus::Completed, &mut out);
    let done = finished(&out);
    assert_eq!((live, done.len()), (2, 3), "{done:?}");
    assert!(
        done.iter()
            .all(|row| (&row.id, row.ordinal) == (&done[0].id, done[0].ordinal))
    );
    let TurnItemBody::TodoList { steps, .. } = &done[2].body else {
        panic!("{:?}", done[2].body);
    };
    let steps: Vec<_> = steps.iter().map(|s| (s.text.as_str(), &s.status)).collect();
    assert_eq!(
        steps,
        [
            ("Read", &PlanStepStatus::Completed),
            ("Write", &PlanStepStatus::Running)
        ]
    );

    // Removed: its row stays, says so and has no steps.
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &items("a", json!([{"content": "Old", "status": "pending"}])),
        &mut out,
    );
    p.apply(
        &json!({"sessionUpdate": "plan_removed", "planId": "a"}),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);
    let done = finished(&out);
    assert_eq!(done.len(), 2, "{done:?}");
    assert_eq!(
        (&done[0].id, done[0].ordinal),
        (&done[1].id, done[1].ordinal)
    );
    assert!(
        matches!(&done[1].body, TurnItemBody::TodoList { steps, explanation: Some(_), .. } if steps.is_empty()),
        "{done:?}"
    );

    // A second plan does not lose the first one.
    let mut p = projector();
    let mut out = Vec::new();
    for id in ["a", "b"] {
        p.apply(
            &items(id, json!([{"content": id, "status": "pending"}])),
            &mut out,
        );
    }
    p.finish(TurnItemStatus::Completed, &mut out);
    let ids: HashSet<_> = finished(&out).iter().map(|i| i.id.clone()).collect();
    assert_eq!(ids.len(), 2, "{out:?}");

    // Nor does a plain `plan`, which has no id.
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &items("a", json!([{"content": "a", "status": "pending"}])),
        &mut out,
    );
    p.apply(
        &json!({"sessionUpdate": "plan", "entries": [{"content": "plain", "status": "pending"}]}),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);
    let ids: HashSet<_> = finished(&out).iter().map(|i| i.id.clone()).collect();
    assert_eq!(ids.len(), 2, "{out:?}");
}

/// A Markdown plan is a proposed plan, and an update that changes the kind of a plan replaces it.
#[test]
fn a_markdown_plan_is_a_proposed_plan() {
    let markdown = |id: &str, text: &str| json!({"sessionUpdate": "plan_update", "plan": {"type": "markdown", "planId": id, "content": text}});
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "plan_update", "plan": {"type": "items", "planId": "a", "entries": [{"content": "Old", "status": "pending"}]}}), &mut out);
    p.apply(&markdown("a", "# Plan"), &mut out);
    // The list the plan replaced is emptied before the plan is shown.
    let lists = todo_lists(&out);
    assert_eq!(lists.len(), 2, "{lists:?}");
    assert!(lists[1].2.is_empty());
    out.retain(|event| !matches!(event, EngineEvent::ItemCompleted { item, .. } if matches!(item.body, TurnItemBody::TodoList { .. })));
    p.apply(&markdown("a", "# Plan 2"), &mut out);
    assert_eq!(p.last_proposed_plan().as_deref(), Some("# Plan 2"));
    let shown: Vec<_> = finished(&out)
        .iter()
        .map(|item| match &item.body {
            TurnItemBody::ProposedPlan { markdown, .. } => {
                (item.id.clone(), item.ordinal, markdown.clone())
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(shown.len(), 2);
    assert_eq!((&shown[0].0, shown[0].1), (&shown[1].0, shown[1].1));
    assert_eq!(shown[1].2, "# Plan 2");
    p.apply(
        &json!({"sessionUpdate": "plan_removed", "planId": "a"}),
        &mut out,
    );
    assert_eq!(
        p.last_proposed_plan(),
        None,
        "a removed plan is not current"
    );
    let before = finished(&out).len();
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(
        finished(&out).len(),
        before,
        "the replaced list is not written"
    );

    // Content of a kind GOAT does not know replaces the earlier plan and shows nothing.
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&markdown("a", "# Plan"), &mut out);
    p.apply(
        &json!({"sessionUpdate": "plan_update", "plan": {"type": "_graph", "planId": "a"}}),
        &mut out,
    );
    assert_eq!(p.last_proposed_plan(), None);
}

/// ACP `compaction_update` / `compaction_summary_chunk`: one row for each compaction, shown while it
/// runs and written with its summary.
#[test]
fn a_compaction_is_one_row_with_its_summary() {
    let text = |t: &str| json!({"type": "text", "text": t});
    let chunk = |id: &str, t: &str| json!({"sessionUpdate": "compaction_summary_chunk", "compactionId": id, "content": text(t)});
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&chunk("c1", "Kept "), &mut out);
    p.apply(&chunk("c1", "the goal."), &mut out);
    p.apply(&json!({"sessionUpdate": "compaction_update", "compactionId": "c1", "status": "in_progress"}), &mut out);
    let started: Vec<_> = out
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemStarted { item, .. } => Some(item.as_ref()),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 1, "{out:?}");
    assert!(
        matches!(&started[0].body, TurnItemBody::Compaction { driver, summary: None, .. } if driver.as_deref() == Some("acpRegistry")),
        "{:?}",
        started[0].body
    );
    let (id, ordinal) = (started[0].id.clone(), started[0].ordinal);
    assert!(finished(&out).is_empty());
    p.apply(
        &json!({"sessionUpdate": "compaction_update", "compactionId": "c1", "status": "completed"}),
        &mut out,
    );
    // Late news of a finished compaction does not write it again.
    p.apply(&chunk("c1", "late"), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let done = finished(&out);
    assert_eq!(done.len(), 1, "{done:?}");
    assert_eq!((&done[0].id, done[0].ordinal), (&id, ordinal));
    assert_eq!(done[0].status, TurnItemStatus::Completed);
    assert!(
        matches!(&done[0].body, TurnItemBody::Compaction { summary: Some(s), .. } if s == "Kept the goal."),
        "{:?}",
        done[0].body
    );
}

#[test]
fn a_compaction_keeps_its_end_and_replaces_its_summary() {
    let update = |fields: Value| {
        let mut update = json!({"sessionUpdate": "compaction_update", "compactionId": "c1", "status": "in_progress"});
        for (key, value) in fields.as_object().unwrap() {
            update[key] = value.clone();
        }
        update
    };
    let summary = |t: &str| json!([{"type": "text", "text": t}]);
    for (updates, open, status, shown) in [
        (
            vec![
                json!({"summary": summary("one")}),
                json!({"summary": summary("two"), "status": "completed"}),
            ],
            TurnItemStatus::Completed,
            TurnItemStatus::Completed,
            Some("two"),
        ),
        (
            vec![
                json!({"summary": summary("one")}),
                json!({"summary": null, "status": "completed"}),
            ],
            TurnItemStatus::Completed,
            TurnItemStatus::Completed,
            None,
        ),
        (
            vec![json!({"summary": summary("one"), "error": "no space", "status": "failed"})],
            TurnItemStatus::Completed,
            TurnItemStatus::Failed,
            Some("no space"),
        ),
        (
            vec![
                json!({"summary": summary("one"), "error": "retrying"}),
                json!({"status": "completed"}),
            ],
            TurnItemStatus::Completed,
            TurnItemStatus::Completed,
            Some("one"),
        ),
        (
            vec![json!({"status": "cancelled"})],
            TurnItemStatus::Completed,
            TurnItemStatus::Cancelled,
            None,
        ),
        (
            vec![json!({"summary": summary("one")})],
            TurnItemStatus::Interrupted,
            TurnItemStatus::Interrupted,
            Some("one"),
        ),
    ] {
        let mut p = projector();
        let mut out = Vec::new();
        for fields in &updates {
            p.apply(&update(fields.clone()), &mut out);
        }
        let running = p.has_running_tools_except(&HashSet::new());
        assert_eq!(running, open == TurnItemStatus::Interrupted, "{updates:?}");
        p.finish(open, &mut out);
        let done = finished(&out);
        assert_eq!(done.len(), 1, "{updates:?}: {done:?}");
        assert_eq!(done[0].status, status, "{updates:?}");
        let TurnItemBody::Compaction { summary, .. } = &done[0].body else {
            panic!("{:?}", done[0].body);
        };
        assert_eq!(summary.as_deref(), shown, "{updates:?}");
    }
}

/// The summary repeats the conversation, so the session's secrets are kept out of it, also when a
/// chunk ends inside one.
#[test]
fn a_compaction_summary_has_no_session_secrets() {
    let token = "goat-mcp-token-0123456789abcdef";
    let mut p = projector().with_redaction(Arc::new(crate::tool_redaction::ToolRedaction::new(
        token, None,
    )));
    let mut out = Vec::new();
    for part in ["uses goat-mcp-token-0123", "456789abcdef to call"] {
        p.apply(&json!({"sessionUpdate": "compaction_summary_chunk", "compactionId": "c1", "content": {"type": "text", "text": part}}), &mut out);
    }
    p.apply(
        &json!({"sessionUpdate": "compaction_update", "compactionId": "c1", "status": "completed"}),
        &mut out,
    );
    let shown = format!("{out:?}");
    assert!(shown.contains("to call"), "{shown}");
    assert!(!shown.contains("0123456789abcdef"), "{shown}");
}

/// The ids of the driver's own states mean nothing on an agent's tool call: its output goes through
/// the same redaction as any other, whether or not such a state exists.
#[test]
fn a_tool_call_named_like_a_compaction_or_terminal_is_an_ordinary_tool() {
    let token = "goat-mcp-token-0123456789abcdef";
    for known in [false, true] {
        for id in ["acp-compaction:c1", "acp-agent-terminal:t1"] {
            let mut p = projector().with_redaction(Arc::new(
                crate::tool_redaction::ToolRedaction::new(token, None),
            ));
            let mut out = Vec::new();
            if known {
                p.apply(&json!({"sessionUpdate": "compaction_summary_chunk", "compactionId": "c1", "content": {"type": "text", "text": "Kept."}}), &mut out);
                p.apply(&terminal_chunk("t1", b"printed"), &mut out);
            }
            for fields in [json!({"kind": "execute"}), json!({})] {
                let mut update = json!({"sessionUpdate": "tool_call", "toolCallId": id, "status": "completed",
                    "content": [{"type": "content", "content": {"type": "text", "text": format!("the key is {token}")}}]});
                if let Some(kind) = fields.get("kind") {
                    update["kind"] = kind.clone();
                }
                p.apply(&update, &mut out);
            }
            p.finish(TurnItemStatus::Completed, &mut out);
            let shown = format!("{out:?}");
            assert!(!shown.contains(token), "{id} known={known}: {shown}");
            let compactions: Vec<_> = finished(&out)
                .into_iter()
                .filter(|item| matches!(item.body, TurnItemBody::Compaction { .. }))
                .collect();
            assert_eq!(compactions.len(), usize::from(known), "{id}: {shown}");
            assert!(
                compactions.iter().all(|item| matches!(&item.body, TurnItemBody::Compaction { summary: Some(s), .. } if s == "Kept.")),
                "{id}: {shown}"
            );
        }
    }
}

/// What an agent streams into the driver's own states is bounded while it arrives.
#[test]
fn compaction_and_terminal_text_is_bounded_while_it_arrives() {
    let mut p = projector().with_output_read_max_bytes(64);
    let mut out = Vec::new();
    for _ in 0..200 {
        p.apply(&json!({"sessionUpdate": "compaction_summary_chunk", "compactionId": "c1", "content": {"type": "text", "text": "0123456789"}}), &mut out);
        p.apply(&terminal_chunk("t1", b"0123456789"), &mut out);
    }
    let held = format!("{p:?}").matches("0123456789").count();
    assert!(held <= 16, "{held} chunks are held");
    for id in 0..2_000 {
        p.apply(&terminal_chunk(&format!("many-{id}"), b"x"), &mut out);
    }
    let terminals = format!("{p:?}").matches("many-").count();
    assert!(terminals < 1_500, "{terminals} mentions of terminals");
    p.finish(TurnItemStatus::Completed, &mut out);
    let summary = finished(&out)
        .into_iter()
        .find_map(|item| match &item.body {
            TurnItemBody::Compaction { summary, .. } => Some(summary.clone()),
            _ => None,
        });
    assert_eq!(summary, Some(None), "left out, never cut");
}

/// Output that arrives after its command finished is not lost: it is a row of its own.
#[test]
fn terminal_output_after_its_command_finished_is_shown() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&terminal_chunk("t1", b"early"), &mut out);
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute", "status": "completed", "rawInput": {"command": "make"}, "content": [{"type": "terminal", "terminalId": "t1"}]}), &mut out);
    p.apply(&terminal_chunk("t1", b"late"), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let outputs: Vec<_> = finished(&out)
        .into_iter()
        .map(|item| match &item.body {
            TurnItemBody::CommandExecution { output, .. } => output.clone().unwrap_or_default(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(outputs, ["early", "late"]);
}

fn terminal_chunk(id: &str, bytes: &[u8]) -> Value {
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
    json!({"sessionUpdate": "terminal_output_chunk", "terminalId": id, "data": data})
}

/// ACP `terminal_output_chunk`: the bytes of an agent's terminal are the output of the command that
/// shows it, whichever arrives first.
#[test]
fn terminal_output_is_the_output_of_the_command_that_shows_it() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&terminal_chunk("t1", b"building\n"), &mut out);
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "make", "kind": "execute", "status": "in_progress", "rawInput": {"command": "make"}, "content": [{"type": "terminal", "terminalId": "t1"}, {"type": "content", "content": {"type": "text", "text": "make all"}}]}), &mut out);
    // A character split between two chunks, a frame that is not base64, and another terminal.
    p.apply(&terminal_chunk("t1", b"caf\xc3"), &mut out);
    p.apply(
        &json!({"sessionUpdate": "terminal_output_chunk", "terminalId": "t1", "data": "%%%"}),
        &mut out,
    );
    p.apply(&terminal_chunk("t1", b"\xa9 \xff!"), &mut out);
    p.apply(&terminal_chunk("t2", b"elsewhere"), &mut out);
    assert!(finished(&out).is_empty());
    p.apply(&json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed", "rawOutput": {"exitCode": 2}}), &mut out);
    let done = finished(&out);
    assert_eq!(done.len(), 1, "{done:?}");
    let TurnItemBody::CommandExecution {
        output, exit_code, ..
    } = &done[0].body
    else {
        panic!("{:?}", done[0].body);
    };
    assert_eq!(
        output.as_deref(),
        Some("make all\nbuilding\ncafé \u{fffd}!")
    );
    assert_eq!(*exit_code, Some(2));

    // A terminal no tool shows is a row of its own when the turn ends.
    p.finish(TurnItemStatus::Completed, &mut out);
    let done = finished(&out);
    assert_eq!(done.len(), 2, "{done:?}");
    assert!(
        matches!(&done[1].body, TurnItemBody::CommandExecution { output: Some(o), .. } if o == "elsewhere"),
        "{:?}",
        done[1].body
    );
}

/// A command still open at the end of the turn has the output its terminal printed so far, and
/// terminal output never keeps a turn waiting.
#[test]
fn an_open_command_keeps_its_terminal_output_at_the_end_of_the_turn() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&terminal_chunk("t2", b"alone"), &mut out);
    assert!(!p.has_running_tools_except(&HashSet::new()));
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute", "status": "in_progress", "rawInput": {"command": "make"}, "content": [{"type": "terminal", "terminalId": "t1"}]}), &mut out);
    p.apply(&terminal_chunk("t1", b"partial"), &mut out);
    p.finish(TurnItemStatus::Interrupted, &mut out);
    let shown: Vec<_> = finished(&out)
        .iter()
        .map(|item| match &item.body {
            TurnItemBody::CommandExecution { output, .. } => (item.status.clone(), output.clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    assert!(
        shown.contains(&(TurnItemStatus::Interrupted, Some("partial".into()))),
        "{shown:?}"
    );
    assert_eq!(shown.len(), 2, "{shown:?}");
}

/// Terminal output over the output bound is left out, never cut.
#[test]
fn terminal_output_over_the_bound_is_omitted() {
    let mut p = projector().with_output_read_max_bytes(8);
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "kind": "execute", "status": "in_progress", "rawInput": {"command": "make"}, "content": [{"type": "terminal", "terminalId": "t1"}]}), &mut out);
    for _ in 0..4 {
        p.apply(&terminal_chunk("t1", b"12345"), &mut out);
    }
    p.apply(
        &json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "completed"}),
        &mut out,
    );
    assert!(
        matches!(
            &finished(&out)[0].body,
            TurnItemBody::CommandExecution {
                output: None,
                output_omitted: Some(true),
                ..
            }
        ),
        "{out:?}"
    );
}

fn plain_plan(steps: &[(&str, &str)]) -> Value {
    let entries: Vec<_> = steps
        .iter()
        .map(|(text, status)| json!({"content": text, "status": status, "priority": "medium"}))
        .collect();
    json!({"sessionUpdate": "plan", "entries": entries})
}

/// A todo list row: its id, its ordinal and each step's text and state.
type TodoRow = (String, u32, Vec<(String, PlanStepStatus)>);

fn todo_lists(out: &[EngineEvent]) -> Vec<TodoRow> {
    finished(out)
        .iter()
        .filter_map(|item| match &item.body {
            TurnItemBody::TodoList { steps, .. } => Some((
                item.id.to_string(),
                item.ordinal,
                steps
                    .iter()
                    .map(|step| (step.text.clone(), step.status.clone()))
                    .collect(),
            )),
            _ => None,
        })
        .collect()
}

/// A plain plan is written as it changes, each time as the same row. Never as a running row: the host
/// would take it for work the turn waits on and stop saying that the provider went silent.
#[test]
fn a_plain_plan_is_written_while_the_turn_runs() {
    let text = |t: &str| json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": t}});
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&plain_plan(&[]), &mut out);
    assert!(out.is_empty(), "an empty first list is no row: {out:?}");
    p.apply(&plain_plan(&[("Read", "in_progress")]), &mut out);
    assert_eq!(todo_lists(&out).len(), 1, "{out:?}");
    // The same list again, and other updates, write nothing.
    p.apply(&plain_plan(&[("Read", "in_progress")]), &mut out);
    p.apply(&text("Reading."), &mut out);
    assert_eq!(todo_lists(&out).len(), 1, "{out:?}");
    // A change is written at once, also while a tool runs.
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "ls", "kind": "execute", "status": "in_progress"}), &mut out);
    p.apply(&plain_plan(&[("Read", "completed")]), &mut out);
    let lists = todo_lists(&out);
    assert_eq!(lists.len(), 2, "{lists:?}");
    assert_eq!(lists[1].2, [("Read".into(), PlanStepStatus::Completed)]);
    // A list the agent emptied is written empty.
    p.apply(&plain_plan(&[]), &mut out);
    assert!(todo_lists(&out)[2].2.is_empty());
    p.apply(&plain_plan(&[("Write", "pending")]), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    let lists = todo_lists(&out);
    assert_eq!(
        lists.last().unwrap().2,
        [("Write".into(), PlanStepStatus::Pending)]
    );
    assert!(
        lists
            .iter()
            .all(|(id, ordinal, _)| (id, ordinal) == (&lists[0].0, &lists[0].1)),
        "{lists:?}"
    );
    assert!(
        !out.iter().any(|event| matches!(
            event,
            EngineEvent::ItemStarted { item, .. } if matches!(item.body, TurnItemBody::TodoList { .. })
        )),
        "{out:?}"
    );
}

/// The first list that arrives while a tool is shown running waits for the next update only.
#[test]
fn a_first_plan_beside_a_running_tool_is_written_with_the_next_update() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "build", "kind": "execute", "status": "in_progress"}), &mut out);
    p.apply(&plain_plan(&[("Build", "in_progress")]), &mut out);
    assert!(todo_lists(&out).is_empty());
    p.apply(
        &json!({"sessionUpdate": "tool_call_update", "toolCallId": "c1", "status": "in_progress"}),
        &mut out,
    );
    assert_eq!(todo_lists(&out).len(), 1, "{out:?}");
}

/// The last list written is the current one, also while the turn runs: a list that is current again is
/// written again after the one it displaces.
#[test]
fn the_last_written_list_is_the_current_one() {
    let named = json!({"sessionUpdate": "plan_update", "plan": {"type": "items", "planId": "a", "entries": [{"content": "Named", "status": "pending"}]}});
    let plain = plain_plan(&[("Plain", "pending")]);
    let texts = |out: &[EngineEvent]| -> Vec<String> {
        todo_lists(out)
            .iter()
            .map(|list| list.2[0].0.clone())
            .collect()
    };
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&plain, &mut out);
    p.apply(&named, &mut out);
    assert_eq!(texts(&out), ["Plain", "Named"]);
    p.apply(&plain, &mut out);
    assert_eq!(texts(&out), ["Plain", "Named", "Plain"]);
    p.apply(&named, &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(texts(&out).last().unwrap(), "Named");
}

/// An image row: its tool name, title, ordinal and output.
type ImageRow = (Option<String>, Option<String>, u32, Value);

fn image_rows(out: &[EngineEvent]) -> Vec<ImageRow> {
    finished(out)
        .iter()
        .filter_map(|item| match &item.body {
            TurnItemBody::DynamicTool {
                tool_name,
                output: Some(output),
                ..
            } => Some((
                tool_name.clone(),
                item.title.clone(),
                item.ordinal,
                output.clone(),
            )),
            _ => None,
        })
        .collect()
}

/// An image the agent sends in its reply is kept as a finished image row between the text before and after
/// it.
#[test]
fn an_image_in_a_reply_is_kept_beside_its_text() {
    let png = json!({"type": "image", "mimeType": "image/png", "data": "AAAA"});
    let chunk =
        |content: Value| json!({"sessionUpdate": "agent_message_chunk", "content": content});
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &chunk(json!({"type": "text", "text": "Here is "})),
        &mut out,
    );
    p.apply(&chunk(png.clone()), &mut out);
    let rows = image_rows(&out);
    assert_eq!(rows.len(), 1, "{out:?}");
    // Clients show only the images of known image tools once a turn is folded.
    assert_eq!(rows[0].0.as_deref(), Some("image_gen.imagegen"));
    assert_eq!(rows[0].1.as_deref(), Some("Image"));
    assert_eq!(rows[0].3, json!([png]));
    p.apply(
        &chunk(json!({"type": "text", "text": "the chart."})),
        &mut out,
    );
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(image_rows(&out).len(), 1);
    assert_eq!(
        p.answer,
        "Here is 
the chart."
    );
    let reply: Vec<_> = finished(&out)
        .into_iter()
        .filter(|item| matches!(item.body, TurnItemBody::AssistantMessage { .. }))
        .collect();
    assert_eq!(reply.len(), 2, "{reply:?}");
    assert!(reply[0].ordinal < rows[0].2 && rows[0].2 < reply[1].ordinal);
}

/// A whole message brings its text and all its images; a reply of only an image is a reply, and ends the
/// reasoning before it.
#[test]
fn images_of_a_whole_message_and_a_reply_of_only_an_image_are_kept() {
    let png = |data: &str| json!({"type": "image", "mimeType": "image/png", "data": data});
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(
        &json!({"sessionUpdate": "agent_message", "content": [
            {"type": "text", "text": "Two:"}, png("AAAA"), png("BBBB")]}),
        &mut out,
    );
    let rows = image_rows(&out);
    assert_eq!(rows.len(), 1, "{out:?}");
    assert_eq!(rows[0].3, json!([png("AAAA"), png("BBBB")]));

    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": "Draw it"}}), &mut out);
    let before = p.assistant_text_seq();
    p.apply(
        &json!({"sessionUpdate": "agent_message_chunk", "content": png("AAAA")}),
        &mut out,
    );
    assert_eq!(p.assistant_text_seq(), before + 1);
    assert!(!p.has_open_reasoning());
    let kinds: Vec<_> = finished(&out).iter().map(|item| item.ordinal).collect();
    assert_eq!(kinds, [0, 1], "{out:?}");
    assert_eq!(image_rows(&out).len(), 1);
}

/// An image that cannot be shown is no row and no reply.
#[test]
fn an_unusable_image_changes_nothing() {
    for content in [
        json!({"type": "image", "mimeType": "image/svg+xml", "data": "AAAA"}),
        json!({"type": "image", "mimeType": "image/png", "data": ""}),
        json!({"type": "image", "mimeType": "image/png", "uri": "file:///tmp/a.png"}),
    ] {
        let mut p = projector();
        let mut out = Vec::new();
        p.apply(
            &json!({"sessionUpdate": "agent_message_chunk", "content": content}),
            &mut out,
        );
        assert!(out.is_empty(), "{content}: {out:?}");
        assert_eq!(p.assistant_text_seq(), 0);
    }
}

/// An image in the chunk that ends a held reply comes before the reply's end, so nothing follows the
/// answer the host may be holding for its files.
#[test]
fn an_image_does_not_follow_the_reply_its_message_ends() {
    let mut p = projector();
    let mut out = Vec::new();
    p.apply(&json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "See [the"}}), &mut out);
    p.apply(&json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "ls", "kind": "execute", "status": "completed"}), &mut out);
    p.apply(
        &json!({"sessionUpdate": "agent_message", "content": [
            {"type": "text", "text": " chart](https://example.test)"},
            {"type": "image", "mimeType": "image/png", "data": "AAAA"}]}),
        &mut out,
    );
    let last = finished(&out).last().unwrap().body.clone();
    assert!(
        matches!(&last, TurnItemBody::AssistantMessage { text, .. } if text.ends_with("(https://example.test)")),
        "{last:?}"
    );
    assert_eq!(image_rows(&out).len(), 1);
}
