//! RowProjector behaviour: every test drives a real `ClientCore` and `CardIndexes`, pumps every batch through the ported
//! native feed (which must accept it) and checks the feed holds exactly the projector's rows after each pump.

#[path = "support/projection_world.rs"]
mod world;

use goat2_client_core::indexes::child_list_key;
use goat2_client_core::projection::{
    FollowTitle, ProjectionError, ProjectorOptions, RowBody, StatusTone, TextLane, WorkStatus,
    child_row_id, follow_row_id, named_row_id,
};
use goat2_client_core::{
    EntryRow, FeedEntry, FollowedThread, IndexNotifications, LogEvent, StreamKind, TextAppendInput,
};
use std::collections::BTreeMap;
use world::{World, bot_scope, card, delta, thread_scope};

fn user(key: &str, text: &str) -> FeedEntry {
    EntryRow::new(
        key,
        RowBody::User {
            pending: None,
            timestamp: None,
            meta: None,
            actions: None,
        },
    )
    .with_text(text)
    .into()
}

fn assistant(streaming: Option<bool>) -> RowBody {
    RowBody::Assistant {
        streaming,
        model: None,
        meta: None,
        actions: None,
    }
}

fn reply(
    key: &str,
    source: &str,
    item: &str,
    committed: &str,
    streaming: Option<bool>,
) -> EntryRow {
    // An empty committed text means it is not known yet (None).
    let row = EntryRow::new(key, assistant(streaming)).with_live(source, item, None);
    if committed.is_empty() {
        row
    } else {
        row.with_text(committed)
    }
}

fn separator(key: &str, label: &str) -> FeedEntry {
    EntryRow::new(
        key,
        RowBody::Separator {
            label: label.into(),
        },
    )
    .into()
}

fn tool(key: &str, source: &str, item: &str, status: WorkStatus) -> EntryRow {
    EntryRow::new(
        key,
        RowBody::Tool {
            title: format!("tool {key}"),
            status,
            summary: None,
            collapsed: None,
            finished: None,
        },
    )
    .with_live(source, item, None)
}

fn id(key: &str) -> String {
    named_row_id(key)
}

#[test]
fn streamed_tokens_only_append_to_the_reply_row() {
    let mut w = World::thread("t1");
    w.run_started("t1", "run1");
    let entries = vec![
        user("u1", "hi"),
        reply("a1", "t1", "item1", "", Some(true)).into(),
    ];
    w.set(entries.clone());
    w.pump();
    assert_eq!(w.ids(), [id("u1"), id("a1")]);
    let before = w.ops();
    let mut expected = String::new();
    for i in 0..300 {
        let token = if i % 5 == 0 {
            format!("토큰{i} 😀 ")
        } else {
            format!("tok{i} ")
        };
        expected.push_str(&token);
        w.say("t1", "item1", &token);
        // The caller may hand the same structure again on any frame: it changes nothing.
        if i % 7 == 0 {
            w.set(entries.clone());
        }
        w.pump();
    }
    let d = delta(before, w.ops());
    assert_eq!(d.structural(), 0, "{d:?}");
    assert_eq!(d.replace_text, 1, "the first delta replaces the empty lane");
    assert_eq!(d.append_text, 299);
    assert_eq!(w.text_of(&id("a1")), expected.as_str());
}

#[test]
fn a_reply_waits_for_its_first_non_blank_text() {
    let mut w = World::new(bot_scope("bot1"), ProjectorOptions::default());
    let key = "run-reply:r1:0";
    let entries = vec![
        user("q", "do it"),
        reply(key, "t9", "m1", "", Some(true))
            .hidden_while_blank()
            .into(),
    ];
    w.set(entries.clone());
    w.pump();
    assert_eq!(w.ids(), [id("q")]);
    w.say("t9", "m1", "  \n");
    w.pump();
    assert_eq!(w.ids(), [id("q")], "a blank reply stays out");
    let before = w.ops();
    w.say("t9", "m1", "Hello");
    w.pump();
    assert_eq!(w.ids(), [id("q"), id(key)]);
    assert_eq!(delta(before, w.ops()).insert, 1);
    assert_eq!(id(key), "row:run-reply%3Ar1%3A0");
    let before = w.ops();
    for _ in 0..50 {
        w.say("t9", "m1", " world");
        w.set(entries.clone());
        w.pump();
    }
    let d = delta(before, w.ops());
    assert_eq!((d.structural(), d.append_text), (0, 50), "{d:?}");
    assert!(
        w.text_of(&id(key))
            .as_str()
            .unwrap()
            .starts_with("  \nHello world")
    );
    // A worker stream no row binds never shows.
    w.say("worker", "w1", "internal notes");
    w.pump();
    assert_eq!(w.ids().len(), 2);
}

fn streamed(w: &mut World, text: &str) {
    w.run_started("t1", "run1");
    w.set(vec![reply("a1", "t1", "item1", "", None).into()]);
    w.say("t1", "item1", text);
    w.pump();
    assert_eq!(w.text_of(&id("a1")), text);
    assert_eq!(w.row(&id("a1"))["streaming"], true, "a live reply streams");
}

#[test]
fn completion_then_final_text_never_flashes() {
    // Same final text: the completion only stops the caret.
    let mut w = World::thread("t1");
    streamed(&mut w, "Hello world");
    let before = w.ops();
    w.item_completed("t1", "run1", "item1");
    w.pump();
    assert_eq!(
        w.text_of(&id("a1")),
        "Hello world",
        "the settled reply keeps its text"
    );
    assert_eq!(w.row(&id("a1"))["streaming"], false);
    w.set(vec![reply("a1", "t1", "item1", "Hello world", None).into()]);
    w.pump();
    let d = delta(before, w.ops());
    assert_eq!(d.append_text + d.replace_text, 0, "{d:?}");

    // A different final text replaces it once.
    let mut w = World::thread("t1");
    streamed(&mut w, "Hello wrld");
    w.item_completed("t1", "run1", "item1");
    w.pump();
    let before = w.ops();
    w.set(vec![reply("a1", "t1", "item1", "Hello world", None).into()]);
    w.pump();
    assert_eq!(delta(before, w.ops()).replace_text, 1);
    assert_eq!(w.text_of(&id("a1")), "Hello world");
}

#[test]
fn final_text_before_completion_waits_for_the_completion() {
    let mut w = World::thread("t1");
    streamed(&mut w, "Hello world");
    let before = w.ops();
    w.set(vec![
        reply("a1", "t1", "item1", "Hello world!", None).into(),
    ]);
    w.pump();
    let d = delta(before, w.ops());
    assert_eq!(
        d.append_text + d.replace_text,
        0,
        "live text wins while streaming"
    );
    assert_eq!(w.text_of(&id("a1")), "Hello world");
    w.item_completed("t1", "run1", "item1");
    w.pump();
    assert_eq!(w.text_of(&id("a1")), "Hello world!");
    let d = delta(before, w.ops());
    assert_eq!(
        (d.append_text, d.replace_text),
        (1, 0),
        "the newer committed text continues the shown text"
    );
}

