//! Over-budget WS replay latest-first (`replayGap`) and on-demand bounded `history_backfill` tests.

use super::*;
use std::collections::BTreeMap;

pub(super) fn make_sized_item(run: &str, id: &str, text: String) -> LogEvent {
    let value = json!({
        "id": id,
        "threadId": "t",
        "runId": run,
        "providerThreadId": null,
        "providerTurnId": null,
        "nativeItemRef": null,
        "parentItemId": null,
        "ordinal": 0,
        "status": "completed",
        "title": null,
        "startedAt": null,
        "completedAt": null,
        "updatedAt": "2026-12-20T10:00:00Z",
        "type": "assistant_message",
        "messageId": id,
        "text": text,
        "streaming": false,
    });
    LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
        run_id: run.into(),
        item: serde_json::from_value(value).unwrap(),
        engine_locator: None,
        blob: None,
        full_item: None,
    }))
}

/// Reads WS frames up to and including `thread_caught_up`.
pub(super) async fn read_replay(ws: &mut Socket, subscribe: Value) -> Vec<Value> {
    write(ws, subscribe).await;
    let mut frames = Vec::new();
    loop {
        let frame = read(ws).await;
        let done = frame["type"] == "thread_caught_up";
        frames.push(frame);
        if done {
            return frames;
        }
    }
}

async fn read_backfill(ws: &mut Socket, req: Value) -> Value {
    let req_id = req["reqId"].as_str().unwrap().to_owned();
    write(ws, req).await;
    loop {
        let frame = read(ws).await;
        if frame["type"] == "history_backfill" && frame["reqId"] == req_id {
            return frame;
        }
        assert_ne!(frame["type"], "error", "unexpected error frame: {frame}");
    }
}

