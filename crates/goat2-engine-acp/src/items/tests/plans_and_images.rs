//! Todo lists while the turn runs, and the order and safety of images in a reply.

use goat2_contracts::AssistantMessagePhase;

use super::*;
use crate::tool_redaction::ToolRedaction;

const REMOVED: &str = "The agent removed this list.";

fn list(id: &str, steps: &[&str]) -> Value {
    let entries: Vec<_> = steps
        .iter()
        .map(|text| json!({"content": text, "status": "pending"}))
        .collect();
    json!({"sessionUpdate": "plan_update", "plan": {"type": "items", "planId": id, "entries": entries}})
}

fn removed(id: &str) -> Value {
    json!({"sessionUpdate": "plan_removed", "planId": id})
}

/// The list rows written: the plan's own id, the ordinal, the steps' text and the explanation.
fn rows(out: &[EngineEvent]) -> Vec<(String, u32, Vec<String>, Option<String>)> {
    finished(out)
        .iter()
        .filter_map(|item| match &item.body {
            TurnItemBody::TodoList {
                steps, explanation, ..
            } => Some((
                item.id.as_str().rsplit(':').next().unwrap().to_owned(),
                item.ordinal,
                steps.iter().map(|step| step.text.clone()).collect(),
                explanation.clone(),
            )),
            _ => None,
        })
        .collect()
}

/// What a client shows at the end: rows read in order, an empty row clearing the list it belongs to.
fn shown(out: &[EngineEvent]) -> Option<Vec<String>> {
    let mut current: Option<(String, Vec<String>)> = None;
    for (id, _, steps, _) in rows(out) {
        if !steps.is_empty() {
            current = Some((id, steps));
        } else if current.as_ref().is_some_and(|(open, _)| *open == id) {
            current = None;
        }
    }
    current.map(|(_, steps)| steps)
}

fn play(updates: &[Value]) -> (TurnProjector, Vec<EngineEvent>) {
    let mut p = projector();
    let mut out = Vec::new();
    for update in updates {
        p.apply(update, &mut out);
    }
    (p, out)
}

fn steps(texts: &[&str]) -> Option<Vec<String>> {
    Some(texts.iter().map(|text| (*text).to_owned()).collect())
}

#[test]
fn a_list_with_an_id_is_written_while_the_turn_runs() {
    let (mut p, mut out) = play(&[list("a", &["Read"])]);
    assert_eq!(rows(&out).len(), 1, "{out:?}");
    p.apply(&list("a", &["Read"]), &mut out);
    assert_eq!(rows(&out).len(), 1, "the same list is not repeated");
    p.apply(&list("a", &["Read", "Write"]), &mut out);
    let rows = rows(&out);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!((&rows[0].0, rows[0].1), (&rows[1].0, rows[1].1));
    assert!(
        !out.iter()
            .any(|event| matches!(event, EngineEvent::ItemStarted { .. })),
        "a running row would hold the turn: {out:?}"
    );
}

#[test]
fn a_removed_list_is_emptied_in_place_and_the_list_before_it_returns() {
    // The only list.
    let (mut p, mut out) = play(&[list("a", &["Read"]), removed("a")]);
    let written = rows(&out);
    assert_eq!(written.len(), 2, "{written:?}");
    assert_eq!((&written[1].0, written[1].1), (&written[0].0, written[0].1));
    assert_eq!(written[1].3.as_deref(), Some(REMOVED));
    assert_eq!(shown(&out), None);
    p.apply(&removed("a"), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(rows(&out).len(), 2, "a removed list stays removed");

    // The current one of two, also when the agent emptied it first.
    for emptied in [false, true] {
        let mut updates = vec![list("a", &["A"]), list("b", &["B"])];
        if emptied {
            updates.push(list("b", &[]));
        }
        updates.push(removed("b"));
        let (mut p, mut out) = play(&updates);
        assert_eq!(shown(&out), steps(&["A"]), "emptied: {emptied}");
        p.finish(TurnItemStatus::Completed, &mut out);
        assert_eq!(shown(&out), steps(&["A"]), "emptied: {emptied}");
    }

    // Not the current one: the current list is left alone.
    let (mut p, mut out) = play(&[list("a", &["A"]), list("b", &["B"]), removed("a")]);
    assert_eq!(shown(&out), steps(&["B"]));
    assert_eq!(rows(&out).len(), 3, "{out:?}");
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(shown(&out), steps(&["B"]));

    // An emptied list stays the current one: the turn's end does not bring the other one back.
    let (mut p, mut out) = play(&[list("a", &["A"]), list("b", &["B"]), list("b", &[])]);
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(shown(&out), None);
}

#[test]
fn a_list_that_comes_back_takes_its_old_place() {
    let (_, out) = play(&[list("a", &["A"]), removed("a"), list("a", &["A"])]);
    let written = rows(&out);
    assert_eq!(written.len(), 3, "{written:?}");
    assert_eq!(written[2].1, written[0].1);
    assert_eq!(written[2].3, None);
    assert_eq!(shown(&out), steps(&["A"]));
}

#[test]
fn a_list_removed_before_it_was_written_leaves_nothing() {
    let tool = json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "build", "kind": "execute", "status": "in_progress"});
    let (mut p, mut out) = play(&[tool.clone(), list("a", &["A"])]);
    assert!(rows(&out).is_empty(), "it waits for the next update");
    p.apply(&removed("a"), &mut out);
    p.finish(TurnItemStatus::Completed, &mut out);
    assert!(rows(&out).is_empty(), "{out:?}");

    let (_, out) = play(&[list("z", &["Z"]), tool, list("a", &["A"]), removed("a")]);
    assert_eq!(rows(&out).len(), 1, "the list before it is not repeated");
    assert_eq!(shown(&out), steps(&["Z"]));
}

