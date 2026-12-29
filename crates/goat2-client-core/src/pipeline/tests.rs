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

/// The direct link of this machine is watched closely.
#[test]
fn a_turn_counts_only_in_the_thread_on_the_screen() {
    let mut rt = NativeClientRuntime::new();
    let on = |thread: &str| ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: thread.into(),
    };
    rt.set_active_surface(on("a"));
    for thread in ["a", "b"] {
        let started = format!(
            r#"{{"type":"thread_status","threadId":"{thread}","isRunning":true,"title":"T"}}"#
        );
        rt.process_parsed_frame("env-1", parse_pipeline_frame(&started), 100);
    }
    assert_eq!(rt.visible_turn_machine(), Some("env-1"));
    rt.set_foreground(false);
    assert_eq!(rt.visible_turn_machine(), None, "nobody looks");
    rt.set_foreground(true);
    let ended = r#"{"type":"thread_status","threadId":"a","isRunning":false,"title":"T"}"#;
    rt.process_parsed_frame("env-1", parse_pipeline_frame(ended), 101);
    assert_eq!(
        rt.visible_turn_machine(),
        None,
        "b works, but not on the screen"
    );
    rt.set_active_surface(on("b"));
    assert_eq!(rt.visible_turn_machine(), Some("env-1"));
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

#[test]
fn real_wire_thread_events_transition_running_state_without_is_final_on_text_append() {
    let mut rt = NativeClientRuntime::new();
    rt.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "thr-1".into(),
    });

    // Real wire: run.started inside thread_event.
    let run_started = r#"{"type":"thread_event","subId":"s1","threadId":"thr-1","line":{"v":1,"seq":1,"at":"2026-12-20T00:00:00Z","type":"run.started","runId":"run-1","inputIds":[]}}"#;
    let d_start = rt.process_parsed_frame("env-1", parse_pipeline_frame(run_started), 100);
    assert!(d_start.is_visible_thread);
    assert_eq!(
        rt.thread_meta("env-1", "thr-1").map(|m| m.is_running),
        Some(true),
        "run.started must mark thread running"
    );

    // Real wire: text_append has NO isFinal field.
    let chunk = r#"{"type":"text_append","subId":"s1","threadId":"thr-1","itemId":"a1","offset":0,"text":"Hello world"}"#;
    let d_chunk = rt.process_parsed_frame("env-1", parse_pipeline_frame(chunk), 110);
    assert!(d_chunk.visible_delta.is_some());
    assert_eq!(
        d_chunk.visible_delta.as_ref().map(|v| v.is_final),
        Some(false)
    );

    // Real wire: run.finished inside thread_event MUST clear running state and set is_final.
    let run_finished = r#"{"type":"thread_event","subId":"s1","threadId":"thr-1","line":{"v":1,"seq":3,"at":"2026-12-20T00:00:01Z","type":"run.finished","runId":"run-1","outcome":"completed"}}"#;
    let d_fin = rt.process_parsed_frame("env-1", parse_pipeline_frame(run_finished), 120);
    assert!(d_fin.is_visible_thread);
    let meta = rt
        .thread_meta("env-1", "thr-1")
        .expect("thread meta after run.finished");
    assert!(!meta.is_running, "run.finished must clear is_running");
    assert!(meta.is_final, "run.finished must set is_final");
    assert!(
        d_fin
            .stream_actions
            .contains(&crate::pipeline::StreamLifecycleAction::FinishRun {
                environment_id: "env-1".into(),
                thread_id: "thr-1".into(),
            }),
        "run.finished must emit FinishRun stream action"
    );
}

