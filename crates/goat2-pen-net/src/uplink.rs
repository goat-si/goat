//! `Uplink`: `/v1/node` authentication, ping, watchdog, backoff (and the separate 4409 backoff), in-band renewal and its
//! events.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/uplink.go`.

use crate::clock::{Cancel, timeout};
use crate::conn::{BoxConn, Conn, Inbox, Link, LinkError, close_code};
use crate::limits::{
    AUTH_REFRESH_WRITE_TIMEOUT, AUTH_TIMEOUT, BACKOFF_RESET_AFTER, MAX_BACKOFF, MAX_SESSIONS,
    MIN_BACKOFF, PING_INTERVAL, REPLACED_RESET_FACTOR, SILENCE_FACTOR,
};
use crate::socket::Logf;
use crate::socket::{
    Acker, DialError, NetEnv, ReadEnd, WS_CLOSE_HANDSHAKE_WAIT, WsWriter, dial_ws,
    printable_reason, read_message,
};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use goat2_pen_proto::identity::{IdentityError, PenIdentity};
use goat2_pen_proto::wire::{
    FRAME_CLOSE, FRAME_DATA, FRAME_OPEN, MuxFrame, challenge_message, relay_origin, websocket_url,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

/// The relay's in-band renewal offer (Go `wire.AuthRefreshCap`, contract v1.21).
pub const AUTH_REFRESH_CAP: &str = "cap:1:auth-refresh";
/// The prefix of a renewal the node sends: `auth:<seq>:<token>`.
pub const AUTH_REFRESH_PREFIX: &str = "auth:";
/// The relay's acceptance: `auth-ok:<seq>:<exp>`.
pub const AUTH_REFRESH_OK: &str = "auth-ok:";
/// The relay's refusal: `auth-no:<seq>:<reason>`.
pub const AUTH_REFRESH_NO: &str = "auth-no:";

/// Why one uplink socket (or the whole run) ended.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UplinkError {
    /// A newer uplink for this node took over (4409, Go `relay.ErrReplaced`).
    #[error("relay: uplink replaced by a newer one (4409)")]
    Replaced,
    /// A hosted relay refused this node as not a live member (Go `relay.ErrNotLiveMember`).
    #[error("relay: not-live-member")]
    NotLiveMember,
    /// The relay sent nothing for two ping intervals (Go `errSilent`).
    #[error("relay sent nothing for two ping intervals")]
    Silent,
    /// The run was cancelled.
    #[error("uplink cancelled")]
    Cancelled,
    /// Redial ran during the dial: the next dial reads fresh credentials.
    #[error("redial requested during the dial")]
    StaleDial,
    /// The dial or the upgrade failed.
    #[error("{0}")]
    Dial(DialError),
    /// The challenge did not come as 32 binary bytes in time.
    #[error("challenge: {0}")]
    Challenge(String),
    /// The relay broke the mux protocol (the uplink closed 4402).
    #[error("relay protocol: {0}")]
    Protocol(String),
    /// The socket closed with a code (1006 when it dropped).
    #[error("uplink closed {0}")]
    Closed(u16),
}

impl UplinkError {
    /// The close code the socket ended with, 0 when it never came up.
    pub fn code(&self) -> u16 {
        match self {
            Self::Replaced => close_code::REPLACED,
            Self::Closed(c) => *c,
            _ => 0,
        }
    }
}

/// Why an in-band renewal failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthRefreshError {
    /// The token is empty or holds a line break or a colon.
    #[error("relay: not an entitlement token")]
    BadToken,
    /// No socket is up, or its relay offered no in-band renewal (Go `ErrAuthRefreshUnsupported`).
    #[error("relay: no in-band entitlement renewal on this uplink")]
    Unsupported,
    /// The renewal could not be written.
    #[error("relay: entitlement renewal: write failed")]
    Write,
    /// The relay refused the token; the socket keeps its current one.
    #[error("relay refused the renewed entitlement: {0}")]
    Refused(String),
}

