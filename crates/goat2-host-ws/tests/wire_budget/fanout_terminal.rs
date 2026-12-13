//! B5 Fanout & Terminal (#22-25): 47 child threads on the cards feed, and a terminal's attach and
//! typing through the real terminal service (herdr-core is the crate's fake core, unix only).

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::ThreadId;
use goat2_host_store::ThreadStore;
use serde_json::json;

use crate::boot_shell::{burst_integrity, cards_of};
use crate::data;
use crate::gate::{self, Row};
use crate::host::{self, BudgetHost, Frame, bytes, canonical, send, texts, until, wire_bytes};

fn row(
    id: u32,
    name: &'static str,
    path: &'static str,
    frames: &[Frame],
    up: usize,
    integrity: Result<String, String>,
) -> Row {
    Row {
        id,
        name,
        bucket: "B5",
        ring: "B",
        wire: wire_bytes(frames) + up,
        decoded: bytes(frames) + up,
        frames: frames.len(),
        projected: gate::projected_ws(&texts(frames)) + up,
        integrity,
        path,
    }
}

/// Reads card frames until every thread in `last` reached its final cardSeq.
async fn until_cards(ws: &mut host::Socket, last: &BTreeMap<String, u64>) -> Vec<Frame> {
    let mut seen: BTreeMap<String, u64> = BTreeMap::new();
    until(ws, |v| {
        if v["type"] == "card_changed" {
            seen.insert(
                v["card"]["id"].as_str().unwrap_or_default().to_owned(),
                v["card"]["cardSeq"].as_u64().unwrap_or(0),
            );
        }
        last.iter().all(|(id, seq)| seen.get(id) == Some(seq))
    })
    .await
}

fn cards_match(frames: &[Frame], host: &BudgetHost, ids: &[ThreadId]) -> bool {
    let got = cards_of(frames);
    ids.iter().all(|id| {
        got.get(id.as_str())
            .is_some_and(|c| Some(canonical(c)) == host.store.card(id).as_ref().map(canonical))
    })
}

pub async fn fanout(rows: &mut Vec<Row>) {
    let (_dir, store) = host::store();
    let host = Arc::new(BudgetHost::new(store));
    let parent = ThreadId::from("thr_fanout_parent");
    host.store
        .create(
            &parent,
            data::created("Review the 47 open pull requests", None),
        )
        .expect("create");
    let (url, server) = host::serve(host.clone(), host::options()).await;
    let mut ws = host::connect_zstd(&url).await;
    send(
        &mut ws,
        json!({"type": "subscribe_cards", "subId": "cards", "after": null, "includeRemote": true}),
    )
    .await;
    until(&mut ws, |v| v["type"] == "cards_caught_up").await;

    // #22: the parent spawns 47 children; each new card reaches the client.
    let children: Vec<ThreadId> = (0..47)
        .map(|i| ThreadId::from(format!("thr_fanout_child_{i:02}")))
        .collect();
    let mut last = BTreeMap::new();
    let mut published = std::collections::BTreeSet::new();
    for (i, child) in children.iter().enumerate() {
        let appended = host
            .store
            .create(
                child,
                data::created(
                    &format!("Review pull request #{}", 5400 + i),
                    Some(parent.as_str()),
                ),
            )
            .expect("create child");
        let _ = host
            .cards
            .send(goat2_host_ports::api::CardUpdate::Changed(Arc::new(
                appended.card.clone(),
            )));
        last.insert(child.to_string(), appended.card.card_seq);
        published.insert((child.to_string(), appended.card.card_seq));
    }
    let spawn = until_cards(&mut ws, &last).await;
    let integrity = burst_integrity(
        &spawn,
        &published,
        47,
        cards_match(&spawn, &host, &children),
    );
    rows.push(row(
        22,
        "fanout-47-spawn",
        "47 child threads created under one parent: their cards on the cards feed",
        &spawn,
        0,
        integrity,
    ));

    // #23: each child reports progress every 5 s for 60 s (12 card versions each).
    let mut published = std::collections::BTreeSet::new();
    for step in 0..12 {
        for child in &children {
            let run = "run_0001";
            let events = if step == 0 {
                vec![
                    data::input(1, "Review this pull request and report P0/P1 findings."),
                    data::run_started(run, "in_0001"),
                ]
            } else {
                vec![data::item(
                    child.as_str(),
                    run,
                    &format!("{run}_p{step:02}"),
                    json!({"type": "assistant_message", "messageId": format!("{run}_p{step:02}"), "streaming": false, "text": format!("Reviewed {step} of 12 files; no P0 so far.")}),
                )]
            };
            let appended = host.append_and_publish(child, events);
            last.insert(child.to_string(), appended.card.card_seq);
            published.insert((child.to_string(), appended.card.card_seq));
        }
    }
    let progress = until_cards(&mut ws, &last).await;
    let integrity = burst_integrity(
        &progress,
        &published,
        564,
        cards_match(&progress, &host, &children),
    );
    rows.push(row(
        23,
        "fanout-47-progress-60s",
        "564 live card versions (47 children, one every 5 s for 60 s), web client without set_push",
        &progress,
        0,
        integrity,
    ));
    server.abort();
}

