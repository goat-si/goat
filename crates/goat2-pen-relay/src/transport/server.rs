//! The relay core (Go's `Server` with `ServeHTTP`, `AdminHandler`, `reserve`, `evict`, `release`, `Close`,
//! `DropUplink`, `Online`, `Rooms`; `relayserver.go:111-1310`) and its [`RelayService`].
//!
//! It serves the relay contract as Go's relay does with no entitlement verifier, JWT verifier, traffic log, meter,
//! quotas, push service or v2 tunnel: `/healthz`, `/v1/node/<id>` and `/v1/client/<id>`, and on every other route
//! the answer Go gives while that route's handle or setting is unset. Settings that need a lane not wired in yet are
//! refused at [`Relay::new`] with [`Error::Config`] rather than ignored.

use std::collections::HashMap;
use std::net::TcpListener as StdTcpListener;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use futures_util::future::BoxFuture;
use goat2_pen_proto::identity::valid_node_id;
use goat2_pen_proto::wire;
use hyper::body::Incoming;
use hyper::upgrade::OnUpgrade;
use hyper::{Request, Response, StatusCode};
use tokio::net::TcpListener;
use tokio::sync::watch;

use super::admission;
use super::http::{
    bad_request, decode_path, healthz, http_error, not_found, query_get, request_host,
    switching_protocols, verify_client_request, wants_websocket,
};
use super::listen::CapListener;
use super::socket::{self, ConnWriter};
use super::source::source_key;
use crate::budget::{Budget, OutQueue, Pool, Shares};
use crate::config::Config;
use crate::contract::{CODE_TRY_AGAIN_LATER, Limits};
use crate::error::Error;
use crate::hooks::{Hooks, NoHooks, Role};
use crate::room::{Room, RoomEnv, RoomHost, Sock, SockId};
use crate::route::{self, Route};
use crate::service::{Body, MemoryPressure, Peer, RelayService};
use crate::transport::TransportConfig;

/// The handles a relay runs with besides its settings. The lanes add theirs (verifiers, the traffic log, the push
/// service) when P3-A wires them in.
#[derive(Clone)]
pub struct Wiring {
    /// Observers (Go's `Hooks`).
    pub hooks: Arc<dyn Hooks>,
    /// The cgroup memory check asked before each upgrade (Go's `memoryTight`); none never refuses.
    pub memory_pressure: Option<Arc<dyn MemoryPressure>>,
}

impl Default for Wiring {
    fn default() -> Self {
        Wiring {
            hooks: Arc::new(NoHooks),
            memory_pressure: None,
        }
    }
}

struct RoomEntry {
    room: Arc<Room>,
    refs: usize,
}

/// The server's state under its lock (Go's `s.mu`).
#[derive(Default)]
struct ServerState {
    /// Once [`RelayService::close`] starts, new sockets are refused.
    closing: bool,
    rooms: HashMap<String, RoomEntry>,
    socks: HashMap<SockId, Arc<Sock>>,
    total: usize,
    per_ip: HashMap<String, usize>,
    shares: Shares,
    /// Unauthenticated uplinks per node id, oldest first.
    unauth: HashMap<String, Vec<Arc<Sock>>>,
}

struct Core {
    env: Arc<RoomEnv>,
    transport: TransportConfig,
    require_entitlement: bool,
    pool: Arc<Pool>,
    memory: Option<Arc<dyn MemoryPressure>>,
    state: Mutex<ServerState>,
    next_id: AtomicU64,
    me: Weak<Core>,
}

/// A relay. Serve it with [`RelayService`] on listeners from [`Relay::listen`].
#[derive(Clone)]
pub struct Relay {
    core: Arc<Core>,
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relay").finish_non_exhaustive()
    }
}

