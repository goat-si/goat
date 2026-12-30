use goat2_client_core::batcher::extract_frame_type;
use goat2_client_ffi::{
    FfiFleetProjectorStats, FleetProjectorHandle, FrameBatcherHandle, MAX_FLEET_FRAME_JSON_BYTES,
    default_frame_batcher_config,
};
use serde_json::{Value, json};

const TEXT: &str = r#"{"type":"text_append"}"#;

#[test]
fn borrowed_type_requires_one_unescaped_top_level_tag_and_valid_json() {
    let frame = r#"  { "data":[{"type":"ping","v":"\"}]"},-1.25e+3,true,null],
                        "type" : "text_append", "tail":{"type":"pong"} } "#;
    let kind = extract_frame_type(frame);
    assert_eq!(kind, "text_append");
    assert_eq!(kind.as_ptr(), frame[frame.find(kind).unwrap()..].as_ptr());
    for invalid in [
        "",
        "[]",
        "{}",
        r#"{"nested":{"type":"ping"}}"#,
        r#"{"type":42}"#,
        r#"{"type":"text\u005fappend"}"#,
        r#"{"t\u0079pe":"ping"}"#,
        r#"{"type":"text_append","type":"ping"}"#,
        r#"{"type":"text_append","data":[1,]}"#,
        r#"{"type":"text_append","n":01}"#,
        r#"{"type":"text_append","v":"\q"}"#,
        r#"{"type":"text_append"} false"#,
    ] {
        assert_eq!(extract_frame_type(invalid), "", "{invalid}");
    }
}

#[test]
fn idle_is_immediate_and_a_thousand_frames_keep_fifo() {
    let config = default_frame_batcher_config();
    assert_eq!(
        (
            config.max_frames,
            config.max_bytes,
            config.window_ms,
            config.idle_fast_path,
            config.offscreen_window_ms
        ),
        (64, 256 * 1024, 16, true, 250)
    );
    let b = FrameBatcherHandle::new(config);
    let frames: Vec<_> = (0..1000)
        .map(|i| format!(r#"{{"type":"text_append","seq":{i}}}"#))
        .collect();
    let mut batches = b.push_frame("a".into(), 1, frames[0].clone(), 0);
    assert_eq!(batches[0].frames, frames[..1]);
    assert_eq!(b.next_deadline_ms(), None);
    for (i, text) in frames.iter().enumerate().skip(1) {
        batches.extend(b.push_frame("a".into(), 1, text.clone(), i as u64 / 100));
    }
    // The last queue starts at 9 ms (frame 961) and is due one 16 ms window later.
    assert!(b.flush_due(24).is_empty());
    batches.extend(b.flush_due(25));
    assert_eq!(batches.len(), 17);
    assert_eq!(b.stats().batches_out, 17);
    assert_eq!(b.stats().frames_in, 1000);
    assert_eq!(b.stats().size_flushes, 15);
    assert_eq!(b.stats().window_flushes, 1);
    assert_eq!(
        batches
            .into_iter()
            .flat_map(|b| b.frames)
            .collect::<Vec<_>>(),
        frames
    );
    assert!(b.push_frame("a".into(), 1, TEXT.into(), 26).is_empty());
    assert_eq!(b.next_deadline_ms(), Some(42));
    assert!(b.flush_due(41).is_empty());
    assert_eq!(b.flush_due(42)[0].frames, [TEXT]);
    assert_eq!(b.push_frame("a".into(), 1, TEXT.into(), 58).len(), 1);
}

#[test]
fn barriers_flush_queued_data_before_control_even_without_idle_mode() {
    let mut config = default_frame_batcher_config();
    config.idle_fast_path = false;
    let b = FrameBatcherHandle::new(config);
    let barriers = [
        r#"{"type":"command_result"}"#,
        r#"{"type":"phone_hello"}"#,
        r#"{"type":"ping"}"#,
        r#"{"type":"pong"}"#,
        r#"{"type":"notification_dismissed"}"#,
        r#"{"type":"transport_future"}"#,
        r#"{"type":"unknown"}"#,
        r#"{"type":""}"#,
        r#"{"nested":{"type":"text_append"}}"#,
        r#"{"type":"text_append""#,
        "bad",
    ];
    for raw in barriers {
        assert!(b.push_frame("s".into(), 1, TEXT.into(), 1).is_empty());
        let out = b.push_frame("s".into(), 1, raw.into(), 1);
        assert_eq!(out.len(), 2, "{raw}");
        assert_eq!(out[0].frames, [TEXT]);
        assert_eq!(out[1].frames, [raw]);
    }
    assert_eq!(b.stats().barrier_flushes, barriers.len() as u64);
}

#[test]
fn socket_lifetimes_and_deadlines_are_independent() {
    let b = FrameBatcherHandle::new(default_frame_batcher_config());
    for (id, generation, now) in [("a", 2, 1), ("b", 1, 2), ("a", 1, 3)] {
        assert_eq!(
            b.push_frame(id.into(), generation, TEXT.into(), now).len(),
            1
        );
        assert!(
            b.push_frame(id.into(), generation, TEXT.into(), now)
                .is_empty()
        );
    }
    assert_eq!(b.next_deadline_ms(), Some(17));
    let due = b.flush_due(17);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].generation, 2);
    assert_eq!(b.next_deadline_ms(), Some(18));
    assert_eq!(b.flush_socket("b".into(), 1).unwrap().frames, [TEXT]);
    assert!(b.push_frame("b".into(), 1, TEXT.into(), 10).is_empty());
    assert_eq!(b.finish_socket("b".into(), 1).unwrap().frames, [TEXT]);
    assert_eq!(b.push_frame("b".into(), 1, TEXT.into(), 10).len(), 1);
    b.drop_socket("a".into(), 1);
    assert_eq!(b.next_deadline_ms(), None);
    assert_eq!(b.push_frame("a".into(), 1, TEXT.into(), 10).len(), 1);
    for (id, generation) in [("a", 2), ("b", 1), ("a", 1)] {
        assert!(
            b.push_frame(id.into(), generation, TEXT.into(), 10)
                .is_empty()
        );
    }
    let before = b.stats().batches_out;
    let all = b.flush_all();
    assert_eq!(
        all.iter()
            .map(|batch| (batch.generation, batch.socket_id.as_str()))
            .collect::<Vec<_>>(),
        [(1, "a"), (1, "b"), (2, "a")]
    );
    assert_eq!(b.stats().batches_out, before + 3);
    assert_eq!(b.next_deadline_ms(), None);
    assert!(b.flush_all().is_empty());
}

