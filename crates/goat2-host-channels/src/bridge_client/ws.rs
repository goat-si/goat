//! Outbound channels-bridge WebSocket runner, proactive JWT refresh, bounded jittered backoff,
//! and inbound frame parsing/ack workers.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt as _, StreamExt as _};
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::{
    Error as WsErr, Message, client::IntoClientRequest as _, http::HeaderValue,
    protocol::WebSocketConfig,
};

use crate::util::{jstr, now_ms};

use super::http::BridgeClientConfig;
use super::{BRIDGE_WS_CLOSE_REVOKED, sanitize};

#[async_trait]
pub trait BridgeJwtProvider: Send + Sync + 'static {
    async fn current_jwt(&self) -> Option<String>;
}

#[async_trait]
pub trait BridgeInboundHandler: Send + Sync + 'static {
    async fn handle_frame(&self, frame: BridgeInboundFrame) -> Result<(), String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeWsState {
    Disconnected,
    Connecting,
    Connected,
    Backoff,
    Revoked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeWsExit {
    Shutdown,
    Revoked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "frameKind", rename_all = "snake_case")]
pub enum BridgeInboundFrame {
    SlackEvent(Value),
    DiscordInteraction(Value),
    TelegramUpdate(Value),
    TelegramDeeplinkBound {
        connection_id: String,
        chat_id: String,
        bot_id: Option<String>,
        raw: Value,
    },
}

impl BridgeInboundFrame {
    /// A press of Stop. A message is handled until the Hub confirms it, which can take its whole
    /// turn, so the press that ends that turn cannot wait behind it.
    pub(super) fn is_stop(&self) -> bool {
        match self {
            Self::SlackEvent(v) => matches!(
                v["kind"].as_str(),
                Some("interaction" | "agent_session_stopped")
            ),
            Self::DiscordInteraction(v) | Self::TelegramUpdate(v) => {
                jstr(v, "text").is_some_and(|text| crate::telegram::is_stop_callback_data(&text))
            }
            Self::TelegramDeeplinkBound { .. } => false,
        }
    }
}

type BridgeAck = (Option<String>, Option<String>);
type BridgeWork = (Option<String>, Option<String>, BridgeInboundFrame);

/// Handles its frames one by one, and acknowledges those that were handled.
fn spawn_frame_worker(
    handler: Arc<dyn BridgeInboundHandler>,
    acks: mpsc::UnboundedSender<BridgeAck>,
) -> mpsc::Sender<BridgeWork> {
    let (work_tx, mut work_rx) = mpsc::channel::<BridgeWork>(64);
    tokio::spawn(async move {
        while let Some((dk, did, frame)) = work_rx.recv().await {
            match handler.handle_frame(frame).await {
                Ok(()) => {
                    let _ = acks.send((dk, did));
                }
                Err(err) => {
                    tracing::warn!(error = %sanitize(&err, &[]), "bridge inbound handler failed; skipping ack")
                }
            }
        }
    });
    work_tx
}

fn jwt_exp_secs(jwt: &str) -> Option<u64> {
    serde_json::from_slice::<Value>(&URL_SAFE_NO_PAD.decode(jwt.split('.').nth(1)?).ok()?)
        .ok()?
        .get("exp")?
        .as_u64()
}

pub fn backoff_with_jitter(attempt: u32, base: Duration, max: Duration) -> Duration {
    let ms = base
        .saturating_mul(1u32.checked_shl(attempt.min(16)).unwrap_or(u32::MAX))
        .min(max)
        .as_millis() as u64;
    if ms <= 1 {
        return Duration::from_millis(ms);
    }
    let half = ms / 2;
    Duration::from_millis(half.saturating_add(rand::rng().random_range(0..=half)))
}

