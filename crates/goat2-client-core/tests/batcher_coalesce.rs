//! Same-item stream coalescing, offscreen backpressure and active-scope switching in the frame batcher.

use goat2_client_core::CoalescedFrameBatcher;
use serde_json::{Value, json};

fn append(item: &str, offset: u64, text: &str) -> String {
    json!({"type": "text_append", "subId": "s1", "threadId": "t1", "itemId": item, "offset": offset, "text": text})
        .to_string()
}

fn terminal(position: u64, epoch: u64, data: &str) -> String {
    json!({"type": "terminal_output", "subId": "term", "terminalId": "x", "cursor": {"epoch": epoch, "position": position}, "data": data})
        .to_string()
}

fn utf16(text: &str) -> u64 {
    text.encode_utf16().count() as u64
}

fn delivered(batches: Vec<goat2_client_core::CoalescedBatch>) -> Vec<String> {
    batches.into_iter().flat_map(|b| b.frames).collect()
}

/// The text each item ends with when every frame is applied in order (append at offset, replace drops the copy).
fn replay(frames: &[String]) -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = Vec::new();
    for raw in frames {
        let v: Value = serde_json::from_str(raw).unwrap();
        if v["type"] != "text_append" {
            continue;
        }
        let item = v["itemId"].as_str().unwrap().to_owned();
        let text = v["text"].as_str().unwrap();
        let offset = v["offset"].as_u64().unwrap() as usize;
        let slot = match items.iter_mut().find(|(id, _)| *id == item) {
            Some(slot) => slot,
            None => {
                items.push((item.clone(), String::new()));
                items.last_mut().unwrap()
            }
        };
        let mut units: Vec<u16> = slot.1.encode_utf16().collect();
        assert_eq!(units.len(), offset, "{raw}");
        units.extend(text.encode_utf16());
        slot.1 = String::from_utf16(&units).unwrap();
    }
    items
}

#[test]
fn adjacent_same_item_appends_merge_into_one_byte_identical_frame() {
    let mut b = CoalescedFrameBatcher::new(64, 256 * 1024, 48);
    let parts = ["Hé", "llo \"q\"\n", "😀 tab\t", "끝"];
    // An ordinary offset-0 append is checked by the reader against what it holds: it stays alone.
    let opening = append("i1", 0, "abc");
    let mut offset = 3;
    let mut sent = vec![opening.clone()];
    let mut out = b.push_raw("a", 1, opening.clone(), 0);
    for (i, part) in parts.iter().enumerate() {
        let frame = append("i1", offset, part);
        offset += utf16(part);
        sent.push(frame.clone());
        out.extend(b.push_raw("a", 1, frame, i as u64));
    }
    out.extend(b.flush_due(48));
    let frames = delivered(out);
    assert_eq!(frames, [opening, append("i1", 3, &parts.concat())]);
    assert_eq!(replay(&frames), replay(&sent));
    assert_eq!(b.stats().merged_frames, 3);
}

#[test]
fn merging_never_crosses_another_frame_a_barrier_a_gap_or_a_changed_identity() {
    let mut b = CoalescedFrameBatcher::new(64, 256 * 1024, 48);
    let other = append("i2", 0, "other");
    let mut replace: Value = serde_json::from_str(&append("i1", 0, "fresh")).unwrap();
    replace["replace"] = json!(true);
    let mut kind: Value = serde_json::from_str(&append("i1", 8, "z")).unwrap();
    kind["streamKind"] = json!("reasoning");
    let sent = [
        append("i1", 0, "ab"),
        append("i1", 2, "cd"),
        other.clone(),
        // Same item again, but the previous frame is another item: stays separate.
        append("i1", 4, "ef"),
        // A gap (offset 7, expected 6) never merges.
        append("i1", 7, "g"),
        // A replace append restarts the stream: it never joins the frame before it.
        replace.to_string(),
        // A replace head may take the continuation that follows it.
        append("i1", 5, "!"),
        // Another stream kind of the same item is another stream.
        kind.to_string(),
    ];
    let mut out = Vec::new();
    for frame in &sent {
        out.extend(b.push_raw("a", 1, frame.clone(), 1));
    }
    let barrier = r#"{"type":"command_result","reqId":"r"}"#.to_owned();
    out.extend(b.push_raw("a", 1, barrier.clone(), 2));
    // Continuation after the barrier is delivered on its own, after the barrier.
    let after = append("i1", 6, "?");
    out.extend(b.push_raw("a", 1, after.clone(), 3));
    out.extend(b.flush_all());
    let mut merged_replace = replace.clone();
    merged_replace["text"] = json!("fresh!");
    assert_eq!(
        delivered(out),
        [
            append("i1", 0, "ab"),
            append("i1", 2, "cd"),
            other,
            append("i1", 4, "ef"),
            append("i1", 7, "g"),
            merged_replace.to_string(),
            kind.to_string(),
            barrier,
            after,
        ]
    );
}

