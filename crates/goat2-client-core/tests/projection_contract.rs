//! The Rust port of the feed's reference reducer (`tests/support/feed_reducer.rs`) replays the feed's shared fixture
//! (`apps/mobile/modules/goat-thread-feed/tests/fixtures/row-batches.json`, also run by the TS, Swift and Kotlin feeds):
//! same results, rows and diffs on every step. Every other projector test applies batches through this port. Also
//! pins the projector's JSON writer and row validation to the same rules.

#[path = "support/feed_reducer.rs"]
mod feed_reducer;

use feed_reducer::{FeedState, apply_row_batch, summarize_rows, validate_row};
use goat2_client_core::projection::{
    ApprovalDecision, FeedRow, FeedRowKind, MediaItem, MediaItemKind, MessageAction, PlanItem,
    PlanItemState, RowBatch, RowBody, RowOp, StatusTone, TextLane, TextLaneName, WorkStatus,
    is_http_url,
};
use serde_json::Value;

fn fixture() -> Value {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/mobile/modules/goat-thread-feed/tests/fixtures/row-batches.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap()
}

#[test]
fn reducer_port_matches_the_shared_fixture() {
    let fixture = fixture();
    let cases = fixture["cases"].as_array().unwrap();
    assert!(cases.len() >= 8);
    let mut steps = 0;
    for case in cases {
        let mut state = FeedState::default();
        for (i, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let before = summarize_rows(&state);
            let (next, result) = apply_row_batch(&state, &step["batch"]);
            let expect = &step["expect"];
            let at = format!("{} step {i}", case["name"]);
            assert_eq!(result["accepted"], expect["accepted"], "{at}: {result}");
            assert_eq!(result["revision"], expect["revision"], "{at}");
            if expect["accepted"] == true {
                assert_eq!(result["diff"], expect["diff"], "{at}");
                assert_eq!(Value::Array(summarize_rows(&next)), expect["rows"], "{at}");
            } else {
                assert_eq!(result["reason"], expect["reason"], "{at}");
                assert_eq!(result["opIndex"], expect["opIndex"], "{at}");
                assert_eq!(
                    summarize_rows(&next),
                    before,
                    "{at}: a refused batch never half-applies"
                );
            }
            state = next;
            steps += 1;
        }
    }
    assert!(steps >= 20, "{steps} steps");
}

