//! B1 Boot/Config (#1-5) and B2 Shell Snapshot (#6-10): what a client receives when it opens,
//! over the real router (Ring B).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use goat2_contracts::{ThreadCard, ThreadId};
use goat2_host_store::ThreadStore;
use serde_json::{Value, json};

use crate::data;
use crate::gate::{self, Row, lossless, same_sha};
use crate::host::{self, BudgetHost, Frame, bytes, canonical, send, texts, until, wire_bytes};

fn ws_row(
    id: u32,
    name: &'static str,
    bucket: &'static str,
    path: &'static str,
    frames: &[Frame],
    integrity: Result<String, String>,
) -> Row {
    Row {
        id,
        name,
        bucket,
        ring: "B",
        wire: wire_bytes(frames),
        decoded: bytes(frames),
        frames: frames.len(),
        projected: gate::projected_ws(&texts(frames)),
        integrity,
        path,
    }
}

/// The settings frame a `subscribe_settings` gets (the feed marks the watch policy supported).
fn expected_settings(mut settings: goat2_contracts::HostSettings) -> Vec<u8> {
    settings.pull_request_watch_policy_supported = true;
    canonical(&settings)
}

fn settings_of(frame: &Frame) -> Vec<u8> {
    let settings: goat2_contracts::HostSettings =
        serde_json::from_value(frame.value["settings"].clone()).expect("settings frame");
    canonical(&settings)
}

pub async fn boot(rows: &mut Vec<Row>) {
    let (_dir, store) = host::store();
    let host = Arc::new(BudgetHost::new(store));
    let config = data::settings(2);
    host.settings.send_replace(config.clone());
    host.providers.send_replace(Some(data::providers()));
    host.keybindings.send_replace(data::keybindings(12));
    let (url, server) = host::serve(host.clone(), host::options()).await;

    // #1: the cold open's settings frame.
    let mut ws = host::connect_zstd(&url).await;
    send(
        &mut ws,
        json!({"type": "subscribe_settings", "subId": "settings"}),
    )
    .await;
    let cold = until(&mut ws, |v| v["type"] == "settings").await;
    let integrity = same_sha(
        "settings",
        &settings_of(cold.last().unwrap()),
        &expected_settings(config.clone()),
    );
    rows.push(ws_row(
        1,
        "config-cold-open",
        "B1",
        "subscribe_settings: settings_feed over the real router",
        &cold,
        integrity,
    ));

    // #2: a warm reopen (the client holds the settings) gets the whole frame again (compressed via client_ws.zstd/1).
    let mut warm_ws = host::connect_zstd(&url).await;
    send(
        &mut warm_ws,
        json!({"type": "subscribe_settings", "subId": "settings"}),
    )
    .await;
    let warm = until(&mut warm_ws, |v| v["type"] == "settings").await;
    let integrity = same_sha(
        "warm settings == cold settings",
        &settings_of(warm.last().unwrap()),
        &settings_of(cold.last().unwrap()),
    );
    rows.push(ws_row(2, "config-warm-304", "B1", "second subscribe_settings on a warm reopen: the whole frame again (no WebSocket validator yet)", &warm, integrity));

    // #3: the provider catalog.
    send(
        &mut ws,
        json!({"type": "subscribe_providers", "subId": "providers"}),
    )
    .await;
    let providers = until(&mut ws, |v| v["type"] == "providers").await;
    let got: Vec<goat2_contracts::ServerProviderEntry> =
        serde_json::from_value(providers.last().unwrap().value["providers"].clone())
            .expect("providers");
    let integrity = same_sha(
        "providers",
        &canonical(&got),
        &canonical(&data::providers()),
    );
    rows.push(ws_row(
        3,
        "provider-catalog-cold",
        "B1",
        "subscribe_providers: four provider instances",
        &providers,
        integrity,
    ));

    // #4: keybindings_get answers the keybindings file, which holds only the person's overrides.
    send(
        &mut ws,
        json!({"type": "keybindings_get", "reqId": "kb", "clientRequestId": "kb-1"}),
    )
    .await;
    let keys = until(&mut ws, |v| {
        v["type"] == "command_result" && v["reqId"] == "kb"
    })
    .await;
    let got: Vec<goat2_contracts::KeybindingEntry> =
        serde_json::from_value(keys.last().unwrap().value["value"]["keybindings"].clone())
            .expect("keybindings");
    let integrity = same_sha(
        "12 overrides, no defaults",
        &canonical(&got),
        &canonical(&data::keybindings(12)),
    );
    rows.push(ws_row(
        4,
        "keybindings-overrides-only",
        "B1",
        "keybindings_get: the 12 overrides of the keybindings file and its path",
        &keys,
        integrity,
    ));

    // #5: the MCP catalog a client gets at boot is settings.mcpServers (12 configured servers).
    let catalog = data::settings(12);
    host.settings.send_replace(catalog.clone());
    let mut mcp_ws = host::connect_zstd(&url).await;
    send(
        &mut mcp_ws,
        json!({"type": "subscribe_settings", "subId": "settings"}),
    )
    .await;
    let mcp = until(&mut mcp_ws, |v| v["type"] == "settings").await;
    let integrity = same_sha(
        "settings with 12 MCP servers",
        &settings_of(mcp.last().unwrap()),
        &expected_settings(catalog),
    );
    rows.push(ws_row(5, "mcp-catalog-boot", "B1", "subscribe_settings with 12 external MCP servers (settings.mcpServers is the boot MCP catalog)", &mcp, integrity));
    server.abort();
}

