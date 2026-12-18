//! `serveAccountRoom` (`accountroom.go:141-388`): the checks before the upgrade, then one task per member that
//! authenticates it, joins its room and relays its frames until it ends.
//!
//! How sockets end, as coder/websocket ends them: a missed read or write deadline (auth, idle, write timeouts) drops
//! the connection without a close frame (`conn.go` `setupReadTimeout`, `setupWriteTimeout`), and so does an abort
//! (`CloseNow`: a slow member, [`super::AccountRooms::close`]); a refusal closes with a code and waits at most 5 s
//! for the peer's close (`close.go` `writeClose`, `waitCloseHandshake`); a peer's own close is answered.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, Stream, StreamExt};
use goat2_pen_proto::identity::{node_id, verify_ed25519};
use goat2_pen_proto::wire::close_code;
use hyper::body::Incoming;
use hyper::http::request::Parts;
use hyper::upgrade::{OnUpgrade, Upgraded};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rand::TryRngCore;
use rand::rngs::OsRng;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Role, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as WsError, Message, Utf8Bytes};

use super::handshake::{
    http_error, switching_protocols, upgrade_is_websocket, verify_client_request,
};
use super::ports::{AccountRoomHost, QueueBudget, RoomMeter, RoomQuota};
use super::registry::{AccountRooms, Member, Queue, Room, RoomKey, charge};
use super::{
    ACCOUNT_ROOM_ANSWER_LEN, ACCOUNT_ROOM_MESSAGE_MAX, ACCOUNT_ROOM_READ_LIMIT, READ_LIMIT_REASON,
    account_room_challenge_message, valid_account_id,
};
use crate::contract::CHALLENGE_LEN;
use crate::extensions::{EntitlementGate, EntitlementRefusal, Grant};
use crate::service::{Body, Peer};

type Ws = WebSocketStream<TokioIo<Upgraded>>;
type Sink = SplitSink<Ws, Message>;

/// coder/websocket bounds writing a close frame by 5 s and waiting for the peer's by another 5 s.
const CLOSE_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// The scopes any one of which lets an entitlement into an account room (`accountroom.go:381`).
const ACCOUNT_ROOM_SCOPES: [&str; 4] = [
    "relay",
    "account_room",
    "account-room",
    "relay:account_room",
];

/// Serves `/v1/account-room/<account_id>` (`serveAccountRoom`). `account_id` is the path segment
/// [`super::match_route`] returned. The relay must serve the connection with hyper's `with_upgrades`.
///
/// Before the upgrade, in Go's order: 400 "bad account id"; the entitlement refusals (403, see
/// `check_entitlement`); 426 "websocket upgrade required" unless the first Upgrade value is `websocket`; 429 "too
/// many sockets" when [`AccountRoomHost::reserve`] refuses; coder/websocket's handshake refusals (426, 405, 400).
/// Then it answers 101 and runs the member's session on its own task, which holds the socket reservation until
/// the socket ends.
pub async fn serve_account_room(
    rooms: &Arc<AccountRooms>,
    host: Arc<dyn AccountRoomHost>,
    gate: Arc<dyn EntitlementGate>,
    req: Request<Incoming>,
    peer: Peer,
    account_id: &str,
) -> Response<Body> {
    let (mut parts, _body) = req.into_parts();
    if !valid_account_id(account_id) {
        return http_error(StatusCode::BAD_REQUEST, "bad account id");
    }
    let grant = match check_entitlement(gate.as_ref(), &parts, peer, account_id) {
        Ok(grant) => grant,
        Err(msg) => return http_error(StatusCode::FORBIDDEN, msg),
    };
    if !upgrade_is_websocket(&parts.headers) {
        return http_error(StatusCode::UPGRADE_REQUIRED, "websocket upgrade required");
    }
    let Some(slot) = host.reserve(&gate.source_key(&parts, peer)) else {
        return http_error(StatusCode::TOO_MANY_REQUESTS, "too many sockets");
    };
    let key = match verify_client_request(&parts) {
        Ok(key) => key,
        Err(resp) => return *resp,
    };
    // coder/websocket answers 501 when the connection cannot be taken over (`accept.go`, no Hijacker).
    let Some(on_upgrade) = parts.extensions.remove::<OnUpgrade>() else {
        return http_error(StatusCode::NOT_IMPLEMENTED, "Not Implemented");
    };
    let session = Session {
        rooms: rooms.clone(),
        limits: host.limits().resolved(),
        origin: gate.request_origin(&parts, peer),
        account_id: account_id.to_owned(),
        host,
        gate,
        grant,
    };
    tokio::spawn(async move {
        if let Ok(upgraded) = on_upgrade.await {
            session.run(upgraded, slot.budget()).await;
        }
        // Go's deferred `unreserve` and `handlers.Done`: after every other cleanup of the session.
        drop(slot);
    });
    switching_protocols(&key)
}