/// One row of every kind, with every optional field set.
pub fn every_kind() -> Vec<FeedRow> {
    let s = |v: &str| Some(v.to_owned());
    let bodies = vec![
        RowBody::User {
            pending: Some(true),
            timestamp: s("10:42"),
            meta: s("edited"),
            actions: Some(vec![MessageAction {
                id: "copy".into(),
                label: "Copy".into(),
                symbol: s("doc.on.doc"),
            }]),
        },
        RowBody::Assistant {
            streaming: Some(true),
            model: s("gpt"),
            meta: s("1.2s"),
            actions: Some(vec![MessageAction {
                id: "retry".into(),
                label: "Retry".into(),
                symbol: s("arrow.clockwise"),
            }]),
        },
        RowBody::Reasoning {
            collapsed: Some(false),
            label: s("Thinking"),
        },
        RowBody::Tool {
            title: "cargo test".into(),
            status: WorkStatus::Running,
            summary: s("12 passed"),
            collapsed: Some(true),
            finished: Some(false),
        },
        RowBody::Diff {
            path: "src/a.rs".into(),
            additions: 3,
            deletions: 1,
            turn_id: s("turn-1"),
        },
        RowBody::Plan {
            title: "Plan".into(),
            items: vec![
                PlanItem {
                    text: "read".into(),
                    state: PlanItemState::Done,
                },
                PlanItem {
                    text: "build".into(),
                    state: PlanItemState::Active,
                },
                PlanItem {
                    text: "ship".into(),
                    state: PlanItemState::Pending,
                },
            ],
        },
        RowBody::Approval {
            request_id: "req-1".into(),
            title: "Run command?".into(),
            detail: s("needs network"),
            command: s("curl \"x\" \\ y"),
            decisions: vec![
                ApprovalDecision::Accept,
                ApprovalDecision::AcceptForSession,
                ApprovalDecision::Decline,
                ApprovalDecision::Cancel,
            ],
            labels: vec![
                "Allow".into(),
                "Always".into(),
                "Deny".into(),
                "Stop".into(),
            ],
            resolved: Some(false),
        },
        RowBody::Subagent {
            thread_id: "child-1".into(),
            title: "Child".into(),
            status: WorkStatus::Waiting,
            detail: s("asks"),
            can_steer: Some(true),
            steer_label: s("Steer"),
        },
        RowBody::Artifact {
            artifact_id: "art-1".into(),
            title: "Report".into(),
            subtitle: s("html"),
            template_id: s("tpl"),
            template_label: s("Use template"),
        },
        RowBody::Media {
            items: vec![
                MediaItem {
                    id: "m1".into(),
                    kind: MediaItemKind::Image,
                    label: "shot.png".into(),
                },
                MediaItem {
                    id: "m2".into(),
                    kind: MediaItemKind::Video,
                    label: "clip.mp4".into(),
                },
                MediaItem {
                    id: "m3".into(),
                    kind: MediaItemKind::File,
                    label: "a.pdf".into(),
                },
            ],
        },
        RowBody::Status {
            tone: StatusTone::Warning,
        },
        RowBody::Separator {
            label: "Today".into(),
        },
        RowBody::BotActivity {
            thread_id: "t-9".into(),
            title: "Followed".into(),
            status: WorkStatus::Done,
            machine: s("mac"),
            detail: s("PR #1"),
        },
        RowBody::HtmlRender {
            uri: "https://host.local/render/1?x=1#y".into(),
            title: "Chart".into(),
            height: 240.0,
            preload_script: s("window.__s='\u{2028}'"),
            theme_script: s("t()"),
            restore_label: s("Restore"),
        },
        RowBody::McpApp {
            title: "App".into(),
            app_uri: "https://app.example/ui".into(),
            document: "<html>\n\t</html>".into(),
            frame_domains: vec!["https://cdn.example".into()],
            height: 300.0,
            restore_label: s("Restore"),
        },
    ];
    bodies
        .into_iter()
        .enumerate()
        .map(|(i, body)| {
            let kind = body.kind();
            FeedRow {
                id: format!("r{i}"),
                text: kind
                    .has_lane(TextLaneName::Text)
                    .then(|| TextLane::new(0, "héllo 😀 \u{1}\"q\"")),
                output: kind
                    .has_lane(TextLaneName::Output)
                    .then(|| TextLane::new(7, "tail\r\n")),
                body,
            }
        })
        .collect()
}

#[test]
fn every_kind_serializes_to_a_row_the_feed_accepts() {
    let rows = every_kind();
    let kinds: Vec<FeedRowKind> = rows.iter().map(FeedRow::kind).collect();
    assert_eq!(kinds, FeedRowKind::ALL);
    let wire: Vec<&str> = FeedRowKind::ALL.iter().map(|k| k.as_wire()).collect();
    assert_eq!(
        wire,
        [
            "user",
            "assistant",
            "reasoning",
            "tool",
            "diff",
            "plan",
            "approval",
            "subagent",
            "artifact",
            "media",
            "status",
            "separator",
            "botActivity",
            "htmlRender",
            "mcpApp"
        ]
    );
    for row in &rows {
        row.validate().unwrap();
        let json: Value = serde_json::from_str(&row.to_json()).unwrap();
        let checked = validate_row(&json).unwrap_or_else(|| panic!("feed refuses {json}"));
        assert_eq!(checked["kind"], row.kind().as_wire());
        // Every set optional field is written (no nulls, no missing fields).
        assert!(!row.to_json().contains("null"), "{}", row.to_json());
    }
    let json: Value = serde_json::from_str(&rows[0].to_json()).unwrap();
    assert_eq!(json["text"]["value"], "héllo 😀 \u{1}\"q\"");
    assert_eq!(json["pending"], true);
    assert_eq!(json["timestamp"], "10:42");
    let approval: Value = serde_json::from_str(&rows[6].to_json()).unwrap();
    assert_eq!(
        approval["decisions"],
        serde_json::json!(["accept", "acceptForSession", "decline", "cancel"])
    );
    assert_eq!(approval["command"], "curl \"x\" \\ y");
}

