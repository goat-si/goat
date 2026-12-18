//! The relay core (Go's `Server` with `ServeHTTP`, `AdminHandler`, `reserve`, `evict`, `release`, `Close`,
//! `DropUplink`, `Online`, `Rooms`; `relayserver.go:111-1310`) and its [`RelayService`].
//!
//! Wires together all four Phase 3 lanes: P3-A (`transport`, `budget`, `room`), P3-B (`tunnel`), P3-C (`policy`,
//! `accounting`), and P3-D (`serve`, `extensions`).

use std::collections::{HashMap, HashSet};
use std::net::TcpListener as StdTcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Instant;

use futures_util::future::BoxFuture;
use goat2_pen_proto::identity::valid_node_id;
use goat2_pen_proto::wire;
use hyper::body::Incoming;
use hyper::upgrade::OnUpgrade;
use hyper::{Request, Response, StatusCode};
use tokio::net::TcpListener;
use tokio::sync::{Notify, watch};

use super::http::{
    bad_request, decode_path, healthz, http_error, not_found, query_get, request_host,
    switching_protocols, verify_client_request, wants_websocket,
};
use super::listen::{CapAdmission, CapListener};
use super::socket::{self, ConnWriter};
use super::wiring::{CoreMeterState, LogSinkWriter, match_view};
use crate::accounting::meter::{
    Account, MeterBook, RoomBilling, RoomId, Usage, strip_billing_prefix,
};
use crate::accounting::observe::{EntitlementCounters, ObserveSnapshot};
use crate::accounting::quota::{AccountOf, QuotaBook, QuotaStats};
use crate::accounting::traffic::{Collect, LiveBytes, ObserveSource, Traffic};
use crate::accounting::{Meter, Quota};
use crate::budget::{Budget, OutQueue, Pool, Shares};
use crate::clock::{Clock, SystemClock};
use crate::config::Config;
use crate::contract::{CODE_TRY_AGAIN_LATER, Limits};
use crate::error::Error;
use crate::extensions::account_room::{AccountRoomHost, AccountRooms, serve_account_room};
use crate::extensions::push::http::serve_push;
use crate::extensions::push::service::PushService;
use crate::extensions::{EntitlementGate, Grant};
use crate::hooks::{Hooks, NoHooks, Role};
use crate::policy::admission::{
    CloseRefusal, HttpRefusal, REASON_ENTITLEMENT_REQUIRED, SocketJwt, UplinkRefusal,
};
use crate::policy::core::{Policy, PolicyHandles, StoreFullHook};
use crate::policy::entitlement::{Entitlement, extract_entitlement_token};
use crate::policy::jwt::JwtVerifier;
use crate::policy::proxy::client_source_key;
use crate::policy::sockets::{EntitlementMatch, SocketMatch};
use crate::policy::verifier::EntitlementVerifier;
use crate::policy::ws_ticket::WS_TUNNEL_SUBPROTOCOL;
use crate::room::{Room, RoomEnv, RoomHost, Sock, SockId};
use crate::route::{self, AdminRoute, Route};
use crate::serve::LogSink;
use crate::service::{Body, MemoryPressure, Peer, RelayService};
use crate::transport::TransportConfig;

/// The handles a relay runs with besides its settings (Go's non-setting fields on `relayserver.Server`).
#[derive(Clone)]
pub struct Wiring {
    /// Observers (Go's `Hooks`).
    pub hooks: Arc<dyn Hooks>,
    /// Wall clock behind TTLs, leases, entitlement times and the meter (Go's `Server.Now`); `None` uses [`SystemClock`].
    pub clock: Option<Arc<dyn Clock>>,
    /// The cgroup memory check asked before each upgrade (Go's `memoryTight`); none never refuses.
    pub memory_pressure: Option<Arc<dyn MemoryPressure>>,
    /// Verifies Ed25519 entitlement tokens (`Entitlements`); `None` for an anonymous relay.
    pub entitlements: Option<Arc<EntitlementVerifier>>,
    /// Verifies revocation and owner-lineage JWTs (`JWTVerifier`).
    pub jwt: Option<Arc<dyn JwtVerifier>>,
    /// Called when a revocation could not be stored because the store is full (`OnRevocationStoreFull`).
    pub on_revocation_store_full: Option<StoreFullHook>,
    /// Maps a node id to its quota account key (`Quota.AccountOf`).
    pub account_of: Option<AccountOf>,
    /// Push notification service (`Push`); `None` answers 404 on `/v1/push/*`.
    pub push: Option<Arc<PushService>>,
    /// Traffic JSONL log sink (`TrafficLog`).
    pub traffic_log: Option<LogSink>,
}