/// `checkAccountRoomEntitlement` (`accountroom.go:363-388`): the verified grant, or the 403 text.
fn check_entitlement(
    gate: &dyn EntitlementGate,
    parts: &Parts,
    peer: Peer,
    account_id: &str,
) -> Result<Arc<dyn Grant>, &'static str> {
    if !gate.configured() {
        return Err("relay entitlement verifier not configured");
    }
    let token = gate.token(parts);
    if token.is_empty() {
        return Err("relay entitlement required");
    }
    let grant = gate.verify(parts, peer, &token).map_err(|e| match e {
        EntitlementRefusal::Revoked => "relay entitlement revoked",
        EntitlementRefusal::Invalid => "invalid relay entitlement",
    })?;
    if !grant.can_relay() {
        return Err("relay disabled for entitlement");
    }
    if !grant.allows_scope(&ACCOUNT_ROOM_SCOPES) {
        return Err("entitlement scope denied");
    }
    if grant.account_id() != account_id {
        return Err("entitlement account mismatch");
    }
    Ok(grant)
}

struct Session {
    rooms: Arc<AccountRooms>,
    host: Arc<dyn AccountRoomHost>,
    gate: Arc<dyn EntitlementGate>,
    grant: Arc<dyn Grant>,
    limits: crate::contract::Limits,
    origin: String,
    account_id: String,
}

enum Inbound {
    Binary(Bytes),
    Text(Utf8Bytes),
}

enum ReadFail {
    /// The peer sent a close frame (answered when the socket is dropped).
    Closed,
    /// The message passed [`ACCOUNT_ROOM_READ_LIMIT`].
    TooBig,
    /// A text message that is not UTF-8 (coder/websocket does not check; Go then sees a text that is not "ping").
    BadText,
    /// The connection or the framing broke.
    Broken,
}

/// The next text or binary message (`ws.Read`); pings are answered by tungstenite and skipped.
async fn read_data<S>(ws: &mut S) -> Result<Inbound, ReadFail>
where
    S: Stream<Item = Result<Message, WsError>> + Unpin,
{
    loop {
        match ws.next().await {
            Some(Ok(Message::Binary(b))) => return Ok(Inbound::Binary(b)),
            Some(Ok(Message::Text(t))) => return Ok(Inbound::Text(t)),
            Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Frame(_))) => continue,
            Some(Ok(Message::Close(_))) => return Err(ReadFail::Closed),
            Some(Err(WsError::Capacity(_))) => return Err(ReadFail::TooBig),
            Some(Err(WsError::Utf8(_))) => return Err(ReadFail::BadText),
            Some(Err(_)) | None => return Err(ReadFail::Broken),
        }
    }
}

/// Reads until the peer's close or the end, flushing our close answer on the way (bounded).
async fn finish(ws: &mut Ws) {
    let _ = timeout(CLOSE_HANDSHAKE_TIMEOUT, async {
        while let Some(Ok(_)) = ws.next().await {}
    })
    .await;
}

/// `ws.Close(code, reason)`: send the close frame, then wait for the peer's.
async fn close_handshake(ws: &mut Ws, code: u16, reason: &str) {
    let frame = CloseFrame {
        code: code.into(),
        reason: Utf8Bytes::from(reason.to_owned()),
    };
    if let Ok(Ok(())) = timeout(
        CLOSE_HANDSHAKE_TIMEOUT,
        ws.send(Message::Close(Some(frame))),
    )
    .await
    {
        finish(ws).await;
    }
}

enum Expiry {
    Never,
    Passed,
    In(Duration),
}

/// The live expiry of an entitlement (`accountroom.go:250-266`): `ExpiresAt + skew - now`. A deadline past what
/// `SystemTime` holds never arrives.
fn expiry(expires_at: i64, skew: Duration, now: SystemTime) -> Expiry {
    let Ok(secs) = u64::try_from(expires_at) else {
        return Expiry::Never;
    };
    if secs == 0 {
        return Expiry::Never;
    }
    let Some(deadline) = UNIX_EPOCH
        .checked_add(Duration::from_secs(secs))
        .and_then(|t| t.checked_add(skew))
    else {
        return Expiry::Never;
    };
    match deadline.duration_since(now) {
        Ok(rem) if !rem.is_zero() => Expiry::In(rem),
        _ => Expiry::Passed,
    }
}

/// Aborts a helper task when the session ends.
struct AbortOnDrop<T>(Option<JoinHandle<T>>);

impl<T> AbortOnDrop<T> {
    async fn join(&mut self) -> Option<T> {
        self.0.take()?.await.ok()
    }
}

impl<T> Drop for AbortOnDrop<T> {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            h.abort();
        }
    }
}

