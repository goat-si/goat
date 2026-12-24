//! The revocation endpoints and the policy's revoke: `POST /revocations/push`, the resumable
//! `GET /revocations/stream` (NDJSON, or SSE when asked), the admin and stream bearer checks, and `revokeJWTWithEvent`,
//! which records, fans out, revokes entitlements and kicks sockets.
//!
//! Ports: `pen/internal/relayserver/revocation.go` (`revokeJWTWithEvent`, `authorizeBearerToken`, `authorizeAdmin`,
//! `authorizeStream`, `handleRevocationPush`, `parseCursorString`, `parseResumeCursor`, `formatStreamCursor`,
//! `handleRevocationStream`, `IsJWTRevoked`, `IsJWTRevokedAt`).

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use goat2_pen_proto::strictjson::Value;
use hyper::body::Body as HttpBody;
use hyper::header::HeaderMap;
use hyper::{Method, Request, Response};
use subtle::ConstantTimeEq as _;
use tokio::sync::{mpsc, watch};

use super::Token;
use super::core::Policy;
use super::gojson;
use super::gostr::trim;
use super::gotime::GoTime;
use super::http::{ReadError, Reply, header, query_get, read_capped};
use super::jwt::extract_revocation_control_bearer_token;
use super::revocation::{
    CODE_REVOKED, DEFAULT_REVOCATION_SUB_BUF, MAX_REVOCATION_BODY_BYTES,
    REVOCATION_REASON_ACCOUNT_DELETED, RevocationError, RevocationEvent, Revocations, Subscription,
    normalize_revocation_event,
};
use super::sockets::SocketKicks;
use crate::clock::Clock;
use crate::service::Body;

/// `parseCursorString`: `<epoch>:<id>` or `<id>`; anything else is no cursor.
pub fn parse_cursor(raw: &str) -> (String, u64) {
    let raw = trim(raw);
    if raw.is_empty() {
        return (String::new(), 0);
    }
    if let Some((ep, id)) = raw.split_once(':') {
        return match parse_uint(trim(id)) {
            Some(n) => (trim(ep).to_owned(), n),
            None => (String::new(), 0),
        };
    }
    (String::new(), parse_uint(raw).unwrap_or(0))
}

/// `strconv.ParseUint(s, 10, 64)`: digits only (a leading `+` is refused).
fn parse_uint(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `formatStreamCursor`.
pub fn format_cursor(epoch: &str, id: u64) -> String {
    if epoch.is_empty() {
        id.to_string()
    } else {
        format!("{epoch}:{id}")
    }
}

/// `parseResumeCursor`: `Last-Event-ID`, else the `after` query parameter.
pub fn parse_resume_cursor(headers: &HeaderMap, query: Option<&str>) -> (String, u64) {
    let last = super::gostr::lossy(header(headers, "last-event-id"));
    if !trim(&last).is_empty() {
        return parse_cursor(&last);
    }
    let after = super::gostr::lossy(&query_get(query, "after"));
    if !trim(&after).is_empty() {
        return parse_cursor(&after);
    }
    (String::new(), 0)
}

/// `authorizeBearerToken`: 404 when `expected` is unset, 401 without a well-formed bearer token, 403 when it differs
/// (compared in constant time).
pub fn authorize_bearer(headers: &HeaderMap, expected: &Token) -> Result<(), Box<Response<Body>>> {
    if !expected.is_set() {
        return Err(Box::new(Reply::new().error(404, "not found")));
    }
    let tok = match extract_revocation_control_bearer_token(headers) {
        Ok(Some(t)) => t,
        _ => return Err(Box::new(Reply::new().error(401, "unauthorized"))),
    };
    if !bool::from(tok.as_slice().ct_eq(expected.expose().as_bytes())) {
        return Err(Box::new(Reply::new().error(403, "forbidden")));
    }
    Ok(())
}

fn event_line(ev: &RevocationEvent, epoch: &str, sse: bool) -> Option<Vec<u8>> {
    let mut ev = ev.clone();
    if ev.epoch.is_empty() {
        ev.epoch = epoch.to_owned();
    }
    let b = gojson::marshal(&ev.to_json()?);
    Some(if sse {
        let mut out = format!(
            "id: {}\nevent: revocation\ndata: ",
            format_cursor(&ev.epoch, ev.event_id)
        )
        .into_bytes();
        out.extend_from_slice(&b);
        out.extend_from_slice(b"\n\n");
        out
    } else {
        let mut out = b;
        out.push(b'\n');
        out
    })
}

fn control_line(kind: &str, epoch: &str, id: u64, sse: bool) -> Vec<u8> {
    let b = gojson::marshal(&Value::Object(vec![
        ("type".into(), Value::str(kind)),
        ("epoch".into(), Value::str(epoch)),
        ("latestEventId".into(), Value::int(id)),
    ]));
    if sse {
        let mut out =
            format!("id: {}\nevent: {kind}\ndata: ", format_cursor(epoch, id)).into_bytes();
        out.extend_from_slice(&b);
        out.extend_from_slice(b"\n\n");
        out
    } else {
        let mut out = b;
        out.push(b'\n');
        out
    }
}

/// A revocation that was not (wholly) recorded: the normalized event (none when it was invalid), the sockets kicked
/// anyway, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevokeFailure {
    pub event: Option<RevocationEvent>,
    pub kicked: usize,
    pub error: RevocationError,
}

