//! The Part 12 stress workload (`apps/mobile/src/perf/stressWorkload.ts`, ported in `support/stress_workload.rs` and
//! proven by its pinned fingerprint) replayed in 8 ms frames through `ClientCore`, `CardIndexes` and one projector per
//! scope: the 28,000-line coordinator thread with its 47 children and 15 tools, and the GOAT Bot that follows it. Every
//! batch goes through the ported native feed. The summary is pinned in `tests/fixtures/projection-stress.json`
//! (`GOAT2_UPDATE_GOLDEN=1` rewrites it).

#[path = "support/stress_workload.rs"]
mod workload;
#[path = "support/projection_world.rs"]
mod world;

use goat2_client_core::indexes::child_list_key;
use goat2_client_core::projection::{
    FollowTitle, ProjectorOptions, RowBody, TextLane, WorkStatus, child_row_id, named_row_id,
};
use goat2_client_core::{ChildCard, EntryRow, FeedEntry, FollowedThread, StreamKind};
use serde_json::{Value, json};
use std::collections::HashMap;
use workload::{Event, Workload};
use world::{World, bot_scope, thread_scope};

const ENV: &str = "env-local";
const RUN: &str = "run-stress";

fn child_card(child: &workload::Child, excerpt: &str) -> ChildCard {
    let active = child.active;
    let mut card = world::card(
        &child.id,
        Some(&child.parent_thread_id),
        if active { "running" } else { "idle" },
        active,
        excerpt,
    );
    card.title = child.title.clone();
    match child.status {
        "waiting" => card.needs_you_kind = Some("input".into()),
        "completed" => card.latest_run_outcome = Some("completed".into()),
        "failed" => card.latest_run_outcome = Some("failed".into()),
        "stopped" => card.latest_run_outcome = Some("stopped_by_person".into()),
        _ => {}
    }
    card
}

struct ToolState {
    id: String,
    status: WorkStatus,
    end: u64,
}

fn thread_entries(w: &Workload, tools: &[ToolState]) -> Vec<FeedEntry> {
    let mut entries: Vec<FeedEntry> = w
        .transcript
        .iter()
        .map(|m| {
            let body = if m.user {
                RowBody::User {
                    pending: None,
                    timestamp: None,
                    meta: None,
                    actions: None,
                }
            } else {
                RowBody::Assistant {
                    streaming: None,
                    model: Some("stress".into()),
                    meta: None,
                    actions: None,
                }
            };
            EntryRow::new(&m.id, body).with_text(&m.text).into()
        })
        .collect();
    entries.push(FeedEntry::ChildCards {
        parent_thread_id: w.thread_id.clone(),
        steer_label: Some("Steer".into()),
    });
    for tool in tools {
        let body = RowBody::Tool {
            title: tool.id.clone(),
            status: tool.status,
            summary: None,
            collapsed: None,
            finished: None,
        };
        entries.push(
            EntryRow::new(&tool.id, body)
                .with_live(&w.thread_id, &tool.id, None)
                .into(),
        );
    }
    let reply = EntryRow::new(
        &w.stream_message_id,
        RowBody::Assistant {
            streaming: Some(true),
            model: None,
            meta: None,
            actions: None,
        },
    )
    .with_text("")
    .with_live(&w.thread_id, &w.stream_message_id, None);
    entries.push(reply.into());
    entries
}

fn bot_entries(w: &Workload) -> Vec<FeedEntry> {
    let mut titles = vec![FollowTitle {
        environment_id: ENV.into(),
        thread_id: w.thread_id.clone(),
        title: "Coordinator".into(),
    }];
    for child in &w.children {
        titles.push(FollowTitle {
            environment_id: ENV.into(),
            thread_id: child.id.clone(),
            title: child.title.clone(),
        });
    }
    vec![
        EntryRow::new(
            "ask",
            RowBody::User {
                pending: None,
                timestamp: None,
                meta: None,
                actions: None,
            },
        )
        .with_text("status?")
        .into(),
        EntryRow::new(
            "run-reply:stress:0",
            RowBody::Assistant {
                streaming: Some(true),
                model: None,
                meta: None,
                actions: None,
            },
        )
        .with_live(&w.thread_id, &w.stream_message_id, None)
        .hidden_while_blank()
        .into(),
        FeedEntry::FollowedThreads {
            bot_id: w.bot_id.clone(),
            titles,
            fallback_title: "Followed thread".into(),
        },
    ]
}

/// Ids an op names.
fn named(op: &Value) -> Vec<String> {
    let s = |v: &Value| v.as_str().unwrap().to_owned();
    match op["op"].as_str().unwrap() {
        "insert" | "resetWindow" => op["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| s(&r["id"]))
            .collect(),
        "updateItem" => vec![s(&op["row"]["id"])],
        "remove" => op["ids"].as_array().unwrap().iter().map(s).collect(),
        _ => vec![s(&op["id"])],
    }
}

/// Op names per row id, in order.
fn ops_by_row(batches: &[String]) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for batch in batches {
        let batch: Value = serde_json::from_str(batch).unwrap();
        for op in batch["ops"].as_array().unwrap() {
            for id in named(op) {
                out.entry(id)
                    .or_default()
                    .push(op["op"].as_str().unwrap().to_owned());
            }
        }
    }
    out
}

