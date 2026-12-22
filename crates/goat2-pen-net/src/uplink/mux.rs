//! The uplink's demultiplexer: relay sessions by sid, acks, pings, the silence watchdog and in-band renewal replies.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/uplink.go` (`mux`, `muxConn`).

use super::{
    AUTH_REFRESH_CAP, AUTH_REFRESH_NO, AUTH_REFRESH_OK, AcceptQueue, UplinkError, WebhookBridge,
};
use crate::clock::Cancel;
use crate::conn::{Conn, Inbox, Link, LinkError, close_code};
use crate::limits::MAX_SESSIONS;
use crate::ws::{Acker, NetEnv, ReadEnd, WS_CLOSE_HANDSHAKE_WAIT, WsWriter, read_message};
use futures_util::future::BoxFuture;
use goat2_pen_proto::webhook;
use goat2_pen_proto::wire::{FRAME_CLOSE, FRAME_DATA, FRAME_OPEN, MuxFrame};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::Message;

pub(super) struct ForgetSeq<'a>(pub(super) &'a Arc<Mux>, pub(super) String);

impl Drop for ForgetSeq<'_> {
    fn drop(&mut self) {
        self.0
            .auth_wait
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&self.1);
    }
}

/// Ends the socket when the relay sent nothing for `silence` (any message counts as life).
pub(super) async fn watchdog(m: Arc<Mux>, silence: Duration, silent: Arc<AtomicBool>) {
    loop {
        let due = *m
            .heard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            + silence;
        let now = m.env.clock.now();
        if now >= due {
            silent.store(true, Ordering::SeqCst);
            m.life.cancel();
            return;
        }
        let sleep = m.env.clock.sleep(due - now);
        tokio::select! {
            () = sleep => {}
            () = m.life.cancelled() => return,
        }
    }
}

#[derive(Default)]
pub(super) struct MuxSessions {
    map: HashMap<u32, Arc<MuxConn>>,
    dead: bool,
}

pub(super) struct Mux {
    pub(super) writer: Arc<WsWriter>,
    pub(super) life: Cancel,
    pub(super) relay: String,
    pub(super) sessions: Mutex<MuxSessions>,
    pub(super) heard: Mutex<Instant>,
    pub(super) ping_at: Mutex<Option<Instant>>,
    pub(super) auth_cap: AtomicBool,
    pub(super) auth_seq: AtomicU64,
    pub(super) auth_wait: Mutex<HashMap<String, oneshot::Sender<String>>>,
    pub(super) env: NetEnv,
}

impl Mux {
    fn sessions(&self) -> std::sync::MutexGuard<'_, MuxSessions> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Pings at once, so the round trip is known right after authentication, then every interval.
    pub(super) async fn pinger(
        self: Arc<Self>,
        every: Duration,
        _on_pong: Option<Arc<dyn Fn(Duration) + Send + Sync>>,
    ) {
        loop {
            *self
                .ping_at
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(self.env.clock.now());
            if self
                .writer
                .send(Message::text("ping"), &self.life)
                .await
                .is_err()
            {
                return;
            }
            let tick = self.env.clock.sleep(every);
            tokio::select! {
                () = tick => {}
                () = self.life.cancelled() => return,
            }
        }
    }

    async fn protocol_error(&self, why: String) -> UplinkError {
        self.writer
            .close_frame(
                close_code::RELAY_PROTOCOL,
                &self.env.clock,
                WS_CLOSE_HANDSHAKE_WAIT,
            )
            .await;
        UplinkError::Protocol(why)
    }

    async fn write(&self, f: MuxFrame) -> Result<(), LinkError> {
        self.writer
            .send(Message::binary(f.encode()), &self.life)
            .await
            .map_err(|()| LinkError::closed(close_code::OFFLINE))
    }