/// Go's deferred `peer.closeNow(); s.leaveAccountRoom(rm, peer)`.
struct Leave<'a> {
    rooms: &'a AccountRooms,
    room: Arc<Room>,
    member: Arc<Member>,
}

impl Drop for Leave<'_> {
    fn drop(&mut self) {
        self.member.close_now();
        self.rooms.leave(&self.room, &self.member);
    }
}

impl Session {
    async fn run(self, upgraded: Upgraded, budget: Arc<dyn QueueBudget>) {
        let config = WebSocketConfig::default()
            .max_message_size(Some(ACCOUNT_ROOM_READ_LIMIT))
            .max_frame_size(Some(ACCOUNT_ROOM_READ_LIMIT));
        let mut ws =
            WebSocketStream::from_raw_socket(TokioIo::new(upgraded), Role::Server, Some(config))
                .await;

        // The 32-byte challenge and the 128-byte answer, both within AuthTimeout.
        let mut challenge = [0u8; CHALLENGE_LEN];
        if OsRng.try_fill_bytes(&mut challenge).is_err() {
            return;
        }
        let auth = timeout(self.limits.auth_timeout, async {
            if ws
                .send(Message::Binary(Bytes::copy_from_slice(&challenge)))
                .await
                .is_err()
            {
                return None;
            }
            Some(read_data(&mut ws).await)
        })
        .await;
        let answer = match auth {
            // Deadline passed or the challenge could not be written: coder/websocket drops the connection.
            Err(_) | Ok(None) | Ok(Some(Err(ReadFail::Broken))) => return,
            Ok(Some(Err(ReadFail::Closed))) => return finish(&mut ws).await,
            Ok(Some(Err(ReadFail::TooBig))) => {
                return close_handshake(&mut ws, close_code::MESSAGE_TOO_BIG, READ_LIMIT_REASON)
                    .await;
            }
            Ok(Some(Ok(Inbound::Binary(b)))) if b.len() == ACCOUNT_ROOM_ANSWER_LEN => b,
            Ok(Some(Ok(_) | Err(ReadFail::BadText))) => {
                return close_handshake(&mut ws, close_code::RELAY_AUTH, "").await;
            }
        };
        let mut sign_pub = [0u8; 32];
        sign_pub.copy_from_slice(&answer[..32]);
        let mut room_tag = [0u8; 32];
        room_tag.copy_from_slice(&answer[96..ACCOUNT_ROOM_ANSWER_LEN]);
        let message = account_room_challenge_message(&self.origin, &self.account_id, &challenge);
        if verify_ed25519(&sign_pub, &message, &answer[32..96]).is_err() {
            return close_handshake(&mut ws, close_code::RELAY_AUTH, "").await;
        }
        let bound = self.grant.node_id();
        if !bound.is_empty() && node_id(&sign_pub) != bound {
            return close_handshake(&mut ws, close_code::RELAY_AUTH, "entitlement node mismatch")
                .await;
        }

        // Dropped in reverse: the quota, then the meter, after the member has left (Go's defer order).
        let meter = self
            .host
            .attach_meter(&self.account_id, self.grant.as_ref());
        let quota = self
            .host
            .attach_quota(&self.account_id, self.grant.as_ref());
        let (member, queue) = Member::new(sign_pub, self.grant.clone(), budget);

        let _expiry = match expiry(self.grant.expires_at(), self.gate.skew(), self.gate.now()) {
            Expiry::Never => None,
            Expiry::Passed => return close_handshake(&mut ws, close_code::RELAY_AUTH, "").await,
            Expiry::In(rem) => {
                let m = member.clone();
                Some(AbortOnDrop(Some(tokio::spawn(async move {
                    tokio::time::sleep(rem).await;
                    m.close_with(close_code::RELAY_AUTH, "");
                }))))
            }
        };

        let key = RoomKey {
            account_id: self.account_id.clone(),
            room_tag,
        };
        let (room, snapshots) = match self.rooms.join(key, &member, self.gate.as_ref()) {
            Ok(joined) => joined,
            Err(code) => return close_handshake(&mut ws, code, "").await,
        };
        let _leave = Leave {
            rooms: &self.rooms,
            room: room.clone(),
            member: member.clone(),
        };
        // Re-check revocation now that the member is in the room, so a concurrent kick cannot miss it.
        if self.gate.is_revoked(self.grant.as_ref()) {
            member.close_with(close_code::RELAY_AUTH, "");
            return close_handshake(&mut ws, close_code::RELAY_AUTH, "").await;
        }

        let (sink, mut stream) = ws.split();
        let mut writer = AbortOnDrop(Some(tokio::spawn(write_loop(
            member.clone(),
            queue,
            sink,
            self.limits.write_timeout,
        ))));
        let mut signal = member.subscribe();
        let peer_closed = self
            .pump(
                &room,
                &member,
                &mut stream,
                snapshots,
                meter.as_deref(),
                quota.as_deref(),
            )
            .await;

        // Go's deferred writer cleanup: abort unless a graceful close is set, let the writer stop, then close.
        if member.state().code == 0 {
            member.close_now();
        }
        let sink = writer.join().await;
        let st = member.state();
        if let Some(Ok(mut ws)) = sink.map(|sink| stream.reunite(sink)) {
            if st.code != 0 && !st.aborted {
                tokio::select! {
                    () = close_handshake(&mut ws, st.code, st.reason) => {}
                    () = member.aborted(&mut signal) => {}
                }
            } else if peer_closed {
                finish(&mut ws).await;
            }
        }
        member.close_now();
    }