#[test]
fn terminal_output_merges_data_and_keeps_the_last_cursor() {
    let mut b = CoalescedFrameBatcher::new(64, 256 * 1024, 48);
    let mut gap: Value = serde_json::from_str(&terminal(30, 1, "lost")).unwrap();
    gap["gap"] = json!(true);
    let sent = [
        terminal(5, 1, "ab"),
        terminal(9, 1, "cd\u{1b}[0m"),
        terminal(12, 1, "\r\n"),
        gap.to_string(),
        terminal(33, 1, "x"),
        terminal(2, 2, "new attach"),
    ];
    let mut out = Vec::new();
    for frame in &sent {
        out.extend(b.push_raw("a", 1, frame.clone(), 0));
    }
    out.extend(b.flush_due(48));
    assert_eq!(
        delivered(out),
        [
            terminal(12, 1, "abcd\u{1b}[0m\r\n"),
            gap.to_string(),
            terminal(33, 1, "x"),
            terminal(2, 2, "new attach"),
        ]
    );
}

fn agent_cursor(target: &str, generation: u64, sequence: u64) -> String {
    json!({"type": "agent_cursor", "subId": "k", "threadId": "t2", "snapshot": {
        "identity": {"environmentId": "e", "runId": "r", "turnId": "u", "targetId": target, "generation": generation, "sequence": sequence},
        "phase": "acting",
    }})
    .to_string()
}

fn scoped() -> CoalescedFrameBatcher {
    CoalescedFrameBatcher::with_idle_fast_path(64, 256 * 1024, 48).with_offscreen_window(250)
}

fn frame(value: Value) -> String {
    value.to_string()
}

#[test]
fn an_idle_socket_delivers_its_first_frame_at_once_and_the_burst_waits_the_active_window() {
    let mut b = scoped();
    let first = append("i1", 0, "a");
    assert_eq!(delivered(b.push_raw("a", 1, first.clone(), 1000)), [first]);
    assert_eq!(b.next_deadline_ms(), None);
    assert!(b.push_raw("a", 1, append("i1", 1, "b"), 1010).is_empty());
    assert!(b.push_raw("a", 1, append("i1", 2, "c"), 1020).is_empty());
    assert_eq!(b.next_deadline_ms(), Some(1058));
    assert!(b.flush_due(1057).is_empty());
    assert_eq!(delivered(b.flush_due(1058)), [append("i1", 1, "bc")]);
    // Idle again after a full active window: immediate, also with a scope set.
    let _ = b.set_active_scope(["a".to_owned()], Some("t1".to_owned()), 1100);
    let next = append("i1", 3, "d");
    assert_eq!(delivered(b.push_raw("a", 1, next.clone(), 1106)), [next]);
    // A background socket that has been quiet delivers its first frame at once too.
    let other = frame(json!({"type": "usage", "subId": "u", "snapshot": {"n": 1}}));
    assert_eq!(delivered(b.push_raw("b", 1, other.clone(), 1107)), [other]);
}