fn op_summary(w: &World) -> Value {
    let ops = w.ops();
    json!({
        "batches": w.feed.batches,
        "rows": w.feed.state.rows.len(),
        "insert": ops.insert,
        "appendText": ops.append_text,
        "replaceText": ops.replace_text,
        "updateItem": ops.update_item,
        "remove": ops.remove,
        "resetWindow": ops.reset_window,
    })
}

#[test]
fn the_rust_port_is_the_same_workload() {
    let w = workload::create(workload::DEFAULT_SEED);
    assert_eq!(
        w.transcript.iter().map(|m| m.line_count).sum::<usize>(),
        28_000
    );
    assert_eq!(w.children.len(), 47);
    assert_eq!(w.followed_thread_ids.len(), 6);
    assert_eq!(workload::fingerprint(&w), workload::PINNED_FINGERPRINT);
    assert_ne!(
        workload::fingerprint(&workload::create(7)),
        workload::PINNED_FINGERPRINT
    );
    assert!(
        String::from_utf16(&w.streamed_text).is_ok(),
        "the whole reply has no lone surrogate"
    );
}

#[test]
fn the_stress_workload_replays_through_both_scopes() {
    let w = workload::create(workload::DEFAULT_SEED);
    let mut thread = World::new(thread_scope(&w.thread_id), ProjectorOptions::default());
    thread.keep_batches = true;
    thread.check_every = 25;
    thread.budget = 64 * 1024;
    thread.core_budget = 16 * 1024;
    let mut bot = World::new(
        bot_scope(&w.bot_id),
        ProjectorOptions {
            markdown: true,
            ..Default::default()
        },
    );
    bot.keep_batches = true;
    bot.budget = 16 * 1024;
    thread.run_started(&w.thread_id, RUN);
    bot.run_started(&w.thread_id, RUN);

    let mut tools: Vec<ToolState> = Vec::new();
    thread.set(thread_entries(&w, &tools));
    bot.set(bot_entries(&w));
    thread.pump();
    bot.pump();
    // The 47 children arrive in one burst.
    let before = thread.ops();
    thread.cards(w.children.iter().map(|c| child_card(c, "")).collect());
    thread.pump();
    assert_eq!(
        world::delta(before, thread.ops()).insert,
        1,
        "47 children, one insert"
    );

    let mut carry: Vec<u16> = Vec::new();
    let mut moved_units = 0;
    let mut frame = u64::MAX;
    let mut frames = 0u64;
    for e in &w.events {
        if e.at_ms / 8 != frame {
            if frame != u64::MAX {
                thread.pump();
                bot.pump();
                frames += 1;
            }
            frame = e.at_ms / 8;
        }
        match &e.event {
            Event::StreamChunk {
                utf16_offset, text, ..
            } => {
                // A Rust string cannot end inside a surrogate pair: the half goes with the next chunk.
                let offset = (*utf16_offset - carry.len()) as u64;
                let mut units = std::mem::take(&mut carry);
                units.extend_from_slice(text);
                if units.last().is_some_and(|u| (0xd800..=0xdbff).contains(u)) {
                    carry.push(units.pop().unwrap());
                    moved_units += 1;
                }
                let piece = String::from_utf16(&units).expect("chunk pieces are well formed");
                thread.frame(
                    &w.thread_id,
                    &w.stream_message_id,
                    offset,
                    &piece,
                    StreamKind::AssistantText,
                );
                bot.frame(
                    &w.thread_id,
                    &w.stream_message_id,
                    offset,
                    &piece,
                    StreamKind::AssistantText,
                );
            }
            Event::ChildTick {
                child_id, excerpt, ..
            } => {
                let child = w.children.iter().find(|c| &c.id == child_id).unwrap();
                thread.cards(vec![child_card(child, excerpt)]);
            }
            Event::ToolStart { tool_id, .. } => {
                tools.push(ToolState {
                    id: tool_id.clone(),
                    status: WorkStatus::Running,
                    end: 0,
                });
                thread.set(thread_entries(&w, &tools));
            }
            Event::ToolProgress { tool_id, output } => {
                let tool = tools.iter_mut().find(|t| &t.id == tool_id).unwrap();
                let text = format!("{output}\n");
                thread.frame(
                    &w.thread_id,
                    tool_id,
                    tool.end,
                    &text,
                    StreamKind::CommandOutput,
                );
                tool.end += text.encode_utf16().count() as u64;
            }
            Event::ToolFinish { tool_id, ok } => {
                tools.iter_mut().find(|t| &t.id == tool_id).unwrap().status = if *ok {
                    WorkStatus::Done
                } else {
                    WorkStatus::Failed
                };
                thread.set(thread_entries(&w, &tools));
                thread.item_completed(&w.thread_id, RUN, tool_id);
            }
            Event::BotFollowed {
                thread_id, status, ..
            } => {
                let row = FollowedThread {
                    environment_id: ENV.into(),
                    thread_id: thread_id.clone(),
                    task_id: format!("task-{thread_id}"),
                    done_means: None,
                    status: Some((*status).to_owned()),
                    pull_request: None,
                };
                let told = bot.indexes.follow_thread(&w.bot_id, row);
                bot.proj.apply_index_notifications(&bot.indexes, &told);
            }
        }
    }
    thread.pump();
    bot.pump();
    frames += 1;
    thread.check();
    bot.check();
    let pair_splits = w
        .events
        .iter()
        .filter(|e| {
            matches!(
                e.event,
                Event::StreamChunk {
                    splits: Some("surrogate-pair"),
                    ..
                }
            )
        })
        .count();
    assert_eq!(
        pair_splits, 2,
        "the ten split cases cycle: the surrogate-pair case comes twice"
    );
    assert_eq!(
        moved_units, pair_splits,
        "only the surrogate-pair chunks end inside a pair"
    );

    // The reply holds the whole stream, in both scopes.
    let streamed = String::from_utf16(&w.streamed_text).unwrap();
    let reply = named_row_id(&w.stream_message_id);
    let bot_reply = named_row_id("run-reply:stress:0");
    assert_eq!(thread.text_of(&reply), streamed.as_str());
    assert_eq!(bot.text_of(&bot_reply), streamed.as_str());
    assert_eq!(bot.proj.markdown(&bot_reply).unwrap().source(), streamed);

    // P12-3: after its row exists, the reply is only ever appended to or replaced.
    let thread_ops = ops_by_row(&thread.batches);
    let reply_ops = &thread_ops[&reply];
    assert_eq!(reply_ops[0], "insert");
    assert!(
        reply_ops[1..]
            .iter()
            .all(|op| op == "appendText" || op == "replaceText"),
        "{reply_ops:?}"
    );
    assert_eq!(
        reply_ops.iter().filter(|op| *op == "replaceText").count(),
        1,
        "one first delta"
    );
    let bot_ops = ops_by_row(&bot.batches);
    let bot_reply_ops = &bot_ops[&bot_reply];
    assert_eq!(
        bot_reply_ops[0], "insert",
        "the bot reply shows at its first non-blank text"
    );
    assert!(
        bot_reply_ops[1..].iter().all(|op| op == "appendText"),
        "{bot_reply_ops:?}"
    );
    // P12-4 / P12-7: the children are named once (their burst insert); 20 running children ticking change nothing.
    let list = child_list_key(&w.thread_id);
    for child in &w.children {
        let id = child_row_id(&list, None, &child.id);
        assert_eq!(thread_ops[&id], ["insert"], "{id}");
    }
    // Tools: inserted at their start, then output text and their finish.
    for tool in &tools {
        let ops = &thread_ops[&named_row_id(&tool.id)];
        assert_eq!(ops[0], "insert");
        assert!(
            ops[1..].iter().all(|op| op != "insert" && op != "remove"),
            "{ops:?}"
        );
        let row = thread.row(&named_row_id(&tool.id));
        assert_eq!(row["finished"], true);
        assert!(row["output"]["value"].as_str().unwrap().ends_with('\n'));
    }
    assert_eq!(
        thread.ops().remove + thread.ops().reset_window + bot.ops().remove + bot.ops().reset_window,
        0
    );
    // Followed threads: six rows, their unchanged updates are silent.
    let follows = bot
        .feed
        .state
        .rows
        .iter()
        .filter(|r| r["kind"] == "botActivity")
        .count();
    assert_eq!(follows, 6);
    for row in bot
        .feed
        .state
        .rows
        .iter()
        .filter(|r| r["kind"] == "botActivity")
    {
        assert_eq!(bot_ops[row["id"].as_str().unwrap()], ["insert"]);
    }

    let summary = json!({
        "fingerprint": workload::fingerprint(&w),
        "frames": frames,
        "thread": op_summary(&thread),
        "bot": op_summary(&bot),
        "batchesFnv": workload::fnv1a_hex(thread.batches.iter().chain(&bot.batches).map(|b| b.encode_utf16().collect())),
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/projection-stress.json");
    if std::env::var_os("GOAT2_UPDATE_GOLDEN").is_some() {
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&summary).unwrap() + "\n",
        )
        .unwrap();
    }
    let pinned: Value = serde_json::from_str(
        &std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
    .unwrap();
    assert_eq!(
        summary, pinned,
        "the stress replay changed: check the diff, then rerun with GOAT2_UPDATE_GOLDEN=1"
    );
    let _ = TextLane::new(0, "");
}
