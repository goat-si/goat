//! A node's room: its uplink, client sessions and v2 tunnels (Go's `room` and the room-guarded half of `sock`,
//! `relayserver.go:1312-2180`). Every operation runs under the room's lock and never waits: writes go to each socket's
//! [`OutQueue`], timers re-take the lock when they fire, and the server lock is only ever taken inside a room lock,
//! never the reverse.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime};

use goat2_pen_proto::identity::valid_x25519_public;
use goat2_pen_proto::{challenge, renewal, wire};
use tokio::task::JoinHandle;

use super::RoomConfig;
use super::sock::{Sock, SockId};
use super::tunnel_host::RoomTunnelCtx;
use crate::accounting::{
    Account, LiveBytes, MeterBook, QuotaBook, RoomBilling, RoomId, SessionTally, Traffic,
};
use crate::budget::{ITEM_OVERHEAD, OutQueue, SESSION_FRAME_COST, alloc_size};
use crate::clock::Clock;
use crate::contract::{
    ANSWER_LEN, CHALLENGE_LEN, CLOSE_POLICY_VIOLATION, CODE_TOO_BIG, CODE_UNSUPPORTED,
    FIRST_MESSAGE_MAX, LIGHT_SESSION, Limits, MESSAGE_MAX, RELAY_HEADROOM, SOCKET_WINDOW,
};
use crate::hooks::{Hooks, ReadKind, Role};
use crate::policy::admission::RenewalState;
use crate::policy::sockets::EntitlementMatch;
use crate::policy::{Entitlement, GoTime, Policy};
use crate::transport::noise_session_kind;
use crate::tunnel::{self, EndedBy, GOING_AWAY, Tunnel, TunnelConfig};

use wire::close_code::{CAPS, OFFLINE, RELAY_AUTH, RELAY_PROTOCOL, REPLACED, TIMEOUT};

/// Wire bytes of a session's CLOSE frame toward the uplink (`closeFrameWire`).
pub const CLOSE_FRAME_WIRE: u64 = (wire::HEADER_LEN + 2) as u64;
/// Wire bytes of a session's OPEN and CLOSE frames together (`sessionFrameWire`).
pub const SESSION_FRAME_WIRE: u64 = wire::HEADER_LEN as u64 + CLOSE_FRAME_WIRE;

/// What every room of a relay shares: its timeouts, caps, observers, policy and accounting books.
pub struct RoomEnv {
    pub(crate) limits: Limits,
    pub(crate) caps: RoomConfig,
    pub(crate) tunnel: TunnelConfig,
    pub(crate) hooks: Arc<dyn Hooks>,
    pub(crate) policy: Arc<Policy>,
    pub(crate) meter: Arc<MeterBook>,
    pub(crate) quota: Arc<QuotaBook>,
    pub(crate) traffic: Arc<Traffic>,
    pub(crate) traffic_enabled: bool,
    pub(crate) traffic_nodes: BTreeSet<String>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) custom_clock: bool,
    pub(crate) boot_mono: Instant,
    pub(crate) boot_wall: SystemTime,
}

impl RoomEnv {
    /// Monotonic reading for tunnel token buckets, tracking an injected wall clock when tests provide one.
    pub(crate) fn mono_now(&self) -> Instant {
        if !self.custom_clock {
            return Instant::now();
        }
        match self.clock.now().duration_since(self.boot_wall) {
            Ok(d) => self.boot_mono + d,
            Err(_) => self.boot_mono,
        }
    }
}

/// What a room asks of its server: server-lock updates (taken inside the room lock, never the reverse) and
/// post-unlock sibling-room over-cap notifications.
pub trait RoomHost: Send + Sync {
    /// Stops counting `k` as unauthenticated and binds the room's meter and quota accounts under `s.mu`.
    fn on_uplink_authed(&self, k: &Sock, billing: &mut RoomBilling, ent: Option<&Entitlement>);
    /// Under `s.mu`, checks whether `ent` was revoked concurrently; if not, stores it on the server's socket record
    /// and rebinds the room's quota bucket, returning the shared entitlement.
    fn swap_uplink_entitlement(
        &self,
        k: &Sock,
        billing: &mut RoomBilling,
        ent: Entitlement,
    ) -> Option<Arc<Entitlement>>;
    /// Lazily starts the traffic log writer and summary timer once when configured.
    fn start_traffic(&self);
    /// Allocates a unique [`SockId`] for a logical tunnel stream.
    fn next_stream_id(&self) -> SockId;
    /// Closes metered sessions on sibling rooms sharing `acct` (`overCapSiblings`). Caller MUST NOT hold any room lock.
    fn over_cap_siblings(&self, acct: &Arc<Account>, exclude: RoomId);
}

/// The uplink window or queue share of a session whose own unacknowledged or queued bytes pass
/// [`LIGHT_SESSION`], given the other sessions in the room; never below [`LIGHT_SESSION`] (`heavyFairShare`).
pub fn heavy_fair_share(others: usize) -> usize {
    let others = others.max(1);
    if others >= (SOCKET_WINDOW - LIGHT_SESSION) / LIGHT_SESSION {
        return LIGHT_SESSION;
    }
    SOCKET_WINDOW - LIGHT_SESSION * others
}

/// A code a close frame may carry: 1000 or 3000-4999, else 1000 (`sendable`).
pub fn sendable(code: u16) -> u16 {
    if code == 1000 || (3000..=4999).contains(&code) {
        code
    } else {
        1000
    }
}

