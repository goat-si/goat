//! The client socket (`/v1/client`) and the dial race over relays, plus the WebSocket plumbing every relay socket of
//! this crate shares.
//!
//! Owner: lane P1-D (net). Ports: `pen/internal/relay/socket.go`.

use crate::clock::{Cancel, SharedClock, timeout};
use crate::conn::{BoxConn, Conn, Inbox, Link, LinkError, close_code};
use crate::limits::{
    CLOSED_WITH_WAIT, DIAL_RACE_TIMEOUT, PING_INTERVAL, RELAY_READ_LIMIT, SILENCE_FACTOR,
    STANDBY_PRIMARY_FAILOVER_TIMEOUT,
};
use crate::pathrace::standby::{PrimaryWatch, StandbyTurn};
use crate::pathrace::standby_backoff::StandbyDial;
use crate::tunnels::{TunnelOpen, Tunnels};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use goat2_pen_proto::relay_roles::RelayRoles;
use goat2_pen_proto::wire::{CHANNEL_CONTROL, CHANNEL_PARAM, websocket_url};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

pub use crate::ws::{
    Acker, BoxIo, DialError, DialFn, Io, Logf, NetEnv, Trace, can_send_entitlement, default_tls,
    printable_reason,
};
pub(crate) use crate::ws::{
    ReadEnd, WS_CLOSE_HANDSHAKE_WAIT, Ws, WsRead, WsWriter, dial_ws, read_message, relay_refusal,
};

/// How a session is dialed (Go's context values `WithControl`, `WithEntitlement`, `WithTunnels`, `WithTrace`).
#[derive(Clone, Default)]
pub struct DialOptions {
    /// Declares a control session (`?channel=control`, contract "Relay metering").
    pub control: bool,
    /// A relay entitlement JWT sent as `Authorization: Bearer` on relay and tunnel upgrades, never on direct dials.
    pub entitlement: Option<String>,
    /// Shared v2 tunnels (the phone sets them, the node does not).
    pub tunnels: Option<Arc<Tunnels>>,
    /// Sees each stage of a race.
    pub trace: Option<Trace>,
}

impl std::fmt::Debug for DialOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DialOptions")
            .field("control", &self.control)
            .field("entitlement", &self.entitlement.as_ref().map(|_| "<set>"))
            .field("tunnels", &self.tunnels.is_some())
            .finish_non_exhaustive()
    }
}

impl DialOptions {
    /// The trimmed entitlement, if any.
    pub fn entitlement(&self) -> Option<&str> {
        self.entitlement
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
    }
}

/// Stamps events with the time since it was made (Go `relay.Tracer`).
pub(crate) struct Tracer {
    trace: Option<Trace>,
    start: Instant,
    clock: SharedClock,
}

impl Tracer {
    pub(crate) fn new(trace: Option<Trace>, clock: &SharedClock) -> Arc<Self> {
        Arc::new(Self {
            trace,
            start: clock.now(),
            clock: clock.clone(),
        })
    }

    pub(crate) fn emit(&self, event: &str, relay: &str) {
        if let Some(t) = &self.trace {
            t(
                event,
                relay,
                self.clock.now().saturating_duration_since(self.start),
            );
        }
    }
}

/// How a relay socket ended, for a trace (Go `ClosedEvent`).
pub fn closed_event(err: &LinkError) -> String {
    match err.code() {
        0 => "failed".into(),
        c => format!("closed {c}"),
    }
}

/// Dials a client session to `node_id` through `relay_url`: on a shared tunnel when `opts` carries [`Tunnels`] and
/// the relay offers one, otherwise on a client socket of its own (Go `relay.Dial`).
pub async fn dial(
    env: &NetEnv,
    relay_url: &str,
    node_id: &str,
    opts: &DialOptions,
) -> Result<BoxConn, LinkError> {
    if let Some(t) = &opts.tunnels {
        match t.open(relay_url, node_id, opts).await {
            TunnelOpen::Conn(c) => return Ok(c),
            TunnelOpen::Failed(e) => return Err(e),
            TunnelOpen::Unsupported => {}
        }
    }
    Ok(dial_socket(env, relay_url, node_id, opts, Target::Relay, true).await?)
}

