//! Lane P3-B's test room: the parts of Go's `room` (`pen/internal/relayserver/relayserver.go`) that the tunnel paths
//! call, cut to what a room of tunnel streams needs, implementing [`TunnelRoom`] the way P3-A's core will. Ported as
//! Go has them: `makePendingRoomFor` (`:1664-1690`), `nextSid` (`:1477-1486`), `toClient`'s promotion (`:1866-1882`),
//! `onClientData`'s offline and pending rules (`:1943-1981`), `sendClose` (`:2016-2026`), `endSession`, `closeAs` and
//! the uplink CLOSE path of `onUplinkFrame` (`:1849-1866`), `dropUplink` (`:2034-2047`), and the session ends of
//! `mayForward` and `finishOverCap` (`meter.go:461-513`; the meter itself is a switch the tests set). Queues are
//! event lists, and budgets are counters the tests can refuse.
//!
//! [`ModelRoom::check`] holds the invariants Go's leak tests assert (`Queued() == 0` after teardown): every open stream
//! holds exactly one CLOSE reservation on its tunnel and one on the uplink, and a closed tunnel holds none.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;

use goat2_pen_proto::wire::close_code::{CAPS, OFFLINE, OVER_CAP, TIMEOUT};
use goat2_pen_proto::wire::{FRAME_CLOSE, FRAME_DATA, FRAME_OPEN, MuxFrame};
use goat2_pen_relay::contract::FIRST_MESSAGE_MAX;
use goat2_pen_relay::hooks::{Hooks, Role};
use goat2_pen_relay::room::RoomConfig;
use goat2_pen_relay::tunnel::{
    self, CLOSE_FRAME_WIRE, EndedBy, Offered, Stream, Tunnel, TunnelConfig, TunnelLimits,
    TunnelRoom, frame,
};

/// What a socket received: a frame (with the SID its side knows), or the socket's close.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Ev {
    Open(u32),
    Data(u32, Vec<u8>),
    Close(u32, u16),
    Closed(u16),
}

impl Ev {
    pub fn frame(b: &[u8]) -> Ev {
        let f = MuxFrame::decode(b).expect("the relay writes well-formed frames");
        match f.frame_type {
            FRAME_OPEN => Ev::Open(f.sid),
            FRAME_DATA => Ev::Data(f.sid, f.payload),
            FRAME_CLOSE => Ev::Close(f.sid, f.close_code().unwrap()),
            t => panic!("frame type {t}"),
        }
    }
}

/// The `OnEnd` hook's calls.
#[derive(Default)]
pub struct EndLog(Mutex<Vec<(Role, u16)>>);

impl Hooks for EndLog {
    fn on_end(&self, role: Role, code: u16) {
        self.0.lock().unwrap().push((role, code));
    }
}

/// A tunnel socket: Go's `sock` fields the tunnel paths read or change.
pub struct Sock {
    pub state: Tunnel<usize>,
    pub ip: String,
    pub control: bool,
    pub closed: bool,
    pub sent: u64,
    pub acked: u64,
    /// CLOSE frames reserved on its queue.
    pub reserved: usize,
    /// How many CLOSE frames its queue's budget lets it reserve.
    pub budget: usize,
    pub out: Vec<Ev>,
    pub registered: bool,
    pub armed: bool,
    /// `checkClientAccount`'s answer, and `armEntitlementExpiry`'s.
    pub account_ok: bool,
    pub entitlement_ok: bool,
    /// The queue refuses DATA (a full budget or source share).
    pub refuse_offers: bool,
    pub tally_ended: Vec<u32>,
}

/// A stream's session: Go's `sock` for a logical stream.
#[derive(Clone, Debug)]
pub struct Session {
    pub room_sid: u32,
    pub tunnel: usize,
    pub client_sid: u32,
    pub ip: String,
    pub control: bool,
    pub pending: bool,
    pub closed: bool,
    pub ended: Option<(EndedBy, u16)>,
    /// It holds a CLOSE reservation on the uplink (Go's `held`).
    pub held: bool,
    pub order: u64,
    pub pending_sent: usize,
    pub tally_finished: bool,
}