/// Settings this core cannot honour yet, each with its lane: refused, never silently dropped.
fn unwired(config: &Config) -> Option<&'static str> {
    let p = &config.policy;
    let a = &config.accounting;
    if config.tunnel.enable_v2 {
        return Some("relay: /v2/tunnel is not wired into goat2-pen-relay yet (lane P3-B)");
    }
    if p.revocation_admin_token.is_set() || p.revocation_stream_token.is_set() {
        return Some(
            "relay: the revocation and owner-slot endpoints are not wired into goat2-pen-relay yet (lane P3-C)",
        );
    }
    if !p.trust_proxy_cidrs.is_empty() {
        return Some("relay: trusted proxies are not wired into goat2-pen-relay yet (lane P3-C)");
    }
    if a.meter.metering() {
        return Some("relay: metering is not wired into goat2-pen-relay yet (lane P3-C)");
    }
    if a.quota.enabled() {
        return Some("relay: quotas are not wired into goat2-pen-relay yet (lane P3-C)");
    }
    None
}

impl Relay {
    /// A relay with `config` (Go's `New` and the `Server` fields). Fails with [`Error::Config`] on a setting whose
    /// lane is not wired into the core yet.
    pub fn new(config: Config, wiring: Wiring) -> Result<Relay, Error> {
        if let Some(msg) = unwired(&config) {
            return Err(Error::Config(msg.to_owned()));
        }
        let core = Arc::new_cyclic(|me| Core {
            env: Arc::new(RoomEnv {
                limits: config.limits.resolved(),
                caps: config.room,
                hooks: wiring.hooks,
            }),
            transport: config.transport.clone(),
            require_entitlement: config.policy.require_entitlement,
            pool: Arc::new(Pool::new(&config.budget)),
            memory: wiring.memory_pressure,
            state: Mutex::new(ServerState::default()),
            next_id: AtomicU64::new(1),
            me: me.clone(),
        });
        Ok(Relay { core })
    }

    /// The timeouts in force (zero fields resolved to the defaults).
    pub fn limits(&self) -> Limits {
        self.core.env.limits
    }

    /// `ln` with the relay's connection caps (`Listen`).
    pub fn listen(&self, ln: TcpListener) -> CapListener {
        CapListener::new(ln, &self.core.transport)
    }

    /// A standard listener with the relay's caps (`ln` is made non-blocking).
    pub fn listen_std(&self, ln: StdTcpListener) -> std::io::Result<CapListener> {
        ln.set_nonblocking(true)?;
        Ok(self.listen(TcpListener::from_std(ln)?))
    }

    /// Nodes with open sockets (`Rooms`).
    pub fn rooms(&self) -> usize {
        self.core.lock().rooms.len()
    }

    /// Sockets counted against the caps now.
    pub fn sockets(&self) -> usize {
        self.core.lock().total
    }

    /// Sources with sockets now.
    pub fn sources(&self) -> usize {
        self.core.lock().shares.len()
    }

    /// Whether `node_id` has an authenticated uplink (`Online`).
    pub fn online(&self, node_id: &str) -> bool {
        self.core
            .room(node_id)
            .is_some_and(|rm| rm.lock().uplink().is_some())
    }

    /// Aborts `node_id`'s uplink as a failing network would (`DropUplink`).
    pub fn drop_uplink(&self, node_id: &str) -> bool {
        match self.core.room(node_id).and_then(|rm| rm.uplink_sock()) {
            Some(up) => {
                up.abort.abort();
                true
            }
            None => false,
        }
    }

    /// What every socket's queued messages hold now (`Queued`).
    pub fn queued(&self) -> i64 {
        self.core.pool.queued()
    }

    /// What messages being read hold past their sockets' read allowance now (`Reading`).
    pub fn reading(&self) -> i64 {
        self.core.pool.reading()
    }
}

impl RelayService for Relay {
    fn serve(&self, req: Request<Incoming>, peer: Peer) -> BoxFuture<'static, Response<Body>> {
        let core = Arc::clone(&self.core);
        Box::pin(async move { core.serve_public(req, peer) })
    }

    fn serve_admin(
        &self,
        req: Request<Incoming>,
        _peer: Peer,
    ) -> BoxFuture<'static, Response<Body>> {
        Box::pin(async move { serve_admin(&req) })
    }

    fn close(&self) -> BoxFuture<'static, ()> {
        let core = Arc::clone(&self.core);
        Box::pin(async move { core.close() })
    }
}