impl Default for Wiring {
    fn default() -> Self {
        Wiring {
            hooks: Arc::new(NoHooks),
            clock: None,
            memory_pressure: None,
            entitlements: None,
            jwt: None,
            on_revocation_store_full: None,
            account_of: None,
            push: None,
            traffic_log: None,
        }
    }
}

struct RoomEntry {
    room: Arc<Room>,
    refs: usize,
    account_id: String,
}

struct SockEntry {
    sock: Arc<Sock>,
    owner_lineage_id: String,
    ent: Option<Arc<Entitlement>>,
}

/// The server's state under its lock (Go's `s.mu`).
#[derive(Default)]
struct ServerState {
    /// Once [`RelayService::close`] starts, new sockets are refused.
    closing: bool,
    rooms: HashMap<String, RoomEntry>,
    rooms_by_id: HashMap<RoomId, Arc<Room>>,
    socks: HashMap<SockId, SockEntry>,
    /// Live owner-lineage sockets grouped by `owner_account_id` (Go's `ownerAccountSocks`).
    owner_account_socks: HashMap<String, HashSet<SockId>>,
    total: usize,
    per_ip: HashMap<String, usize>,
    shares: Shares,
    /// Unauthenticated uplinks per node id, oldest first.
    unauth: HashMap<String, Vec<Arc<Sock>>>,
}

/// RAII handle tracking active socket handlers so `Close` can wait up to `WriteTimeout` for traffic tallies.
pub(crate) struct HandlerGuard {
    core: Arc<Core>,
}

impl Drop for HandlerGuard {
    fn drop(&mut self) {
        if self.core.handlers.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.core.handlers_done.notify_waiters();
        }
    }
}

pub(crate) struct Core {
    env: Arc<RoomEnv>,
    transport: TransportConfig,
    disable_public_admin: bool,
    meter_cfg: Meter,
    quota_cfg: Quota,
    pool: Arc<Pool>,
    memory: Option<Arc<dyn MemoryPressure>>,
    push: Option<Arc<PushService>>,
    account_rooms: Arc<AccountRooms>,
    observe: Arc<EntitlementCounters>,
    traffic_sink: Mutex<Option<LogSink>>,
    traffic_started: AtomicBool,
    close_started: AtomicBool,
    handlers: AtomicUsize,
    handlers_done: Notify,
    state: Mutex<ServerState>,
    next_id: AtomicU64,
    next_room_id: AtomicU64,
    me: Weak<Core>,
}

/// A relay. Serve it with [`RelayService`] on listeners from [`Relay::listen`] or [`crate::serve::server::serve_on`].
#[derive(Clone)]
pub struct Relay {
    core: Arc<Core>,
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Relay").finish_non_exhaustive()
    }
}