/// A store as a person's sidebar sees it: `live` threads with a finished turn, `running` of them
/// mid-run, `archived` archived ones, 8 projects and 6 inbox items.
pub struct Shell {
    pub _dir: tempfile::TempDir,
    pub host: Arc<BudgetHost>,
    pub running: Vec<ThreadId>,
}

pub fn shell(live: usize, running: usize, archived: usize) -> Shell {
    let (dir, store) = host::store();
    let host = Arc::new(BudgetHost::new(store));
    let mut running_ids = Vec::new();
    for i in 0..live + archived {
        let id = ThreadId::from(format!("thr_{i:04}_sidebar"));
        host.store
            .create(
                &id,
                data::created(
                    &format!("Sidebar thread {i:04}: fix the flaky checkout"),
                    None,
                ),
            )
            .expect("create");
        let mut events = data::short_turn(id.as_str(), 1);
        if i < running {
            events.pop();
            running_ids.push(id.clone());
        }
        if i >= live {
            events.push(data::archived());
        }
        host.store.append(&id, events).expect("append");
    }
    host.projects.send_replace(data::projects(8));
    let _ = host.inbox.send_replace(Ok(Arc::new(
        goat2_host_ports::core::inbox_feed::InboxList {
            items: data::inbox(6),
            unreadable: None,
        },
    )));
    Shell {
        _dir: dir,
        host,
        running: running_ids,
    }
}

/// The client's shell open: `subscribe_cards` (includeRemote, as the client sends it),
/// `subscribe_projects` and `subscribe_inbox`, read until all three answered.
pub async fn open_shell(ws: &mut host::Socket) -> Vec<Frame> {
    send(
        ws,
        json!({"type": "subscribe_cards", "subId": "cards", "after": null, "includeRemote": true}),
    )
    .await;
    send(
        ws,
        json!({"type": "subscribe_projects", "subId": "projects"}),
    )
    .await;
    send(ws, json!({"type": "subscribe_inbox", "subId": "inbox"})).await;
    let (mut cards, mut projects, mut inbox) = (false, false, false);
    until(ws, |v| {
        cards |= v["type"] == "cards_caught_up";
        projects |= v["type"] == "projects";
        inbox |= v["type"] == "inbox";
        cards && projects && inbox
    })
    .await
}