#[test]
fn thread_event_batch_thread_reset_and_older_run_guards_behave_deterministically() {
    use crate::pipeline::StreamLifecycleAction;

    let mut rt = NativeClientRuntime::new();
    rt.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "thr-batch".into(),
    });

    // Batch with run.started -> item.completed (assistant) -> run.finished.
    let batch_frame = r#"{
        "type": "thread_event_batch",
        "subId": "s1",
        "threadId": "thr-batch",
        "lines": [
            {"v":1,"seq":1,"at":"2026-12-20T00:00:00Z","type":"run.started","runId":"r1","inputIds":[]},
            {"v":1,"seq":2,"at":"2026-12-20T00:00:01Z","type":"item.completed","runId":"r1","item":{"id":"a1","type":"assistant_message","text":"done"}},
            {"v":1,"seq":3,"at":"2026-12-20T00:00:02Z","type":"run.finished","runId":"r1","outcome":"completed"}
        ]
    }"#;
    let d_batch = rt.process_parsed_frame("env-1", parse_pipeline_frame(batch_frame), 200);
    assert_eq!(
        d_batch.stream_actions,
        vec![
            StreamLifecycleAction::ResetStream {
                environment_id: "env-1".into(),
                thread_id: "thr-batch".into(),
            },
            StreamLifecycleAction::FinishItem {
                environment_id: "env-1".into(),
                thread_id: "thr-batch".into(),
                item_id: "a1".into(),
                is_assistant_message: true,
            },
            StreamLifecycleAction::FinishRun {
                environment_id: "env-1".into(),
                thread_id: "thr-batch".into(),
            },
        ]
    );
    assert_eq!(
        rt.thread_meta("env-1", "thr-batch").map(|m| m.is_running),
        Some(false)
    );

    // Start run r2 at seq 10, then receive stale r1 run.finished and stale seq 5 run.started.
    let r2_start = r#"{"type":"thread_event","subId":"s1","threadId":"thr-batch","line":{"v":1,"seq":10,"at":"2026-12-20T00:00:03Z","type":"run.started","runId":"r2"}}"#;
    let _ = rt.process_parsed_frame("env-1", parse_pipeline_frame(r2_start), 210);
    assert_eq!(
        rt.thread_meta("env-1", "thr-batch").map(|m| m.is_running),
        Some(true)
    );

    let stale_fin = r#"{"type":"thread_event","subId":"s1","threadId":"thr-batch","line":{"v":1,"seq":4,"at":"2026-12-20T00:00:04Z","type":"run.finished","runId":"r1","outcome":"completed"}}"#;
    let d_stale = rt.process_parsed_frame("env-1", parse_pipeline_frame(stale_fin), 220);
    assert!(d_stale.stream_actions.is_empty());
    assert_eq!(
        rt.thread_meta("env-1", "thr-batch").map(|m| m.is_running),
        Some(true),
        "stale run.finished must not stop newer active run"
    );

    let stale_start = r#"{"type":"thread_event","subId":"s1","threadId":"thr-batch","line":{"v":1,"seq":5,"at":"2026-12-20T00:00:04Z","type":"run.started","runId":"r1"}}"#;
    let d_stale_start = rt.process_parsed_frame("env-1", parse_pipeline_frame(stale_start), 225);
    assert!(d_stale_start.stream_actions.is_empty());

    // thread_reset resets active run state and emits ResetStream.
    let reset = r#"{"type":"thread_reset","subId":"s1","threadId":"thr-batch","reason":"epoch_changed","epoch":"ep-2"}"#;
    let d_reset = rt.process_parsed_frame("env-1", parse_pipeline_frame(reset), 230);
    assert_eq!(
        d_reset.stream_actions,
        vec![StreamLifecycleAction::ResetStream {
            environment_id: "env-1".into(),
            thread_id: "thr-batch".into(),
        }]
    );
    assert_eq!(
        rt.thread_meta("env-1", "thr-batch").map(|m| m.is_running),
        Some(false)
    );

    // thread_status with isRunning: false emits FinishRun.
    let status_done =
        r#"{"type":"thread_status","threadId":"thr-batch","isRunning":false,"needsYou":false}"#;
    let d_status = rt.process_parsed_frame("env-1", parse_pipeline_frame(status_done), 240);
    assert_eq!(
        d_status.stream_actions,
        vec![StreamLifecycleAction::FinishRun {
            environment_id: "env-1".into(),
            thread_id: "thr-batch".into(),
        }]
    );

    // text_append replace: true is preserved in VisibleDeltaEmit.
    let replace_chunk = r#"{"type":"text_append","subId":"s1","threadId":"thr-batch","itemId":"a2","offset":0,"text":"replaced","replace":true,"streamKind":"assistant_text"}"#;
    let d_rep = rt.process_parsed_frame("env-1", parse_pipeline_frame(replace_chunk), 250);
    let vd = d_rep.visible_delta.expect("visible delta");
    assert!(vd.replace);
    assert_eq!(vd.stream_kind.as_deref(), Some("assistant_text"));
}

