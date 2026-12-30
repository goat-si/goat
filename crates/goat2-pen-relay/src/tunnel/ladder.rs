//! [`TunnelRoom`] runs under the room lock. Release borrows between steps because eviction and deadlines can
//! reenter the same tunnel. See `tunnel.go` and
//! `relayserver.go:1886-1906,2048-2067,2041-2043,2118-2124,1242-1249` for forwarding and teardown order.

use std::time::Instant;

use goat2_pen_proto::wire::close_code::{CAPS, OFFLINE, RELAY_PROTOCOL, TIMEOUT};

use super::TunnelLimits;
use super::frame::{self, CLOSE_FRAME_WIRE, Inbound};
use super::state::{Stream, Tunnel};
use crate::contract::{RELAY_HEADROOM, SOCKET_WINDOW};
use crate::hooks::{Hooks, Role};

/// The close code `Close` marks sessions with (`websocket.StatusGoingAway`).
pub const GOING_AWAY: u16 = 1001;

/// Who ended a session, as the traffic log writes it (Go's `endedBy`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndedBy {
    /// The tunnel client closed the stream or its tunnel.
    Client,
    /// The node closed the stream.
    Node,
    /// The relay ended it (a limit, a protocol error, a shutdown).
    Relay,
    /// The node's uplink went away.
    Uplink,
}

impl EndedBy {
    pub const fn as_str(self) -> &'static str {
        match self {
            EndedBy::Client => "client",
            EndedBy::Node => "node",
            EndedBy::Relay => "relay",
            EndedBy::Uplink => "uplink",
        }
    }
}

/// What the tunnel's queue did with a DATA frame (`offerTunnelFrameWith`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offered {
    /// The budget or the source's share refused it: the stream ends 4408.
    Refused,
    /// Queued; the `beforePush` charge (`chargeForwarded`) reported whether the account just reached its cap.
    Queued { reached_cap: bool },
}

/// Keep socket IDs and session handles valid while referenced, even after closure. All calls hold the room lock.
pub trait TunnelRoom {
    type Id: Copy;
    type Session: Clone;

    /// The tunnel part of a tunnel socket.
    fn tunnel(&mut self, t: Self::Id) -> &mut Tunnel<Self::Session>;
    /// The tunnel settings as they are now (Go reads them from `Server` on every call).
    fn limits(&self) -> TunnelLimits;
    /// The traffic clock (`rm.srv.traffic.clock()`), read for each bucket refill.
    fn now(&self) -> Instant;
    /// The relay's observers (`rm.srv.Hooks`).
    fn hooks(&self) -> &dyn Hooks;
    /// `rm.uplink != nil`.
    fn uplink_online(&self) -> bool;

    /// `t.closed`.
    fn tunnel_closed(&self, t: Self::Id) -> bool;
    /// `t.control`: the tunnel declared a control channel, so its streams are never metered.
    fn tunnel_control(&self, t: Self::Id) -> bool;
    /// `t.sent - t.acked`: wire bytes written toward the tunnel client and not yet acknowledged.
    fn tunnel_unacked(&self, t: Self::Id) -> u64;
    /// `t.out.reserve(sessionFrameCost)`: charge one CLOSE frame to the tunnel's queue and its budgets ahead.
    fn reserve_tunnel_close(&mut self, t: Self::Id) -> bool;
    /// `t.out.unreserve(sessionFrameCost)`.
    fn unreserve_tunnel_close(&mut self, t: Self::Id);
    /// `t.out.pushReserved(f, sessionFrameCost)` and `t.sent += len(f)`: queue a CLOSE frame from its reservation.
    fn push_tunnel_close(&mut self, t: Self::Id, frame: Vec<u8>);
    /// Queue with client SID but account and tally by room SID. Advance `t.sent` by wire length only on success.
    fn offer_tunnel_data(
        &mut self,
        t: Self::Id,
        client_sid: u32,
        session: &Self::Session,
        payload: &[u8],
    ) -> Offered;
    /// The start of `closeTunnelWithUplinkCode`: `t.closed = true`, stop the idle, entitlement and JWT expiry
    /// timers, and `delete(rm.tunnels, t)`.
    fn shut_tunnel(&mut self, t: Self::Id);
    /// `t.out.close(code)`: close the tunnel socket's queue, and so the socket, with a code.
    fn close_tunnel_queue(&mut self, t: Self::Id, code: u16);

    /// Close with 4404 and return false on tenant mismatch.
    fn check_client_account(&mut self, t: Self::Id) -> bool;
    /// `rm.tunnels[t] = struct{}{}`: the room closes it when its uplink drops ([`uplink_dropped`]).
    fn register_tunnel(&mut self, t: Self::Id);
    /// `armIdle`, `armJWTExpiry`, then `armEntitlementExpiry`, whose false (an expired entitlement already failed
    /// the socket 4403) is the answer.
    fn arm_tunnel(&mut self, t: Self::Id) -> bool;