impl Relay {
    /// Builds a complete relay with `config` and `wiring` (Go's `relayserver.New` + `Server` fields).
    pub fn new(config: Config, wiring: Wiring) -> Result<Relay, Error> {
        let custom_clock = wiring.clock.is_some();
        let clock: Arc<dyn Clock> = wiring.clock.unwrap_or_else(|| Arc::new(SystemClock));
        let boot_mono = Instant::now();
        let boot_wall = clock.now();
        let policy = Arc::new(Policy::new(
            config.policy.clone(),
            config.tunnel.enable_v2,
            Arc::clone(&clock),
            PolicyHandles {
                entitlements: wiring.entitlements,
                jwt: wiring.jwt,
                on_revocation_store_full: wiring.on_revocation_store_full,
            },
        ));
        let meter = Arc::new(MeterBook::new(
            config.accounting.meter,
            Arc::clone(&clock),
            0,
        ));
        let quota = Arc::new(QuotaBook::new(
            config.accounting.quota,
            wiring.account_of,
            Arc::clone(&clock),
            0,
        ));
        let traffic = Traffic::new(Arc::clone(&clock));
        let traffic_enabled = wiring.traffic_log.is_some();
        let env = Arc::new(RoomEnv {
            limits: config.limits.resolved(),
            caps: config.room,
            tunnel: config.tunnel,
            hooks: wiring.hooks,
            policy,
            meter,
            quota,
            traffic,
            traffic_enabled,
            traffic_nodes: config.accounting.traffic_nodes,
            clock,
            custom_clock,
            boot_mono,
            boot_wall,
        });
        let core = Arc::new_cyclic(|me| Core {
            env,
            transport: config.transport.clone(),
            disable_public_admin: config.serve.disable_public_admin,
            meter_cfg: config.accounting.meter,
            quota_cfg: config.accounting.quota,
            pool: Arc::new(Pool::new(&config.budget)),
            memory: wiring.memory_pressure,
            push: wiring.push,
            account_rooms: Arc::new(AccountRooms::new()),
            observe: Arc::new(EntitlementCounters::default()),
            traffic_sink: Mutex::new(wiring.traffic_log),
            traffic_started: AtomicBool::new(false),
            close_started: AtomicBool::new(false),
            handlers: AtomicUsize::new(0),
            handlers_done: Notify::new(),
            state: Mutex::new(ServerState::default()),
            next_id: AtomicU64::new(1),
            next_room_id: AtomicU64::new(1),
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

    /// Accept-time connection caps behind [`crate::serve::server::Admission`].
    pub fn admission(&self) -> CapAdmission {
        CapAdmission::new(&self.core.transport)
    }

    /// Meter persistence handle behind [`crate::serve::meter::MeterState`].
    pub fn meter_state(&self) -> CoreMeterState {
        CoreMeterState::new(Arc::clone(&self.core.env.meter))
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

    /// Billing account id bound to `node_id`'s room, or empty when offline (`RoomAccount`).
    pub fn room_account(&self, node_id: &str) -> String {
        self.core
            .lock()
            .rooms
            .get(node_id)
            .map(|e| strip_billing_prefix(&e.account_id).to_owned())
            .unwrap_or_default()
    }

    /// Meter usage of an account key, account id or node id (`Usage`).
    pub fn usage(&self, account: &str) -> Option<Usage> {
        self.core.env.meter.usage(account)
    }

    /// Quota rejection stats of an account (`QuotaStats`).
    pub fn quota_stats(&self, account: &str) -> QuotaStats {
        self.core.env.quota.stats(account)
    }

    /// Snapshot of `/entitlement/observe` counters (`EntitlementObserve`).
    pub fn observe(&self) -> ObserveSnapshot {
        self.core.observe.snapshot()
    }

    /// Policy state (revocations, owner slots, tickets, entitlements).
    pub fn policy(&self) -> &Arc<Policy> {
        &self.core.env.policy
    }

    /// Account room registry.
    pub fn account_rooms(&self) -> &Arc<AccountRooms> {
        &self.core.account_rooms
    }
}

impl RelayService for Relay {
    fn serve(&self, req: Request<Incoming>, peer: Peer) -> BoxFuture<'static, Response<Body>> {
        let core = Arc::clone(&self.core);
        Box::pin(async move { core.serve_public(req, peer).await })
    }

    fn serve_admin(&self, req: Request<Incoming>, peer: Peer) -> BoxFuture<'static, Response<Body>> {
        let core = Arc::clone(&self.core);
        Box::pin(async move { core.serve_admin(req, peer).await })
    }

    fn close(&self) -> BoxFuture<'static, ()> {
        let core = Arc::clone(&self.core);
        Box::pin(async move { core.close().await })
    }
}

impl RoomHost for Core {
    fn on_uplink_authed(&self, k: &Sock, billing: &mut RoomBilling, ent: Option<&Entitlement>) {
        let mut st = self.lock();
        authed_locked(&mut st, k);
        self.env.meter.bind_room_account(billing, ent);
        self.env.quota.bind_room(billing, ent);
        if let Some(entry) = st.rooms.get_mut(&k.node_id) {
            entry.account_id.clone_from(&billing.account_id);
        }
    }

    fn swap_uplink_entitlement(
        &self,
        k: &Sock,
        billing: &mut RoomBilling,
        ent: Entitlement,
    ) -> Option<Arc<Entitlement>> {
        let mut st = self.lock();
        if self.env.policy.renewal_revoked(&ent) {
            return None;
        }
        let arc_ent = Arc::new(ent);
        if let Some(entry) = st.socks.get_mut(&k.id) {
            entry.ent = Some(Arc::clone(&arc_ent));
        }
        self.env.quota.bind_room(billing, Some(&arc_ent));
        Some(arc_ent)
    }

    fn start_traffic(&self) {
        self.ensure_traffic_started();
    }

    fn next_stream_id(&self) -> SockId {
        self.next_id.fetch_add(1, Ordering::SeqCst)
    }

    fn over_cap_siblings(&self, acct: &Arc<Account>, exclude: RoomId) {
        self.over_cap_siblings_for(acct, Some(exclude));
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
    pub(crate) fn self_arc(&self) -> Option<Arc<Core>> {
        self.me.upgrade()
    }

    pub(crate) fn limits(&self) -> Limits {
        self.env.limits
    }

    pub(crate) fn clock(&self) -> &Arc<dyn Clock> {
        &self.env.clock
    }

    pub(crate) fn policy(&self) -> &Arc<Policy> {
        &self.env.policy
    }

    pub(crate) fn meter(&self) -> &Arc<MeterBook> {
        &self.env.meter
    }

    pub(crate) fn meter_cfg(&self) -> Meter {
        self.meter_cfg
    }

    pub(crate) fn quota(&self) -> &Arc<QuotaBook> {
        &self.env.quota
    }

    pub(crate) fn quota_cfg(&self) -> Quota {
        self.quota_cfg
    }

    fn lock(&self) -> MutexGuard<'_, ServerState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn hooks(&self) -> &dyn Hooks {
        &*self.env.hooks
    }