#[test]
fn a_batch_with_every_op_applies_as_written() {
    let rows = every_kind();
    let mut updated = rows[3].clone();
    updated.output = None;
    if let RowBody::Tool {
        status, finished, ..
    } = &mut updated.body
    {
        *status = WorkStatus::Done;
        *finished = Some(true);
    }
    let batch = RowBatch {
        from_revision: 0,
        revision: 1,
        has_more: true,
        ops: vec![
            RowOp::ResetWindow {
                rows: rows[..2].to_vec(),
            },
            RowOp::Insert {
                after_id: Some("r1".into()),
                rows: rows[2..].to_vec(),
            },
            RowOp::AppendText {
                id: "r1".into(),
                lane: TextLaneName::Text,
                offset: 13,
                text: "!".into(),
                base: 6,
            },
            RowOp::ReplaceText {
                id: "r3".into(),
                lane: TextLaneName::Output,
                base: 0,
                text: "new".into(),
            },
            RowOp::UpdateItem { row: updated },
            RowOp::Remove {
                ids: vec!["r11".into()],
            },
            RowOp::Insert {
                after_id: None,
                rows: vec![FeedRow {
                    id: "top".into(),
                    body: RowBody::Separator { label: "x".into() },
                    text: None,
                    output: None,
                }],
            },
        ],
    };
    let json: Value = serde_json::from_str(&batch.to_json()).unwrap();
    assert_eq!(json["hasMore"], true);
    let (state, result) = apply_row_batch(&FeedState::default(), &json);
    assert_eq!(result["accepted"], true, "{result}");
    let summary = summarize_rows(&state);
    assert_eq!(summary.len(), 15);
    assert_eq!(summary[0]["id"], "top");
    // "héllo 😀 \u{1}\"q\"" is 13 UTF-16 units; appending "!" and dropping 6 keeps "😀 \u{1}\"q\"!".
    assert_eq!(summary[2]["text"], serde_json::json!([6, "😀 \u{1}\"q\"!"]));
    assert_eq!(
        summary[4]["output"],
        serde_json::json!([0, "new"]),
        "updateItem without lanes keeps them"
    );
    assert_eq!(state.rows[4]["status"], "done");
}

#[test]
fn validation_matches_the_feed() {
    for (url, ok) in [
        ("https://a.b/c", true),
        ("HTTP://a.b", true),
        ("https://", false),
        ("https://u@a.b", false),
        ("https://a.b/x y", false),
        ("ftp://a.b", false),
        ("https://a.b?q@x", true),
        ("https://ä.b/ü", true),
        ("https://a.b/\u{7f}", false),
    ] {
        assert_eq!(is_http_url(url), ok, "{url}");
        assert_eq!(feed_reducer::is_http_url(url), ok, "{url} (port)");
    }
    let mut rows = every_kind();
    // A lane on a kind without it, an empty id, a zero height, repeated decisions, a missing label.
    rows[4].text = Some(TextLane::new(0, "x"));
    rows[0].id.clear();
    if let RowBody::HtmlRender { height, .. } = &mut rows[13].body {
        *height = 0.0;
    }
    if let RowBody::Approval { decisions, .. } = &mut rows[6].body {
        decisions[1] = ApprovalDecision::Accept;
    }
    if let RowBody::McpApp { app_uri, .. } = &mut rows[14].body {
        *app_uri = "javascript:alert(1)".into();
    }
    for i in [0, 4, 6, 13, 14] {
        assert!(rows[i].validate().is_err(), "row {i} passes");
        let json: Value = serde_json::from_str(&rows[i].to_json()).unwrap();
        assert!(validate_row(&json).is_none(), "port accepts row {i}");
    }
}

/// The public projector surface is owned, thread-safe data, as the UniFFI facade (P12-8) needs.
#[test]
fn the_public_surface_is_owned_and_thread_safe() {
    fn owned<T: Send + Sync + 'static>() {}
    owned::<goat2_client_core::RowProjector>();
    owned::<goat2_client_core::FeedReducer>();
    owned::<goat2_client_core::FeedEntry>();
    owned::<goat2_client_core::ProjectionError>();
    owned::<goat2_client_core::projection::RowBatch>();
    owned::<goat2_client_core::projection::RowBatchInput>();
    owned::<goat2_client_core::projection::FeedApplyOutcome>();
    owned::<goat2_client_core::projection::FollowTitle>();
    owned::<goat2_client_core::projection::InvalidRowReason>();
}

