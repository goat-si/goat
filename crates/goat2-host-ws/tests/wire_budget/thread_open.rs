//! B3 Thread Open (#11-16) over the real router and replay, #12 in process, and #26 (the folded
//! open through the peer stream codec).

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::{HostFrame, LogEvent, LogLine, ThreadCursor, ThreadId};
use goat2_host_store::ThreadStore;
use goat2_host_ws::ws;
use serde_json::{Value, json};

use crate::data;
use crate::gate::{self, Row, lossless};
use crate::host::{self, BudgetHost, Frame, bytes, send, texts, until, wire_bytes};

/// The subscribe frame the current client sends (packages/goat2-client commandDispatch.ts).
fn client_subscribe(thread: &str, after: Option<Value>) -> Value {
    json!({"type": "subscribe_thread", "subId": "thread", "threadId": thread, "after": after,
        "includeInherited": true, "acceptBatches": true, "foldSettledTurns": true})
}

/// Log lines a replay carried, by seq (`thread_event` and `thread_event_batch`).
fn lines_of(frames: &[Frame]) -> BTreeMap<u64, LogLine> {
    let mut out = BTreeMap::new();
    for f in frames {
        let lines: Vec<Value> = match f.value["type"].as_str() {
            Some("thread_event") => vec![f.value["line"].clone()],
            Some("thread_event_batch") => f.value["lines"].as_array().cloned().unwrap_or_default(),
            Some("page") => f.value["lines"].as_array().cloned().unwrap_or_default(),
            _ => continue,
        };
        for line in lines {
            let line: LogLine = serde_json::from_value(line).expect("log line");
            out.insert(line.seq, line);
        }
    }
    out
}

/// Whether the lines came in strictly increasing seq across all frames (no repeat, no reordering).
fn in_order(frames: &[Frame]) -> bool {
    let mut last = 0;
    frames.iter().all(|f| {
        let lines: Vec<Value> = match f.value["type"].as_str() {
            Some("thread_event") => vec![f.value["line"].clone()],
            Some("thread_event_batch" | "page") => {
                f.value["lines"].as_array().cloned().unwrap_or_default()
            }
            _ => Vec::new(),
        };
        lines.iter().all(|l| {
            let seq = l["seq"].as_u64().unwrap_or(0);
            let ok = seq > last;
            last = seq;
            ok
        })
    })
}

/// The store's lines from `from` (inclusive) to the end.
fn store_from(store: &dyn ThreadStore, id: &ThreadId, from: u64) -> Vec<LogLine> {
    store
        .read_after(id, from.saturating_sub(1))
        .expect("read_after")
}