    fn room(&self, node_id: &str) -> Option<Arc<Room>> {
        self.lock().rooms.get(node_id).map(|e| Arc::clone(&e.room))
    }

    fn acquire_handler(self: &Arc<Self>) -> HandlerGuard {
        self.handlers.fetch_add(1, Ordering::AcqRel);
        HandlerGuard {
            core: Arc::clone(self),
        }
    }

    fn count_entitlement(&self, role: Role, admitted: bool) {
        self.observe.count(role, admitted);
        self.ensure_traffic_started();
    }

    fn ensure_traffic_started(&self) {
        if !self.env.traffic_enabled || self.traffic_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(sink) = self
            .traffic_sink
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        else {
            return;
        };
        let observe: Option<ObserveSource> = self.env.policy.entitlements().map(|_| {
            let obs = Arc::clone(&self.observe);
            Box::new(move || obs.snapshot()) as ObserveSource
        });
        let me = self.me.clone();
        let collect: Collect = Box::new(move || {
            let Some(core) = me.upgrade() else {
                return Vec::new();
            };
            core.collect_all_live_bytes()
        });
        self.env.traffic.start(
            Box::new(LogSinkWriter::new(sink)),
            observe,
            Some(collect),
        );
    }

    fn collect_all_live_bytes(&self) -> Vec<LiveBytes> {
        let rooms: Vec<Arc<Room>> = {
            let st = self.lock();
            st.rooms.values().map(|e| Arc::clone(&e.room)).collect()
        };
        let mut out = Vec::new();
        for rm in rooms {
            rm.collect_live_bytes(&mut out);
        }
        out
    }

    /// Closes metered sessions on sibling rooms sharing `acct` (`overCapSiblings`). Caller MUST NOT hold any room lock.
    pub(crate) fn over_cap_siblings_for(&self, acct: &Arc<Account>, exclude: Option<RoomId>) {
        let ids = self.env.meter.sibling_rooms(acct, exclude);
        if ids.is_empty() {
            return;
        }
        let rooms: Vec<Arc<Room>> = {
            let st = self.lock();
            ids.iter()
                .filter_map(|id| st.rooms_by_id.get(id).cloned())
                .collect()
        };
        for rm in rooms {
            rm.over_cap();
        }
    }

    /// `kickSockets`: snapshot matching sockets under `s.mu`, then end clients/tunnels before uplinks.
    pub(crate) fn kick_matching_sockets(&self, code: u16, matches: &SocketMatch<'_>) -> usize {
        let (clients, uplinks) = {
            let st = self.lock();
            let mut clients = Vec::new();
            let mut uplinks = Vec::new();
            for entry in st.socks.values() {
                let uplink = entry.sock.role == Role::Node;
                if !match_view(
                    uplink,
                    &entry.sock.node_id,
                    &entry.sock.jwt,
                    &entry.owner_lineage_id,
                    entry.ent.as_deref(),
                    matches,
                ) {
                    continue;
                }
                if let Some(rm) = entry.sock.room.get() {
                    let target = (entry.sock.id, Arc::clone(rm));
                    if uplink {
                        uplinks.push(target);
                    } else {
                        clients.push(target);
                    }
                }
            }
            (clients, uplinks)
        };
        let mut kicked = 0;
        for (id, rm) in clients.into_iter().chain(uplinks) {
            if rm.kick_socket(id, code) {
                kicked += 1;
            }
        }
        kicked
    }

    /// `kickEntitlements`: snapshot matching sockets, re-check under room lock, then kick account rooms.
    pub(crate) fn kick_matching_entitlements(&self, matches: &EntitlementMatch<'_>) -> usize {
        let (clients, uplinks) = {
            let st = self.lock();
            let mut clients = Vec::new();
            let mut uplinks = Vec::new();
            for entry in st.socks.values() {
                if !entry.ent.as_deref().is_some_and(matches) {
                    continue;
                }
                if let Some(rm) = entry.sock.room.get() {
                    let target = (entry.sock.id, Arc::clone(rm));
                    if entry.sock.role == Role::Node {
                        uplinks.push(target);
                    } else {
                        clients.push(target);
                    }
                }
            }
            (clients, uplinks)
        };
        let mut kicked = 0;
        for (id, rm) in clients.into_iter().chain(uplinks) {
            if rm.kick_entitlement(id, matches) {
                kicked += 1;
            }
        }
        kicked += self
            .account_rooms
            .kick(|g: &dyn Grant| g.as_entitlement().is_some_and(matches));
        kicked
    }

