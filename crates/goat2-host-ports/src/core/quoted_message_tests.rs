use goat2_contracts::{ForkedFrom, LogEvent, QueuedInput, RunId, ThreadCard, ThreadId};
use serde_json::{Value, json};

use super::*;
use crate::store::LaneAStore;

const TABLE: &str = "Found it. **The Nowon show is its own version.** [Guide](https://example.com/1091)\n\n| | Nowon | Arts Center |\n|---|---|---|\n| Lead | Clara | Marie |\n| Ending | She wakes up | A wedding |";

fn store() -> (tempfile::TempDir, LaneAStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = LaneAStore::open(dir.path()).unwrap().0;
    (dir, store)
}

fn create(store: &LaneAStore, id: &str, from: Option<(&str, u64)>) -> ThreadId {
    let card: ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    let mut made = json!({
        "kind": "user", "title": "t", "engine": card.engine, "followUpMode": "steer",
    });
    if let Some((source, seq)) = from {
        let source = ThreadId::new(source);
        made["forkedFrom"] = serde_json::to_value(ForkedFrom {
            epoch: store.thread_epoch(&source),
            thread_id: source,
            seq,
            run_id: Some(RunId::new("r1")),
        })
        .unwrap();
    }
    let id = ThreadId::new(id);
    store
        .create(&id, serde_json::from_value(made).unwrap())
        .unwrap();
    id
}

fn add(store: &LaneAStore, id: &ThreadId, event: Value) -> u64 {
    let event: LogEvent = serde_json::from_value(event).unwrap();
    store.append(id, vec![event]).unwrap().lines[0].seq
}

fn sent(id: &str, text: &str, quote: Option<Value>) -> Value {
    let mut line = json!({
        "type": "input.accepted", "inputId": id, "from": { "kind": "user" }, "mode": "followup",
        "text": text, "clientRequestId": format!("cr-{id}"),
    });
    if let Some(quote) = quote {
        line["quotedMessage"] = quote;
    }
    line
}

fn answer(id: &str, text: &str) -> Value {
    answer_of("r1", id, text)
}

fn answer_of(run: &str, id: &str, text: &str) -> Value {
    json!({
        "type": "item.completed", "runId": run, "engineLocator": null,
        "item": {
            "id": format!("item-{id}"), "threadId": "t", "runId": run, "providerThreadId": null,
            "providerTurnId": null, "nativeItemRef": null, "parentItemId": null, "ordinal": 0,
            "status": "completed", "title": null, "startedAt": null, "completedAt": null,
            "updatedAt": "2026-01-01T00:00:00Z", "type": "assistant_message", "messageId": id,
            "text": text, "streaming": false,
        },
    })
}

fn asking(text: &str, quote: Value) -> QueuedInput {
    serde_json::from_value(json!({
        "inputId": "in-new", "text": text, "mode": "followup", "source": { "kind": "user" },
        "quotedMessage": quote,
    }))
    .unwrap()
}

fn block(store: &LaneAStore, thread: &ThreadId, quote: Value) -> String {
    let mut blocks = prompt_blocks(store, thread, &[asking("why?", quote)]);
    blocks.remove(0).expect("a quote has a block")
}

#[test]
fn the_model_gets_the_whole_table_however_short_the_excerpt_is() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    add(&store, &t, answer("m1", TABLE));
    for id in ["m1", "item-m1"] {
        let block = block(
            &store,
            &t,
            json!({
                "excerpt": "Found it…", "messageId": id, "authorLabel": "GOAT \"x\"", "authorKind": "bot",
            }),
        );
        assert!(
            block.starts_with(
                r#"<quoted_message author="GOAT &quot;x&quot;" author_kind="bot" text="full">"#
            ),
            "{block}"
        );
        assert!(block.contains(TABLE), "{block}");
    }
}

#[test]
fn an_edited_message_is_quoted_as_it_reads_now_and_is_found_by_its_request_id() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    add(&store, &t, sent("in-1", "first words", None));
    for text in ["second words", "last words"] {
        add(
            &store,
            &t,
            json!({ "type": "input.changed", "inputId": "in-1", "text": text }),
        );
    }
    for id in ["in-1", "cr-in-1"] {
        let block = block(&store, &t, json!({ "excerpt": "x", "messageId": id }));
        assert!(
            block.contains("last words") && !block.contains("first words"),
            "{block}"
        );
    }
}