/// The room-guarded state of one socket (Go's `sock` fields below its lock line).
pub struct Member {
    pub(crate) sock: Arc<Sock>,
    pub(crate) out: Arc<OutQueue>,
    /// Bytes sent to this socket and the peer's cumulative ACK of them.
    pub(super) sent: u64,
    pub(super) acked: u64,
    pub(super) closed: bool,
    pub(super) deadline: Option<JoinHandle<()>>,
    pub(super) idle: Option<JoinHandle<()>>,
    pub(super) ent_expiry: Option<JoinHandle<()>>,
    pub(super) jwt_expiry: Option<JoinHandle<()>>,
    pub(super) ent_gen: u64,
    pub(super) renewal: RenewalState,
    // Uplink / auth.
    pub(super) origin: String,
    pub(super) challenge: Option<[u8; CHALLENGE_LEN]>,
    pub(super) ent: Option<Arc<Entitlement>>,
    /// The wire bytes of the CLOSE frames reserved on this uplink.
    pub(super) close_wire: u64,
    // Tunnel.
    pub(super) parent_tunnel: Option<SockId>,
    pub(super) client_sid: u32,
    pub(super) tunnel: Option<Tunnel<SockId>>,
    // Client.
    pub(super) sid: u32,
    pub(super) order: u64,
    pub(super) pending: bool,
    pub(super) in_pending: bool,
    pub(super) in_active: bool,
    pub(super) in_metered: bool,
    /// The messages the client sent before the node answered.
    pub(super) pending_sent: usize,
    /// Set on the first binary message, the Noise IK frame when it is long enough.
    pub(super) saw_client_binary: bool,
    /// The uplink whose queue holds this client's CLOSE reservation, until it is sent or given back.
    pub(super) held: Option<SockId>,
    pub(super) up_end: u64,
    pub(super) up_unacked: u64,
    // Traffic & metering.
    pub(super) tally: Option<Arc<SessionTally>>,
    pub(super) tally_q: Option<Arc<OutQueue>>,
    pub(super) tunnel_tally_q: Option<Arc<OutQueue>>,
    pub(super) answered: bool,
    pub(super) admitted: GoTime,
    pub(super) ended_at: GoTime,
    pub(super) ended_by: String,
    pub(super) end_code: u16,
    pub(super) control_over: bool,
}

impl Member {
    pub(crate) fn new(sock: Arc<Sock>, out: Arc<OutQueue>) -> Self {
        let ent = sock.initial_ent.clone();
        Member {
            sock,
            out,
            sent: 0,
            acked: 0,
            closed: false,
            deadline: None,
            idle: None,
            ent_expiry: None,
            jwt_expiry: None,
            ent_gen: 0,
            renewal: RenewalState::default(),
            origin: String::new(),
            challenge: None,
            ent,
            close_wire: 0,
            parent_tunnel: None,
            client_sid: 0,
            tunnel: None,
            sid: 0,
            order: 0,
            pending: false,
            in_pending: false,
            in_active: false,
            in_metered: false,
            pending_sent: 0,
            saw_client_binary: false,
            held: None,
            up_end: 0,
            up_unacked: 0,
            tally: None,
            tally_q: None,
            tunnel_tally_q: None,
            answered: false,
            admitted: GoTime::ZERO,
            ended_at: GoTime::ZERO,
            ended_by: String::new(),
            end_code: 0,
            control_over: false,
        }
    }

    pub(super) fn stop_timers(&mut self) {
        for t in [
            self.deadline.take(),
            self.idle.take(),
            self.ent_expiry.take(),
            self.jwt_expiry.take(),
        ]
        .into_iter()
        .flatten()
        {
            t.abort();
        }
    }
}

/// A room's state, under its lock.
pub struct RoomState {
    pub(super) members: HashMap<SockId, Member>,
    pub(super) uplink: Option<SockId>,
    /// Open client sessions by session id, pending and active (plain clients and logical tunnel streams).
    pub(super) clients: HashMap<u32, SockId>,
    /// The pending ones (`pendingClients`), at most the pending cap, so pending eviction never scans active ones.
    pub(super) pending: HashMap<u32, SockId>,
    /// The metered ones (`meteredClients`), so over-cap kicks never scan control sessions.
    pub(super) metered: HashMap<u32, SockId>,
    /// Open `/v2/tunnel` sockets in this room.
    pub(super) tunnels: HashSet<SockId>,
    pub(super) active_count: usize,
    /// The last session id handed out.
    pub(super) sid: u32,
    pub(super) order: u64,
    pub(super) billing: RoomBilling,
    pub(super) pending_over_cap: Option<Arc<Account>>,
    /// Retired logical tunnel streams queued for removal right before releasing the room lock.
    pub(super) dead_streams: Vec<SockId>,
    pub(super) local_id_seq: u64,
    pub(super) fallback_tunnel: Tunnel<SockId>,
}

impl Default for RoomState {
    fn default() -> Self {
        Self::with_billing(RoomBilling::new(0, ""))
    }
}

impl RoomState {
    pub(crate) fn with_billing(billing: RoomBilling) -> Self {
        RoomState {
            members: HashMap::new(),
            uplink: None,
            clients: HashMap::new(),
            pending: HashMap::new(),
            metered: HashMap::new(),
            tunnels: HashSet::new(),
            active_count: 0,
            sid: 0,
            order: 0,
            billing,
            pending_over_cap: None,
            dead_streams: Vec::new(),
            local_id_seq: 1 << 60,
            fallback_tunnel: Tunnel::new(),
        }
    }

    pub(super) fn next_local_id(&mut self) -> SockId {
        self.local_id_seq += 1;
        self.local_id_seq
    }

    /// Removes retired logical tunnel stream entries from `members` once the current room-lock operation finishes.
    pub(super) fn reap_dead_streams(&mut self) {
        for id in self.dead_streams.drain(..) {
            if let Some(mut m) = self.members.remove(&id) {
                m.stop_timers();
            }
        }
    }

    /// The current uplink's socket id.
    pub fn uplink(&self) -> Option<SockId> {
        self.uplink
    }

    /// Whether the socket has been closed (or never joined).
    pub fn closed(&self, id: SockId) -> bool {
        self.members.get(&id).is_none_or(|m| m.closed)
    }

