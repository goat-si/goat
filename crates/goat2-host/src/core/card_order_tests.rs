//! Live cards reach every cards subscriber in cardSeq order (lane F finding, lane E fix).
//!
//! The store numbers cards under one shared lock, but the host used to send each card to
//! `cards_tx` after the store call returned, under a per-thread lock only, so thread B's card 11
//! could go out before thread A's card 10. A client takes a card's cardSeq as its new cursor, so
//! one that got 11 and then lost 10 never got 10 back.

use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    EngineConfig, FollowUpMode, LogEvent, ModelSelection, RuntimeMode, ThreadChanged,
    ThreadCreated, ThreadId, ThreadKind,
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::api::CardUpdate;
use crate::config::{EngineChoice, HostConfig};
use crate::core::Host;
use crate::engine::fake::{FakeEngine, FakeScript};

const THREADS: usize = 8;
const APPENDS: usize = 50;

fn created(title: &str) -> ThreadCreated {
    ThreadCreated {
        kind: ThreadKind::User,
        title: title.into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: EngineConfig {
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
    }
}

#[test]
fn explicit_interaction_mode_overrides_legacy_plan_and_unknown_fails_closed() {
    use goat2_contracts::{
        Epoch, ProviderInteractionMode, ProviderOptionSelection, ProviderOptionSelectionValue,
    };
    let mut initial = created("mode");
    initial.engine.model_selection.options = Some(vec![ProviderOptionSelection {
        id: "planMode".into(),
        value: ProviderOptionSelectionValue::Flag(true),
    }]);
    let (mut card, _) = goat2_thread_store::fold::initial(
        &ThreadId::new("t"),
        &initial,
        &Epoch::new("e"),
        1,
        "2026-01-01T00:00:00Z",
    );
    assert!(super::is_plan_mode_card(&card));
    card.engine.interaction_mode = Some(ProviderInteractionMode::Default);
    assert!(!super::is_plan_mode_card(&card));
    card.engine.interaction_mode = Some(ProviderInteractionMode::Plan);
    assert!(super::is_plan_mode_card(&card));
    card.engine.interaction_mode = Some(ProviderInteractionMode::Unknown("future".into()));
    assert!(super::is_plan_mode_card(&card));
}

#[tokio::test]
async fn interaction_mode_provider_launch_change_refreshes_legacy_cards() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use goat2_contracts::ProviderConfigPatch;
    use tokio::sync::broadcast::error::TryRecvError;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let request = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"legacy","kind":"user","modelSelection":{"instanceId":"codex","model":"m"}});
    let id = host
        .command(serde_json::from_value(request).unwrap())
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let mut updates = host.watch_cards();
    let instance = host.inner.providers.instance("codex").unwrap();
    let patch = ProviderConfigPatch(std::collections::BTreeMap::from([(
        "launchArgs".into(),
        Some("--permission-mode plan".into()),
    )]));
    host.inner
        .providers
        .set_instance(&host, instance, &patch, &[])
        .unwrap();
    // `start_thread`'s creation card can still be relayed by `goat2-cards-forward` after
    // `watch_cards()` subscribes; drain those (and any unrelated refreshes) until the synchronous
    // `publish_refreshed` emitted by `set_instance`.
    let mut skipped = Vec::new();
    let card = loop {
        match updates.try_recv() {
            Ok(CardUpdate::Refreshed(card)) if card.id == id => break card,
            Ok(update @ (CardUpdate::Changed(_) | CardUpdate::Refreshed(_))) => {
                skipped.push(update);
                assert!(
                    skipped.len() < 128,
                    "expected a card refresh for {id}; skipped {skipped:?}"
                );
            }
            Ok(other) => panic!("unexpected card update before refresh for {id}: {other:?}"),
            Err(err @ (TryRecvError::Empty | TryRecvError::Closed)) => {
                panic!("expected a card refresh for {id} ({err:?}); skipped {skipped:?}");
            }
            Err(err @ TryRecvError::Lagged(_)) => {
                panic!(
                    "broadcast lagged before card refresh for {id} ({err:?}); skipped {skipped:?}"
                );
            }
        }
    };
    assert_eq!(card.id, id);
    assert!(card.engine.interaction_mode.is_none());
    assert_eq!(
        host.serve_card((*card).clone())
            .interaction_mode
            .unwrap()
            .as_str(),
        "plan"
    );
    assert!(
        host.store()
            .card(&id)
            .unwrap()
            .engine
            .interaction_mode
            .is_none()
    );
}