/// Extra upgrade headers, read before each dial.
pub type HeadersFn = Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>;

/// A callback without arguments.
pub type Callback = Arc<dyn Fn() + Send + Sync>;

/// The uplink's options and events (Go `relay.Uplink`'s exported fields).
#[derive(Clone)]
pub struct UplinkOptions {
    /// Called with true after each authentication and false when the socket drops.
    pub on_state: Option<Arc<dyn Fn(bool) + Send + Sync>>,
    /// Called with the time from the last ping to the relay's pong.
    pub on_pong: Option<Arc<dyn Fn(Duration) + Send + Sync>>,
    /// Returns the entitlement JWT sent as `Authorization: Bearer` on each dial ("" sends none).
    pub entitlement: Option<Arc<dyn Fn() -> String + Send + Sync>>,
    /// Called with the HTTP status when the relay refuses the upgrade with 401 or 403, and with 403 when it ends a live
    /// uplink 4403.
    pub on_auth_rejected: Option<Arc<dyn Fn(u16) + Send + Sync>>,
    /// Called when the relay answers not-live-member.
    pub on_not_live_member: Option<Callback>,
    /// Extra upgrade headers, read before each dial.
    pub headers: Option<HeadersFn>,
    /// Log lines.
    pub logf: Option<Logf>,
    /// The reconnect delay steps ([`MIN_BACKOFF`] doubling to [`MAX_BACKOFF`]).
    pub min_backoff: Duration,
    /// See `min_backoff`.
    pub max_backoff: Duration,
    /// Above zero, `run` outlives a 4409: it waits this step, doubling up to `replaced_max_backoff` (each delay drawn
    /// from the upper half of its step), and dials again. Zero makes `run` return [`UplinkError::Replaced`].
    pub replaced_backoff: Duration,
    /// See `replaced_backoff`.
    pub replaced_max_backoff: Duration,
    /// Called after each 4409 that `run` outlives, with the wait before the next dial.
    pub on_replaced: Option<Arc<dyn Fn(Duration) + Send + Sync>>,
    /// The keepalive period ([`PING_INTERVAL`]).
    pub ping_interval: Duration,
}

impl Default for UplinkOptions {
    fn default() -> Self {
        Self {
            on_state: None,
            on_pong: None,
            entitlement: None,
            on_auth_rejected: None,
            on_not_live_member: None,
            headers: None,
            logf: None,
            min_backoff: MIN_BACKOFF,
            max_backoff: MAX_BACKOFF,
            replaced_backoff: Duration::ZERO,
            replaced_max_backoff: Duration::ZERO,
            on_replaced: None,
            ping_interval: PING_INTERVAL,
        }
    }
}

/// Sessions of one or more uplinks, in arrival order (Go's shared `accept` channel of capacity [`MAX_SESSIONS`]).
pub struct AcceptQueue {
    tx: mpsc::Sender<BoxConn>,
    rx: tokio::sync::Mutex<mpsc::Receiver<BoxConn>>,
}

impl std::fmt::Debug for AcceptQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcceptQueue").finish_non_exhaustive()
    }
}

impl AcceptQueue {
    /// A queue of [`MAX_SESSIONS`].
    pub fn new() -> Arc<Self> {
        Self::with_capacity(MAX_SESSIONS)
    }

    /// A queue of `n` sessions.
    pub fn with_capacity(n: usize) -> Arc<Self> {
        let (tx, rx) = mpsc::channel(n.max(1));
        Arc::new(Self {
            tx,
            rx: tokio::sync::Mutex::new(rx),
        })
    }

    /// Hands a session over without waiting; false when the queue is full.
    pub fn offer(&self, c: BoxConn) -> bool {
        self.tx.try_send(c).is_ok()
    }