    /// The socket's session id (0 for an uplink, a tunnel, or a client the room has not admitted).
    pub fn sid(&self, id: SockId) -> u32 {
        self.members.get(&id).map_or(0, |m| m.sid)
    }

    /// Open client sessions.
    pub fn sessions(&self) -> usize {
        self.clients.len()
    }

    /// The next session id that is not 0 and not live in this room; past `u32::MAX` it wraps to 1 (`nextSid`).
    pub fn next_sid(&mut self) -> u32 {
        loop {
            self.sid = self.sid.wrapping_add(1);
            if self.sid == 0 {
                continue;
            }
            if !self.clients.contains_key(&self.sid) {
                return self.sid;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn set_last_sid(&mut self, sid: u32) {
        self.sid = sid;
    }

    /// Takes a pending session out of the indices; the caller makes it active (`promoteClient`).
    pub(super) fn promote(&mut self, c: SockId) {
        let Some(m) = self.members.get_mut(&c) else {
            return;
        };
        if m.in_pending {
            self.pending.remove(&m.sid);
            m.in_pending = false;
        }
        m.pending = false;
        m.answered = true;
        if !m.in_active {
            self.active_count += 1;
            m.in_active = true;
        }
        if let Some(t) = m.deadline.take() {
            t.abort();
        }
    }

    /// Takes a client session out of every index (`removeClient`).
    pub(super) fn remove_client(&mut self, c: SockId) {
        let Some(m) = self.members.get_mut(&c) else {
            return;
        };
        if self.clients.get(&m.sid) == Some(&c) {
            self.clients.remove(&m.sid);
        }
        if m.in_pending {
            self.pending.remove(&m.sid);
            m.in_pending = false;
        }
        if m.in_active {
            self.active_count -= 1;
            m.in_active = false;
        }
        if m.in_metered {
            self.metered.remove(&m.sid);
            m.in_metered = false;
        }
    }

    /// Adds a newly admitted pending session (`addPending`).
    pub(super) fn add_pending(&mut self, c: SockId) {
        let Some(m) = self.members.get_mut(&c) else {
            return;
        };
        m.pending = true;
        m.in_pending = true;
        self.clients.insert(m.sid, c);
        self.pending.insert(m.sid, c);
        if !m.sock.control {
            self.metered.insert(m.sid, c);
            m.in_metered = true;
        }
    }
}

/// One node's room.
pub struct Room {
    pub(crate) room_id: RoomId,
    pub(crate) node_id: String,
    pub(super) env: Arc<RoomEnv>,
    pub(super) host: Weak<dyn RoomHost>,
    state: Mutex<RoomState>,
}

impl std::fmt::Debug for Room {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Room")
            .field("room_id", &self.room_id)
            .field("node_id", &self.node_id)
            .finish_non_exhaustive()
    }
}

impl Room {
    pub(crate) fn new(
        room_id: RoomId,
        node_id: String,
        billing: RoomBilling,
        env: Arc<RoomEnv>,
        host: Weak<dyn RoomHost>,
    ) -> Self {
        Room {
            room_id,
            node_id,
            env,
            host,
            state: Mutex::new(RoomState::with_billing(billing)),
        }
    }

    /// The room's lock.
    pub fn lock(&self) -> MutexGuard<'_, RoomState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn hooks(&self) -> &dyn Hooks {
        &*self.env.hooks
    }

    /// Adds a socket that joined the room.
    pub(crate) fn join(&self, sock: Arc<Sock>, out: Arc<OutQueue>) {
        let id = sock.id;
        self.lock().members.insert(id, Member::new(sock, out));
    }

    /// Forgets a socket whose handler has ended, returning its `Member` so the caller can finish a plain client's
    /// traffic tally after `Core::release`.
    pub(crate) fn leave(&self, id: SockId) -> Option<Member> {
        let mut st = self.lock();
        let removed = st.members.remove(&id).map(|mut m| {
            m.stop_timers();
            m
        });
        st.reap_dead_streams();
        removed
    }

    /// Runs `f` under the room's lock after `d`, unless the timer is stopped first (Go's `time.AfterFunc`).
    pub(super) fn after(
        self: &Arc<Self>,
        d: Duration,
        f: impl FnOnce(&Arc<Room>, &mut RoomState) + Send + 'static,
    ) -> JoinHandle<()> {
        let room = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(d).await;
            if let Some(rm) = room.upgrade() {
                let over = {
                    let mut st = rm.lock();
                    f(&rm, &mut st);
                    st.reap_dead_streams();
                    st.pending_over_cap.take()
                };
                if let Some(acct) = over
                    && let Some(host) = rm.host.upgrade()
                {
                    host.over_cap_siblings(&acct, rm.room_id);
                }
            }
        })
    }

    /// Closes `k` after the idle timeout unless a ping resets it first (`armIdle`).
    pub(super) fn arm_idle(self: &Arc<Self>, st: &mut RoomState, k: SockId) {
        let t = self.after(self.env.limits.idle_timeout, move |rm, st| {
            if !st.closed(k) {
                rm.fail(st, k, TIMEOUT);
            }
        });
        if let Some(m) = st.members.get_mut(&k) {
            if let Some(old) = m.idle.replace(t) {
                old.abort();
            }
        } else {
            t.abort();
        }
    }

    /// Sends an uplink its challenge and arms its auth, idle and JWT expiry timers (`acceptUplink`).
    pub(crate) fn accept_uplink(self: &Arc<Self>, k: SockId, origin: String) {
        let challenge: [u8; CHALLENGE_LEN] = rand::random();
        let mut st = self.lock();
        let Some(m) = st.members.get_mut(&k) else {
            return;
        };
        if m.closed {
            return;
        }
        m.origin = origin;
        m.challenge = Some(challenge);
        m.sent = CHALLENGE_LEN as u64;
        m.out.binary(&challenge);
        let t = self.after(self.env.limits.auth_timeout, move |rm, st| {
            let unanswered = st
                .members
                .get(&k)
                .is_some_and(|m| !m.closed && !m.sock.is_authed());
            if unanswered {
                rm.fail(st, k, RELAY_AUTH);
            }
        });
        if let Some(m) = st.members.get_mut(&k) {
            m.deadline = Some(t);
        }
        self.arm_idle(&mut st, k);
        self.arm_jwt_expiry(&mut st, k);
    }

    /// Admits a `/v2/tunnel` socket into this room (`acceptTunnel`).
    pub(crate) fn accept_tunnel(self: &Arc<Self>, k: SockId) -> bool {
        let mut st = self.lock();
        let ok = {
            let mut ctx = RoomTunnelCtx {
                room: self,
                st: &mut st,
            };
            tunnel::accept(&mut ctx, k)
        };
        st.reap_dead_streams();
        ok
    }

    /// Opens a session for client `k`, or closes it at once (`acceptClient`).
    pub(crate) fn accept_client(self: &Arc<Self>, k: SockId) -> bool {
        let mut st = self.lock();
        let st = &mut *st;
        let Some(m) = st.members.get_mut(&k) else {
            return false;
        };
        if m.closed {
            return false;
        }
        let Some(up) = st.uplink else {
            m.closed = true;
            self.hooks().on_end(Role::Client, OFFLINE);
            m.out.close(OFFLINE);
            return false;
        };
        if !self.check_client_account(st, k) {
            return false;
        }
        if let Some(rem) = self.entitlement_remaining(st, k)
            && rem <= 0
        {
            if let Some(m) = st.members.get_mut(&k) {
                m.closed = true;
                self.hooks().on_end(Role::Client, RELAY_AUTH);
                m.out.close(RELAY_AUTH);
            }
            return false;
        }
        let control = st.members.get(&k).is_some_and(|m| m.sock.control);
        if let Err(code) = self.admit(st, control) {
            if let Some(m) = st.members.get_mut(&k) {
                m.closed = true;
                self.hooks().on_end(Role::Client, code);
                m.out.close(code);
            }
            return false;
        }
        let Some(u) = st.members.get(&up) else {
            return false;
        };
        let fits = u.sent.saturating_sub(u.acked) + u.close_wire + SESSION_FRAME_WIRE
            <= (SOCKET_WINDOW + RELAY_HEADROOM) as u64
            && u.out.reserve(2 * SESSION_FRAME_COST);
        if !fits {
            if let Some(m) = st.members.get_mut(&k) {
                m.closed = true;
                self.hooks().on_end(Role::Client, CAPS);
                m.out.close(CAPS);
            }
            return false;
        }
        if let Some(u) = st.members.get_mut(&up) {
            u.close_wire += CLOSE_FRAME_WIRE;
        }
        let sid = st.next_sid();
        st.order += 1;
        let order = st.order;
        let admitted = self.env.policy.now();
        let ip = match st.members.get_mut(&k) {
            Some(m) => {
                m.held = Some(up);
                m.sid = sid;
                m.order = order;
                m.admitted = admitted;
                m.sock.ip.clone()
            }
            None => return false,
        };
        self.track_client_session(st, k, up, sid);
        self.make_pending_room_for(st, &ip, None);
        st.add_pending(k);
        let t = self.after(self.env.limits.pending_timeout, move |rm, st| {
            let unanswered = st.members.get(&k).is_some_and(|m| !m.closed && m.pending);
            if unanswered {
                rm.end_session(st, k, TIMEOUT);
            }
        });
        if let Some(m) = st.members.get_mut(&k) {
            m.deadline = Some(t);
        }
        self.arm_idle(st, k);
        self.arm_jwt_expiry(st, k);
        let open = wire::MuxFrame::open(sid).encode();
        if let Some(u) = st.members.get_mut(&up) {
            u.out.push_reserved(&open, SESSION_FRAME_COST);
            u.sent += open.len() as u64;
        }
        let ok = self.arm_entitlement_expiry(st, k);
        st.reap_dead_streams();
        ok
    }

    /// Past the pending cap, the oldest pending session of the source holding the most ends 4429 (`makePendingRoomFor`).
    /// Returns how many evicted pending streams belonged to `caller_tunnel`.
    pub(super) fn make_pending_room_for(
        self: &Arc<Self>,
        st: &mut RoomState,
        ip: &str,
        caller_tunnel: Option<SockId>,
    ) -> usize {
        let mut evicted_own = 0;
        let cap = self.env.caps.max_pending_per_node();
        while st.pending.len() >= cap {
            let mut by_source: HashMap<&str, Vec<(u64, SockId)>> = HashMap::new();
            for id in st.pending.values() {
                if let Some(m) = st.members.get(id) {
                    by_source
                        .entry(&m.sock.ip)
                        .or_default()
                        .push((m.order, *id));
                }
            }
            let mut victims: &[(u64, SockId)] = by_source.get(ip).map_or(&[], Vec::as_slice);
            for list in by_source.values() {
                if list.len() > victims.len() {
                    victims = list;
                }
            }
            let Some(&(_, oldest)) = victims.iter().min_by_key(|(order, _)| *order) else {
                break;
            };
            if caller_tunnel.is_some()
                && st
                    .members
                    .get(&oldest)
                    .is_some_and(|m| m.parent_tunnel == caller_tunnel)
            {
                evicted_own += 1;
            }
            self.end_session(st, oldest, CAPS);
        }
        evicted_own
    }

    /// One message socket `k` sent, passed to the room; true when the socket is done (`handle`).
    pub(crate) fn handle(
        self: &Arc<Self>,
        k: &Sock,
        text: bool,
        data: &[u8],
        len: usize,
        pre_auth: bool,
    ) -> bool {
        self.hooks().on_message(&self.node_id, k.role, text);
        let (done, over_acct) = {
            let mut st = self.lock();
            let st = &mut *st;
            self.report_read(st, k, text, data, len);
            let done = if st.closed(k.id) {
                true
            } else if pre_auth && len > ANSWER_LEN {
                self.fail(st, k.id, RELAY_AUTH);
                true
            } else if len > MESSAGE_MAX {
                self.fail(st, k.id, CODE_TOO_BIG);
                true
            } else {
                if text {
                    self.on_text(st, k.id, data);
                } else if k.role == Role::Client {
                    self.on_client_data(st, k.id, data);
                } else if k.role == Role::Tunnel {
                    let mut ctx = RoomTunnelCtx { room: self, st };
                    tunnel::on_frame(&mut ctx, k.id, data);
                } else if !k.is_authed() {
                    self.authenticate(st, k.id, data);
                } else {
                    self.on_uplink_frame(st, k.id, data);
                }
                false
            };
            st.reap_dead_streams();
            (done, st.pending_over_cap.take())
        };
        if let Some(acct) = over_acct
            && let Some(host) = self.host.upgrade()
        {
            host.over_cap_siblings(&acct, self.room_id);
        }
        done
    }

    /// Tells [`Hooks::on_read`] about one message (`reportRead`), under the room's lock.
    fn report_read(&self, st: &RoomState, k: &Sock, text: bool, data: &[u8], len: usize) {
        if k.role == Role::Client {
            let kind = if text { ReadKind::Text } else { ReadKind::Data };
            self.hooks()
                .on_read(&self.node_id, Role::Client, text, len, st.sid(k.id), kind);
            return;
        }
        let (sid, kind) = if text {
            (0, ReadKind::Text)
        } else if k.role == Role::Node && !k.is_authed() {
            (0, ReadKind::Auth)
        } else if data.len() < wire::HEADER_LEN {
            (0, ReadKind::Frame(None))
        } else {
            let sid = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
            let kind = match data[0] {
                wire::FRAME_OPEN => ReadKind::Open,
                wire::FRAME_DATA => ReadKind::Data,
                wire::FRAME_CLOSE => ReadKind::Close,
                t => ReadKind::Frame(Some(t)),
            };
            (sid, kind)
        };
        self.hooks()
            .on_read(&self.node_id, k.role, text, len, sid, kind);
    }

    /// An uplink's challenge answer (`authenticate`).
    fn authenticate(self: &Arc<Self>, st: &mut RoomState, k: SockId, answer: &[u8]) {
        let ok = st.members.get(&k).is_some_and(|m| {
            m.challenge
                .is_some_and(|c| challenge::verify(answer, &m.origin, &self.node_id, &c))
        });
        if !ok {
            self.fail(st, k, RELAY_AUTH);
            return;
        }
        let revoked = st
            .members
            .get(&k)
            .and_then(|m| m.ent.as_ref())
            .is_some_and(|e| self.env.policy.renewal_revoked(e));
        if revoked {
            self.fail(st, k, RELAY_AUTH);
            return;
        }
        if !self.arm_entitlement_expiry(st, k) {
            return;
        }
        if let Some(old) = st.uplink {
            self.drop_uplink(st, old, REPLACED);
        }
        let (sock, ent, jwt_exp) = {
            let Some(m) = st.members.get_mut(&k) else {
                return;
            };
            m.sock
                .authed
                .store(true, std::sync::atomic::Ordering::SeqCst);
            m.challenge = None;
            if let Some(t) = m.deadline.take() {
                t.abort();
            }
            (
                Arc::clone(&m.sock),
                m.ent.clone(),
                m.sock.jwt.expires_at,
            )
        };
        if let Some(host) = self.host.upgrade() {
            host.on_uplink_authed(&sock, &mut st.billing, ent.as_deref());
        }
        st.uplink = Some(k);
        self.hooks().on_uplink(&self.node_id);
        if self.env.policy.auth_refresh_offered(ent.is_some(), jwt_exp)
            && let Some(m) = st.members.get(&k)
        {
            m.out.text(renewal::CAP);
        }
    }

    /// A text message: `ping` gets `pong` and resets the idle timer, `auth:<seq>:<tok>` renews an uplink's
    /// entitlement, `a:<n>` is a cumulative ACK, anything else closes 1003 (`onText`).
    fn on_text(self: &Arc<Self>, st: &mut RoomState, k: SockId, text: &[u8]) {
        if text == b"ping" {
            self.arm_idle(st, k);
            if let Some(m) = st.members.get(&k) {
                m.out.text("pong");
            }
            return;
        }
        let offer_refresh = text.starts_with(renewal::PREFIX.as_bytes())
            && st.members.get(&k).is_some_and(|m| {
                m.sock.role == Role::Node
                    && m.sock.is_authed()
                    && self
                        .env
                        .policy
                        .auth_refresh_offered(m.ent.is_some(), m.sock.jwt.expires_at)
            });
        if offer_refresh {
            let s = String::from_utf8_lossy(text);
            self.renew_uplink_auth(st, k, &s);
            return;
        }
        if !text.starts_with(b"a:") {
            self.fail(st, k, CODE_UNSUPPORTED);
            return;
        }
        let n = std::str::from_utf8(text).ok().and_then(wire::parse_ack);
        let accepted = match (n, st.members.get_mut(&k)) {
            (_, None) => return,
            (Some(n), Some(m)) if n >= m.acked && n <= m.sent => {
                m.acked = n;
                if m.sock.role == Role::Node {
                    self.hooks().on_ack(&self.node_id, n);
                }
                true
            }
            _ => false,
        };
        if !accepted {
            self.hooks().on_bad_ack();
            self.fail(st, k, RELAY_PROTOCOL);
        }
    }

    /// A frame from the uplink (`onUplinkFrame`).
    fn on_uplink_frame(self: &Arc<Self>, st: &mut RoomState, k: SockId, b: &[u8]) {
        if b.len() < wire::HEADER_LEN {
            self.drop_uplink(st, k, RELAY_PROTOCOL);
            return;
        }
        let sid = u32::from_le_bytes([b[1], b[2], b[3], b[4]]);
        let payload = &b[wire::HEADER_LEN..];
        match b[0] {
            wire::FRAME_DATA => {
                if let Some(&c) = st.clients.get(&sid) {
                    self.to_client(st, c, payload);
                }
            }
            wire::FRAME_CLOSE if payload.len() == 2 => {
                let code = u16::from_le_bytes([payload[0], payload[1]]);
                let Some(&c) = st.clients.get(&sid) else {
                    return;
                };
                self.close_as(st, c, sendable(code), EndedBy::Node);
                let held_here = st.members.get(&c).is_some_and(|m| m.held == Some(k));
                if held_here {
                    if let Some(m) = st.members.get_mut(&c) {
                        m.held = None;
                    }
                    if let Some(u) = st.members.get_mut(&k) {
                        u.out.unreserve(SESSION_FRAME_COST);
                        u.close_wire -= CLOSE_FRAME_WIRE;
                    }
                }
            }
            _ => self.drop_uplink(st, k, RELAY_PROTOCOL),
        }
    }

    /// The node's data for session `c` (`toClient`).
    fn to_client(self: &Arc<Self>, st: &mut RoomState, c: SockId, payload: &[u8]) {
        let pending = st.members.get(&c).is_some_and(|m| m.pending);
        if pending {
            if st.active_count >= self.env.caps.max_active_per_node() {
                self.end_session(st, c, CAPS);
                return;
            }
            if !self.allow_quota_session(st) {
                self.quota_end(st, c);
                return;
            }
            st.promote(c);
        }
        if !self.allow_quota_frame(st, payload.len()) {
            self.quota_end(st, c);
            return;
        }
        if let Some((t, client_sid)) = st
            .members
            .get(&c)
            .and_then(|m| m.parent_tunnel.map(|t| (t, m.client_sid)))
        {
            let mut ctx = RoomTunnelCtx { room: self, st };
            tunnel::forward(&mut ctx, t, client_sid, payload);
            return;
        }
        let Some((sent, acked, out)) = st
            .members
            .get(&c)
            .map(|m| (m.sent, m.acked, Arc::clone(&m.out)))
        else {
            return;
        };
        if sent.saturating_sub(acked) + payload.len() as u64 > SOCKET_WINDOW as u64 {
            self.end_session(st, c, TIMEOUT);
            return;
        }
        if !self.may_forward(st, c, payload.len()) {
            return;
        }
        let mut reached = false;
        if !out.offer_with(payload, 0, || {
            reached = self.charge_forwarded(st, c, payload.len(), false);
        }) {
            self.end_session(st, c, TIMEOUT);
            return;
        }
        if let Some(m) = st.members.get_mut(&c) {
            m.sent += payload.len() as u64;
        }
        if reached {
            self.finish_over_cap(st);
        }
    }

    /// A client's (or logical tunnel stream's) message toward its node (`onClientData`).
    pub(super) fn on_client_data(self: &Arc<Self>, st: &mut RoomState, c: SockId, payload: &[u8]) {
        let low_order_ephemeral = match st.members.get_mut(&c) {
            None => return,
            Some(m) if !m.saw_client_binary => {
                m.saw_client_binary = true;
                payload.len() >= 33
                    && noise_session_kind(payload[0])
                    && !valid_x25519_public(&payload[1..33])
            }
            Some(_) => false,
        };
        if low_order_ephemeral {
            self.end_session(st, c, CLOSE_POLICY_VIOLATION);
            return;
        }
        let Some(up) = st.uplink else {
            self.close_as(st, c, OFFLINE, EndedBy::Uplink);
            return;
        };
        let others = st.clients.len().saturating_sub(1).max(1);
        let Some((up_sent, up_acked, out)) = st
            .members
            .get(&up)
            .map(|u| (u.sent, u.acked, Arc::clone(&u.out)))
        else {
            return;
        };
        let (sid, pending, past_first, mine, limit, q_total, cost, q_limit) = {
            let Some(m) = st.members.get_mut(&c) else {
                return;
            };
            let frame_len = (wire::HEADER_LEN + payload.len()) as u64;
            if up_acked >= m.up_end {
                m.up_unacked = 0;
            }
            let mine = m.up_unacked + frame_len;
            let limit = if mine > LIGHT_SESSION as u64 {
                heavy_fair_share(others) as u64
            } else {
                SOCKET_WINDOW as u64
            };
            let cost = alloc_size(wire::HEADER_LEN + payload.len()) + ITEM_OVERHEAD;
            let (q_mine, q_total) = out.queued(m.sid);
            let q_limit = if q_mine + cost > LIGHT_SESSION {
                heavy_fair_share(others)
            } else {
                SOCKET_WINDOW
            };
            let past_first = if m.pending {
                m.pending_sent += 1;
                m.pending_sent > 1 || payload.len() > FIRST_MESSAGE_MAX
            } else {
                false
            };
            (
                m.sid,
                m.pending,
                past_first,
                mine,
                limit,
                q_total,
                cost,
                q_limit,
            )
        };
        if past_first {
            self.end_session(st, c, TIMEOUT);
            return;
        }
        if !pending {
            if !self.allow_quota_frame(st, payload.len()) {
                self.quota_end(st, c);
                return;
            }
            if !self.may_forward(st, c, payload.len()) {
                return;
            }
        }
        let frame_len = (wire::HEADER_LEN + payload.len()) as u64;
        let mut reached = false;
        let fits = up_sent.saturating_sub(up_acked) + frame_len <= limit
            && q_total + cost <= q_limit
            && out.offer_frame_with(sid, payload, || {
                if !pending {
                    reached = self.charge_forwarded(st, c, payload.len(), true);
                }
            });
        if !fits {
            self.end_session(st, c, TIMEOUT);
            return;
        }
        let up_sent = match st.members.get_mut(&up) {
            Some(u) => {
                u.sent += frame_len;
                u.sent
            }
            None => return,
        };
        if let Some(m) = st.members.get_mut(&c) {
            m.up_end = up_sent;
            m.up_unacked = mine;
        }
        if reached {
            self.finish_over_cap(st);
        }
    }

    /// Tells the node a client session ended, from the reservation made when it was admitted (`sendClose`).
    pub(super) fn send_close(&self, st: &mut RoomState, c: SockId, code: u16) {
        let Some(m) = st.members.get_mut(&c) else {
            return;
        };
        let sid = m.sid;
        let Some(up) = m.held.take() else {
            return;
        };
        if st.uplink != Some(up) {
            return;
        }
        let Some(u) = st.members.get_mut(&up) else {
            return;
        };
        let f = wire::MuxFrame::close(sid, code).encode();
        u.out.push_reserved(&f, SESSION_FRAME_COST);
        u.sent += f.len() as u64;
        u.close_wire -= CLOSE_FRAME_WIRE;
    }

    /// Closes a client (or tunnel stream) with `code` and tells the node (`endSession`).
    pub(crate) fn end_session(self: &Arc<Self>, st: &mut RoomState, c: SockId, code: u16) {
        if let Some((t, client_sid)) = st
            .members
            .get(&c)
            .and_then(|m| m.parent_tunnel.map(|t| (t, m.client_sid)))
        {
            let mut ctx = RoomTunnelCtx { room: self, st };
            tunnel::end_stream(&mut ctx, t, client_sid, code);
            return;
        }
        self.close_sock(st, c, code);
        if st.uplink.is_some() {
            self.send_close(st, c, code);
        }
    }

    /// Closes an uplink; the current one takes its tunnels and sessions with it, 4404 (`dropUplink`).
    pub(crate) fn drop_uplink(self: &Arc<Self>, st: &mut RoomState, k: SockId, code: u16) {
        let current = st.uplink == Some(k);
        self.close_sock(st, k, code);
        if !current {
            return;
        }
        st.uplink = None;
        let tunnels: Vec<SockId> = st.tunnels.iter().copied().collect();
        for t in tunnels {
            let mut ctx = RoomTunnelCtx { room: self, st };
            tunnel::uplink_dropped(&mut ctx, t);
        }
        let clients: Vec<SockId> = st.clients.values().copied().collect();
        for c in clients {
            self.close_as(st, c, OFFLINE, EndedBy::Uplink);
        }
    }

    /// Ends a socket the relay refuses (`fail`).
    pub(crate) fn fail(self: &Arc<Self>, st: &mut RoomState, k: SockId, code: u16) {
        match st.members.get(&k).map(|m| m.sock.role) {
            Some(Role::Node) => self.drop_uplink(st, k, code),
            Some(Role::Tunnel) => {
                let mut ctx = RoomTunnelCtx { room: self, st };
                tunnel::fail(&mut ctx, k, code);
            }
            Some(Role::Client) => self.end_session(st, k, code),
            None => {}
        }
    }

    /// Closes a client or tunnel stream recording who ended it (`closeAs`).
    fn close_as(self: &Arc<Self>, st: &mut RoomState, c: SockId, code: u16, by: EndedBy) {
        if let Some((t, client_sid)) = st
            .members
            .get(&c)
            .and_then(|m| m.parent_tunnel.map(|t| (t, m.client_sid)))
        {
            let mut ctx = RoomTunnelCtx { room: self, st };
            tunnel::close_stream_as(&mut ctx, t, client_sid, code, by);
            return;
        }
        if let Some(m) = st.members.get_mut(&c)
            && !m.closed
            && m.ended_by.is_empty()
        {
            m.ended_by = by.as_str().to_owned();
            m.end_code = code;
        }
        self.close_sock(st, c, code);
    }

    /// Closes one socket with `code` (`closeSock`).
    pub(crate) fn close_sock(self: &Arc<Self>, st: &mut RoomState, k: SockId, code: u16) {
        if let Some((t, client_sid)) = st
            .members
            .get(&k)
            .and_then(|m| m.parent_tunnel.map(|t| (t, m.client_sid)))
        {
            let mut ctx = RoomTunnelCtx { room: self, st };
            tunnel::close_stream(&mut ctx, t, client_sid, code, true);
            return;
        }
        if st.members.get(&k).is_some_and(|m| m.sock.role == Role::Tunnel) {
            let mut ctx = RoomTunnelCtx { room: self, st };
            tunnel::close_sock(&mut ctx, k, code);
            return;
        }
        let now = self.env.policy.now();
        let (role, out, sid, tally_q) = {
            let Some(m) = st.members.get_mut(&k) else {
                return;
            };
            if m.closed {
                return;
            }
            m.closed = true;
            m.stop_timers();
            let role = m.sock.role;
            let out = Arc::clone(&m.out);
            let sid = m.sid;
            let mut tally_q = None;
            if role == Role::Client {
                m.ended_at = now;
                if m.ended_by.is_empty() {
                    m.ended_by = "relay".to_owned();
                    m.end_code = code;
                }
                tally_q = m.tally_q.take();
            }
            (role, out, sid, tally_q)
        };
        if role == Role::Client {
            st.remove_client(k);
            if let Some(q) = tally_q {
                q.end_session(sid);
            }
        }
        self.hooks().on_end(role, code);
        out.close(code);
    }

    /// Closes `k` with `code` from outside the room lock (post-join recheck refusal).
    pub(crate) fn close_joined(self: &Arc<Self>, k: SockId, code: u16) {
        let mut st = self.lock();
        self.close_sock(&mut st, k, code);
        st.reap_dead_streams();
    }

    /// The peer went away or sent a close with `code` (1006 for an abort) (`peerGone`).
    pub(crate) fn peer_gone(self: &Arc<Self>, k: &Sock, code: u16) {
        let mut st = self.lock();
        let st = &mut *st;
        if st.closed(k.id) {
            return;
        }
        if k.role == Role::Node {
            self.drop_uplink(st, k.id, OFFLINE);
            st.reap_dead_streams();
            return;
        }
        if k.role == Role::Tunnel {
            let mut ctx = RoomTunnelCtx { room: self, st };
            tunnel::peer_gone(&mut ctx, k.id, code);
            st.reap_dead_streams();
            return;
        }
        if let Some(m) = st.members.get_mut(&k.id)
            && m.ended_by.is_empty()
        {
            m.ended_by = "client".to_owned();
            m.end_code = code;
        }
        self.close_sock(st, k.id, sendable(code));
        let up_code = if (1000..=4999).contains(&code) {
            code
        } else {
            1000
        };
        if st.uplink.is_some() {
            self.send_close(st, k.id, up_code);
        }
        st.reap_dead_streams();
    }

    /// Closes `k` 4408 because the memory its next message needs is spent (`errOverBudget` in `readLoop`).
    pub(crate) fn over_budget(self: &Arc<Self>, k: SockId) {
        let mut st = self.lock();
        if !st.closed(k) {
            self.fail(&mut st, k, TIMEOUT);
            st.reap_dead_streams();
        }
    }

    /// Ends `k` 4429 unless it authenticated meanwhile (`evict`).
    pub(crate) fn evict(self: &Arc<Self>, k: &Sock) {
        let mut st = self.lock();
        if !st.closed(k.id) && !k.is_authed() {
            self.fail(&mut st, k.id, CAPS);
            st.reap_dead_streams();
        }
    }

    /// Fails `k` with `code` when it is still open.
    pub(crate) fn fail_open(self: &Arc<Self>, k: SockId, code: u16) {
        let mut st = self.lock();
        if !st.closed(k) {
            self.fail(&mut st, k, code);
            st.reap_dead_streams();
        }
    }

    /// Kicks socket `k` with `code` if still open; returns true if kicked (`kickSockets`).
    pub(crate) fn kick_socket(self: &Arc<Self>, k: SockId, code: u16) -> bool {
        let mut st = self.lock();
        if st.closed(k) {
            return false;
        }
        self.fail(&mut st, k, code);
        st.reap_dead_streams();
        true
    }

    /// Kicks socket `k` with 4403 if still open and its current entitlement still satisfies `matches`
    /// (`kickEntitlements` re-check under room lock after an in-band renewal).
    pub(crate) fn kick_entitlement(
        self: &Arc<Self>,
        k: SockId,
        matches: &EntitlementMatch<'_>,
    ) -> bool {
        let mut st = self.lock();
        let hit = st
            .members
            .get(&k)
            .is_some_and(|m| !m.closed && m.ent.as_deref().is_some_and(matches));
        if !hit {
            return false;
        }
        self.fail(&mut st, k, RELAY_AUTH);
        st.reap_dead_streams();
        true
    }

    /// Marks an open client or tunnel's streams ended by the relay with 1001 (`GOING_AWAY`) before `Close` aborts.
    pub(crate) fn note_going_away(self: &Arc<Self>, k: SockId) {
        let mut st = self.lock();
        let role = match st.members.get(&k) {
            Some(m) => m.sock.role,
            None => return,
        };
        if role == Role::Client {
            if let Some(m) = st.members.get_mut(&k)
                && !m.closed
                && m.ended_by.is_empty()
            {
                m.ended_by = "relay".to_owned();
                m.end_code = GOING_AWAY;
            }
        } else if role == Role::Tunnel {
            let mut ctx = RoomTunnelCtx {
                room: self,
                st: &mut st,
            };
            tunnel::note_going_away(&mut ctx, k);
        }
    }

    /// Collects live delivered bytes across all open client sessions and tunnel streams in this room (`Summarize`).
    pub(crate) fn collect_live_bytes(&self, out: &mut Vec<LiveBytes>) {
        let st = self.lock();
        for id in st.clients.values() {
            if let Some(m) = st.members.get(id)
                && let Some(tally) = &m.tally
            {
                let live = tally.take_live();
                if live.to != 0 || live.from != 0 {
                    out.push(live);
                }
            }
        }
    }

    /// The current uplink's socket, to abort it as a failing network would (`DropUplink`).
    pub(crate) fn uplink_sock(&self) -> Option<Arc<Sock>> {
        let st = self.lock();
        st.uplink
            .and_then(|u| st.members.get(&u))
            .map(|m| Arc::clone(&m.sock))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavy_fair_share_clamps_at_light_session_without_underflow() {
        let cases = [
            (0, SOCKET_WINDOW - LIGHT_SESSION),
            (1, SOCKET_WINDOW - LIGHT_SESSION),
            (254, 2 * LIGHT_SESSION),
            (255, LIGHT_SESSION),
            (256, LIGHT_SESSION),
            (300, LIGHT_SESSION),
        ];
        for (others, want) in cases {
            assert_eq!(heavy_fair_share(others), want, "{others}");
        }
    }

    #[test]
    fn sendable_codes_are_go_s() {
        for (code, want) in [
            (1000, 1000),
            (1001, 1000),
            (1005, 1000),
            (1006, 1000),
            (2999, 1000),
            (3000, 3000),
            (4097, 4097),
            (4999, 4999),
            (5000, 1000),
        ] {
            assert_eq!(sendable(code), want, "{code}");
        }
    }

    #[test]
    fn a_wrapped_session_id_skips_zero_and_the_live_ones() {
        let mut st = RoomState::default();
        st.set_last_sid(u32::MAX - 1);
        st.clients.insert(u32::MAX, 1);
        st.clients.insert(1, 2);
        st.clients.insert(2, 3);
        assert_eq!(st.next_sid(), 3);
        assert_eq!(st.next_sid(), 4);
    }

    #[test]
    fn frame_wire_sizes_match_go() {
        assert_eq!(CLOSE_FRAME_WIRE, 7);
        assert_eq!(SESSION_FRAME_WIRE, 12);
    }
}