#[test]
fn reducer_catchup_and_streaming_appends_are_incremental_and_linear() {
    use goat2_client_core::projection::{FeedApplyOutcome, FeedReducer, TextLaneDelta};

    let mut reducer = FeedReducer::new();
    let initial_rows: Vec<FeedRow> = (0..3_000)
        .map(|i| FeedRow {
            id: format!("m-{i}"),
            text: Some(TextLane::new(0, format!("message {i}"))),
            output: None,
            body: if i % 2 == 0 {
                RowBody::User {
                    pending: Some(false),
                    timestamp: None,
                    meta: None,
                    actions: None,
                }
            } else {
                RowBody::Assistant {
                    streaming: Some(i == 2_999),
                    model: Some("gpt".into()),
                    meta: None,
                    actions: None,
                }
            },
        })
        .collect();

    let catchup = RowBatch {
        from_revision: 0,
        revision: 1,
        has_more: false,
        ops: vec![RowOp::ResetWindow { rows: initial_rows }],
    };
    let FeedApplyOutcome::Applied { batch } = reducer.apply_batch(catchup) else {
        panic!("3,000-row catch-up batch must apply");
    };
    assert_eq!(reducer.row_count(), 3_000);
    assert!(batch.commands.reset);
    assert_eq!(batch.reset_rows.len(), 3_000);

    // 200 streaming appends to the tail assistant row must stay on the non-structural Overlay path
    // and emit TextLaneDelta::Append with exact offsets.
    let mut offset = "message 2999".encode_utf16().count() as u64;
    for step in 0..200u64 {
        let piece = if step % 5 == 0 { " 🚀" } else { " tok" };
        let piece_units = piece.encode_utf16().count() as u64;
        let stream_batch = RowBatch {
            from_revision: 1 + step,
            revision: 2 + step,
            has_more: false,
            ops: vec![RowOp::AppendText {
                id: "m-2999".into(),
                lane: TextLaneName::Text,
                offset,
                text: piece.into(),
                base: 0,
            }],
        };
        let FeedApplyOutcome::Applied { batch } = reducer.apply_batch(stream_batch) else {
            panic!("stream step {step} must apply");
        };
        assert!(!batch.commands.structural);
        assert!(!batch.commands.reset);
        assert!(batch.changed_rows.is_empty());
        assert_eq!(batch.commands.text_updates.len(), 1);
        assert_eq!(batch.commands.text_updates[0].position, 2_999);
        assert_eq!(
            batch.text_deltas,
            vec![TextLaneDelta::Append {
                id: "m-2999".into(),
                lane: TextLaneName::Text,
                position: 2_999,
                text: piece.into(),
                base: 0,
            }]
        );
        offset += piece_units;
    }
    assert_eq!(reducer.revision(), 201);
}

