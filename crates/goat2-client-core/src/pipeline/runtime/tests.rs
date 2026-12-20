use super::{MAX_RUNTIME_THREADS, NativeClientRuntime, OFFSCREEN_META_SYNC_INTERVAL_MS};
use crate::contracts::ClientSurface;
use crate::pipeline::parser::parse_pipeline_frame;
use crate::pipeline::types::{SHELL_SNAPSHOT_NAMESPACE, ShellPersistAction, StreamLifecycleAction};

#[test]
fn r_p0_1_dedupes_unchanged_inbox_summary_and_throttles_offscreen_text_append() {
    let mut rt = NativeClientRuntime::new();
    rt.push_inbox_summary(1, 2, 0, 3);
    assert_eq!(rt.pending_changes(), 1);
    let first = rt.drain_changes(0);
    assert_eq!(first.changes.len(), 1);

    // Identical 4-tuple after drain emits ZERO changes and does not bump revision.
    let rev_before = rt.revision();
    rt.push_inbox_summary(1, 2, 0, 3);
    assert_eq!(rt.pending_changes(), 0);
    assert_eq!(rt.revision(), rev_before);

    // Changing any field emits immediately.
    rt.push_inbox_summary(2, 2, 0, 4);
    assert_eq!(rt.pending_changes(), 1);

    // Offscreen TextAppend throttling: first chunk syncs (state change), rapid chunks within
    // 500ms skip metadata sync, chunk at >= 500ms syncs again, and is_final syncs immediately.
    rt.set_active_surface(ClientSurface::Workspace);
    let f1 = parse_pipeline_frame(
        r#"{"type":"text_append","threadId":"bg-1","itemId":"i1","offset":0,"text":"a"}"#,
    );
    let d1 = rt.process_parsed_frame("env-1", f1, 1_000);
    assert!(
        d1.sync_thread_metadata,
        "initial state transition must sync"
    );

    let f2 = parse_pipeline_frame(
        r#"{"type":"text_append","threadId":"bg-1","itemId":"i1","offset":1,"text":"b"}"#,
    );
    let d2 = rt.process_parsed_frame("env-1", f2, 1_100);
    assert!(
        !d2.sync_thread_metadata,
        "offscreen token within 500ms with unchanged flags must be throttled"
    );

    let f3 = parse_pipeline_frame(
        r#"{"type":"text_append","threadId":"bg-1","itemId":"i1","offset":2,"text":"c"}"#,
    );
    let d3 = rt.process_parsed_frame("env-1", f3, 1_000 + OFFSCREEN_META_SYNC_INTERVAL_MS);
    assert!(
        d3.sync_thread_metadata,
        "offscreen token at >= 500ms must sync"
    );

    let f4 = parse_pipeline_frame(
        r#"{"type":"text_append","threadId":"bg-1","itemId":"i1","offset":3,"text":"d","isFinal":true}"#,
    );
    let d4 = rt.process_parsed_frame("env-1", f4, 1_510);
    assert!(d4.sync_thread_metadata, "is_final token must always sync");
}

#[test]
fn r_p1_14_fences_late_text_append_and_reconciles_caught_up_requests_and_proposed_plan() {
    let mut rt = NativeClientRuntime::new();
    rt.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "thr-1".into(),
    });

    // 1. run.started -> text_append -> item.completed(i1) -> late text_append(i1) must be fenced!
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":1,"type":"run.started","runId":"r1"}}"#,
        ),
        100,
    );
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":2,"type":"item.completed","runId":"r1","item":{"id":"i1","type":"assistant_message"}}}"#,
        ),
        110,
    );
    let late_item = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"text_append","threadId":"thr-1","itemId":"i1","offset":0,"text":"late"}"#,
        ),
        120,
    );
    assert!(
        late_item.visible_delta.is_none(),
        "late text_append for completed item must be fenced"
    );

    // 2. run.finished -> late text_append(i2) must NEVER resurrect is_running = true!
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":3,"type":"run.finished","runId":"r1","outcome":"completed"}}"#,
        ),
        130,
    );
    assert_eq!(
        rt.thread_meta("env-1", "thr-1").map(|m| m.is_running),
        Some(false)
    );

    let late_after_finish = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"text_append","threadId":"thr-1","itemId":"i2","offset":0,"text":"ghost"}"#,
        ),
        140,
    );
    assert!(late_after_finish.visible_delta.is_none());
    assert_eq!(
        rt.thread_meta("env-1", "thr-1").map(|m| m.is_running),
        Some(false),
        "late text_append after run.finished must never set is_running=true"
    );

    // 3. request.opened -> needs_you=true; request.resolved -> needs_you=false.
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":4,"type":"request.opened","requestId":"req-1","kind":"approval"}}"#,
        ),
        150,
    );
    assert_eq!(
        rt.thread_meta("env-1", "thr-1").map(|m| m.needs_you),
        Some(true)
    );

    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":5,"type":"request.resolved","requestId":"req-1","outcome":"approved"}}"#,
        ),
        160,
    );
    assert_eq!(
        rt.thread_meta("env-1", "thr-1").map(|m| m.needs_you),
        Some(false)
    );

    // 4. proposed_plan sets actionable plan & needs_you=true.
    let d_plan = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":6,"type":"proposed_plan","itemId":"plan-1"}}"#,
        ),
        170,
    );
    assert_eq!(d_plan.has_actionable_proposed_plan, Some(true));
    assert_eq!(
        rt.thread_meta("env-1", "thr-1").map(|m| m.needs_you),
        Some(true)
    );

    // 5. thread_caught_up with activeRunId: null clears stuck Working and emits FinishRun!
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_event","threadId":"thr-1","line":{"seq":7,"type":"run.started","runId":"r2"}}"#,
        ),
        180,
    );
    assert_eq!(
        rt.thread_meta("env-1", "thr-1").map(|m| m.is_running),
        Some(true)
    );
    let d_caught = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_caught_up","threadId":"thr-1","cursor":{"epoch":"e1","seq":9},"fold":{"activeRunId":null,"openRequests":[]}}"#,
        ),
        190,
    );
    assert_eq!(
        rt.thread_meta("env-1", "thr-1").map(|m| m.is_running),
        Some(false)
    );
    assert!(
        d_caught
            .stream_actions
            .contains(&StreamLifecycleAction::FinishRun {
                environment_id: "env-1".into(),
                thread_id: "thr-1".into(),
            })
    );
}