fn retitle(title: String) -> Vec<LogEvent> {
    vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
        title: Some(title),
        ..Default::default()
    }))]
}

async fn start(dir: &std::path::Path) -> crate::server::Running {
    let cfg = HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some("ui-secret".into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let fake = FakeEngine::new(FakeScript::default());
    crate::server::start_with_engine(cfg, Some(Arc::new(fake)))
        .await
        .unwrap()
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The next frame other than the host's heartbeat: each ping is answered and skipped
/// ([crate::ws::test_ping]) and counted in `pings`.
async fn next_json(ws: &mut Ws, pings: &mut usize) -> Value {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            let frame: Value = serde_json::from_str(&text).unwrap();
            if crate::ws::test_ping::answered_ping(ws, &frame).await {
                *pings += 1;
                continue;
            }
            return frame;
        }
    }
}

/// A WS `subscribe_cards` client, caught up; returns it with its cursor.
async fn subscribe(url: &str) -> (Ws, u64) {
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    ws.send(Message::text(
        json!({"type":"subscribe_cards","subId":"cards"}).to_string(),
    ))
    .await
    .unwrap();
    loop {
        let frame = next_json(&mut ws, &mut 0).await;
        if frame["type"] == "cards_caught_up" {
            return (ws, frame["cursor"]["cardSeq"].as_u64().unwrap());
        }
    }
}

/// Every thread writes from its own OS thread at once, like actors on several workers.
fn write_concurrently(host: &Host, ids: &[ThreadId], appends: usize) {
    let gate = Arc::new(Barrier::new(ids.len()));
    let writers: Vec<_> = ids
        .iter()
        .cloned()
        .map(|id| {
            let host = host.clone();
            let gate = gate.clone();
            std::thread::spawn(move || {
                gate.wait();
                for n in 0..appends {
                    host.append(&id, retitle(format!("{id} {n}"))).unwrap();
                }
            })
        })
        .collect();
    for writer in writers {
        writer.join().unwrap();
    }
}

fn max_card_seq(host: &Host) -> u64 {
    host.inner.store.cards_after(None).cursor.card_seq
}