    pub(crate) fn has_competing_owner(&self, account_id: &str, lineage_id: &str) -> bool {
        let st = self.lock();
        has_competing_owner_locked(&st, account_id, lineage_id)
    }

    /// Whether the request's Host names the public origin (`hostMatches`).
    fn host_matches(&self, host: &str) -> bool {
        let origin = &self.transport.public_origin;
        let scheme = origin.split_once("://").map_or(origin.as_str(), |(s, _)| s);
        wire::relay_origin(&format!("{scheme}://{host}")).is_ok_and(|o| &o == origin)
    }

    /// The origin an uplink or extension signs (`requestOrigin`).
    pub(crate) fn request_origin_for_host(&self, host: &str, tls: bool) -> String {
        if !self.transport.public_origin.is_empty() {
            return self.transport.public_origin.clone();
        }
        if host.is_empty() {
            return String::new();
        }
        let scheme = if tls { "wss" } else { "ws" };
        wire::relay_origin(&format!("{scheme}://{host}")).unwrap_or_default()
    }

    fn request_origin<B>(&self, req: &Request<B>, tls: bool) -> String {
        self.request_origin_for_host(&request_host(req), tls)
    }

    /// `AdminHandler`: `/healthz`, `/entitlement/observe`, `/revocations/*`, `/owner-slot*`.
    async fn serve_admin(self: Arc<Self>, req: Request<Incoming>, _peer: Peer) -> Response<Body> {
        let Some(path) = decode_path(req.uri().path()) else {
            return bad_request();
        };
        match route::admin(&path) {
            Route::Healthz => healthz(),
            Route::Admin(route) => self.dispatch_admin(route, req).await,
            _ => not_found(),
        }
    }

    async fn dispatch_admin(
        self: Arc<Self>,
        route: AdminRoute,
        req: Request<Incoming>,
    ) -> Response<Body> {
        match route {
            AdminRoute::EntitlementObserve => self.observe.handle(&self.env.policy, &req),
            AdminRoute::RevocationsPush => {
                self.env
                    .policy
                    .handle_revocation_push(req, self.as_ref())
                    .await
            }
            AdminRoute::RevocationsStream => self.env.policy.handle_revocation_stream(&req),
            AdminRoute::OwnerSlotClaim => {
                self.env
                    .policy
                    .handle_owner_slot_claim(req, self.as_ref())
                    .await
            }
            AdminRoute::OwnerSlotTransfer => {
                self.env
                    .policy
                    .handle_owner_slot_transfer(req, self.as_ref())
                    .await
            }
            AdminRoute::OwnerSlot => self.env.policy.handle_owner_slot_get(&req),
        }
    }

    /// `ServeHTTP`.
    async fn serve_public(self: Arc<Self>, req: Request<Incoming>, peer: Peer) -> Response<Body> {
        if !self.transport.public_origin.is_empty() && !self.host_matches(&request_host(&req)) {
            return http_error(StatusCode::MISDIRECTED_REQUEST, "misdirected request", &[]);
        }
        let Some(path) = decode_path(req.uri().path()) else {
            return bad_request();
        };
        match route::public(&path) {
            Route::Healthz => healthz(),
            Route::Admin(route) => {
                if self.disable_public_admin {
                    return not_found();
                }
                self.dispatch_admin(route, req).await
            }
            Route::WsTicket => {
                let origin = self.request_origin(&req, peer.tls);
                self.env.policy.handle_ws_ticket(req, peer, &origin).await
            }
            Route::AccountRoom(id) => {
                let id = id.to_owned();
                let host: Arc<dyn AccountRoomHost> = Arc::clone(&self) as Arc<dyn AccountRoomHost>;
                let gate: Arc<dyn EntitlementGate> = Arc::clone(&self) as Arc<dyn EntitlementGate>;
                serve_account_room(&self.account_rooms, host, gate, req, peer, &id).await
            }
            Route::Push(_) => serve_push(self.push.as_ref(), self.as_ref(), req, peer).await,
            Route::Socket { role, node_id } => {
                let node_id = node_id.to_owned();
                self.serve_socket(req, peer, role, node_id)
            }
            Route::NotFound => not_found(),
        }
    }