/// One stream subscriber's state after its catch-up (`handleRevocationStream`'s loop).
struct StreamLoop {
    rev: Arc<Revocations>,
    clock: Arc<dyn Clock>,
    sub: Subscription,
    epoch: String,
    sse: bool,
    last_sent: u64,
    keepalive: Duration,
    out: mpsc::Sender<Bytes>,
}

impl StreamLoop {
    /// Sends one chunk; false when the client went or the relay closed (Go's write error and `revStop`), so a stream
    /// blocked on a slow client still ends at Close.
    async fn send(&self, stop: &mut watch::Receiver<bool>, b: Vec<u8>) -> bool {
        if b.is_empty() {
            return true;
        }
        tokio::select! {
            r = self.out.send(Bytes::from(b)) => r.is_ok(),
            _ = stop.wait_for(|v| *v) => false,
        }
    }

    /// One chunk per event line, as Go writes them (no unbounded catch-up chunk).
    async fn send_all(&self, stop: &mut watch::Receiver<bool>, lines: Vec<Vec<u8>>) -> bool {
        for l in lines {
            if !self.send(stop, l).await {
                return false;
            }
        }
        true
    }

    /// Sends a snapshot's events one line at a time, encoding each as it goes (Go's loop over the snapshot).
    async fn send_events(
        &mut self,
        stop: &mut watch::Receiver<bool>,
        events: &[RevocationEvent],
    ) -> bool {
        for ev in events {
            let line = event_line(ev, &self.epoch, self.sse).unwrap_or_default();
            if !self.send(stop, line).await {
                return false;
            }
            self.last_sent = self.last_sent.max(ev.event_id);
        }
        true
    }

    async fn run(mut self, snapshot: Vec<RevocationEvent>, latest: u64) {
        let mut stop = self.rev.stop.subscribe();
        if *stop.borrow_and_update() || !self.send_events(&mut stop, &snapshot).await {
            return;
        }
        drop(snapshot);
        self.last_sent = self.last_sent.max(latest);
        let synced = control_line("synced", &self.epoch, latest, self.sse);
        if !self.send(&mut stop, synced).await {
            return;
        }
        let start = tokio::time::Instant::now() + self.keepalive;
        let mut ticker = tokio::time::interval_at(start, self.keepalive);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            let lines = tokio::select! {
                _ = stop.wait_for(|v| *v) => return,
                _ = self.out.closed() => return,
                ev = self.sub.events.recv() => {
                    let Some(ev) = ev else { return };
                    if ev.event_id <= self.last_sent {
                        continue;
                    }
                    self.last_sent = ev.event_id;
                    Some(event_line(&ev, &self.epoch, self.sse).into_iter().collect())
                }
                r = self.sub.resync.recv() => {
                    if r.is_none() {
                        return;
                    }
                    None
                }
                _ = ticker.tick() => {
                    Some(vec![if self.sse { b": keepalive\n\n".to_vec() } else { b"{\"type\":\"keepalive\"}\n".to_vec() }])
                }
            };
            let lines = match lines {
                Some(lines) => lines,
                None => {
                    // A subscriber that lost events catches up from a full snapshot (Go's resync case).
                    // The full snapshot is built on a blocking thread, off the runtime's workers, and read at the
                    // time it runs. Waiting for it still ends at Close or when the client goes (Go's select,
                    // revocation.go:1204-1221); a job not started yet is then dropped.
                    let rev = Arc::clone(&self.rev);
                    let clock = Arc::clone(&self.clock);
                    let mut job = tokio::task::spawn_blocking(move || {
                        rev.store()
                            .snapshot_since(0, GoTime::from_system(clock.now()))
                    });
                    let done = tokio::select! {
                        r = &mut job => r.ok(),
                        _ = stop.wait_for(|v| *v) => None,
                        _ = self.out.closed() => None,
                    };
                    let Some((snap, latest)) = done else {
                        job.abort();
                        return;
                    };
                    let resync = control_line("resync", &self.epoch, latest, self.sse);
                    if !self.send(&mut stop, resync).await
                        || !self.send_events(&mut stop, &snap).await
                    {
                        return;
                    }
                    self.last_sent = self.last_sent.max(latest);
                    vec![control_line("synced", &self.epoch, latest, self.sse)]
                }
            };
            if !self.send_all(&mut stop, lines).await {
                return;
            }
        }
    }
}

