//! Message handling, uplink authentication, ACK accounting, and bidirectional frame forwarding for [`Room`]
//! (split from `room/state.rs`).

use std::sync::Arc;

use goat2_pen_proto::identity::valid_x25519_public;
use goat2_pen_proto::{challenge, renewal, wire};
use wire::close_code::{CAPS, OFFLINE, RELAY_AUTH, RELAY_PROTOCOL, REPLACED, TIMEOUT};

use super::sock::{Sock, SockId};
use super::state::{CLOSE_FRAME_WIRE, Room, RoomState, heavy_fair_share, sendable};
use super::tunnel_host::RoomTunnelCtx;
use crate::budget::{ITEM_OVERHEAD, SESSION_FRAME_COST, alloc_size};
use crate::contract::{
    ANSWER_LEN, CLOSE_POLICY_VIOLATION, CODE_TOO_BIG, CODE_UNSUPPORTED, FIRST_MESSAGE_MAX,
    LIGHT_SESSION, MESSAGE_MAX, SOCKET_WINDOW,
};
use crate::hooks::{ReadKind, Role};
use crate::policy::route_auth::equal_route_token_digest;
use crate::transport::noise_session_kind;
use crate::tunnel::{self, EndedBy};

impl Room {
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

    /// Tells [`crate::hooks::Hooks::on_read`] about one message (`reportRead`), under the room's lock.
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

    /// Returns the route token digest bound to this room's active uplink, if any.
    pub(crate) fn active_route_token_hash(&self) -> Option<[u8; 32]> {
        let st = self.lock();
        let up = st.uplink?;
        st.members.get(&up)?.sock.route_token_hash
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
        // Stage 2 atomic route preimage guard under room lock: prevents a concurrent handshake race
        // from evicting an active publisher that bound an rt-* route token hash.
        if let Some(old_hash) = st
            .uplink
            .and_then(|old| st.members.get(&old))
            .and_then(|m| m.sock.route_token_hash)
        {
            let matched = st
                .members
                .get(&k)
                .and_then(|m| m.sock.route_token_hash)
                .is_some_and(|got| equal_route_token_digest(&got, &old_hash));
            if !matched {
                self.fail(st, k, RELAY_AUTH);
                return;
            }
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
            // The answer was verified above: its first 32 bytes are the key this node id is derived from.
            m.node_key = answer.first_chunk::<32>().copied();
            if let Some(t) = m.deadline.take() {
                t.abort();
            }
            (Arc::clone(&m.sock), m.ent.clone(), m.sock.jwt.expires_at)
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
        self.offer_webhooks(st, k);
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
                m.webhook_acked();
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
        if let Some(relay) = &self.env.webhooks
            && goat2_pen_proto::webhook::is_webhook_frame(b)
        {
            self.on_webhook_frame(st, k, relay, b);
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
        let Some((up_unacked, up_acked, out)) = st
            .members
            .get(&up)
            .map(|u| (u.session_unacked(), u.acked, Arc::clone(&u.out)))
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
                m.sid, m.pending, past_first, mine, limit, q_total, cost, q_limit,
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
        let fits = up_unacked + frame_len <= limit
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
}