fn machine(id: usize) -> Value {
    json!({"machine":{"nodeId":id.to_string(),"name":"node"},"state":"online","running":0})
}

#[test]
fn fleet_burst_only_emits_dirty_machines_and_preserves_envelope() {
    let handle = FleetProjectorHandle::new();
    let mut machines: Vec<_> = (0..25).map(machine).collect();
    let summary = json!({"type":"fleet_summary","machines":machines,"alertCount":2}).to_string();
    let first = handle.apply_frame_json(summary.clone());
    assert!(first.handled && !first.suppressed);
    assert_eq!(first.filtered_json, Some(summary));
    assert_eq!((first.changed_count, first.total_machines), (25, 25));
    for i in 0..100 {
        let entry = &mut machines[i % 25];
        entry["running"] = json!(i + 1);
        let frame = json!({"type":"fleet_delta","updated":[entry]}).to_string();
        let out = handle.apply_frame_json(frame.clone());
        assert_eq!(out.changed_count, 1);
        assert_eq!(out.filtered_json, Some(frame));
    }
    for i in 0..50 {
        let entry = &mut machines[i % 25];
        entry["lastSeenAt"] = json!(i);
        entry["readings"] = json!({"cpu":i});
        let out = handle.apply_frame_json(
            json!({"type":"fleet_delta","updated":[entry],"alertCount":2}).to_string(),
        );
        assert!(out.handled && out.suppressed);
        assert_eq!(
            (out.changed_count, out.total_machines, out.filtered_json),
            (0, 25, None)
        );
    }
    machines[1]["machine"]["name"] = json!("renamed");
    machines[18]["path"] = json!("relay");
    let mut frame = json!({"type":"fleet_delta","subId":"s","seq":123,"alertCount":2,
                           "updated":machines,"removed":[],"extra":{"v":true}});
    let out = handle.apply_frame_json(frame.to_string());
    assert_eq!((out.changed_count, out.total_machines), (2, 25));
    frame["updated"] = json!([machines[1], machines[18]]);
    assert_eq!(
        serde_json::from_str::<Value>(&out.filtered_json.unwrap()).unwrap(),
        frame
    );
    assert_eq!(
        handle.stats(),
        FfiFleetProjectorStats {
            frames_in: 152,
            frames_suppressed: 50,
            machines_tracked: 25,
            dirty_emitted: 127,
        }
    );
}