#[test]
fn overlapping_reset_lis_commands_reconstruct_exact_order_and_kinds() {
    use goat2_client_core::projection::{FeedApplyOutcome, FeedReducer};

    let make_row = |id: &str, status: bool, text: &str| FeedRow {
        id: id.into(),
        text: Some(TextLane::new(0, text)),
        output: None,
        body: if status {
            RowBody::Status {
                tone: StatusTone::Info,
            }
        } else {
            RowBody::User {
                pending: None,
                timestamp: None,
                meta: None,
                actions: None,
            }
        },
    };

    let mut reducer = FeedReducer::new();
    let b1 = RowBatch {
        from_revision: 0,
        revision: 1,
        has_more: false,
        ops: vec![RowOp::ResetWindow {
            rows: vec![
                make_row("a", false, "1"),
                make_row("b", false, "2"),
                make_row("c", false, "3"),
                make_row("d", false, "4"),
                make_row("e", false, "5"),
            ],
        }],
    };
    assert!(matches!(
        reducer.apply_batch(b1),
        FeedApplyOutcome::Applied { .. }
    ));

    // Reorder: keep b, d in ascending LIS order; move a after d; change c's kind; drop e; add x at front.
    let b2 = RowBatch {
        from_revision: 1,
        revision: 2,
        has_more: false,
        ops: vec![RowOp::ResetWindow {
            rows: vec![
                make_row("x", false, "new"),
                make_row("b", false, "2-updated"),
                make_row("c", true, "3-kind-changed"),
                make_row("d", false, "4"),
                make_row("a", false, "1-moved"),
            ],
        }],
    };
    let FeedApplyOutcome::Applied { batch } = reducer.apply_batch(b2) else {
        panic!("overlapping reset must apply");
    };
    let cmds = &batch.commands;
    assert!(cmds.reset);
    assert!(cmds.prepended);
    // Simulate a dumb RecyclerView adapter applying reset_removed_positions_desc -> reset_inserted_positions_asc -> reset_rebound_positions_asc.
    let mut view_rows: Vec<(String, FeedRowKind)> = vec![
        ("a".into(), FeedRowKind::User),
        ("b".into(), FeedRowKind::User),
        ("c".into(), FeedRowKind::User),
        ("d".into(), FeedRowKind::User),
        ("e".into(), FeedRowKind::User),
    ];
    for &pos in &cmds.reset_removed_positions_desc {
        view_rows.remove(pos as usize);
    }
    // Only LIS survivors ("b", "d") remain untouched across the remove/insert step.
    assert_eq!(
        view_rows
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>(),
        vec!["b", "d"]
    );
    for item in &cmds.reset_inserted_positions_asc {
        let row = &batch.reset_rows[item.position as usize];
        assert_eq!(row.id, item.id);
        view_rows.insert(item.position as usize, (row.id.clone(), row.kind()));
    }
    assert_eq!(
        view_rows,
        batch
            .reset_rows
            .iter()
            .map(|r| (r.id.clone(), r.kind()))
            .collect::<Vec<_>>()
    );
    // Rebound positions cover survivors whose content changed ("b" at index 1; "d" at index 3 is unchanged).
    assert_eq!(cmds.reset_rebound_positions_asc, vec![1]);
}

#[test]
fn try_drain_bounded_is_lossless_on_budget_and_limit_refusal() {
    use goat2_client_core::projection::{DrainLimits, EntryRow, FeedEntry};
    use goat2_client_core::{CardIndexes, RowProjector, StreamScope, ThreadKey};

    let scope = StreamScope::Thread {
        key: ThreadKey {
            account_generation: 1,
            machine_id: Some("m1".into()),
            environment_id: "env".into(),
            thread_id: "t1".into(),
        },
    };
    let mut proj = RowProjector::new(scope);
    let indexes = CardIndexes::new(None);
    let entries = vec![
        FeedEntry::from(
            EntryRow::new(
                "r1",
                RowBody::User {
                    pending: None,
                    timestamp: None,
                    meta: None,
                    actions: None,
                },
            )
            .with_text("hello world payload"),
        ),
        FeedEntry::from(
            EntryRow::new(
                "r2",
                RowBody::User {
                    pending: None,
                    timestamp: None,
                    meta: None,
                    actions: None,
                },
            )
            .with_text("second row payload"),
        ),
    ];
    proj.set_entries(entries, &indexes).unwrap();

    // 1. Requested byte_budget exceeds hard limit -> fails BEFORE planning, queue untouched.
    let err = proj
        .try_drain_bounded(
            10_000,
            &DrainLimits {
                max_ops: 64,
                max_rows: 64,
                max_bytes: 1_024,
                max_remove_ids_per_op: 64,
                max_nested_items_per_row: 64,
            },
        )
        .unwrap_err();
    assert!(err.reason.contains("byte_budget"));
    assert_eq!(proj.issued_revision(), 0);
    assert!(proj.stats().queued_ops > 0);

    // 2. Hard max_bytes smaller than single split-tail row -> fails losslessly, queue untouched.
    let err = proj
        .try_drain_bounded(
            10,
            &DrainLimits {
                max_ops: 64,
                max_rows: 64,
                max_bytes: 10,
                max_remove_ids_per_op: 64,
                max_nested_items_per_row: 64,
            },
        )
        .unwrap_err();
    assert!(err.reason.contains("exceeds max"));
    assert_eq!(proj.issued_revision(), 0);
    assert!(proj.stats().queued_ops > 0);

    // 3. Subsequent drain with sufficient limits yields the exact intact rows starting at revision 0 -> 1.
    let batch = proj
        .try_drain_bounded(
            4_096,
            &DrainLimits {
                max_ops: 64,
                max_rows: 64,
                max_bytes: 4_096,
                max_remove_ids_per_op: 64,
                max_nested_items_per_row: 64,
            },
        )
        .unwrap()
        .expect("pending batch should drain");
    assert_eq!(batch.from_revision, 0);
    assert_eq!(batch.revision, 1);
    assert_eq!(proj.issued_revision(), 1);
}