/// Dials a member's direct listener: as [`dial`], but the address comes from a member's record, so no entitlement,
/// no redirect, no proxy and no tunnel (Go `relay.DialDirect`).
pub async fn dial_direct(
    env: &NetEnv,
    listener_url: &str,
    node_id: &str,
) -> Result<BoxConn, LinkError> {
    Ok(dial_socket(
        env,
        listener_url,
        node_id,
        &DialOptions::default(),
        Target::Direct(None),
        true,
    )
    .await?)
}

/// [`dial_direct`] through `dial` (Go `relay.DialDirectVia`).
pub async fn dial_direct_via(
    env: &NetEnv,
    listener_url: &str,
    node_id: &str,
    dial: DialFn,
) -> Result<BoxConn, LinkError> {
    Ok(dial_socket(
        env,
        listener_url,
        node_id,
        &DialOptions::default(),
        Target::Direct(Some(dial)),
        true,
    )
    .await?)
}

pub(crate) enum Target {
    Relay,
    Direct(Option<DialFn>),
}

pub(crate) async fn dial_socket(
    env: &NetEnv,
    relay_url: &str,
    node_id: &str,
    opts: &DialOptions,
    target: Target,
    arm_watchdog: bool,
) -> Result<Arc<ClientConn>, DialError> {
    let mut u = websocket_url(relay_url, &format!("/v1/client/{node_id}"))
        .map_err(|e| DialError::Url(e.to_string()))?;
    if opts.control {
        u.push_str(&format!("?{CHANNEL_PARAM}={CHANNEL_CONTROL}"));
    }
    let mut headers = Vec::new();
    let (dial_fn, allow_proxy) = match &target {
        Target::Relay => {
            if can_send_entitlement(&u)
                && let Some(tok) = opts.entitlement()
            {
                headers.push(("Authorization".to_owned(), format!("Bearer {tok}")));
            }
            (None, true)
        }
        Target::Direct(d) => (d.as_ref(), false),
    };
    let ws = dial_ws(env, &u, &headers, dial_fn, allow_proxy, RELAY_READ_LIMIT).await?;
    let label = match target {
        Target::Relay => relay_url.to_owned(),
        Target::Direct(_) => crate::direct::DIRECT_LABEL.to_owned(),
    };
    Ok(ClientConn::start(
        env,
        ws,
        label,
        arm_watchdog.then_some(PING_INTERVAL),
        PING_INTERVAL,
    ))
}

/// A client socket: one relay session (Go `relay.clientConn`).
pub struct ClientConn {
    /// This socket, for closes that must finish even when their caller gives up.
    this: std::sync::Weak<ClientConn>,
    env: NetEnv,
    label: String,
    writer: Arc<WsWriter>,
    inbox: Inbox,
    /// Ends the socket's reader, pinger and watchdog (Go `c.ctx`).
    life: Cancel,
    /// Ends when the reader has ended (Go `c.done`).
    done: Cancel,
    /// Ends on the first "pong" (Go `c.pong`).
    pong: Cancel,
    heard: Mutex<Instant>,
    watchdog: Mutex<Option<Cancel>>,
    closed: AtomicBool,
}

impl std::fmt::Debug for ClientConn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConn")
            .field("label", &self.label)
            .finish_non_exhaustive()
    }
}