pub struct ModelRoom {
    pub config: TunnelConfig,
    pub room: RoomConfig,
    pub now: Instant,
    pub hooks: EndLog,
    pub uplink: bool,
    pub uplink_out: Vec<Ev>,
    /// Frames reserved on the uplink's queue.
    pub uplink_reserved: usize,
    pub uplink_refuses: bool,
    pub admit: Result<(), u16>,
    pub admitted_control: Vec<bool>,
    pub forward_allowed: bool,
    pub reach_cap_on_offer: bool,
    pub over_cap_finished: usize,
    pub tunnels: Vec<Sock>,
    pub sessions: Vec<Session>,
    clients: BTreeMap<u32, usize>,
    active: usize,
    sid: u32,
    order: u64,
}

impl ModelRoom {
    /// A room whose node is online, with these settings.
    pub fn new(config: TunnelConfig, room: RoomConfig) -> Self {
        Self {
            config,
            room,
            now: Instant::now(),
            hooks: EndLog::default(),
            uplink: true,
            uplink_out: Vec::new(),
            uplink_reserved: 0,
            uplink_refuses: false,
            admit: Ok(()),
            admitted_control: Vec::new(),
            forward_allowed: true,
            reach_cap_on_offer: false,
            over_cap_finished: 0,
            tunnels: Vec::new(),
            sessions: Vec::new(),
            clients: BTreeMap::new(),
            active: 0,
            sid: 0,
            order: 0,
        }
    }

    pub fn sock(ip: &str, control: bool) -> Sock {
        Sock {
            state: Tunnel::new(),
            ip: ip.to_owned(),
            control,
            closed: false,
            sent: 0,
            acked: 0,
            reserved: 0,
            budget: usize::MAX,
            out: Vec::new(),
            registered: false,
            armed: false,
            account_ok: true,
            entitlement_ok: true,
            refuse_offers: false,
            tally_ended: Vec::new(),
        }
    }

    /// Upgrade a tunnel socket and run `acceptTunnel`; answers its id and whether it was admitted.
    pub fn add_tunnel(&mut self, sock: Sock) -> (usize, bool) {
        self.tunnels.push(sock);
        let t = self.tunnels.len() - 1;
        let ok = tunnel::accept(self, t);
        self.check();
        (t, ok)
    }

    pub fn open_tunnel(&mut self, ip: &str) -> usize {
        let (t, ok) = self.add_tunnel(Self::sock(ip, false));
        assert!(ok, "tunnel admitted");
        t
    }

    /// A binary message from the tunnel client (the read loop stops once the socket is closed).
    pub fn frame(&mut self, t: usize, b: &[u8]) {
        if self.tunnels[t].closed {
            return;
        }
        tunnel::on_frame(self, t, b);
        self.check();
    }

    pub fn open(&mut self, t: usize, client_sid: u32) {
        self.frame(t, &MuxFrame::open(client_sid).encode());
    }

    pub fn data(&mut self, t: usize, client_sid: u32, payload: &[u8]) {
        self.frame(t, &MuxFrame::data(client_sid, payload.to_vec()).encode());
    }

    pub fn close(&mut self, t: usize, client_sid: u32, code: u16) {
        self.frame(t, &MuxFrame::close(client_sid, code).encode());
    }

    /// The node's DATA frame for a room SID (`onUplinkFrame` then `toClient`; quotas off).
    pub fn node_data(&mut self, room_sid: u32, payload: &[u8]) {
        let Some(&i) = self.clients.get(&room_sid) else {
            return;
        };
        if self.sessions[i].pending {
            if self.active >= self.room.max_active_per_node() {
                self.end_session(i, CAPS);
                self.check();
                return;
            }
            self.sessions[i].pending = false;
            self.active += 1;
        }
        let (t, client_sid) = (self.sessions[i].tunnel, self.sessions[i].client_sid);
        tunnel::forward(self, t, client_sid, payload);
        self.check();
    }

