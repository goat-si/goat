use goat2_client_core::fleet_projector::{COUNTERS, LIVE_HEADS, MEMBERSHIP, STATE};
use goat2_client_core::{
    CoalescedFrameBatcher, FleetCounts, FleetDeltaProjector, FleetMachineEntry,
};

#[test]
fn streaming_burst_keeps_every_frame_in_order() {
    let mut batcher = CoalescedFrameBatcher::default();
    let mut expected = Vec::new();
    let mut batches = Vec::new();
    for i in 0..1000 {
        let kind = if i % 2 == 0 {
            "text_append"
        } else {
            "card_changed"
        };
        let frame = format!(r#"{{"type":"{kind}","seq":{i}}}"#);
        expected.push(frame.clone());
        batches.extend(batcher.push("stream", 7, kind, frame, i / 100));
    }
    batches.extend(batcher.flush_due(25));
    assert!(batches.len() <= 25);
    assert!(
        batches
            .iter()
            .all(|b| b.socket_id == "stream" && b.generation == 7 && b.frames.len() <= 64)
    );
    let stats = batcher.stats();
    assert_eq!(stats.frames_in, 1000);
    assert_eq!(stats.batches_out, batches.len() as u64);
    assert_eq!((stats.size_flushes, stats.window_flushes), (15, 1));
    let delivered: Vec<_> = batches.into_iter().flat_map(|b| b.frames).collect();
    assert_eq!(delivered, expected);
    println!("1000 frames -> {} batches, exact FIFO", stats.batches_out);
}

#[test]
fn barriers_flush_only_their_own_generation() {
    let mut batcher = CoalescedFrameBatcher::default();
    let kinds = [
        "phone_hello",
        "transport_negotiated",
        "transport_grant",
        "transport_future",
        "ping",
        "command_result",
        "error",
        "phone_alert",
        "computer_use_state",
        "live_view_control_changed",
        "notification_dismissed",
    ];
    for (id, generation, frame) in [("a", 2, "new"), ("b", 1, "other"), ("b", 2, "drop")] {
        assert!(
            batcher
                .push(id, generation, "text_append", frame.into(), 0)
                .is_empty()
        );
    }
    for kind in kinds {
        assert!(
            batcher
                .push("a", 1, "card_changed", "queued".into(), 0)
                .is_empty()
        );
        let out = batcher.push("a", 1, kind, kind.into(), 0);
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|b| b.socket_id == "a" && b.generation == 1));
        assert_eq!(out[0].frames, ["queued"]);
        assert_eq!(out[1].frames, [kind]);
        assert!(batcher.flush_socket("a", 1).is_none());
    }
    assert_eq!(batcher.stats().barrier_flushes, kinds.len() as u64);
    batcher.drop_socket("b", 2);
    assert_eq!(batcher.flush_socket("a", 2).unwrap().frames, ["new"]);
    assert!(batcher.flush_due(15).is_empty());
    let due = batcher.flush_due(16);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].frames, ["other"]);
}

#[test]
fn byte_bound_and_window_are_independent_of_arrival_rate() {
    let mut b = CoalescedFrameBatcher::new(4, 4, 16);
    let mut push = |s: &str, t| b.push("s", 1, "text_append", s.into(), t);
    assert!(push("한", 0).is_empty());
    assert_eq!(push("12", 1)[0].frames, ["한"]);
    assert_eq!(push("34", 2)[0].frames, ["12", "34"]);
    assert!(push("a", 3).is_empty());
    assert!(push("b", 18).is_empty());
    assert_eq!(push("c", 19)[0].frames, ["a", "b"]);
    let out = push("12345", 20);
    assert_eq!(out[0].frames, ["c"]);
    assert_eq!(out[1].frames, ["12345"]);
    assert!(b.flush_due(100).is_empty());
}

fn machine(i: usize) -> FleetMachineEntry {
    FleetMachineEntry {
        node_id: format!("node-{i}"),
        state: if i < 15 { "online" } else { "offline" }.into(),
        counts: FleetCounts::default(),
        live_heads_hash: 0,
        metadata_hash: 0,
        hidden: false,
        enabled: true,
        cached: i >= 15,
    }
}

#[test]
fn twenty_five_machines_project_only_changed_nodes() {
    let mut fleet = FleetDeltaProjector::new();
    let mut entries: Vec<_> = (0..25).map(machine).collect();
    fleet.apply_summary(entries.clone());
    assert_eq!(fleet.drain_dirty(25).len(), 25);
    fleet.apply_summary(entries.clone());
    assert!(fleet.drain_dirty(25).is_empty());
    let mut dirty = 0;
    for i in 0..100 {
        let entry = &mut entries[i % 25];
        entry.counts.running = Some(i as u32);
        assert!(fleet.apply_delta(entry.clone()));
        let changes = fleet.drain_dirty(25);
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].mask, COUNTERS);
        assert_eq!(changes[0].entry.as_ref(), Some(&*entry));
        assert_eq!(changes[0].revision, 26 + i as u64);
        dirty += changes.len();
    }
    for i in 0..50 {
        assert!(!fleet.apply_delta(entries[i % 25].clone()));
        assert!(fleet.drain_dirty(25).is_empty());
    }
    assert_eq!(dirty, 100);
    println!("25 machines, 100 deltas -> {dirty} entries vs 2500, 50 no-ops -> 0");
}

#[test]
fn dirty_reasons_coalesce_without_starving_older_keys() {
    let mut fleet = FleetDeltaProjector::new();
    fleet.apply_summary([machine(0), machine(1), machine(2)]);
    assert!(fleet.drain_dirty(0).is_empty());
    assert_eq!(fleet.drain_dirty(3).len(), 3);
    let mut entry = machine(2);
    entry.enabled = false;
    fleet.apply_delta(entry.clone());
    entry.live_heads_hash = 123;
    entry.cached = true;
    fleet.apply_summary([machine(1), entry.clone()]);
    let first = fleet.drain_dirty(1);
    assert_eq!(first[0].mask, MEMBERSHIP | LIVE_HEADS | STATE);
    assert_eq!(first[0].entry, Some(entry));
    let rest = fleet.drain_dirty(10);
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0].node_id, "node-0");
    assert_eq!(rest[0].mask, MEMBERSHIP);
    assert!(rest[0].entry.is_none());
    assert_eq!(rest[0].revision, first[0].revision + 1);
}