#[test]
fn offscreen_frames_wait_the_long_window_and_status_snapshots_keep_only_the_latest() {
    let mut b = scoped();
    assert!(
        b.set_active_scope(["a".to_owned()], Some("t1".to_owned()), 0)
            .is_empty()
    );
    let usage = |n: u64| frame(json!({"type": "usage", "subId": "u", "snapshot": {"n": n}}));
    let card = |id: &str, seq: u64| {
        frame(json!({"type": "card_changed", "subId": "c", "card": {"id": id, "cardSeq": seq}}))
    };
    let preview = |seq: u64| {
        frame(
            json!({"type": "preview_frame", "subId": "p", "threadId": "t2", "event": {"type": "frame", "seq": seq, "data": "AAAA"}}),
        )
    };
    let gone = frame(
        json!({"type": "preview_frame", "subId": "p", "threadId": "t2", "event": {"type": "unavailable", "reason": "closed"}}),
    );
    let vcs = |rev: u64| {
        frame(
            json!({"type": "vcs_status_changed", "subId": "v", "cwd": "/w", "revision": rev, "status": {"branch": "main"}}),
        )
    };
    let cursor = |x: u64| agent_cursor("A", 1, x);
    let turn = frame(
        json!({"type": "thread_event", "subId": "s", "threadId": "t2", "line": {"kind": "turn_started"}}),
    );
    let done = frame(
        json!({"type": "thread_event", "subId": "s", "threadId": "t2", "line": {"kind": "turn_completed"}}),
    );
    let term = terminal(4, 1, "out");

    // The first frame of a quiet background socket goes at once; the rest wait the offscreen window.
    assert_eq!(delivered(b.push_raw("b", 1, usage(0), 0)), [usage(0)]);
    let sent = [
        usage(1),
        turn.clone(),
        card("x", 1),
        preview(1),
        usage(2),
        card("y", 1),
        gone.clone(),
        preview(2),
        vcs(1),
        cursor(1),
        term.clone(),
        card("x", 2),
        vcs(2),
        done.clone(),
        cursor(2),
        preview(3),
    ];
    for (i, f) in sent.iter().enumerate() {
        assert!(b.push_raw("b", 1, f.clone(), 10 + i as u64).is_empty());
    }
    assert_eq!(b.next_deadline_ms(), Some(260));
    assert!(b.flush_due(259).is_empty());
    assert_eq!(
        delivered(b.flush_due(260)),
        [
            turn,
            card("x", 1),
            usage(2),
            card("y", 1),
            gone,
            term,
            card("x", 2),
            vcs(2),
            done,
            cursor(2),
            preview(3),
        ]
    );
    assert_eq!(b.stats().superseded_frames, 5);

    // An offscreen thread on the active socket waits the long window as well.
    assert!(b.push_raw("a", 1, append("i1", 0, "x"), 300).len() == 1);
    let other_thread = frame(
        json!({"type": "thread_usage", "subId": "s", "threadId": "t2", "usage": {"n": 1}, "updatedAt": "1"}),
    );
    assert!(b.push_raw("a", 1, other_thread, 310).is_empty());
    assert_eq!(b.next_deadline_ms(), Some(560));
    // A barrier never waits and never drops what is queued ahead of it.
    let error = frame(json!({"type": "error", "code": "x", "message": "m"}));
    let out = delivered(b.push_raw("a", 1, error.clone(), 311));
    assert_eq!(out.len(), 2);
    assert_eq!(out[1], error);
}

#[test]
fn status_snapshots_in_view_are_never_replaced() {
    let mut b = scoped();
    let _ = b.set_active_scope(["a".to_owned()], Some("t1".to_owned()), 0);
    let usage = |n: u64| frame(json!({"type": "usage", "subId": "u", "snapshot": {"n": n}}));
    assert_eq!(b.push_raw("a", 1, usage(0), 0).len(), 1);
    assert!(b.push_raw("a", 1, usage(1), 1).is_empty());
    assert!(b.push_raw("a", 1, usage(2), 2).is_empty());
    assert_eq!(delivered(b.flush_due(49)), [usage(1), usage(2)]);
    assert_eq!(b.stats().superseded_frames, 0);
}

