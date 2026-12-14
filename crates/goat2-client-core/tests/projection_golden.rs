//! Golden batches: small Thread and GOAT Bot scenarios that use all 15 row kinds and every op, pinned as the exact batch
//! JSON in `tests/fixtures/projection-row-batches.json` (`GOAT2_UPDATE_GOLDEN=1` rewrites it). The fixture checks
//! itself too: its batches, applied in order through the ported native feed, are accepted and end at its `rows`, so a
//! TypeScript, Swift or Kotlin feed can replay the same file.

#[path = "support/projection_world.rs"]
mod world;

use goat2_client_core::projection::{
    ApprovalDecision, MediaItem, MediaItemKind, PlanItem, PlanItemState, ProjectorOptions, RowBody,
    StatusTone, TextLane, WorkStatus,
};
use goat2_client_core::{EntryRow, FeedEntry, FollowedThread, StreamKind};
use serde_json::{Value, json};
use world::feed_reducer::{FeedState, apply_row_batch, summarize_rows};
use world::{World, bot_scope, card, thread_scope};

fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

fn row(key: &str, body: RowBody) -> EntryRow {
    EntryRow::new(key, body)
}

/// Every kind except the two card-backed ones, which come from the indexes.
fn kinds(approved: bool, tool_status: WorkStatus) -> Vec<FeedEntry> {
    vec![
        FeedEntry::from(row(
            "sep",
            RowBody::Separator {
                label: "Today".into(),
            },
        )),
        row(
            "u1",
            RowBody::User {
                pending: Some(false),
                timestamp: s("09:00"),
                meta: None,
                actions: None,
            },
        )
        .with_text("Build it 🚀")
        .into(),
        row(
            "think",
            RowBody::Reasoning {
                collapsed: Some(true),
                label: s("Thinking"),
            },
        )
        .with_live("t1", "r1", Some("run1"))
        .into(),
        row(
            "cmd",
            RowBody::Tool {
                title: "cargo test".into(),
                status: tool_status,
                summary: None,
                collapsed: None,
                finished: None,
            },
        )
        .with_live("t1", "c1", Some("run1"))
        .into(),
        row(
            "diff",
            RowBody::Diff {
                path: "src/lib.rs".into(),
                additions: 12,
                deletions: 3,
                turn_id: s("run1"),
            },
        )
        .into(),
        row(
            "plan",
            RowBody::Plan {
                title: "Plan".into(),
                items: vec![
                    PlanItem {
                        text: "Read".into(),
                        state: PlanItemState::Done,
                    },
                    PlanItem {
                        text: "Build".into(),
                        state: PlanItemState::Active,
                    },
                ],
            },
        )
        .into(),
        row(
            "ask",
            RowBody::Approval {
                request_id: "req-1".into(),
                title: "Run cargo?".into(),
                detail: None,
                command: s("cargo test"),
                decisions: vec![ApprovalDecision::Accept, ApprovalDecision::Decline],
                labels: vec!["Allow".into(), "Deny".into()],
                resolved: approved.then_some(true),
            },
        )
        .into(),
        FeedEntry::ChildCards {
            parent_thread_id: "t1".into(),
            steer_label: s("Steer"),
        },
        row(
            "art",
            RowBody::Artifact {
                artifact_id: "a-1".into(),
                title: "Report".into(),
                subtitle: None,
                template_id: s("tpl"),
                template_label: s("Use template"),
            },
        )
        .into(),
        row(
            "media",
            RowBody::Media {
                items: vec![MediaItem {
                    id: "img".into(),
                    kind: MediaItemKind::Image,
                    label: "shot.png".into(),
                }],
            },
        )
        .into(),
        row(
            "warn",
            RowBody::Status {
                tone: StatusTone::Warning,
            },
        )
        .with_text("Context compacted")
        .into(),
        row(
            "chart",
            RowBody::HtmlRender {
                uri: "https://host.local/render/chart".into(),
                title: "Chart".into(),
                height: 240.0,
                preload_script: None,
                theme_script: None,
                restore_label: s("Show again"),
            },
        )
        .into(),
        row(
            "app",
            RowBody::McpApp {
                title: "PR".into(),
                app_uri: "https://app.example/pr".into(),
                document: "<html></html>".into(),
                frame_domains: vec!["https://cdn.example".into()],
                height: 320.0,
                restore_label: None,
            },
        )
        .into(),
        row(
            "reply",
            RowBody::Assistant {
                streaming: Some(true),
                model: s("gpt"),
                meta: None,
                actions: None,
            },
        )
        .with_live("t1", "a1", Some("run1"))
        .hidden_while_blank()
        .into(),
    ]
}

