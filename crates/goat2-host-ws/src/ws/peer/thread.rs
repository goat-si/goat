//! `/mesh/thread` (one thread's live stream and child-machine asks) and `/mesh/cards`.
// discipline-allow: test-bloat-ratio regression test exercises peer thread_stream keepalive and silent-peer timeout over a duplex WebSocket

use goat2_host_peer::cards_zstd;

use super::*;
use crate::ws::prompt_suggestion::{self, Reader};

/// Most (subId, threadId) child_machines asks one thread stream is answered for; more are refused.
pub(super) const MAX_CHILD_MACHINE_ASKS: usize = 64;
/// Most device ids an ask may name (the asking host's bound machines it can link).
pub(super) const MAX_CHILD_MACHINE_DEVICES: usize = 64;

/// Peer thread-stream capability for `ClientFrame::FindInThread` -> `HostFrame::ThreadFindMatches`.
pub const MESH_CAP_UI_THREAD_FIND: &str = "ui_thread_find/1";
/// Peer thread-stream capability for `ClientFrame::HistoryBackfill` -> `HostFrame::HistoryBackfill`.
pub const MESH_CAP_UI_THREAD_HISTORY_BACKFILL: &str = "ui_thread_history_backfill/1";

/// The thread stream's `mesh_hello`: the host's capabilities plus [compression::PEER_WS_ZSTD],
/// [MESH_CAP_UI_THREAD_FIND], [MESH_CAP_UI_THREAD_HISTORY_BACKFILL] and
/// [MESH_CAP_UI_THREAD_PROMPT_SUGGESTIONS], which only this stream honours.
pub fn thread_hello(host: &dyn WsHost) -> goat2_contracts::MeshHello {
    let mut hello = hello_for_host(host);
    hello
        .capabilities
        .push(compression::PEER_WS_ZSTD.to_owned());
    hello.capabilities.push(MESH_CAP_UI_THREAD_FIND.to_owned());
    hello
        .capabilities
        .push(MESH_CAP_UI_THREAD_HISTORY_BACKFILL.to_owned());
    hello
        .capabilities
        .push(MESH_CAP_UI_THREAD_PROMPT_SUGGESTIONS.to_owned());
    hello
}