fn parse_inbound_frame(v: &Value) -> Option<(Option<String>, Option<String>, BridgeInboundFrame)> {
    use BridgeInboundFrame::*;
    let tg = |o: &Value, k: &str| TelegramDeeplinkBound {
        connection_id: jstr(o, "connectionId").unwrap_or_default(),
        chat_id: jstr(o, k)
            .or_else(|| jstr(o, "externalScopeId"))
            .unwrap_or_default(),
        bot_id: jstr(o, "botId"),
        raw: o.clone(),
    };
    let dk = jstr(v, "dedupKey");
    let did =
        jstr(v, "deliveryId").or_else(|| v.get("event").and_then(|ev| jstr(ev, "deliveryId")));
    match v.get("type")?.as_str()? {
        "inbound_event" => {
            let ev = v.get("event")?;
            let f = match (
                ev.get("platform")?.as_str()?,
                ev.get("kind").and_then(Value::as_str),
            ) {
                ("telegram", Some("telegram_bound")) => tg(ev, "externalScopeId"),
                ("slack", _) => SlackEvent(ev.clone()),
                ("discord", _) => DiscordInteraction(ev.clone()),
                ("telegram", _) => TelegramUpdate(ev.clone()),
                _ => return None,
            };
            Some((jstr(ev, "dedupKey").or(dk), did, f))
        }
        "slack_event" => Some((dk, did, SlackEvent(v.clone()))),
        "discord_interaction" => Some((dk, did, DiscordInteraction(v.clone()))),
        "telegram_update" => Some((dk, did, TelegramUpdate(v.clone()))),
        "telegram_deeplink_bound" => Some((dk, did, tg(v, "chatId"))),
        _ => None,
    }
}

pub struct BridgeWsRunner {
    config: BridgeClientConfig,
    node_id: String,
    jwt_provider: Arc<dyn BridgeJwtProvider>,
    handler: Arc<dyn BridgeInboundHandler>,
    state_tx: watch::Sender<BridgeWsState>,
    ping_interval: Duration,
    pub(super) backoff_base: Duration,
    pub(super) backoff_max: Duration,
    pub(super) lead_secs: u64,
}

impl BridgeWsRunner {
    pub fn new(
        config: BridgeClientConfig,
        node_id: impl Into<String>,
        jwt_provider: Arc<dyn BridgeJwtProvider>,
        handler: Arc<dyn BridgeInboundHandler>,
    ) -> (Self, watch::Receiver<BridgeWsState>) {
        let (state_tx, state_rx) = watch::channel(BridgeWsState::Disconnected);
        let me = Self {
            config,
            node_id: node_id.into(),
            jwt_provider,
            handler,
            state_tx,
            ping_interval: Duration::from_secs(25),
            backoff_base: Duration::from_millis(500),
            backoff_max: Duration::from_secs(60),
            lead_secs: 60,
        };
        (me, state_rx)
    }

    pub async fn run(&self, mut rx: watch::Receiver<bool>) -> BridgeWsExit {
        let (mut attempt, max) = (0u32, Some(512 * 1024));
        let cfg = WebSocketConfig::default()
            .max_message_size(max)
            .max_frame_size(max);
        loop {
            if *rx.borrow() {
                let _ = self.state_tx.send(BridgeWsState::Disconnected);
                return BridgeWsExit::Shutdown;
            }
            let _ = self.state_tx.send(BridgeWsState::Connecting);
            if let Err(exit) = self.step(&mut rx, &mut attempt, cfg).await {
                let st = if exit == BridgeWsExit::Revoked {
                    BridgeWsState::Revoked
                } else {
                    BridgeWsState::Disconnected
                };
                let _ = self.state_tx.send(st);
                return exit;
            }
            let _ = self.state_tx.send(BridgeWsState::Backoff);
            let delay = backoff_with_jitter(attempt, self.backoff_base, self.backoff_max);
            attempt = attempt.saturating_add(1);
            let res = tokio::time::timeout(delay, rx.changed()).await;
            if *rx.borrow() || matches!(res, Ok(Err(_))) {
                let _ = self.state_tx.send(BridgeWsState::Disconnected);
                return BridgeWsExit::Shutdown;
            }
        }
    }

