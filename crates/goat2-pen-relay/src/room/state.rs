//! A node's room: its uplink and its client sessions (Go's `room` and the room-guarded half of `sock`,
//! `relayserver.go:1312-2180`). Every operation runs under the room's lock and never waits: writes go to each socket's
//! [`OutQueue`], timers re-take the lock when they fire, and the server lock is only ever taken inside a room lock,
//! never the reverse.
//!
//! What the other lanes add here when P3-A wires them in: entitlement expiry and in-band renewal and tenant checks
//! (P3-C policy), metering, quotas and traffic tallies (P3-C accounting), and tunnel streams (P3-B).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use goat2_pen_proto::identity::valid_x25519_public;
use goat2_pen_proto::{challenge, wire};
use tokio::task::JoinHandle;

use super::RoomConfig;
use super::sock::{Sock, SockId};
use crate::budget::{ITEM_OVERHEAD, OutQueue, SESSION_FRAME_COST, alloc_size};
use crate::contract::{
    ANSWER_LEN, CHALLENGE_LEN, CLOSE_POLICY_VIOLATION, CODE_TOO_BIG, CODE_UNSUPPORTED,
    FIRST_MESSAGE_MAX, LIGHT_SESSION, Limits, MESSAGE_MAX, RELAY_HEADROOM, SOCKET_WINDOW,
};
use crate::hooks::{Hooks, ReadKind, Role};
use crate::transport::noise_session_kind;

use wire::close_code::{CAPS, OFFLINE, RELAY_AUTH, RELAY_PROTOCOL, REPLACED, TIMEOUT};

/// Wire bytes of a session's CLOSE frame toward the uplink (`closeFrameWire`).
pub const CLOSE_FRAME_WIRE: u64 = (wire::HEADER_LEN + 2) as u64;
/// Wire bytes of a session's OPEN and CLOSE frames together (`sessionFrameWire`).
pub const SESSION_FRAME_WIRE: u64 = wire::HEADER_LEN as u64 + CLOSE_FRAME_WIRE;

/// What every room of a relay shares: its timeouts, caps and observers.
pub struct RoomEnv {
    pub(crate) limits: Limits,
    pub(crate) caps: RoomConfig,
    pub(crate) hooks: Arc<dyn Hooks>,
}

/// What a room asks of its server: stop counting an uplink as unauthenticated once it answered (`authedLocked`,
/// under the server lock, taken inside the room's).
pub trait RoomHost: Send + Sync {
    fn authed(&self, k: &Sock);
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
    sent: u64,
    acked: u64,
    closed: bool,
    deadline: Option<JoinHandle<()>>,
    idle: Option<JoinHandle<()>>,
    // Uplink.
    origin: String,
    challenge: Option<[u8; CHALLENGE_LEN]>,
    /// The wire bytes of the CLOSE frames reserved on this uplink.
    close_wire: u64,
    // Client.
    sid: u32,
    order: u64,
    pending: bool,
    in_pending: bool,
    in_active: bool,
    /// The messages the client sent before the node answered.
    pending_sent: usize,
    /// Set on the first binary message, the Noise IK frame when it is long enough.
    saw_client_binary: bool,
    /// The uplink whose queue holds this client's CLOSE reservation, until it is sent or given back.
    held: Option<SockId>,
    up_end: u64,
    up_unacked: u64,
}

impl Member {
    pub(crate) fn new(sock: Arc<Sock>, out: Arc<OutQueue>) -> Self {
        Member {
            sock,
            out,
            sent: 0,
            acked: 0,
            closed: false,
            deadline: None,
            idle: None,
            origin: String::new(),
            challenge: None,
            close_wire: 0,
            sid: 0,
            order: 0,
            pending: false,
            in_pending: false,
            in_active: false,
            pending_sent: 0,
            saw_client_binary: false,
            held: None,
            up_end: 0,
            up_unacked: 0,
        }
    }

    fn stop_timers(&mut self) {
        for t in [self.deadline.take(), self.idle.take()]
            .into_iter()
            .flatten()
        {
            t.abort();
        }
    }
}

/// A room's state, under its lock.
#[derive(Default)]
pub struct RoomState {
    members: HashMap<SockId, Member>,
    uplink: Option<SockId>,
    /// Open client sessions by session id, pending and active.
    clients: HashMap<u32, SockId>,
    /// The pending ones (`pendingClients`), at most the pending cap, so pending eviction never scans active ones.
    pending: HashMap<u32, SockId>,
    active_count: usize,
    /// The last session id handed out. The room outlives its uplink only while clients remain, so a node never sees
    /// ids from before its uplink connection's room.
    sid: u32,
    order: u64,
}