    /// Hands a session over, waiting for room.
    pub async fn put(&self, c: BoxConn) -> bool {
        self.tx.send(c).await.is_ok()
    }

    /// The next session.
    pub async fn accept(&self) -> Option<BoxConn> {
        self.rx.lock().await.recv().await
    }
}

/// The node's authenticated socket at `/v1/node/<nodeId>`; it demuxes relay sessions (Go `relay.Uplink`).
pub struct Uplink {
    relay_url: String,
    id: Arc<PenIdentity>,
    env: NetEnv,
    opts: UplinkOptions,
    accept: Arc<AcceptQueue>,
    kick: AtomicBool,
    kicked: Notify,
    st: Mutex<UplinkState>,
}

#[derive(Default)]
struct UplinkState {
    drop: Option<Cancel>,
    redials: u64,
    cur: Option<Arc<Mux>>,
}

impl std::fmt::Debug for Uplink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Uplink")
            .field("relay", &self.relay_url)
            .finish_non_exhaustive()
    }
}

/// Builds `signPub || sig` for the uplink challenge (Go `relay.AnswerChallenge`).
pub fn answer_challenge(
    id: &PenIdentity,
    relay_origin: &str,
    challenge: &[u8],
) -> Result<Vec<u8>, IdentityError> {
    let msg = challenge_message(relay_origin, &id.node_id(), challenge);
    let sig = id.sign_ed25519(&msg)?;
    let mut out = id.sign_pub().to_vec();
    out.extend_from_slice(&sig);
    Ok(out)
}

/// The next 4409 step after an uplink that ran for `lasted` (Go `Uplink.nextReplacedStep`).
pub fn next_replaced_step(
    base: Duration,
    ceiling: Duration,
    prev: Duration,
    lasted: Duration,
) -> Duration {
    let ceiling = ceiling.max(base);
    if prev.is_zero() || lasted > ceiling * REPLACED_RESET_FACTOR {
        return base;
    }
    (prev * 2).min(ceiling)
}

/// A delay drawn from the upper half of `step`: `step/2 + jitter(step/2)` in nanoseconds (Go's backoff draws).
pub fn half_jitter(step: Duration, jitter: &(dyn Fn(u64) -> u64 + Send + Sync)) -> Duration {
    let half = u64::try_from(step.as_nanos() / 2).unwrap_or(u64::MAX);
    Duration::from_nanos(half) + Duration::from_nanos(jitter(half))
}

impl Uplink {
    /// An uplink for `id` at `relay_url` whose sessions arrive on its own queue (Go `NewUplink`).
    pub fn new(
        relay_url: &str,
        id: Arc<PenIdentity>,
        env: NetEnv,
        opts: UplinkOptions,
    ) -> Arc<Self> {
        Self::new_into(relay_url, id, env, opts, AcceptQueue::new())
    }