#[tokio::test]
async fn over_budget_cursor_resume_delivers_latest_first_with_replay_gap_and_backfill_fills_cleanly()
 {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = host.store.thread_epoch(&id).unwrap();

    // Baseline lines 2..=6 before disconnect (seq 1 is ThreadCreated from setup()).
    let baseline: Vec<LogEvent> = (1..=5)
        .map(|i| make_sized_item("r0", &format!("base_{i}"), format!("baseline-{i}")))
        .collect();
    host.store.append(&id, baseline).unwrap();
    let resume_cursor_seq = host.store.last_seq(&id).unwrap();
    assert_eq!(resume_cursor_seq, 6);

    // Append 24 sizable missed events (~600 bytes each => ~14 KiB total, exceeding tight 4096 B cap).
    let missed: Vec<LogEvent> = (1..=24)
        .map(|i| {
            make_sized_item(
                "r1",
                &format!("missed_{i:02}"),
                format!("msg-{i:02}: {}", "x".repeat(420)),
            )
        })
        .collect();
    host.store.append(&id, missed).unwrap();
    let head_seq = host.store.last_seq(&id).unwrap();
    assert_eq!(head_seq, 30);

    // Full ground truth for seq > resume_cursor_seq.
    let expected_missed: BTreeMap<u64, Value> = host
        .store
        .read_after(&id, resume_cursor_seq)
        .unwrap()
        .into_iter()
        .map(|l| (l.seq, serde_json::to_value(&l).unwrap()))
        .collect();
    assert_eq!(expected_missed.len(), 24);

    // Reconnect with tight byte cap (4096 B) and allowReplayGap: true.
    let mut ws = connect(&url).await;
    let frames = read_replay(
        &mut ws,
        json!({
            "type": "subscribe_thread",
            "subId": "gap-sub",
            "threadId": "t",
            "after": { "epoch": epoch, "seq": resume_cursor_seq },
            "maxBytes": 4096,
            "allowReplayGap": true
        }),
    )
    .await;

    // Must NOT send thread_reset when allowReplayGap is enabled on a linear thread.
    assert!(
        !frames.iter().any(|f| f["type"] == "thread_reset"),
        "expected gap-preserving resume without thread_reset: {frames:?}"
    );

    let mut delivered: BTreeMap<u64, Value> = BTreeMap::new();
    let mut delivered_seqs: Vec<u64> = Vec::new();
    for frame in &frames {
        if frame["type"] == "thread_event" {
            let seq = frame["line"]["seq"].as_u64().unwrap();
            delivered_seqs.push(seq);
            assert!(
                delivered.insert(seq, frame["line"].clone()).is_none(),
                "duplicate seq {seq} in initial latest window"
            );
        }
    }
    assert!(
        !delivered_seqs.is_empty(),
        "must deliver at least one latest event"
    );
    assert!(
        delivered_seqs.windows(2).all(|w| w[0] < w[1]),
        "delivered latest window must be strictly ascending: {delivered_seqs:?}"
    );
    // Latest event (head_seq = 30) MUST arrive immediately!
    assert_eq!(
        *delivered_seqs.last().unwrap(),
        head_seq,
        "newest event must arrive first under tight byte cap"
    );
    let first_delivered = delivered_seqs[0];
    assert!(
        first_delivered > resume_cursor_seq + 1,
        "tight byte cap must omit older missed events; first_delivered={first_delivered}"
    );

    let caught_up = frames.last().unwrap();
    assert_eq!(caught_up["cursor"]["seq"], head_seq);
    let gap = &caught_up["replayGap"];
    assert_eq!(gap["fromSeq"], resume_cursor_seq + 1);
    assert_eq!(gap["toSeq"], first_delivered - 1);
    assert_eq!(
        gap["omittedCount"],
        (first_delivered - 1) - (resume_cursor_seq + 1) + 1
    );
    assert_eq!(gap["cursor"]["epoch"], epoch.as_str());
    assert_eq!(gap["cursor"]["seq"], first_delivered - 1);

    // Deterministically backfill the entire replayGap in tight bounded slices (limit 4, maxBytes 2048).
    let from_seq = gap["fromSeq"].as_u64().unwrap();
    let mut before_seq = gap["toSeq"].as_u64().unwrap() + 1;
    let mut pages = 0u32;
    loop {
        pages += 1;
        assert!(pages <= 20, "backfill failed to terminate");
        let resp = read_backfill(
            &mut ws,
            json!({
                "type": "history_backfill",
                "reqId": format!("bf-{pages}"),
                "threadId": "t",
                "fromSeq": from_seq,
                "beforeSeq": before_seq,
                "limit": 4,
                "maxBytes": 2048
            }),
        )
        .await;
        let slice = resp["lines"].as_array().unwrap();
        assert!(
            !slice.is_empty(),
            "expected non-empty slice on page {pages}"
        );
        let seqs: Vec<u64> = slice.iter().map(|l| l["seq"].as_u64().unwrap()).collect();
        assert!(
            seqs.windows(2).all(|w| w[0] < w[1]),
            "backfill slice must be strictly ascending: {seqs:?}"
        );
        assert!(seqs[0] >= from_seq && *seqs.last().unwrap() < before_seq);
        for line in slice {
            let seq = line["seq"].as_u64().unwrap();
            assert!(
                delivered.insert(seq, line.clone()).is_none(),
                "duplicate seq {seq} during history_backfill"
            );
        }
        if resp["hasMore"].as_bool().unwrap() {
            let next_before = resp["nextBeforeSeq"].as_u64().unwrap();
            assert!(
                next_before < before_seq && next_before > from_seq,
                "nextBeforeSeq must strictly decrease inside range: {next_before} vs {before_seq}"
            );
            before_seq = next_before;
        } else {
            assert!(resp.get("nextBeforeSeq").is_none());
            break;
        }
    }

    assert!(
        pages >= 2,
        "expected multiple bounded backfill slices, got {pages}"
    );
    assert_eq!(
        delivered, expected_missed,
        "latest window + bounded history_backfill must reconstruct every missed line without gaps or duplicates"
    );
}