fn thread_scenario() -> World {
    let mut w = World::thread("t1");
    w.keep_batches = true;
    w.budget = 900;
    w.run_started("t1", "run1");
    w.set(kinds(false, WorkStatus::Running));
    w.pump();
    w.cards(vec![
        card("kid-1", Some("t1"), "running", true, ""),
        card("kid-2", Some("t1"), "idle", false, "done ✅"),
    ]);
    w.pump();
    w.frame("t1", "r1", 0, "Let me look… ", StreamKind::ReasoningText);
    w.frame(
        "t1",
        "c1",
        0,
        "running 3 tests\n",
        StreamKind::CommandOutput,
    );
    w.pump();
    for piece in ["Done", ": all ", "tests pass 😀"] {
        w.say("t1", "a1", piece);
        w.pump();
    }
    w.frame("t1", "c1", 16, "ok\n", StreamKind::CommandOutput);
    w.item_completed("t1", "run1", "c1");
    // Approved, the tool done, the separator moved to the end, the diff gone, the status now an info line.
    let mut next = kinds(true, WorkStatus::Done);
    next.retain(|e| !matches!(e, FeedEntry::Row(r) if r.key == "diff"));
    let sep = next.remove(0);
    next.push(sep);
    for entry in &mut next {
        if let FeedEntry::Row(r) = entry
            && r.key == "warn"
        {
            r.body = RowBody::Status {
                tone: StatusTone::Info,
            };
        }
    }
    w.set(next);
    w.pump();
    w.item_completed("t1", "run1", "a1");
    w.pump();
    w
}

fn bot_scenario() -> World {
    let mut w = World::new(bot_scope("bot1"), ProjectorOptions::default());
    w.keep_batches = true;
    let follow = |thread: &str, status: &str| FollowedThread {
        environment_id: "env-local".into(),
        thread_id: thread.into(),
        task_id: format!("task-{thread}"),
        done_means: None,
        status: Some(status.into()),
        pull_request: s("#12"),
    };
    w.indexes.replace_followed_threads(
        "bot1",
        vec![follow("t1", "running"), follow("t2", "waiting_input")],
    );
    let entries = |answered: bool| {
        let mut out: Vec<FeedEntry> = vec![
            row(
                "q",
                RowBody::User {
                    pending: Some(!answered),
                    timestamp: None,
                    meta: None,
                    actions: None,
                },
            )
            .with_text("How is CI?")
            .into(),
            row(
                "run-reply:r1:0",
                RowBody::Assistant {
                    streaming: None,
                    model: None,
                    meta: None,
                    actions: None,
                },
            )
            .with_live("t1", "m1", None)
            .hidden_while_blank()
            .into(),
        ];
        out.push(FeedEntry::FollowedThreads {
            bot_id: "bot1".into(),
            titles: Vec::new(),
            fallback_title: "Followed".into(),
        });
        out
    };
    w.set(entries(false));
    w.pump();
    w.say("t1", "m1", " ");
    w.pump();
    w.say("t1", "m1", "CI is green.");
    w.set(entries(true));
    w.pump();
    let told = w.indexes.follow_thread("bot1", follow("t2", "completed"));
    w.proj.apply_index_notifications(&w.indexes, &told);
    w.pump();
    // The feed refused a batch: the projector resends the window from the feed's revision.
    let native = w.feed.state.revision;
    w.proj.reset_window(native);
    w.pump();
    w
}

#[test]
fn golden_batches() {
    let scenarios = [("thread", thread_scenario()), ("goatBot", bot_scenario())];
    let mut kinds_seen: Vec<String> = Vec::new();
    let mut ops_seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for (name, w) in &scenarios {
        let batches: Vec<Value> = w
            .batches
            .iter()
            .map(|b| serde_json::from_str(b).unwrap())
            .collect();
        for batch in &batches {
            for op in batch["ops"].as_array().unwrap() {
                ops_seen.push(op["op"].as_str().unwrap().to_owned());
                for r in op["rows"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .chain(op.get("row"))
                {
                    kinds_seen.push(r["kind"].as_str().unwrap().to_owned());
                }
            }
        }
        out.push(
            json!({ "name": name, "batches": batches, "rows": summarize_rows(&w.feed.state) }),
        );
    }
    kinds_seen.sort();
    kinds_seen.dedup();
    ops_seen.sort();
    ops_seen.dedup();
    assert_eq!(kinds_seen.len(), 15, "{kinds_seen:?}");
    assert_eq!(
        ops_seen,
        [
            "appendText",
            "insert",
            "remove",
            "replaceText",
            "resetWindow",
            "updateItem"
        ]
    );
    let golden = json!({
        "schema": "goat2-golden/1",
        "domain": "projection-row-batches",
        "description": "RowProjector output for small Thread and GOAT Bot scenarios. Apply each scenario's batches in order from an empty feed at revision 0 with applyRowBatch: every batch is accepted and the rows end as summarized (id, kind, lanes as [base, value]).",
        "scenarios": out,
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/projection-row-batches.json");
    if std::env::var_os("GOAT2_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, serde_json::to_string_pretty(&golden).unwrap() + "\n").unwrap();
    }
    let pinned: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        golden, pinned,
        "the projector's batches changed: check the diff, then rerun with GOAT2_UPDATE_GOLDEN=1"
    );
}

#[test]
fn the_golden_file_replays_through_the_feed() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/projection-row-batches.json");
    let golden: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for scenario in golden["scenarios"].as_array().unwrap() {
        let mut state = FeedState::default();
        for batch in scenario["batches"].as_array().unwrap() {
            let (next, result) = apply_row_batch(&state, batch);
            assert_eq!(result["accepted"], true, "{}: {result}", scenario["name"]);
            state = next;
        }
        assert_eq!(
            Value::Array(summarize_rows(&state)),
            scenario["rows"],
            "{}",
            scenario["name"]
        );
    }
    let _ = (thread_scope("x"), TextLane::new(0, ""));
}
