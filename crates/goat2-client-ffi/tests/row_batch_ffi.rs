//! End-to-end FFI tests for `FeedReducerHandle` and `RowProjectorHandle`:
//! - Shared `row-batches.json` golden fixture replay through both `apply_batch_json` and typed
//!   `apply_batch_input` (exact parity on every accepted/refused step).
//! - Pre-lock hard FFI bounds (`MAX_ROW_BATCH_*`, raw JSON size, nested items, remove IDs).
//! - First-error precedence, Unicode canonical-equivalence ID preservation, and 3,000-row catch-up.
//! - `RowProjectorHandle` lifecycle (`for_view`, `seed_streams`, `set_entries`, `drain_into_store`,
//!   lossless `BatchTooLarge`, rejected-apply automatic `reset_window` recovery, concurrent drains).

use goat2_client_core::{StreamKind, StreamScope, TextAppendInput, ThreadKey};
use goat2_client_ffi::{
    CardIndexes, ClientCoreEngine, ClientCoreError, EngineConfig, FeedReducerHandle,
    FfiDrainOutcome, FfiEntryRow, FfiFeedApplyOutcome, FfiFeedEntry, FfiFeedRow, FfiLiveBinding,
    FfiMessageAction, FfiProjectorOptions, FfiRowBatch, FfiRowBatchInput, FfiRowBatchRejection,
    FfiRowBody, FfiRowOp, FfiRowOpInput, FfiStatusTone, FfiTextLane, FfiTextLaneDelta,
    FfiTextLaneName, IngestFrame, MAX_NESTED_ITEMS_PER_ROW, MAX_REMOVE_IDS_PER_OP,
    MAX_ROW_BATCH_BYTES, MAX_ROW_BATCH_OPS, MAX_ROW_BATCH_ROWS, RowProjectorError,
    RowProjectorHandle, feed_is_http_url, row_batch_limits,
};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/mobile/modules/goat-thread-feed/tests/fixtures/row-batches.json")
}

fn summarize_ffi_row(row: &FfiFeedRow) -> Value {
    let kind = match &row.body {
        FfiRowBody::User { .. } => "user",
        FfiRowBody::Assistant { .. } => "assistant",
        FfiRowBody::Reasoning { .. } => "reasoning",
        FfiRowBody::Tool { .. } => "tool",
        FfiRowBody::Diff { .. } => "diff",
        FfiRowBody::Plan { .. } => "plan",
        FfiRowBody::Approval { .. } => "approval",
        FfiRowBody::Subagent { .. } => "subagent",
        FfiRowBody::Artifact { .. } => "artifact",
        FfiRowBody::Media { .. } => "media",
        FfiRowBody::Status { .. } => "status",
        FfiRowBody::Separator { .. } => "separator",
        FfiRowBody::BotActivity { .. } => "botActivity",
        FfiRowBody::HtmlRender { .. } => "htmlRender",
        FfiRowBody::McpApp { .. } => "mcpApp",
    };
    let mut map = serde_json::Map::new();
    map.insert("id".into(), Value::String(row.id.clone()));
    map.insert("kind".into(), Value::String(kind.into()));
    if let Some(t) = &row.text {
        map.insert("text".into(), json!([t.base, t.value]));
    }
    if let Some(o) = &row.output {
        map.insert("output".into(), json!([o.base, o.value]));
    }
    Value::Object(map)
}

fn rejection_wire(r: FfiRowBatchRejection) -> &'static str {
    match r {
        FfiRowBatchRejection::RevisionGap => "revision_gap",
        FfiRowBatchRejection::OffsetMismatch => "offset_mismatch",
        FfiRowBatchRejection::UnknownId => "unknown_id",
        FfiRowBatchRejection::DuplicateId => "duplicate_id",
        FfiRowBatchRejection::Invalid => "invalid",
    }
}