#[test]
fn summary_answer_and_publication_exceptions_survive_reset() {
    let h = FleetProjectorHandle::new();
    let mut m = machine(0);
    let delta = json!({"type":"fleet_delta","updated":[m]}).to_string();
    let summary = json!({"type":"fleet_summary","machines":[m],"alertCount":0}).to_string();
    for raw in [&delta, &delta, &summary] {
        assert_eq!(
            h.apply_frame_json(raw.clone()).filtered_json.as_ref(),
            Some(raw)
        );
    }
    assert!(h.apply_frame_json(delta.clone()).suppressed);
    for frame in [
        json!({"type":"fleet_delta"}),
        json!({"type":"fleet_delta","updated":[],"removed":[]}),
        json!({"type":"fleet_delta","updated":[m],"alertCount":1}),
        json!({"type":"fleet_delta","updated":[m],"removed":["absent"]}),
    ] {
        assert_eq!(
            h.apply_frame_json(frame.to_string()).filtered_json,
            Some(frame.to_string())
        );
    }
    for (key, value) in [
        ("version", json!("2")),
        ("cached", json!(true)),
        ("enabled", json!(false)),
        ("hidden", json!(true)),
        ("waiting", json!(1)),
        ("threads", json!(2)),
        ("agents", json!(3)),
        ("counters", json!({"counterSeq":1})),
        ("liveHeads", json!({"contentHash":"a"})),
        ("liveHeads", json!({"contentHash":"b"})),
        ("future", json!({"lastSeenAt":1})),
    ] {
        m[key] = value;
        let out = h.apply_frame_json(json!({"type":"fleet_delta","updated":[m]}).to_string());
        assert_eq!(out.changed_count, 1, "{key}");
        assert!(!out.suppressed);
    }
    let removed =
        h.apply_frame_json(json!({"type":"fleet_delta","updated":[m],"removed":["0"]}).to_string());
    assert_eq!((removed.changed_count, removed.total_machines), (1, 0));
    h.reset();
    assert_eq!(h.stats().frames_in, 0);
    assert_eq!(
        h.apply_frame_json(summary.clone()).filtered_json,
        Some(summary)
    );
}

#[test]
fn malformed_or_unrelated_frames_pass_through_without_partial_application() {
    let h = FleetProjectorHandle::new();
    for raw in ["[]".into(), "{".into(), r#"{"type":"ping"}"#.into(),
        json!({"type":"fleet_summary","machines":[machine(1),{}]}).to_string(),
        json!({"type":"fleet_delta","updated":[machine(2)],"removed":[false]}).to_string(),
        json!({"type":"fleet_summary","machines":[],"padding":" ".repeat(MAX_FLEET_FRAME_JSON_BYTES)}).to_string()] {
        let out = h.apply_frame_json(raw);
        assert!(!out.handled && !out.suppressed && out.filtered_json.is_none());
    }
    assert_eq!(h.stats().frames_in, 0);
    assert_eq!(h.stats().machines_tracked, 0);
}