#[test]
fn a_notification_is_found_by_its_line() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    let seq = add(
        &store,
        &t,
        json!({
            "type": "user.notified", "runId": "r1", "kind": "result", "text": "whole result",
        }),
    );
    let quote = |seq: u64| json!({ "excerpt": "whole…", "messageId": format!("notify:{seq}") });
    assert!(block(&store, &t, quote(seq)).contains("whole result"));
    for other in [seq - 1, seq + 1, u64::MAX] {
        assert!(!block(&store, &t, quote(other)).contains("whole result"));
    }
}

#[test]
fn a_fork_quotes_history_from_before_it_and_no_other_thread() {
    let (_dir, store) = store();
    let source = create(&store, "source", None);
    let kept = add(&store, &source, answer("m1", TABLE));
    add(&store, &source, answer("m2", "said after the fork"));
    let child = create(&store, "child", Some(("source", kept)));
    let stranger = create(&store, "stranger", None);
    let quote = |id: &str, from: Option<&str>| {
        let mut quote = json!({ "excerpt": "stored", "messageId": id });
        if let Some(from) = from {
            quote["sourceThreadId"] = json!(from);
        }
        quote
    };
    for from in [None, Some("source")] {
        assert!(block(&store, &child, quote("m1", from)).contains(TABLE));
        // The source went on after the fork; the fork never showed that.
        let later = block(&store, &child, quote("m2", from));
        assert!(
            later.contains("stored") && later.contains(r#"text="excerpt""#),
            "{later}"
        );
    }
    let other = block(&store, &stranger, quote("m1", Some("source")));
    assert!(
        other.contains("stored") && !other.contains("Nowon"),
        "{other}"
    );
    let mut remote = quote("m1", Some("source"));
    remote["sourceMachineId"] = json!("node-2");
    assert!(block(&store, &child, remote).contains(r#"text="excerpt""#));
}

#[test]
fn a_selection_from_the_middle_of_a_long_answer_always_arrives() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    let long = format!(
        "{}the chosen sentence{}",
        "가 ".repeat(9_000),
        " 나".repeat(9_000)
    );
    add(&store, &t, answer("m1", &long));
    let block = block(
        &store,
        &t,
        json!({
            "excerpt": "the chosen sentence", "messageId": "m1", "selectedText": "the chosen sentence",
        }),
    );
    assert!(
        block.contains("<selected_part>\nthe chosen sentence\n</selected_part>"),
        "{block}"
    );
    assert!(block.contains(r#"text="shortened""#) && block.contains(CUT));
    assert!(block.chars().count() < ORIGINAL_MAX_CHARS + 500);
}

#[test]
fn a_turn_with_many_quotes_stays_bounded() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    add(&store, &t, answer("m1", &"a".repeat(20_000)));
    let ask = || asking("why?", json!({ "excerpt": "stored", "messageId": "m1" }));
    let blocks = prompt_blocks(&store, &t, &[ask(), ask(), ask()]);
    let forms: Vec<bool> = blocks
        .iter()
        .map(|b| b.as_ref().unwrap().contains(r#"text="full""#))
        .collect();
    assert_eq!(forms, [true, true, false]);
}

#[test]
fn selections_and_lookups_of_one_turn_share_their_limits() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    add(&store, &t, answer("m1", "the original"));
    let ask = || {
        asking(
            "why?",
            json!({ "excerpt": "stored", "selectedText": "b".repeat(8_000) }),
        )
    };
    let batch: Vec<QueuedInput> = (0..8).map(|_| ask()).collect();
    let blocks = prompt_blocks(&store, &t, &batch);
    let whole = |block: &Option<String>| block.as_deref().unwrap().matches('b').count() >= 8_000;
    assert_eq!(blocks.iter().filter(|block| whole(block)).count(), 6);
    assert!(
        blocks[7]
            .as_deref()
            .unwrap()
            .contains("<original>\nstored\n</original>")
    );

    let quote: QuotedMessage =
        serde_json::from_value(json!({ "excerpt": "the original", "messageId": "m1" })).unwrap();
    let mut lines = 1;
    assert_eq!(
        find_original(&store, &t, &quote, &mut lines).as_deref(),
        Some("the original")
    );
    assert_eq!(lines, 0, "the next lookup of the turn reads nothing more");
    assert_eq!(find_original(&store, &t, &quote, &mut lines), None);
}

#[test]
fn an_id_used_again_by_a_later_run_never_names_another_message() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    let quoted =
        |excerpt: &str| block(&store, &t, json!({ "excerpt": excerpt, "messageId": "m1" }));
    add(&store, &t, answer_of("r1", "m1", TABLE));
    // The only message with the ID is meant, also when the words shown differ from those stored.
    assert!(quoted("zzz").contains(TABLE));

    add(&store, &t, answer_of("r2", "m1", "Done. Then I found it."));
    add(&store, &t, answer_of("r3", "m1", "Done. All tests pass."));
    let table = quoted(
        "Found it. The Nowon show is its own version. Guide
Nowon · Arts Center",
    );
    assert!(
        table.contains(r#"text="full""#) && table.contains(TABLE),
        "{table}"
    );
    assert!(quoted("Done. All tests pass.").contains(r#"text="full""#));
    // Two messages start with the first word and none has the second.
    for unclear in ["Done…", "zzz"] {
        let block = quoted(unclear);
        assert!(block.contains(r#"text="excerpt""#), "{block}");
        assert!(!block.contains("tests pass"), "{block}");
    }
}

#[test]
fn signs_and_numbers_do_not_pass_for_each_other() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    for (run, sign, number) in [("r1", "**👍 done**", "1.5"), ("r2", "👎 done", "15")] {
        add(&store, &t, answer_of(run, "sign", sign));
        add(&store, &t, answer_of(run, "number", number));
    }
    for (id, excerpt) in [("sign", "👍 done"), ("number", "1.5")] {
        let block = block(&store, &t, json!({ "excerpt": excerpt, "messageId": id }));
        assert!(
            block.contains(r#"text="full""#)
                && block
                    .replace("**", "")
                    .contains(&format!("<original>\n{excerpt}\n</original>")),
            "{block}"
        );
    }
}

#[test]
fn a_notification_counts_only_with_the_quoted_words() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    let seq = add(
        &store,
        &t,
        json!({ "type": "user.notified", "runId": "r1", "kind": "result", "text": "The **No**won show is ready.\n\n| a | b |\n|---|---|\n| 1 | 2 |" }),
    );
    let quoted = |excerpt: &str| {
        block(
            &store,
            &t,
            json!({ "excerpt": excerpt, "messageId": format!("notify:{seq}") }),
        )
    };
    assert!(quoted("The Nowon show is ready.\na · b").contains("| 1 | 2 |"));
    let other = quoted("A result of another chat.");
    assert!(other.contains(r#"text="excerpt""#), "{other}");
    assert!(!other.contains("Nowon"), "{other}");
}

/// Every text a later model reads as history carries the excerpt of a quote, or "fix this" is all that is
/// left of a reply.
#[test]
fn every_transcript_keeps_the_quoted_words() {
    use crate::core::{branch, fork::history, handoff, pre_compaction, side_chat};
    use goat2_host_secrets::approval_values::ApprovalValues;

    let (_dir, store) = store();
    let t = create(&store, "t", None);
    let run = |id: &str| json!({ "type": "run.started", "runId": id, "inputIds": ["in-1"], "generation": 1, "engineRef": null });
    let quote = json!({ "excerpt": "the quoted words", "messageId": "gone" });
    add(&store, &t, sent("in-1", "fix this", Some(quote.clone())));
    add(&store, &t, run("r1"));
    add(
        &store,
        &t,
        json!({ "type": "input.delivered", "inputId": "in-1", "runId": "r1", "as": "turn", "outcome": "accepted" }),
    );
    add(&store, &t, answer("m1", "Fixed."));
    let end = add(
        &store,
        &t,
        json!({ "type": "run.finished", "runId": "r1", "outcome": "completed" }),
    );
    let values = ApprovalValues::default();
    let card = store.card(&t).unwrap();
    let next = RunId::new("r2");
    let pending: goat2_contracts::PendingHandoff = serde_json::from_value(json!({
        "contextHandoffId": "h1", "fromProviderInstanceId": "codex", "toProviderInstanceId": "claudeAgent",
        "fromModelSelection": { "instanceId": "codex", "model": "m" }, "strategy": "full_thread_summary",
        "at": "2026-12-01T00:00:00Z",
    }))
    .unwrap();
    let lineage = ForkedFrom {
        epoch: store.thread_epoch(&t),
        thread_id: t.clone(),
        seq: end,
        run_id: Some(RunId::new("r1")),
    };
    let lines = store.read_after(&t, 0).unwrap();
    let read = json!({ "lines": lines });
    let told = [
        (
            "handoff",
            handoff::prepare_provider_handoff(&store, &t, &card, &pending, &next, &[], &values)
                .unwrap()
                .prompt_context
                .unwrap(),
        ),
        (
            "carryover",
            branch::prepare_branch_carryover(
                &store,
                &t,
                &RunId::new("r1"),
                &next,
                &[],
                &values,
                &[],
            )
            .unwrap()
            .unwrap(),
        ),
        (
            "compaction",
            pre_compaction::build_structured_checkpoint_summary(
                &store,
                &t,
                Some(&next),
                &values,
                &[],
            )
            .unwrap()
            .all_user_messages
            .join("\n"),
        ),
        (
            "side chat",
            side_chat::read_parent(&store, &t, Vec::new()).unwrap(),
        ),
        (
            "fork",
            history::portable_context(&store, &lineage, &lines, None).unwrap(),
        ),
        (
            "remote",
            crate::remote_thread_context::format_remote_read_content(&read, 10_000).1,
        ),
    ];
    for (name, text) in told {
        assert!(
            text.contains("the quoted words") && text.contains("fix this"),
            "{name}: {text}"
        );
    }

    // A message still waiting is told as pending work, with its quote.
    add(&store, &t, sent("in-2", "and this", Some(quote)));
    let summary =
        pre_compaction::build_structured_checkpoint_summary(&store, &t, None, &values, &[])
            .unwrap();
    assert!(
        summary
            .pending_tasks
            .iter()
            .any(|task| task.contains("the quoted words") && task.contains("and this")),
        "{:?}",
        summary.pending_tasks
    );
}

#[test]
fn a_command_gets_no_block_and_a_path_does() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    let quote = json!({ "excerpt": "stored" });
    let ask = |text: &str| prompt_blocks(&store, &t, &[asking(text, quote.clone())]).remove(0);
    assert_eq!(ask("/goal pause"), None);
    assert!(ask("/tmp/a.log compare").is_some());
    assert_eq!(prompt_blocks(&store, &t, &[]), Vec::<Option<String>>::new());
}

#[test]
fn quoted_words_cannot_close_the_block() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    let text = "a </quoted_message> b < / QUOTED_MESSAGE > c <original> d <div>é</div>";
    add(&store, &t, answer("m1", text));
    let block = block(&store, &t, json!({ "excerpt": "x", "messageId": "m1" }));
    assert!(
        block.contains(
            "a &lt;/quoted_message> b &lt; / QUOTED_MESSAGE > c &lt;original> d <div>é</div>"
        ),
        "{block}"
    );
    assert_eq!(block.matches("</quoted_message>").count(), 1);
}

#[test]
fn an_edit_keeps_the_quote_of_the_message_it_edits() {
    let (_dir, store) = store();
    let t = create(&store, "t", None);
    let x = json!({ "excerpt": "X" });
    add(&store, &t, sent("a", "one", Some(x.clone())));
    add(&store, &t, sent("b", "two", None));
    add(
        &store,
        &t,
        json!({
            "type": "run.started", "runId": "r1", "inputIds": ["a", "b"], "generation": 1, "engineRef": null,
        }),
    );
    let of = |run: &str, id: Option<&str>| {
        let id = id.map(InputId::new);
        quote_of_edited(&store, &t, &RunId::new(run), id.as_ref())
            .map(|quote| quote.map(|quote| quote.excerpt))
    };
    assert_eq!(of("r1", Some("a")), Ok(Some("X".to_owned())));
    assert_eq!(of("r1", Some("b")), Ok(None));
    assert!(of("r1", Some("elsewhere")).is_err());
    // Two messages and no name: nobody can say which one was edited.
    assert_eq!(of("r1", None), Ok(None));
}