    /// An uplink whose sessions arrive on `accept`, shared by several uplinks (Go `NewUplinkInto`).
    pub fn new_into(
        relay_url: &str,
        id: Arc<PenIdentity>,
        env: NetEnv,
        opts: UplinkOptions,
        accept: Arc<AcceptQueue>,
    ) -> Arc<Self> {
        Arc::new(Self {
            relay_url: relay_url.to_owned(),
            id,
            env,
            opts,
            accept,
            kick: AtomicBool::new(false),
            kicked: Notify::new(),
            st: Mutex::new(UplinkState::default()),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, UplinkState> {
        self.st
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn logf(&self, line: &str) {
        if let Some(f) = &self.opts.logf {
            f(line);
        }
    }

    /// The relay URL.
    pub fn relay_url(&self) -> &str {
        &self.relay_url
    }

    /// The queue its sessions arrive on.
    pub fn accept_queue(&self) -> Arc<AcceptQueue> {
        self.accept.clone()
    }

    /// The next relay session (an OPEN).
    pub async fn accept(&self) -> Option<BoxConn> {
        self.accept.accept().await
    }

    /// Drops the current socket and reconnects at once without backoff; a dial in flight ends as soon as it would come
    /// up, so the next dial reads the entitlement and headers again.
    pub fn redial(&self) {
        let drop = {
            let mut st = self.lock();
            st.redials += 1;
            st.drop.clone()
        };
        self.kick.store(true, Ordering::SeqCst);
        self.kicked.notify_waiters();
        if let Some(d) = drop {
            d.cancel();
        }
    }

    fn take_kick(&self) -> bool {
        self.kick.swap(false, Ordering::SeqCst)
    }

    async fn wait_kick(&self) {
        loop {
            let n = self.kicked.notified();
            if self.take_kick() {
                return;
            }
            n.await;
        }
    }

    /// Sleeps `d` unless a redial cuts it short; false when `cancel` ended first.
    async fn wait(&self, cancel: &Cancel, d: Duration) -> bool {
        let sleep = self.env.clock.sleep(d);
        tokio::select! {
            () = cancel.cancelled() => false,
            () = self.wait_kick() => {
                self.logf("uplink: redialing at once");
                true
            }
            () = sleep => true,
        }
    }

    /// Keeps the uplink connected until `cancel` ends or, when `replaced_backoff` is zero, the relay replaces it.
    pub async fn run(&self, cancel: &Cancel) -> UplinkError {
        let mut backoff = self.opts.min_backoff;
        let mut replaced_step = Duration::ZERO;
        loop {
            let start = self.env.clock.now();
            let err = self.run_once(cancel).await;
            if cancel.is_cancelled() {
                return UplinkError::Cancelled;
            }
            let lasted = self.env.clock.now().saturating_duration_since(start);
            if err == UplinkError::Replaced {
                if self.opts.replaced_backoff.is_zero() {
                    return err;
                }
                replaced_step = next_replaced_step(
                    self.opts.replaced_backoff,
                    self.opts.replaced_max_backoff,
                    replaced_step,
                    lasted,
                );
                let delay = half_jitter(replaced_step, &*self.env.jitter);
                self.logf(&format!("uplink: replaced by another uplink for this node (4409); dialing again in {delay:?}"));
                if let Some(f) = &self.opts.on_replaced {
                    f(delay);
                }
                if !self.wait(cancel, delay).await {
                    return UplinkError::Cancelled;
                }
                backoff = self.opts.min_backoff;
                continue;
            }
            if self.take_kick() {
                self.logf("uplink: redialing at once");
                backoff = self.opts.min_backoff;
                continue;
            }
            if lasted > BACKOFF_RESET_AFTER {
                backoff = self.opts.min_backoff;
            }
            let delay = half_jitter(backoff, &*self.env.jitter);
            self.logf(&format!("uplink: {err}; reconnecting in {delay:?}"));
            let sleep = self.env.clock.sleep(delay);
            tokio::select! {
                () = cancel.cancelled() => return UplinkError::Cancelled,
                () = self.wait_kick() => {
                    backoff = self.opts.min_backoff;
                    continue;
                }
                () = sleep => {}
            }
            backoff = (backoff * 2).min(self.opts.max_backoff);
        }
    }

    async fn run_once(&self, cancel: &Cancel) -> UplinkError {
        let node_id = self.id.node_id();
        let ws_url = match websocket_url(&self.relay_url, &format!("/v1/node/{node_id}")) {
            Ok(u) => u,
            Err(e) => return UplinkError::Dial(DialError::Url(e.to_string())),
        };
        let origin = match relay_origin(&self.relay_url) {
            Ok(o) => o,
            Err(e) => return UplinkError::Dial(DialError::Url(e.to_string())),
        };
        let redials = self.lock().redials;
        let mut headers = self.opts.headers.as_ref().map(|h| h()).unwrap_or_default();
        if let Some(ent) = &self.opts.entitlement {
            let tok = ent();
            let tok = tok.trim();
            if !tok.is_empty() && !tok.contains(['\r', '\n']) {
                headers.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
                headers.push(("Authorization".into(), format!("Bearer {tok}")));
            }
        }
        // One deadline bounds the dial and the challenge (Go dctx).
        let deadline = self.env.clock.now() + AUTH_TIMEOUT;
        let left = |now: Instant| deadline.saturating_duration_since(now);
        let dialed = tokio::select! {
            r = timeout(&*self.env.clock, AUTH_TIMEOUT, dial_ws(&self.env, &ws_url, &headers, None, crate::limits::RELAY_READ_LIMIT)) => r,
            () = cancel.cancelled() => return UplinkError::Cancelled,
        };
        let ws = match dialed {
            None => return UplinkError::Dial(DialError::Io("dial timed out".into())),
            Some(Err(DialError::NotLiveMember { .. })) => {
                if let Some(f) = &self.opts.on_not_live_member {
                    f();
                }
                return UplinkError::NotLiveMember;
            }
            Some(Err(e)) => {
                let status = e.status();
                if (status == 401 || status == 403)
                    && let Some(f) = &self.opts.on_auth_rejected
                {
                    f(status);
                }
                return UplinkError::Dial(e);
            }
            Some(Ok(ws)) => ws,
        };
        let (sink, mut read) = ws.split();
        let writer = WsWriter::new(sink);
        let challenge = tokio::select! {
            r = timeout(&*self.env.clock, left(self.env.clock.now()), read_message(&mut read)) => r,
            () = cancel.cancelled() => return UplinkError::Cancelled,
        };
        let challenge = match challenge {
            Some(Ok(Some(Message::Binary(b)))) if b.len() == 32 => b.to_vec(),
            Some(Ok(Some(_))) => {
                writer
                    .close_frame(
                        close_code::RELAY_PROTOCOL,
                        &self.env.clock,
                        WS_CLOSE_HANDSHAKE_WAIT,
                    )
                    .await;
                return UplinkError::Challenge("not 32 binary bytes".into());
            }
            Some(Err(end)) => return UplinkError::Challenge(format!("closed {}", end.code())),
            Some(Ok(None)) | None => return UplinkError::Challenge("no challenge in time".into()),
        };
        let life = cancel.child();
        let stale = {
            let mut st = self.lock();
            st.drop = Some(life.clone());
            st.redials != redials
        };
        let _clear = ClearDrop(self);
        if stale {
            // Redial ran during the dial: run finds its kick and dials again at once with fresh credentials.
            return UplinkError::StaleDial;
        }
        let answer = match answer_challenge(&self.id, &origin, &challenge) {
            Ok(a) => a,
            Err(e) => return UplinkError::Challenge(format!("sign: {e}")),
        };
        if writer.send(Message::binary(answer), &life).await.is_err() {
            return UplinkError::Closed(close_code::ABNORMAL);
        }
        let every = if self.opts.ping_interval.is_zero() {
            PING_INTERVAL
        } else {
            self.opts.ping_interval
        };
        let mux = Arc::new(Mux {
            writer: writer.clone(),
            life: life.clone(),
            relay: self.relay_url.clone(),
            sessions: Mutex::new(MuxSessions::default()),
            heard: Mutex::new(self.env.clock.now()),
            ping_at: Mutex::new(None),
            auth_cap: AtomicBool::new(false),
            auth_seq: AtomicU64::new(0),
            auth_wait: Mutex::new(HashMap::new()),
            env: self.env.clone(),
        });
        self.lock().cur = Some(mux.clone());
        let silent = Arc::new(AtomicBool::new(false));
        tokio::spawn(watchdog(
            mux.clone(),
            every * SILENCE_FACTOR,
            silent.clone(),
        ));
        if let Some(f) = &self.opts.on_state {
            f(true);
        }
        tokio::spawn(mux.clone().pinger(every, self.opts.on_pong.clone()));
        let end = mux
            .read_loop(
                &mut read,
                &self.accept,
                challenge.len(),
                self.opts.on_pong.clone(),
            )
            .await;
        {
            let mut st = self.lock();
            if st.cur.as_ref().is_some_and(|m| Arc::ptr_eq(m, &mux)) {
                st.cur = None;
            }
        }
        life.cancel();
        mux.fail_all(close_code::OFFLINE);
        if let Some(f) = &self.opts.on_state {
            f(false);
        }
        let err = if silent.load(Ordering::SeqCst) && !cancel.is_cancelled() {
            UplinkError::Silent
        } else {
            end
        };
        let code = err.code();
        if code == close_code::RELAY_AUTH
            && let Some(f) = &self.opts.on_auth_rejected
        {
            // The relay ended the live uplink for its entitlement: ask for a fresh one before the redial.
            f(403);
        }
        if cancel.is_cancelled() {
            writer
                .close_frame(close_code::NORMAL, &self.env.clock, WS_CLOSE_HANDSHAKE_WAIT)
                .await;
        }
        drop(read);
        writer.cut().await;
        if code == close_code::REPLACED {
            return UplinkError::Replaced;
        }
        err
    }

    /// Whether the current socket may renew its entitlement in band.
    pub fn auth_refresh_offered(&self) -> bool {
        self.lock()
            .cur
            .as_ref()
            .is_some_and(|m| m.auth_cap.load(Ordering::SeqCst))
    }

    /// Hands the relay a renewed entitlement on the live socket (contract "Entitlement renewal on the uplink", v1.21).
    /// Ok once the relay took it; a refusal keeps the socket on its current token.
    pub async fn refresh_auth(&self, token: &str) -> Result<(), AuthRefreshError> {
        let token = token.trim();
        if token.is_empty() || token.contains(['\r', '\n', ':']) {
            return Err(AuthRefreshError::BadToken);
        }
        let Some(m) = self.lock().cur.clone() else {
            return Err(AuthRefreshError::Unsupported);
        };
        if !m.auth_cap.load(Ordering::SeqCst) {
            return Err(AuthRefreshError::Unsupported);
        }
        let seq = (m.auth_seq.fetch_add(1, Ordering::SeqCst) + 1).to_string();
        let (tx, rx) = oneshot::channel();
        m.auth_wait
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(seq.clone(), tx);
        let _forget = ForgetSeq(&m, seq.clone());
        // The write has its own bound tied to the socket, not to the caller.
        let wrote = timeout(
            &*self.env.clock,
            AUTH_REFRESH_WRITE_TIMEOUT,
            m.writer.send(
                Message::text(format!("{AUTH_REFRESH_PREFIX}{seq}:{token}")),
                &m.life,
            ),
        )
        .await;
        if !matches!(wrote, Some(Ok(()))) {
            return Err(AuthRefreshError::Write);
        }
        tokio::select! {
            r = rx => match r {
                Ok(text) if text.starts_with(AUTH_REFRESH_OK) => Ok(()),
                Ok(text) => {
                    let rest = text.strip_prefix(AUTH_REFRESH_NO).unwrap_or(&text);
                    let reason = rest.split_once(':').map_or("", |(_, r)| r);
                    Err(AuthRefreshError::Refused(printable_reason(reason)))
                }
                Err(_) => Err(AuthRefreshError::Unsupported),
            },
            () = m.life.cancelled() => Err(AuthRefreshError::Unsupported),
        }
    }
}

struct ClearDrop<'a>(&'a Uplink);

impl Drop for ClearDrop<'_> {
    fn drop(&mut self) {
        self.0.lock().drop = None;
    }
}

struct ForgetSeq<'a>(&'a Arc<Mux>, String);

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
async fn watchdog(m: Arc<Mux>, silence: Duration, silent: Arc<AtomicBool>) {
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
struct MuxSessions {
    map: HashMap<u32, Arc<MuxConn>>,
    dead: bool,
}

struct Mux {
    writer: Arc<WsWriter>,
    life: Cancel,
    relay: String,
    sessions: Mutex<MuxSessions>,
    heard: Mutex<Instant>,
    ping_at: Mutex<Option<Instant>>,
    auth_cap: AtomicBool,
    auth_seq: AtomicU64,
    auth_wait: Mutex<HashMap<String, oneshot::Sender<String>>>,
    env: NetEnv,
}

impl Mux {
    fn sessions(&self) -> std::sync::MutexGuard<'_, MuxSessions> {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Pings at once, so the round trip is known right after authentication, then every interval.
    async fn pinger(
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
    async fn read_loop(
        self: &Arc<Self>,
        read: &mut crate::socket::WsRead,
        accept: &Arc<AcceptQueue>,
        received: usize,
        on_pong: Option<Arc<dyn Fn(Duration) + Send + Sync>>,
    ) -> UplinkError {
        let mut ack = Acker::starting_at(received as u64);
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
                        self.writer.flush(&self.env.clock).await;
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
                    } else if text.starts_with(AUTH_REFRESH_OK) || text.starts_with(AUTH_REFRESH_NO)
                    {
                        self.auth_reply(text);
                    }
                    continue;
                }
                Message::Binary(p) => p,
                _ => continue,
            };
            if let Some(a) = ack.add(p.len())
                && self
                    .writer
                    .send(Message::text(a), &self.life)
                    .await
                    .is_err()
            {
                return UplinkError::Closed(close_code::ABNORMAL);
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

    fn fail_all(&self, code: u16) {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::fixed_jitter;

    #[test]
    fn the_4409_step_doubles_to_its_ceiling_and_resets_after_twice_the_ceiling() {
        let (base, ceil) = (Duration::from_secs(10), Duration::from_secs(60));
        let mut step = Duration::ZERO;
        let mut seen = Vec::new();
        for _ in 0..5 {
            step = next_replaced_step(base, ceil, step, Duration::from_secs(1));
            seen.push(step.as_secs());
        }
        assert_eq!(seen, [10, 20, 40, 60, 60]);
        // An uplink that held for more than 2 * 60 s starts again at the base.
        assert_eq!(
            next_replaced_step(base, ceil, step, Duration::from_secs(121)),
            base
        );
        assert_eq!(
            next_replaced_step(base, ceil, step, Duration::from_secs(120)),
            ceil
        );
        // A ceiling below the base is the base.
        assert_eq!(
            next_replaced_step(base, Duration::ZERO, base, Duration::ZERO),
            base
        );
    }

    #[test]
    fn delays_are_drawn_from_the_upper_half_of_the_step() {
        let step = Duration::from_millis(500);
        assert_eq!(
            half_jitter(step, &*fixed_jitter(0)),
            Duration::from_millis(250)
        );
        assert_eq!(
            half_jitter(step, &*fixed_jitter(1000)),
            Duration::from_millis(500)
        );
        let rand = crate::clock::random_jitter();
        for _ in 0..100 {
            let d = half_jitter(step, &*rand);
            assert!((Duration::from_millis(250)..=Duration::from_millis(500)).contains(&d));
        }
    }

    #[test]
    fn the_answer_is_the_sign_key_and_a_signature_over_the_challenge_message() {
        let id = PenIdentity::from_seeds([7; 32], [9; 32]).expect("identity");
        let ans = answer_challenge(&id, "ws://127.0.0.1:1", &[1; 32]).expect("answer");
        assert_eq!(ans.len(), 96);
        assert_eq!(&ans[..32], id.sign_pub());
        let msg = challenge_message("ws://127.0.0.1:1", &id.node_id(), &[1; 32]);
        goat2_pen_proto::identity::verify_ed25519(id.sign_pub(), &msg, &ans[32..])
            .expect("signature verifies");
    }
}