    /// The replay of the room's cache, then the read loop. Returns whether the peer closed the socket.
    async fn pump(
        &self,
        room: &Room,
        member: &Member,
        stream: &mut SplitStream<Ws>,
        snapshots: Vec<Bytes>,
        meter: Option<&dyn RoomMeter>,
        quota: Option<&dyn RoomQuota>,
    ) -> bool {
        let mut signal = member.subscribe();
        for snap in snapshots {
            if !charge(meter, snap.len()) {
                member.close_with(close_code::OVER_CAP, "");
                return false;
            }
            if !member.send(Message::Binary(snap)) {
                member.close_with(close_code::TIMEOUT, "");
                return false;
            }
        }
        loop {
            let read = tokio::select! {
                biased;
                () = member.closed(&mut signal) => return false,
                read = timeout(self.limits.idle_timeout, read_data(stream)) => read,
            };
            let inbound = match read {
                // IdleTimeout: coder/websocket drops the connection.
                Err(_) | Ok(Err(ReadFail::Broken)) => return false,
                Ok(Err(ReadFail::Closed)) => return true,
                Ok(Err(ReadFail::TooBig)) => {
                    member.close_with(close_code::MESSAGE_TOO_BIG, READ_LIMIT_REASON);
                    return false;
                }
                Ok(Err(ReadFail::BadText)) => {
                    member.close_with(close_code::UNSUPPORTED_DATA, "");
                    return false;
                }
                Ok(Ok(inbound)) => inbound,
            };
            match inbound {
                Inbound::Text(t) if t.as_str() == "ping" => {
                    if !member.send(Message::text("pong")) {
                        return false;
                    }
                }
                Inbound::Text(_) => {
                    member.close_with(close_code::UNSUPPORTED_DATA, "");
                    return false;
                }
                Inbound::Binary(b) if b.is_empty() || b.len() > ACCOUNT_ROOM_MESSAGE_MAX => {
                    member.close_with(close_code::MESSAGE_TOO_BIG, "");
                    return false;
                }
                Inbound::Binary(b) => {
                    if let Err(code) = self.rooms.broadcast(room, member, b, meter, quota) {
                        member.close_with(code, "");
                        return false;
                    }
                }
            }
        }
    }
}

/// The member's writer (`accountroom.go:284-310`): writes queued frames in order, each within WriteTimeout, and
/// gives back each frame's budget after its write. Stops when the member closes (the session then sends any close
/// frame) or a write fails (the member is aborted). Dropping the queue gives back what is still in it.
async fn write_loop(
    member: Arc<Member>,
    mut queue: Queue,
    mut sink: Sink,
    write_timeout: Duration,
) -> Sink {
    let mut signal = member.subscribe();
    loop {
        let msg = tokio::select! {
            biased;
            () = member.closed(&mut signal) => return sink,
            msg = queue.recv() => match msg {
                Some(msg) => msg,
                None => return sink,
            },
        };
        let wrote = tokio::select! {
            biased;
            () = member.aborted(&mut signal) => false,
            r = timeout(write_timeout, sink.send(msg.msg)) => matches!(r, Ok(Ok(()))),
        };
        queue.release(msg.cost);
        if !wrote {
            member.close_now();
            return sink;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn p3d_expiry_is_expires_at_plus_skew_minus_now() {
        let now = UNIX_EPOCH + Duration::from_secs(1000);
        let skew = Duration::from_secs(300);
        assert!(matches!(expiry(0, skew, now), Expiry::Never));
        assert!(matches!(expiry(-5, skew, now), Expiry::Never));
        assert!(matches!(
            expiry(i64::MAX, Duration::MAX, now),
            Expiry::Never
        ));
        assert!(matches!(expiry(1000, skew, now), Expiry::In(d) if d == skew));
        assert!(matches!(expiry(700, skew, now), Expiry::Passed));
        assert!(matches!(expiry(699, skew, now), Expiry::Passed));
        assert!(matches!(expiry(701, skew, now), Expiry::In(d) if d == Duration::from_secs(1)));
    }
}