    /// The node's CLOSE frame for a room SID: `closeAs(c, sendable(code), "node")`, then the session's uplink
    /// reservation goes back unsent.
    pub fn node_close(&mut self, room_sid: u32, code: u16) {
        let Some(&i) = self.clients.get(&room_sid) else {
            return;
        };
        let (t, client_sid) = (self.sessions[i].tunnel, self.sessions[i].client_sid);
        tunnel::close_stream_as(self, t, client_sid, frame::sendable(code), EndedBy::Node);
        if self.sessions[i].held {
            self.sessions[i].held = false;
            self.uplink_reserved -= 1;
        }
        self.check();
    }

    /// `dropUplink`: the node went away.
    pub fn drop_uplink(&mut self) {
        self.uplink = false;
        let registered: Vec<usize> = (0..self.tunnels.len())
            .filter(|&t| self.tunnels[t].registered)
            .collect();
        for t in registered {
            tunnel::uplink_dropped(self, t);
        }
        assert!(
            self.clients.is_empty(),
            "every stream closed with its tunnel"
        );
        for s in &mut self.sessions {
            s.held = false;
        }
        self.uplink_reserved = 0;
        self.check();
    }

    /// The tunnel client closed its socket (or the connection ended: 1006).
    pub fn tunnel_gone(&mut self, t: usize, code: u16) {
        tunnel::peer_gone(self, t, code);
        self.check();
    }

    /// The pending deadline of a session fired (`afterPending`).
    pub fn pending_timeout(&mut self, room_sid: u32) {
        let Some(&i) = self.clients.get(&room_sid) else {
            return;
        };
        if !self.sessions[i].closed && self.sessions[i].pending {
            self.end_session(i, TIMEOUT);
        }
        self.check();
    }

    /// `endSession` for a stream.
    pub fn end_session(&mut self, i: usize, code: u16) {
        let (t, client_sid) = (self.sessions[i].tunnel, self.sessions[i].client_sid);
        tunnel::end_stream(self, t, client_sid, code);
    }

    pub fn session(&self, room_sid: u32) -> &Session {
        self.sessions
            .iter()
            .rev()
            .find(|s| s.room_sid == room_sid)
            .expect("a session with that room SID")
    }

    pub fn take_uplink(&mut self) -> Vec<Ev> {
        std::mem::take(&mut self.uplink_out)
    }

    pub fn take_tunnel(&mut self, t: usize) -> Vec<Ev> {
        std::mem::take(&mut self.tunnels[t].out)
    }

    pub fn take_ends(&mut self) -> Vec<(Role, u16)> {
        std::mem::take(&mut *self.hooks.0.lock().unwrap())
    }

    pub fn live_sessions(&self) -> usize {
        self.clients.len()
    }

    /// The reservations every open stream holds, and none for what is closed.
    pub fn check(&self) {
        let mut held_up = 0;
        for (t, sock) in self.tunnels.iter().enumerate() {
            let open = sock.state.len();
            assert_eq!(
                sock.reserved, open,
                "tunnel {t}: one CLOSE reserved per open stream"
            );
            assert_eq!(
                sock.state.close_wire(),
                open as u64 * CLOSE_FRAME_WIRE,
                "tunnel {t}: closeWire"
            );
            if sock.closed {
                assert_eq!(open, 0, "tunnel {t}: a closed tunnel has no streams");
                assert!(
                    !sock.registered,
                    "tunnel {t}: a closed tunnel left the room"
                );
            }
            for (client_sid, st) in sock.state.streams() {
                let s = &self.sessions[st.session];
                assert!(!s.closed && s.client_sid == client_sid && s.room_sid == st.room_sid);
                assert_eq!(self.clients.get(&st.room_sid), Some(&st.session));
            }
        }
        for (i, s) in self.sessions.iter().enumerate() {
            if s.held {
                held_up += 1;
            }
            let live = self.clients.get(&s.room_sid) == Some(&i);
            assert_eq!(
                s.closed, !live,
                "session {i}: closed exactly when it left the room"
            );
            if s.closed {
                assert!(
                    s.tally_finished,
                    "session {i}: a closed stream's tally is finished"
                );
            }
        }
        if self.uplink {
            assert_eq!(
                self.uplink_reserved, held_up,
                "one uplink CLOSE reserved per held session"
            );
            for (i, s) in self.sessions.iter().enumerate() {
                assert_eq!(
                    s.held, !s.closed,
                    "session {i}: holds its uplink CLOSE exactly while live"
                );
            }
        }
        assert_eq!(
            self.active,
            self.clients
                .values()
                .filter(|&&i| !self.sessions[i].pending)
                .count()
        );
    }