    /// `rm.admit(control)`: whether the account may open a session, else the close code.
    fn admit(&mut self, control: bool) -> Result<(), u16>;
    /// Reserve OPEN and CLOSE only if both fit the queue and outstanding bytes plus reservations fit
    /// `SocketWindow + RelayHeadroom` (`tunnel.go:169`).
    fn reserve_uplink_session(&mut self) -> bool;
    /// `up.out.unreserve(2 * sessionFrameCost)`.
    fn unreserve_uplink_session(&mut self);
    /// `makePendingRoomFor(t.ip, t)`: end pending sessions 4429 past the per-node pending cap (a stream of a tunnel
    /// through [`end_stream`]) and answer how many of them were streams of `t`.
    fn make_pending_room_for(&mut self, t: Self::Id) -> usize;
    /// Create a pending client sharing tunnel source, queue, budget and control flag (`tunnel.go:182-210`).
    /// Track both queues by room SID, arm the deadline and send OPEN from the uplink reservation. The tunnel
    /// inserts the stream and accounts for its own CLOSE.
    fn start_stream(&mut self, t: Self::Id, client_sid: u32) -> Stream<Self::Session>;

    /// `onClientData(st, payload)`: a DATA frame of an open stream, as a client's binary message.
    fn stream_data(&mut self, session: &Self::Session, payload: &[u8]);
    /// Record only the first end reason, even after [`TunnelRoom::retire_stream`] (`tunnel.go:250-252`).
    fn note_stream_end(&mut self, session: &Self::Session, by: EndedBy, code: u16);
    /// The session part of `closeTunnelStream`: `st.closed = true`, stop the pending deadline, `removeClient`,
    /// `st.endedAt = now`.
    fn retire_stream(&mut self, session: &Self::Session);
    /// `finishTunnelStreamTally(st)`: hand the session's tally its times and end, end it on the uplink's and the
    /// tunnel's queues, release it.
    fn finish_stream_tally(&mut self, t: Self::Id, session: &Self::Session);
    /// `rm.sendClose(st, code)`: the CLOSE toward the uplink from the session's reservation, if it still holds one on
    /// the current uplink.
    fn send_stream_close(&mut self, session: &Self::Session, code: u16);
    /// `rm.mayForward(st, n)`: the account's metering and quota gate on forwarding `n` bytes to the session.
    fn may_forward(&mut self, session: &Self::Session, n: usize) -> bool;
    /// `rm.finishOverCap()`, after a charge reached the account's cap.
    fn finish_over_cap(&mut self);
}

fn session_of<R: TunnelRoom>(rm: &mut R, t: R::Id, client_sid: u32) -> Option<R::Session> {
    rm.tunnel(t)
        .streams
        .get(&client_sid)
        .map(|st| st.session.clone())
}

/// `acceptTunnel`: admit a tunnel socket into its room, or close it 4404 when the node is offline. False means the
/// socket is closed (or was already).
pub fn accept<R: TunnelRoom>(rm: &mut R, t: R::Id) -> bool {
    if rm.tunnel_closed(t) {
        return false;
    }
    if !rm.uplink_online() {
        rm.shut_tunnel(t);
        rm.hooks().on_end(Role::Tunnel, OFFLINE);
        rm.close_tunnel_queue(t, OFFLINE);
        return false;
    }
    if !rm.check_client_account(t) {
        return false;
    }
    *rm.tunnel(t) = Tunnel::new();
    rm.register_tunnel(t);
    rm.arm_tunnel(t)
}

/// `onTunnelFrame`: one binary message from the tunnel client.
pub fn on_frame<R: TunnelRoom>(rm: &mut R, t: R::Id, b: &[u8]) {
    match frame::decode(b) {
        Inbound::Malformed => close(rm, t, RELAY_PROTOCOL, EndedBy::Relay, true),
        Inbound::Open { client_sid } => open_stream(rm, t, client_sid),
        Inbound::Data {
            client_sid,
            payload,
        } => {
            if let Some(session) = session_of(rm, t, client_sid) {
                rm.stream_data(&session, payload);
            }
        }
        Inbound::Close { client_sid, code } => {
            let Some(session) = session_of(rm, t, client_sid) else {
                return;
            };
            rm.note_stream_end(&session, EndedBy::Client, code);
            close_stream(rm, t, client_sid, frame::sendable(code), false);
            if rm.uplink_online() {
                rm.send_stream_close(&session, frame::uplink_code(code));
            }
        }
    }
}

