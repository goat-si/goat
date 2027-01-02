//! Relay socket lifecycle and [`RelayService`] implementation (`relayserver.go:111-1310`).

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::TcpListener as StdTcpListener;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Instant;

use futures_util::future::BoxFuture;
use goat2_pen_proto::wire;
use hyper::body::Incoming;
use hyper::{Request, Response};
use tokio::net::TcpListener;
use tokio::sync::{Notify, watch};

use super::listen::{CapAdmission, CapListener};
use super::wiring::{CoreMeterState, FnTrafficWriter, LogSinkWriter, match_view};
use crate::accounting::meter::{
    Account, MeterBook, RoomBilling, RoomId, Usage, strip_billing_prefix,
};
use crate::accounting::observe::{EntitlementCounters, ObserveSnapshot};
use crate::accounting::quota::{AccountOf, QuotaBook, QuotaStats};
use crate::accounting::traffic::{Collect, LiveBytes, ObserveSource, Traffic};
use crate::accounting::{Meter, Quota};
use crate::budget::{Budget, Pool, Shares};
use crate::clock::{Clock, SystemClock};
use crate::config::Config;
use crate::contract::Limits;
use crate::error::Error;
use crate::extensions::Grant;
use crate::extensions::account_room::AccountRooms;
use crate::extensions::push::service::PushService;
use crate::hooks::{Hooks, NoHooks, Role};
use crate::policy::admission::SocketJwt;
use crate::policy::core::{Policy, PolicyHandles, StoreFullHook};
use crate::policy::entitlement::Entitlement;
use crate::policy::jwt::JwtVerifier;
use crate::policy::sockets::{EntitlementMatch, SocketMatch};
use crate::policy::verifier::EntitlementVerifier;
use crate::room::{Room, RoomEnv, RoomHost, Sock, SockId};
use crate::serve::server::BuiltWebhookListener;
use crate::serve::{LogSink, TrafficWriter};
use crate::service::{Body, MemoryPressure, Peer, RelayService};
use crate::transport::TransportConfig;
use crate::webhook_ingress::{
    IngressSettings, PenHubUplink, RouteTable, WebhookIngress, WebhookListenerConfig, WebhookRelay,
    WebhookService,
};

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
    /// Fallible byte writer for JSONL traffic records (takes precedence over `traffic_log` when both are set).
    pub traffic_writer: Option<TrafficWriter>,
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
            traffic_writer: None,
        }
    }
}

struct RoomEntry {
    room: Arc<Room>,
    refs: usize,
    account_id: String,
}

pub(super) struct SockEntry {
    pub(super) sock: Arc<Sock>,
    owner_lineage_id: String,
    ent: Option<Arc<Entitlement>>,
}