impl ClientConn {
    fn start(
        env: &NetEnv,
        ws: Ws,
        label: String,
        watchdog: Option<Duration>,
        ping_every: Duration,
    ) -> Arc<Self> {
        let (sink, read) = ws.split();
        let c = Arc::new_cyclic(|this| Self {
            this: this.clone(),
            env: env.clone(),
            label,
            writer: WsWriter::new(sink),
            inbox: Inbox::new(),
            life: Cancel::new(),
            done: Cancel::new(),
            pong: Cancel::new(),
            heard: Mutex::new(env.clock.now()),
            watchdog: Mutex::new(None),
            closed: AtomicBool::new(false),
        });
        if let Some(every) = watchdog {
            c.start_watchdog(every);
        }
        tokio::spawn(Self::read_loop(c.clone(), read));
        tokio::spawn(pinger(
            env.clock.clone(),
            c.writer.clone(),
            c.life.clone(),
            ping_every,
        ));
        c
    }

    /// Arms the inbound-activity watchdog (twice `every`); any inbound message resets it.
    pub(crate) fn start_watchdog(self: &Arc<Self>, every: Duration) {
        let every = if every.is_zero() {
            PING_INTERVAL
        } else {
            every
        };
        let mut slot = self
            .watchdog
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.is_some() || self.life.is_cancelled() {
            return;
        }
        let stop = self.life.child();
        *slot = Some(stop.clone());
        *self
            .heard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.env.clock.now();
        let me = Arc::downgrade(self);
        let clock = self.env.clock.clone();
        tokio::spawn(async move {
            loop {
                let Some(c) = me.upgrade() else { return };
                let due = *c
                    .heard
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    + every * SILENCE_FACTOR;
                let now = clock.now();
                if now >= due {
                    // Silent for two intervals: the path died without a close.
                    c.life.cancel();
                    return;
                }
                drop(c);
                let sleep = clock.sleep(due - now);
                tokio::select! {
                    () = sleep => {}
                    () = stop.cancelled() => return,
                }
            }
        });
    }

    fn heard(&self) {
        *self
            .heard
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = self.env.clock.now();
    }

    async fn read_loop(self: Arc<Self>, mut read: WsRead) {
        let mut ack = Acker::default();
        loop {
            let m = tokio::select! {
                m = read_message(&mut read) => m,
                () = self.life.cancelled() => Err(ReadEnd::Dropped),
            };
            let m = match m {
                Ok(Some(m)) => m,
                // Control frames are not messages: Go's reader never returns them, so they are not life.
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
                    self.inbox.fail(LinkError::Closed(relay_refusal(&end)));
                    break;
                }
            };
            self.heard();
            match m {
                Message::Text(t) if t.as_str() == "pong" => self.pong.cancel(),
                Message::Binary(p) => {
                    if let Some(a) = ack.add(p.len())
                        && self
                            .writer
                            .send(Message::text(a), &self.life)
                            .await
                            .is_err()
                    {
                        self.inbox.fail(LinkError::closed(close_code::ABNORMAL));
                        break;
                    }
                    if !self.inbox.push(p.to_vec()) {
                        // Past the queue cap: 4408, written before the reader drops the socket.
                        self.closed.store(true, Ordering::SeqCst);
                        self.inbox.drop_all(LinkError::closed(close_code::TIMEOUT));
                        self.writer
                            .close_frame(
                                close_code::TIMEOUT,
                                &self.env.clock,
                                WS_CLOSE_HANDSHAKE_WAIT,
                            )
                            .await;
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(w) = self
            .watchdog
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
        {
            w.cancel();
        }
        self.life.cancel();
        drop(read);
        self.writer.try_cut();
        self.done.cancel();
    }

    /// The close a failed write ran into: the code the reader received, or 1006 when none arrives within 1 s.
    async fn closed_with(&self) -> LinkError {
        let _ = timeout(&*self.env.clock, CLOSED_WITH_WAIT, self.done.cancelled()).await;
        match self.inbox.terminal() {
            Some(e @ LinkError::Closed(_)) => e,
            _ => LinkError::closed(close_code::ABNORMAL),
        }
    }

    /// Writes "ping" (the race's liveness check).
    pub(crate) async fn ping(&self) -> Result<(), ()> {
        self.writer.send(Message::text("ping"), &self.life).await
    }

    pub(crate) fn pong(&self) -> &Cancel {
        &self.pong
    }

    pub(crate) fn done(&self) -> &Cancel {
        &self.done
    }

    pub(crate) fn terminal(&self) -> Option<LinkError> {
        self.inbox.terminal()
    }

    async fn close_with(&self, code: u16) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        self.inbox.drop_all(LinkError::LocalClosed);
        self.writer
            .close_frame(code, &self.env.clock, WS_CLOSE_HANDSHAKE_WAIT)
            .await;
        let _ = timeout(
            &*self.env.clock,
            WS_CLOSE_HANDSHAKE_WAIT,
            self.done.cancelled(),
        )
        .await;
        self.life.cancel();
        self.done.cancelled().await;
        self.writer.cut().await;
    }
}

/// Pings every `every` until `life` ends (Go `pinger`: the first ping after one interval).
async fn pinger(clock: SharedClock, writer: Arc<WsWriter>, life: Cancel, every: Duration) {
    loop {
        let tick = clock.sleep(every);
        tokio::select! {
            () = tick => {}
            () = life.cancelled() => return,
        }
        if writer.send(Message::text("ping"), &life).await.is_err() {
            return;
        }
    }
}

impl Link for ClientConn {
    fn send<'a>(&'a self, p: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async move {
            if self.closed.load(Ordering::SeqCst) {
                return Err(LinkError::LocalClosed);
            }
            if self
                .writer
                .send(Message::binary(p.to_vec()), &self.life)
                .await
                .is_err()
            {
                return Err(self.closed_with().await);
            }
            Ok(())
        })
    }

    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(self.inbox.recv())
    }

    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        // The close runs in its own task: a caller that gives up mid-close (a dropped race) still ends the socket.
        let me = self.this.upgrade();
        Box::pin(async move {
            if let Some(me) = me {
                let _ = tokio::spawn(async move { me.close_with(code).await }).await;
            }
        })
    }
}