impl Policy {
    /// `IsJWTRevokedAt` on the relay's clock.
    pub fn is_jwt_revoked_at(&self, jti: &str, sub: &str, node_id: &str, iat: GoTime) -> bool {
        self.revocations
            .store()
            .is_revoked_at(jti, sub, node_id, iat, self.now())
    }

    /// `IsJWTRevoked`.
    pub fn is_jwt_revoked(&self, jti: &str, sub: &str, node_id: &str) -> bool {
        self.is_jwt_revoked_at(jti, sub, node_id, GoTime::ZERO)
    }

    /// `RevokeJWTWithErr` (`revokeJWTWithEvent`): record and fan out the event, revoke the matching entitlements,
    /// and kick every matching socket `4401`, even when the store is full, so a live session never outlives its
    /// revocation. Returns the recorded event and the sockets kicked; on a store error the normalized event, the kicks
    /// and the error (an invalid event kicks nothing).
    pub fn revoke_jwt(
        &self,
        ev: RevocationEvent,
        kicks: &dyn SocketKicks,
    ) -> Result<(RevocationEvent, usize), Box<RevokeFailure>> {
        let now = self.now();
        let store = self.revocations.store();
        let norm = normalize_revocation_event(ev, now, store.default_ttl(), store.max_ttl())
            .map_err(|error| {
                Box::new(RevokeFailure {
                    event: None,
                    kicked: 0,
                    error,
                })
            })?;
        let recorded = self.revocations.record_and_broadcast(norm.clone(), now);
        // A deleted account never gets another entitlement, so all of its entitlements end, whatever their issue time:
        // one issued just before the deletion can look newer than `revoked_at` when this relay's clock is behind.
        let account_deleted =
            !norm.subject.is_empty() && norm.reason == REVOCATION_REASON_ACCOUNT_DELETED;
        let account_revoked_at = if account_deleted {
            norm.expires_at
        } else {
            norm.revoked_at
        };
        let mut kicked = self.revoke_entitlement(&norm.jti, norm.expires_at, kicks);
        kicked += self.revoke_account_entitlements_before(
            &norm.subject,
            account_revoked_at,
            norm.expires_at,
            kicks,
        );
        kicked += self.revoke_node_entitlements_before(
            &norm.node_id,
            norm.revoked_at,
            norm.expires_at,
            kicks,
        );
        let n = &norm;
        kicked += kicks.kick_sockets(CODE_REVOKED, &move |k| {
            if !n.jti.is_empty() && k.jwt_jti == n.jti {
                return true;
            }
            if !n.subject.is_empty()
                && k.jwt_sub == n.subject
                && (k.jwt_iat.is_zero() || !k.jwt_iat.after(n.revoked_at))
            {
                return true;
            }
            if !n.node_id.is_empty() && k.node_id == n.node_id {
                let fresh = k.jwt_jti.is_empty()
                    && k.jwt_sub.is_empty()
                    && k.ent.is_some_and(|e| {
                        e.issued_at > 0 && GoTime::unix(e.issued_at, 0).after(n.revoked_at)
                    });
                return !fresh;
            }
            false
        });
        // After the entitlements are revoked, so no register can put a registration back; also when the store is full.
        let erased = if account_deleted {
            kicks.erase_push_account(&norm.subject)
        } else {
            Ok(())
        };
        match recorded.and_then(|rec| erased.map(|()| rec)) {
            Ok(rec) => Ok((rec, kicked)),
            Err(e) => {
                if e == RevocationError::StoreFull
                    && let Some(f) = &self.on_store_full
                {
                    f(&norm);
                }
                Err(Box::new(RevokeFailure {
                    event: Some(norm),
                    kicked,
                    error: e,
                }))
            }
        }
    }

    /// `authorizeAdmin`: [`authorize_bearer`] against the revocation admin token.
    pub fn authorize_admin(&self, headers: &HeaderMap) -> Result<(), Box<Response<Body>>> {
        authorize_bearer(headers, &self.config.revocation_admin_token)
    }

    /// `authorizeStream`: the stream token, never the admin token (500 when they are the same).
    pub fn authorize_stream(&self, headers: &HeaderMap) -> Result<(), Box<Response<Body>>> {
        let (s, a) = (
            &self.config.revocation_stream_token,
            &self.config.revocation_admin_token,
        );
        if s.is_set()
            && a.is_set()
            && bool::from(s.expose().as_bytes().ct_eq(a.expose().as_bytes()))
        {
            return Err(Box::new(
                Reply::new().error(500, "stream token must be distinct from admin token"),
            ));
        }
        authorize_bearer(headers, s)
    }