#[test]
fn duplicate_seq_replay_and_metadata_only_thread_status_and_env_clear_are_safe() {
    let mut rt = NativeClientRuntime::new();
    rt.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "thr-seq".into(),
    });

    // Run r1 at seq 1..=3.
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","subId":"s1","threadId":"thr-seq","line":{"v":1,"seq":1,"at":"2026-12-20T00:00:00Z","type":"run.started","runId":"r1"}}"#,
        ),
        100,
    );
    // Duplicate same-seq run.started (seq 1 <= 1) must be ignored.
    let dup_start = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","subId":"s1","threadId":"thr-seq","line":{"v":1,"seq":1,"at":"2026-12-20T00:00:00Z","type":"run.started","runId":"r1"}}"#,
        ),
        101,
    );
    assert!(dup_start.stream_actions.is_empty());

    // Metadata-only activity_upsert omitting `isRunning` must NOT stop the running thread!
    let meta_only = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"activity_upsert","threadId":"thr-seq","title":"Renamed while running"}"#,
        ),
        102,
    );
    assert!(
        meta_only.stream_actions.is_empty(),
        "omitted isRunning must not emit FinishRun"
    );
    assert_eq!(
        rt.thread_meta("env-1", "thr-seq")
            .map(|m| (m.is_running, m.title.as_str())),
        Some((true, "Renamed while running"))
    );

    // Finish r1 at seq 3 -> advances highest_lifecycle_seq to 3.
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","subId":"s1","threadId":"thr-seq","line":{"v":1,"seq":3,"at":"2026-12-20T00:00:01Z","type":"run.finished","runId":"r1","outcome":"completed"}}"#,
        ),
        105,
    );
    // Replaying seq 1 run.started (1 <= 3) or seq 2 item.completed (2 <= 3) or seq 3 run.finished (3 <= 3) must be ignored.
    let replay_start = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","subId":"s1","threadId":"thr-seq","line":{"v":1,"seq":1,"at":"2026-12-20T00:00:00Z","type":"run.started","runId":"r1"}}"#,
        ),
        106,
    );
    assert!(replay_start.stream_actions.is_empty());
    assert_eq!(
        rt.thread_meta("env-1", "thr-seq").map(|m| m.is_running),
        Some(false)
    );
    let replay_item = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","subId":"s1","threadId":"thr-seq","line":{"v":1,"seq":2,"at":"2026-12-20T00:00:00Z","type":"item.completed","runId":"r1","item":{"id":"a1","type":"assistant_message"}}}"#,
        ),
        107,
    );
    assert!(replay_item.stream_actions.is_empty());

    // Start r2 at seq 4, then clear_environment_run_state (simulating socket close) resets guards!
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","subId":"s1","threadId":"thr-seq","line":{"v":1,"seq":4,"at":"2026-12-20T00:00:02Z","type":"run.started","runId":"r2"}}"#,
        ),
        110,
    );
    assert_eq!(
        rt.thread_meta("env-1", "thr-seq").map(|m| m.is_running),
        Some(true)
    );
    rt.clear_environment_run_state("env-1");
    assert_eq!(
        rt.thread_meta("env-1", "thr-seq").map(|m| m.is_running),
        Some(false)
    );
    // After reconnect (new epoch starting at seq 1), seq 1 is accepted cleanly!
    let after_reconnect = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","subId":"s1","threadId":"thr-seq","line":{"v":1,"seq":1,"at":"2026-12-20T00:00:03Z","type":"run.started","runId":"r3"}}"#,
        ),
        120,
    );
    assert_eq!(after_reconnect.stream_actions.len(), 1);
    assert_eq!(
        rt.thread_meta("env-1", "thr-seq").map(|m| m.is_running),
        Some(true)
    );
}