impl RoomState {
    /// The current uplink's socket id.
    pub fn uplink(&self) -> Option<SockId> {
        self.uplink
    }

    /// Whether the socket has been closed (or never joined).
    pub fn closed(&self, id: SockId) -> bool {
        self.members.get(&id).is_none_or(|m| m.closed)
    }

    /// The socket's session id (0 for an uplink or a client the room has not admitted).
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
    fn promote(&mut self, c: SockId) {
        let Some(m) = self.members.get_mut(&c) else {
            return;
        };
        if m.in_pending {
            self.pending.remove(&m.sid);
            m.in_pending = false;
        }
        m.pending = false;
        if !m.in_active {
            self.active_count += 1;
            m.in_active = true;
        }
        if let Some(t) = m.deadline.take() {
            t.abort();
        }
    }

    /// Takes a client session out of every index (`removeClient`).
    fn remove_client(&mut self, c: SockId) {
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
    }

    /// Adds a newly admitted pending session (`addPending`).
    fn add_pending(&mut self, c: SockId) {
        let Some(m) = self.members.get_mut(&c) else {
            return;
        };
        m.pending = true;
        m.in_pending = true;
        self.clients.insert(m.sid, c);
        self.pending.insert(m.sid, c);
    }
}

/// One node's room.
pub struct Room {
    pub(crate) node_id: String,
    env: Arc<RoomEnv>,
    host: Weak<dyn RoomHost>,
    state: Mutex<RoomState>,
}

impl std::fmt::Debug for Room {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Room")
            .field("node_id", &self.node_id)
            .finish_non_exhaustive()
    }
}

impl Room {
    pub(crate) fn new(node_id: String, env: Arc<RoomEnv>, host: Weak<dyn RoomHost>) -> Self {
        Room {
            node_id,
            env,
            host,
            state: Mutex::new(RoomState::default()),
        }
    }