impl Conn for ClientConn {
    fn set_queue_limit(&self, n: usize) {
        self.inbox.set_limit(n);
    }

    fn relay(&self) -> Option<String> {
        Some(self.label.clone())
    }
}

/// Called once every socket of a race is resolved, with the relays whose sockets connected and were closed with 1000.
pub type Settled = Arc<dyn Fn(Vec<String>) + Send + Sync>;

/// One dialer's race options; the default uses Go's defaults (Go `relay.Racer`).
#[derive(Clone, Default)]
pub struct Racer {
    /// The bound of the whole race ([`DIAL_RACE_TIMEOUT`] when `None`).
    pub timeout: Option<Duration>,
    /// Sees the closed losers once the race is resolved.
    pub settled: Option<Settled>,
    /// Sees each stage; when `None` the options' trace does.
    pub trace: Option<Trace>,
    /// Which relays are standby.
    pub roles: Arc<RelayRoles>,
    /// This dial's handle into the peer's standby backoff. The caller tells it when the peer's handshake finished: a pong
    /// is the relay's word only.
    pub standby: Option<Arc<StandbyDial>>,
}

/// A race that lost to another relay (Go `errLost`).
const ERR_LOST: &str = "relay: another relay answered first";

struct RaceResult {
    conn: Claim,
    url: String,
    err: Option<LinkError>,
}

/// A raced socket nobody has taken yet. Dropping it closes the socket 1000: a result the race never reads (a race
/// future dropped mid-race, a worker whose result cannot be sent) leaves no socket open (Go drains and closes every
/// connected loser, socket.go:380-412).
struct Claim(Option<Arc<ClientConn>>);

impl Claim {
    fn take(&mut self) -> Option<Arc<ClientConn>> {
        self.0.take()
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if let Some(c) = self.0.take()
            && let Ok(rt) = tokio::runtime::Handle::try_current()
        {
            rt.spawn(async move { c.close_with(close_code::NORMAL).await });
        }
    }
}

/// Cancels a token when dropped unless disarmed.
struct CancelOnDrop(Option<Cancel>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if let Some(c) = self.0.take() {
            c.cancel();
        }
    }
}