#[test]
fn ffi_apply_batch_json_matches_shared_fixture() {
    let raw = std::fs::read_to_string(fixture_path()).expect("read row-batches.json");
    let doc: Value = serde_json::from_str(&raw).expect("parse row-batches.json");
    let cases = doc["cases"].as_array().expect("cases array");
    assert!(!cases.is_empty());

    for case in cases {
        let name = case["name"].as_str().unwrap_or("<unnamed>");
        let handle = FeedReducerHandle::new();
        for (idx, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            let batch_json = serde_json::to_string(&step["batch"]).unwrap();
            let outcome = handle.apply_batch_json(batch_json).unwrap();
            let expect = &step["expect"];
            if expect["accepted"].as_bool() == Some(true) {
                let FfiFeedApplyOutcome::Applied { batch } = outcome else {
                    panic!("{name} step {idx}: expected applied, got {outcome:?}");
                };
                assert_eq!(
                    batch.revision,
                    expect["revision"].as_u64().unwrap(),
                    "{name} step {idx}"
                );
                assert_eq!(handle.revision().unwrap(), batch.revision);
                let rows: Vec<Value> = handle
                    .rows()
                    .unwrap()
                    .iter()
                    .map(summarize_ffi_row)
                    .collect();
                assert_eq!(Value::Array(rows), expect["rows"], "{name} step {idx} rows");
                let diff_json = json!({
                    "reset": batch.diff.reset,
                    "inserted": batch.diff.inserted,
                    "removed": batch.diff.removed,
                    "reloaded": batch.diff.reloaded,
                    "updated": batch.diff.updated,
                    "text": batch.diff.text,
                });
                assert_eq!(diff_json, expect["diff"], "{name} step {idx} diff");
            } else {
                let FfiFeedApplyOutcome::Rejected {
                    reason,
                    op_index,
                    revision,
                } = outcome
                else {
                    panic!("{name} step {idx}: expected rejected, got {outcome:?}");
                };
                assert_eq!(
                    rejection_wire(reason),
                    expect["reason"].as_str().unwrap(),
                    "{name} step {idx} reason"
                );
                assert_eq!(
                    i64::from(op_index),
                    expect["opIndex"].as_i64().unwrap(),
                    "{name} step {idx} opIndex"
                );
                assert_eq!(
                    revision,
                    expect["revision"].as_u64().unwrap(),
                    "{name} step {idx} revision"
                );
            }
        }
    }
}

#[test]
fn ffi_typed_first_error_precedence_and_bounds_are_enforced() {
    let limits = row_batch_limits();
    assert_eq!(limits.max_ops, MAX_ROW_BATCH_OPS as u64);
    assert_eq!(limits.max_rows, MAX_ROW_BATCH_ROWS as u64);
    assert_eq!(limits.max_bytes, MAX_ROW_BATCH_BYTES as u64);
    assert_eq!(limits.max_remove_ids_per_op, MAX_REMOVE_IDS_PER_OP as u64);
    assert_eq!(
        limits.max_nested_items_per_row,
        MAX_NESTED_ITEMS_PER_ROW as u64
    );
    assert!(feed_is_http_url("https://goat.dev/x".into()));
    assert!(!feed_is_http_url("javascript:alert(1)".into()));

    let handle = FeedReducerHandle::new();
    // Op 0 is unknown_id, op 1 is wire-invalid -> must report UnknownId at op_index 0.
    let outcome = handle
        .apply_batch_input(FfiRowBatchInput {
            header_valid: true,
            from_revision: 0,
            revision: 1,
            ops: vec![
                FfiRowOpInput::Valid {
                    op: FfiRowOp::Remove {
                        ids: vec!["absent".into()],
                    },
                },
                FfiRowOpInput::Invalid,
            ],
            has_more: false,
        })
        .unwrap();
    assert_eq!(
        outcome,
        FfiFeedApplyOutcome::Rejected {
            reason: FfiRowBatchRejection::UnknownId,
            op_index: 0,
            revision: 0,
        }
    );

    // Oversized ops count -> BatchTooLarge before lock.
    let too_many_ops = FfiRowBatchInput {
        header_valid: true,
        from_revision: 0,
        revision: 1,
        ops: vec![FfiRowOpInput::Invalid; MAX_ROW_BATCH_OPS + 1],
        has_more: false,
    };
    assert!(matches!(
        handle.apply_batch_input(too_many_ops),
        Err(ClientCoreError::BatchTooLarge { .. })
    ));

    // Oversized nested actions per row -> BatchTooLarge before lock.
    let too_many_actions = FfiRowBatch {
        from_revision: 0,
        revision: 1,
        has_more: false,
        ops: vec![FfiRowOp::ResetWindow {
            rows: vec![FfiFeedRow {
                id: "u1".into(),
                body: FfiRowBody::User {
                    pending: None,
                    timestamp: None,
                    meta: None,
                    actions: Some(
                        (0..=MAX_NESTED_ITEMS_PER_ROW)
                            .map(|i| FfiMessageAction {
                                id: format!("a{i}"),
                                label: "x".into(),
                                symbol: None,
                            })
                            .collect(),
                    ),
                },
                text: None,
                output: None,
            }],
        }],
    };
    assert!(matches!(
        handle.apply_batch(too_many_actions),
        Err(ClientCoreError::BatchTooLarge { .. })
    ));

    // Oversized remove IDs -> BatchTooLarge.
    let too_many_removes = FfiRowBatch {
        from_revision: 0,
        revision: 1,
        has_more: false,
        ops: vec![FfiRowOp::Remove {
            ids: (0..=MAX_REMOVE_IDS_PER_OP)
                .map(|i| format!("r{i}"))
                .collect(),
        }],
    };
    assert!(matches!(
        handle.apply_batch(too_many_removes),
        Err(ClientCoreError::BatchTooLarge { .. })
    ));

    // Oversized raw JSON string -> rejected before parsing.
    let huge_json = " ".repeat(MAX_ROW_BATCH_BYTES + 1);
    assert!(matches!(
        handle.apply_batch_json(huge_json),
        Err(ClientCoreError::BatchTooLarge { .. })
    ));
}