    fn next_sid(&mut self) -> u32 {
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
}

impl TunnelRoom for ModelRoom {
    type Id = usize;
    type Session = usize;

    fn tunnel(&mut self, t: usize) -> &mut Tunnel<usize> {
        &mut self.tunnels[t].state
    }

    fn limits(&self) -> TunnelLimits {
        self.config.limits(&self.room)
    }

    fn now(&self) -> Instant {
        self.now
    }

    fn hooks(&self) -> &dyn Hooks {
        &self.hooks
    }

    fn uplink_online(&self) -> bool {
        self.uplink
    }

    fn tunnel_closed(&self, t: usize) -> bool {
        self.tunnels[t].closed
    }

    fn tunnel_control(&self, t: usize) -> bool {
        self.tunnels[t].control
    }

    fn tunnel_unacked(&self, t: usize) -> u64 {
        self.tunnels[t].sent - self.tunnels[t].acked
    }

    fn reserve_tunnel_close(&mut self, t: usize) -> bool {
        let sock = &mut self.tunnels[t];
        if sock.reserved >= sock.budget {
            return false;
        }
        sock.reserved += 1;
        true
    }

    fn unreserve_tunnel_close(&mut self, t: usize) {
        self.tunnels[t].reserved -= 1;
    }

    fn push_tunnel_close(&mut self, t: usize, frame: Vec<u8>) {
        let sock = &mut self.tunnels[t];
        sock.reserved -= 1;
        sock.sent += frame.len() as u64;
        sock.out.push(Ev::frame(&frame));
    }

    fn offer_tunnel_data(
        &mut self,
        t: usize,
        client_sid: u32,
        _session: &usize,
        payload: &[u8],
    ) -> Offered {
        if self.tunnels[t].refuse_offers {
            return Offered::Refused;
        }
        let mut buf = vec![0; frame::data_frame_len(payload.len())];
        frame::write_data_frame(&mut buf, client_sid, payload);
        let sock = &mut self.tunnels[t];
        sock.sent += buf.len() as u64;
        sock.out.push(Ev::frame(&buf));
        Offered::Queued {
            reached_cap: self.reach_cap_on_offer,
        }
    }

    fn shut_tunnel(&mut self, t: usize) {
        let sock = &mut self.tunnels[t];
        sock.closed = true;
        sock.armed = false;
        sock.registered = false;
    }

    fn close_tunnel_queue(&mut self, t: usize, code: u16) {
        self.tunnels[t].out.push(Ev::Closed(code));
    }

    fn check_client_account(&mut self, t: usize) -> bool {
        if self.tunnels[t].account_ok {
            return true;
        }
        self.tunnels[t].closed = true;
        self.hooks.on_end(Role::Tunnel, OFFLINE);
        self.tunnels[t].out.push(Ev::Closed(OFFLINE));
        false
    }

    fn register_tunnel(&mut self, t: usize) {
        self.tunnels[t].registered = true;
    }

    fn arm_tunnel(&mut self, t: usize) -> bool {
        self.tunnels[t].armed = true;
        if !self.tunnels[t].entitlement_ok {
            tunnel::fail(self, t, goat2_pen_proto::wire::close_code::RELAY_AUTH);
            return false;
        }
        true
    }

    fn admit(&mut self, control: bool) -> Result<(), u16> {
        self.admitted_control.push(control);
        if control { Ok(()) } else { self.admit }
    }

    fn reserve_uplink_session(&mut self) -> bool {
        if self.uplink_refuses {
            return false;
        }
        self.uplink_reserved += 2;
        true
    }

    fn unreserve_uplink_session(&mut self) {
        self.uplink_reserved -= 2;
    }