/// `AdminHandler`: `/healthz`, and the admin endpoints, which answer 404 while no admin token is set.
fn serve_admin<B>(req: &Request<B>) -> Response<Body> {
    let Some(path) = decode_path(req.uri().path()) else {
        return bad_request();
    };
    match route::admin(&path) {
        Route::Healthz => healthz(),
        _ => not_found(),
    }
}

impl RoomHost for Core {
    fn authed(&self, k: &Sock) {
        let mut st = self.lock();
        authed_locked(&mut st, k);
    }
}

/// Stops counting `k` as an unauthenticated uplink (`authedLocked`).
fn authed_locked(st: &mut ServerState, k: &Sock) {
    if !k.unauth_counted.swap(false, Ordering::SeqCst) {
        return;
    }
    if let Some(q) = st.unauth.get_mut(&k.node_id) {
        q.retain(|x| x.id != k.id);
        if q.is_empty() {
            st.unauth.remove(&k.node_id);
        }
    }
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, ServerState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn hooks(&self) -> &dyn Hooks {
        &*self.env.hooks
    }

    fn room(&self, node_id: &str) -> Option<Arc<Room>> {
        self.lock().rooms.get(node_id).map(|e| Arc::clone(&e.room))
    }

    /// Whether the request's Host names the public origin (`hostMatches`).
    fn host_matches(&self, host: &str) -> bool {
        let origin = &self.transport.public_origin;
        let scheme = origin.split_once("://").map_or(origin.as_str(), |(s, _)| s);
        wire::relay_origin(&format!("{scheme}://{host}")).is_ok_and(|o| &o == origin)
    }

    /// The origin an uplink on this request signs (`requestOrigin`).
    fn request_origin<B>(&self, req: &Request<B>, tls: bool) -> String {
        if !self.transport.public_origin.is_empty() {
            return self.transport.public_origin.clone();
        }
        let host = request_host(req);
        if host.is_empty() {
            return String::new();
        }
        let scheme = if tls { "wss" } else { "ws" };
        wire::relay_origin(&format!("{scheme}://{host}")).unwrap_or_default()
    }

    /// `ServeHTTP`.
    fn serve_public(self: Arc<Self>, req: Request<Incoming>, peer: Peer) -> Response<Body> {
        // With a public origin the Host must name it: uplinks sign that origin, and a relay reached under another
        // name must not let a node sign for it.
        if !self.transport.public_origin.is_empty() && !self.host_matches(&request_host(&req)) {
            return http_error(StatusCode::MISDIRECTED_REQUEST, "misdirected request", &[]);
        }
        let Some(path) = decode_path(req.uri().path()) else {
            return bad_request();
        };
        match route::public(&path) {
            Route::Healthz => healthz(),
            // With no admin or stream token, Go's admin endpoints answer 404 (`authorizeBearerToken`), as they do
            // with `DisablePublicAdmin`.
            Route::Admin(_) | Route::NotFound => not_found(),
            // The ticket endpoint needs the v2 tunnel, off here (`handleWSTicket`).
            Route::WsTicket => http_error(
                StatusCode::NOT_FOUND,
                "not found",
                &[("cache-control", "no-store"), ("vary", "Origin")],
            ),
            // Account rooms need the entitlement verifier (`serveAccountRoom`, `checkAccountRoomEntitlement`).
            Route::AccountRoom(id) => {
                if !admission::valid_account_id(id) {
                    http_error(StatusCode::BAD_REQUEST, "bad account id", &[])
                } else {
                    http_error(StatusCode::FORBIDDEN, admission::REASON_NO_VERIFIER, &[])
                }
            }
            // No push service (`servePush`).
            Route::Push(_) => http_error(
                StatusCode::NOT_FOUND,
                "not found",
                &[("cache-control", "no-store")],
            ),
            Route::Socket { role, node_id } => {
                let node_id = node_id.to_owned();
                self.serve_socket(req, peer, role, node_id)
            }
        }
    }

    fn serve_socket(
        self: Arc<Self>,
        mut req: Request<Incoming>,
        peer: Peer,
        role: Role,
        node_id: String,
    ) -> Response<Body> {
        if role == Role::Tunnel {
            // `EnableV2Tunnel` is off: [`Relay::new`] refuses it until lane P3-B is wired in.
            return not_found();
        }
        if !valid_node_id(&node_id) {
            return http_error(StatusCode::BAD_REQUEST, "bad node id", &[]);
        }
        let reject = if role == Role::Node {
            if let Some(refused) = admission::uplink(req.headers(), self.require_entitlement) {
                return refused;
            }
            None
        } else {
            admission::client(
                req.uri().query(),
                req.headers(),
                role,
                self.require_entitlement,
            )
        };
        if !wants_websocket(req.headers()) {
            return http_error(
                StatusCode::UPGRADE_REQUIRED,
                "websocket upgrade required",
                &[],
            );
        }
        let ip = source_key(peer.remote);
        if let Some((code, reason)) = reject {
            let Some((k, _)) = self.reserve(&node_id, &ip, role, false, false) else {
                return too_many();
            };
            return self.accept_and_close(&mut req, k, code, reason);
        }
        // Without a verifier, a declared control channel is one unless the relay requires entitlements, which then
        // refused the client above (`relayserver.go:615-621`).
        let control = role == Role::Client
            && query_get(req.uri().query(), wire::CHANNEL_PARAM) == wire::CHANNEL_CONTROL
            && !self.require_entitlement;
        let Some((k, victim)) = self.reserve(&node_id, &ip, role, control, role == Role::Node)
        else {
            return too_many();
        };
        if let Some(v) = victim {
            self.evict(&v);
        }
        if self.memory.as_ref().is_some_and(|m| m.tight()) {
            return self.accept_and_close(&mut req, k, CODE_TRY_AGAIN_LATER, "busy");
        }
        let key = match verify_client_request(&req) {
            Ok(key) => key,
            Err(refused) => {
                self.unreserve(&k);
                return *refused;
            }
        };
        let origin = self.request_origin(&req, peer.tls);
        let upgrade = hyper::upgrade::on(&mut req);
        tokio::spawn(Arc::clone(&self).run_socket(upgrade, k, origin));
        switching_protocols(&key, None)
    }

    /// Upgrades only to close with `code` and `reason`, holding the socket's reservation meanwhile.
    fn accept_and_close(
        self: Arc<Self>,
        req: &mut Request<Incoming>,
        k: Arc<Sock>,
        code: u16,
        reason: &'static str,
    ) -> Response<Body> {
        let key = match verify_client_request(req) {
            Ok(key) => key,
            Err(refused) => {
                self.unreserve(&k);
                return *refused;
            }
        };
        let upgrade = hyper::upgrade::on(req);
        tokio::spawn(async move {
            if let Ok(upgraded) = upgrade.await {
                socket::close_with(upgraded, k.budget.clone(), code, reason).await;
            }
            self.unreserve(&k);
        });
        switching_protocols(&key, None)
    }

    /// The socket's life once upgraded: join its room, run its protocol, then give back what it held.
    async fn run_socket(self: Arc<Self>, upgrade: OnUpgrade, k: Arc<Sock>, origin: String) {
        let Ok(upgraded) = upgrade.await else {
            self.unreserve(&k);
            return;
        };
        let (conn, mut reader) = socket::open(upgraded, k.budget.clone(), Arc::clone(&k.abort));
        let (reader_done, reader_done_rx) = watch::channel(false);
        let hooks = Arc::clone(&self.env.hooks);
        let role = k.role;
        let out = OutQueue::start(
            Box::new(ConnWriter::new(conn, reader_done_rx)),
            Arc::clone(&k.abort),
            self.env.limits.write_timeout,
            Some(k.budget.clone()),
            Some(Box::new(move || hooks.on_write_failed(role))),
        );
        let (room, closing) = self.join(&k);
        room.join(Arc::clone(&k), Arc::clone(&out));
        // Only now may an eviction reach the socket through its room, so the eviction mark is read after it joined.
        let evicted = self.publish_room(&k, &room);
        self.hooks().on_socket_start(&k.node_id, k.role, k.control);
        if closing {
            // Close took its list of sockets before this one joined.
            k.abort.abort();
        }
        let handle = match k.role {
            Role::Node => {
                room.accept_uplink(k.id, origin);
                if evicted {
                    // A newer uplink for this node took its place while this one was upgrading.
                    room.fail_open(k.id, wire::close_code::CAPS);
                }
                true
            }
            _ => room.accept_client(k.id),
        };
        socket::read_loop(&room, &k, &mut reader, handle).await;
        reader_done.send_replace(true);
        out.wait().await;
        room.leave(k.id);
        self.release(&k);
        self.hooks().on_socket_done(&k.node_id, k.role);
    }

    /// Registers `k` and counts it in its node's room, made if need be (`ServeHTTP` after `Accept`). The socket's
    /// room is published by [`Core::publish_room`] once the room holds it.
    fn join(&self, k: &Arc<Sock>) -> (Arc<Room>, bool) {
        let mut st = self.lock();
        st.socks.insert(k.id, Arc::clone(k));
        let closing = st.closing;
        let host: Weak<dyn RoomHost> = self.me.clone();
        let entry = st
            .rooms
            .entry(k.node_id.clone())
            .or_insert_with(|| RoomEntry {
                room: Arc::new(Room::new(k.node_id.clone(), Arc::clone(&self.env), host)),
                refs: 0,
            });
        entry.refs += 1;
        (Arc::clone(&entry.room), closing)
    }

    /// Makes `room` the socket's, under the server lock as Go sets `k.room`, and reports whether a newer uplink
    /// evicted it meanwhile. An eviction before this finds no room and only marks the socket; one after it reaches
    /// the socket in its room.
    fn publish_room(&self, k: &Arc<Sock>, room: &Arc<Room>) -> bool {
        let _st = self.lock();
        let _ = k.room.set(Arc::clone(room));
        k.evicted.load(Ordering::SeqCst)
    }

    /// Counts a socket against the caps before it is accepted (`reserve`). An uplink past the unauthenticated cap for
    /// its node takes the place of the oldest one, returned to be evicted: a squatter holding unanswered uplinks must
    /// not lock the real node out.
    fn reserve(
        &self,
        node_id: &str,
        ip: &str,
        role: Role,
        control: bool,
        uplink: bool,
    ) -> Option<(Arc<Sock>, Option<Arc<Sock>>)> {
        let mut st = self.lock();
        let held = st.per_ip.get(ip).copied().unwrap_or(0);
        if st.closing
            || st.total >= self.transport.max_sockets()
            || held >= self.transport.max_per_ip()
        {
            return None;
        }
        st.total += 1;
        *st.per_ip.entry(ip.to_owned()).or_default() += 1;
        let src = st.shares.acquire(ip);
        let budget = Budget::new(Arc::clone(&self.pool), src);
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let k = Arc::new(Sock::new(
            id,
            node_id.to_owned(),
            ip.to_owned(),
            role,
            control,
            budget,
        ));
        if !uplink {
            return Some((k, None));
        }
        let max_unauth = self.transport.max_unauth_per_node();
        let victim = match st.unauth.get(node_id) {
            Some(q) if q.len() >= max_unauth => Some(Arc::clone(&q[0])),
            _ => None,
        };
        if let Some(v) = &victim {
            authed_locked(&mut st, v);
            v.evicted.store(true, Ordering::SeqCst);
        }
        k.unauth_counted.store(true, Ordering::SeqCst);
        st.unauth
            .entry(node_id.to_owned())
            .or_default()
            .push(Arc::clone(&k));
        Some((k, victim))
    }

    /// Closes an unauthenticated uplink 4429 unless it authenticated meanwhile; one still upgrading closes itself
    /// when it joins its room (`evict`).
    fn evict(&self, v: &Sock) {
        if let Some(room) = v.room.get() {
            room.evict(v);
        }
    }

    /// Gives back what [`Core::reserve`] counted (`unreserve`).
    fn unreserve(&self, k: &Sock) {
        let mut st = self.lock();
        unreserve_locked(&mut st, k);
    }

    /// A socket's handler ended: give back its caps, its share and its room (`release`).
    fn release(&self, k: &Sock) {
        let mut st = self.lock();
        unreserve_locked(&mut st, k);
        st.socks.remove(&k.id);
        let Some(room) = k.room.get() else {
            return;
        };
        let gone = match st.rooms.get_mut(&k.node_id) {
            Some(e) if Arc::ptr_eq(&e.room, room) => {
                e.refs -= 1;
                e.refs == 0
            }
            _ => false,
        };
        if gone {
            st.rooms.remove(&k.node_id);
        }
    }

    /// `Close`: refuse new sockets and abort every one.
    fn close(&self) {
        let all: Vec<Arc<Sock>> = {
            let mut st = self.lock();
            st.closing = true;
            st.socks.values().cloned().collect()
        };
        for k in all {
            k.abort.abort();
        }
    }
}