#[test]
fn focusing_a_thread_delivers_its_queued_frames_at_once() {
    let mut b = scoped();
    let _ = b.set_active_scope(["a".to_owned()], Some("t1".to_owned()), 0);
    let t2 = |offset: u64, text: &str| {
        frame(
            json!({"type": "text_append", "subId": "s2", "threadId": "t2", "itemId": "i", "offset": offset, "text": text}),
        )
    };
    // Socket b streams thread t2 in the background; socket a still has t1 data in flight.
    assert_eq!(b.push_raw("b", 1, t2(0, "a"), 0).len(), 1);
    assert!(b.push_raw("b", 1, t2(1, "b"), 5).is_empty());
    assert!(b.push_raw("b", 1, t2(2, "c"), 6).is_empty());
    assert_eq!(b.push_raw("a", 1, append("i1", 0, "x"), 6).len(), 1);
    assert!(b.push_raw("a", 1, append("i1", 1, "y"), 7).is_empty());
    assert_eq!(b.next_deadline_ms(), Some(55));

    let shown = b.set_active_scope(["b".to_owned()], Some("t2".to_owned()), 20);
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].socket_id, "b");
    assert_eq!(shown[0].frames, [t2(1, "bc")]);
    assert_eq!(b.stats().scope_flushes, 1);
    // The old thread's queue keeps its earlier deadline: nothing waits longer because of the switch.
    assert_eq!(b.next_deadline_ms(), Some(55));
    // New t2 frames now use the active window.
    assert!(b.push_raw("b", 1, t2(3, "d"), 30).is_empty());
    assert_eq!(b.next_deadline_ms(), Some(55));
    assert_eq!(delivered(b.flush_due(55)), [append("i1", 1, "y")]);
    assert_eq!(b.next_deadline_ms(), Some(78));

    // Leaving the thread caps every offscreen queue at the active window from now.
    let _ = b.set_active_scope(["a".to_owned()], Some("t1".to_owned()), 60);
    assert_eq!(delivered(b.flush_due(78)), [t2(3, "d")]);
    assert!(b.push_raw("b", 1, t2(4, "e"), 100).is_empty());
    assert_eq!(b.next_deadline_ms(), Some(350));
    assert!(b.clear_active_scope(120).is_empty());
    assert_eq!(b.next_deadline_ms(), Some(168));
    assert_eq!(delivered(b.flush_due(168)), [t2(4, "e")]);
}