    fn make_pending_room_for(&mut self, t: usize) -> usize {
        let ip = self.tunnels[t].ip.clone();
        let cap = self.room.max_pending_per_node();
        let mut own = 0;
        loop {
            let pending: Vec<usize> = self
                .clients
                .values()
                .copied()
                .filter(|&i| self.sessions[i].pending)
                .collect();
            if pending.len() < cap {
                return own;
            }
            let mut by_source: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for i in pending {
                by_source
                    .entry(self.sessions[i].ip.clone())
                    .or_default()
                    .push(i);
            }
            let mut victims = by_source.get(&ip).cloned().unwrap_or_default();
            for list in by_source.values() {
                if list.len() > victims.len() {
                    victims = list.clone();
                }
            }
            let oldest = *victims
                .iter()
                .min_by_key(|&&i| self.sessions[i].order)
                .unwrap();
            if self.sessions[oldest].tunnel == t {
                own += 1;
            }
            self.end_session(oldest, CAPS);
        }
    }

    fn start_stream(&mut self, t: usize, client_sid: u32) -> Stream<usize> {
        let room_sid = self.next_sid();
        self.order += 1;
        let session = self.sessions.len();
        self.sessions.push(Session {
            room_sid,
            tunnel: t,
            client_sid,
            ip: self.tunnels[t].ip.clone(),
            control: self.tunnels[t].control,
            pending: true,
            closed: false,
            ended: None,
            held: true,
            order: self.order,
            pending_sent: 0,
            tally_finished: false,
        });
        self.clients.insert(room_sid, session);
        self.uplink_reserved -= 1;
        self.uplink_out
            .push(Ev::frame(&frame::open_frame(room_sid)));
        Stream { room_sid, session }
    }

    fn stream_data(&mut self, session: &usize, payload: &[u8]) {
        let i = *session;
        if !self.uplink {
            let (t, client_sid) = (self.sessions[i].tunnel, self.sessions[i].client_sid);
            tunnel::close_stream_as(self, t, client_sid, OFFLINE, EndedBy::Uplink);
            return;
        }
        if self.sessions[i].pending {
            self.sessions[i].pending_sent += 1;
            if self.sessions[i].pending_sent > 1 || payload.len() > FIRST_MESSAGE_MAX {
                self.end_session(i, TIMEOUT);
                return;
            }
        }
        let room_sid = self.sessions[i].room_sid;
        self.uplink_out.push(Ev::Data(room_sid, payload.to_vec()));
    }

    fn note_stream_end(&mut self, session: &usize, by: EndedBy, code: u16) {
        let s = &mut self.sessions[*session];
        if s.ended.is_none() {
            s.ended = Some((by, code));
        }
    }

    fn retire_stream(&mut self, session: &usize) {
        let i = *session;
        let s = &mut self.sessions[i];
        s.closed = true;
        let (room_sid, pending) = (s.room_sid, s.pending);
        if self.clients.get(&room_sid) == Some(&i) {
            self.clients.remove(&room_sid);
            if !pending {
                self.active -= 1;
            }
        }
    }

    fn finish_stream_tally(&mut self, t: usize, session: &usize) {
        let s = &mut self.sessions[*session];
        assert!(s.ended.is_some(), "the tally gets who ended the stream");
        s.tally_finished = true;
        let room_sid = s.room_sid;
        self.tunnels[t].tally_ended.push(room_sid);
    }

    fn send_stream_close(&mut self, session: &usize, code: u16) {
        let s = &mut self.sessions[*session];
        if !s.held {
            return;
        }
        s.held = false;
        if !self.uplink {
            return;
        }
        self.uplink_reserved -= 1;
        let room_sid = s.room_sid;
        self.uplink_out
            .push(Ev::frame(&frame::close_frame(room_sid, code)));
    }

    fn may_forward(&mut self, session: &usize, _n: usize) -> bool {
        if self.forward_allowed {
            return true;
        }
        self.end_session(*session, OVER_CAP);
        self.end_metered(OVER_CAP);
        false
    }

    fn finish_over_cap(&mut self) {
        self.over_cap_finished += 1;
        self.end_metered(OVER_CAP);
    }
}

impl ModelRoom {
    /// `overCap`: every metered (not control) session of the room ends with `code`.
    fn end_metered(&mut self, code: u16) {
        let metered: Vec<usize> = self
            .clients
            .values()
            .copied()
            .filter(|&i| !self.sessions[i].control)
            .collect();
        for i in metered {
            self.end_session(i, code);
        }
    }
}