    /// `POST /revocations/push` (`handleRevocationPush`).
    pub async fn handle_revocation_push<B>(
        &self,
        req: Request<B>,
        kicks: &dyn SocketKicks,
    ) -> Response<Body>
    where
        B: HttpBody<Data = Bytes> + Unpin,
    {
        let (parts, body) = req.into_parts();
        if let Err(r) = self.authorize_admin(&parts.headers) {
            return *r;
        }
        if parts.method != Method::POST {
            return Reply::new().error(405, "method not allowed");
        }
        let body = match read_capped(body, MAX_REVOCATION_BODY_BYTES).await {
            Ok(b) => b,
            Err(ReadError::TooLarge) => return Reply::new().error(413, "request entity too large"),
            Err(ReadError::Failed) => return Reply::new().error(400, "bad request"),
        };
        let Ok(ev) = RevocationEvent::decode(&body) else {
            return Reply::new().error(400, "invalid json");
        };
        match self.revoke_jwt(ev, kicks) {
            Ok((rec, kicked)) => {
                let body = rec.to_json().map(|event| {
                    gojson::encode_line(&Value::Object(vec![
                        ("event".into(), event),
                        ("kicked".into(), Value::int(kicked)),
                        ("ok".into(), Value::Bool(true)),
                    ]))
                });
                Reply::new().json(200, body)
            }
            Err(f) => {
                let status = match f.error {
                    RevocationError::StoreFull => 507,
                    RevocationError::PushErase => 503,
                    _ => 400,
                };
                Reply::new().error(status, &f.error.to_string())
            }
        }
    }

    /// `GET /revocations/stream` (`handleRevocationStream`): the catch-up snapshot after the request's cursor, a
    /// `synced` marker, then live events, `resync` catch-ups and keepalives until the client goes or the relay
    /// closes. Must run inside a tokio runtime (the stream is a task).
    pub fn handle_revocation_stream<B>(&self, req: &Request<B>) -> Response<Body> {
        if let Err(r) = self.authorize_stream(req.headers()) {
            return *r;
        }
        if req.method() != Method::GET {
            return Reply::new().error(405, "method not allowed");
        }
        let (after_epoch, after_id) = parse_resume_cursor(req.headers(), req.uri().query());
        let resume = match self.revocations.subscribe_resume(
            DEFAULT_REVOCATION_SUB_BUF,
            &after_epoch,
            after_id,
            self.now(),
        ) {
            Ok(r) => r,
            Err(RevocationError::TooManySubscribers) => {
                return Reply::new().error(429, "too many subscribers");
            }
            Err(e) => return Reply::new().error(500, &e.to_string()),
        };
        let sse = header(req.headers(), "accept")
            .windows(17)
            .any(|w| w == b"text/event-stream");
        let mut reply = Reply::new();
        reply.set(
            "content-type",
            if sse {
                b"text/event-stream"
            } else {
                b"application/x-ndjson"
            },
        );
        reply.set("cache-control", b"no-store");
        let (tx, rx) = mpsc::channel(1);
        let looped = StreamLoop {
            rev: Arc::clone(&self.revocations),
            clock: Arc::clone(&self.clock),
            sub: resume.sub,
            epoch: resume.epoch,
            sse,
            last_sent: 0,
            keepalive: self.config.revocation_keepalive(),
            out: tx,
        };
        tokio::spawn(looped.run(resume.snapshot, resume.latest));
        reply.stream(200, rx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::http::MAX_QUERY_FIELDS;

    #[test]
    fn cursors_parse_as_go() {
        assert_eq!(parse_cursor(" ep : 7 "), ("ep".into(), 7));
        assert_eq!(parse_cursor("12"), (String::new(), 12));
        assert_eq!(parse_cursor("ep:x"), (String::new(), 0));
        assert_eq!(parse_cursor("+5"), (String::new(), 0));
        assert_eq!(format_cursor("", 3), "3");
        assert_eq!(query_get(Some("a=1&after=e%3A9&after=2"), "after"), b"e:9");
        assert_eq!(query_get(Some("after=%zz;x"), "after"), b"");
        let many = format!("after=7{}", "&".repeat(MAX_QUERY_FIELDS));
        assert_eq!(
            query_get(Some(&many), "after"),
            b"",
            "10001 fields: Go answers an empty map"
        );
        let limit = format!("after=7{}", "&".repeat(MAX_QUERY_FIELDS - 1));
        assert_eq!(query_get(Some(&limit), "after"), b"7");
    }
}
