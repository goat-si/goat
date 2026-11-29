//! Authenticated WebSocket subscriptions for the UI.
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::{
    api::{CardUpdate, ThreadLive, WsHost, is_command},
    store::{StoreError, ThreadStore},
    util,
};
use axum::{
    Router,
    extract::{
        Query, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    CardCursor, ClientFrame, Epoch, HostFrame, ItemId, LogLine, ResetReason, ThreadCursor,
    ThreadId, limits,
};
use serde::Deserialize;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use tokio::{
    sync::{broadcast, mpsc},
    task::JoinHandle,
};

#[derive(Clone, Copy)]
pub struct WsOptions {
    pub ping_interval: Duration,
}
impl Default for WsOptions {
    fn default() -> Self {
        Self {
            ping_interval: Duration::from_secs(limits::PING_INTERVAL_SECS),
        }
    }
}
#[derive(Clone)]
struct App {
    host: Arc<dyn WsHost>,
    options: WsOptions,
}
#[derive(Deserialize)]
struct Auth {
    token: Option<String>,
}

pub fn router(host: Arc<dyn WsHost>) -> Router {
    router_with(host, WsOptions::default())
}
pub fn router_with(host: Arc<dyn WsHost>, options: WsOptions) -> Router {
    Router::new()
        .route("/ws", get(upgrade))
        .with_state(App { host, options })
}
async fn upgrade(
    State(app): State<App>,
    Query(auth): Query<Auth>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    let header = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "));
    let expected = app.host.ui_token();
    if !header.is_some_and(|s| util::token_eq(s, &expected))
        && !auth
            .token
            .as_deref()
            .is_some_and(|s| util::token_eq(s, &expected))
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    ws.max_message_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .max_frame_size(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES)
        .on_upgrade(move |socket| connection(socket, app))
}
type Tx = mpsc::UnboundedSender<Value>;
fn send(tx: &Tx, frame: impl serde::Serialize) {
    match serde_json::to_value(frame) {
        Ok(v) => {
            let _ = tx.send(v);
        }
        // Never the frame content (it can hold sign-in links): only that it was dropped.
        Err(_) => tracing::error!("a frame failed to serialize and was not sent"),
    }
}
fn error(
    tx: &Tx,
    sub_id: Option<String>,
    req_id: Option<String>,
    code: &str,
    message: impl ToString,
) {
    send(
        tx,
        HostFrame::Error {
            sub_id,
            req_id,
            code: code.into(),
            message: message.to_string(),
        },
    );
}
/// The bad_frame message for a frame that failed to parse or decode. serde's own text can quote
/// the offending input (`invalid type: string "..."`), and a frame can carry secrets (credentials in
/// provider_auth_respond, message text), so the reply names only the position or the frame type.
fn bad_frame_message(value: Option<&Value>, parse: Option<&serde_json::Error>) -> String {
    if let Some(e) = parse {
        return format!(
            "the frame is not valid JSON (line {}, column {})",
            e.line(),
            e.column()
        );
    }
    let tag = value
        .and_then(|v| v.get("type"))
        .and_then(Value::as_str)
        .filter(|t| {
            !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        });
    match tag {
        Some(tag) => format!("not a valid {tag} frame"),
        None => "not a valid client frame".into(),
    }
}
async fn connection(socket: WebSocket, app: App) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let mut subs: HashMap<String, (JoinHandle<()>, Option<mpsc::UnboundedSender<ItemId>>)> =
        HashMap::new();
    let mut last_seen = Instant::now();
    // Terminal output has its own bounded queue: a slow client makes terminal streams wait and catch
    // up from their buffers, never grows this process (lane P3-T).
    let (terminal_tx, mut terminal_rx) =
        mpsc::channel::<Value>(crate::terminal::ws::TERMINAL_FRAMES);
    let mut terminal_conn = crate::terminal::ws::Conn::new(terminal_tx);
    let mut timer = tokio::time::interval_at(
        tokio::time::Instant::now() + app.options.ping_interval,
        app.options.ping_interval,
    );
    loop {
        tokio::select! {
            incoming = stream.next() => {
                let Some(Ok(msg)) = incoming else { break }; last_seen = Instant::now();
                match msg {
                    Message::Text(text) => {
                        let value: Value = match serde_json::from_str(&text) { Ok(v) => v, Err(e) => { error(&tx,None,None,"bad_frame",bad_frame_message(None,Some(&e))); continue; } };
                        let req_id = value.get("reqId").and_then(Value::as_str).map(str::to_owned);
                        let frame: ClientFrame = match serde_json::from_value(value.clone()) { Ok(f) => f, Err(_) => { error(&tx,None,None,"bad_frame",bad_frame_message(Some(&value),None)); continue; } };
                        // Terminal frames (lane P3-T) are served by the terminal module, outside the command lock.
                        let frame = { let mut spawn_sub = |sub_id: String, handle: JoinHandle<()>| { if let Some((old,_)) = subs.insert(sub_id,(handle,None)) { old.abort(); } };
                            match crate::terminal::ws::handle(frame, &app.host, &tx, &mut terminal_conn, &mut spawn_sub) { Some(frame) => frame, None => continue } };
                        if is_command(&frame) {
                            let Some(req_id) = req_id else { error(&tx,None,None,"bad_frame","missing reqId"); continue; };
                            let host=app.host.clone(); let tx=tx.clone();
                            tokio::spawn(async move { match host.command(frame).await { Ok(value) => send(&tx,HostFrame::command_ok(req_id,value)), Err(e) => send(&tx,HostFrame::command_err(req_id,e)) } });
                            continue;
                        }
                        match frame {
                            ClientFrame::SubscribeCards { sub_id, after } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                let host=app.host.clone(); let tx=tx.clone(); let id=sub_id.clone();
                                let handle=tokio::spawn(async move { cards(host,tx,id,after).await }); subs.insert(sub_id,(handle,None));
                            }
                            ClientFrame::SubscribeThread { sub_id, thread_id, after } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                let host=app.host.clone(); let tx=tx.clone(); let id=sub_id.clone(); let (resync_tx,resync_rx)=mpsc::unbounded_channel();
                                let handle=tokio::spawn(async move { thread(host,tx,id,thread_id,after,resync_rx).await }); subs.insert(sub_id,(handle,Some(resync_tx)));
                            }
                            ClientFrame::Unsubscribe { sub_id } => { if let Some((handle,_))=subs.remove(&sub_id) { handle.abort(); } }
                            ClientFrame::ResyncItem { sub_id, item_id } => { if let Some((_,Some(sender)))=subs.get(&sub_id) { let _=sender.send(item_id); } }
                            ClientFrame::ReadPage { req_id, thread_id, before, limit } => {
                                if limit > 500 || limit == 0 { error(&tx,None,Some(req_id),"bad_frame","limit must be between 1 and 500"); continue; }
                                let store=app.host.store(); let tx=tx.clone(); tokio::spawn(async move {
                                    let id=thread_id.clone(); let result=tokio::task::spawn_blocking(move || store.read_page(&id,before,limit as usize)).await;
                                    match result { Ok(Ok((lines,has_more))) => send(&tx,HostFrame::Page {req_id,thread_id,lines,has_more}), Ok(Err(e)) => error(&tx,None,Some(req_id),"store_error",e), Err(e) => error(&tx,None,Some(req_id),"store_error",e) }
                                });
                            }
                            ClientFrame::Pong { .. } => {}
                            ClientFrame::SubscribeProviders { sub_id } => {
                                if let Some((handle,_)) = subs.remove(&sub_id) { handle.abort(); }
                                let rx=app.host.watch_providers(); let tx=tx.clone(); let id=sub_id.clone();
                                let handle=tokio::spawn(async move { providers(rx,tx,id).await }); subs.insert(sub_id,(handle,None));
                            }
                            // Lanes E and P2-E implement these feeds (structure/71 I-1, I-2); until then the
                            // refusal carries the subId so the client can match it.
                            ClientFrame::SubscribeInbox { sub_id }
                            | ClientFrame::SubscribeAttention { sub_id, .. }
                            | ClientFrame::SubscribeProjects { sub_id }
                            | ClientFrame::SubscribeHostStatus { sub_id }
                            | ClientFrame::SubscribeSettings { sub_id } => {
                                error(&tx,Some(sub_id),None,"not_available","this feed is not available yet")
                            }
                            _ => error(&tx,None,None,"bad_frame","unsupported frame"),
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            value = rx.recv() => { let Some(value)=value else { break }; if sink.send(Message::Text(value.to_string().into())).await.is_err() { break; } }
            Some(value) = terminal_rx.recv() => { if sink.send(Message::Text(value.to_string().into())).await.is_err() { break; } }
            _ = timer.tick() => {
                let silence=last_seen.elapsed().saturating_sub(Duration::from_millis(app.host.stalled_ms_since(last_seen)));
                if silence >= app.options.ping_interval.saturating_mul(3) { break; }
                send(&tx,HostFrame::Ping {at:util::now_rfc3339()});
            }
        }
    }
    for (_, (handle, _)) in subs {
        handle.abort();
    }
}

/// `subscribe_providers`: the whole list once it exists, then again on every change.
async fn providers(
    mut rx: tokio::sync::watch::Receiver<crate::providers::ProviderList>,
    tx: Tx,
    sub_id: String,
) {
    loop {
        let list = rx.borrow_and_update().clone();
        if let Some(providers) = list {
            send(
                &tx,
                HostFrame::Providers {
                    sub_id: sub_id.clone(),
                    providers,
                },
            );
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Which card each thread was last sent at, for one cards subscription.
///
/// Cards are published after the store append returns, outside any lock, so two threads' cards
/// can reach a subscription out of cardSeq order (thread X's card 9 after thread Y's card 10).
/// Each card is judged against its own thread's last one, never against the newest card of any
/// thread: a global high-water mark dropped X's card 9 and X kept an old card until its next
/// change (lane D, Part 1 demo criterion 2: a thread waiting for a run slot read idle). The
/// cursor handed to the client stays the highest cardSeq the subscription has covered.
#[derive(Debug, Default)]
struct CardsSeen {
    /// Cards at or below this were in the client's cache when it subscribed (its resume cursor).
    floor: u64,
    by_thread: HashMap<ThreadId, u64>,
    cursor: u64,
}

impl CardsSeen {
    fn from_cursor(floor: u64) -> Self {
        Self {
            floor,
            by_thread: HashMap::new(),
            cursor: floor,
        }
    }

    /// True when this card (or removal) is newer than what the thread was last sent at.
    fn fresh(&mut self, thread: &ThreadId, card_seq: u64) -> bool {
        let seen = self.by_thread.get(thread).copied().unwrap_or(self.floor);
        if card_seq <= seen {
            return false;
        }
        self.by_thread.insert(thread.clone(), card_seq);
        self.cursor = self.cursor.max(card_seq);
        true
    }
}

async fn cards(host: Arc<dyn WsHost>, tx: Tx, sub_id: String, after: Option<CardCursor>) {
    let mut rx = host.watch_cards();
    let store = host.store();
    // The store's cursor contract: other epoch, past the end, or before a deletion (no
    // tombstones in Part 1) answers every card plus a reset.
    let read = store.cards_after(after.as_ref());
    let epoch = read.cursor.epoch.clone();
    let mut seen = CardsSeen::from_cursor(match (&read.reset, &after) {
        (None, Some(cursor)) => cursor.card_seq,
        _ => 0,
    });
    if let (Some(reason), Some(_)) = (read.reset, &after) {
        send(
            &tx,
            HostFrame::CardsReset {
                sub_id: sub_id.clone(),
                reason,
                epoch: epoch.clone(),
            },
        );
    }
    for card in read.cards {
        if seen.fresh(&card.id, card.card_seq) {
            send(
                &tx,
                HostFrame::CardChanged {
                    sub_id: sub_id.clone(),
                    card: Box::new(card),
                },
            );
        }
    }
    for bot in host.bots() {
        send(
            &tx,
            HostFrame::BotChanged {
                sub_id: sub_id.clone(),
                bot: Box::new(bot),
            },
        );
    }
    send(
        &tx,
        HostFrame::CardsCaughtUp {
            sub_id: sub_id.clone(),
            cursor: CardCursor {
                epoch,
                card_seq: seen.cursor,
            },
        },
    );
    loop {
        match rx.recv().await {
            Ok(CardUpdate::Changed(card)) if seen.fresh(&card.id, card.card_seq) => {
                send(
                    &tx,
                    HostFrame::CardChanged {
                        sub_id: sub_id.clone(),
                        card: Box::new((*card).clone()),
                    },
                );
            }
            Ok(CardUpdate::Removed {
                thread_id,
                card_seq,
            }) if seen.fresh(&thread_id, card_seq) => {
                send(
                    &tx,
                    HostFrame::CardRemoved {
                        sub_id: sub_id.clone(),
                        thread_id,
                        card_seq,
                    },
                );
            }
            Ok(CardUpdate::BotChanged(bot)) => send(
                &tx,
                HostFrame::BotChanged {
                    sub_id: sub_id.clone(),
                    bot: Box::new((*bot).clone()),
                },
            ),
            Ok(CardUpdate::BotRemoved { bot_id }) => send(
                &tx,
                HostFrame::BotRemoved {
                    sub_id: sub_id.clone(),
                    bot_id,
                },
            ),
            Ok(_) => {}
            Err(broadcast::error::RecvError::Lagged(_)) => {
                let store = host.store();
                let epoch = store.index_epoch();
                send(
                    &tx,
                    HostFrame::CardsReset {
                        sub_id: sub_id.clone(),
                        reason: ResetReason::TooFarBehind,
                        epoch: epoch.clone(),
                    },
                );
                seen = CardsSeen::from_cursor(0);
                for card in store.cards() {
                    seen.fresh(&card.id, card.card_seq);
                    send(
                        &tx,
                        HostFrame::CardChanged {
                            sub_id: sub_id.clone(),
                            card: Box::new(card),
                        },
                    );
                }
                for bot in host.bots() {
                    send(
                        &tx,
                        HostFrame::BotChanged {
                            sub_id: sub_id.clone(),
                            bot: Box::new(bot),
                        },
                    );
                }
                send(
                    &tx,
                    HostFrame::CardsCaughtUp {
                        sub_id: sub_id.clone(),
                        cursor: CardCursor {
                            epoch,
                            card_seq: seen.cursor,
                        },
                    },
                );
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

struct Replay {
    epoch: Epoch,
    lines: Vec<LogLine>,
    last: u64,
    reset: Option<ResetReason>,
}
fn replay(
    store: &dyn ThreadStore,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
) -> Result<Replay, StoreError> {
    let epoch = store
        .thread_epoch(id)
        .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
    let last = store
        .last_seq(id)
        .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
    let mut reset = forced;
    let mut start = match after {
        Some(cursor) if reset.is_none() && cursor.epoch != epoch => {
            reset = Some(ResetReason::EpochChanged);
            None
        }
        Some(cursor) if reset.is_none() && cursor.seq > last => {
            reset = Some(ResetReason::InvalidCursor);
            None
        }
        Some(cursor) if reset.is_none() => Some(cursor.seq),
        _ => None,
    };
    if let Some(seq) = start {
        let lines = store.read_after(id, seq)?;
        let bytes: usize = lines
            .iter()
            .map(|line| {
                serde_json::to_vec(line)
                    .map(|v| v.len() + 1)
                    .map_err(|e| StoreError::Io(std::io::Error::other(e)))
            })
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .sum();
        if lines.len() > limits::REPLAY_MAX_EVENTS || bytes > limits::REPLAY_MAX_BYTES {
            reset = Some(ResetReason::TooFarBehind);
            start = None;
        } else {
            return Ok(Replay {
                epoch,
                lines,
                last,
                reset,
            });
        }
    }
    let from = match start {
        Some(v) => v,
        None => store
            .latest_checkpoint_seq(id)?
            .unwrap_or(1)
            .saturating_sub(1),
    };
    let lines = store.read_after(id, from)?;
    Ok(Replay {
        epoch,
        lines,
        last,
        reset,
    })
}
async fn do_replay(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    sub: &str,
    id: &ThreadId,
    after: Option<ThreadCursor>,
    forced: Option<ResetReason>,
) -> Option<u64> {
    let store = host.store();
    let read_id = id.clone();
    let result =
        tokio::task::spawn_blocking(move || replay(store.as_ref(), &read_id, after, forced)).await;
    let replay = match result {
        Ok(Ok(r)) => r,
        Ok(Err(StoreError::ThreadMissing(_))) => {
            send(
                tx,
                HostFrame::ThreadReset {
                    sub_id: sub.into(),
                    thread_id: id.clone(),
                    reason: ResetReason::ThreadMissing,
                    epoch: Epoch::new(""),
                },
            );
            return None;
        }
        Ok(Err(e)) => {
            error(tx, Some(sub.into()), None, "store_error", e);
            return None;
        }
        Err(e) => {
            error(tx, Some(sub.into()), None, "store_error", e);
            return None;
        }
    };
    if let Some(reason) = replay.reset {
        send(
            tx,
            HostFrame::ThreadReset {
                sub_id: sub.into(),
                thread_id: id.clone(),
                reason,
                epoch: replay.epoch.clone(),
            },
        );
    }
    let mut last = replay.last;
    for line in replay.lines {
        last = last.max(line.seq);
        send(
            tx,
            HostFrame::ThreadEvent {
                sub_id: sub.into(),
                thread_id: id.clone(),
                line: Box::new(line),
            },
        );
    }
    send(
        tx,
        HostFrame::ThreadCaughtUp {
            sub_id: sub.into(),
            thread_id: id.clone(),
            cursor: ThreadCursor {
                epoch: replay.epoch,
                seq: last,
            },
        },
    );
    Some(last)
}
async fn thread(
    host: Arc<dyn WsHost>,
    tx: Tx,
    sub: String,
    id: ThreadId,
    after: Option<ThreadCursor>,
    mut resync: mpsc::UnboundedReceiver<ItemId>,
) {
    let (mut rx, snapshot) = host.watch_thread(&id);
    let Some(mut last) = do_replay(&host, &tx, &sub, &id, after, None).await else {
        return;
    };
    let mut texts = HashMap::<ItemId, (goat2_contracts::ContentStreamKind, String)>::new();
    for item in snapshot {
        send(
            &tx,
            HostFrame::TextAppend {
                sub_id: sub.clone(),
                thread_id: id.clone(),
                item_id: item.item_id.clone(),
                offset: 0,
                stream_kind: wire_kind(item.stream_kind),
                text: item.text.clone(),
            },
        );
        texts.insert(item.item_id, (item.stream_kind, item.text));
    }
    // The agent cursor (P3-K): after thread_caught_up, the latest snapshot of each live target, then
    // the host's coalesced snapshots. Ephemeral: never part of the replayed log.
    let (cursors, mut cursor_rx) = host.watch_cursor(&id);
    for snapshot in cursors {
        send(
            &tx,
            HostFrame::AgentCursor {
                sub_id: sub.clone(),
                thread_id: id.clone(),
                snapshot,
            },
        );
    }
    let mut cursor_open = true;
    loop {
        tokio::select! {
            cursor=cursor_rx.recv(), if cursor_open => match cursor {
                Some(snapshot) => send(&tx, HostFrame::AgentCursor { sub_id: sub.clone(), thread_id: id.clone(), snapshot }),
                None => cursor_open = false,
            },
            requested=resync.recv()=>{if let Some(item_id)=requested && let Some((kind,text))=texts.get(&item_id) {send(&tx,HostFrame::TextAppend{sub_id:sub.clone(),thread_id:id.clone(),item_id,offset:0,stream_kind:wire_kind(*kind),text:text.clone()});}},
            update=rx.recv()=>match update {
                Ok(ThreadLive::Line(line)) if line.seq>last => {last=line.seq;send(&tx,HostFrame::ThreadEvent{sub_id:sub.clone(),thread_id:id.clone(),line:Box::new((*line).clone())});},
                Ok(ThreadLive::Text{item_id,offset,stream_kind,text}) => {
                let (_,buffer)=texts.entry(item_id.clone()).or_insert_with(|| (stream_kind, String::new()));
                let length=buffer.encode_utf16().count() as u64;
                if offset == length { buffer.push_str(&text); send(&tx,HostFrame::TextAppend{sub_id:sub.clone(),thread_id:id.clone(),item_id,offset,stream_kind:wire_kind(stream_kind),text}); }
                else if offset < length && text_matches_at(buffer, offset, &text) { /* already included in snapshot */ }
                else { // Refresh rather than retain an incomplete or divergent streaming buffer.
                    let (new_rx, items)=host.watch_thread(&id); rx=new_rx; texts.clear();
                    let Some(seq)=do_replay(&host,&tx,&sub,&id,None,Some(ResetReason::TooFarBehind)).await else {return};last=seq;
                    for item in items { send(&tx,HostFrame::TextAppend{sub_id:sub.clone(),thread_id:id.clone(),item_id:item.item_id.clone(),offset:0,stream_kind:wire_kind(item.stream_kind),text:item.text.clone()}); texts.insert(item.item_id,(item.stream_kind,item.text)); }
                }
            },
                Ok(ThreadLive::Usage{usage,updated_at})=>{send(&tx,HostFrame::ThreadUsage{sub_id:sub.clone(),thread_id:id.clone(),usage:*usage,updated_at});},
                Ok(ThreadLive::TextDone{item_id})=>{texts.remove(&item_id);},
                Ok(ThreadLive::Reset{reason,..}) => { let (new_rx,items)=host.watch_thread(&id);rx=new_rx;texts.clear(); let Some(seq)=do_replay(&host,&tx,&sub,&id,None,Some(reason)).await else {return};last=seq; for item in items {send(&tx,HostFrame::TextAppend{sub_id:sub.clone(),thread_id:id.clone(),item_id:item.item_id.clone(),offset:0,stream_kind:wire_kind(item.stream_kind),text:item.text.clone()});texts.insert(item.item_id,(item.stream_kind,item.text));} },
                Ok(_) => {},
                Err(broadcast::error::RecvError::Lagged(_)) => {let (new_rx,items)=host.watch_thread(&id);rx=new_rx;texts.clear(); let Some(seq)=do_replay(&host,&tx,&sub,&id,None,Some(ResetReason::TooFarBehind)).await else {return};last=seq; for item in items {send(&tx,HostFrame::TextAppend{sub_id:sub.clone(),thread_id:id.clone(),item_id:item.item_id.clone(),offset:0,stream_kind:wire_kind(item.stream_kind),text:item.text.clone()});texts.insert(item.item_id,(item.stream_kind,item.text));}},
                Err(broadcast::error::RecvError::Closed)=>return,
            }
        }
    }
}

fn wire_kind(
    kind: goat2_contracts::ContentStreamKind,
) -> Option<goat2_contracts::ContentStreamKind> {
    (kind != goat2_contracts::ContentStreamKind::AssistantText).then_some(kind)
}

// Offsets on the wire count UTF-16 code units; an already snapshotted chunk is suppressed.
fn text_matches_at(buffer: &str, offset: u64, text: &str) -> bool {
    let units: Vec<u16> = buffer.encode_utf16().collect();
    let chunk: Vec<u16> = text.encode_utf16().collect();
    let Ok(start) = usize::try_from(offset) else {
        return false;
    };
    units
        .get(start..)
        .is_some_and(|tail| tail.starts_with(&chunk))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_selection() -> goat2_contracts::ModelSelection {
        goat2_contracts::ModelSelection {
            instance_id: "codex".into(),
            model: "m".into(),
            options: None,
        }
    }
    use crate::{
        api::{
            BotProfile, Command, CommandReply, CommandValue, Reason, StreamingItem, command_error,
        },
        store::LaneAStore,
    };
    use async_trait::async_trait;
    use goat2_contracts::{
        EngineConfig, FollowUpMode, LogEvent, ThreadCard, ThreadChanged, ThreadCreated, ThreadKind,
    };
    use tokio::net::{TcpListener, TcpStream};
    use tokio_tungstenite::{
        MaybeTlsStream, WebSocketStream, tungstenite::Message as ClientMessage,
    };
    type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
    struct Fake {
        store: Arc<LaneAStore>,
        cards: broadcast::Sender<CardUpdate>,
        lines: broadcast::Sender<ThreadLive>,
        inject_line: std::sync::atomic::AtomicBool,
        stalled_ms: std::sync::atomic::AtomicU64,
        terminals: Option<Arc<crate::terminal::TerminalService>>,
        cursor: Arc<crate::cursor::CursorHub>,
    }
    #[async_trait]
    impl WsHost for Fake {
        fn watch_cursor(
            &self,
            thread_id: &ThreadId,
        ) -> (
            Vec<goat2_contracts::AgentCursorSnapshot>,
            mpsc::UnboundedReceiver<goat2_contracts::AgentCursorSnapshot>,
        ) {
            self.cursor.subscribe(thread_id)
        }
        fn ui_token(&self) -> String {
            "secret".into()
        }
        fn store(&self) -> Arc<dyn ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<BotProfile> {
            vec![]
        }
        fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
            self.cards.subscribe()
        }
        fn watch_thread(
            &self,
            _: &ThreadId,
        ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
            let rx = self.lines.subscribe();
            if self
                .inject_line
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                let line = self
                    .store
                    .read_after(&ThreadId::from("t"), 0)
                    .unwrap()
                    .pop()
                    .unwrap();
                self.lines.send(ThreadLive::Line(Arc::new(line))).unwrap();
            }
            (
                rx,
                vec![StreamingItem {
                    item_id: ItemId::from("item"),
                    stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                    text: "hello".into(),
                }],
            )
        }
        fn stalled_ms_since(&self, _: Instant) -> u64 {
            self.stalled_ms.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn terminals(&self) -> Option<Arc<crate::terminal::TerminalService>> {
            self.terminals.clone()
        }
        async fn command(&self, command: Command) -> CommandReply {
            if matches!(command, Command::RenameThread { .. }) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            match command {
                Command::StopThread { .. } => Ok(CommandValue {
                    thread_id: Some("t".into()),
                    ..Default::default()
                }),
                _ => Err(command_error(Reason::NotAllowed, "refused")),
            }
        }
    }
    fn created() -> ThreadCreated {
        ThreadCreated {
            kind: ThreadKind::User,
            title: "test".into(),
            project_id: None,
            bot_id: None,
            side_chat_of: None,
            parent: None,
            engine: EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: test_selection(),
                runtime_mode: goat2_contracts::RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            follow_up_mode: FollowUpMode::Steer,
        }
    }
    async fn setup() -> (tempfile::TempDir, Arc<Fake>, String) {
        setup_with(None).await
    }
    async fn setup_with(
        terminals: Option<Arc<crate::terminal::TerminalService>>,
    ) -> (tempfile::TempDir, Arc<Fake>, String) {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(LaneAStore::open(dir.path()).unwrap().0);
        store.create(&ThreadId::from("t"), created()).unwrap();
        let (cards, _) = broadcast::channel(256);
        let (lines, _) = broadcast::channel(256);
        let host = Arc::new(Fake {
            store,
            cards,
            lines,
            inject_line: std::sync::atomic::AtomicBool::new(false),
            stalled_ms: std::sync::atomic::AtomicU64::new(0),
            terminals,
            cursor: crate::cursor::CursorHub::new(),
        });
        tokio::spawn(host.cursor.clone().run());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let router = router(host.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        (dir, host, format!("ws://{addr}/ws"))
    }
    async fn connect(url: &str) -> Socket {
        tokio_tungstenite::connect_async(format!("{url}?token=secret"))
            .await
            .unwrap()
            .0
    }
    async fn write(ws: &mut Socket, value: Value) {
        ws.send(ClientMessage::Text(value.to_string().into()))
            .await
            .unwrap();
    }
    async fn read(ws: &mut Socket) -> Value {
        let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        serde_json::from_str(msg.to_text().unwrap()).unwrap()
    }
    #[tokio::test]
    async fn auth_commands_bad_frame_and_page() {
        let (_dir, _host, url) = setup().await;
        let err = tokio_tungstenite::connect_async(format!("{url}?token=bad"))
            .await
            .unwrap_err();
        assert!(
            matches!(err,tokio_tungstenite::tungstenite::Error::Http(ref r) if r.status()==401)
        );
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"stop_thread","reqId":"1","clientRequestId":"one","threadId":"t"}),
        )
        .await;
        assert_eq!(
            read(&mut ws).await,
            json!({"type":"command_result","reqId":"1","ok":true,"value":{"threadId":"t"}})
        );
        write(
            &mut ws,
            json!({"type":"resume_queue","reqId":"2","clientRequestId":"two","threadId":"t"}),
        )
        .await;
        let refused = read(&mut ws).await;
        assert_eq!(refused["error"]["code"], "permission_denied");
        assert_eq!(refused["error"]["reason"], "not_allowed");
        write(&mut ws, json!({"type":"garbage"})).await;
        assert_eq!(read(&mut ws).await["code"], "bad_frame");
        // A malformed frame's error never quotes its input: serde would echo a credentials value.
        let secret = "SECRET_SENTINEL_ws";
        for frame in [
            json!({"type":"provider_auth_respond","reqId":"s","clientRequestId":"s","instanceId":"codex",
                "flowId":"f","interactionId":"i","response":{"type":"credentials","values":secret}}),
            json!({"type":"provider_auth_respond","reqId":"s","clientRequestId":"s","instanceId":"codex",
                "flowId":"f","interactionId":"i","response":{"type":"terminal","data":secret,"size":secret}}),
            json!({"type":"send_input","reqId":"s","clientRequestId":"s","threadId":"t","text":secret,"mode":secret}),
        ] {
            write(&mut ws, frame).await;
            let reply = read(&mut ws).await;
            assert_eq!(reply["code"], "bad_frame");
            assert!(!reply.to_string().contains(secret), "{reply}");
        }
        ws.send(ClientMessage::Text(
            format!("{{\"values\":\"{secret}").into(),
        ))
        .await
        .unwrap();
        let reply = read(&mut ws).await;
        assert_eq!(reply["code"], "bad_frame");
        assert!(!reply.to_string().contains(secret), "{reply}");
        write(
            &mut ws,
            json!({"type":"read_page","reqId":"3","threadId":"t","before":10,"limit":1}),
        )
        .await;
        let page = read(&mut ws).await;
        assert_eq!(page["type"], "page");
        assert_eq!(page["lines"].as_array().unwrap().len(), 1);
        assert_eq!(page["hasMore"], false);
    }
    #[tokio::test]
    async fn cards_initial_live_and_epoch_reset() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_cards","subId":"c","after":{"epoch":"old","cardSeq":0}}),
        )
        .await;
        assert_eq!(read(&mut ws).await["reason"], "epoch_changed");
        assert_eq!(read(&mut ws).await["type"], "card_changed");
        assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
        let result = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                    title: Some("next".into()),
                    ..Default::default()
                }))],
            )
            .unwrap();
        host.cards
            .send(CardUpdate::Changed(Arc::new(result.card)))
            .unwrap();
        assert_eq!(read(&mut ws).await["card"]["title"], "next");
        let bot = BotProfile {
            bot_id: "b".into(),
            name: "bot".into(),
            purpose: "test".into(),
            face: goat2_contracts::BotFace {
                shape: "round".into(),
                color: "blue".into(),
                goat: false,
            },
            role: goat2_contracts::BotRole::Member,
            session_thread_id: "t".into(),
            default_model_selection: test_selection(),
            instructions: None,
        };
        host.cards
            .send(CardUpdate::BotChanged(Arc::new(bot)))
            .unwrap();
        assert_eq!(read(&mut ws).await["bot"]["botId"], "b");
        host.cards
            .send(CardUpdate::BotRemoved { bot_id: "b".into() })
            .unwrap();
        assert_eq!(read(&mut ws).await["botId"], "b");
        let card_seq = host.store.cards_after(None).cursor.card_seq + 1;
        host.store.delete(&ThreadId::from("t")).unwrap();
        host.cards
            .send(CardUpdate::Removed {
                thread_id: "t".into(),
                card_seq,
            })
            .unwrap();
        assert_eq!(read(&mut ws).await["type"], "card_removed");
        // Reconnecting with a cursor from before the deletion resets instead of a delta.
        let mut again = connect(&url).await;
        write(
            &mut again,
            json!({"type":"subscribe_cards","subId":"c2","after":{"epoch":host.store.index_epoch(),"cardSeq":1}}),
        )
        .await;
        let reset = read(&mut again).await;
        assert_eq!(reset["type"], "cards_reset");
        // The store's reason for a cursor older than a deletion (lane A DESIGN.md cursor table).
        assert_eq!(reset["reason"], "thread_missing");
    }

    /// Lane D, Part 1 demo criterion 2: cards are published after the store append, outside any
    /// lock, so thread X's card can reach a subscription after thread Y's newer one. X's card
    /// still goes out; only an older card of the same thread is dropped.
    #[tokio::test]
    async fn a_card_published_after_another_threads_newer_card_still_goes_out() {
        let (_dir, host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        let first = read(&mut ws).await;
        assert_eq!(first["type"], "card_changed");
        let base: ThreadCard = serde_json::from_value(first["card"].clone()).unwrap();
        assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
        let card = |id: &str, seq: u64, title: &str| {
            let mut c = base.clone();
            c.id = ThreadId::from(id);
            c.card_seq = seq;
            c.title = title.into();
            CardUpdate::Changed(Arc::new(c))
        };
        // Y's card 60 overtakes X's card 50.
        host.cards.send(card("y", 60, "y queued")).unwrap();
        host.cards.send(card("x", 50, "x queued")).unwrap();
        let got = read(&mut ws).await;
        assert_eq!(
            (got["card"]["id"].clone(), got["card"]["cardSeq"].clone()),
            (json!("y"), json!(60))
        );
        let got = read(&mut ws).await;
        assert_eq!(got["card"]["title"], "x queued", "{got}");
        // An older card of the same thread is still dropped.
        host.cards.send(card("x", 45, "x stale")).unwrap();
        host.cards.send(card("x", 51, "x running")).unwrap();
        assert_eq!(read(&mut ws).await["card"]["title"], "x running");
        // A removal follows the same per-thread rule.
        host.cards
            .send(CardUpdate::Removed {
                thread_id: "y".into(),
                card_seq: 61,
            })
            .unwrap();
        host.cards.send(card("y", 59, "y stale")).unwrap();
        host.cards.send(card("x", 52, "x done")).unwrap();
        assert_eq!(read(&mut ws).await["type"], "card_removed");
        assert_eq!(read(&mut ws).await["card"]["title"], "x done");
    }

    #[test]
    fn cards_seen_judges_each_thread_by_its_own_last_card() {
        let x = ThreadId::from("x");
        let y = ThreadId::from("y");
        let mut seen = CardsSeen::from_cursor(10);
        assert!(!seen.fresh(&x, 9), "in the client's cache at its cursor");
        assert!(seen.fresh(&y, 60));
        assert!(
            seen.fresh(&x, 50),
            "another thread's newer card does not hide it"
        );
        assert!(!seen.fresh(&x, 50));
        assert!(!seen.fresh(&x, 45));
        assert_eq!(seen.cursor, 60);
    }

    #[tokio::test]
    async fn agent_cursor_replays_after_caught_up_then_streams_coalesced_until_the_end() {
        use crate::cursor::{CursorHideReason, ScreenTargetKind, ScreenTargetRef};
        let (_dir, host, url) = setup().await;
        let phases = host.cursor.phases();
        let target = ScreenTargetRef {
            thread_id: ThreadId::from("t"),
            id: "tab".into(),
            kind: ScreenTargetKind::Tab,
            environment_id: "env".into(),
            run_id: "run".into(),
            turn_id: "turn".into(),
            generation: 1,
        };
        let point = |fx| goat2_contracts::AgentCursorPoint { fx, fy: 0.5 };
        let _call = phases.track(&target, 1.into());
        phases.pointed(&target, point(0.25), false);
        tokio::time::sleep(Duration::from_millis(100)).await; // the held move goes out
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        loop {
            if read(&mut ws).await["type"] == "thread_caught_up" {
                break;
            }
        }
        assert_eq!(read(&mut ws).await["text"], "hello");
        // The replay: the live target's latest snapshot, with its point.
        let replay = read(&mut ws).await;
        assert_eq!(replay["type"], "agent_cursor");
        assert_eq!(
            (replay["subId"].as_str(), replay["threadId"].as_str()),
            (Some("s"), Some("t"))
        );
        assert_eq!(replay["snapshot"]["phase"], "moving");
        assert_eq!(replay["snapshot"]["point"]["fx"], 0.25);
        // Live: a burst of moves arrives coalesced, the last point last.
        for i in 0..10 {
            phases.pointed(&target, point(0.5 + i as f64 / 100.0), false);
        }
        let mut last = read(&mut ws).await;
        while last["snapshot"]["point"]["fx"] != 0.59 {
            last = read(&mut ws).await;
        }
        assert_eq!(last["type"], "agent_cursor");
        // The end: a final hidden snapshot, so a reconnect draws nothing stale.
        phases.ended(&target, CursorHideReason::Ended);
        let end = read(&mut ws).await;
        assert_eq!(end["snapshot"]["phase"], "hidden");
        let mut again = connect(&url).await;
        write(
            &mut again,
            json!({"type":"subscribe_thread","subId":"s2","threadId":"t"}),
        )
        .await;
        loop {
            if read(&mut again).await["type"] == "thread_caught_up" {
                break;
            }
        }
        assert_eq!(read(&mut again).await["text"], "hello");
        assert!(
            tokio::time::timeout(Duration::from_millis(150), again.next())
                .await
                .is_err(),
            "no stale cursor replayed"
        );
    }
    #[tokio::test]
    async fn thread_replay_cursors_stream_resync_and_page() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        let epoch = host.store.thread_epoch(&id).unwrap();
        for _ in 0..3 {
            host.store
                .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
                .unwrap();
        }
        let mut ws = connect(&url).await;
        write(&mut ws,json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":epoch,"seq":2}})).await;
        assert_eq!(read(&mut ws).await["line"]["seq"], 3);
        assert_eq!(read(&mut ws).await["line"]["seq"], 4);
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
        assert_eq!(read(&mut ws).await["text"], "hello");
        host.lines
            .send(ThreadLive::Text {
                item_id: ItemId::from("item"),
                stream_kind: goat2_contracts::ContentStreamKind::AssistantText,
                offset: 5,
                text: "!".into(),
            })
            .unwrap();
        assert_eq!(read(&mut ws).await["offset"], 5);
        write(
            &mut ws,
            json!({"type":"resync_item","subId":"s","itemId":"item"}),
        )
        .await;
        assert_eq!(read(&mut ws).await["text"], "hello!");
        write(
            &mut ws,
            json!({"type":"read_page","reqId":"p","threadId":"t","before":5,"limit":2}),
        )
        .await;
        assert_eq!(read(&mut ws).await["hasMore"], true);
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"missing","threadId":"missing"}),
        )
        .await;
        assert_eq!(read(&mut ws).await["reason"], "thread_missing");
        for (sub, cursor, reason) in [
            ("old", json!({"epoch":"old","seq":1}), "epoch_changed"),
            ("invalid", json!({"epoch":epoch,"seq":99}), "invalid_cursor"),
        ] {
            write(
                &mut ws,
                json!({"type":"subscribe_thread","subId":sub,"threadId":"t","after":cursor}),
            )
            .await;
            assert_eq!(read(&mut ws).await["reason"], reason);
            for _ in 0..4 {
                assert_eq!(read(&mut ws).await["type"], "thread_event");
            }
            assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
            let _ = read(&mut ws).await;
        }
        write(&mut ws,json!({"type":"subscribe_thread","subId":"equal","threadId":"t","after":{"epoch":epoch,"seq":4}})).await;
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
        let _ = read(&mut ws).await;
    }
    #[tokio::test]
    async fn too_far_behind_resets() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        let epoch = host.store.thread_epoch(&id).unwrap();
        host.store
            .append(
                &id,
                (0..129)
                    .map(|_| LogEvent::ThreadChanged(Box::default()))
                    .collect(),
            )
            .unwrap();
        let mut ws = connect(&url).await;
        write(&mut ws,json!({"type":"subscribe_thread","subId":"s","threadId":"t","after":{"epoch":epoch,"seq":1}})).await;
        assert_eq!(read(&mut ws).await["reason"], "too_far_behind");
    }
    #[tokio::test]
    async fn replay_deduplicates_buffered_live_lines_and_none_replays() {
        let (_dir, host, url) = setup().await;
        host.inject_line
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        assert_eq!(read(&mut ws).await["line"]["seq"], 1);
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
        assert_eq!(read(&mut ws).await["offset"], 0);
        let result = host
            .store
            .append(
                &ThreadId::from("t"),
                vec![LogEvent::ThreadChanged(Box::default())],
            )
            .unwrap();
        host.lines
            .send(ThreadLive::Line(Arc::new(result.lines[0].clone())))
            .unwrap();
        assert_eq!(read(&mut ws).await["line"]["seq"], 2);
    }
    #[test]
    fn utf16_snapshot_deduplication() {
        assert!(text_matches_at("A😀B", 1, "😀"));
        assert!(!text_matches_at("A😀B", 1, "X"));
        assert!(!text_matches_at("A😀B", 4, "C"));
    }
    #[tokio::test]
    async fn slow_command_does_not_block_subscriptions() {
        let (_dir, _host, url) = setup().await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"rename_thread","reqId":"slow","clientRequestId":"slow-key","threadId":"t","title":"x"}),
        )
        .await;
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        assert_eq!(read(&mut ws).await["type"], "card_changed");
        assert_eq!(read(&mut ws).await["type"], "cards_caught_up");
        assert_eq!(read(&mut ws).await["reqId"], "slow");
    }
    #[tokio::test]
    async fn ping_timeout_excludes_host_stall() {
        let (_dir, host, _url) = setup().await;
        host.stalled_ms
            .store(1000, std::sync::atomic::Ordering::SeqCst);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = router_with(
            host.clone(),
            WsOptions {
                ping_interval: Duration::from_millis(30),
            },
        );
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut ws = connect(&format!("ws://{addr}/ws")).await;
        for _ in 0..4 {
            assert_eq!(read(&mut ws).await["type"], "ping");
        }
        host.stalled_ms
            .store(0, std::sync::atomic::Ordering::SeqCst);
        let message = tokio::time::timeout(Duration::from_secs(1), ws.next())
            .await
            .unwrap();
        assert!(
            message.is_none()
                || matches!(message, Some(Err(_)))
                || matches!(message, Some(Ok(ClientMessage::Close(_))))
        );
    }
    #[tokio::test]
    async fn checkpoint_is_first_replayed_line() {
        let (_dir, host, url) = setup().await;
        let id = ThreadId::from("t");
        host.store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
        // The store writes a checkpoint after every run.finished (seq 6 here).
        let run: goat2_contracts::RunId = "run_1".into();
        host.store
            .append(
                &id,
                vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: run.clone(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                })],
            )
            .unwrap();
        host.store
            .append(
                &id,
                vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: run,
                    outcome: goat2_contracts::RunOutcome::Completed,
                    reason: None,
                    token_usage: None,
                })],
            )
            .unwrap();
        host.store
            .append(&id, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
        let checkpoint = host.store.latest_checkpoint_seq(&id).unwrap().unwrap();
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_thread","subId":"s","threadId":"t"}),
        )
        .await;
        let first = read(&mut ws).await;
        assert_eq!(first["line"]["seq"], checkpoint);
        assert_eq!(first["line"]["type"], "checkpoint");
        assert_eq!(read(&mut ws).await["line"]["seq"], checkpoint + 1);
        assert_eq!(read(&mut ws).await["type"], "thread_caught_up");
    }
    #[tokio::test]
    async fn bearer_header_authorizes_upgrade() {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let (_dir, _host, url) = setup().await;
        let mut request = url.into_client_request().unwrap();
        request
            .headers_mut()
            .insert("Authorization", "Bearer secret".parse().unwrap());
        let (mut ws, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        write(&mut ws, json!({"type":"subscribe_cards","subId":"c"})).await;
        assert_eq!(read(&mut ws).await["type"], "card_changed");
    }

    /// The next frame matching `want` (pings and other frames in between are skipped).
    async fn read_until(ws: &mut Socket, want: impl Fn(&Value) -> bool) -> Value {
        loop {
            let frame = read(ws).await;
            if want(&frame) {
                return frame;
            }
        }
    }

    #[tokio::test]
    async fn terminal_frames_open_stream_type_list_and_close_and_refuse_foreign_terminals() {
        use crate::terminal::fake_core::{FakeCore, record};
        let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            crate::terminal::TerminalConfig {
                data_dir: "/Users/test/.goat2-dev".into(),
                socket: core.socket.clone(),
                hc_program: None,
                history_lines: 5_000,
                history_bytes: 1 << 20,
            },
        ));
        let (_dir, _host, url) = setup_with(Some(terminals)).await;
        let mut ws = connect(&url).await;
        let result =
            |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;

        write(&mut ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
        let opened = read_until(&mut ws, result("o1")).await;
        assert_eq!(opened["ok"], true, "{opened}");
        let terminal = opened["value"]["terminal"].clone();
        assert_eq!(
            terminal["cwd"], "/tmp",
            "the thread's folder is the default"
        );
        assert_eq!(terminal["threadId"], "t");
        let id = terminal["terminalId"].as_str().unwrap().to_string();

        write(
            &mut ws,
            json!({"type":"subscribe_terminal","subId":"s1","terminalId":id,"cols":80,"rows":24}),
        )
        .await;
        let mut shown = String::new();
        while !shown.contains("PAINT") {
            let out = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
            assert!(out["cursor"]["epoch"].is_u64());
            shown.push_str(out["data"].as_str().unwrap());
        }
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
        )
        .await;
        let echo = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
        assert_eq!(echo["data"], "echo:ls\r");

        write(
            &mut ws,
            json!({"type":"terminal_list","reqId":"l1","clientRequestId":"k2","threadId":"t"}),
        )
        .await;
        let listed = read_until(&mut ws, result("l1")).await;
        assert_eq!(
            listed["value"]["terminals"].as_array().unwrap().len(),
            1,
            "{listed}"
        );

        // A person's own terminal: refused, and input to it is an error frame.
        write(
            &mut ws,
            json!({"type":"terminal_close","reqId":"c0","clientRequestId":"k3","terminalId":"t1"}),
        )
        .await;
        let refused = read_until(&mut ws, result("c0")).await;
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["error"]["reason"], "not_allowed");
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":"t1","data":"rm -rf /\r"}),
        )
        .await;
        let err = read_until(&mut ws, |f| f["type"] == "error").await;
        assert_eq!(err["code"], "terminal_error");

        write(
            &mut ws,
            json!({"type":"terminal_close","reqId":"c1","clientRequestId":"k4","terminalId":id}),
        )
        .await;
        let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(exited["reason"], "killed");
        assert_eq!(exited["subId"], "s1");
        assert!(
            core.log().iter().all(|l| l.split(' ').nth(1) != Some("t1")),
            "{:?}",
            core.log()
        );
    }

    async fn open_and_watch(ws: &mut Socket) -> String {
        write(ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
        let opened = read_until(ws, |f| f["type"] == "command_result" && f["reqId"] == "o1").await;
        let id = opened["value"]["terminal"]["terminalId"]
            .as_str()
            .unwrap()
            .to_string();
        write(
            ws,
            json!({"type":"subscribe_terminal","subId":"s1","terminalId":id,"cols":80,"rows":24}),
        )
        .await;
        let mut shown = String::new();
        while !shown.contains("PAINT") {
            shown.push_str(
                read_until(ws, |f| f["type"] == "terminal_output").await["data"]
                    .as_str()
                    .unwrap(),
            );
        }
        id
    }

    async fn terminal_setup() -> (
        crate::terminal::fake_core::FakeCore,
        tempfile::TempDir,
        String,
    ) {
        let core = crate::terminal::fake_core::FakeCore::start(vec![]).await;
        let terminals = Arc::new(crate::terminal::TerminalService::new(
            crate::terminal::TerminalConfig {
                data_dir: "/Users/test/.goat2-dev".into(),
                socket: core.socket.clone(),
                hc_program: None,
                history_lines: 5_000,
                history_bytes: 1 << 20,
            },
        ));
        let (dir, _host, url) = setup_with(Some(terminals)).await;
        (core, dir, url)
    }

    #[tokio::test]
    async fn a_terminal_that_loses_goats_labels_ends_its_stream_with_not_owned() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.relabel(&id, json!({}));
        let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(exited["reason"], "not_owned");
    }

    #[tokio::test]
    async fn output_split_inside_a_character_arrives_whole() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.emit(&id, &[0xEA, 0xB0]);
        core.emit(&id, &[0x80, b'!']);
        let mut shown = String::new();
        while !shown.contains('!') {
            shown.push_str(
                read_until(&mut ws, |f| f["type"] == "terminal_output").await["data"]
                    .as_str()
                    .unwrap(),
            );
        }
        assert_eq!(shown, "가!");
    }

    #[tokio::test]
    async fn a_kept_terminal_reports_its_loss_once_then_follows_the_new_shell() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.refuse_attach(true);
        core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
        let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(exited["reason"], "signaled");
        // Several restart waits pass with nothing sent (the test build waits 300 ms each).
        let quiet = tokio::time::timeout(
            Duration::from_millis(1_200),
            read_until(&mut ws, |f| f["type"] != "ping"),
        )
        .await;
        assert!(
            quiet.is_err(),
            "nothing while the new shell starts: {quiet:?}"
        );
        core.refuse_attach(false);
        core.event("restarted", &id);
        let fresh = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
        assert_eq!(fresh["reset"], true, "{fresh}");
        assert!(fresh["data"].as_str().unwrap().contains("PAINT"));
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":id,"data":"pwd\r"}),
        )
        .await;
        let echo = read_until(&mut ws, |f| {
            f["type"] == "terminal_output" && f["data"] != ""
        })
        .await;
        assert_eq!(echo["data"], "echo:pwd\r");
    }

    #[tokio::test]
    async fn a_kept_terminal_the_core_gives_up_on_reports_its_final_reason() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.refuse_attach(true);
        core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
        assert_eq!(
            read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
            "signaled"
        );
        core.finish(&id, "exited", Some(0));
        let last = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
        assert_eq!(
            (last["reason"].clone(), last["exitCode"].clone()),
            (json!("exited"), json!(0))
        );
    }

    #[tokio::test]
    async fn subscribe_with_a_zero_size_is_refused() {
        let (_core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        write(
            &mut ws,
            json!({"type":"subscribe_terminal","subId":"s9","terminalId":"t1","cols":0,"rows":24}),
        )
        .await;
        let err = read_until(&mut ws, |f| f["type"] == "error").await;
        assert_eq!(err["subId"], "s9");
    }

    #[tokio::test]
    async fn out_of_bounds_input_and_resize_are_refused_naming_only_the_terminal() {
        let (_core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        let secret = "hunter2-".repeat(8193); // 65,544 units, over v1's 65,536
        for (frame, problem) in [
            (
                json!({"type":"terminal_input","terminalId":id,"data":""}),
                "empty",
            ),
            (
                json!({"type":"terminal_input","terminalId":id,"data":secret}),
                "65536",
            ),
            (
                json!({"type":"terminal_resize","terminalId":id,"cols":1001,"rows":24}),
                "at most",
            ),
            (
                json!({"type":"terminal_resize","terminalId":id,"cols":80,"rows":501}),
                "at most",
            ),
            (
                json!({"type":"terminal_resize","terminalId":id,"cols":0,"rows":24}),
                "at least",
            ),
        ] {
            write(&mut ws, frame).await;
            let err = read_until(&mut ws, |f| f["type"] == "error").await;
            let message = err["message"].as_str().unwrap();
            assert!(message.starts_with(&format!("{id}: ")), "{message}");
            assert!(message.contains(problem), "{message}");
            assert!(!message.contains("hunter2"), "{message}");
            assert!(err.get("subId").is_none());
        }
        // Nothing refused reached the shell, and input still works afterwards.
        write(
            &mut ws,
            json!({"type":"terminal_input","terminalId":id,"data":"pwd\r"}),
        )
        .await;
        let echo = read_until(&mut ws, |f| {
            f["type"] == "terminal_output" && f["data"] != ""
        })
        .await;
        assert_eq!(echo["data"], "echo:pwd\r");
    }

    #[tokio::test]
    async fn a_message_over_the_size_cap_closes_the_connection() {
        let (_core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let big = "x".repeat(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES + 1);
        let _ = ws.send(ClientMessage::Text(big.into())).await;
        let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                match ws.next().await {
                    None | Some(Err(_)) | Some(Ok(ClientMessage::Close(_))) => return,
                    Some(Ok(_)) => {}
                }
            }
        })
        .await;
        assert!(
            closed.is_ok(),
            "connection stayed open after an oversized message"
        );
    }

    #[tokio::test]
    async fn a_takeover_while_the_shell_restarts_ends_with_not_owned_at_once() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.refuse_attach(true);
        core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
        assert_eq!(
            read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
            "signaled"
        );
        core.relabel(&id, json!({}));
        let last = tokio::time::timeout(
            Duration::from_millis(150),
            read_until(&mut ws, |f| {
                f["type"] == "terminal_exited" || f["type"] == "error"
            }),
        )
        .await
        .expect("before the next restart check (300 ms in tests)");
        assert_eq!(
            (last["type"].clone(), last["reason"].clone()),
            (json!("terminal_exited"), json!("not_owned"))
        );
    }

    #[tokio::test]
    async fn the_core_finishing_a_restarting_terminal_reports_the_final_reason_at_once() {
        let (core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        let id = open_and_watch(&mut ws).await;
        core.refuse_attach(true);
        core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
        assert_eq!(
            read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
            "signaled"
        );
        core.finish(&id, "killed", None);
        core.event_with(
            "finished",
            &id,
            json!({"reason": "killed", "exit_code": null, "signal": null, "finished_ms": 1}),
        );
        let last = tokio::time::timeout(
            Duration::from_millis(150),
            read_until(&mut ws, |f| f["type"] == "terminal_exited"),
        )
        .await
        .expect("before the next restart check (300 ms in tests)");
        assert_eq!(last["reason"], "killed");
    }

    #[tokio::test]
    async fn a_repeated_terminal_open_says_deduped() {
        let (_core, _dir, url) = terminal_setup().await;
        let mut ws = connect(&url).await;
        for (req, deduped) in [("o1", serde_json::Value::Null), ("o2", json!(true))] {
            write(&mut ws, json!({"type":"terminal_open","reqId":req,"clientRequestId":"same","threadId":"t","cols":80,"rows":24})).await;
            let reply = read_until(&mut ws, |f| {
                f["type"] == "command_result" && f["reqId"] == req
            })
            .await;
            assert_eq!(reply["value"]["deduped"], deduped, "{reply}");
        }
    }
}