fn unreserve_locked(st: &mut ServerState, k: &Sock) {
    st.total -= 1;
    if let Some(n) = st.per_ip.get_mut(&k.ip) {
        *n -= 1;
        if *n == 0 {
            st.per_ip.remove(&k.ip);
        }
    }
    st.shares.release(&k.ip);
    authed_locked(st, k);
}

fn too_many() -> Response<Body> {
    http_error(StatusCode::TOO_MANY_REQUESTS, "too many sockets", &[])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounting::Meter;
    use crate::policy::Token;

    /// A writer that takes everything.
    struct Sink;

    impl crate::budget::WsWriter for Sink {
        fn write(
            &mut self,
            _text: bool,
            _data: Box<[u8]>,
        ) -> crate::budget::WriteFuture<'_, std::io::Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn close(&mut self, _code: u16) -> crate::budget::WriteFuture<'_, ()> {
            Box::pin(async {})
        }
    }

    #[tokio::test]
    async fn an_eviction_while_the_uplink_joins_its_room_is_not_lost() {
        // The window Go's afterAccept hook opens (relayserver.go:746-759,805-813): a newer uplink evicts this one
        // after it joined the server and before its room is published.
        let config = Config {
            transport: TransportConfig {
                max_unauth_per_node: 1,
                ..TransportConfig::default()
            },
            ..Config::default()
        };
        let relay = Relay::new(config, Wiring::default()).unwrap();
        let core = &relay.core;
        let node = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let (first, none) = core
            .reserve(node, "192.0.2.1", Role::Node, false, true)
            .unwrap();
        assert!(none.is_none());
        let (room, _) = core.join(&first);
        let (_second, victim) = core
            .reserve(node, "192.0.2.1", Role::Node, false, true)
            .unwrap();
        let victim = victim.expect("the oldest unauthenticated uplink is the victim");
        assert_eq!(victim.id, first.id);
        core.evict(&victim);
        let out = OutQueue::start(
            Box::new(Sink),
            Arc::clone(&first.abort),
            std::time::Duration::from_secs(10),
            None,
            None,
        );
        room.join(Arc::clone(&first), out);
        assert!(
            core.publish_room(&first, &room),
            "the eviction is seen once the room is published"
        );
    }

    #[test]
    fn settings_whose_lane_is_not_wired_in_are_refused() {
        let cases: [fn(&mut Config); 6] = [
            |c| c.tunnel.enable_v2 = true,
            |c| c.policy.revocation_admin_token = Token::new("t".into()),
            |c| c.policy.revocation_stream_token = Token::new("t".into()),
            |c| c.policy.trust_proxy_cidrs = vec!["10.0.0.0/8".parse().unwrap()],
            |c| {
                c.accounting.meter = Meter {
                    cap: 1,
                    ..Meter::default()
                }
            },
            |c| c.accounting.quota.sessions_per_sec = 1.0,
        ];
        for set in cases {
            let mut c = Config::default();
            set(&mut c);
            assert!(matches!(
                Relay::new(c, Wiring::default()),
                Err(Error::Config(_))
            ));
        }
        assert!(Relay::new(Config::default(), Wiring::default()).is_ok());
    }
}