    fn serve_socket(
        self: Arc<Self>,
        mut req: Request<Incoming>,
        peer: Peer,
        role: Role,
        node_id: String,
    ) -> Response<Body> {
        if role == Role::Tunnel && !self.env.tunnel.enable_v2 {
            return not_found();
        }
        if !valid_node_id(&node_id) {
            return http_error(StatusCode::BAD_REQUEST, "bad node id", &[]);
        }
        let origin = self.request_origin(&req, peer.tls);
        let (ent, offered_pen_v2, reject): (Option<Entitlement>, bool, Option<CloseRefusal>) =
            if role == Role::Node {
                match self
                    .env
                    .policy
                    .verify_uplink_entitlement(req.headers(), &origin, &node_id)
                {
                    Ok(ent) => (ent, false, None),
                    Err(UplinkRefusal::Http { status, reason }) => {
                        if reason == REASON_ENTITLEMENT_REQUIRED && wants_websocket(req.headers()) {
                            self.count_entitlement(role, false);
                        }
                        let status =
                            StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN);
                        return http_error(status, reason, &[]);
                    }
                    Err(UplinkRefusal::Close(c)) => (None, false, Some(c)),
                }
            } else {
                let auth = self.env.policy.verify_client_or_tunnel_auth(
                    req.headers(),
                    req.uri().query(),
                    role,
                    &node_id,
                    &origin,
                );
                match auth.result {
                    Ok(ent) => (ent, auth.offered_pen_v2, None),
                    Err(c) => (None, auth.offered_pen_v2, Some(c)),
                }
            };
        if !wants_websocket(req.headers()) {
            return http_error(
                StatusCode::UPGRADE_REQUIRED,
                "websocket upgrade required",
                &[],
            );
        }
        let subproto = (role == Role::Tunnel && offered_pen_v2).then_some(WS_TUNNEL_SUBPROTOCOL);
        let ip = client_source_key(self.env.policy.config(), peer.remote, req.headers());
        if let Some(c) = reject {
            let Some((k, _, handler)) =
                self.reserve(&node_id, &ip, role, false, false, SocketJwt::default(), None)
            else {
                return too_many();
            };
            let count_req = c.reason == REASON_ENTITLEMENT_REQUIRED;
            return self.accept_and_close(
                &mut req, k, handler, c.code, c.reason, subproto, count_req,
            );
        }
        let jwt = match self.env.policy.check_upgrade_jwt(
            req.headers(),
            &node_id,
            ent.as_ref(),
            self.as_ref(),
        ) {
            Ok(j) => j,
            Err(HttpRefusal { status, reason }) => {
                let status = StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN);
                return http_error(status, reason, &[]);
            }
        };
        let control = matches!(role, Role::Client | Role::Tunnel)
            && query_get(req.uri().query(), wire::CHANNEL_PARAM) == wire::CHANNEL_CONTROL
            && self.env.policy.control_channel(ent.as_ref());
        let had_ent_token = !extract_entitlement_token(req.headers()).is_empty();
        let ent = ent.map(Arc::new);
        let Some((k, victim, handler)) =
            self.reserve(&node_id, &ip, role, control, role == Role::Node, jwt, ent)
        else {
            return too_many();
        };
        if let Some(v) = victim {
            self.evict(&v);
        }
        if self.memory.as_ref().is_some_and(|m| m.tight()) {
            return self.accept_and_close(
                &mut req,
                k,
                handler,
                CODE_TRY_AGAIN_LATER,
                "busy",
                subproto,
                false,
            );
        }
        let key = match verify_client_request(&req) {
            Ok(key) => key,
            Err(refused) => {
                self.unreserve(&k);
                drop(handler);
                return *refused;
            }
        };
        let upgrade = hyper::upgrade::on(&mut req);
        tokio::spawn(Arc::clone(&self).run_socket(upgrade, k, handler, origin, had_ent_token));
        switching_protocols(&key, subproto)
    }

    /// Upgrades only to close with `code` and `reason`, holding the socket's reservation meanwhile.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors Go's websocket.Accept + Close refusal path"
    )]
    fn accept_and_close(
        self: Arc<Self>,
        req: &mut Request<Incoming>,
        k: Arc<Sock>,
        handler: HandlerGuard,
        code: u16,
        reason: &'static str,
        subproto: Option<&'static str>,
        count_entitlement_required: bool,
    ) -> Response<Body> {
        let key = match verify_client_request(req) {
            Ok(key) => key,
            Err(refused) => {
                self.unreserve(&k);
                drop(handler);
                return *refused;
            }
        };
        let upgrade = hyper::upgrade::on(req);
        tokio::spawn(async move {
            if let Ok(upgraded) = upgrade.await {
                if count_entitlement_required {
                    self.count_entitlement(k.role, false);
                }
                socket::close_with(upgraded, k.budget.clone(), code, reason).await;
            }
            self.unreserve(&k);
            drop(handler);
        });
        switching_protocols(&key, subproto)
    }

    /// The socket's life once upgraded: join its room, run its protocol, then give back what it held.
    async fn run_socket(
        self: Arc<Self>,
        upgrade: OnUpgrade,
        k: Arc<Sock>,
        handler: HandlerGuard,
        origin: String,
        had_ent_token: bool,
    ) {
        let Ok(upgraded) = upgrade.await else {
            self.unreserve(&k);
            drop(handler);
            return;
        };
        if k.initial_ent.is_none()
            && !self.env.policy.entitlement_required()
            && self.env.policy.entitlements().is_some()
            && !had_ent_token
        {
            self.count_entitlement(k.role, true);
        }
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
        let (room, closing, competing_owner) = self.join(&k);
        room.join(Arc::clone(&k), Arc::clone(&out));
        let evicted = self.publish_room(&k, &room);
        self.hooks().on_socket_start(&k.node_id, k.role, k.control);
        if closing {
            k.abort.abort();
        }
        let recheck = self.env.policy.recheck_joined(
            &k.node_id,
            k.initial_ent.as_deref(),
            &k.jwt,
            competing_owner,
        );
        let handle = if let Some(code) = recheck {
            room.close_joined(k.id, code);
            false
        } else {
            match k.role {
                Role::Node => {
                    room.accept_uplink(k.id, origin);
                    if evicted {
                        room.fail_open(k.id, wire::close_code::CAPS);
                    }
                    true
                }
                Role::Tunnel => room.accept_tunnel(k.id),
                Role::Client => room.accept_client(k.id),
            }
        };
        socket::read_loop(&room, &k, &mut reader, handle).await;
        reader_done.send_replace(true);
        out.wait().await;
        let left = room.leave(k.id);
        self.release(&k);
        // After release, so a slow traffic log never holds the socket's caps (relayserver.go:773-780).
        if k.role == Role::Client
            && let Some(member) = left
        {
            room.finish_client_tally(member);
        }
        drop(handler);
        self.hooks().on_socket_done(&k.node_id, k.role);
    }

    /// Registers `k` and counts it in its node's room, made if need be (`ServeHTTP` after `Accept`).
    fn join(&self, k: &Arc<Sock>) -> (Arc<Room>, bool, bool) {
        let mut st = self.lock();
        let competing = has_competing_owner_locked(
            &st,
            &k.jwt.owner_account_id,
            &k.jwt.owner_lineage_id,
        );
        let effective_lineage = if competing {
            String::new()
        } else {
            k.jwt.owner_lineage_id.clone()
        };
        if !k.jwt.owner_account_id.is_empty() && !effective_lineage.is_empty() {
            st.owner_account_socks
                .entry(k.jwt.owner_account_id.clone())
                .or_default()
                .insert(k.id);
        }
        st.socks.insert(
            k.id,
            SockEntry {
                sock: Arc::clone(k),
                owner_lineage_id: effective_lineage,
                ent: k.initial_ent.clone(),
            },
        );
        let closing = st.closing;
        let host: Weak<dyn RoomHost> = self.me.clone();
        if let Some(entry) = st.rooms.get_mut(&k.node_id) {
            entry.refs += 1;
            return (Arc::clone(&entry.room), closing, competing);
        }
        let room_id = self.next_room_id.fetch_add(1, Ordering::SeqCst);
        let mut billing = RoomBilling::new(room_id, &k.node_id);
        if self.env.meter.metering() {
            billing.acct = self.env.meter.account(&billing.account_id, Some(room_id));
        }
        if self.env.quota.enabled() {
            let key = self.env.quota.room_key(&billing);
            billing.quota = Some(self.env.quota.acquire(&key));
        }
        let account_id = billing.account_id.clone();
        let room = Arc::new(Room::new(
            room_id,
            k.node_id.clone(),
            billing,
            Arc::clone(&self.env),
            host,
        ));
        st.rooms_by_id.insert(room_id, Arc::clone(&room));
        st.rooms.insert(
            k.node_id.clone(),
            RoomEntry {
                room: Arc::clone(&room),
                refs: 1,
                account_id,
            },
        );
        (room, closing, competing)
    }

    /// Makes `room` the socket's, under the server lock, and reports whether a newer uplink evicted it meanwhile.
    fn publish_room(&self, k: &Arc<Sock>, room: &Arc<Room>) -> bool {
        let _st = self.lock();
        let _ = k.room.set(Arc::clone(room));
        k.evicted.load(Ordering::SeqCst)
    }

    /// Counts a socket against the caps before it is accepted (`reserve`).
    #[allow(
        clippy::too_many_arguments,
        reason = "reserves socket caps, unauth eviction and upgrade auth state atomically"
    )]
    fn reserve(
        self: &Arc<Self>,
        node_id: &str,
        ip: &str,
        role: Role,
        control: bool,
        uplink: bool,
        jwt: SocketJwt,
        ent: Option<Arc<Entitlement>>,
    ) -> Option<(Arc<Sock>, Option<Arc<Sock>>, HandlerGuard)> {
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
            jwt,
            ent,
        ));
        let handler = self.acquire_handler();
        if !uplink {
            return Some((k, None, handler));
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
        Some((k, victim, handler))
    }

    /// Reserves a socket slot and queue budget for an account room member.
    pub(crate) fn reserve_account_room(
        &self,
        ip: &str,
    ) -> Option<(Arc<Core>, Budget, HandlerGuard)> {
        let core = self.me.upgrade()?;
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
        let handler = core.acquire_handler();
        Some((core, budget, handler))
    }

    /// Releases an account room member's socket slot and source share.
    pub(crate) fn unreserve_account_room(&self, ip: &str) {
        let mut st = self.lock();
        st.total = st.total.saturating_sub(1);
        if let Some(n) = st.per_ip.get_mut(ip) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                st.per_ip.remove(ip);
            }
        }
        st.shares.release(ip);
    }

    /// Closes an unauthenticated uplink 4429 unless it authenticated meanwhile (`evict`).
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

    /// A socket's handler ended: give back its caps, its share, its owner-lineage entry and its room (`release`).
    fn release(&self, k: &Sock) {
        let removed_room = {
            let mut st = self.lock();
            unreserve_locked(&mut st, k);
            st.socks.remove(&k.id);
            if !k.jwt.owner_account_id.is_empty()
                && let Some(set) = st.owner_account_socks.get_mut(&k.jwt.owner_account_id)
            {
                set.remove(&k.id);
                if set.is_empty() {
                    st.owner_account_socks.remove(&k.jwt.owner_account_id);
                }
            }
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
                st.rooms_by_id.remove(&room.room_id);
                Some(Arc::clone(room))
            } else {
                None
            }
        };
        if let Some(rm) = removed_room {
            rm.release_billing();
        }
    }

    /// `Close`: stop revocation streams, refuse new sockets, mark open sessions going-away, abort every socket and
    /// account room, wait up to `WriteTimeout` for handlers when logging traffic, then flush and stop the traffic log.
    async fn close(self: Arc<Self>) {
        if self.close_started.swap(true, Ordering::AcqRel) {
            return;
        }
        self.env.policy.close();
        let all: Vec<Arc<Sock>> = {
            let mut st = self.lock();
            st.closing = true;
            st.socks.values().map(|e| Arc::clone(&e.sock)).collect()
        };
        if self.env.traffic_enabled {
            for k in &all {
                if let Some(rm) = k.room.get() {
                    rm.note_going_away(k.id);
                }
            }
        }
        for k in &all {
            k.abort.abort();
        }
        self.account_rooms.close();
        if self.env.traffic_enabled {
            let timeout = self.env.limits.write_timeout;
            let _ = tokio::time::timeout(timeout, async {
                loop {
                    let notified = self.handlers_done.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if self.handlers.load(Ordering::Acquire) == 0 {
                        return;
                    }
                    notified.await;
                }
            })
            .await;
            let core = Arc::clone(&self);
            let _ = tokio::task::spawn_blocking(move || {
                core.env
                    .traffic
                    .stop(timeout, &|| core.collect_all_live_bytes());
            })
            .await;
        }
    }
}