#[test]
fn r_p2_2_runtime_threads_map_is_bounded_and_preserves_visible_and_running_threads() {
    let mut rt = NativeClientRuntime::new();
    rt.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "thr-visible".into(),
    });

    // Seed visible thread (oldest timestamp, must NEVER be evicted).
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_status","threadId":"thr-visible","isRunning":false}"#,
        ),
        1,
    );
    // Seed running thread (old timestamp, must NEVER be evicted while idle candidates exist).
    let _ = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"thread_status","threadId":"thr-running","isRunning":true}"#,
        ),
        2,
    );

    // Insert MAX_RUNTIME_THREADS + 25 idle offscreen threads.
    for i in 0..(MAX_RUNTIME_THREADS + 25) {
        let frame =
            format!(r#"{{"type":"thread_status","threadId":"idle-{i}","isRunning":false}}"#);
        let _ = rt.process_parsed_frame("env-1", parse_pipeline_frame(&frame), 10 + i as u64);
    }

    assert_eq!(rt.telemetry().tracked_threads as usize, MAX_RUNTIME_THREADS);
    assert!(
        rt.thread_meta("env-1", "thr-visible").is_some(),
        "visible thread must never be evicted"
    );
    assert!(
        rt.thread_meta("env-1", "thr-running").is_some(),
        "running thread must never be evicted when idle threads exist"
    );
    assert!(
        rt.thread_meta("env-1", "idle-0").is_none(),
        "oldest idle offscreen thread must be evicted first"
    );
}

#[test]
fn multipart_inbox_buffers_until_last_part_and_emits_single_kv_put() {
    let mut rt = NativeClientRuntime::new();
    let p0 = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"inbox","subId":"s1","items":[{"id":"d1"}],"part":{"snapshotId":"snap-1","index":0,"last":false}}"#,
        ),
        500,
    );
    assert!(
        p0.shell_persist_actions.is_empty(),
        "non-last inbox part must not overwrite persisted snapshot"
    );

    let p1 = rt.process_parsed_frame(
        "env-1",
        parse_pipeline_frame(
            r#"{"type":"inbox","subId":"s1","items":[{"id":"d2"}],"part":{"snapshotId":"snap-1","index":1,"last":true}}"#,
        ),
        501,
    );
    assert_eq!(p1.shell_persist_actions.len(), 1);
    match &p1.shell_persist_actions[0] {
        ShellPersistAction::PutKv {
            namespace,
            key,
            value,
            ..
        } => {
            assert_eq!(namespace, SHELL_SNAPSHOT_NAMESPACE);
            assert_eq!(key, "inbox:env-1");
            assert!(value.contains("\"d1\"") && value.contains("\"d2\""));
        }
        other => panic!("expected PutKv, got {other:?}"),
    }
}

#[test]
fn card_changed_idle_never_fences_live_text_append_and_remote_machine_never_steals_local_thread() {
    let mut rt = NativeClientRuntime::new();
    rt.set_active_surface(ClientSurface::Thread {
        environment_id: "env-hub".into(),
        thread_id: "thr-1".into(),
    });

    // P1-2: A delayed/coalesced `card_changed` with `status: "needs_you"` and absent
    // `activeRunId` MUST NOT latch `run_finished_fence` and drop live `TextAppend` tokens!
    let _ = rt.process_parsed_frame(
        "env-hub",
        parse_pipeline_frame(
            r#"{"type":"card_changed","subId":"s1","card":{"id":"thr-1","title":"Local","status":"needs_you","updatedAt":"2026-12-20T00:00:00Z"}}"#,
        ),
        100,
    );
    let live_local = rt.process_parsed_frame(
        "env-hub",
        parse_pipeline_frame(
            r#"{"type":"text_append","threadId":"thr-1","itemId":"a1","offset":0,"text":"still streaming"}"#,
        ),
        110,
    );
    assert!(
        live_local.visible_delta.is_some(),
        "card_changed(needs_you/idle) must never drop subsequent live TextAppend"
    );

    // P1-7: A relayed remote frame on socket `env-hub` with `machine.nodeId = "node-remote"`
    // and colliding `threadId = "thr-1"` MUST NOT steal the local visible thread!
    let remote_frame = rt.process_parsed_frame(
        "env-hub",
        parse_pipeline_frame(
            r#"{"type":"text_append","machine":{"nodeId":"node-remote"},"threadId":"thr-1","itemId":"r1","offset":0,"text":"remote secret"}"#,
        ),
        120,
    );
    assert!(
        !remote_frame.is_visible_thread && remote_frame.visible_delta.is_none(),
        "relayed remote frame must never route into local visible thread on colliding threadId"
    );
    assert_eq!(
        rt.machine_node_id_for("env-hub", "thr-1"),
        None,
        "local thread machine_node_id must not be overwritten by remote frame"
    );
    assert_eq!(
        rt.machine_node_id_for("node-remote", "thr-1"),
        Some("node-remote")
    );
}
