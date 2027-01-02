//! P14-3 (#5500): `client_ws.zstd/1` before/after bytes on the folded replay and the coalesced text
//! deltas, the threshold comparison and the secret-frame bypass, kept as #5500 wrote it beside the
//! 30-scenario gate (merged from `goat2`; the helpers it used moved: the turn builder to
//! `data::tool_heavy_turn`, the table to `HttpRow`/`report`/`assert_ratio` in the crate root).

use goat2_contracts::{HostFrame, LogEvent, LogLine, ThreadCursor, ThreadId};
use goat2_host_store::{LaneAStore, ThreadStore};
use serde_json::json;

use crate::data;
use crate::{HttpRow, assert_ratio, report};

fn event_frame(id: &ThreadId, line: &LogLine) -> HostFrame {
    HostFrame::ThreadEvent {
        machine: None,
        sub_id: "s".into(),
        thread_id: id.clone(),
        line: Box::new(line.clone()),
    }
}

fn caught_up(
    id: &ThreadId,
    cursor: ThreadCursor,
    folded: Vec<goat2_contracts::FoldedTurnDigest>,
) -> HostFrame {
    HostFrame::ThreadCaughtUp {
        machine: None,
        sub_id: "s".into(),
        thread_id: id.clone(),
        cursor,
        inherited_history: None,
        native_agents: Vec::new(),
        native_agents_truncated: 0,
        native_agents_from: None,
        last_settled_turn_id: None,
        replay_rule: 2,
        card: None,
        fold: None,
        folded_turns: folded,
        replay_gap: None,
        event_log_id: None,
    }
}