fn has_competing_owner_locked(st: &ServerState, account_id: &str, lineage_id: &str) -> bool {
    if account_id.is_empty() || lineage_id.is_empty() {
        return false;
    }
    let Some(ids) = st.owner_account_socks.get(account_id) else {
        return false;
    };
    ids.iter().any(|id| {
        st.socks
            .get(id)
            .is_some_and(|e| !e.owner_lineage_id.is_empty() && e.owner_lineage_id != lineage_id)
    })
}

fn unreserve_locked(st: &mut ServerState, k: &Sock) {
    st.total = st.total.saturating_sub(1);
    if let Some(n) = st.per_ip.get_mut(&k.ip) {
        *n = n.saturating_sub(1);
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
        let (first, none, _h1) = core
            .reserve(
                node,
                "192.0.2.1",
                Role::Node,
                false,
                true,
                SocketJwt::default(),
                None,
            )
            .unwrap();
        assert!(none.is_none());
        let (room, _, _) = core.join(&first);
        let (_second, victim, _h2) = core
            .reserve(
                node,
                "192.0.2.1",
                Role::Node,
                false,
                true,
                SocketJwt::default(),
                None,
            )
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
    fn all_phase3_lane_settings_are_accepted_by_relay_new() {
        let mut c = Config::default();
        c.tunnel.enable_v2 = true;
        c.policy.revocation_admin_token = Token::new("adm".into());
        c.policy.revocation_stream_token = Token::new("str".into());
        c.policy.trust_proxy_cidrs = vec!["10.0.0.0/8".parse().unwrap()];
        c.accounting.meter = Meter {
            cap: 1 << 20,
            ..Meter::default()
        };
        c.accounting.quota.sessions_per_sec = 5.0;
        let relay = Relay::new(c, Wiring::default()).unwrap();
        assert_eq!(relay.rooms(), 0);
        assert_eq!(relay.sockets(), 0);
    }
}