/// `openTunnelStream`: admit one logical stream for a client SID. Every CLOSE frame the tunnel may owe is reserved
/// on its queue before the stream is admitted or refused, so a refusal or a teardown always fits.
pub fn open_stream<R: TunnelRoom>(rm: &mut R, t: R::Id, client_sid: u32) {
    if client_sid == 0 || rm.tunnel(t).streams.contains_key(&client_sid) {
        close(rm, t, RELAY_PROTOCOL, EndedBy::Relay, true);
        return;
    }
    if !rm.uplink_online() {
        close(rm, t, OFFLINE, EndedBy::Uplink, false);
        return;
    }
    let limits = rm.limits();
    let now = rm.now();
    if !rm
        .tunnel(t)
        .open_bucket
        .take(now, limits.opens_per_sec, limits.open_burst)
    {
        close(rm, t, CAPS, EndedBy::Relay, true);
        return;
    }
    let pending_wire = rm.tunnel_unacked(t) + rm.tunnel(t).close_wire + CLOSE_FRAME_WIRE;
    if pending_wire > (SOCKET_WINDOW + RELAY_HEADROOM) as u64 || !rm.reserve_tunnel_close(t) {
        close(rm, t, CAPS, EndedBy::Relay, true);
        return;
    }
    if rm.tunnel(t).streams.len() >= limits.max_streams {
        reject_stream_reserved(rm, t, client_sid, CAPS);
        return;
    }
    let control = rm.tunnel_control(t);
    if let Err(code) = rm.admit(control) {
        reject_stream_reserved(rm, t, client_sid, code);
        return;
    }
    if !rm.reserve_uplink_session() {
        reject_stream_reserved(rm, t, client_sid, CAPS);
        return;
    }
    let evicted_own = rm.make_pending_room_for(t);
    for _ in 0..evicted_own {
        if !consume_reject(rm, t) {
            rm.unreserve_uplink_session();
            rm.unreserve_tunnel_close(t);
            close(rm, t, CAPS, EndedBy::Relay, true);
            return;
        }
    }
    let stream = rm.start_stream(t, client_sid);
    let tunnel = rm.tunnel(t);
    tunnel.close_wire += CLOSE_FRAME_WIRE;
    tunnel.streams.insert(client_sid, stream);
}

/// `consumeTunnelReject`: take one token from the rejected-open bucket (rate 1/s, burst `MaxTunnelRejectedOpens`).
fn consume_reject<R: TunnelRoom>(rm: &mut R, t: R::Id) -> bool {
    let burst = rm.limits().max_rejected_opens as f64;
    let now = rm.now();
    rm.tunnel(t)
        .reject_bucket
        .take(now, super::DEFAULT_TUNNEL_REJECTED_OPENS_PER_SEC, burst)
}

/// `rejectTunnelStreamReserved`: refuse one stream with a CLOSE frame from the reservation `open_stream` made, or
/// close the tunnel 4429 once refusals have emptied the rejected-open bucket.
fn reject_stream_reserved<R: TunnelRoom>(rm: &mut R, t: R::Id, client_sid: u32, code: u16) {
    if !consume_reject(rm, t) {
        rm.unreserve_tunnel_close(t);
        close(rm, t, CAPS, EndedBy::Relay, true);
        return;
    }
    rm.hooks().on_end(Role::Client, code);
    if rm.tunnel_closed(t) {
        rm.unreserve_tunnel_close(t);
        return;
    }
    rm.push_tunnel_close(t, frame::close_frame(client_sid, code));
}

/// `closeTunnelStream`: end one stream, then either send its reserved CLOSE to the tunnel client (`notify_tunnel`,
/// and the tunnel still open) or give the reservation back. Nothing happens for a client SID with no open stream.
pub fn close_stream<R: TunnelRoom>(
    rm: &mut R,
    t: R::Id,
    client_sid: u32,
    code: u16,
    notify_tunnel: bool,
) {
    let Some(stream) = rm.tunnel(t).streams.remove(&client_sid) else {
        return;
    };
    rm.retire_stream(&stream.session);
    rm.note_stream_end(&stream.session, EndedBy::Relay, code);
    rm.finish_stream_tally(t, &stream.session);
    rm.hooks().on_end(Role::Client, code);
    rm.tunnel(t).close_wire -= CLOSE_FRAME_WIRE;
    if notify_tunnel && !rm.tunnel_closed(t) {
        rm.push_tunnel_close(t, frame::close_frame(client_sid, code));
    } else {
        rm.unreserve_tunnel_close(t);
    }
}

/// Preserve the first end reason and notify the client. Node closure releases the uplink reservation. Missing
/// uplink ends DATA with 4404.
pub fn close_stream_as<R: TunnelRoom>(
    rm: &mut R,
    t: R::Id,
    client_sid: u32,
    code: u16,
    by: EndedBy,
) {
    if let Some(session) = session_of(rm, t, client_sid) {
        rm.note_stream_end(&session, by, code);
    }
    close_stream(rm, t, client_sid, code, true);
}