    /// Demuxes relay frames; `received` is what already arrived (the challenge), since acks count every binary
    /// message the relay sent on this socket.
    pub(super) async fn read_loop(
        self: &Arc<Self>,
        read: &mut crate::socket::WsRead,
        accept: &Arc<AcceptQueue>,
        received: usize,
        on_pong: Option<Arc<dyn Fn(Duration) + Send + Sync>>,
        webhooks: Option<&Arc<WebhookBridge>>,
    ) -> UplinkError {
        let mut ack = Acker::starting_at(received as u64);
        // Set once the relay offered webhooks; dropping it (any way out of this loop) takes the link down.
        let mut hooks = None;
        loop {
            let m = tokio::select! {
                m = read_message(read) => m,
                () = self.life.cancelled() => return UplinkError::Closed(close_code::ABNORMAL),
            };
            let m = match m {
                Ok(Some(m)) => m,
                Ok(None) => continue,
                Err(end) => {
                    if end == ReadEnd::TooBig {
                        self.writer
                            .close_frame(
                                close_code::MESSAGE_TOO_BIG,
                                &self.env.clock,
                                WS_CLOSE_HANDSHAKE_WAIT,
                            )
                            .await;
                    }
                    if matches!(end, ReadEnd::Close(..)) {
                        self.writer.flush(&self.env.clock, &self.life).await;
                    }
                    return UplinkError::Closed(end.code());
                }
            };
            // Any message counts as life: the relay may hold a pong behind a slow write.
            *self
                .heard
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = self.env.clock.now();
            let p = match m {
                Message::Text(t) => {
                    let text = t.as_str();
                    if text == "pong" {
                        if let Some(f) = &on_pong {
                            let at = self
                                .ping_at
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .take();
                            if let Some(at) = at {
                                f(self.env.clock.now().saturating_duration_since(at));
                            }
                        }
                    } else if text == AUTH_REFRESH_CAP {
                        self.auth_cap.store(true, Ordering::SeqCst);
                    } else if text == webhook::CAP {
                        if hooks.is_none() {
                            hooks = webhooks.map(|bridge| bridge.link_up(self));
                        }
                    } else if text.starts_with(AUTH_REFRESH_OK) || text.starts_with(AUTH_REFRESH_NO)
                    {
                        self.auth_reply(text);
                    }
                    continue;
                }
                Message::Binary(p) => p,
                _ => continue,
            };
            // The relay sends no second delivery before the first one's bytes are acknowledged.
            let hook = hooks.as_ref().filter(|_| webhook::is_webhook_frame(&p));
            let due = if hook.is_some() {
                Some(ack.add_now(p.len()))
            } else {
                ack.add(p.len())
            };
            if let Some(a) = due
                && self
                    .writer
                    .send(Message::text(a), &self.life)
                    .await
                    .is_err()
            {
                return UplinkError::Closed(close_code::ABNORMAL);
            }
            if let Some(hook) = hook {
                if hook.receive(&p) {
                    continue;
                }
                return self.protocol_error("malformed webhook frame".into()).await;
            }
            let f = match MuxFrame::decode(&p) {
                Ok(f) => f,
                Err(e) => return self.protocol_error(e.to_string()).await,
            };
            match f.frame_type {
                FRAME_OPEN => {
                    let c = Arc::new(MuxConn {
                        m: Arc::downgrade(self),
                        sid: f.sid,
                        inbox: Inbox::new(),
                        closed: AtomicBool::new(false),
                        relay: self.relay.clone(),
                    });
                    let (dup, full) = {
                        let mut s = self.sessions();
                        let dup = s.map.contains_key(&f.sid);
                        let full = !dup && s.map.len() >= MAX_SESSIONS;
                        if !dup && !full {
                            s.map.insert(f.sid, c.clone());
                        }
                        (dup, full)
                    };
                    if dup {
                        return self
                            .protocol_error(format!("OPEN for live sid {}", f.sid))
                            .await;
                    }
                    if full {
                        if self
                            .write(MuxFrame::close(f.sid, close_code::CAPS))
                            .await
                            .is_err()
                        {
                            return UplinkError::Closed(close_code::ABNORMAL);
                        }
                        continue;
                    }
                    if !accept.offer(c.clone()) {
                        c.close_now(close_code::CAPS).await;
                    }
                }
                FRAME_DATA => {
                    let c = self.sessions().map.get(&f.sid).cloned();
                    if let Some(c) = c
                        && !c.inbox.push(f.payload)
                    {
                        c.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
                        c.close_now(close_code::TIMEOUT).await;
                    }
                }
                FRAME_CLOSE => {
                    let c = self.sessions().map.remove(&f.sid);
                    if let (Some(c), Some(code)) = (c, f.close_code()) {
                        c.remote_closed(code);
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn fail_all(&self, code: u16) {
        let all = {
            let mut s = self.sessions();
            s.dead = true;
            std::mem::take(&mut s.map)
        };
        for c in all.into_values() {
            c.remote_closed(code);
        }
    }

    fn auth_reply(&self, text: &str) {
        let rest = text
            .strip_prefix(AUTH_REFRESH_OK)
            .or_else(|| text.strip_prefix(AUTH_REFRESH_NO))
            .unwrap_or(text);
        let seq = rest.split_once(':').map_or(rest, |(s, _)| s);
        let tx = self
            .auth_wait
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(seq);
        if let Some(tx) = tx {
            let _ = tx.send(text.to_owned());
        }
    }
}

/// One relay session on an uplink (Go `relay.muxConn`).
struct MuxConn {
    m: std::sync::Weak<Mux>,
    sid: u32,
    inbox: Inbox,
    closed: AtomicBool,
    relay: String,
}

impl MuxConn {
    fn remote_closed(&self, code: u16) {
        self.closed.store(true, Ordering::SeqCst);
        self.inbox.fail(LinkError::closed(code));
    }

    async fn close_now(&self, code: u16) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inbox.drop_all(LinkError::LocalClosed);
        if let Some(m) = self.m.upgrade() {
            m.sessions().map.remove(&self.sid);
            let _ = m.write(MuxFrame::close(self.sid, code)).await;
        }
    }
}

impl Link for MuxConn {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            if self.closed.load(Ordering::SeqCst) {
                return Err(LinkError::LocalClosed);
            }
            let Some(m) = self.m.upgrade() else {
                return Err(LinkError::closed(close_code::OFFLINE));
            };
            m.write(MuxFrame::data(self.sid, p.to_vec())).await
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(self.inbox.recv())
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        Box::pin(self.close_now(code))
    }
}

impl Conn for MuxConn {
    fn set_queue_limit(&self, n: usize) {
        self.inbox.set_limit(n);
    }

    fn relay(&self) -> Option<String> {
        Some(self.relay.clone())
    }

    fn sid(&self) -> Option<u32> {
        Some(self.sid)
    }
}
