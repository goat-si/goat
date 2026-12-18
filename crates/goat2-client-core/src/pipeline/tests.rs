use crate::contracts::{ClientSurface, DEFAULT_DRAIN_BATCH_BYTES};
use crate::pipeline::{NativeClientRuntime, PipelineChange, parse_pipeline_frame};

#[test]
fn offscreen_threads_are_suppressed_while_active_thread_emits_deltas() {
    let mut rt = NativeClientRuntime::new();
    rt.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "thr-active".into(),
    });

    let active_frame = r#"{"type":"text_append","threadId":"thr-active","itemId":"i1","offset":0,"text":"hello ","isFinal":false,"title":"Active"}"#;
    let d1 = rt.process_parsed_frame("env-1", parse_pipeline_frame(active_frame), 100);
    assert!(d1.is_visible_thread);
    assert!(!d1.suppressed_offscreen);
    assert!(d1.visible_delta.is_some());

    let offscreen_frame = r#"{"type":"text_append","threadId":"thr-bg","itemId":"i2","offset":0,"text":"secret bg tokens","isFinal":false,"title":"BG","needsYou":true}"#;
    let d2 = rt.process_parsed_frame("env-1", parse_pipeline_frame(offscreen_frame), 101);
    assert!(!d2.is_visible_thread);
    assert!(d2.suppressed_offscreen);
    assert!(d2.visible_delta.is_none());
    assert_eq!(
        rt.thread_meta("env-1", "thr-bg").map(|m| m.needs_you),
        Some(true)
    );

    let telemetry = rt.telemetry();
    assert_eq!(telemetry.rust_internal_events_total, 2);
    assert_eq!(telemetry.offscreen_suppressed_events_total, 1);
}

#[test]
fn queue_coalesces_inbox_summaries_and_enforces_64kib_budget() {
    let mut rt = NativeClientRuntime::new();
    for i in 0..500u32 {
        rt.push_inbox_summary(i, 100, 0, i);
    }
    assert_eq!(
        rt.pending_changes(),
        1,
        "redundant InboxSummaryUpdated events must coalesce to a single slot"
    );

    // Push large visible deltas that exceed 64 KiB total so draining splits cleanly across batches.
    let big = "a".repeat(24 * 1024);
    for idx in 0..5u64 {
        rt.push_visible_delta(
            "env-1".into(),
            "thr-1".into(),
            format!("item-{idx}"),
            0,
            big.clone(),
            true,
        );
    }

    let first = rt.drain_changes(DEFAULT_DRAIN_BATCH_BYTES);
    assert!(first.has_more);
    assert!(first.approx_bytes <= DEFAULT_DRAIN_BATCH_BYTES);

    let mut total = first.changes.len();
    loop {
        let next = rt.drain_changes(DEFAULT_DRAIN_BATCH_BYTES);
        assert!(next.approx_bytes <= DEFAULT_DRAIN_BATCH_BYTES);
        total += next.changes.len();
        if !next.has_more {
            break;
        }
    }
    // 1 coalesced inbox summary + 5 visible deltas = 6 total changes.
    assert_eq!(total, 6);
}

#[test]
fn adjacent_visible_deltas_merge_for_same_item_until_final() {
    let mut rt = NativeClientRuntime::new();
    rt.push_visible_delta(
        "env".into(),
        "t1".into(),
        "i1".into(),
        0,
        "hel".into(),
        false,
    );
    rt.push_visible_delta("env".into(), "t1".into(), "i1".into(), 3, "lo".into(), true);

    let batch = rt.drain_changes(0);
    assert_eq!(batch.changes.len(), 1);
    assert!(matches!(
        &batch.changes[0],
        PipelineChange::VisibleThreadDelta { text, is_final: true, .. } if text == "hello"
    ));

    // Non-contiguous offset_utf16 must NOT be merged.
    rt.push_visible_delta(
        "env".into(),
        "t1".into(),
        "i2".into(),
        0,
        "abc".into(),
        false,
    );
    rt.push_visible_delta(
        "env".into(),
        "t1".into(),
        "i2".into(),
        10,
        "xyz".into(),
        true,
    );
    let batch2 = rt.drain_changes(0);
    assert_eq!(batch2.changes.len(), 2);
}