/// What the relays of one race share.
struct Attempt {
    env: NetEnv,
    node_id: String,
    opts: DialOptions,
    race: Cancel,
    decided: Cancel,
    tracer: Arc<Tracer>,
    primaries: PrimaryWatch,
    standby: Option<Arc<StandbyDial>>,
}

impl Attempt {
    /// A standby relay: dialed at its turn, and a 4404 there starts the peer's standby backoff.
    async fn standby(&self, u: String) -> RaceResult {
        let turn = self
            .primaries
            .standby_turn(
                &self.env.clock,
                STANDBY_PRIMARY_FAILOVER_TIMEOUT,
                [&self.decided, &self.race],
                self.standby.as_deref(),
            )
            .await;
        let undialed = |err| RaceResult {
            conn: Claim(None),
            url: u.clone(),
            err: Some(err),
        };
        match turn {
            StandbyTurn::Over => return undialed(LinkError::Failed(ERR_LOST.into())),
            StandbyTurn::CoolingDown => {
                self.tracer.emit("standby-cooldown", &u);
                return undialed(LinkError::closed(close_code::OFFLINE));
            }
            StandbyTurn::Dial => self.tracer.emit("standby", &u),
        }
        let res = self.run(u).await;
        if let Some(s) = &self.standby
            && res
                .err
                .as_ref()
                .is_some_and(|e| e.code() == close_code::OFFLINE)
        {
            s.offline();
        }
        res
    }

    /// Dials `u` and waits for its pong. The race pings each socket itself, so it dials sockets of its own (never a
    /// tunnel session); the watchdog starts only on the winner.
    async fn run(&self, u: String) -> RaceResult {
        let (race, tracer) = (&self.race, &self.tracer);
        let dialed = tokio::select! {
            r = dial_socket(&self.env, &u, &self.node_id, &self.opts, Target::Relay, false) => r,
            () = race.cancelled() => Err(DialError::Io("dial cancelled".into())),
        };
        let c = match dialed {
            Ok(c) => c,
            Err(e) => {
                tracer.emit(
                    if race.is_cancelled() {
                        "cancelled"
                    } else {
                        "failed"
                    },
                    &u,
                );
                return RaceResult {
                    conn: Claim(None),
                    url: u,
                    err: Some(e.into()),
                };
            }
        };
        tracer.emit("ws", &u);
        let pinged = tokio::select! {
            r = c.ping() => r,
            () = race.cancelled() => Err(()),
        };
        if pinged.is_err() {
            // A relay with no uplink for the node may close 4404 before the ping goes out.
            let err = c.closed_with().await;
            tracer.emit(&closed_event(&err), &u);
            return RaceResult {
                conn: Claim(Some(c)),
                url: u,
                err: Some(err),
            };
        }
        tokio::select! {
            () = c.pong().cancelled() => {
                tracer.emit("pong", &u);
                RaceResult { conn: Claim(Some(c)), url: u, err: None }
            }
            () = c.done().cancelled() => {
                let err = match c.terminal() {
                    Some(e @ LinkError::Closed(_)) => e,
                    _ => LinkError::closed(close_code::ABNORMAL),
                };
                tracer.emit(&closed_event(&err), &u);
                RaceResult { conn: Claim(None), url: u, err: Some(err) }
            }
            () = self.decided.cancelled() => RaceResult { conn: Claim(Some(c)), url: u, err: Some(LinkError::Failed(ERR_LOST.into())) },
            () = race.cancelled() => RaceResult { conn: Claim(Some(c)), url: u, err: Some(LinkError::Failed("race timed out".into())) },
        }
    }
}