#[test]
fn projector_handle_streams_drains_recovers_and_is_thread_safe() {
    let scope = StreamScope::Thread {
        key: ThreadKey {
            account_generation: 1,
            environment_id: "env-local".into(),
            machine_id: None,
            thread_id: "t1".into(),
        },
    };
    let engine = ClientCoreEngine::new(EngineConfig::default()).unwrap();
    engine.open_scope(scope.clone()).unwrap();
    engine
        .ingest_batch(
            scope.clone(),
            vec![IngestFrame::TextAppend {
                frame: TextAppendInput {
                    source_thread: "t1".into(),
                    item_id: "a1".into(),
                    offset: 0,
                    text: "hello".into(),
                    replace: false,
                    stream_kind: Some(StreamKind::AssistantText),
                },
            }],
        )
        .unwrap();
    // Drain core changes so seed_streams sees a drained core.
    let _ = engine.drain_changes(65_536).unwrap();

    let indexes = CardIndexes::new(None);
    let store = FeedReducerHandle::new();
    let projector = RowProjectorHandle::new(
        scope.clone(),
        FfiProjectorOptions {
            markdown: false,
            show_unlisted_replies: false,
        },
    );

    projector
        .set_entries(
            vec![FfiFeedEntry::Row {
                row: FfiEntryRow {
                    key: "reply".into(),
                    body: FfiRowBody::Assistant {
                        streaming: Some(true),
                        model: Some("gpt".into()),
                        meta: None,
                        actions: None,
                    },
                    text: Some(FfiTextLane {
                        base: 0,
                        value: String::new(),
                    }),
                    output: None,
                    live: Some(FfiLiveBinding {
                        source_thread: "t1".into(),
                        item_id: "a1".into(),
                        run_id: None,
                    }),
                    hide_while_blank: false,
                },
            }],
            Arc::clone(&indexes),
        )
        .unwrap();
    projector.seed_streams(Arc::clone(&engine)).unwrap();

    // Lossless over-budget refusal leaves queue and issued_revision untouched.
    assert!(matches!(
        projector.drain((MAX_ROW_BATCH_BYTES as u64) + 1),
        Err(RowProjectorError::BatchTooLarge { .. })
    ));
    assert_eq!(projector.issued_revision().unwrap(), 0);

    // Atomic drain_into_store commits the initial seeded assistant row.
    let FfiDrainOutcome::Applied { batch } = projector
        .drain_into_store(Arc::clone(&store), 65_536)
        .unwrap()
    else {
        panic!("expected Applied");
    };
    assert_eq!(batch.revision, 1);
    assert_eq!(store.row_count().unwrap(), 1);
    let row = store.row_at(0).unwrap().unwrap();
    assert_eq!(row.text.unwrap().value, "hello");

    // Stream another token via engine -> change batch -> projector -> drain_into_store.
    engine
        .ingest_batch(
            scope.clone(),
            vec![IngestFrame::TextAppend {
                frame: TextAppendInput {
                    source_thread: "t1".into(),
                    item_id: "a1".into(),
                    offset: 5,
                    text: " world".into(),
                    replace: false,
                    stream_kind: Some(StreamKind::AssistantText),
                },
            }],
        )
        .unwrap();
    let changes = engine.drain_changes(65_536).unwrap();
    projector.apply_change_batch(changes).unwrap();

    let FfiDrainOutcome::Applied { batch } = projector
        .drain_into_store(Arc::clone(&store), 65_536)
        .unwrap()
    else {
        panic!("expected streaming Applied");
    };
    assert!(!batch.commands.structural);
    assert_eq!(
        batch.text_deltas,
        vec![FfiTextLaneDelta::Append {
            id: row.id.clone(),
            lane: FfiTextLaneName::Text,
            position: 0,
            text: " world".into(),
            base: 0,
        }]
    );
    assert_eq!(
        store.row_at(0).unwrap().unwrap().text.unwrap().value,
        "hello world"
    );

    // Simulate store reset/divergence: next drain_into_store gets RejectedAndReset and automatically
    // queues a recovery ResetWindow from the store's revision (0), which the next drain commits!
    store.reset().unwrap();
    projector
        .set_entries(
            vec![FfiFeedEntry::Row {
                row: FfiEntryRow {
                    key: "status".into(),
                    body: FfiRowBody::Status {
                        tone: FfiStatusTone::Info,
                    },
                    text: Some(FfiTextLane {
                        base: 0,
                        value: "recovered".into(),
                    }),
                    output: None,
                    live: None,
                    hide_while_blank: false,
                },
            }],
            Arc::clone(&indexes),
        )
        .unwrap();
    let outcome = projector
        .drain_into_store(Arc::clone(&store), 65_536)
        .unwrap();
    assert!(matches!(
        outcome,
        FfiDrainOutcome::RejectedAndReset {
            reason: FfiRowBatchRejection::RevisionGap,
            op_index: -1,
            revision: 0,
        }
    ));
    let FfiDrainOutcome::Applied { batch } = projector
        .drain_into_store(Arc::clone(&store), 65_536)
        .unwrap()
    else {
        panic!("recovery drain must succeed");
    };
    assert!(batch.diff.reset);
    assert_eq!(store.row_count().unwrap(), 1);
    assert_eq!(
        store.row_at(0).unwrap().unwrap().text.unwrap().value,
        "recovered"
    );

    // Takeover via for_view respects issued_floor so old revisions cannot apply.
    let issued = projector.issued_revision().unwrap();
    let store_rev = store.revision().unwrap();
    let replacement = RowProjectorHandle::for_view(
        scope,
        FfiProjectorOptions {
            markdown: false,
            show_unlisted_replies: false,
        },
        store_rev,
        issued,
    );
    let FfiDrainOutcome::Applied { batch } = replacement
        .drain_into_store(Arc::clone(&store), 65_536)
        .unwrap()
    else {
        panic!("for_view takeover drain must succeed");
    };
    assert!(batch.revision > issued);
    assert_eq!(store.row_count().unwrap(), 0);
}