#[test]
fn canonical_digest_preserves_array_order_and_ignores_object_key_order() {
    let h = FleetProjectorHandle::new();
    let summary = r#"{"type":"fleet_summary","subId":"one","machines":[{"machine":{"nodeId":"x","name":"a"},"liveHeads":{"items":[1,2],"count":2}}]}"#;
    let delta = r#"{"type":"fleet_delta","subId":"one","updated":[{"liveHeads":{"count":2,"items":[1,2]},"machine":{"name":"a","nodeId":"x"}}]}"#;
    assert!(h.apply_frame_json(summary.into()).handled);
    assert!(h.apply_frame_json(delta.into()).suppressed);
    assert_eq!(
        h.apply_frame_json(delta.replace("[1,2]", "[2,1]"))
            .changed_count,
        1
    );
    assert_eq!(h.apply_frame_json(delta.into()).changed_count, 1);
    let new_feed = delta.replace("one", "two");
    assert_eq!(
        h.apply_frame_json(new_feed.clone()).filtered_json,
        Some(new_feed)
    );
    h.reset();
    let empty = r#"{"type":"fleet_summary","machines":[]}"#;
    assert_eq!(
        h.apply_frame_json(empty.into()).filtered_json.as_deref(),
        Some(empty)
    );
}

#[test]
fn size_and_barrier_deliveries_restart_the_idle_window() {
    let mut config = default_frame_batcher_config();
    config.max_bytes = 2 * TEXT.len() as u32;
    let b = FrameBatcherHandle::new(config);
    let push = |text: &str, now| b.push_frame("s".into(), 1, text.into(), now);
    assert_eq!(push(TEXT, 0).len(), 1);
    assert!(push(TEXT, 6).is_empty());
    assert_eq!(push(TEXT, 7)[0].frames, [TEXT, TEXT]);
    assert!(push(TEXT, 8).is_empty());
    assert_eq!(push(r#"{"type":"pong"}"#, 14).len(), 2);
    assert!(push(TEXT, 15).is_empty());
    assert_eq!(b.finish_socket("s".into(), 1).unwrap().frames, [TEXT]);
    assert_eq!(push(TEXT, 15).len(), 1);
    assert!(b.finish_socket("s".into(), 1).is_none());
    assert_eq!(push(TEXT, 15).len(), 1);
}

#[test]
fn a_saturated_deadline_can_still_be_drained() {
    let b = FrameBatcherHandle::new(default_frame_batcher_config());
    assert_eq!(
        b.push_frame("s".into(), 1, TEXT.into(), u64::MAX - 2).len(),
        1
    );
    assert!(
        b.push_frame("s".into(), 1, TEXT.into(), u64::MAX - 1)
            .is_empty()
    );
    assert_eq!(b.next_deadline_ms(), Some(u64::MAX));
    assert_eq!(b.flush_due(u64::MAX)[0].frames, [TEXT]);
    assert_eq!(b.next_deadline_ms(), None);
}

#[test]
fn fleet_bypass_on_oversized_or_malformed_frame_resets_projector_so_restore_is_never_suppressed() {
    let h = FleetProjectorHandle::new();
    let summary_a = json!({
        "type": "fleet_summary",
        "subId": "sub-1",
        "seq": 1,
        "machines": [machine(1)]
    })
    .to_string();
    assert!(h.apply_frame_json(summary_a).handled);

    // Oversized delta B (> 4 MiB) is forwarded unhandled to JS and MUST reset local state.
    let huge_b = json!({
        "type": "fleet_delta",
        "subId": "sub-1",
        "seq": 2,
        "updated": [machine(1)],
        "padding": "x".repeat(MAX_FLEET_FRAME_JSON_BYTES + 64)
    })
    .to_string();
    let bypass = h.apply_frame_json(huge_b);
    assert!(!bypass.handled && !bypass.suppressed && bypass.filtered_json.is_none());

    // Subsequent delta restoring state A MUST NOT be suppressed against pre-bypass state A.
    let restore_a = json!({
        "type": "fleet_delta",
        "subId": "sub-1",
        "seq": 3,
        "updated": [machine(1)]
    })
    .to_string();
    let after_bypass = h.apply_frame_json(restore_a.clone());
    assert!(after_bypass.handled);
    assert!(!after_bypass.suppressed);
    assert_eq!(after_bypass.filtered_json, Some(restore_a));
}

#[test]
fn filtered_fleet_delta_filters_unchanged_and_handles_escaped_type() {
    let h = FleetProjectorHandle::new();
    let summary = r#"{"type":"fleet_summary","subId":"sub-1","machines":[{"machine":{"nodeId":"n1","name":"A"},"state":"online","running":1},{"machine":{"nodeId":"n2","name":"B"},"state":"online","running":0}]}"#;
    assert!(h.apply_frame_json(summary.into()).handled);

    // Escaped \u0066leet_delta with unchanged machine is decoded by serde_json and suppressed.
    let escaped_hb = r#"{"type":"\u0066leet_delta","subId":"sub-1","updated":[{"machine":{"nodeId":"n1","name":"A"},"state":"online","running":1,"lastSeenAt":"2026-12-17T01:00:00Z"}]}"#;
    let escaped_out = h.apply_frame_json(escaped_hb.into());
    assert!(escaped_out.handled && escaped_out.suppressed);

    // Partial update of 2 machines (only n2 changed) keeps "type" key intact and filters n1 out.
    let partial = r#"{"type":"fleet_delta","subId":"sub-1","updated":[{"machine":{"nodeId":"n1","name":"A"},"state":"online","running":1},{"machine":{"nodeId":"n2","name":"B"},"state":"online","running":5}]}"#;
    let out = h.apply_frame_json(partial.into());
    assert!(out.handled && !out.suppressed && out.changed_count == 1);
    let filtered = out.filtered_json.unwrap();
    assert!(filtered.contains("\"n2\"") && !filtered.contains("\"n1\""));
}

#[test]
fn fleet_projector_fails_open_above_max_tracked_machines() {
    let h = FleetProjectorHandle::new();
    let many: Vec<_> = (0..1030)
        .map(|i| json!({"machine": {"nodeId": format!("m-{i}"), "name": format!("M{i}")}, "state": "online"}))
        .collect();
    let summary = json!({"type": "fleet_summary", "machines": many}).to_string();
    let out = h.apply_frame_json(summary);
    assert!(!out.handled && !out.suppressed && out.filtered_json.is_none());
    assert_eq!(h.stats().machines_tracked, 0);
}

#[test]
fn ffi_scope_throttles_background_sockets_and_flushes_the_focused_one() {
    let b = FrameBatcherHandle::new(default_frame_batcher_config());
    let append = |thread: &str, offset: u64, text: &str| {
        json!({"type": "text_append", "subId": "s", "threadId": thread, "itemId": "i", "offset": offset, "text": text})
            .to_string()
    };
    assert!(
        b.set_active_scope(vec!["fg".into()], Some("t1".into()), 0)
            .is_empty()
    );
    assert_eq!(
        b.push_frame("bg".into(), 1, append("t2", 0, "a"), 0).len(),
        1
    );
    assert!(
        b.push_frame("bg".into(), 1, append("t2", 1, "b"), 1)
            .is_empty()
    );
    assert!(
        b.push_frame("bg".into(), 1, append("t2", 2, "c"), 2)
            .is_empty()
    );
    assert_eq!(b.next_deadline_ms(), Some(251));
    let shown = b.set_active_scope(vec!["bg".into()], Some("t2".into()), 3);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].frames, [append("t2", 1, "bc")]);
    assert_eq!(b.next_deadline_ms(), None);
    assert!(
        b.push_frame("bg".into(), 1, append("t2", 3, "d"), 4)
            .is_empty()
    );
    assert_eq!(b.next_deadline_ms(), Some(20));
    assert!(b.clear_active_scope(5).is_empty());
    let stats = b.stats();
    assert_eq!(
        (
            stats.merged_frames,
            stats.superseded_frames,
            stats.scope_flushes
        ),
        (1, 0, 1)
    );
}

#[test]
fn default_frame_batcher_does_not_stack_48ms_window_on_session_coalescer() {
    let config = default_frame_batcher_config();
    assert!(
        config.window_ms <= 16,
        "default frame batcher active window must not stack a second 48ms delay: got {}ms",
        config.window_ms
    );
    assert!(config.idle_fast_path);
    assert_eq!(config.offscreen_window_ms, 250);
}