impl Racer {
    /// Opens one client socket per primary relay in parallel (standby relays once those failed or stayed silent), sends ping on each and keeps the first that answers pong; every
    /// other socket that connects is closed with 1000 before any other byte. A relay where the node is offline closes
    /// 4404 before any pong, so it never wins. Losers finish their dial within the race's bound (Go `Racer.Dial`).
    pub async fn dial(
        &self,
        env: &NetEnv,
        relays: &[String],
        node_id: &str,
        opts: &DialOptions,
    ) -> Result<(BoxConn, String), LinkError> {
        if relays.is_empty() {
            return Err(LinkError::Failed("relay: no relays".into()));
        }
        let bound = self
            .timeout
            .filter(|d| !d.is_zero())
            .unwrap_or(DIAL_RACE_TIMEOUT);
        let tracer = Tracer::new(
            self.trace.clone().or_else(|| opts.trace.clone()),
            &env.clock,
        );
        let race = Cancel::new();
        let mut guard = CancelOnDrop(Some(race.clone()));
        {
            let race = race.clone();
            let clock = env.clock.clone();
            tokio::spawn(async move {
                let s = clock.sleep(bound);
                tokio::select! {
                    () = s => race.cancel(),
                    () = race.cancelled() => {}
                }
            });
        }
        let decided = Cancel::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<RaceResult>(relays.len());
        let socket_opts = DialOptions {
            control: opts.control,
            entitlement: opts.entitlement.clone(),
            tunnels: None,
            trace: None,
        };
        let attempt = Arc::new(Attempt {
            env: env.clone(),
            node_id: node_id.to_owned(),
            opts: socket_opts,
            race: race.clone(),
            decided: decided.clone(),
            tracer: tracer.clone(),
            primaries: PrimaryWatch::new(
                relays.iter().filter(|u| !self.roles.is_standby(u)).count(),
            ),
            standby: self.standby.clone(),
        });
        for u in relays {
            let (attempt, u, tx) = (attempt.clone(), u.clone(), tx.clone());
            let is_standby = self.roles.is_standby(&u);
            tokio::spawn(async move {
                let res = if is_standby {
                    attempt.standby(u).await
                } else {
                    let res = attempt.run(u).await;
                    if let Some(e) = &res.err {
                        attempt.primaries.failed(e.code());
                    }
                    res
                };
                let _ = tx.send(res).await;
            });
        }
        drop(tx);
        let mut errs = Vec::new();
        let mut closed = Vec::new();
        for i in 0..relays.len() {
            let Some(mut r) = rx.recv().await else { break };
            if r.err.is_none()
                && let Some(c) = r.conn.take()
            {
                tracer.emit("winner", &r.url);
                decided.cancel();
                c.start_watchdog(PING_INTERVAL);
                guard.0 = None;
                let left = relays.len() - i - 1;
                let (settled, tracer) = (self.settled.clone(), tracer.clone());
                tokio::spawn(async move {
                    for _ in 0..left {
                        if let Some(mut r) = rx.recv().await
                            && let Some(c) = r.conn.take()
                        {
                            c.close_with(close_code::NORMAL).await;
                            tracer.emit("loser closed", &r.url);
                            closed.push(r.url);
                        }
                    }
                    race.cancel();
                    if let Some(s) = settled {
                        s(closed);
                    }
                });
                return Ok((c as BoxConn, r.url));
            }
            if let Some(c) = r.conn.take() {
                c.close(close_code::NORMAL).await;
                closed.push(r.url.clone());
            }
            errs.push(
                r.err
                    .unwrap_or_else(|| LinkError::Failed("relay: no answer".into())),
            );
        }
        race.cancel();
        if let Some(s) = &self.settled {
            s(closed);
        }
        if let Some(off) = errs.iter().find(|e| e.code() == close_code::OFFLINE) {
            return Err(off.clone());
        }
        Err(errs
            .pop()
            .unwrap_or_else(|| LinkError::Failed("relay: no relays".into())))
    }
}

/// Races `relays` with the default options (Go `relay.DialRace`).
pub async fn dial_race(
    env: &NetEnv,
    relays: &[String],
    node_id: &str,
) -> Result<(BoxConn, String), LinkError> {
    Racer::default()
        .dial(env, relays, node_id, &DialOptions::default())
        .await
}