/// A peer's `{"type": "child_machines", "subId", "threadId", "devices": [..]}` ask on a thread
/// stream ([MESH_CAP_UI_THREAD_CHILD_MACHINES]): the subscription, the thread and the device ids the
/// asking host's mesh is bound to (at most [MAX_CHILD_MACHINE_DEVICES]; more, or an invalid one,
/// refuse the ask). None for any other message.
pub(super) fn child_machines_ask(
    text: &str,
) -> Option<(String, goat2_contracts::ThreadId, Vec<String>)> {
    if !text.contains("\"child_machines\"") {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    if value.get("type")?.as_str()? != "child_machines" {
        return None;
    }
    let sub_id = value.get("subId")?.as_str()?;
    if sub_id.is_empty() || sub_id.len() > 256 {
        return None;
    }
    let thread_id: goat2_contracts::ThreadId =
        serde_json::from_value(value.get("threadId")?.clone()).ok()?;
    let listed = value.get("devices")?.as_array()?;
    if listed.len() > MAX_CHILD_MACHINE_DEVICES {
        return None;
    }
    let devices = listed
        .iter()
        .map(|d| {
            d.as_str()
                .filter(|d| !d.is_empty() && d.len() <= 256)
                .map(str::to_owned)
        })
        .collect::<Option<Vec<_>>>()?;
    Some((sub_id.to_owned(), thread_id, devices))
}

pub(super) async fn upgrade_thread(
    State(app): State<PeerApp>,
    ConnectInfo(PeerAddr(peer)): ConnectInfo<PeerAddr>,
    ws: WebSocketUpgrade,
) -> Response {
    let Some(device_id) = app.host.peer_device_id(&peer.node_id) else {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    };
    if !thread_peer_allowed(&app, &peer, &device_id) {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| thread_peer_connection(socket, app, peer, device_id))
}

pub(super) async fn thread_peer_connection(
    socket: WebSocket,
    app: PeerApp,
    peer: Arc<Peer>,
    device_id: String,
) {
    // Subscribe before the check, so a revocation between upgrade and connection is observed.
    let mut members = app.access.subscribe_members();
    let (mut sink, mut stream) = socket.split();
    if !thread_peer_allowed(&app, &peer, &device_id) {
        let _ = sink.close().await;
        return;
    }
    let Some(machine) = app.host.this_machine() else {
        let _ = sink.close().await;
        return;
    };
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<crate::ws::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    send(
        &tx,
        HostFrame::MeshHello {
            hello: thread_hello(app.host.as_ref()),
            machine,
        },
    );
    let mut subs: HashMap<String, crate::ws::Sub> = HashMap::new();
    let mut pages = tokio::task::JoinSet::new();
    let mut find_cancels: HashMap<goat2_contracts::ThreadId, Arc<std::sync::atomic::AtomicBool>> =
        HashMap::new();
    let find_slots = Arc::new(tokio::sync::Semaphore::new(2));
    // (subId, threadId) pairs whose child_machines ask was answered on this connection (never
    // cleared; at most MAX_CHILD_MACHINE_ASKS), and each live subscription's own sender.
    let mut children_answered: std::collections::HashSet<(String, goat2_contracts::ThreadId)> =
        std::collections::HashSet::new();
    let mut sub_txs: HashMap<String, Tx> = HashMap::new();
    // Perf-R6d: set once the viewer sent the opt-in (compression); a viewer that never does gets
    // text frames only.
    let mut compress = false;
    // Set by the viewer's opt-in ([prompt_suggestion]): a viewer from before it would end its relay on the frame.
    let mut reader = Reader::Peer { suggestions: false };
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        if !thread_peer_allowed(&app, &peer, &device_id) {
            break;
        }
        tokio::select! {
            biased;
            changed = members.changed() => {
                if changed.is_err() || !thread_peer_allowed(&app, &peer, &device_id) { break; }
            }
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) if compression::is_opt_in(&text) => compress = true,
                    Message::Text(text) if prompt_suggestion::is_opt_in(&text) => reader = Reader::Peer { suggestions: true },
                    // A peer showing one of this host's threads asks for every machine the thread
                    // launched children on (MESH_CAP_UI_THREAD_CHILD_MACHINES; this connection already
                    // holds ReadThreads). Peer-only: a UI connection never sends or receives it.
                    Message::Text(text) if child_machines_ask(&text).is_some() => {
                        let Some((sub_id, thread_id, devices)) = child_machines_ask(&text) else { continue };
                        // Only for a live subscription of this stream, through that subscription's own
                        // byte-capped queue (dropped over the cap, never the connection's queue).
                        let Some(sub_tx) = sub_txs.get(&sub_id) else { continue };
                        // At most once per (subId, threadId) for the life of the connection (never
                        // cleared by a re-subscribe or unsubscribe), at most MAX_CHILD_MACHINE_ASKS pairs.
                        let key = (sub_id.clone(), thread_id.clone());
                        if children_answered.contains(&key) { continue; }
                        if children_answered.len() >= MAX_CHILD_MACHINE_ASKS {
                            error(sub_tx, Some(sub_id), None, "too_many_child_machine_asks", "too many child_machines asks on this stream");
                            continue;
                        }
                        children_answered.insert(key);
                        let machines = app.host.thread_child_machines(&thread_id, &devices);
                        send(sub_tx, serde_json::json!({"type": "thread_child_machines", "subId": sub_id, "threadId": thread_id, "machines": machines}));
                    }
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeThread { sub_id, thread_id, machine: None, after, compact_window, max_turns, max_bytes, accept_batches, include_inherited, fold_settled_turns, allow_replay_gap, event_log_id }) => {
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, Some(sub_id), None, "bad_frame", "too many thread subscriptions on this stream");
                                continue;
                            }
                            subs.remove(&sub_id);
                            let host = app.host.clone();
                            let sub_tx = tx.for_subscription();
                            sub_txs.insert(sub_id.clone(), sub_tx.clone());
                            let live = sub_tx.live.clone();
                            let id = sub_id.clone();
                            let (resync_tx, resync_rx) = mpsc::unbounded_channel();
                            let budget = crate::ws::TailBudget::from_subscribe(compact_window, max_turns, max_bytes).with_replay_flags(fold_settled_turns, allow_replay_gap);
                            let coalesce = crate::ws::Coalesce { every: app.options.coalesce, bytes: app.options.coalesce_bytes };
                            let handle = tokio::spawn(async move {
                                crate::ws::thread(host, sub_tx, id, thread_id, after, event_log_id, budget, accept_batches == Some(true), include_inherited == Some(true), resync_rx, coalesce, reader).await
                            });
                            subs.insert(sub_id, crate::ws::Sub::new(handle, Some(resync_tx), live));
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => { subs.remove(&sub_id); sub_txs.remove(&sub_id); }
                        Ok(ClientFrame::ResyncItem { sub_id, item_id }) => {
                            if let Some(sender) = subs.get(&sub_id).and_then(|s| s.resync.as_ref()) { let _ = sender.send(item_id); }
                        }
                        Ok(ClientFrame::ReadPage { req_id, thread_id, machine: None, before, limit, include_inherited, inherited_cursor, max_bytes }) => {
                            if limit == 0 || limit > 500 {
                                error(&tx, None, Some(req_id), "bad_frame", "limit must be between 1 and 500");
                                continue;
                            }
                            if inherited_cursor.is_some() && include_inherited != Some(true) {
                                error(&tx, None, Some(req_id), "bad_frame", "inherited cursor requires opt-in");
                                continue;
                            }
                            while pages.try_join_next().is_some() {}
                            if pages.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, None, Some(req_id), "busy", "too many page reads on this stream");
                                continue;
                            }
                            let store = app.host.store();
                            let page_tx = tx.clone();
                            pages.spawn(async move {
                                let ask = crate::ws::page_budget::PageRequest { before, limit, max_bytes, include_inherited, inherited_cursor };
                                let answer_id = req_id.clone();
                                let result = tokio::task::spawn_blocking(move || crate::ws::page_budget::page_answer(store.as_ref(), answer_id, thread_id, &ask)).await;
                                match result {
                                    Ok(Ok(page)) => {
                                        let room = page_tx.has_burst_room();
                                        send(&page_tx, page);
                                        if room { page_tx.burst_done(); }
                                    }
                                    Ok(Err(e)) => error(&page_tx, None, Some(req_id), "store_error", e),
                                    Err(e) => error(&page_tx, None, Some(req_id), "store_error", e),
                                }
                            });
                        }
                        Ok(ClientFrame::HistoryBackfill { req_id, thread_id, machine: None, from_seq, before_seq, limit, max_bytes }) => {
                            if limit == 0 || limit > crate::ws::replay_gap::BACKFILL_MAX_LIMIT {
                                error(&tx, None, Some(req_id), "bad_frame", "limit must be between 1 and 500");
                                continue;
                            }
                            if from_seq < 1 || before_seq <= from_seq {
                                error(&tx, None, Some(req_id), "bad_frame", "fromSeq must be >= 1 and < beforeSeq");
                                continue;
                            }
                            while pages.try_join_next().is_some() {}
                            if pages.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, None, Some(req_id), "busy", "too many page reads on this stream");
                                continue;
                            }
                            let store = app.host.store();
                            let backfill_tx = tx.clone();
                            pages.spawn(async move {
                                let answer_id = req_id.clone();
                                let result = tokio::task::spawn_blocking(move || crate::ws::page_budget::backfill_answer(store.as_ref(), answer_id, thread_id, from_seq..before_seq, limit, max_bytes)).await;
                                match result {
                                    Ok(Ok(slice)) => {
                                        let room = backfill_tx.has_burst_room();
                                        send(&backfill_tx, slice);
                                        if room { backfill_tx.burst_done(); }
                                    }
                                    Ok(Err(e)) => error(&backfill_tx, None, Some(req_id), "store_error", e),
                                    Err(e) => error(&backfill_tx, None, Some(req_id), "store_error", e),
                                }
                            });
                        }
                        Ok(ClientFrame::FindInThread { req_id, thread_id, machine: None, query, include_inherited }) => {
                            let trimmed_chars = query.trim().chars().count();
                            if trimmed_chars == 0 || query.chars().count() > goat2_contracts::THREAD_FIND_QUERY_MAX_CHARS {
                                error(&tx, None, Some(req_id), "bad_frame", "query must be 1..=200 non-blank characters");
                                continue;
                            }
                            let Ok(slot) = find_slots.clone().try_acquire_owned() else {
                                error(&tx, None, Some(req_id), "busy", "too many find reads on this stream");
                                continue;
                            };
                            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
                            if let Some(prev) = find_cancels.insert(thread_id.clone(), cancel.clone()) {
                                prev.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                            let store = app.host.store();
                            let find_tx = tx.clone();
                            tokio::spawn(async move {
                                let id = thread_id.clone();
                                let cancel_scan = cancel.clone();
                                let result = tokio::task::spawn_blocking(move || {
                                    crate::ws::local_find_in_thread(store.as_ref(), &id, &query, include_inherited, &cancel_scan)
                                }).await;
                                drop(slot);
                                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                                    return;
                                }
                                match result {
                                    Ok(Ok(found)) => {
                                        let room = find_tx.has_burst_room();
                                        send(
                                            &find_tx,
                                            HostFrame::ThreadFindMatches {
                                                machine: None,
                                                req_id,
                                                thread_id,
                                                matches: found.matches,
                                                total: found.total,
                                                truncated: found.truncated,
                                                incomplete: found.incomplete,
                                                scanned_through_seq: found.scanned_through_seq,
                                            },
                                        );
                                        if room { find_tx.burst_done(); }
                                    }
                                    Ok(Err(e)) => error(&find_tx, None, Some(req_id), "store_error", e),
                                    Err(e) => error(&find_tx, None, Some(req_id), "store_error", e),
                                }
                            });
                        }
                        Ok(frame @ (ClientFrame::SubscribeCards { .. } | ClientFrame::MarkGroupRead { .. })) => {
                            while pages.try_join_next().is_some() {}
                            if pages.len() >= MAX_PEER_SUBSCRIPTIONS {
                                error(&tx, None, None, "busy", "too many reads on this stream");
                                continue;
                            }
                            let may = |capability| app.access.peer_may(&peer.node_id, capability);
                            pages.spawn(crate::ws::project_pages_rollups::serve_peer(
                                app.host.clone(),
                                tx.clone(),
                                frame,
                                may(PeerCapability::ReadCards),
                                may(PeerCapability::ControlThreads),
                            ));
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break; }
                let Ok(ping) = serde_json::to_string(&HostFrame::Ping { at: crate::util::now_rfc3339() }) else {
                    break;
                };
                let write = sink.send(Message::Text(ping.into()));
                let deadline = tokio::time::sleep(PEER_RPC_WRITE_TIMEOUT);
                tokio::pin!(write);
                tokio::pin!(deadline);
                let sent = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !thread_peer_allowed(&app, &peer, &device_id) { break None; }
                        }
                        _ = &mut deadline => break None,
                        _ = timer.tick() => {
                            if !thread_peer_allowed(&app, &peer, &device_id)
                                || last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break None; }
                        }
                        result = &mut write => break Some(result),
                    }
                };
                if !matches!(sent, Some(Ok(()))) { break; }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                let len = out.len();
                if out.retired() {
                    tx.release(len);
                    continue;
                }
                let text = out.into_text();
                let message = if compress {
                    match compression::encode_off_runtime(text).await {
                        (_, Some(packed)) => Message::Binary(packed.into()),
                        (text, None) => Message::Text(text.into()),
                    }
                } else {
                    Message::Text(text.into())
                };
                let write = sink.send(message);
                let deadline = tokio::time::sleep(PEER_RPC_WRITE_TIMEOUT);
                tokio::pin!(write);
                tokio::pin!(deadline);
                let sent = loop {
                    tokio::select! {
                        biased;
                        changed = members.changed() => {
                            if changed.is_err() || !thread_peer_allowed(&app, &peer, &device_id) { break None; }
                        }
                        _ = &mut deadline => break None,
                        _ = timer.tick() => {
                            if !thread_peer_allowed(&app, &peer, &device_id)
                                || last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) { break None; }
                        }
                        result = &mut write => break Some(result),
                    }
                };
                tx.release(len);
                if !matches!(sent, Some(Ok(()))) { break; }
            }
            _ = pages.join_next(), if !pages.is_empty() => {}
        }
    }
    for cancel in find_cancels.into_values() {
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    drop(subs);
    drop(pages);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), sink.close()).await;
}

