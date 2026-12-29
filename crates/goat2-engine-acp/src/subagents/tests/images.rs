//! Images in the messages of a subagent.

use super::*;

fn png(data: &str) -> Value {
    json!({"type": "image", "mimeType": "image/png", "data": data})
}

fn message(id: &str, content: Value) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "messageId": id, "content": content})
}

fn launch() -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": "toolu_1", "name": "Agent", "status": "in_progress", "rawInput": {"prompt": "draw", "description": "Artist"}})
}

fn delegation() -> Value {
    json!({"sessionId": "child-s", "update": {"sessionUpdate": "session_message", "messageId": "toolu_1", "senderSessionId": "root", "content": [{"type": "text", "text": "draw"}]}})
}

fn ended() -> Value {
    json!({"sessionId": "root", "update": {"sessionUpdate": "subagent_update", "sessionId": "child-s", "state": {"state": "idle", "stopReason": "end_turn"}}})
}

fn image_rows(out: &[EngineEvent]) -> Vec<(String, TurnItem, Value)> {
    out.iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { turn_id, item, .. } => match &item.body {
                TurnItemBody::DynamicTool {
                    output: Some(output),
                    ..
                } => Some((turn_id.clone(), (**item).clone(), output.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The image is a row of the turn, whether the child was known when it came or not, and the parent's
/// own reply goes on around it.
#[test]
fn an_image_of_a_subagent_is_a_row_of_the_turn() {
    for early in [false, true] {
        let flavor = flavor("claude-acp");
        let mut tracker = tracker();
        let mut projector = projector();
        let mut out = Vec::new();
        projector.apply(
            &message("root", json!({"type": "text", "text": "The parent "})),
            &mut out,
        );
        let seq = projector.assistant_text_seq();
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut projector,
        });
        tracker.root_tool(&flavor, true, &launch(), &mut turn, &mut out);
        let image = message("m1", png("AAAA"));
        let bound = flavor
            .extract_subagent_session_event(&delegation())
            .unwrap();
        if early {
            tracker.child_update(&flavor, true, "child-s", &image, &mut turn, &mut out);
            assert!(image_rows(&out).is_empty());
            tracker.session_event(&flavor, bound, &mut turn, &mut out);
        } else {
            tracker.session_event(&flavor, bound, &mut turn, &mut out);
            tracker.child_update(&flavor, true, "child-s", &image, &mut turn, &mut out);
        }
        let rows = image_rows(&out);
        assert_eq!(rows.len(), 1, "early: {early}: {out:?}");
        assert_eq!(rows[0].0, "turn-1");
        assert_eq!(rows[0].2, json!([png("AAAA")]));
        assert_eq!(
            rows[0].1.parent_item_id.as_ref().map(|id| id.as_str()),
            Some("turn-1:subagent:toolu_1")
        );
        // The whole message repeats the image and brings another one.
        let whole = json!({"sessionUpdate": "agent_message", "messageId": "m1", "content": [
            {"type": "text", "text": "Two charts"}, png("AAAA"), png("BBBB")]});
        tracker.child_update(&flavor, true, "child-s", &whole, &mut turn, &mut out);
        let rows = image_rows(&out);
        assert_eq!(rows.len(), 2, "{out:?}");
        assert_eq!(rows[1].2, json!([png("BBBB")]));
        assert_ne!(rows[0].1.id, rows[1].1.id);
        // A last message of only an image does not blank the child's report.
        let last =
            json!({"sessionUpdate": "agent_message", "messageId": "m2", "content": [png("CCCC")]});
        tracker.child_update(&flavor, true, "child-s", &last, &mut turn, &mut out);
        // Nor does one whose image cannot be shown.
        let unusable = json!({"sessionUpdate": "agent_message", "messageId": "m3", "content": [
            {"type": "image", "mimeType": "image/png", "uri": "file:///Users/sam/shot.png"}]});
        tracker.child_update(&flavor, true, "child-s", &unusable, &mut turn, &mut out);
        let end = flavor.extract_subagent_session_event(&ended()).unwrap();
        tracker.session_event(&flavor, end, &mut turn, &mut out);
        assert_eq!(image_rows(&out).len(), 3);
        assert_eq!(
            result_of(&subagent_items(&out)[0].1).as_deref(),
            Some("Two charts")
        );
        assert_eq!(
            projector.assistant_text_seq(),
            seq,
            "no reply of the parent"
        );
    }
}

/// A subagent that outlives its turn still shows its image, in that turn.
#[test]
fn an_image_after_the_turn_belongs_to_the_turn_that_started_the_subagent() {
    let flavor = flavor("claude-acp");
    let mut tracker = tracker();
    let mut first = projector();
    let mut out = Vec::new();
    {
        let mut turn = Some(TurnRef {
            turn_id: "turn-1",
            projector: &mut first,
        });
        tracker.root_tool(&flavor, true, &launch(), &mut turn, &mut out);
        let bound = flavor
            .extract_subagent_session_event(&delegation())
            .unwrap();
        tracker.session_event(&flavor, bound, &mut turn, &mut out);
    }
    tracker.turn_settled(&flavor, "turn-1", true, false, &mut out);
    tracker.child_update(
        &flavor,
        true,
        "child-s",
        &message("m1", png("AAAA")),
        &mut None,
        &mut out,
    );
    let mut second = TurnProjector::new(
        ThreadId::new("thread-1"),
        "acpRegistry",
        "root",
        "turn-2",
        0,
    );
    let mut turn = Some(TurnRef {
        turn_id: "turn-2",
        projector: &mut second,
    });
    tracker.child_update(
        &flavor,
        true,
        "child-s",
        &message("m2", png("BBBB")),
        &mut turn,
        &mut out,
    );
    let rows = image_rows(&out);
    assert_eq!(rows.len(), 2, "{out:?}");
    assert!(rows.iter().all(|(turn_id, ..)| turn_id == "turn-1"));
    assert_eq!(second.next_ordinal(), 0);
}

/// An image sent as a link joins the child's text, and an unsafe one leaves no trace.
#[test]
fn a_linked_image_joins_the_text_of_the_subagent() {
    let flavor = flavor("claude-acp");
    let mut tracker = tracker();
    let mut projector = projector();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    tracker.root_tool(&flavor, true, &launch(), &mut turn, &mut out);
    let bound = flavor
        .extract_subagent_session_event(&delegation())
        .unwrap();
    tracker.session_event(&flavor, bound, &mut turn, &mut out);
    for content in [
        json!({"type": "text", "text": "The chart:"}),
        json!({"type": "image", "mimeType": "image/png", "uri": "https://img.example.com/a.png"}),
        json!({"type": "image", "mimeType": "image/png", "uri": "file:///Users/sam/b.png"}),
        json!({"type": "text", "text": "It grows."}),
    ] {
        tracker.child_update(
            &flavor,
            true,
            "child-s",
            &message("m1", content),
            &mut turn,
            &mut out,
        );
    }
    let end = flavor.extract_subagent_session_event(&ended()).unwrap();
    tracker.session_event(&flavor, end, &mut turn, &mut out);
    assert_eq!(
        result_of(&subagent_items(&out)[0].1).as_deref(),
        Some("The chart:\n\n![Image](https://img.example.com/a.png)\n\nIt grows.")
    );
    assert!(!format!("{out:?}").contains("sam"));
}

/// What unclaimed children send is bounded: over the bound the images are left out, never the text.
#[test]
fn images_of_unclaimed_children_are_bounded_together() {
    let flavor = flavor("claude-acp");
    let mut tracker = tracker();
    let mut projector = projector();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    let big = "A".repeat(12 * 1024 * 1024);
    for (index, child) in ["x", "y", "child-s"].into_iter().enumerate() {
        let whole = json!({"sessionUpdate": "agent_message", "messageId": "m1", "content": [
            {"type": "text", "text": format!("from {index}")}, png(&big)]});
        tracker.child_update(&flavor, true, child, &whole, &mut turn, &mut out);
    }
    // A message that has nothing left without its image is not kept at all.
    let alone =
        json!({"sessionUpdate": "agent_message", "messageId": "m2", "content": [png(&big)]});
    tracker.child_update(&flavor, true, "child-s", &alone, &mut turn, &mut out);
    assert_eq!(tracker.pending_child["child-s"].len(), 1);
    tracker.root_tool(&flavor, true, &launch(), &mut turn, &mut out);
    let bound = flavor
        .extract_subagent_session_event(&delegation())
        .unwrap();
    tracker.session_event(&flavor, bound, &mut turn, &mut out);
    let end = flavor.extract_subagent_session_event(&ended()).unwrap();
    tracker.session_event(&flavor, end, &mut turn, &mut out);
    assert!(image_rows(&out).is_empty());
    assert_eq!(
        result_of(&subagent_items(&out)[0].1).as_deref(),
        Some("from 2")
    );
}

/// Images past the last row are neither shown nor remembered.
#[test]
fn the_image_rows_of_one_subagent_are_bounded() {
    let flavor = flavor("claude-acp");
    let mut tracker = tracker();
    let mut projector = projector();
    let mut out = Vec::new();
    let mut turn = Some(TurnRef {
        turn_id: "turn-1",
        projector: &mut projector,
    });
    tracker.root_tool(&flavor, true, &launch(), &mut turn, &mut out);
    let bound = flavor
        .extract_subagent_session_event(&delegation())
        .unwrap();
    tracker.session_event(&flavor, bound, &mut turn, &mut out);
    for index in 0..40 {
        let image = message("m1", png(&format!("AA{index:02}")));
        tracker.child_update(&flavor, true, "child-s", &image, &mut turn, &mut out);
    }
    assert_eq!(image_rows(&out).len(), 32);
    assert_eq!(tracker.subagents[0].images.seen_count(), 32);
}