#[test]
fn a_completion_without_new_text_keeps_the_streamed_text() {
    let mut w = World::thread("t1");
    streamed(&mut w, "partial answer");
    w.item_completed("t1", "run1", "item1");
    w.pump();
    w.set(vec![
        user("u2", "next"),
        reply("a1", "t1", "item1", "", None).into(),
    ]);
    w.pump();
    assert_eq!(
        w.text_of(&id("a1")),
        "partial answer",
        "stale committed text never wins over newer streamed text"
    );
}

#[test]
fn moves_and_kind_changes_carry_their_lanes() {
    let mut w = World::thread("t1");
    w.budget = 1; // every batch as small as it can be: a move must still arrive whole.
    let row_a = || user("a", "A");
    let row_b = || -> FeedEntry { reply("b", "t1", "ib", "", Some(true)).into() };
    w.set(vec![row_a(), row_b(), separator("c", "C")]);
    w.say("t1", "ib", "streaming ");
    w.pump();
    w.set(vec![row_b(), row_a(), separator("c", "C")]);
    w.keep_batches = true;
    w.pump();
    assert_eq!(w.ids(), [id("b"), id("a"), id("c")]);
    assert!(
        w.batches
            .iter()
            .all(|b| !b.contains("\"op\":\"remove\"") || b.contains("\"op\":\"insert\"")),
        "a remove never ships without its insert: {:?}",
        w.batches
    );
    w.say("t1", "ib", "on");
    w.pump();
    assert_eq!(w.text_of(&id("b")), "streaming on");
    // The same key as another kind is removed and inserted, never updated in place.
    let before = w.ops();
    w.set(vec![
        row_b(),
        row_a(),
        EntryRow::new(
            "c",
            RowBody::Status {
                tone: StatusTone::Info,
            },
        )
        .with_text("compacted")
        .into(),
    ]);
    w.pump();
    let d = delta(before, w.ops());
    assert_eq!((d.remove, d.insert, d.update_item), (1, 1, 0), "{d:?}");
    assert_eq!(w.row(&id("c"))["kind"], "status");
    // A reasoning row on the streamed item shows the same live text.
    w.set(vec![
        EntryRow::new(
            "b",
            RowBody::Reasoning {
                collapsed: None,
                label: None,
            },
        )
        .with_live("t1", "ib", None)
        .into(),
    ]);
    w.pump();
    assert_eq!(w.row(&id("b"))["kind"], "reasoning");
    assert_eq!(w.text_of(&id("b")), "streaming on");
    w.say("t1", "ib", "!");
    w.pump();
    assert_eq!(w.text_of(&id("b")), "streaming on!");
}

#[test]
fn command_output_tail_and_finish() {
    let mut w = World::thread("t1");
    w.run_started("t1", "run1");
    w.set(vec![tool("cmd", "t1", "c1", WorkStatus::Running).into()]);
    w.pump();
    let chunk: String = "0123456789abcdef😀\n".repeat(500); // 9,500 units
    let mut offset = 0u64;
    let before = w.ops();
    for _ in 0..8 {
        w.frame("t1", "c1", offset, &chunk, StreamKind::CommandOutput);
        offset += chunk.encode_utf16().count() as u64;
        w.pump();
    }
    let output = &w.row(&id("cmd"))["output"];
    assert!(
        output["base"].as_u64().unwrap() > 0,
        "the 64Ki tail moved the base"
    );
    assert_eq!(
        output["base"].as_u64().unwrap()
            + output["value"].as_str().unwrap().encode_utf16().count() as u64,
        offset
    );
    let d = delta(before, w.ops());
    assert_eq!(
        (d.structural(), d.replace_text, d.append_text),
        (0, 1, 7),
        "{d:?}"
    );
    w.item_completed("t1", "run1", "c1");
    w.pump();
    assert_eq!(w.row(&id("cmd"))["finished"], true);
    // The source is reset (the stream is forgotten) and the host's settled tool row arrives: it stays finished.
    w.core.reset_source(&thread_scope("t1"), "t1");
    w.pump();
    let settled =
        tool("cmd", "t1", "c1", WorkStatus::Done).with_output(TextLane::new(0, "persisted"));
    w.set(vec![settled.into()]);
    w.pump();
    let row = w.row(&id("cmd"));
    assert_eq!(
        (row["finished"].clone(), row["status"].clone()),
        (true.into(), "done".into())
    );
    assert_eq!(row["output"]["value"], "persisted");
}

#[test]
fn a_source_reset_keeps_the_text_until_the_restream() {
    let mut w = World::thread("t1");
    streamed(&mut w, "before the epoch");
    let before = w.ops();
    w.core.reset_source(&thread_scope("t1"), "t1");
    w.pump();
    assert_eq!(
        w.text_of(&id("a1")),
        "before the epoch",
        "no flash to the committed text"
    );
    w.say("t1", "item1", "after");
    w.pump();
    assert_eq!(w.text_of(&id("a1")), "after");
    assert_eq!(delta(before, w.ops()).remove, 0);
}

#[test]
fn a_removed_scope_makes_the_projector_inert() {
    let mut w = World::thread("t1");
    streamed(&mut w, "x");
    w.core.remove_scope(&thread_scope("t1"));
    w.pump();
    assert!(w.proj.is_inert());
    assert_eq!(
        w.proj.set_entries(vec![], &w.indexes),
        Err(ProjectionError::ScopeRemoved)
    );
    assert_eq!(w.ids(), [id("a1")]);
}

#[test]
fn a_refused_batch_is_recovered_from_the_native_revision() {
    let mut w = World::thread("t1");
    w.budget = 400;
    let entries: Vec<FeedEntry> = (0..30)
        .map(|i| user(&format!("u{i}"), &"words ".repeat(10)))
        .collect();
    w.set(entries);
    let b1 = w.proj.drain(w.budget).unwrap();
    let b2 = w.proj.drain(w.budget).unwrap();
    let b3 = w.proj.drain(w.budget).unwrap();
    assert!(b3.has_more);
    w.feed.apply_json(&b1.to_json());
    // b2 is refused: the feed stays at b1's revision.
    let mut broken: serde_json::Value = serde_json::from_str(&b2.to_json()).unwrap();
    broken["ops"][0]["afterId"] = "missing".into();
    let refused = w.feed.try_apply_json(&broken.to_string());
    assert_eq!(refused["accepted"], false);
    let native = refused["revision"].as_u64().unwrap();
    assert_eq!(native, b1.revision);
    w.proj.reset_window(native);
    // b3 was already on its way: refused too, from the same revision.
    let late = w.feed.try_apply_json(&b3.to_json());
    assert_eq!(
        (late["accepted"].clone(), late["reason"].clone()),
        (false.into(), "revision_gap".into())
    );
    w.proj.reset_window(late["revision"].as_u64().unwrap());
    w.pump();
    assert_eq!(w.ids().len(), 30);
    assert_eq!(
        w.feed.ops_by_kind.get("resetWindow").copied(),
        Some(1),
        "one reset reached the feed"
    );
}