    async fn step(
        &self,
        rx: &mut watch::Receiver<bool>,
        attempt: &mut u32,
        cfg: WebSocketConfig,
    ) -> Result<(), BridgeWsExit> {
        use BridgeWsExit::{Revoked, Shutdown};
        let Some(tok) = self.jwt_provider.current_jwt().await else {
            return Ok(());
        };
        let Ok(mut req) = self.config.ws_url.as_str().into_client_request() else {
            return Err(Shutdown);
        };
        let Ok(auth) = HeaderValue::from_str(&format!("Bearer {tok}")) else {
            return Err(Revoked);
        };
        req.headers_mut().insert("authorization", auth);
        if let Ok(nid) = HeaderValue::from_str(&self.node_id) {
            req.headers_mut().insert("x-goat-node-id", nid);
        }
        let dial = tokio_tungstenite::connect_async_with_config(req, Some(cfg), false);
        let conn = tokio::select! {
            biased;
            r = rx.changed() => return if r.is_err() || *rx.borrow() { Err(Shutdown) } else { Ok(()) },
            r = tokio::time::timeout(Duration::from_secs(10), dial) => r
        };
        match conn {
            Ok(Ok((ws, _))) => {
                *attempt = 0;
                let _ = self.state_tx.send(BridgeWsState::Connected);
                self.serve_session(ws, &tok, rx).await
            }
            Ok(Err(WsErr::Http(r))) if matches!(r.status().as_u16(), 401 | 403) => Err(Revoked),
            _ => Ok(()),
        }
    }

    async fn serve_session<S>(
        &self,
        ws: tokio_tungstenite::WebSocketStream<S>,
        initial_jwt: &str,
        shutdown_rx: &mut watch::Receiver<bool>,
    ) -> Result<(), BridgeWsExit>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (mut sink, mut stream) = ws.split();
        let (mut active_jwt, lead) = (initial_jwt.to_owned(), self.lead_secs);
        let mut refresh_at = jwt_exp_secs(initial_jwt).map(|e| e.saturating_sub(lead));
        let mut ping = tokio::time::interval(self.ping_interval);
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        ping.tick().await;
        let (ack_tx, mut ack_rx) = mpsc::unbounded_channel::<BridgeAck>();
        let work_tx = spawn_frame_worker(self.handler.clone(), ack_tx.clone());
        let stop_tx = spawn_frame_worker(self.handler.clone(), ack_tx);
        let msg_json = |v: Value| Message::Text(v.to_string().into());
        loop {
            let wait = refresh_at.map(|t| Duration::from_secs(t.saturating_sub(now_ms() / 1000)));
            tokio::select! {
                biased;
                r = shutdown_rx.changed() => if r.is_err() || *shutdown_rx.borrow() {
                    let _ = sink.send(Message::Close(None)).await;
                    return Err(BridgeWsExit::Shutdown);
                },
                Some((dk, did)) = ack_rx.recv() => {
                    if let Some(did) = did && sink.send(msg_json(json!({"type":"delivery_ack","deliveryId":did}))).await.is_err() { return Ok(()); }
                    if let Some(dk) = dk && sink.send(msg_json(json!({"type":"ack","dedupKey":dk}))).await.is_err() { return Ok(()); }
                }
                _ = async { match wait { Some(d) => tokio::time::sleep(d).await, None => std::future::pending().await } } => match self.jwt_provider.current_jwt().await {
                    Some(next) if next != active_jwt => {
                        if sink.send(msg_json(json!({"type":"auth_refresh","token":next}))).await.is_err() { return Ok(()); }
                        active_jwt = next;
                        refresh_at = jwt_exp_secs(&active_jwt).map(|e| e.saturating_sub(lead));
                    }
                    _ => refresh_at = Some((now_ms() / 1000).saturating_add(5)),
                },
                _ = ping.tick() => if sink.send(msg_json(json!({"type":"ping"}))).await.is_err() { return Ok(()); },
                next = stream.next() => match next {
                    Some(Ok(Message::Text(t))) => if let Ok(v) = serde_json::from_str::<Value>(t.as_str()) {
                        match v.get("type").and_then(Value::as_str) {
                            Some("connected" | "auth_ok") => if let Some(e) = v.get("expiresAt").and_then(Value::as_u64) { refresh_at = Some(e.saturating_sub(lead)); },
                            _ => if let Some(item) = parse_inbound_frame(&v) {
                                let queue = if item.2.is_stop() { &stop_tx } else { &work_tx };
                                if queue.send(item).await.is_err() { return Err(BridgeWsExit::Shutdown); }
                            }
                        }
                    },
                    Some(Ok(Message::Ping(p))) => if sink.send(Message::Pong(p)).await.is_err() { return Ok(()); },
                    Some(Ok(Message::Close(f))) => return if f.is_some_and(|c| u16::from(c.code) == BRIDGE_WS_CLOSE_REVOKED) { Err(BridgeWsExit::Revoked) } else { Ok(()) },
                    None | Some(Err(_)) => return Ok(()),
                    Some(Ok(_)) => {}
                }
            }
        }
    }
}
