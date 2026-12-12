//! The Rust port of the feed's reference reducer (`tests/support/feed_reducer.rs`) replays the feed's shared fixture
//! (`apps/mobile/modules/goat-thread-feed/tests/fixtures/row-batches.json`, also run by the TS, Swift and Kotlin feeds):
//! same results, rows and diffs on every step. Every other projector test applies batches through this port. Also
//! pins the projector's JSON writer and row validation to the same rules.

#[path = "support/feed_reducer.rs"]
mod feed_reducer;

use feed_reducer::{FeedState, apply_row_batch, summarize_rows, validate_row};
use goat2_client_core::projection::{
    ApprovalDecision, FeedRow, FeedRowKind, MediaItem, MediaItemKind, PlanItem, PlanItemState,
    RowBatch, RowBody, RowOp, StatusTone, TextLane, TextLaneName, WorkStatus, is_http_url,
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
        },
        RowBody::Assistant {
            streaming: Some(true),
            model: s("gpt"),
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
            height: 240,
            preload_script: s("window.__s='\u{2028}'"),
            theme_script: s("t()"),
            restore_label: s("Restore"),
        },
        RowBody::McpApp {
            title: "App".into(),
            app_uri: "https://app.example/ui".into(),
            document: "<html>\n\t</html>".into(),
            frame_domains: vec!["https://cdn.example".into()],
            height: 300,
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
        *height = 0;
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
    owned::<goat2_client_core::FeedEntry>();
    owned::<goat2_client_core::ProjectionError>();
    owned::<goat2_client_core::projection::RowBatch>();
    owned::<goat2_client_core::projection::FollowTitle>();
    owned::<goat2_client_core::projection::InvalidRowReason>();
}