#[test]
fn seeding_needs_a_drained_core_and_resumes_exactly() {
    let mut w = World::thread("t1");
    w.run_started("t1", "run1");
    w.say("t1", "item1", "already streaming ");
    let tail: String = "x".repeat(70_000);
    w.frame("t1", "c1", 0, &tail, StreamKind::CommandOutput);
    assert!(matches!(
        w.proj.seed_streams(&w.core),
        Err(ProjectionError::PendingChanges { .. })
    ));
    // Batches the projector never saw (it opened late): drain them away, then seed at the cut.
    while w.core.drain_changes(1 << 20).has_more {}
    let snapshot = w.core.texts(&thread_scope("t1"), "t1");
    assert_eq!(snapshot[0].base_utf16, 0, "a live text restarts at 0");
    let outputs = w.core.tool_outputs(&thread_scope("t1"), "t1");
    assert_eq!(outputs[0].base, 70_000 - 65_536);
    w.proj.seed_streams(&w.core).unwrap();
    w.set(vec![
        reply("a1", "t1", "item1", "", None).into(),
        tool("cmd", "t1", "c1", WorkStatus::Running).into(),
    ]);
    w.pump();
    assert_eq!(w.text_of(&id("a1")), "already streaming ");
    assert_eq!(w.row(&id("cmd"))["output"]["base"], 70_000 - 65_536);
    w.say("t1", "item1", "and more");
    w.frame("t1", "c1", 70_000, "yz", StreamKind::CommandOutput);
    w.pump();
    assert_eq!(w.text_of(&id("a1")), "already streaming and more");
    assert_eq!(w.row(&id("cmd"))["output"]["base"], 70_002 - 65_536);
    // A lost core batch is a gap: refused, then a re-seed at a drained cut recovers.
    w.say("t1", "item1", " lost");
    let lost = w.core.drain_changes(1 << 20);
    assert!(!lost.changes.is_empty());
    w.say("t1", "item1", " next");
    let next = w.core.drain_changes(1 << 20);
    assert!(matches!(
        w.proj.apply_change_batch(&next),
        Err(ProjectionError::ChangeGap { .. })
    ));
    w.proj.seed_streams(&w.core).unwrap();
    w.pump();
    assert_eq!(w.text_of(&id("a1")), "already streaming and more lost next");
}

#[test]
fn a_burst_of_47_children_is_one_insert_and_running_ticks_are_silent() {
    let mut w = World::thread("p");
    w.set(vec![
        user("u", "launch"),
        FeedEntry::ChildCards {
            parent_thread_id: "p".into(),
            steer_label: Some("Steer".into()),
        },
        separator("end", "end"),
    ]);
    w.pump();
    let cards: Vec<_> = (0..47)
        .map(|i| {
            card(
                &format!("child-{i:02}"),
                Some("p"),
                if i < 20 { "running" } else { "idle" },
                i < 20,
                "",
            )
        })
        .collect();
    let before = w.ops();
    let told = w.cards(cards);
    assert_eq!(told.child_lists, [child_list_key("p")]);
    w.pump();
    assert_eq!(delta(before, w.ops()).insert, 1, "the burst is one insert");
    assert_eq!(w.ids().len(), 49);
    assert_eq!(w.ids()[48], id("end"));
    let first = child_row_id(&child_list_key("p"), None, "child-00");
    assert_eq!(w.row(&first)["status"], "running");
    assert_eq!(w.row(&first)["canSteer"], true);
    assert_eq!(w.row(&first)["steerLabel"], "Steer");
    assert_eq!(
        w.row(&child_row_id(&child_list_key("p"), None, "child-30"))["status"],
        "waiting",
        "never ran"
    );
    // Running children tick their excerpt: nothing changes, even when a frame tells the list anyway.
    let before = w.ops();
    for tick in 0..10 {
        let ticks: Vec<_> = (0..20)
            .map(|i| {
                card(
                    &format!("child-{i:02}"),
                    Some("p"),
                    "running",
                    true,
                    &format!("excerpt {tick}"),
                )
            })
            .collect();
        w.cards(ticks);
        let forced = IndexNotifications {
            child_lists: vec![child_list_key("p")],
            ..Default::default()
        };
        w.proj.apply_index_notifications(&w.indexes, &forced);
        w.pump();
    }
    assert_eq!(delta(before, w.ops()).structural(), 0);
    // One child finishes: one update, with its answer.
    let before = w.ops();
    let mut done = card("child-03", Some("p"), "idle", false, "all green");
    done.latest_run_outcome = Some("completed".into());
    w.cards(vec![done]);
    w.pump();
    let d = delta(before, w.ops());
    assert_eq!((d.update_item, d.structural()), (1, 1), "{d:?}");
    let row = w.row(&child_row_id(&child_list_key("p"), None, "child-03"));
    assert_eq!(
        (row["status"].clone(), row["detail"].clone()),
        ("done".into(), "all green".into())
    );
    assert!(row.get("canSteer").is_none());
    // Re-parented away: its row goes.
    w.cards(vec![card(
        "child-04",
        Some("elsewhere"),
        "running",
        true,
        "",
    )]);
    w.pump();
    assert_eq!(w.ids().len(), 48);
    // Placed by itself after the first row: it leaves the section and shows there.
    w.set(vec![
        user("u", "launch"),
        FeedEntry::ChildCard {
            parent_thread_id: "p".into(),
            thread_id: "child-05".into(),
            node_id: None,
            steer_label: None,
        },
        FeedEntry::ChildCards {
            parent_thread_id: "p".into(),
            steer_label: Some("Steer".into()),
        },
        separator("end", "end"),
    ]);
    w.pump();
    assert_eq!(
        w.ids()[1],
        child_row_id(&child_list_key("p"), None, "child-05")
    );
    assert_eq!(w.ids().len(), 48);
    assert!(
        w.row(&w.ids()[1]).get("steerLabel").is_none(),
        "this placement has no Steer title"
    );
}