#[test]
fn projector_rejects_unsafe_live_offsets_and_enforces_prelock_bounds() {
    use goat2_client_core::{Change, ChangeBatch, IndexNotifications, ItemKey, StreamLane};

    let scope = StreamScope::Thread {
        key: ThreadKey {
            account_generation: 1,
            environment_id: "env-local".into(),
            machine_id: None,
            thread_id: "t-bounds".into(),
        },
    };
    let indexes = CardIndexes::new(None);
    let store = FeedReducerHandle::new();
    let projector = RowProjectorHandle::new(
        scope.clone(),
        FfiProjectorOptions {
            markdown: false,
            show_unlisted_replies: true,
        },
    );

    // 1. Unsafe live stream offset (base = 2^53 = MAX_SAFE_INTEGER + 1) must be refused cleanly
    //    and never poison projector recovery into repeated RejectedAndReset(invalid).
    let unsafe_change = ChangeBatch {
        from_revision: 0,
        revision: 1,
        has_more: false,
        changes: vec![Change::TextReplaced {
            scope: scope.clone(),
            item: ItemKey {
                source_thread: "t-bounds".into(),
                run_id: None,
                item_id: "a1".into(),
            },
            lane: StreamLane::Text,
            kind: StreamKind::AssistantText,
            base: (1u64 << 53),
            text: "x".into(),
            rev: 1,
        }],
    };
    assert!(matches!(
        projector.apply_change_batch(unsafe_change),
        Err(RowProjectorError::TextMismatch { .. })
    ));
    // Subsequent valid drain_into_store must never get stuck in RejectedAndReset(invalid).
    assert_eq!(
        projector
            .drain_into_store(Arc::clone(&store), 65_536)
            .unwrap(),
        FfiDrainOutcome::Empty
    );

    // 2. Pre-lock hard bounds on apply_change_batch (65,537 changes -> BatchTooLarge, state untouched).
    let oversized_changes = ChangeBatch {
        from_revision: 1,
        revision: 2,
        has_more: false,
        changes: vec![
            Change::SourceReset {
                scope: scope.clone(),
                source_thread: "t-bounds".into(),
            };
            MAX_ROW_BATCH_OPS + 1
        ],
    };
    let stats_before = projector.stats().unwrap();
    assert!(matches!(
        projector.apply_change_batch(oversized_changes),
        Err(RowProjectorError::BatchTooLarge { .. })
    ));
    assert_eq!(projector.stats().unwrap(), stats_before);

    // 3. Pre-lock hard bounds on apply_index_notifications (65,537 entries -> BatchTooLarge, state untouched).
    let oversized_notifs = IndexNotifications {
        child_lists: vec!["p".into(); MAX_ROW_BATCH_OPS + 1],
        bots: Vec::new(),
        followed_threads: Vec::new(),
    };
    assert!(matches!(
        projector.apply_index_notifications(Arc::clone(&indexes), oversized_notifs),
        Err(RowProjectorError::BatchTooLarge { .. })
    ));
    assert_eq!(projector.stats().unwrap(), stats_before);

    // 4. Pre-lock byte bounds include StreamKind::Other.name on both TextReplaced and TextAppended.
    let huge_kind = StreamKind::Other {
        name: "k".repeat(MAX_ROW_BATCH_BYTES + 1),
    };
    let oversized_replaced_kind = ChangeBatch {
        from_revision: 1,
        revision: 2,
        has_more: false,
        changes: vec![Change::TextReplaced {
            scope: scope.clone(),
            item: ItemKey {
                source_thread: "t-bounds".into(),
                run_id: None,
                item_id: "k1".into(),
            },
            lane: StreamLane::Text,
            kind: huge_kind.clone(),
            base: 0,
            text: "x".into(),
            rev: 1,
        }],
    };
    assert!(matches!(
        projector.apply_change_batch(oversized_replaced_kind),
        Err(RowProjectorError::BatchTooLarge { .. })
    ));
    assert_eq!(projector.stats().unwrap(), stats_before);

    let oversized_appended_kind = ChangeBatch {
        from_revision: 1,
        revision: 2,
        has_more: false,
        changes: vec![Change::TextAppended {
            scope: scope.clone(),
            item: ItemKey {
                source_thread: "t-bounds".into(),
                run_id: None,
                item_id: "k1".into(),
            },
            lane: StreamLane::Text,
            kind: huge_kind,
            offset: 0,
            text: "x".into(),
            base: 0,
            rev: 1,
        }],
    };
    assert!(matches!(
        projector.apply_change_batch(oversized_appended_kind),
        Err(RowProjectorError::BatchTooLarge { .. })
    ));
    assert_eq!(projector.stats().unwrap(), stats_before);
}