#[test]
fn utf16_text_checked_end_handles_u64_max_without_wrapping() {
    use goat2_client_core::Utf16Text;

    let mut text = Utf16Text::new(u64::MAX, "");
    assert_eq!(text.checked_end(), Some(u64::MAX));
    text.push_str("hello");
    assert_eq!(text.checked_end(), None);
    assert_eq!(text.end(), u64::MAX);
    // Relative tail trimming still works cleanly even when base + len saturated u64::MAX.
    assert!(text.keep_tail(2));
    assert_eq!(text.as_str(), "lo");
    assert_eq!(text.len_utf16(), 2);
}

#[test]
fn large_prefix_streaming_appends_avoid_quadratic_copy_and_rollback_atomically() {
    use goat2_client_core::projection::{
        FeedApplyOutcome, FeedReducer, RowBatchRejection, TextLaneDelta,
    };

    let mut reducer = FeedReducer::new();
    let prefix = "a".repeat(1024 * 1024); // 1 MiB held prefix
    let init = RowBatch {
        from_revision: 0,
        revision: 1,
        has_more: false,
        ops: vec![RowOp::ResetWindow {
            rows: vec![FeedRow {
                id: "big".into(),
                text: Some(TextLane::new(0, prefix)),
                output: None,
                body: RowBody::Assistant {
                    streaming: Some(true),
                    model: Some("gpt".into()),
                    meta: None,
                    actions: None,
                },
            }],
        }],
    };
    assert!(matches!(
        reducer.apply_batch(init),
        FeedApplyOutcome::Applied { .. }
    ));

    // 1. Atomic rollback: append on 1 MiB row followed by unknown_id leaves row completely untouched.
    let bad = RowBatch {
        from_revision: 1,
        revision: 2,
        has_more: false,
        ops: vec![
            RowOp::AppendText {
                id: "big".into(),
                lane: TextLaneName::Text,
                offset: 1024 * 1024,
                text: "NEVER".into(),
                base: 0,
            },
            RowOp::Remove {
                ids: vec!["absent".into()],
            },
        ],
    };
    assert_eq!(
        reducer.apply_batch(bad),
        FeedApplyOutcome::Rejected {
            reason: RowBatchRejection::UnknownId,
            op_index: 1,
            revision: 1,
        }
    );
    assert_eq!(
        reducer
            .row_by_id("big")
            .unwrap()
            .text
            .as_ref()
            .unwrap()
            .value
            .len(),
        1024 * 1024
    );

    // 2. 100 single-char appends on the 1 MiB row stay fast and emit exact incremental TextLaneDelta::Append.
    let start = std::time::Instant::now();
    for step in 0..100u64 {
        let batch = RowBatch {
            from_revision: 1 + step,
            revision: 2 + step,
            has_more: false,
            ops: vec![RowOp::AppendText {
                id: "big".into(),
                lane: TextLaneName::Text,
                offset: (1024 * 1024) + step,
                text: "x".into(),
                base: 0,
            }],
        };
        let FeedApplyOutcome::Applied { batch } = reducer.apply_batch(batch) else {
            panic!("append {step} failed");
        };
        assert_eq!(
            batch.text_deltas,
            vec![TextLaneDelta::Append {
                id: "big".into(),
                lane: TextLaneName::Text,
                position: 0,
                text: "x".into(),
                base: 0,
            }]
        );
    }
    let elapsed = start.elapsed();
    // Without zero-copy staging, 100 x 1 MiB clones would copy 100 MiB; in-place staging takes < 50 ms even in debug.
    assert!(
        elapsed.as_millis() < 200,
        "100 appends on 1 MiB prefix took {} ms (expected O(1) zero-copy staging)",
        elapsed.as_millis()
    );
    assert_eq!(
        reducer
            .row_by_id("big")
            .unwrap()
            .text
            .as_ref()
            .unwrap()
            .value
            .len(),
        (1024 * 1024) + 100
    );
}