#[test]
fn followed_threads_show_as_bot_activity() {
    let mut w = World::new(bot_scope("bot1"), ProjectorOptions::default());
    let follow = |thread: &str, task: &str, status: Option<&str>| FollowedThread {
        environment_id: "env-local".into(),
        thread_id: thread.into(),
        task_id: task.into(),
        done_means: Some("tests pass".into()),
        status: status.map(str::to_owned),
        pull_request: None,
    };
    w.indexes.replace_followed_threads(
        "bot1",
        vec![
            follow("t1", "k1", Some("running")),
            follow("t2", "k2", Some("waiting_input")),
            follow("t2", "k2", Some("waiting_input")),
            follow("t3", "k3", Some("something new")),
            follow("t1", "k9", Some("completed")),
        ],
    );
    let titles = vec![FollowTitle {
        environment_id: "env-local".into(),
        thread_id: "t1".into(),
        title: "Fix CI".into(),
    }];
    w.set(vec![FeedEntry::FollowedThreads {
        bot_id: "bot1".into(),
        titles,
        fallback_title: "Followed thread".into(),
    }]);
    w.pump();
    let rid = |t: &str, k: &str| follow_row_id("bot1", "env-local", t, k);
    assert_eq!(
        w.ids(),
        [
            rid("t1", "k1"),
            rid("t2", "k2"),
            rid("t3", "k3"),
            rid("t1", "k9")
        ],
        "a repeated row shows once"
    );
    let statuses: Vec<_> = w
        .feed
        .rows()
        .iter()
        .map(|r| r["status"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(statuses, ["running", "waiting", "running", "done"]);
    assert_eq!(w.row(&rid("t1", "k1"))["title"], "Fix CI");
    assert_eq!(w.row(&rid("t2", "k2"))["title"], "Followed thread");
    assert_eq!(w.row(&rid("t2", "k2"))["detail"], "tests pass");
    let before = w.ops();
    let told = w
        .indexes
        .follow_thread("bot1", follow("t1", "k1", Some("failed")));
    w.proj.apply_index_notifications(&w.indexes, &told);
    w.pump();
    assert_eq!(delta(before, w.ops()).update_item, 1);
    assert_eq!(w.row(&rid("t1", "k1"))["status"], "failed");
    let told = w.indexes.unfollow_thread("bot1", "env-local", "t2");
    w.proj.apply_index_notifications(&w.indexes, &told);
    w.pump();
    assert_eq!(w.ids().len(), 3);
}

#[test]
fn unlisted_replies_show_until_a_row_takes_them() {
    let opts = ProjectorOptions {
        show_unlisted_replies: true,
        ..Default::default()
    };
    let mut w = World::new(thread_scope("t1"), opts);
    w.run_started("t1", "run1");
    w.set(vec![user("u", "hi")]);
    w.say("t1", "r1", "  ");
    w.pump();
    assert_eq!(w.ids().len(), 1);
    w.say("t1", "r1", "Hi");
    w.pump();
    assert_eq!(w.ids().len(), 2);
    assert!(w.ids()[1].starts_with("live:t1:=run1:r1"), "{:?}", w.ids());
    assert_eq!(w.text_of(&w.ids()[1]), "  Hi");
    // Reasoning streams never show on their own.
    w.core.apply_text_append(
        &thread_scope("t1"),
        &TextAppendInput {
            source_thread: "t1".into(),
            item_id: "think".into(),
            offset: 0,
            text: "hmm".into(),
            replace: false,
            stream_kind: Some(StreamKind::ReasoningText),
        },
    );
    w.pump();
    assert_eq!(w.ids().len(), 2);
    w.set(vec![
        user("u", "hi"),
        reply("a", "t1", "r1", "", None).into(),
    ]);
    w.pump();
    assert_eq!(w.ids(), [id("u"), id("a")]);
    assert_eq!(w.text_of(&id("a")), "  Hi");
    let before = w.ops();
    w.say("t1", "r1", " there");
    w.pump();
    assert_eq!(
        delta(before, w.ops()).append_text,
        1,
        "the listed row streams on the fast path"
    );
}

#[test]
fn bad_entries_change_nothing() {
    let mut w = World::thread("t1");
    w.set(vec![user("a", "x")]);
    w.pump();
    let dup = w
        .proj
        .set_entries(vec![user("a", "x"), separator("a", "y")], &w.indexes);
    assert_eq!(dup, Err(ProjectionError::DuplicateRow { id: id("a") }));
    let sections = vec![
        FeedEntry::ChildCards {
            parent_thread_id: "p".into(),
            steer_label: None,
        },
        FeedEntry::ChildCards {
            parent_thread_id: "p".into(),
            steer_label: None,
        },
    ];
    assert!(matches!(
        w.proj.set_entries(sections, &w.indexes),
        Err(ProjectionError::DuplicateSection { .. })
    ));
    let html = EntryRow::new(
        "h",
        RowBody::HtmlRender {
            uri: "file:///etc/passwd".into(),
            title: "x".into(),
            height: 10.0,
            preload_script: None,
            theme_script: None,
            restore_label: None,
        },
    );
    assert!(matches!(
        w.proj.set_entries(vec![html.into()], &w.indexes),
        Err(ProjectionError::InvalidRow { .. })
    ));
    let lane_on_diff = EntryRow::new(
        "d",
        RowBody::Diff {
            path: "a".into(),
            additions: 1,
            deletions: 0,
            turn_id: None,
        },
    )
    .with_text("x");
    assert!(matches!(
        w.proj.set_entries(vec![lane_on_diff.into()], &w.indexes),
        Err(ProjectionError::InvalidRow { .. })
    ));
    assert_eq!(w.pump(), 0);
    assert_eq!(w.ids(), [id("a")]);
    // Keys with the id separators stay distinct.
    w.set(vec![user("a:b", "1"), user("a%3Ab", "2")]);
    w.pump();
    assert_eq!(w.ids(), ["row:a%3Ab", "row:a%253Ab"]);
}

#[test]
fn large_inserts_split_from_the_tail() {
    let mut w = World::thread("t1");
    w.budget = 300;
    w.keep_batches = true;
    let entries: Vec<FeedEntry> = (0..20)
        .map(|i| user(&format!("u{i:02}"), &"x".repeat(100)))
        .collect();
    w.set(entries);
    w.pump();
    assert!(w.batches.len() > 5);
    let first: serde_json::Value = serde_json::from_str(&w.batches[0]).unwrap();
    let rows = first["ops"][0]["rows"].as_array().unwrap();
    assert_eq!(
        rows.last().unwrap()["id"],
        id("u19"),
        "the rows at the end go first"
    );
    assert_eq!(w.ids().len(), 20);
}

#[test]
fn markdown_follows_the_shown_text() {
    let opts = ProjectorOptions {
        markdown: true,
        ..Default::default()
    };
    let mut w = World::new(thread_scope("t1"), opts);
    w.set(vec![reply("a", "t1", "m", "", Some(true)).into()]);
    let text = "# Title\n\nSome **bold** text with \u{60}code\u{60}.\n\n- one\n- two 😀\n\n\u{60}\u{60}\u{60}rust\nfn main() {}\n\u{60}\u{60}\u{60}\n\nTail paragraph";
    for piece in text.split_inclusive(' ') {
        w.say("t1", "m", piece);
        w.pump();
    }
    w.proj.drain_markdown(&id("a")).unwrap();
    let md = w.proj.markdown(&id("a")).unwrap();
    assert_eq!(md.source(), text);
    let parsed = goat2_client_markdown::parse(text);
    let blocks = md.blocks();
    assert_eq!(blocks.len(), parsed.len());
    for (a, b) in blocks.iter().zip(&parsed) {
        assert_eq!(a.nodes, b.nodes);
    }
    assert_eq!(md.stats().resets, 0, "pure appends never reparse");
    assert!(w.proj.markdown(&id("missing")).is_none());
}

/// A small, fixed pseudo-random sequence (no dependency).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[test]
fn random_interleavings_are_always_accepted() {
    const PIECES: [&str; 8] = ["a", "bc ", "😀", "한국어 ", "\n", " ", "e\u{301}", "👩‍👩‍👧"];
    let mut seen: BTreeMap<String, u64> = BTreeMap::new();
    for seed in 1..=12u64 {
        let mut rng = Lcg(seed);
        let opts = ProjectorOptions {
            show_unlisted_replies: seed % 2 == 0,
            markdown: seed % 3 == 0,
        };
        let mut w = World::new(thread_scope("t"), opts);
        let mut run = 0;
        w.run_started("t", "run0");
        let mut tool_end = [0u64; 3];
        for step in 0..500 {
            match rng.below(12) {
                0 | 1 => {
                    let n = rng.below(9) as usize;
                    let mut entries: Vec<FeedEntry> = Vec::new();
                    let mut keys: Vec<u64> = (0..9).collect();
                    for i in 0..keys.len() {
                        let j = i + rng.below((keys.len() - i) as u64) as usize;
                        keys.swap(i, j);
                    }
                    for &k in &keys[..n] {
                        let key = format!("k{k}");
                        let committed = PIECES[rng.below(8) as usize].repeat(rng.below(3) as usize);
                        let item = format!("i{}", k % 4);
                        let entry = match rng.below(6) {
                            0 => EntryRow::new(&key, assistant(None))
                                .with_text(&committed)
                                .with_live("t", &item, None),
                            1 => EntryRow::new(&key, assistant(Some(true)))
                                .with_text(&committed)
                                .with_live("t", &item, None)
                                .hidden_while_blank(),
                            2 => EntryRow::new(
                                &key,
                                RowBody::Reasoning {
                                    collapsed: None,
                                    label: None,
                                },
                            )
                            .with_live("t", &item, None),
                            3 => tool(&key, "t", &format!("c{}", k % 3), WorkStatus::Running)
                                .with_output(TextLane::new(0, committed.clone())),
                            4 => EntryRow::new(
                                &key,
                                RowBody::Status {
                                    tone: StatusTone::Danger,
                                },
                            )
                            .with_text(&committed),
                            _ => EntryRow::new(
                                &key,
                                RowBody::Separator {
                                    label: committed.clone(),
                                },
                            ),
                        };
                        entries.push(entry.into());
                    }
                    if rng.below(3) == 0 {
                        let at = rng.below(entries.len() as u64 + 1) as usize;
                        entries.insert(
                            at,
                            FeedEntry::ChildCards {
                                parent_thread_id: "t".into(),
                                steer_label: None,
                            },
                        );
                    }
                    w.set(entries);
                }
                2..=4 => {
                    let item = format!("i{}", rng.below(4));
                    let mut text = String::new();
                    for _ in 0..=rng.below(4) {
                        text.push_str(PIECES[rng.below(8) as usize]);
                    }
                    w.say("t", &item, &text);
                }
                5 => {
                    let c = rng.below(3) as usize;
                    let text = "out😀\n".repeat(1 + rng.below(4000) as usize);
                    w.frame(
                        "t",
                        &format!("c{c}"),
                        tool_end[c],
                        &text,
                        StreamKind::CommandOutput,
                    );
                    tool_end[c] += text.encode_utf16().count() as u64;
                }
                6 => {
                    let item = if rng.below(2) == 0 {
                        format!("i{}", rng.below(4))
                    } else {
                        format!("c{}", rng.below(3))
                    };
                    w.item_completed("t", &format!("run{run}"), &item);
                }
                7 => {
                    if rng.below(4) == 0 {
                        w.core.reset_source(&thread_scope("t"), "t");
                    } else {
                        let seq = w.next_seq();
                        w.log(
                            "t",
                            LogEvent::RunFinished {
                                seq,
                                run_id: format!("run{run}"),
                            },
                        );
                        run += 1;
                        w.run_started("t", &format!("run{run}"));
                    }
                    tool_end = [0; 3];
                }
                8 => {
                    let i = rng.below(6);
                    let running = rng.below(2) == 0;
                    let status = if running { "running" } else { "idle" };
                    w.cards(vec![card(
                        &format!("ch{i}"),
                        Some("t"),
                        status,
                        running,
                        &format!("e{step}"),
                    )]);
                }
                9 => {
                    // A batch lost on the way: the projector resends the window from the feed's revision.
                    if w.proj.drain(1 + rng.below(2000)).is_some() {
                        let native = w.feed.state.revision;
                        w.proj.reset_window(native);
                    }
                }
                _ => {
                    w.budget = 1 + rng.below(3000);
                    w.core_budget = 1 + rng.below(3000);
                    w.pump();
                }
            }
            if step % 17 == 0 {
                w.pump();
            }
        }
        w.pump();
        w.check_cards_from_scratch(opts);
        assert_eq!(w.proj.stats().queued_ops, 0);
        assert!(w.feed.batches > 0, "seed {seed}");
        for (op, n) in &w.feed.ops_by_kind {
            *seen.entry(op.clone()).or_default() += n;
        }
    }
    let kinds: Vec<&str> = seen.keys().map(String::as_str).collect();
    assert_eq!(
        kinds,
        [
            "appendText",
            "insert",
            "remove",
            "replaceText",
            "resetWindow",
            "updateItem"
        ],
        "{seen:?}"
    );
}

#[test]
fn an_append_never_lands_on_text_from_another_source() {
    use goat2_client_core::{Change, ChangeBatch, ItemKey, StreamLane};
    let mut w = World::thread("t1");
    let scope = thread_scope("t1");
    let item = ItemKey {
        source_thread: "t1".into(),
        run_id: Some("run1".into()),
        item_id: "a1".into(),
    };
    let mut revision = 0;
    let mut batch = |changes: Vec<Change>| {
        revision += 1;
        ChangeBatch {
            from_revision: revision - 1,
            revision,
            changes,
            has_more: false,
        }
    };
    w.set(vec![
        reply("a1", "t1", "a1", "", None).into(),
        reply("a2", "t1", "a1", "", None).into(),
    ]);
    let replaced = Change::TextReplaced {
        scope: scope.clone(),
        item: item.clone(),
        lane: StreamLane::Text,
        kind: StreamKind::AssistantText,
        base: 0,
        text: "abc".into(),
        rev: 0,
    };
    let cleared = Change::ItemCleared {
        scope: scope.clone(),
        item: item.clone(),
        lane: StreamLane::Text,
    };
    w.proj
        .apply_change_batch(&batch(vec![replaced, cleared]))
        .unwrap();
    w.pump_feed();
    // Newer committed text of the same length on one row: it shows it (its end equals the stream's end); the other
    // row still shows the settled stream, so the stream is kept.
    w.set(vec![
        reply("a1", "t1", "a1", "xyz", None).into(),
        reply("a2", "t1", "a1", "", None).into(),
    ]);
    w.pump_feed();
    assert_eq!(w.text_of(&id("a1")), "xyz");
    assert_eq!(w.text_of(&id("a2")), "abc");
    // The stream goes on: the row must show the stream's text, not "xyz" plus the new text.
    let appended = Change::TextAppended {
        scope,
        item,
        lane: StreamLane::Text,
        kind: StreamKind::AssistantText,
        offset: 3,
        text: "def".into(),
        base: 0,
        rev: 0,
    };
    let before = w.ops();
    w.proj.apply_change_batch(&batch(vec![appended])).unwrap();
    w.pump_feed();
    let d = delta(before, w.ops());
    assert_eq!(
        (d.append_text, d.replace_text),
        (1, 1),
        "a2 appends, a1 is replaced (never appended to): {d:?}"
    );
    assert_eq!(w.text_of(&id("a1")), "abcdef");
    assert_eq!(w.text_of(&id("a2")), "abcdef");
}

#[test]
fn an_unlisted_reply_survives_its_completion_until_a_row_adopts_it() {
    let opts = ProjectorOptions {
        show_unlisted_replies: true,
        ..Default::default()
    };
    let mut w = World::new(thread_scope("t1"), opts);
    w.run_started("t1", "run1");
    w.set(vec![user("u", "hi")]);
    w.pump();
    // The first text and the completion in one core batch.
    w.say("t1", "r1", "Whole answer");
    w.item_completed("t1", "run1", "r1");
    w.pump();
    assert_eq!(w.ids().len(), 2, "{:?}", w.ids());
    let live = w.ids()[1].clone();
    assert_eq!(w.text_of(&live), "Whole answer");
    assert_eq!(w.row(&live)["streaming"], false);
    // An unrelated structural change keeps it.
    w.set(vec![user("u", "hi"), separator("s", "now")]);
    w.pump();
    assert_eq!(w.ids(), [id("u"), id("s"), live.clone()]);
    // A row adopts it before its committed text is known: the streamed text stays.
    w.set(vec![
        user("u", "hi"),
        separator("s", "now"),
        reply("a", "t1", "r1", "", None).into(),
    ]);
    w.pump();
    assert_eq!(w.ids(), [id("u"), id("s"), id("a")]);
    assert_eq!(w.text_of(&id("a")), "Whole answer");
    // Then the final text arrives.
    w.set(vec![
        user("u", "hi"),
        separator("s", "now"),
        reply("a", "t1", "r1", "Whole answer.", None).into(),
    ]);
    w.pump();
    assert_eq!(w.text_of(&id("a")), "Whole answer.");
}

#[test]
fn a_placed_card_outside_any_list_still_updates() {
    let mut w = World::thread("p");
    let placed = FeedEntry::ChildCard {
        parent_thread_id: "p".into(),
        thread_id: "solo".into(),
        node_id: None,
        steer_label: None,
    };
    w.set(vec![user("u", "x"), placed]);
    w.pump();
    assert_eq!(w.ids(), [id("u")]);
    // A parentless card is in no child list: recording it tells no list.
    let told = w.cards(vec![card("solo", None, "running", true, "")]);
    assert!(told.child_lists.is_empty());
    w.pump();
    let row = child_row_id(&child_list_key("p"), None, "solo");
    assert_eq!(w.ids(), [id("u"), row.clone()]);
    let mut done = card("solo", None, "idle", false, "finished it");
    done.latest_run_outcome = Some("completed".into());
    w.cards(vec![done]);
    w.pump();
    assert_eq!(w.row(&row)["status"], "done");
    let told = w.indexes.remove_card("solo", None);
    w.proj.apply_index_notifications(&w.indexes, &told);
    w.pump();
    assert_eq!(w.ids(), [id("u")]);
}

#[test]
fn finished_belongs_to_one_stream_and_one_binding() {
    let mut w = World::thread("t1");
    w.run_started("t1", "run1");
    w.set(vec![tool("cmd", "t1", "c1", WorkStatus::Running).into()]);
    w.frame("t1", "c1", 0, "first run\n", StreamKind::CommandOutput);
    w.item_completed("t1", "run1", "c1");
    w.pump();
    assert_eq!(w.row(&id("cmd"))["finished"], true);
    // The log is rewritten and the same item streams again: a new stream, not finished.
    w.core.reset_source(&thread_scope("t1"), "t1");
    w.run_started("t1", "run1");
    w.frame("t1", "c1", 0, "again\n", StreamKind::CommandOutput);
    w.pump();
    assert_eq!(w.text_of_lane(&id("cmd"), "output"), "again\n");
    assert!(
        w.row(&id("cmd")).get("finished").is_none(),
        "{}",
        w.row(&id("cmd"))
    );
    // Finished again, then the row binds another item: the latch does not follow it.
    w.item_completed("t1", "run1", "c1");
    w.pump();
    assert_eq!(w.row(&id("cmd"))["finished"], true);
    w.set(vec![tool("cmd", "t1", "c2", WorkStatus::Running).into()]);
    w.pump();
    assert!(w.row(&id("cmd")).get("finished").is_none());
}

#[test]
fn numbers_past_the_largest_safe_integer_are_refused() {
    const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
    let mut w = World::thread("t1");
    let at_limit = EntryRow::new(
        "ok",
        RowBody::User {
            pending: None,
            timestamp: None,
            meta: None,
            actions: None,
        },
    )
    .with_output(TextLane::new(0, ""));
    assert!(
        w.proj
            .set_entries(vec![at_limit.into()], &w.indexes)
            .is_err(),
        "a user row has no output lane"
    );
    let lane = |base: u64, text: &str| {
        let mut row = EntryRow::new(
            "s",
            RowBody::Status {
                tone: StatusTone::Info,
            },
        );
        row.text = Some(TextLane::new(base, text));
        FeedEntry::from(row)
    };
    let diff = |n: u64| {
        FeedEntry::from(EntryRow::new(
            "d",
            RowBody::Diff {
                path: "a".into(),
                additions: n,
                deletions: 0,
                turn_id: None,
            },
        ))
    };
    w.set(vec![
        lane(MAX_SAFE_INTEGER - 1, "x"),
        diff(MAX_SAFE_INTEGER),
    ]);
    w.pump();
    assert_eq!(w.row(&id("s"))["text"]["base"], MAX_SAFE_INTEGER - 1);
    for bad in [
        vec![lane(MAX_SAFE_INTEGER, "x")],
        vec![lane(u64::MAX, "")],
        vec![diff(MAX_SAFE_INTEGER + 1)],
    ] {
        assert!(matches!(
            w.proj.set_entries(bad, &w.indexes),
            Err(ProjectionError::InvalidRow { .. })
        ));
    }
    assert_eq!(w.pump(), 0);
}

#[test]
fn markdown_reads_each_streamed_byte_once() {
    let opts = ProjectorOptions {
        markdown: true,
        ..Default::default()
    };
    let mut w = World::new(thread_scope("t1"), opts);
    w.check_every = 50;
    w.set(vec![reply("a", "t1", "m", "", Some(true)).into()]);
    let mut text = String::new();
    let mut i = 0;
    while text.encode_utf16().count() < 28_000 {
        let token = match i % 9 {
            0 => "\n\n## Part ".to_owned(),
            3 => "\n- item 😀 ".to_owned(),
            5 => "\u{60}code\u{60} ".to_owned(),
            _ => format!("word{i} 한국어 "),
        };
        text.push_str(&token);
        w.say("t1", "m", &token);
        if i % 4 == 0 {
            w.pump();
            w.proj.drain_markdown(&id("a"));
        }
        i += 1;
    }
    w.pump();
    w.proj.drain_markdown(&id("a"));
    let md = w.proj.markdown(&id("a")).unwrap();
    assert_eq!(md.source(), text);
    let stats = md.stats();
    assert_eq!(stats.resets, 0);
    assert!(stats.bytes_fed <= text.len() as u64, "{stats:?}");
    assert!(
        stats.tail_bytes < 40 * text.len() as u64,
        "tail renders stay bounded: {stats:?}"
    );
}

#[test]
fn a_new_card_index_never_leaves_stale_rows() {
    let mut w = World::thread("p");
    let entries = || {
        vec![FeedEntry::ChildCards {
            parent_thread_id: "p".into(),
            steer_label: None,
        }]
    };
    w.set(entries());
    w.cards(vec![card("c1", Some("p"), "running", true, "")]);
    w.pump();
    let row = child_row_id(&child_list_key("p"), None, "c1");
    assert_eq!(w.row(&row)["status"], "running");
    // Reconnect: a fresh index restarts instance revisions, so the same card arrives under the same revision.
    let mut fresh = goat2_client_core::CardIndexes::new(None);
    let mut failed = card("c1", Some("p"), "failed", false, "boom");
    failed.latest_run_outcome = Some("failed".into());
    let told = fresh.record_cards(vec![failed]);
    w.indexes = fresh;
    w.proj.apply_index_notifications(&w.indexes, &told);
    w.pump();
    assert_eq!(w.row(&row)["status"], "failed");
}

#[test]
fn late_refusals_never_let_a_stale_batch_apply() {
    use std::collections::VecDeque;
    for seed in 1..=40u64 {
        let mut rng = Lcg(seed * 7919);
        let opts = ProjectorOptions {
            show_unlisted_replies: seed % 2 == 0,
            ..Default::default()
        };
        let mut w = World::new(thread_scope("t"), opts);
        w.run_started("t", "run1");
        let mut wire: VecDeque<String> = VecDeque::new();
        let mut refusals: VecDeque<u64> = VecDeque::new();
        let mut corrupted = 0;
        let mut deliver = |w: &mut World,
                           wire: &mut VecDeque<String>,
                           refusals: &mut VecDeque<u64>,
                           corrupt: bool,
                           rng: &mut Lcg| {
            while let Some(json) = wire.pop_front() {
                let mut batch: serde_json::Value = serde_json::from_str(&json).unwrap();
                let broken =
                    corrupt && rng.below(6) == 0 && !batch["ops"].as_array().unwrap().is_empty();
                if broken {
                    batch["ops"][0]["op"] = "bogus".into();
                    corrupted += 1;
                }
                let result = w.feed.try_apply_json(&batch.to_string());
                if result["accepted"] == false {
                    if !broken {
                        assert_eq!(
                            result["reason"], "revision_gap",
                            "seed {seed}: a stale batch was applied: {result}"
                        );
                    }
                    refusals.push_back(result["revision"].as_u64().unwrap());
                }
            }
        };
        for _ in 0..400 {
            match rng.below(9) {
                0 => {
                    let mut entries: Vec<FeedEntry> = Vec::new();
                    for k in 0..rng.below(6) {
                        let key = format!("k{}", (k + rng.below(3)) % 6);
                        if entries
                            .iter()
                            .any(|e| matches!(e, FeedEntry::Row(r) if r.key == key))
                        {
                            continue;
                        }
                        let item = format!("i{}", rng.below(3));
                        entries.push(match rng.below(3) {
                            0 => reply(&key, "t", &item, "", None).into(),
                            1 => reply(&key, "t", &item, "", None)
                                .hidden_while_blank()
                                .into(),
                            _ => user(&key, "x"),
                        });
                    }
                    w.set(entries);
                }
                1 | 2 => {
                    let item = format!("i{}", rng.below(3));
                    w.say("t", &item, ["a ", "😀", " ", "b\n"][rng.below(4) as usize]);
                }
                3 => w.item_completed("t", "run1", &format!("i{}", rng.below(3))),
                4 | 5 => {
                    w.pump_core();
                    if let Some(batch) = w.proj.drain(1 + rng.below(400)) {
                        wire.push_back(batch.to_json());
                    }
                }
                6 => deliver(&mut w, &mut wire, &mut refusals, true, &mut rng),
                7 => {
                    if let Some(native) = refusals.pop_front() {
                        w.proj.reset_window(native);
                    }
                }
                _ => w.pump_core(),
            }
        }
        // Settle: deliver everything, answer every refusal, until nothing is refused.
        for round in 0.. {
            assert!(round < 20, "seed {seed} does not converge");
            w.pump_core();
            while let Some(batch) = w.proj.drain(1 << 20) {
                wire.push_back(batch.to_json());
            }
            deliver(&mut w, &mut wire, &mut refusals, false, &mut rng);
            if refusals.is_empty() {
                break;
            }
            while let Some(native) = refusals.pop_front() {
                w.proj.reset_window(native);
            }
        }
        w.check();
        w.check_cards_from_scratch(opts);
        let _ = corrupted;
    }
}

#[test]
fn an_empty_final_text_replaces_the_draft() {
    let mut w = World::thread("t1");
    streamed(&mut w, "secret draft");
    w.item_completed("t1", "run1", "item1");
    w.pump();
    let mut row = reply("a1", "t1", "item1", "", None);
    row.text = Some(TextLane::new(0, ""));
    w.set(vec![row.into()]);
    w.pump();
    assert_eq!(
        w.text_of(&id("a1")),
        "",
        "committed text, even empty, is newer than the settled stream"
    );
}

#[test]
fn a_projector_opened_mid_stream_must_seed_first() {
    let mut w = World::thread("t1");
    w.run_started("t1", "run1");
    w.say("t1", "r1", "already said");
    let missed = w.core.drain_changes(1 << 20);
    assert!(missed.revision > 0);
    w.say("t1", "r1", " more");
    let next = w.core.drain_changes(1 << 20);
    assert_eq!(
        w.proj.apply_change_batch(&next),
        Err(ProjectionError::ChangeGap {
            expected: 0,
            got: missed.revision
        })
    );
}

#[test]
fn seeding_mid_stream_shows_live_and_hidden_rows_and_recovers_from_a_mismatch() {
    let opts = ProjectorOptions {
        show_unlisted_replies: true,
        ..Default::default()
    };
    let mut w = World::new(thread_scope("t1"), opts);
    w.run_started("t1", "run1");
    w.say("t1", "r1", "visible reply");
    w.say("t1", "r2", "   ");
    while w.core.drain_changes(1 << 20).has_more {}
    w.proj.seed_streams(&w.core).unwrap();
    w.set(vec![
        user("u", "q"),
        reply("slot", "t1", "r2", "", Some(true))
            .hidden_while_blank()
            .into(),
    ]);
    w.pump();
    assert_eq!(
        w.ids().len(),
        2,
        "the blank slot stays hidden, the unlisted reply shows: {:?}",
        w.ids()
    );
    assert_eq!(w.text_of(&w.ids()[1]), "visible reply");
    w.say("t1", "r2", "now it speaks");
    w.pump();
    assert_eq!(w.ids()[1], id("slot"));
    // A change that does not continue the held text: refused, the stream dropped; a re-seed at a drained cut recovers.
    use goat2_client_core::{Change, ChangeBatch, ItemKey, StreamLane};
    let item = ItemKey {
        source_thread: "t1".into(),
        run_id: Some("run1".into()),
        item_id: "r2".into(),
    };
    let bad = Change::TextAppended {
        scope: thread_scope("t1"),
        item,
        lane: StreamLane::Text,
        kind: StreamKind::AssistantText,
        offset: 999,
        text: "?".into(),
        base: 0,
        rev: 0,
    };
    let revision = w.core.revision();
    let batch = ChangeBatch {
        from_revision: revision,
        revision,
        changes: vec![bad],
        has_more: false,
    };
    assert!(matches!(
        w.proj.apply_change_batch(&batch),
        Err(ProjectionError::TextMismatch { .. })
    ));
    w.pump_feed();
    w.proj.seed_streams(&w.core).unwrap();
    w.say("t1", "r2", "!");
    w.pump();
    assert_eq!(w.text_of(&id("slot")), "   now it speaks!");
}

#[test]
fn a_projector_taking_over_a_view_refuses_the_old_ones_batches() {
    let mut w = World::thread("t1");
    w.budget = 200;
    let entries: Vec<FeedEntry> = (0..12)
        .map(|i| user(&format!("u{i}"), &"text ".repeat(8)))
        .collect();
    w.set(entries.clone());
    let b1 = w.proj.drain(w.budget).unwrap();
    let in_flight = w.proj.drain(w.budget).unwrap();
    w.feed.apply_json(&b1.to_json());
    // The scope is reopened: a new projector takes the view over while the old batch is still on its way.
    let floor = w.proj.issued_revision();
    w.proj = goat2_client_core::RowProjector::for_view(
        thread_scope("t1"),
        ProjectorOptions::default(),
        w.feed.state.revision,
        floor,
    );
    w.set(vec![user("fresh", "new rows")]);
    let reset = w.proj.drain(1 << 20).unwrap();
    assert!(reset.revision > floor);
    w.feed.apply_json(&reset.to_json());
    let stale = w.feed.try_apply_json(&in_flight.to_json());
    assert_eq!(
        (stale["accepted"].clone(), stale["reason"].clone()),
        (false.into(), "revision_gap".into())
    );
    w.pump();
    assert_eq!(w.ids(), [id("fresh")]);
}

#[test]
fn replaced_indexes_clear_the_card_rows_they_no_longer_hold() {
    let mut w = World::new(bot_scope("bot"), ProjectorOptions::default());
    let follow = FollowedThread {
        environment_id: "env-local".into(),
        thread_id: "t1".into(),
        task_id: "k".into(),
        done_means: None,
        status: None,
        pull_request: None,
    };
    w.indexes.replace_followed_threads("bot", vec![follow]);
    w.set(vec![
        FeedEntry::ChildCards {
            parent_thread_id: "p".into(),
            steer_label: None,
        },
        FeedEntry::FollowedThreads {
            bot_id: "bot".into(),
            titles: Vec::new(),
            fallback_title: "Followed".into(),
        },
    ]);
    w.cards(vec![card("c1", Some("p"), "running", true, "")]);
    w.pump();
    assert_eq!(w.ids().len(), 2);
    // Account switch: a fresh, empty index.
    w.indexes = goat2_client_core::CardIndexes::new(None);
    w.proj.refresh_cards(&w.indexes);
    w.pump();
    assert!(w.ids().is_empty(), "{:?}", w.ids());
    // A fresh index that holds other cards shows those.
    w.indexes
        .record_cards(vec![card("c2", Some("p"), "idle", false, "")]);
    w.proj.refresh_cards(&w.indexes);
    w.pump();
    assert_eq!(w.ids(), [child_row_id(&child_list_key("p"), None, "c2")]);
}

#[test]
fn a_reseed_keeps_text_the_core_no_longer_holds() {
    let opts = ProjectorOptions {
        show_unlisted_replies: true,
        ..Default::default()
    };
    let mut w = World::new(thread_scope("t1"), opts);
    w.run_started("t1", "run1");
    w.say("t1", "r1", "the whole answer");
    w.item_completed("t1", "run1", "r1");
    w.pump();
    assert_eq!(w.ids().len(), 1);
    // A lost batch, then a re-seed at a drained cut: the core no longer holds the completed reply.
    w.say("t1", "r2", "x");
    let _lost = w.core.drain_changes(1 << 20);
    w.say("t1", "r2", "y");
    let next = w.core.drain_changes(1 << 20);
    assert!(w.proj.apply_change_batch(&next).is_err());
    w.proj.seed_streams(&w.core).unwrap();
    w.pump();
    w.set(vec![separator("s", "unrelated")]);
    w.pump();
    w.set(vec![
        separator("s", "unrelated"),
        reply("a", "t1", "r1", "", None).into(),
    ]);
    w.pump();
    assert_eq!(w.text_of(&id("a")), "the whole answer");
}

#[test]
fn no_revision_past_the_largest_safe_integer() {
    use goat2_client_core::projection::MAX_SAFE_INTEGER;
    let mut w = World::thread("t1");
    w.set(vec![user("u", "x")]);
    w.proj.reset_window(MAX_SAFE_INTEGER - 1);
    let last = w.proj.drain(1 << 20).unwrap();
    assert_eq!(last.revision, MAX_SAFE_INTEGER);
    w.set(vec![user("u", "y")]);
    assert!(
        w.proj.drain(1 << 20).is_none(),
        "the view is out of revisions"
    );
    w.proj.reset_window(MAX_SAFE_INTEGER);
    assert!(w.proj.drain(1 << 20).is_none());
}