/// `endSession` for a stream: [`close_stream`] telling the tunnel client, then the CLOSE toward the uplink.
pub fn end_stream<R: TunnelRoom>(rm: &mut R, t: R::Id, client_sid: u32, code: u16) {
    let Some(session) = session_of(rm, t, client_sid) else {
        return;
    };
    close_stream(rm, t, client_sid, code, true);
    if rm.uplink_online() {
        rm.send_stream_close(&session, code);
    }
}

/// `closeTunnel`: tear down a tunnel socket and all its streams with one code.
pub fn close<R: TunnelRoom>(rm: &mut R, t: R::Id, code: u16, by: EndedBy, notify_uplink: bool) {
    close_with_uplink_code(rm, t, code, code, by, notify_uplink);
}

/// Close the tunnel and all streams without per-stream client notices. Preserve prior end reasons and optionally
/// send `uplink_code` per stream to an online node.
pub fn close_with_uplink_code<R: TunnelRoom>(
    rm: &mut R,
    t: R::Id,
    close_code: u16,
    uplink_code: u16,
    by: EndedBy,
    notify_uplink: bool,
) {
    if rm.tunnel_closed(t) {
        return;
    }
    rm.shut_tunnel(t);
    let client_sids: Vec<u32> = rm.tunnel(t).streams.keys().copied().collect();
    for client_sid in client_sids {
        let Some(session) = session_of(rm, t, client_sid) else {
            continue;
        };
        rm.note_stream_end(&session, by, close_code);
        close_stream(rm, t, client_sid, close_code, false);
        if notify_uplink && rm.uplink_online() {
            rm.send_stream_close(&session, uplink_code);
        }
    }
    rm.tunnel(t).streams.clear();
    rm.hooks().on_end(Role::Tunnel, close_code);
    rm.close_tunnel_queue(t, close_code);
}

/// After promotion and quota charge, forward DATA with the client SID. Window overflow or queue refusal ends the
/// stream with 4408.
pub fn forward<R: TunnelRoom>(rm: &mut R, t: R::Id, client_sid: u32, payload: &[u8]) {
    let Some(session) = session_of(rm, t, client_sid) else {
        return;
    };
    let wire_len = frame::data_frame_len(payload.len()) as u64;
    if rm.tunnel_unacked(t) + wire_len > SOCKET_WINDOW as u64 {
        end_stream(rm, t, client_sid, TIMEOUT);
        return;
    }
    if !rm.may_forward(&session, payload.len()) {
        return;
    }
    match rm.offer_tunnel_data(t, client_sid, &session, payload) {
        Offered::Refused => end_stream(rm, t, client_sid, TIMEOUT),
        Offered::Queued { reached_cap } => {
            if reached_cap {
                rm.finish_over_cap();
            }
        }
    }
}

/// `fail` for a tunnel socket (an idle or expiry timer, a bad ACK, a message over the limit): close it, telling the
/// uplink about each stream.
pub fn fail<R: TunnelRoom>(rm: &mut R, t: R::Id, code: u16) {
    close(rm, t, code, EndedBy::Relay, true);
}

/// `closeSock` for a tunnel socket (an owner conflict, a revocation, an account over its cap): close it, telling the
/// uplink about each stream while it is online.
pub fn close_sock<R: TunnelRoom>(rm: &mut R, t: R::Id, code: u16) {
    let notify = rm.uplink_online();
    close(rm, t, code, EndedBy::Relay, notify);
}

/// `dropUplink` for each registered tunnel: the node went away, so the tunnel closes 4404 and nothing is sent
/// toward the (gone) uplink. The room calls it after clearing its uplink.
pub fn uplink_dropped<R: TunnelRoom>(rm: &mut R, t: R::Id) {
    close(rm, t, OFFLINE, EndedBy::Uplink, false);
}

/// `peerGone` for a tunnel socket: the client closed it (or its connection ended, `code` 1006). The streams end with
/// `sendable(code)` and the uplink hears the client's code when it is in 1000-4999, else 1000.
pub fn peer_gone<R: TunnelRoom>(rm: &mut R, t: R::Id, code: u16) {
    if rm.tunnel_closed(t) {
        return;
    }
    close_with_uplink_code(
        rm,
        t,
        frame::sendable(code),
        frame::uplink_code(code),
        EndedBy::Client,
        true,
    );
}

/// `Close` with a traffic log, before it aborts the sockets: every open stream nobody ended yet is marked ended by
/// the relay with 1001.
pub fn note_going_away<R: TunnelRoom>(rm: &mut R, t: R::Id) {
    let sessions: Vec<R::Session> = rm
        .tunnel(t)
        .streams
        .values()
        .map(|st| st.session.clone())
        .collect();
    for session in sessions {
        rm.note_stream_end(&session, EndedBy::Relay, GOING_AWAY);
    }
}