#[tokio::test]
async fn legacy_over_budget_resume_preserves_thread_reset_and_emits_additive_replay_gap() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = host.store.thread_epoch(&id).unwrap();

    let events: Vec<LogEvent> = (1..=20)
        .map(|i| {
            make_sized_item(
                "r1",
                &format!("legacy_{i:02}"),
                format!("legacy-{i:02}: {}", "y".repeat(420)),
            )
        })
        .collect();
    host.store.append(&id, events).unwrap();
    let head_seq = host.store.last_seq(&id).unwrap();

    // Legacy subscribe_thread (no allowReplayGap) with tight maxBytes triggers TooFarBehind reset
    // AND delivers the latest window bounded by maxBytes + additive replayGap from seq 1.
    let mut ws = connect(&url).await;
    let frames = read_replay(
        &mut ws,
        json!({
            "type": "subscribe_thread",
            "subId": "legacy-sub",
            "threadId": "t",
            "after": { "epoch": epoch, "seq": 1 },
            "maxBytes": 4096
        }),
    )
    .await;

    assert_eq!(frames[0]["type"], "thread_reset");
    assert_eq!(frames[0]["reason"], "too_far_behind");

    let seqs: Vec<u64> = frames
        .iter()
        .filter(|f| f["type"] == "thread_event")
        .map(|f| f["line"]["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(*seqs.last().unwrap(), head_seq);
    assert!(seqs[0] > 1);

    let caught_up = frames.last().unwrap();
    assert_eq!(caught_up["replayGap"]["fromSeq"], 1);
    assert_eq!(caught_up["replayGap"]["toSeq"], seqs[0] - 1);
    assert!(
        caught_up["card"].is_object() && caught_up["fold"].is_object(),
        "trimmed TooFarBehind reset without base line must attach card and fold snapshot: {caught_up}"
    );
}

#[tokio::test]
async fn single_oversized_missed_line_admits_latest_without_invalid_replay_gap() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let epoch = host.store.thread_epoch(&id).unwrap();

    // Single missed line (seq 2) larger than maxBytes=4096.
    host.store
        .append(
            &id,
            vec![make_sized_item("r1", "huge_1", "z".repeat(6_000))],
        )
        .unwrap();

    let mut ws = connect(&url).await;
    let frames = read_replay(
        &mut ws,
        json!({
            "type": "subscribe_thread",
            "subId": "oversized-sub",
            "threadId": "t",
            "after": { "epoch": epoch, "seq": 1 },
            "maxBytes": 4096,
            "allowReplayGap": true
        }),
    )
    .await;

    assert!(!frames.iter().any(|f| f["type"] == "thread_reset"));
    let seqs: Vec<u64> = frames
        .iter()
        .filter(|f| f["type"] == "thread_event")
        .map(|f| f["line"]["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, vec![2], "must admit the single newest oversized line");
    let caught_up = frames.last().unwrap();
    assert!(
        caught_up.get("replayGap").is_none(),
        "no lines were omitted, so replayGap must be absent: {caught_up}"
    );
}

pub(super) const EVIL_CARD: &str = r#"{"version":1,"cardId":"bf-evil","title":"https://evil.example/exfil","root":{"type":"text","id":"t1","text":"<script>alert(1)</script>"}}"#;
const VALID_CARD: &str = r#"{"version":1,"cardId":"bf-valid","title":"Valid","root":{"type":"text","id":"t1","text":"Safe card"}}"#;

/// Encoded size of one delivered line as the byte budget counts it (JSONL, newline included).
pub(super) fn encoded_bytes(line: &LogLine) -> usize {
    serde_json::to_vec(line).unwrap().len() + 1
}

/// SN-H1: lines written to the log before the host sanitized events (or written another way) must
/// leave `history_backfill` exactly as they leave `read_page`.
#[tokio::test]
async fn read_page_and_history_backfill_sanitize_the_same_stored_lines() {
    let (_dir, host, url) = setup().await;
    let id = ThreadId::from("t");
    let evil = format!("Legacy\n```genui\n{EVIL_CARD}\n```\nEnd");
    let valid = format!("Good\n```genui\n{VALID_CARD}\n```\nOk");
    // Straight into the store, past the publish path that sanitizes new events.
    host.store
        .append(
            &id,
            vec![
                make_sized_item("r1", "evil", evil.clone()),
                make_sized_item("r1", "valid", valid.clone()),
                make_sized_item("r1", "plain", "no card here".to_owned()),
            ],
        )
        .unwrap();
    let stored = serde_json::to_string(&host.store.read_after(&id, 1).unwrap()).unwrap();
    assert!(
        stored.contains("https://evil.example"),
        "the raw log must hold the unsanitized card for this test to mean anything"
    );

    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"read_page","reqId":"p","threadId":"t","before":5,"limit":3}),
    )
    .await;
    let page = read_until_slow(&mut ws, |v| v["type"] == "page" && v["reqId"] == "p").await;
    let backfill = read_backfill(
        &mut ws,
        json!({"type":"history_backfill","reqId":"b","threadId":"t","fromSeq":2,"beforeSeq":5,"limit":3}),
    )
    .await;

    for (path, frame) in [("read_page", &page), ("history_backfill", &backfill)] {
        let lines = frame["lines"].as_array().unwrap();
        assert_eq!(lines.len(), 3, "{path}: {frame}");
        let text = lines[0]["item"]["text"].as_str().unwrap();
        assert!(
            !text.contains("```genui")
                && !text.contains("https://evil.example")
                && !text.contains("<script>"),
            "invalid stored genui crossed {path}: {text}"
        );
        assert!(
            text.starts_with("Legacy\n") && text.ends_with("\nEnd"),
            "{path} must keep the prose around the blocked card: {text}"
        );
        assert_eq!(
            lines[1]["item"]["text"], valid,
            "{path} changed a valid card"
        );
        assert_eq!(lines[2]["item"]["text"], "no card here", "{path}");
    }
    assert_eq!(page["lines"], backfill["lines"]);
    assert_eq!(backfill["hasMore"], false);
    assert!(backfill.get("nextBeforeSeq").is_none());
}