/// The server's state under its lock (Go's `s.mu`).
#[derive(Default)]
pub(super) struct ServerState {
    /// Once [`RelayService::close`] starts, new sockets are refused.
    pub(super) closing: bool,
    rooms: HashMap<String, RoomEntry>,
    rooms_by_id: HashMap<RoomId, Arc<Room>>,
    pub(super) socks: HashMap<SockId, SockEntry>,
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
    pub(super) env: Arc<RoomEnv>,
    pub(super) transport: TransportConfig,
    pub(super) disable_public_admin: bool,
    webhook_ingress: Option<WebhookListenerConfig>,
    meter_cfg: Meter,
    quota_cfg: Quota,
    pool: Arc<Pool>,
    pub(super) memory: Option<Arc<dyn MemoryPressure>>,
    pub(super) push: Option<Arc<PushService>>,
    pub(super) account_rooms: Arc<AccountRooms>,
    pub(super) observe: Arc<EntitlementCounters>,
    traffic_sink: Mutex<Option<LogSink>>,
    traffic_writer: Mutex<Option<TrafficWriter>>,
    traffic_started: AtomicBool,
    pub(super) close_wait: Mutex<Option<watch::Receiver<bool>>>,
    pub(super) handlers: AtomicUsize,
    pub(super) handlers_done: Notify,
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
        let traffic_enabled = wiring.traffic_writer.is_some() || wiring.traffic_log.is_some();
        let webhooks = match &config.webhook_ingress {
            None => None,
            Some(w) => Some(Arc::new(WebhookRelay {
                table: RouteTable::open(&w.state_file, &w.offline)
                    .map_err(|e| Error::Config(format!("--webhook-state: {e}")))?,
                public_host: w.public_host.clone(),
            })),
        };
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
            webhooks,
        });
        let core = Arc::new_cyclic(|me| Core {
            env,
            transport: config.transport.clone(),
            disable_public_admin: config.serve.disable_public_admin,
            webhook_ingress: config.webhook_ingress,
            meter_cfg: config.accounting.meter,
            quota_cfg: config.accounting.quota,
            pool: Arc::new(Pool::new(&config.budget)),
            memory: wiring.memory_pressure,
            push: wiring.push,
            account_rooms: Arc::new(AccountRooms::new()),
            observe: Arc::new(EntitlementCounters::default()),
            traffic_sink: Mutex::new(wiring.traffic_log),
            traffic_writer: Mutex::new(wiring.traffic_writer),
            traffic_started: AtomicBool::new(false),
            close_wait: Mutex::new(None),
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

    /// The webhook listener's service and connection caps, when one is configured.
    pub fn webhook_listener(&self) -> Result<Option<BuiltWebhookListener>, Error> {
        let (Some(config), Some(relay)) = (&self.core.webhook_ingress, &self.core.env.webhooks)
        else {
            return Ok(None);
        };
        let settings = IngressSettings::with_store_deadline_ms(config.store_deadline_ms)
            .map_err(|e| Error::Config(format!("--webhook-store-deadline-ms: {e}")))?;
        let core = Arc::downgrade(&self.core);
        let uplink = PenHubUplink::new(Arc::new(move |node: &str| core.upgrade()?.room(node)));
        let ingress = WebhookIngress::new(
            relay.table.clone(),
            Arc::new(uplink),
            Arc::clone(&self.core.env.clock),
            settings,
        )
        .with_proxies(self.core.env.policy.config().clone());
        Ok(Some(BuiltWebhookListener {
            service: Arc::new(WebhookService::start(ingress)),
            admission: Arc::new(CapAdmission::new(&config.caps())),
        }))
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

    /// Point-in-time load and readiness snapshot (Issue #7114). Snapshots state counters under
    /// `Core::lock`, drops the lock, then reads atomic pool ceilings and cgroup memory pressure
    /// without ever holding the mutex across filesystem I/O.
    pub fn readiness(&self) -> crate::readiness::RelayReadiness {
        let (closing, sockets, rooms) = {
            let st = self.core.lock();
            (st.closing, st.total, st.rooms.len())
        };
        let memory_tight = self.core.memory.as_ref().is_some_and(|m| m.tight());
        crate::readiness::RelayReadiness::evaluate(crate::readiness::RelayReadinessInput {
            closing,
            memory_tight,
            sockets,
            max_sockets: self.core.transport.max_sockets(),
            rooms,
            queued_bytes: self.core.pool.queued(),
            max_queued_bytes: self.core.pool.max_queued(),
            reading_bytes: self.core.pool.reading(),
            max_reading_bytes: self.core.pool.max_reading(),
        })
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

    fn serve_admin(
        &self,
        req: Request<Incoming>,
        peer: Peer,
    ) -> BoxFuture<'static, Response<Body>> {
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

    pub(super) fn lock(&self) -> MutexGuard<'_, ServerState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn hooks(&self) -> &dyn Hooks {
        &*self.env.hooks
    }

    fn room(&self, node_id: &str) -> Option<Arc<Room>> {
        self.lock().rooms.get(node_id).map(|e| Arc::clone(&e.room))
    }

    /// Active publisher's bound route token digest for `node_id`, if any (strict lock order: releases `s.mu`
    /// before locking the room).
    pub(super) fn active_route_token_hash(&self, node_id: &str) -> Option<[u8; 32]> {
        self.room(node_id)?.active_route_token_hash()
    }

    fn acquire_handler(self: &Arc<Self>) -> HandlerGuard {
        self.handlers.fetch_add(1, Ordering::AcqRel);
        HandlerGuard {
            core: Arc::clone(self),
        }
    }

    pub(super) fn count_entitlement(&self, role: Role, admitted: bool) {
        self.observe.count(role, admitted);
        self.ensure_traffic_started();
    }

    fn ensure_traffic_started(&self) {
        if !self.env.traffic_enabled || self.traffic_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let writer: Box<dyn Write + Send> = if let Some(w) = self
            .traffic_writer
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            Box::new(FnTrafficWriter::new(w))
        } else if let Some(sink) = self
            .traffic_sink
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            Box::new(LogSinkWriter::new(sink))
        } else {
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
        self.env.traffic.start(writer, observe, Some(collect));
    }

    pub(super) fn collect_all_live_bytes(&self) -> Vec<LiveBytes> {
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
            rm.over_cap_for_account(acct);
        }
    }

    /// Snapshot under `s.mu`, then close clients and tunnels before uplinks. Stamp unpublished sockets once
    /// under that lock so admission sees the first kick and later scans cannot count it twice.
    pub(crate) fn kick_matching_sockets(&self, code: u16, matches: &SocketMatch<'_>) -> usize {
        let (clients, uplinks, pending_kicked) = {
            let st = self.lock();
            let mut clients = Vec::new();
            let mut uplinks = Vec::new();
            let mut pending_kicked = 0usize;
            for entry in st.socks.values() {
                if entry.sock.pending_kick.load(Ordering::SeqCst) != 0 {
                    continue;
                }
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
                } else if entry
                    .sock
                    .pending_kick
                    .compare_exchange(0, code, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    pending_kicked += 1;
                }
            }
            (clients, uplinks, pending_kicked)
        };
        let mut kicked = pending_kicked;
        for (id, rm) in clients.into_iter().chain(uplinks) {
            if rm.kick_socket(id, code) {
                kicked += 1;
            }
        }
        kicked
    }

    /// Recheck matches under the room lock before kicking account rooms. Stamp unpublished sockets once with
    /// 4403 under `s.mu` to avoid double counting.
    pub(crate) fn kick_matching_entitlements(&self, matches: &EntitlementMatch<'_>) -> usize {
        let (clients, uplinks, pending_kicked) = {
            let st = self.lock();
            let mut clients = Vec::new();
            let mut uplinks = Vec::new();
            let mut pending_kicked = 0usize;
            for entry in st.socks.values() {
                if entry.sock.pending_kick.load(Ordering::SeqCst) != 0 {
                    continue;
                }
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
                } else if entry
                    .sock
                    .pending_kick
                    .compare_exchange(
                        0,
                        wire::close_code::RELAY_AUTH,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_ok()
                {
                    pending_kicked += 1;
                }
            }
            (clients, uplinks, pending_kicked)
        };
        let mut kicked = pending_kicked;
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

    /// Registers `k` and counts it in its node's room, made if need be (`ServeHTTP` after `Accept`).
    pub(super) fn join(&self, k: &Arc<Sock>) -> (Arc<Room>, bool, bool) {
        let mut st = self.lock();
        let competing =
            has_competing_owner_locked(&st, &k.jwt.owner_account_id, &k.jwt.owner_lineage_id);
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

    /// Publish under the server lock and report racing eviction or revocation. Keep `pending_kick` set so scans
    /// skip this socket until `close_joined`.
    pub(super) fn publish_room(&self, k: &Arc<Sock>, room: &Arc<Room>) -> (bool, Option<u16>) {
        let _st = self.lock();
        let _ = k.room.set(Arc::clone(room));
        let evicted = k.evicted.load(Ordering::SeqCst);
        let kick = k.pending_kick.load(Ordering::SeqCst);
        (evicted, (kick != 0).then_some(kick))
    }

    /// Counts a socket against the caps before it is accepted (`reserve`).
    #[allow(
        clippy::too_many_arguments,
        reason = "reserves socket caps, unauth eviction and upgrade auth state atomically"
    )]
    pub(super) fn reserve(
        self: &Arc<Self>,
        node_id: &str,
        ip: &str,
        role: Role,
        control: bool,
        uplink: bool,
        jwt: SocketJwt,
        ent: Option<Arc<Entitlement>>,
        route_token_hash: Option<[u8; 32]>,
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
            route_token_hash,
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
    pub(super) fn evict(&self, v: &Sock) {
        if let Some(room) = v.room.get() {
            room.evict(v);
        }
    }

    /// Gives back what [`Core::reserve`] counted (`unreserve`).
    pub(super) fn unreserve(&self, k: &Sock) {
        let mut st = self.lock();
        unreserve_locked(&mut st, k);
    }

    /// A socket's handler ended: give back its caps, its share, its owner-lineage entry and its room (`release`).
    pub(super) fn release(&self, k: &Sock) {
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

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
