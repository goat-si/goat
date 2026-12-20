//! Implements [`crate::tunnel::TunnelRoom`] over [`Room`] + [`RoomState`], wiring P3-B's `/v2/tunnel` state machine
//! directly into the room under the room's lock.

use std::sync::Arc;
use std::time::Instant;

use goat2_pen_proto::wire;
use goat2_pen_proto::wire::close_code::TIMEOUT;

use super::sock::{Sock, SockId};
use super::state::{CLOSE_FRAME_WIRE, Member, Room, RoomState, SESSION_FRAME_WIRE};
use crate::accounting::{SessionEnd, SessionTally};
use crate::budget::SESSION_FRAME_COST;
use crate::contract::{RELAY_HEADROOM, SOCKET_WINDOW};
use crate::hooks::{Hooks, Role};
use crate::policy::admission::SocketJwt;
use crate::tunnel::{EndedBy, Offered, Stream, Tunnel, TunnelLimits, TunnelRoom};

/// Temporary view binding `&Arc<Room>` and `&mut RoomState` to implement [`TunnelRoom`] under the room lock.
pub(super) struct RoomTunnelCtx<'a> {
    pub(super) room: &'a Arc<Room>,
    pub(super) st: &'a mut RoomState,
}

impl TunnelRoom for RoomTunnelCtx<'_> {
    type Id = SockId;
    type Session = SockId;

    fn tunnel(&mut self, t: SockId) -> &mut Tunnel<SockId> {
        match self.st.members.get_mut(&t) {
            Some(m) => m.tunnel.get_or_insert_with(Tunnel::new),
            None => &mut self.st.fallback_tunnel,
        }
    }

    fn limits(&self) -> TunnelLimits {
        self.room.env.tunnel.limits(&self.room.env.caps)
    }

    fn now(&self) -> Instant {
        self.room.env.mono_now()
    }

    fn hooks(&self) -> &dyn Hooks {
        &*self.room.env.hooks
    }

    fn uplink_online(&self) -> bool {
        self.st.uplink.is_some()
    }

    fn tunnel_closed(&self, t: SockId) -> bool {
        self.st.closed(t)
    }

    fn tunnel_control(&self, t: SockId) -> bool {
        self.st.members.get(&t).is_some_and(|m| m.sock.control)
    }

    fn tunnel_unacked(&self, t: SockId) -> u64 {
        self.st
            .members
            .get(&t)
            .map_or(0, |m| m.sent.saturating_sub(m.acked))
    }

    fn reserve_tunnel_close(&mut self, t: SockId) -> bool {
        self.st
            .members
            .get(&t)
            .is_some_and(|m| m.out.reserve(SESSION_FRAME_COST))
    }

    fn unreserve_tunnel_close(&mut self, t: SockId) {
        if let Some(m) = self.st.members.get(&t) {
            m.out.unreserve(SESSION_FRAME_COST);
        }
    }

    fn push_tunnel_close(&mut self, t: SockId, frame: Vec<u8>) {
        if let Some(m) = self.st.members.get_mut(&t) {
            m.out.push_reserved(&frame, SESSION_FRAME_COST);
            m.sent += frame.len() as u64;
        }
    }

    fn offer_tunnel_data(
        &mut self,
        t: SockId,
        client_sid: u32,
        session: &SockId,
        payload: &[u8],
    ) -> Offered {
        let Some(room_sid) = self.st.members.get(session).map(|m| m.sid) else {
            return Offered::Refused;
        };
        let Some(out) = self.st.members.get(&t).map(|m| Arc::clone(&m.out)) else {
            return Offered::Refused;
        };
        let mut reached = false;
        let ok = out.offer_tunnel_frame_with(client_sid, room_sid, payload, || {
            reached = self
                .room
                .charge_forwarded(self.st, *session, payload.len(), false);
        });
        if !ok {
            return Offered::Refused;
        }
        if let Some(m) = self.st.members.get_mut(&t) {
            m.sent += (wire::HEADER_LEN + payload.len()) as u64;
        }
        Offered::Queued {
            reached_cap: reached,
        }
    }

    fn shut_tunnel(&mut self, t: SockId) {
        if let Some(m) = self.st.members.get_mut(&t) {
            m.closed = true;
            m.stop_timers();
        }
        self.st.tunnels.remove(&t);
    }

    fn close_tunnel_queue(&mut self, t: SockId, code: u16) {
        if let Some(m) = self.st.members.get(&t) {
            m.out.close(code);
        }
    }

    fn check_client_account(&mut self, t: SockId) -> bool {
        self.room.check_client_account(self.st, t)
    }

    fn register_tunnel(&mut self, t: SockId) {
        self.st.tunnels.insert(t);
    }

    fn arm_tunnel(&mut self, t: SockId) -> bool {
        self.room.arm_idle(self.st, t);
        self.room.arm_jwt_expiry(self.st, t);
        self.room.arm_entitlement_expiry(self.st, t)
    }

    fn admit(&mut self, control: bool) -> Result<(), u16> {
        self.room.admit(self.st, control)
    }

    fn reserve_uplink_session(&mut self) -> bool {
        let Some(up) = self.st.uplink else {
            return false;
        };
        let Some(u) = self.st.members.get(&up) else {
            return false;
        };
        u.sent.saturating_sub(u.acked) + u.close_wire + SESSION_FRAME_WIRE
            <= (SOCKET_WINDOW + RELAY_HEADROOM) as u64
            && u.out.reserve(2 * SESSION_FRAME_COST)
    }

    fn unreserve_uplink_session(&mut self) {
        if let Some(up) = self.st.uplink
            && let Some(u) = self.st.members.get(&up)
        {
            u.out.unreserve(2 * SESSION_FRAME_COST);
        }
    }

    fn make_pending_room_for(&mut self, t: SockId) -> usize {
        let ip = match self.st.members.get(&t) {
            Some(m) => m.sock.ip.clone(),
            None => return 0,
        };
        self.room.make_pending_room_for(self.st, &ip, Some(t))
    }

    fn start_stream(&mut self, t: SockId, client_sid: u32) -> Stream<SockId> {
        let up = self.st.uplink;
        if let Some(up) = up
            && let Some(u) = self.st.members.get_mut(&up)
        {
            u.close_wire += CLOSE_FRAME_WIRE;
        }
        let room_sid = self.st.next_sid();
        self.st.order += 1;
        let order = self.st.order;
        let Some((ip, control, budget, t_out)) = self.st.members.get(&t).map(|tm| {
            (
                tm.sock.ip.clone(),
                tm.sock.control,
                tm.sock.budget.clone(),
                Arc::clone(&tm.out),
            )
        }) else {
            return Stream {
                room_sid,
                session: 0,
            };
        };
        let stream_id = self
            .room
            .host
            .upgrade()
            .map_or_else(|| self.st.next_local_id(), |h| h.next_stream_id());
        let sock = Arc::new(Sock::new(
            stream_id,
            self.room.node_id.clone(),
            ip,
            Role::Client,
            control,
            budget,
            SocketJwt::default(),
            None,
            None,
        ));
        let mut member = Member::new(sock, Arc::clone(&t_out));
        member.parent_tunnel = Some(t);
        member.client_sid = client_sid;
        member.sid = room_sid;
        member.order = order;
        member.held = up;
        member.admitted = self.room.env.policy.now();

        if self.room.env.traffic_enabled {
            if let Some(host) = self.room.host.upgrade() {
                host.start_traffic();
            }
            let tally = SessionTally::new(
                &self.room.env.traffic,
                &self.room.node_id,
                self.room.is_traffic_listed(),
            );
            let up_q = up
                .and_then(|u_id| self.st.members.get(&u_id))
                .filter(|u| u.out.track(room_sid, Arc::clone(&tally)))
                .map(|u| Arc::clone(&u.out));
            let t_tracked = t_out.track(room_sid, Arc::clone(&tally));
            member.tally = Some(tally);
            member.tally_q = up_q;
            if t_tracked {
                member.tunnel_tally_q = Some(Arc::clone(&t_out));
            }
        }

        self.st.members.insert(stream_id, member);
        self.st.add_pending(stream_id);
        let pending_t = self
            .room
            .after(self.room.env.limits.pending_timeout, move |rm, st| {
                let unanswered = st
                    .members
                    .get(&stream_id)
                    .is_some_and(|m| !m.closed && m.pending);
                if unanswered {
                    rm.end_session(st, stream_id, TIMEOUT);
                }
            });
        if let Some(m) = self.st.members.get_mut(&stream_id) {
            m.deadline = Some(pending_t);
        }
        let open = wire::MuxFrame::open(room_sid).encode();
        if let Some(up) = up
            && let Some(u) = self.st.members.get_mut(&up)
        {
            u.out.push_reserved(&open, SESSION_FRAME_COST);
            u.sent += open.len() as u64;
        }
        Stream {
            room_sid,
            session: stream_id,
        }
    }

    fn stream_data(&mut self, session: &SockId, payload: &[u8]) {
        self.room.on_client_data(self.st, *session, payload);
    }

    fn note_stream_end(&mut self, session: &SockId, by: EndedBy, code: u16) {
        if let Some(m) = self.st.members.get_mut(session)
            && m.ended_by.is_empty()
        {
            m.ended_by = by.as_str().to_owned();
            m.end_code = code;
        }
    }

    fn retire_stream(&mut self, session: &SockId) {
        let now = self.room.env.policy.now();
        if let Some(m) = self.st.members.get_mut(session) {
            m.closed = true;
            m.stop_timers();
            m.ended_at = now;
        }
        self.st.remove_client(*session);
        self.st.dead_streams.push(*session);
    }

    fn finish_stream_tally(&mut self, _t: SockId, session: &SockId) {
        let Some(m) = self.st.members.get_mut(session) else {
            return;
        };
        let sid = m.sid;
        let tally_q = m.tally_q.take();
        let tunnel_q = m.tunnel_tally_q.take();
        let tally = m.tally.take();
        let answered = m.answered;
        let admitted = m.admitted;
        let ended = if m.ended_at.is_zero() {
            self.room.env.policy.now()
        } else {
            m.ended_at
        };
        let by = if m.ended_by.is_empty() {
            "relay".to_owned()
        } else {
            m.ended_by.clone()
        };
        let code = m.end_code;
        if let Some(q) = tally_q {
            q.end_session(sid);
        }
        if let Some(q) = tunnel_q {
            q.end_session(sid);
        }
        if let Some(t) = tally {
            t.finish(SessionEnd {
                answered,
                admitted,
                ended,
                by,
                code,
            });
        }
    }

    fn send_stream_close(&mut self, session: &SockId, code: u16) {
        self.room.send_close(self.st, *session, code);
    }

    fn may_forward(&mut self, session: &SockId, n: usize) -> bool {
        self.room.may_forward(self.st, *session, n)
    }

    fn finish_over_cap(&mut self) {
        self.room.finish_over_cap(self.st);
    }
}