/// Changed cardSeqs after `after` from a raw `cards_tx` receiver until `last` arrives. A card
/// relayed just after the receiver subscribed can be at or below `after` (the store had it
/// already, as a subscriber that reads the store after subscribing sees); those are skipped.
async fn raw_seqs(
    rx: &mut tokio::sync::broadcast::Receiver<CardUpdate>,
    after: u64,
    last: u64,
) -> Vec<u64> {
    let mut seqs = Vec::new();
    while seqs.last().is_none_or(|s| *s < last) {
        match tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("card in time")
            .expect("no lag")
        {
            CardUpdate::Changed(card) if card.card_seq > after => seqs.push(card.card_seq),
            CardUpdate::Changed(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    seqs
}

/// `card_changed` cardSeqs from a WS client until `last` arrives; pings read on the way are
/// counted in `pings`.
async fn ws_seqs(ws: &mut Ws, last: u64, pings: &mut usize) -> Vec<u64> {
    let mut seqs = Vec::new();
    while seqs.last().is_none_or(|s| *s < last) {
        let frame = next_json(ws, pings).await;
        assert_eq!(frame["type"], "card_changed", "{frame}");
        seqs.push(frame["card"]["cardSeq"].as_u64().unwrap());
    }
    seqs
}

/// Strictly increasing and every cardSeq after `after` up to the last exactly once.
fn assert_every_seq_in_order(who: &str, seqs: &[u64], after: u64, last: u64) {
    if let Some(i) = seqs.windows(2).position(|w| w[0] >= w[1]) {
        panic!(
            "{who}: cardSeq {} came after {} (index {i} of {})",
            seqs[i + 1],
            seqs[i],
            seqs.len()
        );
    }
    let expected: Vec<u64> = (after + 1..=last).collect();
    assert_eq!(seqs, expected.as_slice(), "{who}: every cardSeq once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_appends_reach_every_cards_subscriber_in_card_seq_order() {
    let dir = tempfile::tempdir().unwrap();
    let running = start(dir.path()).await;
    let host = running.host.clone();
    let ids: Vec<ThreadId> = (0..THREADS)
        .map(|i| ThreadId::from(format!("order-{i}").as_str()))
        .collect();
    for id in &ids {
        host.create(id, created(id.as_str())).unwrap();
    }
    let (mut ws, ws_after) = subscribe(&format!("{}?token=ui-secret", running.ready.ws_url)).await;
    let mut raw = host.inner.cards_tx.subscribe();
    let raw_after = max_card_seq(&host);

    let writer = host.clone();
    let writing = ids.clone();
    tokio::task::spawn_blocking(move || write_concurrently(&writer, &writing, APPENDS))
        .await
        .unwrap();
    let last = max_card_seq(&host);
    assert_eq!(last, raw_after + (THREADS * APPENDS) as u64);

    let raw_seen = raw_seqs(&mut raw, raw_after, last).await;
    assert_every_seq_in_order("cards_tx receiver", &raw_seen, raw_after, last);
    let ws_seen = ws_seqs(&mut ws, last, &mut 0).await;
    assert_every_seq_in_order("ws subscribe_cards", &ws_seen, ws_after, last);
    running.shutdown().await;
}

/// The test above under load (lidge, load 16) ran past the 30 s ping interval and read the host's
/// heartbeat where it asserted card_changed. Here the served router pings every second while live
/// cards arrive in rounds: the reader answers each ping with a pong, so the host keeps a
/// connection that sent nothing else for more than three intervals (a client that never answers
/// gets at most three pings, then is dropped), and skips it, so every cardSeq still arrives once
/// and in order.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn heartbeat_pings_between_live_cards_are_answered_and_skipped() {
    const PING: Duration = Duration::from_secs(1);
    let dir = tempfile::tempdir().unwrap();
    let running = start(dir.path()).await;
    let host = running.host.clone();
    let ids: Vec<ThreadId> = (0..2)
        .map(|i| ThreadId::from(format!("ping-{i}").as_str()))
        .collect();
    for id in &ids {
        host.create(id, created(id.as_str())).unwrap();
    }
    let listener = crate::ws::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = crate::ws::router_with(
        Arc::new(host.clone()),
        crate::ws::WsOptions {
            ping_interval: PING,
            ..Default::default()
        },
    );
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (mut ws, after) = subscribe(&format!("ws://{addr}/ws?token=ui-secret")).await;

    let deadline = Instant::now() + Duration::from_secs(60);
    let (mut seen, mut pings, mut last, mut round) = (Vec::new(), 0, after, 0);
    // A ping read here came after the previous round's cards and before this round's.
    while pings < 4 {
        assert!(Instant::now() < deadline, "{pings} pings within 60 s");
        let (writer, writing) = (host.clone(), ids.clone());
        round += 1;
        // A new title each round: an unchanged card is not sent again.
        tokio::task::spawn_blocking(move || {
            for id in &writing {
                writer
                    .append(id, retitle(format!("{id} round {round}")))
                    .unwrap();
            }
        })
        .await
        .unwrap();
        last = max_card_seq(&host);
        assert_eq!(last, after + (round * ids.len()) as u64);
        // One bound for the round: pings keep coming, so the per-frame timeout alone never fires.
        let cards =
            tokio::time::timeout(Duration::from_secs(30), ws_seqs(&mut ws, last, &mut pings));
        seen.extend(cards.await.expect("the round's cards within 30 s"));
        tokio::time::sleep(PING / 4).await;
    }
    assert_every_seq_in_order("ws subscribe_cards with pings", &seen, after, last);
    running.shutdown().await;
}

/// Every update a raw `cards_tx` receiver gets, read on a thread of its own so it keeps up with
/// a relay burst; `Err(n)` if it lagged anyway.
fn drain(
    mut rx: tokio::sync::broadcast::Receiver<CardUpdate>,
) -> std::sync::mpsc::Receiver<Result<CardUpdate, u64>> {
    let (tx, out) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let update = match rx.blocking_recv() {
                Ok(update) => Ok(update),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => Err(n),
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            };
            if tx.send(update).is_err() {
                return;
            }
        }
    });
    out
}

fn next(out: &std::sync::mpsc::Receiver<Result<CardUpdate, u64>>) -> CardUpdate {
    out.recv_timeout(Duration::from_secs(10))
        .expect("card in time")
        .expect("the test receiver kept up")
}