fn png() -> Value {
    json!({"type": "image", "mimeType": "image/png", "data": "AAAA"})
}

fn text(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

fn chunk(content: Value) -> Value {
    json!({"sessionUpdate": "agent_message_chunk", "content": content})
}

/// The reply rows and image rows in the order a client shows them.
fn timeline(out: &[EngineEvent]) -> Vec<(String, Option<AssistantMessagePhase>)> {
    let mut items: Vec<_> = finished(out)
        .into_iter()
        .filter_map(|item| match &item.body {
            TurnItemBody::AssistantMessage { text, phase, .. } => {
                Some((item.ordinal, text.clone(), phase.clone()))
            }
            TurnItemBody::DynamicTool { .. } => Some((item.ordinal, "<image>".into(), None)),
            _ => None,
        })
        .collect();
    items.sort_by_key(|(ordinal, ..)| *ordinal);
    items
        .into_iter()
        .map(|(_, text, phase)| (text, phase))
        .collect()
}

const FINAL: Option<AssistantMessagePhase> = Some(AssistantMessagePhase::FinalAnswer);

fn expect(
    rows: &[(&str, Option<AssistantMessagePhase>)],
) -> Vec<(String, Option<AssistantMessagePhase>)> {
    rows.iter()
        .map(|(text, phase)| ((*text).to_owned(), phase.clone()))
        .collect()
}

#[test]
fn text_after_an_image_is_a_new_reply_below_it() {
    let expected = expect(&[
        ("Chart:", FINAL),
        ("<image>", None),
        ("It grows fast.", FINAL),
    ]);
    for updates in [
        vec![
            chunk(text("Chart:")),
            chunk(png()),
            chunk(text("It grows")),
            chunk(text(" fast.")),
        ],
        vec![json!({"sessionUpdate": "agent_message", "content": [
            text("Chart:"), png(), text("It grows fast.")]})],
        // Chunks that name their message, too.
        [text("Chart:"), png(), text("It grows fast.")]
            .into_iter()
            .map(|content| json!({"sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": content}))
            .collect(),
    ] {
        let (mut p, mut out) = play(&updates);
        p.finish(TurnItemStatus::Completed, &mut out);
        assert_eq!(timeline(&out), expected, "{updates:?}");
    }
    // The image first.
    let (mut p, mut out) =
        play(&[json!({"sessionUpdate": "agent_message", "content": [png(), text("It grows.")]})]);
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(
        timeline(&out),
        expect(&[("<image>", None), ("It grows.", FINAL)])
    );
}

/// Text cut off by the echo guard, or by a tool, is not taken for a finished answer or torn apart.
#[test]
fn an_image_does_not_tear_a_reply_apart() {
    // "us" may start an echoed turn, so the guard still holds it when the image arrives.
    let (mut p, mut out) = play(&[
        chunk(text("Names:\nus")),
        chunk(png()),
        chunk(text("ers and admins.")),
        chunk(text("Next.")),
    ]);
    p.finish(TurnItemStatus::Completed, &mut out);
    let replies: Vec<_> = timeline(&out)
        .into_iter()
        .map(|(text, _)| text)
        .filter(|text| text != "<image>")
        .collect();
    assert_eq!(replies, ["Names:\nusers and admins.", "Next."]);

    // A tool after the image makes the text before it narration.
    let named = |content: Value| json!({"sessionUpdate": "agent_message_chunk", "messageId": "m1", "content": content});
    let (mut p, mut out) = play(&[
        named(text("Checking")),
        named(png()),
        json!({"sessionUpdate": "tool_call", "toolCallId": "c1", "title": "ls", "kind": "execute", "status": "completed"}),
        named(text("Done.")),
    ]);
    p.finish(TurnItemStatus::Completed, &mut out);
    let rows = timeline(&out);
    assert_eq!(rows.first().unwrap(), &("Checking".to_owned(), None));
    assert_eq!(rows.last().unwrap(), &("Done.".to_owned(), FINAL));
}

/// A 1x1 GIF, whole.
const GIF: &str = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

fn uri_image(mime: &str, uri: &str) -> Value {
    json!({"type": "image", "mimeType": mime, "uri": uri})
}

#[test]
fn an_image_sent_only_as_a_safe_uri_is_shown() {
    let data = format!("data:image/gif;base64,{GIF}");
    for block in [
        uri_image("image/gif", &data),
        // ACP v1 wants `data`, so agents send it empty.
        json!({"type": "image", "mimeType": "image/gif", "data": "", "uri": data}),
    ] {
        let (_, out) = play(&[chunk(block)]);
        assert_eq!(
            image_rows(&out)[0].3,
            json!([{"type": "image", "mimeType": "image/gif", "data": GIF}])
        );
    }
    let (mut p, mut out) = play(&[
        chunk(text("Chart:")),
        chunk(uri_image(
            "image/png",
            "https://img.example.com/a_(1).png?w=2",
        )),
        chunk(text("It grows.")),
    ]);
    assert_eq!(p.assistant_text_seq(), 3);
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(
        timeline(&out),
        expect(&[(
            "Chart:\n\n![Image](https://img.example.com/a_%281%29.png?w=2)\n\nIt grows.",
            FINAL
        )])
    );
    // Never inside an open code block, where it would be shown as code.
    let (mut p, mut out) = play(&[
        chunk(text("```\nlet a = 1;\n")),
        chunk(uri_image("image/png", "https://img.example.com/a.png")),
    ]);
    p.finish(TurnItemStatus::Completed, &mut out);
    assert_eq!(timeline(&out).len(), 2, "{out:?}");
}

#[test]
fn an_unsafe_image_uri_is_dropped_whole() {
    let long = format!("https://img.example.com/{}.png", "a".repeat(2048));
    for (mime, uri) in [
        ("image/png", "javascript:alert(1)"),
        ("image/png", "file:///Users/sam/secret.png"),
        ("image/png", "/Users/sam/secret.png"),
        ("image/png", "../secret.png"),
        ("image/png", "blob:https://img.example.com/1"),
        ("image/png", "http://img.example.com/a.png"),
        ("image/png", "//img.example.com/a.png"),
        ("image/png", "https://sam:pw@img.example.com/a.png"),
        ("image/png", "https://img.example.com:8443/a.png"),
        ("image/png", "https://127.0.0.1/a.png"),
        ("image/png", "https://2130706433/a.png"),
        ("image/png", "https://0x7f.1/a.png"),
        ("image/png", "https://169.254.169.254/latest/meta-data"),
        ("image/png", "https://8.8.8.8/a.png"),
        ("image/png", "https://[::1]/a.png"),
        ("image/png", "https://localhost/a.png"),
        ("image/png", "https://app.localhost/a.png"),
        ("image/png", "https://localhost./a.png"),
        ("image/png", "https://printer.LOCAL/a.png"),
        ("image/png", "https://metadata.google.internal/a.png"),
        ("image/png", "https://metadata.google.internal./a.png"),
        ("image/png", "https://box.tail1.ts.net/a.png"),
        ("image/png", "https://intranet/a.png"),
        ("image/png", "https://img.example.com/a\n.png"),
        ("image/png", "https://img.example.com/a b.png"),
        ("image/png", long.as_str()),
        ("image/svg+xml", "https://img.example.com/a.svg"),
        ("", "https://img.example.com/a.png"),
        ("image/png", "data:image/svg+xml;base64,PHN2Zz4="),
        ("image/png", "data:text/html;base64,PGI+"),
        ("image/png", "data:image/png;base64,not!!base64"),
        ("image/png", "data:image/png;base64,PGI+"),
        (
            "image/svg+xml",
            "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7",
        ),
        // The session's secret and private home, plain and percent-encoded.
        (
            "image/png",
            "https://img.example.com/a.png?k=session-token-0123456789",
        ),
        (
            "image/png",
            "https://img.example.com/a.png?k=%73ession-token-0123456789",
        ),
        (
            "image/png",
            "https://img.example.com/%2Fdata%2Fprovider-homes%2Fgrok-2/a.png",
        ),
    ] {
        let redaction = ToolRedaction::new(
            "session-token-0123456789",
            Some(std::path::Path::new("/data/provider-homes/grok-2")),
        );
        let mut p = projector().with_redaction(Arc::new(redaction));
        let mut out = Vec::new();
        p.apply(&chunk(uri_image(mime, uri)), &mut out);
        p.finish(TurnItemStatus::Completed, &mut out);
        assert!(out.is_empty(), "{uri}: {out:?}");
        assert_eq!(p.assistant_text_seq(), 0, "{uri}");
    }
}