#[cfg(unix)]
pub async fn terminal(rows: &mut Vec<Row>) {
    use goat2_host_terminal::fake_core::FakeCore;
    use goat2_host_terminal::history::{DEFAULT_HISTORY_BYTE_LIMIT, DEFAULT_HISTORY_LINE_LIMIT};

    let core = FakeCore::start(Vec::new()).await;
    let (dir, store) = host::store();
    let mut budget_host = BudgetHost::new(store);
    budget_host.terminals = Some(Arc::new(goat2_host_ports::terminal::TerminalService::new(
        goat2_host_ports::terminal::TerminalConfig {
            data_dir: dir.path().join("data"),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: DEFAULT_HISTORY_LINE_LIMIT,
            history_bytes: DEFAULT_HISTORY_BYTE_LIMIT,
        },
    )));
    let host = Arc::new(budget_host);
    host.store
        .create(
            &ThreadId::from("term"),
            data::created("Run the test suite", None),
        )
        .expect("create");
    let (url, server) = host::serve(host.clone(), host::options()).await;
    let mut ws = host::connect_zstd(&url).await;
    send(&mut ws, json!({"type": "terminal_open", "reqId": "open", "clientRequestId": "open-1", "threadId": "term", "cwd": "/tmp", "cols": 120, "rows": 30})).await;
    let opened = until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "open"
    })
    .await;
    let terminal = opened.last().unwrap().value["value"]["terminal"]["terminalId"]
        .as_str()
        .expect("terminal id")
        .to_owned();
    send(&mut ws, json!({"type": "subscribe_terminal", "subId": "term", "terminalId": terminal, "cols": 120, "rows": 30})).await;
    until(&mut ws, |v| v["type"] == "terminal_output").await;

    // 28 000 lines of output reach the attached terminal (100 lines per write, as a PTY reads).
    let lines: Vec<String> = (1..=28_000)
        .map(|n| {
            format!(
                "{n:05} | test suite::case_{n:05} ... ok (0.0{} s)\r\n",
                n % 10
            )
        })
        .collect();
    for chunk in lines.chunks(100) {
        core.emit(&terminal, chunk.concat().as_bytes());
    }
    let mut shown = String::new();
    until(&mut ws, |v| {
        shown.push_str(v["data"].as_str().unwrap_or_default());
        shown.ends_with(lines.last().unwrap())
    })
    .await;

    // #24: a second client attaches and gets the kept scrollback.
    let mut attach = host::connect_zstd(&url).await;
    send(&mut attach, json!({"type": "subscribe_terminal", "subId": "attach", "terminalId": terminal, "cols": 120, "rows": 30})).await;
    let mut replayed = String::new();
    let frames = until(&mut attach, |v| {
        replayed.push_str(v["data"].as_str().unwrap_or_default());
        replayed.ends_with(lines.last().unwrap())
    })
    .await;
    let kept = lines[lines.len() - DEFAULT_HISTORY_LINE_LIMIT..].concat();
    let integrity = gate::same_sha(
        &format!("replay == the last {DEFAULT_HISTORY_LINE_LIMIT} lines"),
        replayed.as_bytes(),
        kept.as_bytes(),
    );
    rows.push(row(24, "terminal-attach-28k-scrollback", "subscribe_terminal after 28 000 lines: the history keeps 5 000 lines / 8 MiB, replayed in 64 KiB terminal_output frames", &frames, 0, integrity));

    // #25: 100 keystrokes, each waiting for its echo (one round trip per key whatever the RTT).
    let keys: Vec<String> = (0..100)
        .map(|n| ((b'a' + (n % 26) as u8) as char).to_string())
        .collect();
    let (mut echoes, mut up) = (Vec::new(), 0);
    for key in &keys {
        up += send(
            &mut ws,
            json!({"type": "terminal_input", "terminalId": terminal, "data": key}),
        )
        .await;
        echoes.extend(until(&mut ws, |v| v["type"] == "terminal_output").await);
    }
    let echoed: Vec<serde_json::Value> = echoes.iter().map(|f| f.value["data"].clone()).collect();
    let want: Vec<serde_json::Value> = keys.iter().map(|k| json!(format!("echo:{k}"))).collect();
    let integrity = gate::lossless(
        echoed == want,
        "100 keys echoed in order (the fake core echoes \"echo:<key>\")",
        || format!("{} echoes differ", echoed.len()),
    );
    rows.push(row(25, "terminal-typing-100-keys-rtt150", "100 terminal_input frames up and their 100 echo frames down (bytes do not depend on the RTT)", &echoes, up, integrity));
    server.abort();
}