/// More cards than the store's subscriber channel holds (1024), written while the relay is held.
const PAST_FULL: usize = 1200;

/// A host over a store without fsync (the lag tests write more than a thousand cards) and with
/// `ids` created.
fn open_host(dir: &std::path::Path, ids: &[ThreadId]) -> Host {
    let (store, _) = crate::store::LaneAStore::open_unsynced(dir).unwrap();
    let host = Host::open(
        crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    for id in ids {
        host.create(id, created(id.as_str())).unwrap();
    }
    host
}

/// Hold the relay, write `appends` cards round-robin over `ids`, then run `then` (still held).
async fn write_while_held(
    host: &Host,
    ids: &[ThreadId],
    appends: usize,
    then: impl FnOnce(&Host) + Send + 'static,
) {
    let host = host.clone();
    let ids = ids.to_vec();
    tokio::task::spawn_blocking(move || {
        let pause = host.inner.card_forward.pause.clone();
        let _held = pause.write().unwrap();
        for n in 0..appends {
            let id = &ids[n % ids.len()];
            host.append(id, retitle(format!("{id} {n}"))).unwrap();
        }
        then(&host);
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_the_store_dropped_catches_up_in_card_seq_order() {
    let dir = tempfile::tempdir().unwrap();
    let ids: Vec<ThreadId> = (0..3)
        .map(|i| ThreadId::from(format!("lag-{i}").as_str()))
        .collect();
    let host = open_host(dir.path(), &ids);
    let after = max_card_seq(&host);
    let out = drain(host.inner.cards_tx.subscribe());
    write_while_held(&host, &ids, PAST_FULL, |_| {}).await;
    let last = max_card_seq(&host);
    assert_eq!(last, after + PAST_FULL as u64);

    let mut cards = Vec::new();
    while cards
        .last()
        .is_none_or(|c: &Arc<goat2_contracts::ThreadCard>| c.card_seq < last)
    {
        match next(&out) {
            // Skips a creation card relayed just after the receiver subscribed (see raw_seqs).
            CardUpdate::Changed(card) if card.card_seq > after => cards.push(card),
            CardUpdate::Changed(_) => {}
            other => panic!("unexpected {other:?}"),
        }
    }
    let seqs: Vec<u64> = cards.iter().map(|c| c.card_seq).collect();
    assert!(
        seqs.windows(2).all(|w| w[0] < w[1]),
        "strictly increasing: {seqs:?}"
    );
    assert_eq!(seqs[0], after + 1);
    // The store dropped the full channel: the rest came back as each thread's latest card.
    assert!(seqs.len() < PAST_FULL, "{} cards relayed", seqs.len());
    for id in &ids {
        let relayed = cards.iter().rev().find(|c| &c.id == id).unwrap();
        assert_eq!(**relayed, host.inner.store.card(id).unwrap(), "{id}");
    }
    // Live cards follow on the new channel.
    host.append(&ids[0], retitle("after".into())).unwrap();
    match next(&out) {
        CardUpdate::Changed(card) => assert_eq!(card.card_seq, last + 1),
        other => panic!("unexpected {other:?}"),
    }
    host.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_relay_that_missed_a_deletion_tells_subscribers_to_reset() {
    let dir = tempfile::tempdir().unwrap();
    let (kept, gone) = (ThreadId::from("kept"), ThreadId::from("gone"));
    let host = open_host(dir.path(), &[kept.clone(), gone.clone()]);
    let out = drain(host.inner.cards_tx.subscribe());
    let deleted = gone.clone();
    write_while_held(&host, std::slice::from_ref(&kept), PAST_FULL, move |host| {
        host.inner.store.delete(&deleted).unwrap();
    })
    .await;

    let mut last = 0;
    let reason = loop {
        match next(&out) {
            CardUpdate::Changed(card) => {
                assert!(card.card_seq > last, "{} after {last}", card.card_seq);
                last = card.card_seq;
            }
            CardUpdate::Reset(reason) => break reason,
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(reason, goat2_contracts::ResetReason::ThreadMissing);
    host.append(&kept, retitle("after".into())).unwrap();
    match next(&out) {
        CardUpdate::Changed(card) => assert_eq!(card.card_seq, max_card_seq(&host)),
        other => panic!("unexpected {other:?}"),
    }
    host.shutdown().await;
}