/// The card stream's `mesh_hello`: the host's plus [cards_zstd::PEER_CARDS_ZSTD], which only it honours.
fn cards_hello() -> goat2_contracts::MeshHello {
    let mut hello = this_hello();
    hello
        .capabilities
        .push(cards_zstd::PEER_CARDS_ZSTD.to_owned());
    hello
}

pub(super) async fn peer_connection(socket: WebSocket, app: PeerApp, peer: Arc<Peer>) {
    let (mut sink, mut stream) = socket.split();
    let (raw_tx, mut rx) = mpsc::unbounded_channel::<crate::ws::Outgoing>();
    let tx = Tx::new(raw_tx, app.options.queue_cap_bytes);
    // the first frame, exactly once: this host's mesh_hello (contract HostFrame::MeshHello); a host that does not
    // know its own machine yet serves no peer
    let Some(machine) = app.host.this_machine() else {
        tracing::warn!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer stream closed: this host's machine id is not known yet");
        let _ = sink.close().await;
        return;
    };
    send(
        &tx,
        HostFrame::MeshHello {
            hello: cards_hello(),
            machine,
        },
    );
    // Set by the viewer's opt-in ([cards_zstd]).
    let mut compress = false;
    let mut subs: HashMap<String, crate::ws::Sub> = HashMap::new();
    let mut members = app.access.subscribe_members();
    let mut last_seen = Instant::now();
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break };
                last_seen = Instant::now();
                match msg {
                    Message::Text(text) if cards_zstd::is_opt_in(&text) => compress = true,
                    Message::Text(text) => match serde_json::from_str::<ClientFrame>(&text) {
                        Ok(ClientFrame::SubscribeCards { sub_id, .. })
                            if !subs.contains_key(&sub_id) && subs.len() >= MAX_PEER_SUBSCRIPTIONS =>
                        {
                            error(&tx, Some(sub_id), None, "bad_frame", "too many card subscriptions on this stream");
                        }
                        Ok(ClientFrame::SubscribeCards { sub_id, after, options, event_log_id, .. }) => {
                            // its own drop flag: the cards feed must not clear the one that tells rows were dropped
                            let rows = options
                                .filter(|o| o.group_rollups)
                                .map(|_| crate::ws::project_pages_rollups::peer_rows(app.host.clone(), tx.for_subscription(), sub_id.clone()));
                            tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, sub = %sub_id, "peer subscribed to cards");
                            // The old subscription's task stops and its queued frames are skipped.
                            subs.remove(&sub_id);
                            let (host, sub_tx, id) = (app.host.clone(), tx.for_subscription(), sub_id.clone());
                            let live = sub_tx.live.clone();
                            // includeRemote is forced off: a peer gets this host's own cards only
                            let handle = tokio::spawn(async move {
                                let cards = cards(host, sub_tx, id, after, event_log_id, None, None);
                                match rows {
                                    Some(rows) => { tokio::join!(cards, rows); }
                                    None => cards.await,
                                }
                            });
                            subs.insert(sub_id, crate::ws::Sub::new(handle, None, live));
                        }
                        Ok(ClientFrame::Unsubscribe { sub_id }) => {
                            if subs.remove(&sub_id).is_some() {
                                tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, sub = %sub_id, "peer unsubscribed");
                            }
                        }
                        Ok(ClientFrame::Pong { .. }) => {}
                        Ok(_) | Err(_) => error(&tx, None, None, "bad_frame", "not available to a peer"),
                    },
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            out = rx.recv() => {
                let Some(out) = out else { break };
                // the UI's backfill signal; a peer's cards do not start host work
                if out.is(AFTER_CARDS_SENT) {
                    continue;
                }
                let len = out.len();
                // An ended subscription's frame is not written.
                if out.retired() {
                    tx.release(len);
                    continue;
                }
                let text = out.into_text();
                let packed = if compress { cards_zstd::encode(&text) } else { None };
                let message = packed.map_or_else(|| Message::Text(text.into()), |p| Message::Binary(p.into()));
                let sent = sink.send(message).await;
                tx.release(len);
                if sent.is_err() {
                    break;
                }
            }
            changed = members.changed() => {
                if changed.is_err() || !app.access.peer_may(&peer.node_id, PeerCapability::ReadCards) {
                    tracing::info!(target: "goat2_host_ws::ws::peer", node = %peer.node_id, "peer left the mesh: its stream is closed");
                    break;
                }
            }
            _ = timer.tick() => {
                if last_seen.elapsed() >= app.options.ping_interval.saturating_mul(3) {
                    break;
                }
                send(&tx, HostFrame::Ping { at: crate::util::now_rfc3339() });
            }
        }
    }
    // Every subscription's task stops with the stream.
    drop(subs);
    let _ = sink.close().await;
}