/// Cards a burst carried, newest per thread.
pub fn cards_of(frames: &[Frame]) -> BTreeMap<String, ThreadCard> {
    let mut out = BTreeMap::new();
    for f in frames {
        let cards: Vec<Value> = match f.value["type"].as_str() {
            Some("card_changed") => vec![f.value["card"].clone()],
            Some("cards_changed") => f.value["cards"].as_array().cloned().unwrap_or_default(),
            _ => continue,
        };
        for card in cards {
            let card: ThreadCard = serde_json::from_value(card).expect("card");
            out.insert(card.id.to_string(), card);
        }
    }
    out
}

/// The (thread, cardSeq) of every `card_changed` in a burst, and how many such frames there were.
pub fn card_versions(frames: &[Frame]) -> (BTreeSet<(String, u64)>, usize) {
    let changed: Vec<&Frame> = frames
        .iter()
        .filter(|f| f.value["type"] == "card_changed")
        .collect();
    let versions = changed
        .iter()
        .map(|f| {
            (
                f.value["card"]["id"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                f.value["card"]["cardSeq"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    (versions, changed.len())
}

/// Every card version the host published arrived, once each, and the last of each thread is the
/// store's card: a burst that drops or repeats versions fails even when the newest cards match.
pub fn burst_integrity(
    frames: &[Frame],
    published: &BTreeSet<(String, u64)>,
    expected: usize,
    finals_match: bool,
) -> Result<String, String> {
    let (got, count) = card_versions(frames);
    lossless(
        &got == published && count == expected && published.len() == expected && finals_match,
        &format!("all {expected} card versions, once each, ending at the store's cards"),
        || {
            format!(
                "{} of {} published versions in {count} card frames (expected {expected}); final cards match the store: {finals_match}",
                got.intersection(published).count(),
                published.len()
            )
        },
    )
}

/// Every card the store holds came through, field for field (archived ones included).
pub fn shell_integrity(frames: &[Frame], host: &BudgetHost) -> Result<String, String> {
    let got = cards_of(frames);
    let store: BTreeMap<String, ThreadCard> =
        goat2_host_store::ThreadStore::cards_after(host.store.as_ref(), None)
            .cards
            .into_iter()
            .map(|c| (c.id.to_string(), c))
            .collect();
    let projects = frames
        .iter()
        .find(|f| f.value["type"] == "projects")
        .map(|f| f.value["projects"].clone());
    let inbox = frames
        .iter()
        .find(|f| f.value["type"] == "inbox")
        .map(|f| f.value["items"].clone());
    let projects_ok = projects.is_some_and(|p| {
        serde_json::from_value::<Vec<goat2_contracts::Project>>(p)
            .is_ok_and(|p| canonical(&p) == canonical(&data::projects(8)))
    });
    let inbox_ok = inbox.is_some_and(|i| {
        serde_json::from_value::<Vec<goat2_contracts::decision::DecisionItem>>(i)
            .is_ok_and(|i| canonical(&i) == canonical(&data::inbox(6)))
    });
    let cards_ok = got.len() == store.len()
        && got.iter().all(|(id, card)| {
            store
                .get(id)
                .is_some_and(|s| canonical(s) == canonical(card))
        });
    lossless(
        cards_ok && projects_ok && inbox_ok,
        &format!("{} cards == store, 8 projects, 6 inbox items", store.len()),
        || {
            format!(
                "cards {} of {} (match {cards_ok}), projects {projects_ok}, inbox {inbox_ok}",
                got.len(),
                store.len()
            )
        },
    )
}

pub async fn shell_rows(rows: &mut Vec<Row>) {
    // #6: a 40-thread sidebar.
    let small = shell(40, 3, 0);
    let (url, server) = host::serve(small.host.clone(), host::options()).await;
    let mut ws = host::connect_zstd(&url).await;
    let frames = open_shell(&mut ws).await;
    let integrity = shell_integrity(&frames, &small.host);
    rows.push(ws_row(
        6,
        "shell-snapshot-cold",
        "B2",
        "cold subscribe_cards + subscribe_projects + subscribe_inbox, 40 threads",
        &frames,
        integrity,
    ));
    server.abort();

    // #7 and #9: 140 cards, 11 of them running; then 60 s of their progress.
    let big = shell(140, 11, 0);
    let (url, server) = host::serve(big.host.clone(), host::options()).await;
    let mut ws = host::connect_zstd(&url).await;
    let big_frames = open_shell(&mut ws).await;
    let integrity = shell_integrity(&big_frames, &big.host);
    rows.push(ws_row(
        7,
        "shell-140cards-11running",
        "B2",
        "cold shell open, 140 threads, 11 mid-run",
        &big_frames,
        integrity,
    ));

    // #27: the same 140 cards as another machine reads them over the peer cards stream
    // (/mesh/cards): each card frame compressed for a viewer that opted in (peer_cards.zstd/1).
    let peer: Vec<Frame> = big_frames
        .iter()
        .filter(|f| {
            matches!(
                f.value["type"].as_str(),
                Some("card_changed" | "cards_changed" | "cards_caught_up")
            )
        })
        .cloned()
        .collect();
    let got = cards_of(&peer);
    let store_cards =
        goat2_host_store::ThreadStore::cards_after(big.host.store.as_ref(), None).cards;
    let ok = got.len() == store_cards.len()
        && store_cards.iter().all(|c| {
            got.get(c.id.as_str())
                .is_some_and(|g| canonical(g) == canonical(c))
        });
    let integrity = lossless(ok, "140 cards == store", || {
        format!("{} of {} cards", got.len(), store_cards.len())
    });
    let peer_bytes = bytes(&peer);
    let peer_wire = texts(&peer)
        .iter()
        .map(|t| goat2_host_peer::cards_zstd::encode(t).map_or(t.len(), |packed| packed.len()))
        .sum();
    rows.push(Row {
        id: 27,
        name: "pen2-remote-shell-snapshot",
        bucket: "B6",
        ring: "C",
        wire: peer_wire,
        decoded: peer_bytes,
        frames: peer.len(),
        projected: gate::projected_ws(&texts(&peer)),
        integrity,
        path: "#7's card frames as the peer cards stream (/mesh/cards) carries them to a viewer that opted in to peer_cards.zstd/1",
    });

    // Each running thread reports progress every 2 s for 60 s (commentary moves its card's excerpt):
    // 30 card versions each.
    eprintln!("wire_budget: #9 card-delta-burst-60s");
    let mut last = BTreeMap::new();
    let mut published = BTreeSet::new();
    for step in 0..30 {
        for id in &big.running {
            let run = "run_0001";
            let appended = big.host.append_and_publish(
                id,
                vec![data::item(id.as_str(), run, &format!("{run}_p{step:02}"), json!({"type": "assistant_message", "messageId": format!("{run}_p{step:02}"), "streaming": false, "text": format!("Progress {step:02}: compiled {} of 120 crates, no warnings so far.", step * 4)}))],
            );
            last.insert(appended.card.id.to_string(), appended.card.card_seq);
            published.insert((appended.card.id.to_string(), appended.card.card_seq));
        }
    }
    let mut seen: BTreeMap<String, u64> = BTreeMap::new();
    let burst = until(&mut ws, |v| {
        if v["type"] == "card_changed" {
            seen.insert(
                v["card"]["id"].as_str().unwrap_or_default().to_owned(),
                v["card"]["cardSeq"].as_u64().unwrap_or(0),
            );
        }
        last.iter().all(|(id, seq)| seen.get(id) == Some(seq))
    })
    .await;
    let got = cards_of(&burst);
    let ok = big.running.iter().all(|id| {
        got.get(id.as_str())
            .is_some_and(|c| Some(canonical(c)) == big.host.store.card(id).as_ref().map(canonical))
    });
    let integrity = burst_integrity(&burst, &published, 330, ok);
    rows.push(ws_row(9, "card-delta-burst-60s", "B2", "330 live card versions (11 running threads, one every 2 s for 60 s), web client without set_push", &burst, integrity));
    server.abort();

    // #8: 140 live and 60 archived threads; archived cards are not filtered on the wire today.
    let archived = shell(140, 11, 60);
    let (url, server) = host::serve(archived.host.clone(), host::options()).await;
    let mut ws = host::connect_zstd(&url).await;
    let frames = open_shell(&mut ws).await;
    let archived_sent = cards_of(&frames)
        .values()
        .filter(|c| c.archived_at.is_some())
        .count();
    let integrity = shell_integrity(&frames, &archived.host).and_then(|ok| {
        if archived_sent == 60 {
            Ok(format!("{ok}; 60 archived cards sent (no filter today)"))
        } else {
            Err(format!("{archived_sent} of 60 archived cards sent"))
        }
    });
    rows.push(ws_row(
        8,
        "shell-excludes-archived",
        "B2",
        "cold shell open, 140 live + 60 archived threads (today every archived card travels)",
        &frames,
        integrity,
    ));
    server.abort();

    // #10: the fleet of 10 machines.
    eprintln!("wire_budget: #10 fleet-10-machines");
    let (_dir, store) = host::store();
    let fleet_host = Arc::new(BudgetHost::new(store));
    *fleet_host.fleet.lock().unwrap() = Some(data::fleet(10));
    let (url, server) = host::serve(fleet_host.clone(), host::options()).await;
    let mut ws = host::connect_zstd(&url).await;
    send(
        &mut ws,
        json!({"type": "subscribe_fleet", "subId": "fleet"}),
    )
    .await;
    let fleet = until(&mut ws, |v| v["type"] == "fleet").await;
    let got: goat2_contracts::FleetSnapshot =
        serde_json::from_value(fleet.last().unwrap().value["snapshot"].clone()).expect("fleet");
    let integrity = same_sha(
        "fleet of 10",
        &canonical(&got),
        &canonical(&data::fleet(10)),
    );
    rows.push(ws_row(
        10,
        "fleet-10-machines",
        "B2",
        "subscribe_fleet: 10 machines with readings",
        &fleet,
        integrity,
    ));
    server.abort();
}

/// #5720: every settings frame says what of the host's settings file was not read (`WsHost::settings_read_issue`),
/// also after a settings change, and a host whose file read whole sends no such field.
#[tokio::test]
async fn settings_frames_carry_the_settings_read_issue() {
    let issue = goat2_contracts::HostSettingsReadIssue {
        kind: goat2_contracts::HostSettingsReadIssueKind::McpServers,
        mcp_servers: vec!["bad".into()],
    };
    for (read_issue, expected) in [
        (
            Some(issue),
            json!({"kind": "mcp_servers", "mcpServers": ["bad"]}),
        ),
        (None, Value::Null),
    ] {
        let (_dir, store) = host::store();
        let host = Arc::new(BudgetHost::new(store));
        *host.settings_read_issue.lock().unwrap() = read_issue;
        let (url, server) = host::serve(host.clone(), host::options()).await;
        let mut ws = host::connect(&url).await;
        send(
            &mut ws,
            json!({"type": "subscribe_settings", "subId": "settings"}),
        )
        .await;
        let first = until(&mut ws, |v| v["type"] == "settings").await;
        assert_eq!(first.last().unwrap().value["settingsReadIssue"], expected);
        host.settings
            .send_modify(|s| s.goat_bot_alerts = goat2_contracts::GoatBotAlerts::Off);
        let changed = until(&mut ws, |v| {
            v["type"] == "settings" && v["settings"]["goatBotAlerts"] == "off"
        })
        .await;
        assert_eq!(changed.last().unwrap().value["settingsReadIssue"], expected);
        server.abort();
    }
}