    /// The room's lock.
    pub fn lock(&self) -> MutexGuard<'_, RoomState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn hooks(&self) -> &dyn Hooks {
        &*self.env.hooks
    }

    /// Adds a socket that joined the room.
    pub(crate) fn join(&self, sock: Arc<Sock>, out: Arc<OutQueue>) {
        let id = sock.id;
        self.lock().members.insert(id, Member::new(sock, out));
    }

    /// Forgets a socket whose handler has ended. It was closed before, so no index holds it any more.
    pub(crate) fn leave(&self, id: SockId) {
        let mut st = self.lock();
        if let Some(mut m) = st.members.remove(&id) {
            m.stop_timers();
        }
    }

    /// Runs `f` under the room's lock after `d`, unless the timer is stopped first (Go's `time.AfterFunc`).
    fn after(
        self: &Arc<Self>,
        d: Duration,
        f: impl FnOnce(&Arc<Room>, &mut RoomState) + Send + 'static,
    ) -> JoinHandle<()> {
        let room = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(d).await;
            if let Some(rm) = room.upgrade() {
                let mut st = rm.lock();
                f(&rm, &mut st);
            }
        })
    }

    /// Closes `k` after the idle timeout unless a ping resets it first (`armIdle`).
    fn arm_idle(self: &Arc<Self>, st: &mut RoomState, k: SockId) {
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

    /// Sends an uplink its challenge and arms its auth and idle timers (`acceptUplink`).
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
    }

    /// Opens a session for client `k`, or closes it at once: 4404 when the node is offline, 4429 when the uplink
    /// cannot take its OPEN and CLOSE (`acceptClient`). The session's OPEN and CLOSE are reserved on the uplink's
    /// queue now, so a CLOSE always fits and control frames never end an uplink.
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
        let Some(u) = st.members.get(&up) else {
            return false;
        };
        let fits = u.sent - u.acked + u.close_wire + SESSION_FRAME_WIRE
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
        let ip = match st.members.get_mut(&k) {
            Some(m) => {
                m.held = Some(up);
                m.sid = sid;
                m.order = order;
                m.sock.ip.clone()
            }
            None => return false,
        };
        self.make_pending_room(st, &ip);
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
        let open = wire::MuxFrame::open(sid).encode();
        // The uplink may have been dropped by the pending eviction above only if it were this client's; it is not.
        if let Some(u) = st.members.get_mut(&up) {
            u.out.push_reserved(&open, SESSION_FRAME_COST);
            u.sent += open.len() as u64;
        }
        true
    }

    /// Past the pending cap, the oldest pending session of the source holding the most ends 4429 (`ip`'s own on a
    /// tie), so one address opening many sessions cannot displace another's (`makePendingRoom`). Scans only the
    /// pending sessions.
    fn make_pending_room(self: &Arc<Self>, st: &mut RoomState, ip: &str) {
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
                return;
            };
            self.end_session(st, oldest, CAPS);
        }
    }

    /// One message socket `k` sent, passed to the room; true when the socket is done (`handle`). `data` is the
    /// message, or for one past its limit its first bytes, and `len` its length (for one past its limit, the limit
    /// plus one, the most Go reads). `pre_auth` is whether it was read as an unauthenticated uplink's answer.
    pub(crate) fn handle(
        self: &Arc<Self>,
        k: &Sock,
        text: bool,
        data: &[u8],
        len: usize,
        pre_auth: bool,
    ) -> bool {
        self.hooks().on_message(&self.node_id, k.role, text);
        let mut st = self.lock();
        let st = &mut *st;
        self.report_read(st, k, text, data, len);
        if st.closed(k.id) {
            return true;
        }
        if pre_auth && len > ANSWER_LEN {
            self.fail(st, k.id, RELAY_AUTH);
            return true;
        }
        if len > MESSAGE_MAX {
            self.fail(st, k.id, CODE_TOO_BIG);
            return true;
        }
        if text {
            self.on_text(st, k.id, data);
        } else if k.role == Role::Client {
            self.on_client_data(st, k.id, data);
        } else if !k.is_authed() {
            self.authenticate(st, k.id, data);
        } else {
            self.on_uplink_frame(st, k.id, data);
        }
        false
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

    /// An uplink's challenge answer (`authenticate`): 96 bytes, a key that hashes to the node id and a signature
    /// over the challenge message for this relay's origin. A newer uplink replaces the current one, 4409.
    fn authenticate(self: &Arc<Self>, st: &mut RoomState, k: SockId, answer: &[u8]) {
        let ok = st.members.get(&k).is_some_and(|m| {
            m.challenge
                .is_some_and(|c| challenge::verify(answer, &m.origin, &self.node_id, &c))
        });
        if !ok {
            self.fail(st, k, RELAY_AUTH);
            return;
        }
        if let Some(old) = st.uplink {
            self.drop_uplink(st, old, REPLACED);
        }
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
        if let Some(host) = self.host.upgrade() {
            host.authed(&m.sock);
        }
        st.uplink = Some(k);
        self.hooks().on_uplink(&self.node_id);
    }

    /// A text message: `ping` gets `pong` and resets the idle timer, `a:<n>` is a cumulative ACK, anything else
    /// closes 1003 (`onText`). Go does not check text for UTF-8, so neither does this.
    fn on_text(self: &Arc<Self>, st: &mut RoomState, k: SockId, text: &[u8]) {
        if text == b"ping" {
            self.arm_idle(st, k);
            if let Some(m) = st.members.get(&k) {
                m.out.text("pong");
            }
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

    /// A frame from the uplink (`onUplinkFrame`): DATA goes to its session, CLOSE ends it as the node asked, any
    /// other frame ends the uplink 4402.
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
                self.close_sock(st, c, sendable(code));
                // The node closed it, so no CLOSE goes back: give the reservation back.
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

    /// The node's data for session `c` (`toClient`): the first answer makes a pending session active, within the
    /// active cap (4429); data past the client's window or a full budget ends the session 4408.
    fn to_client(self: &Arc<Self>, st: &mut RoomState, c: SockId, payload: &[u8]) {
        let pending = st.members.get(&c).is_some_and(|m| m.pending);
        if pending {
            if st.active_count >= self.env.caps.max_active_per_node() {
                self.end_session(st, c, CAPS);
                return;
            }
            st.promote(c);
        }
        let Some(m) = st.members.get(&c) else {
            return;
        };
        if m.sent - m.acked + payload.len() as u64 > SOCKET_WINDOW as u64 {
            self.end_session(st, c, TIMEOUT);
            return;
        }
        // A full budget or source share ends the session whose client is not reading: its queue holds the memory.
        if !m.out.offer_with(payload, 0, || {}) {
            self.end_session(st, c, TIMEOUT);
            return;
        }
        if let Some(m) = st.members.get_mut(&c) {
            m.sent += payload.len() as u64;
        }
    }

    /// A client's message toward its node (`onClientData`): a low-order Noise ephemeral ends the session 1008, a
    /// session past its fair share of the uplink's window or queue, or a pending one past its single first message,
    /// ends 4408; data toward an uplink never ends another queue.
    fn on_client_data(self: &Arc<Self>, st: &mut RoomState, c: SockId, payload: &[u8]) {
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
            self.close_sock(st, c, OFFLINE);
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
        // The same share applies to what the uplink's queue holds, where each frame also costs its slot: a flood of
        // empty frames ends its own session before the queue overflows.
        let cost = alloc_size(wire::HEADER_LEN + payload.len()) + ITEM_OVERHEAD;
        let (q_mine, q_total) = out.queued(m.sid);
        let q_limit = if q_mine + cost > LIGHT_SESSION {
            heavy_fair_share(others)
        } else {
            SOCKET_WINDOW
        };
        // Until the node answers, a client may send one message of at most 4096 bytes, its first.
        let past_first = if m.pending {
            m.pending_sent += 1;
            m.pending_sent > 1 || payload.len() > FIRST_MESSAGE_MAX
        } else {
            false
        };
        let sid = m.sid;
        if past_first {
            self.end_session(st, c, TIMEOUT);
            return;
        }
        if up_sent - up_acked + frame_len > limit
            || q_total + cost > q_limit
            || !out.offer_frame_with(sid, payload, || {})
        {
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
    }

    /// Tells the node a client session ended, from the reservation made when it was admitted (`sendClose`).
    fn send_close(&self, st: &mut RoomState, c: SockId, code: u16) {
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

    /// Closes a client with `code` and tells the node (`endSession`).
    pub(crate) fn end_session(self: &Arc<Self>, st: &mut RoomState, c: SockId, code: u16) {
        self.close_sock(st, c, code);
        if st.uplink.is_some() {
            self.send_close(st, c, code);
        }
    }

    /// Closes an uplink; the current one takes its sessions with it, 4404 (`dropUplink`).
    pub(crate) fn drop_uplink(self: &Arc<Self>, st: &mut RoomState, k: SockId, code: u16) {
        let current = st.uplink == Some(k);
        self.close_sock(st, k, code);
        if !current {
            return;
        }
        st.uplink = None;
        let clients: Vec<SockId> = st.clients.values().copied().collect();
        for c in clients {
            self.close_sock(st, c, OFFLINE);
        }
    }

    /// Ends a socket the relay refuses (`fail`).
    pub(crate) fn fail(self: &Arc<Self>, st: &mut RoomState, k: SockId, code: u16) {
        match st.members.get(&k).map(|m| m.sock.role) {
            Some(Role::Node) => self.drop_uplink(st, k, code),
            Some(_) => self.end_session(st, k, code),
            None => {}
        }
    }

    /// Closes one socket with `code` (`closeSock`).
    pub(crate) fn close_sock(&self, st: &mut RoomState, k: SockId, code: u16) {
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
        if role == Role::Client {
            st.remove_client(k);
        }
        self.hooks().on_end(role, code);
        out.close(code);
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
            return;
        }
        self.close_sock(st, k.id, sendable(code));
        let code = if (1000..=4999).contains(&code) {
            code
        } else {
            1000
        };
        if st.uplink.is_some() {
            self.send_close(st, k.id, code);
        }
    }

    /// Closes `k` 4408 because the memory its next message needs is spent (`errOverBudget` in `readLoop`).
    pub(crate) fn over_budget(self: &Arc<Self>, k: SockId) {
        let mut st = self.lock();
        if !st.closed(k) {
            self.fail(&mut st, k, TIMEOUT);
        }
    }

    /// Ends `k` 4429 unless it authenticated meanwhile: a newer unauthenticated uplink took its place (`evict`).
    pub(crate) fn evict(self: &Arc<Self>, k: &Sock) {
        let mut st = self.lock();
        if !st.closed(k.id) && !k.is_authed() {
            self.fail(&mut st, k.id, CAPS);
        }
    }

    /// Fails `k` with `code` when it is still open (an uplink evicted while it was upgrading, 4429).
    pub(crate) fn fail_open(self: &Arc<Self>, k: SockId, code: u16) {
        let mut st = self.lock();
        if !st.closed(k) {
            self.fail(&mut st, k, code);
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
        // share_internal_test.go:102-125.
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
        // lifecycle_internal_test.go:340-372.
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