/// The replayed lines, plus `read_page` over each folded digest, rebuild the store's log from the
/// first replayed line to the end exactly.
fn rebuild_integrity(
    frames: &[Frame],
    store: &dyn ThreadStore,
    id: &ThreadId,
    first_seq: Option<u64>,
) -> (Result<String, String>, Vec<Value>) {
    let caught_up = frames
        .iter()
        .rev()
        .find(|f| f.value["type"] == "thread_caught_up")
        .expect("thread_caught_up");
    let digests = caught_up.value["foldedTurns"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut rebuilt = lines_of(frames);
    let Some(first) = rebuilt.keys().next().copied() else {
        return (Err("no lines replayed".into()), digests);
    };
    for d in &digests {
        let (from, to) = (d["fromSeq"].as_u64().unwrap(), d["toSeq"].as_u64().unwrap());
        let (page, _) = store
            .read_page(id, to + 1, (to + 1 - from) as usize)
            .expect("read_page");
        rebuilt.extend(page.into_iter().map(|l| (l.seq, l)));
    }
    let original = store_from(store, id, first);
    let got: Vec<LogLine> = rebuilt.into_values().collect();
    let cursor_ok = caught_up.value["cursor"]["seq"].as_u64() == store.last_seq(id);
    let ordered = in_order(frames);
    let starts = first_seq.is_none_or(|want| first == want);
    let ok = got == original && cursor_ok && ordered && starts;
    let n = original.len();
    (
        lossless(
            ok,
            &format!(
                "{n} lines from seq {first} ({} folded turns expanded by read_page)",
                digests.len()
            ),
            || {
                format!(
                    "rebuilt {} lines, store has {n} from seq {first} (expected start {first_seq:?}); cursor at the end: {cursor_ok}; in seq order once each: {ordered}",
                    got.len()
                )
            },
        ),
        digests,
    )
}

fn row(
    id: u32,
    name: &'static str,
    ring: &'static str,
    path: &'static str,
    frames: &[Frame],
    integrity: Result<String, String>,
) -> Row {
    Row {
        id,
        name,
        bucket: if id == 26 { "B6" } else { "B3" },
        ring,
        wire: wire_bytes(frames),
        decoded: bytes(frames),
        frames: frames.len(),
        projected: gate::projected_ws(&texts(frames)),
        integrity,
        path,
    }
}

pub async fn rows(rows: &mut Vec<Row>) {
    let (_dir, store) = host::store();
    let host = Arc::new(BudgetHost::new(store));
    let id = ThreadId::from("wire");
    host.store
        .create(
            &id,
            data::created("Make the replay cheaper for phones", None),
        )
        .expect("create");
    for n in 1..=10 {
        host.store
            .append(&id, data::tool_heavy_turn("wire", n))
            .expect("append");
    }
    let (url, server) = host::serve(host.clone(), host::options()).await;
    let caught_up = |v: &Value| v["type"] == "thread_caught_up";

    // #13: an older client: no folding, one frame per line.
    let mut ws = host::connect(&url).await;
    send(&mut ws, host::subscribe_thread("wire", None, None)).await;
    let legacy = until(&mut ws, caught_up).await;
    let (integrity, _) = rebuild_integrity(&legacy, host.store.as_ref(), &id, Some(1));
    rows.push(row(
        13,
        "thread-unfolded-legacy-client",
        "B",
        "fresh subscribe_thread without foldSettledTurns or acceptBatches (older client)",
        &legacy,
        integrity,
    ));

    // #11: the current client's cold open (folded, batched, client_ws.zstd/1).
    let mut ws = host::connect_zstd(&url).await;
    send(&mut ws, client_subscribe("wire", None)).await;
    let folded = until(&mut ws, caught_up).await;
    let (integrity, digests) = rebuild_integrity(&folded, host.store.as_ref(), &id, Some(1));
    let integrity = integrity.and_then(|ok| {
        if digests.len() == 9 {
            Ok(ok)
        } else {
            Err(format!("{} folded turns, expected 9", digests.len()))
        }
    });
    rows.push(row(
        11,
        "thread-folded-cold-open",
        "B",
        "fresh subscribe_thread as the client sends it (fold, batches, inherited)",
        &folded,
        integrity,
    ));

    // #14: the client expands the oldest folded turn with read_page (nothing to expand when folding
    // broke: a failed row, so the report still lists every scenario).
    let (page, integrity) = match digests.first() {
        Some(d) => {
            let (from, to) = (
                d["fromSeq"].as_u64().unwrap_or(0),
                d["toSeq"].as_u64().unwrap_or(0),
            );
            send(&mut ws, json!({"type": "read_page", "reqId": "expand", "threadId": "wire", "before": to + 1, "limit": to + 1 - from})).await;
            let page = until(&mut ws, |v| v["type"] == "page" && v["reqId"] == "expand").await;
            let got: Vec<LogLine> = lines_of(&page).into_values().collect();
            let (want, _) = host
                .store
                .read_page(&id, to + 1, (to + 1 - from) as usize)
                .expect("read_page");
            let integrity = lossless(
                got == want && got.len() as u64 == to + 1 - from && in_order(&page),
                &format!("{} lines of the folded turn", got.len()),
                || "the page differs from the store".into(),
            );
            (page, integrity)
        }
        None => (
            Vec::new(),
            Err("the cold open folded no turn to expand".to_owned()),
        ),
    };
    rows.push(row(
        14,
        "folded-turn-expand",
        "B",
        "read_page over the oldest folded turn's digest range",
        &page,
        integrity,
    ));

    // #26: the same folded open as the owner sends it on the peer thread stream (peer_ws.zstd/1).
    let mut wire = 0;
    let mut decoded = 0;
    let mut roundtrip = true;
    for text in texts(&folded) {
        decoded += text.len();
        match ws::peer::compression::encode(&text) {
            Some(packed) => {
                wire += packed.len();
                roundtrip &= ws::peer::compression::decode(&packed).as_deref() == Ok(text.as_str());
            }
            None => wire += text.len(),
        }
    }
    let (rebuilt, _) = rebuild_integrity(&folded, host.store.as_ref(), &id, Some(1));
    rows.push(Row {
        id: 26,
        name: "pen2-remote-thread-folded-open",
        bucket: "B6",
        ring: "C",
        wire,
        decoded,
        frames: folded.len(),
        projected: wire,
        integrity: rebuilt.and_then(|ok| if roundtrip { Ok(format!("{ok}; every peer frame decodes to its text")) } else { Err("a peer frame did not decode to its text".into()) }),
        path: "#11's frames through the peer thread stream codec (peer_ws.zstd/1 encode per frame; not a live Pen link)",
    });

    // #15: back after 30 s away: the client resumes from its cursor while a turn moved on.
    let cursor = folded.last().unwrap().value["cursor"].clone();
    let event_log_id = folded.last().unwrap().value.get("eventLogId").cloned();
    drop(ws);
    let run = "run_11";
    let mut away = vec![
        data::input(11, "Turn 11: now make the resume cheaper too."),
        data::run_started(run, "in_0011"),
    ];
    for step in 0..6 {
        away.push(data::item("wire", run, &format!("{run}_r{step}"), json!({"type": "reasoning", "streaming": false, "text": "Checking which lines a resumed client already holds. ".repeat(2)})));
        away.push(data::item("wire", run, &format!("{run}_c{step}"), json!({"type": "command_execution", "input": format!("rg -n 'after' crates/goat2-host-ws/src/ws/replay.rs --step {step}"), "exitCode": 0})));
    }
    host.store.append(&id, away).expect("append");
    let mut ws = host::connect_zstd(&url).await;
    let mut resume_sub = client_subscribe("wire", Some(cursor.clone()));
    if let Some(id) = event_log_id {
        resume_sub["eventLogId"] = id;
    }
    send(&mut ws, resume_sub).await;
    let resumed = until(&mut ws, caught_up).await;
    let got: Vec<LogLine> = lines_of(&resumed).into_values().collect();
    let want = host
        .store
        .read_after(&id, cursor["seq"].as_u64().unwrap())
        .expect("read_after");
    let integrity = lossless(
        got == want && !want.is_empty() && in_order(&resumed),
        &format!("the {} lines after the cursor", want.len()),
        || {
            format!(
                "{} lines resumed, {} after the cursor",
                got.len(),
                want.len()
            )
        },
    );
    rows.push(row(15, "thread-resume-cursor-30s", "B", "subscribe_thread from the cursor after 30 s away (14 new lines, a cursor resume never folds)", &resumed, integrity));
    server.abort();

    // #16: a 500-turn thread opened fresh by the current client.
    let (_long_dir, long_store) = host::store();
    let long_host = Arc::new(BudgetHost::new(long_store));
    let long = ThreadId::from("long");
    long_host
        .store
        .create(
            &long,
            data::created("A long-running maintenance thread", None),
        )
        .expect("create");
    for n in 1..=500 {
        long_host
            .store
            .append(&long, data::short_turn("long", n))
            .expect("append");
    }
    let (url, server) = host::serve(long_host.clone(), host::options()).await;
    let mut ws = host::connect_zstd(&url).await;
    send(&mut ws, client_subscribe("long", None)).await;
    let open = until(&mut ws, caught_up).await;
    let (integrity, _) = rebuild_integrity(&open, long_host.store.as_ref(), &long, None);
    let turns = lines_of(&open)
        .values()
        .filter(|l| matches!(l.event, LogEvent::RunStarted(_)))
        .count();
    let integrity = integrity.and_then(|ok| {
        if turns == 10 {
            Ok(format!("{ok}; the latest 10 of 500 turns"))
        } else {
            Err(format!("{turns} turns replayed, expected the latest 10"))
        }
    });
    rows.push(row(
        16,
        "long-thread-500turns-open",
        "B",
        "fresh client subscribe_thread on a 500-turn thread (the replay keeps the latest turns)",
        &open,
        integrity,
    ));
    server.abort();

    rows.push(in_process_fold());
}

fn frame_bytes(frame: &HostFrame) -> String {
    host::measured(&serde_json::to_string(frame).expect("frame"))
}

fn event_frame(id: &ThreadId, line: &LogLine) -> HostFrame {
    HostFrame::ThreadEvent {
        machine: None,
        sub_id: "s".into(),
        thread_id: id.clone(),
        line: Box::new(line.clone()),
    }
}

fn caught_up_frame(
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

/// #12 (Ring A): the public `fold_settled_turns` on the store's ten tool-heavy turns, frames
/// serialized as the WebSocket writer serializes them (Perf-R3's row, now under the four
/// assertions).
fn in_process_fold() -> Row {
    let (_dir, store) = host::store();
    let id = ThreadId::from("wire");
    store
        .create(
            &id,
            data::created("Make the replay cheaper for phones", None),
        )
        .expect("create");
    for n in 1..=10 {
        store
            .append(&id, data::tool_heavy_turn("wire", n))
            .expect("append");
    }
    let last = store.last_seq(&id).expect("last seq");
    let (lines, more, _) = store.read_page_sized(&id, last + 1, 500).expect("page");
    assert!(
        !more && lines.len() as u64 == last,
        "{} lines of {last}",
        lines.len()
    );
    let cursor = ThreadCursor {
        epoch: store.thread_epoch(&id).expect("epoch"),
        seq: last,
    };
    let (kept, digests) = ws::fold_settled_turns(lines.clone());
    let mut texts: Vec<String> = kept
        .iter()
        .map(|(l, _)| frame_bytes(&event_frame(&id, l)))
        .collect();
    texts.push(frame_bytes(&caught_up_frame(&id, cursor, digests.clone())));
    let latest = lines
        .iter()
        .rposition(|(l, _)| matches!(l.event, LogEvent::RunStarted(_)))
        .expect("a run");
    let mut rebuilt: BTreeMap<u64, LogLine> =
        kept.iter().map(|(l, _)| (l.seq, l.clone())).collect();
    for d in &digests {
        let (page, _) = store
            .read_page(&id, d.to_seq + 1, (d.to_seq + 1 - d.from_seq) as usize)
            .expect("read_page");
        rebuilt.extend(page.into_iter().map(|l| (l.seq, l)));
    }
    let original: Vec<LogLine> = lines.iter().map(|(l, _)| l.clone()).collect();
    let ok = digests.len() == 9
        && digests.iter().all(|d| d.omitted_items == 36)
        && kept.ends_with(&lines[latest..])
        && rebuilt.into_values().collect::<Vec<_>>() == original;
    let wire: usize = texts.iter().map(String::len).sum();
    Row {
        id: 12,
        name: "thread-10turn-toolheavy-folded",
        bucket: "B3",
        ring: "A",
        wire,
        decoded: wire,
        frames: texts.len(),
        projected: gate::projected_ws(&texts),
        integrity: lossless(
            ok,
            &format!(
                "{} lines: 9 digests of 36 items, latest turn whole",
                original.len()
            ),
            || "fold lost or reordered lines".into(),
        ),
        path: "ws::fold_settled_turns in process, one thread_event frame per kept line",
    }
}