#[test]
fn random_streams_replay_to_the_same_text_and_keep_every_other_frame_in_order() {
    let pieces = [
        "a", "é", "😀", "\"", "\\", "\n", "\u{1}", "한글", " ", "\t", "\u{2028}",
    ];
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut total_merged = 0;
    for round in 0..200 {
        let mut b = if round % 2 == 0 {
            scoped()
        } else {
            CoalescedFrameBatcher::new(8, 600, 48).with_offscreen_window(250)
        };
        if round % 3 == 0 {
            let _ = b.set_active_scope(["z".to_owned()], Some("t9".to_owned()), 0);
        }
        let mut offsets = [0u64; 3];
        let mut position = 0u64;
        let mut sent = Vec::new();
        let mut out = Vec::new();
        let mut now = 0;
        for _ in 0..120 {
            now += next(30);
            let f = match next(10) {
                0 => r#"{"type":"command_result","reqId":"r"}"#.to_owned(),
                1 => frame(
                    json!({"type": "thread_event", "subId": "s1", "threadId": "t1", "line": {"n": now}}),
                ),
                2 => {
                    let data: String = (0..1 + next(4))
                        .map(|_| pieces[next(11) as usize])
                        .collect();
                    position += data.len() as u64;
                    terminal(position, 1, &data)
                }
                _ => {
                    let item = next(3) as usize;
                    let text: String = (0..1 + next(5))
                        .map(|_| pieces[next(11) as usize])
                        .collect();
                    let f = append(&format!("i{item}"), offsets[item], &text);
                    offsets[item] += utf16(&text);
                    f
                }
            };
            sent.push(f.clone());
            out.extend(b.push_raw("a", 1, f, now));
            if next(5) == 0 {
                out.extend(b.flush_due(now));
            }
        }
        out.extend(b.flush_all());
        let frames = delivered(out);
        assert_eq!(replay(&frames), replay(&sent), "round {round}");
        let others = |list: &[String]| -> Vec<String> {
            list.iter()
                .filter(|f| !f.contains("text_append") && !f.contains("terminal_output"))
                .cloned()
                .collect()
        };
        assert_eq!(others(&frames), others(&sent), "round {round}");
        let terminal_data = |list: &[String]| -> String {
            list.iter()
                .map(|f| serde_json::from_str::<Value>(f).unwrap())
                .filter(|v| v["type"] == "terminal_output")
                .map(|v| v["data"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(
            terminal_data(&frames),
            terminal_data(&sent),
            "round {round}"
        );
        assert_eq!(
            b.stats().merged_frames as usize,
            sent.len() - frames.len(),
            "round {round}"
        );
        total_merged += b.stats().merged_frames;
    }
    assert!(total_merged > 2_000, "{total_merged}");
}

#[test]
fn offscreen_snapshots_are_never_replaced_across_a_marker_another_owner_or_an_older_update() {
    let mut b = scoped();
    let _ = b.set_active_scope(["a".to_owned()], Some("t1".to_owned()), 0);
    let usage = |n: u64| {
        json!({"type": "thread_usage", "subId": "s", "threadId": "t2", "usage": {"n": n}, "updatedAt": n.to_string()})
            .to_string()
    };
    let caught_up = json!({"type": "thread_caught_up", "subId": "s", "threadId": "t2"}).to_string();
    let card = |seq: u64, run: &str| {
        json!({"type": "card_changed", "subId": "c", "card": {"id": "x", "cardSeq": seq, "status": run}})
            .to_string()
    };
    // Opens the background socket's window.
    assert_eq!(b.push_raw("b", 1, usage(0), 0).len(), 1);
    let sent = [
        usage(1),
        caught_up.clone(),
        // Replaces nothing: the reader acts on what it holds when the marker arrives.
        usage(2),
        // Replaces usage 2, which came after the marker.
        usage(3),
        // Cards are never replaced: each transition makes the reader clean up.
        card(10, "idle"),
        card(11, "running"),
        agent_cursor("A", 1, 1),
        // Another target of the same thread keeps its own cursor.
        agent_cursor("B", 1, 1),
        agent_cursor("A", 2, 1),
        // An older update never replaces a newer one.
        agent_cursor("A", 1, 9),
    ];
    for (i, f) in sent.iter().enumerate() {
        assert!(b.push_raw("b", 1, f.clone(), 1 + i as u64).is_empty());
    }
    assert_eq!(
        delivered(b.flush_all()),
        [
            usage(1),
            caught_up,
            usage(3),
            card(10, "idle"),
            card(11, "running"),
            agent_cursor("B", 1, 1),
            agent_cursor("A", 2, 1),
            agent_cursor("A", 1, 9),
        ]
    );
    assert_eq!(b.stats().superseded_frames, 2);
}

#[test]
fn a_terminal_fold_takes_a_shorter_cursor_text() {
    let mut b = CoalescedFrameBatcher::new(64, 256 * 1024, 48);
    let wide = r#"{"type":"terminal_output","subId":"t","terminalId":"x","cursor":{ "epoch" : 1 , "position" : 5 },"data":"ab"}"#;
    let tight = r#"{"type":"terminal_output","subId":"t","terminalId":"x","cursor":{"epoch":1,"position":7},"data":"cd"}"#;
    assert!(b.push_raw("a", 1, wide.to_owned(), 0).is_empty());
    assert!(b.push_raw("a", 1, tight.to_owned(), 1).is_empty());
    assert_eq!(
        delivered(b.flush_all()),
        [
            r#"{"type":"terminal_output","subId":"t","terminalId":"x","cursor":{"epoch":1,"position":7},"data":"abcd"}"#
        ]
    );
}