/// P14-3: `client_ws.zstd/1` wire-budget proof comparing BEFORE (uncompressed WS JSON) vs AFTER
/// (per-frame zstd with pinned 32 KiB `goat2-hostframe-v1.dict`, including the 8-byte `Z1` header),
/// plus threshold comparison (`64 B` shipped vs `192 B` vs `512 B`) and lossless round-trip check.
#[test]
fn client_ws_zstd_budgets() {
    use goat2_host_ws::ws::client_compression::{
        self, ClientWsZstdMode, MIN_COMPRESS_BYTES_DICT, decode_binary_envelope,
        encode_outbound_with_threshold,
    };

    fn wire_len_and_roundtrip(
        frames: &[String],
        mode: ClientWsZstdMode,
        threshold: usize,
    ) -> usize {
        let mut total = 0usize;
        for text in frames {
            match encode_outbound_with_threshold(text, mode, threshold) {
                Some(packed) => {
                    assert!(packed.len() < text.len());
                    let decoded = decode_binary_envelope(
                        &packed,
                        mode,
                        goat2_contracts::limits::HOST_FRAME_MAX_BYTES,
                    )
                    .expect("compressed client_ws frame must round-trip losslessly");
                    assert_eq!(decoded, *text);
                    total += packed.len();
                }
                None => total += text.len(),
            }
        }
        total
    }

    // 1. 10-turn tool-heavy folded replay frames (exact same scenario as thread_replay_budgets).
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let id = ThreadId::from("wire");
    let created: LogLine = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/log_line/thread_created.json"
    ))
    .unwrap();
    let LogEvent::ThreadCreated(created) = created.event else {
        unreachable!()
    };
    store.create(&id, *created).unwrap();
    for n in 1..=10 {
        store.append(&id, data::tool_heavy_turn("wire", n)).unwrap();
    }
    let last = store.last_seq(&id).unwrap();
    let (lines, _, _) = store.read_page_sized(&id, last + 1, 500).unwrap();
    let cursor = ThreadCursor {
        epoch: store.thread_epoch(&id).unwrap(),
        seq: last,
    };
    let (kept, digests) = goat2_host_ws::ws::fold_settled_turns(lines);
    let mut folded_frames: Vec<String> = kept
        .iter()
        .map(|(l, _)| serde_json::to_string(&event_frame(&id, l)).unwrap())
        .collect();
    folded_frames
        .push(serde_json::to_string(&caught_up(&id, cursor.clone(), digests.clone())).unwrap());
    let folded_before: usize = folded_frames.iter().map(String::len).sum();
    let folded_dict_64 = wire_len_and_roundtrip(
        &folded_frames,
        ClientWsZstdMode::Dict,
        MIN_COMPRESS_BYTES_DICT,
    );
    let folded_dict_192 = wire_len_and_roundtrip(&folded_frames, ClientWsZstdMode::Dict, 192);
    let folded_dict_512 = wire_len_and_roundtrip(&folded_frames, ClientWsZstdMode::Dict, 512);

    // Production replay path (`ws/replay.rs:712`, `accept_batches = true`) batches lines into
    // `HostFrame::ThreadEventBatch` chunks bounded by `REPLAY_BATCH_MAX_EVENTS` / `REPLAY_BATCH_MAX_BYTES`.
    let mut batched_frames: Vec<String> = Vec::new();
    let mut chunk: Vec<LogLine> = Vec::new();
    let mut chunk_bytes = 0usize;
    for (line, line_bytes) in &kept {
        if !chunk.is_empty()
            && (chunk.len() >= goat2_contracts::limits::REPLAY_BATCH_MAX_EVENTS
                || chunk_bytes + *line_bytes > goat2_contracts::limits::REPLAY_BATCH_MAX_BYTES)
        {
            batched_frames.push(
                serde_json::to_string(&HostFrame::ThreadEventBatch {
                    machine: None,
                    sub_id: "s".into(),
                    thread_id: id.clone(),
                    lines: std::mem::take(&mut chunk),
                })
                .unwrap(),
            );
            chunk_bytes = 0;
        }
        chunk_bytes += *line_bytes;
        chunk.push(line.clone());
    }
    if !chunk.is_empty() {
        batched_frames.push(
            serde_json::to_string(&HostFrame::ThreadEventBatch {
                machine: None,
                sub_id: "s".into(),
                thread_id: id.clone(),
                lines: chunk,
            })
            .unwrap(),
        );
    }
    batched_frames.push(serde_json::to_string(&caught_up(&id, cursor, digests)).unwrap());
    let batched_before: usize = batched_frames.iter().map(String::len).sum();
    let batched_dict = wire_len_and_roundtrip(
        &batched_frames,
        ClientWsZstdMode::Dict,
        MIN_COMPRESS_BYTES_DICT,
    );

    // 2. 600 x 5B coalesced live text_append deltas (exact same scenario as live_text_delta_budget).
    let options = goat2_host_ws::ws::WsOptions::default();
    let every_ms = options.coalesce.as_millis() as u64;
    let delta_frame = |offset: u64, text: String| {
        serde_json::to_string(&HostFrame::TextAppend {
            machine: None,
            sub_id: "s".into(),
            thread_id: id.clone(),
            item_id: "item_answer".into(),
            offset,
            stream_kind: None,
            text,
            replace: false,
        })
        .unwrap()
    };
    let deltas: Vec<(u64, String)> = (0..600u64)
        .map(|n| (n * 10, format!("w{:03} ", n % 1000)))
        .collect();
    let mut delta_frames = Vec::new();
    let (mut offset, mut pending, mut window_end) = (0u64, String::new(), None::<u64>);
    for (at, text) in &deltas {
        if window_end.is_some_and(|end| *at >= end) || pending.len() >= options.coalesce_bytes {
            delta_frames.push(delta_frame(offset, std::mem::take(&mut pending)));
            offset = deltas
                .iter()
                .take_while(|(t, _)| t < at)
                .map(|(_, s)| s.encode_utf16().count() as u64)
                .sum();
            window_end = None;
        }
        window_end.get_or_insert(at + every_ms);
        pending.push_str(text);
    }
    delta_frames.push(delta_frame(offset, pending));
    let deltas_before: usize = delta_frames.iter().map(String::len).sum();
    let deltas_dict_64 = wire_len_and_roundtrip(
        &delta_frames,
        ClientWsZstdMode::Dict,
        MIN_COMPRESS_BYTES_DICT,
    );
    let deltas_dict_192 = wire_len_and_roundtrip(&delta_frames, ClientWsZstdMode::Dict, 192);
    let deltas_dict_512 = wire_len_and_roundtrip(&delta_frames, ClientWsZstdMode::Dict, 512);

    // 3. Secret-frame bypass proof: sensitive 4 KiB frame stays 100% uncompressed.
    let secret_frame = json!({
        "type": "secret_reveal",
        "reqId": "sec_1",
        "value": "sensitive-token-payload-".repeat(200),
    })
    .to_string();
    assert!(client_compression::encode_outbound(&secret_frame, ClientWsZstdMode::Dict).is_none());
    let secret_after = secret_frame.len();

    let rows = [
        HttpRow {
            scenario: "thread-10-turn-folded-batched-client-ws-zstd-dict",
            bytes: batched_dict,
            baseline: batched_before,
        },
        HttpRow {
            scenario: "thread-10-turn-folded-per-event-client-ws-zstd-dict-64B",
            bytes: folded_dict_64,
            baseline: folded_before,
        },
        HttpRow {
            scenario: "thread-10-turn-folded-per-event-client-ws-zstd-dict-192B",
            bytes: folded_dict_192,
            baseline: folded_before,
        },
        HttpRow {
            scenario: "thread-10-turn-folded-per-event-client-ws-zstd-dict-512B",
            bytes: folded_dict_512,
            baseline: folded_before,
        },
        HttpRow {
            scenario: "live-text-delta-coalesced-client-ws-zstd-dict-64B",
            bytes: deltas_dict_64,
            baseline: deltas_before,
        },
        HttpRow {
            scenario: "live-text-delta-coalesced-client-ws-zstd-dict-192B",
            bytes: deltas_dict_192,
            baseline: deltas_before,
        },
        HttpRow {
            scenario: "live-text-delta-coalesced-client-ws-zstd-dict-512B",
            bytes: deltas_dict_512,
            baseline: deltas_before,
        },
        HttpRow {
            scenario: "secret-reveal-never-compressed",
            bytes: secret_after,
            baseline: secret_frame.len(),
        },
    ];
    report(&rows);

    // Real production replay (ThreadEventBatch) + out-of-sample 32 KiB dict hits <= 12,000 B.
    assert!(
        batched_dict <= 12_000,
        "10-turn folded batched replay under client_ws.zstd/1 must be <= 12,000 B (got {batched_dict} B from {batched_before} B)"
    );
    // Per-event replay (without batching) still cuts > 65% wire bytes vs uncompressed.
    assert!(
        folded_dict_64 <= 22_000,
        "10-turn folded per-event replay under client_ws.zstd/1 must be <= 22,000 B (got {folded_dict_64} B from {folded_before} B)"
    );
    // Out-of-sample 32 KiB dict cuts ~114 B coalesced text_append deltas by > 45% (vs 0% at 192 B / 512 B).
    assert!(
        deltas_dict_64 <= 12_500,
        "600x5B coalesced text_append under out-of-sample client_ws.zstd/1 must be <= 12,500 B (got {deltas_dict_64} B from {deltas_before} B)"
    );
    assert_eq!(deltas_dict_192, deltas_before);
    assert_eq!(deltas_dict_512, deltas_before);
    // Floor guards so dropped content fails loudly.
    assert_ratio(&rows[0], 0.02, 0.22);
    assert_ratio(&rows[1], 0.15, 0.38);
    assert_ratio(&rows[4], 0.35, 0.60);
    assert_ratio(&rows[7], 1.0, 1.0);
}