#[cfg(test)]
#[tokio::test]
async fn thread_stream_closes_silent_peer_even_while_streaming_outbound_frames() {
    use std::collections::HashSet;
    use std::time::Duration;

    use goat2_contracts::{
        EngineConfig, FollowUpMode, MachineRef, ModelSelection, RuntimeMode, ThreadCreated,
        ThreadId, ThreadKind, TurnItem,
    };
    use goat2_host_store::LaneAStore;
    use tokio::sync::{broadcast, watch};
    use tokio_tungstenite::tungstenite::Message as ClientMessage;

    use crate::api::{
        BotProfile, CardUpdate, Command, CommandReply, Reason, StreamingItem, ThreadLive, WsHost,
        command_error,
    };
    use crate::store::ThreadStore as _;

    struct ThreadFloodHost {
        store: Arc<dyn crate::store::ThreadStore>,
        cards_tx: broadcast::Sender<CardUpdate>,
        thread_tx: broadcast::Sender<ThreadLive>,
    }

    #[async_trait::async_trait]
    impl WsHost for ThreadFloodHost {
        fn watch_attention(&self) -> watch::Receiver<u64> {
            watch::channel(0).1
        }
        fn watch_host_status(&self) -> watch::Receiver<u64> {
            watch::channel(0).1
        }
        fn watch_settings(&self) -> watch::Receiver<goat2_contracts::HostSettings> {
            watch::channel(goat2_contracts::HostSettings::default()).1
        }
        fn watch_project_clones(
            &self,
        ) -> watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            watch::channel(Vec::new()).1
        }
        fn watch_projects(&self) -> Result<watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(watch::channel(Vec::new()).1)
        }
        fn ui_token(&self) -> String {
            "t".into()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            self.cards_tx.subscribe()
        }
        fn watch_thread(
            &self,
            _id: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            (self.thread_tx.subscribe(), Vec::new())
        }
        fn live_streams(&self, _id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
            HashSet::new()
        }
        fn running_items(&self, _id: &ThreadId) -> Vec<Arc<TurnItem>> {
            Vec::new()
        }
        fn item_is_running(&self, _id: &ThreadId, _item: &Arc<TurnItem>) -> bool {
            false
        }
        async fn command(&self, _command: Command) -> CommandReply {
            Err(command_error(Reason::NotAvailable, "unused"))
        }
        fn this_machine(&self) -> Option<MachineRef> {
            Some(MachineRef {
                node_id: "self-host".into(),
                name: "Self Host".into(),
            })
        }
        fn peer_device_id(&self, node_id: &str) -> Option<String> {
            Some(node_id.to_owned())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open_unsynced(dir.path()).unwrap();
    let tid = ThreadId::new("thr-silent");
    store
        .create(
            &tid,
            ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "Silent".into(),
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
                    additional_workspace_roots: None,
                    interaction_mode: None,
                    provider_instance_id: "codex".into(),
                    model_selection: ModelSelection {
                        instance_id: "codex".into(),
                        model: "m".into(),
                        options: None,
                    },
                    runtime_mode: RuntimeMode::FullAccess,
                    cwd: dir.path().display().to_string(),
                },
                follow_up_mode: FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let (thread_tx, _) = broadcast::channel(64);
    let host: Arc<dyn WsHost> = Arc::new(ThreadFloodHost {
        store: Arc::new(store),
        cards_tx: broadcast::channel(8).0,
        thread_tx: thread_tx.clone(),
    });
    let access = PeerAccess::new("self-host");
    access.set_members(BTreeSet::from(["self-host".into(), "peer-a".into()]));
    access.set_member_role("peer-a", PeerRole::Peer);

    let opts = crate::ws::WsOptions {
        ping_interval: Duration::from_millis(40),
        coalesce: Duration::from_millis(5),
        ..crate::ws::WsOptions::default()
    };
    let (tx, rx) = mpsc::channel(4);
    let server_task = tokio::spawn(serve_peers(rx, peer_router(host, access, opts)));

    let (client, server) = tokio::io::duplex(1 << 16);
    tx.send((
        peer_io(Vec::new(), server),
        Peer {
            node_id: "peer-a".into(),
            name: "Silent Peer".into(),
        },
    ))
    .await
    .unwrap();
    let (mut ws, _) =
        tokio_tungstenite::client_async(format!("ws://peer{PEER_THREAD_PATH}"), client)
            .await
            .expect("thread upgrade");
    let _ = ws.next().await.expect("hello");
    ws.send(ClientMessage::Text(
        serde_json::json!({"type": "subscribe_thread", "subId": "sub-t", "threadId": "thr-silent"})
            .to_string()
            .into(),
    ))
    .await
    .unwrap();

    // Continuously push outbound streaming deltas faster than ping_interval while peer sends NO pongs.
    let emitter = tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_millis(10));
        let mut offset = 0u64;
        loop {
            tick.tick().await;
            let _ = thread_tx.send(ThreadLive::Text {
                item_id: goat2_contracts::ItemId::new("item-1"),
                stream: 1,
                offset,
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                text: "tick".into(),
            });
            offset += 4;
        }
    });

    let closed = tokio::time::timeout(Duration::from_millis(800), async {
        while let Some(Ok(msg)) = ws.next().await {
            if matches!(msg, ClientMessage::Close(_)) {
                break;
            }
        }
    })
    .await;
    emitter.abort();
    drop(ws);
    drop(tx);
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
    assert!(
        closed.is_ok(),
        "thread_peer_connection must close a silent peer after 3*ping_interval instead of refreshing last_seen on outbound writes"
    );
}