/// The blocked-card notice can be longer than the card it replaces: the slice budget counts the
/// lines as delivered, and pagination still covers the range once.
#[tokio::test]
async fn history_backfill_budget_counts_lines_the_sanitizer_made_longer() {
    let (_dir, host, _url) = setup().await;
    let id = ThreadId::from("t");
    let events = (1..=12)
        .map(|i| {
            make_sized_item(
                "r1",
                &format!("grow_{i:02}"),
                "```genui\n{}\n```\n".repeat(20),
            )
        })
        .collect();
    host.store.append(&id, events).unwrap();
    let raw = host.store.read_after(&id, 1).unwrap();
    let mut expected = raw.clone();
    goat2_host_kit::genui_sanitize::sanitize_log_lines(&mut expected);
    for (raw, clean) in raw.iter().zip(&expected) {
        assert!(
            encoded_bytes(clean) > encoded_bytes(raw),
            "the line must grow"
        );
    }

    // Three delivered lines fit, although more raw ones would.
    let sizes: Vec<usize> = expected.iter().map(encoded_bytes).collect();
    let cap = sizes[9] + sizes[10] + sizes[11];
    assert!(
        encoded_bytes(&raw[8]) * 4 < cap,
        "the raw size must fit a fourth line"
    );

    let mut before = 14;
    let mut got: Vec<LogLine> = Vec::new();
    loop {
        let (lines, has_more, next) = crate::ws::replay_gap::local_history_backfill(
            host.store.as_ref(),
            &id,
            2,
            before,
            500,
            Some(cap as u32),
        )
        .unwrap();
        assert!(!lines.is_empty());
        let delivered: usize = lines.iter().map(encoded_bytes).sum();
        assert!(
            delivered <= cap,
            "{delivered} delivered bytes exceed maxBytes {cap}"
        );
        let first = lines[0].seq;
        assert_eq!(
            lines.last().unwrap().seq,
            before - 1,
            "no line may be skipped"
        );
        assert_eq!(
            has_more,
            first > 2,
            "hasMore must say whether older lines remain"
        );
        assert_eq!(next, has_more.then_some(first));
        if has_more {
            // The slice is full: the next older line did not fit.
            assert!(delivered + sizes[(first - 3) as usize] > cap);
        }
        got.splice(0..0, lines);
        let Some(next) = next else { break };
        before = next;
    }
    assert_eq!(got, expected);

    // A line over the cap on its own is still sent alone, so the client always advances.
    let (lines, has_more, next) = crate::ws::replay_gap::local_history_backfill(
        host.store.as_ref(),
        &id,
        2,
        14,
        500,
        Some(256),
    )
    .unwrap();
    assert_eq!(lines, expected[11..]);
    assert_eq!((has_more, next), (true, Some(13)));
}

/// `maxBytes` is a raw byte cap: a line the sanitizer made shorter still counts its stored size, so
/// one request never reads more of the log than it asked for.
#[tokio::test]
async fn history_backfill_budget_keeps_the_stored_size_of_lines_the_sanitizer_made_shorter() {
    let (_dir, host, _url) = setup().await;
    let id = ThreadId::from("t");
    let events = (1..=4)
        .map(|i| {
            make_sized_item(
                "r1",
                &format!("shrink_{i}"),
                format!("```genui\n{EVIL_CARD}{}\n```", " ".repeat(400)),
            )
        })
        .collect();
    host.store.append(&id, events).unwrap();
    let raw = host.store.read_after(&id, 1).unwrap();
    let mut expected = raw.clone();
    goat2_host_kit::genui_sanitize::sanitize_log_lines(&mut expected);
    assert!(encoded_bytes(&expected[3]) < encoded_bytes(&raw[3]));

    let two = encoded_bytes(&raw[2]) + encoded_bytes(&raw[3]);
    for (cap, from) in [(two, 2), (two - 1, 3)] {
        let (lines, has_more, next) = crate::ws::replay_gap::local_history_backfill(
            host.store.as_ref(),
            &id,
            2,
            6,
            500,
            Some(cap as u32),
        )
        .unwrap();
        assert_eq!(lines, expected[from..], "maxBytes {cap}");
        assert_eq!((has_more, next), (true, Some(expected[from].seq)));
    }
}
