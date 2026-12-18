//! Browser WS tickets: `POST /v2/ws-ticket` exchanges an entitlement for a single-use, short-lived ticket bound to
//! one node and origin, which a browser presents on `/v2/tunnel/<nodeId>` as the `pen-ticket.<ticket>`
//! subprotocol (the relay echoes only `pen-v2`). Tokens and tickets are never taken from the URL.
//!
//! Ports: `pen/internal/relayserver/ws_ticket.go`, and the token bucket it borrows from `push.go` (`pushBucket`,
//! `takeKeyed`).

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use bytes::Bytes;
use goat2_pen_proto::identity::valid_node_id;
use goat2_pen_proto::strictjson::Value;
use goat2_pen_proto::wire::close_code;
use hyper::body::Body as HttpBody;
use hyper::header::HeaderMap;
use hyper::{Method, Request, Response};
use sha2::{Digest as _, Sha256};

use super::admission::CloseRefusal;
use super::core::Policy;
use super::entitlement::{DEFAULT_ENTITLEMENT_SKEW, Entitlement, EntitlementError};
use super::gojson::{self, Raw, b64url_encode};
use super::gostr::{equal_fold, lossy, trim, trim_left_space, trim_space};
use super::gotime::{GoTime, duration_nanos, duration_seconds};
use super::http::{Reply, header, query_pairs, read_capped};
use super::proxy::client_source_key;
use crate::hooks::Role;
use crate::service::{Body, Peer};

/// `WSTunnelSubprotocol`: the only subprotocol echoed on browser tunnel upgrades.
pub const WS_TUNNEL_SUBPROTOCOL: &str = "pen-v2";
/// `WSTicketSubprotocolPrefix`: prefixes the ticket in `Sec-WebSocket-Protocol`; never echoed.
pub const WS_TICKET_SUBPROTOCOL_PREFIX: &str = "pen-ticket.";
const TICKET_BYTES: usize = 32;
const MAX_BODY_BYTES: usize = 4096;
const MAX_TICKET_CHARS: usize = 256;
const MAX_SOURCE_BUCKETS: usize = 16384;

/// A token bucket that starts full on first use (`pushBucket`).
#[derive(Clone, Copy, Debug, Default)]
pub struct Bucket {
    tokens: f64,
    last: GoTime,
    init: bool,
}

impl Bucket {
    /// `take`: one token, refilled at `rate` per second up to `burst`.
    pub fn take(&mut self, now: GoTime, rate: f64, burst: f64) -> bool {
        if !self.init {
            (self.tokens, self.last, self.init) = (burst, now, true);
        }
        let dt = duration_seconds(now.nanos_since(self.last));
        if dt > 0.0 {
            self.tokens = (self.tokens + dt * rate).min(burst);
            self.last = now;
        }
        if self.tokens < 1.0 {
            return false;
        }
        self.tokens -= 1.0;
        true
    }

    /// `full`.
    pub fn full(&self, now: GoTime, rate: f64, burst: f64) -> bool {
        !self.init || self.tokens + duration_seconds(now.nanos_since(self.last)) * rate >= burst
    }
}

/// `takeKeyed`: a token from `m[key]`; a full map first drops its idle (full) buckets and refuses when none is.
pub fn take_keyed(
    m: &mut HashMap<String, Bucket>,
    key: &str,
    now: GoTime,
    rate: f64,
    burst: f64,
    max: usize,
) -> bool {
    if !m.contains_key(key) {
        if m.len() >= max {
            m.retain(|_, b| !b.full(now, rate, burst));
            if m.len() >= max {
                return false;
            }
        }
        m.insert(key.to_owned(), Bucket::default());
    }
    m.get_mut(key).is_some_and(|b| b.take(now, rate, burst))
}

struct Ticket {
    account_id: String,
    node_id: String,
    origin: String,
    ent: Entitlement,
    expires_at: GoTime,
}

/// The pending tickets (by the SHA-256 of the ticket text) and the per-source request buckets.
#[derive(Default)]
pub struct WsTickets {
    tickets: Mutex<HashMap<[u8; 32], Ticket>>,
    sources: Mutex<HashMap<String, Bucket>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl WsTickets {
    /// Unexpired tickets held.
    pub fn len(&self) -> usize {
        lock(&self.tickets).len()
    }
}

/// `strings.ToLower` for comparing with ASCII words: Go maps U+0130 to `i`, Rust's full mapping does not.
fn go_lower(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            let v: Vec<char> = if c == '\u{130}' {
                vec!['i']
            } else {
                c.to_lowercase().collect()
            };
            v
        })
        .collect()
}

/// `hasForbiddenAuthQuery`: a query key that names a ticket or token.
pub fn has_forbidden_auth_query(query: Option<&str>) -> bool {
    let Some(q) = query.filter(|q| !q.is_empty()) else {
        return false;
    };
    query_pairs(Some(q)).iter().any(|(k, _)| {
        matches!(
            go_lower(trim(&lossy(k))).as_str(),
            "ticket"
                | "ws_ticket"
                | "wsticket"
                | "token"
                | "entitlement"
                | "authorization"
                | "auth"
                | "jwt"
                | "access_token"
        )
    })
}

/// What a tunnel upgrade's `Sec-WebSocket-Protocol` offers (`parseTunnelSubprotocols`). Its `Debug` never shows the ticket.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Subprotocols {
    pub pen_v2: bool,
    /// The ticket, empty when none.
    pub ticket: Vec<u8>,
    /// `duplicate ws ticket` or `invalid ws ticket`.
    pub error: Option<&'static str>,
}

impl std::fmt::Debug for Subprotocols {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subprotocols")
            .field("pen_v2", &self.pen_v2)
            .field(
                "ticket",
                &if self.ticket.is_empty() {
                    "none"
                } else {
                    "set"
                },
            )
            .field("error", &self.error)
            .finish()
    }
}

/// `parseTunnelSubprotocols`.
pub fn parse_tunnel_subprotocols(headers: &HeaderMap) -> Subprotocols {
    let mut out = Subprotocols::default();
    let mut seen = false;
    for v in headers.get_all("sec-websocket-protocol") {
        for part in v.as_bytes().split(|&c| c == b',') {
            let tok = trim_space(part);
            if tok.is_empty() {
                continue;
            }
            if tok == WS_TUNNEL_SUBPROTOCOL.as_bytes() {
                out.pen_v2 = true;
                continue;
            }
            if let Some(raw) = tok.strip_prefix(WS_TICKET_SUBPROTOCOL_PREFIX.as_bytes()) {
                if seen {
                    out.ticket.clear();
                    out.error = Some("duplicate ws ticket");
                    return out;
                }
                seen = true;
                if raw.is_empty() || raw.len() > MAX_TICKET_CHARS {
                    out.ticket.clear();
                    out.error = Some("invalid ws ticket");
                    return out;
                }
                out.ticket = raw.to_vec();
            }
        }
    }
    out
}

/// The verdict on a client or tunnel upgrade (`verifyClientOrTunnelAuth`).
#[derive(Clone, Debug, PartialEq)]
pub struct ClientAuth {
    /// The entitlement (`None` for an anonymous socket), or the close the socket gets once accepted.
    pub result: Result<Option<Entitlement>, CloseRefusal>,
    /// Whether to echo [`WS_TUNNEL_SUBPROTOCOL`].
    pub offered_pen_v2: bool,
}

/// `application/json` as `mime.ParseMediaType` reads a `Content-Type` header's raw bytes: the media type lowercased and
/// trimmed, then every parameter must parse, and a repeated parameter must repeat its value byte for byte (Go keeps
/// values as bytes, so two different non-UTF-8 values stay different and fail; `mime/mediatype.go:185-187`).
fn is_json_media_type(v: &[u8]) -> bool {
    let base_len = v.iter().position(|&c| c == b';').unwrap_or(v.len());
    // strings.ToLower turns invalid UTF-8 into U+FFFD, which is no token byte, so such a media type fails.
    let Ok(base) = std::str::from_utf8(&v[..base_len]) else {
        return false;
    };
    let media = go_lower(base);
    let media = trim(&media);
    if !media_type_ok(media.as_bytes()) || !equal_fold(media.as_bytes(), "application/json") {
        return false;
    }
    let mut rest = &v[base_len..];
    let mut params: HashMap<Vec<u8>, Vec<u8>> = HashMap::new();
    let mut cont: HashMap<Vec<u8>, HashMap<Vec<u8>, Vec<u8>>> = HashMap::new();
    loop {
        rest = trim_left_space(rest);
        if rest.is_empty() {
            return true;
        }
        let Some((key, value, next)) = consume_media_param(rest) else {
            return trim_space(rest) == b";";
        };
        let map = match key.iter().position(|&c| c == b'*') {
            Some(star) => cont.entry(key[..star].to_vec()).or_default(),
            None => &mut params,
        };
        if map.get(&key).is_some_and(|old| *old != value) {
            return false;
        }
        map.insert(key, value);
        rest = next;
    }
}

fn is_tspecial(c: u8) -> bool {
    b"()<>@,;:\\\"/[]?=".contains(&c)
}

/// A token byte: printable ASCII above the space and below DEL, not a tspecial (Go's `isTokenChar`,
/// `mime/grammar.go`). A byte of a multi-byte rune is never one, as in Go's rune check.
fn is_token_byte(c: u8) -> bool {
    c > 0x20 && c < 0x7f && !is_tspecial(c)
}

fn consume_token(v: &[u8]) -> (&[u8], &[u8]) {
    match v.iter().position(|&c| !is_token_byte(c)) {
        None => (v, &[]),
        Some(i) => (&v[..i], &v[i..]),
    }
}

fn media_type_ok(s: &[u8]) -> bool {
    let (typ, rest) = consume_token(s);
    if typ.is_empty() {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    let Some(rest) = rest.strip_prefix(b"/") else {
        return false;
    };
    let (sub, rest) = consume_token(rest);
    !sub.is_empty() && rest.is_empty()
}

/// `consumeValue`: a token, or a quoted string with Go's backslash rule; the value as bytes.
fn consume_value(v: &[u8]) -> (Vec<u8>, &[u8]) {
    if v.first() != Some(&b'"') {
        let (t, r) = consume_token(v);
        return (t.to_vec(), r);
    }
    let mut out = Vec::new();
    let mut i = 1;
    while i < v.len() {
        let c = v[i];
        if c == b'"' {
            return (out, &v[i + 1..]);
        }
        if c == b'\\' && i + 1 < v.len() && is_tspecial(v[i + 1]) {
            out.push(v[i + 1]);
            i += 2;
            continue;
        }
        if c == b'\r' || c == b'\n' {
            return (Vec::new(), v);
        }
        out.push(c);
        i += 1;
    }
    (Vec::new(), v)
}

/// `consumeMediaParam`: `None` where Go returns an empty key. Names are tokens, so ASCII lowercase is Go's `ToLower`.
fn consume_media_param(v: &[u8]) -> Option<(Vec<u8>, Vec<u8>, &[u8])> {
    let rest = trim_left_space(v).strip_prefix(b";")?;
    let (param, rest) = consume_token(trim_left_space(rest));
    let param = param.to_ascii_lowercase();
    if param.is_empty() {
        return None;
    }
    let rest = trim_left_space(trim_left_space(rest).strip_prefix(b"=")?);
    let (value, rest2) = consume_value(rest);
    if value.is_empty() && rest2.len() == rest.len() {
        return None;
    }
    Some((param, value, rest2))
}

impl Policy {
    fn ws_ticket_origin_allowed(&self, origin: &str) -> bool {
        !origin.is_empty() && self.config.ws_ticket_allowed_origins().contains(&origin)
    }

    /// `allowWSTicketSource`: the pre-auth rate of `POST /v2/ws-ticket` per source.
    pub fn allow_ws_ticket_source(&self, src: &str) -> bool {
        let now = self.entitlement_now();
        let mut m = lock(&self.tickets.sources);
        take_keyed(
            &mut m,
            src,
            now,
            self.config.ws_ticket_rate_per_ip(),
            self.config.ws_ticket_burst_per_ip(),
            MAX_SOURCE_BUCKETS,
        )
    }

    /// `mintWSTicket`: a ticket that lives the ticket TTL or until the entitlement expires, whichever is first; or the
    /// HTTP status and message of the refusal.
    pub fn mint_ws_ticket(
        &self,
        ent: &Entitlement,
        node_id: &str,
        origin: &str,
        now: GoTime,
    ) -> Result<(String, GoTime), (u16, &'static str)> {
        let mut expires_at = now.add_duration(self.config.ws_ticket_ttl());
        if ent.expires_at > 0 {
            let ent_exp = GoTime::unix(ent.expires_at, 0);
            if ent_exp.before(expires_at) {
                expires_at = ent_exp;
            }
        }
        if !now.before(expires_at) {
            return Err((401, "relay entitlement expired"));
        }
        let ticket = b64url_encode(&rand::random::<[u8; TICKET_BYTES]>());
        let digest: [u8; 32] = Sha256::digest(ticket.as_bytes()).into();
        let mut m = lock(&self.tickets.tickets);
        m.retain(|_, t| now.before(t.expires_at));
        let account = m
            .values()
            .filter(|t| t.account_id == ent.account_id)
            .count();
        if account >= self.config.max_ws_tickets_per_account() {
            return Err((429, "too many pending ws tickets for account"));
        }
        if m.len() >= self.config.max_ws_tickets() {
            return Err((429, "too many pending ws tickets"));
        }
        m.insert(
            digest,
            Ticket {
                account_id: ent.account_id.clone(),
                node_id: node_id.to_owned(),
                origin: origin.to_owned(),
                ent: ent.clone(),
                expires_at,
            },
        );
        Ok((ticket, expires_at))
    }

    /// `consumeWSTicket`: the ticket's entitlement, the ticket gone whatever the outcome.
    pub fn consume_ws_ticket(
        &self,
        headers: &HeaderMap,
        raw_ticket: &[u8],
        node_id: &str,
    ) -> Result<Entitlement, CloseRefusal> {
        let refuse = |reason| CloseRefusal {
            code: close_code::RELAY_AUTH,
            reason,
        };
        let digest: [u8; 32] = Sha256::digest(raw_ticket).into();
        let now = self.entitlement_now();
        let entry = lock(&self.tickets.tickets).remove(&digest);
        let Some(t) = entry else {
            return Err(refuse("invalid or used ws ticket"));
        };
        if !now.before(t.expires_at) {
            return Err(refuse("ws ticket expired"));
        }
        if t.node_id != node_id {
            return Err(refuse("ws ticket node mismatch"));
        }
        let req_origin = trim_space(header(headers, "origin"));
        if !req_origin.is_empty() && !t.origin.is_empty() && req_origin != t.origin.as_bytes() {
            return Err(refuse("ws ticket origin mismatch"));
        }
        if !t.ent.can_relay() || t.ent.has_forbidden_proxy_claim() {
            return Err(refuse("ws ticket entitlement denied"));
        }
        if !t.ent.node_id.is_empty() && t.ent.node_id != node_id {
            return Err(refuse("entitlement node mismatch"));
        }
        if self
            .entitlements
            .as_ref()
            .is_some_and(|v| v.is_revoked_at(&t.ent, now))
        {
            return Err(refuse("relay entitlement revoked"));
        }
        if t.ent.expires_at > 0 {
            let skew = self
                .entitlements
                .as_ref()
                .map_or(DEFAULT_ENTITLEMENT_SKEW, |v| v.skew());
            if !now.before(GoTime::unix(t.ent.expires_at, 0).add_nanos(duration_nanos(skew))) {
                return Err(refuse("relay entitlement expired"));
            }
        }
        Ok(t.ent)
    }

    /// `verifyClientOrTunnelAuth`: a ticket (tunnels only) or the request's entitlement.
    pub fn verify_client_or_tunnel_auth(
        &self,
        headers: &HeaderMap,
        query: Option<&str>,
        role: Role,
        node_id: &str,
        origin: &str,
    ) -> ClientAuth {
        let refuse = |reason| {
            Err(CloseRefusal {
                code: close_code::RELAY_AUTH,
                reason,
            })
        };
        let p = parse_tunnel_subprotocols(headers);
        if has_forbidden_auth_query(query) {
            return ClientAuth {
                result: refuse("query auth forbidden"),
                offered_pen_v2: p.pen_v2,
            };
        }
        if let Some(e) = p.error {
            return ClientAuth {
                result: refuse(e),
                offered_pen_v2: p.pen_v2,
            };
        }
        if !p.ticket.is_empty() {
            if role != Role::Tunnel {
                return ClientAuth {
                    result: refuse("ws ticket only valid on tunnel"),
                    offered_pen_v2: false,
                };
            }
            return ClientAuth {
                result: self
                    .consume_ws_ticket(headers, &p.ticket, node_id)
                    .map(Some),
                offered_pen_v2: p.pen_v2,
            };
        }
        ClientAuth {
            result: self.verify_client_entitlement(headers, origin),
            offered_pen_v2: p.pen_v2,
        }
    }

    /// `POST /v2/ws-ticket` and its CORS preflight (`handleWSTicket`). `origin` is the request's relay origin
    /// (`requestOrigin`), which an `aud` claim must name.
    pub async fn handle_ws_ticket<B>(
        &self,
        req: Request<B>,
        peer: Peer,
        origin: &str,
    ) -> Response<Body>
    where
        B: HttpBody<Data = Bytes> + Unpin,
    {
        let (parts, body) = req.into_parts();
        let h = &parts.headers;
        let mut reply = Reply::new();
        reply.set("cache-control", b"no-store");
        reply.set("vary", b"Origin");
        if !self.tunnel_enabled {
            return reply.error(404, "not found");
        }
        let req_origin = lossy(trim_space(header(h, "origin")));
        if !self.ws_ticket_origin_allowed(&req_origin) {
            return reply.error(403, "origin not allowed");
        }
        reply.set("access-control-allow-origin", req_origin.as_bytes());
        reply.set("access-control-allow-methods", b"POST, OPTIONS");
        reply.set(
            "access-control-allow-headers",
            b"Authorization, Content-Type",
        );
        reply.set("access-control-max-age", b"600");
        if parts.method == Method::OPTIONS {
            return reply.bytes(204, Vec::new());
        }
        if parts.method != Method::POST {
            reply.set("allow", b"POST, OPTIONS");
            return reply.error(405, "method not allowed");
        }
        if !self.allow_ws_ticket_source(&client_source_key(&self.config, peer.remote, h)) {
            reply.set("retry-after", b"1");
            return reply.error(429, "too many requests");
        }
        if parts.uri.query().is_some_and(|q| !q.is_empty()) {
            return reply.error(400, "query parameters not allowed");
        }
        let auth = trim_space(header(h, "authorization"));
        let token = if auth.len() > 7 && equal_fold(&auth[..7], "bearer ") {
            trim_space(&auth[7..])
        } else {
            b""
        };
        if token.is_empty() {
            return reply.error(401, "authorization bearer required");
        }
        if self.entitlements.is_none() {
            return reply.error(403, "relay entitlement verifier not configured");
        }
        let ent = match self.verify_entitlement_token_for(token, origin) {
            Ok(e) => e,
            Err(EntitlementError::Revoked) => return reply.error(401, "relay entitlement revoked"),
            Err(_) => return reply.error(401, "invalid relay entitlement"),
        };
        if ent.onboarding() || !ent.can_relay() {
            return reply.error(403, "relay disabled for entitlement");
        }
        let scoped = if self.multi_tenant_entitlement() {
            ent.has_client_scope()
        } else {
            ent.allows_scope(&[
                "relay",
                "client",
                "relay:client",
                "tunnel",
                "relay:tunnel",
                "uplink",
                "relay:uplink",
                "control",
                "relay:control",
            ])
        };
        if !scoped {
            return reply.error(403, "entitlement scope denied");
        }
        if ent.has_forbidden_proxy_claim() {
            return reply.error(403, "proxy relay disabled");
        }
        if self.config.require_browser_workspace_claim && !ent.browser_workspace {
            return reply.error(403, "browser workspace entitlement required");
        }
        if !is_json_media_type(header(h, "content-type")) {
            return reply.error(415, "application/json content-type required");
        }
        let Ok(body) = read_capped(body, MAX_BODY_BYTES).await else {
            return reply.error(400, "invalid json body");
        };
        let mut node = String::new();
        let mut allow: (Option<bool>, Option<bool>) = (None, None);
        let decoded = Raw::document(&body).and_then(|raw| {
            gojson::decode_struct(
                raw,
                &["nodeId", "allowProxy", "allow_proxy"],
                true,
                &mut (&mut node, &mut allow),
                |(n, a), i, v| match i {
                    0 => gojson::set_string(n, v),
                    1 => gojson::set_opt_bool(&mut a.0, v),
                    _ => gojson::set_opt_bool(&mut a.1, v),
                },
            )
        });
        if decoded.is_err() {
            return reply.error(400, "invalid json body");
        }
        if allow.0 == Some(true) || allow.1 == Some(true) {
            return reply.error(403, "proxy relay disabled");
        }
        if !valid_node_id(&node) {
            return reply.error(400, "bad node id");
        }
        if !ent.node_id.is_empty() && ent.node_id != node {
            return reply.error(403, "entitlement node mismatch");
        }
        match self.mint_ws_ticket(&ent, &node, &req_origin, self.entitlement_now()) {
            Err((status, msg)) => reply.error(status, msg),
            Ok((ticket, expires_at)) => {
                reply.set("content-type", b"application/json");
                let v = Value::Object(vec![
                    ("ticket".into(), Value::str(ticket)),
                    ("expiresAtMs".into(), Value::int(expires_at.unix_millis())),
                    (
                        "tunnelPath".into(),
                        Value::str(format!("/v2/tunnel/{node}")),
                    ),
                ]);
                reply.bytes(200, gojson::encode_line(&v))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subprotocols_and_queries_parse_as_go() {
        let mut h = HeaderMap::new();
        h.append(
            "sec-websocket-protocol",
            "pen-v2, pen-ticket.abc".parse().unwrap(),
        );
        let p = parse_tunnel_subprotocols(&h);
        assert_eq!(
            (p.pen_v2, p.ticket.as_slice(), p.error),
            (true, &b"abc"[..], None)
        );
        h.append("sec-websocket-protocol", "pen-ticket.def".parse().unwrap());
        assert_eq!(
            parse_tunnel_subprotocols(&h).error,
            Some("duplicate ws ticket")
        );
        let mut h = HeaderMap::new();
        h.append("sec-websocket-protocol", "pen-ticket.".parse().unwrap());
        assert_eq!(
            parse_tunnel_subprotocols(&h).error,
            Some("invalid ws ticket")
        );
        assert!(has_forbidden_auth_query(Some("channel=control&Token=x")));
        assert!(has_forbidden_auth_query(Some("T%C4%B0CKET=1")));
        assert!(!has_forbidden_auth_query(Some("channel=control")));
        assert!(!has_forbidden_auth_query(Some("token=%zz")));
    }

    #[test]
    fn media_types_parse_as_go() {
        for ok in [
            "application/json",
            "Application/JSON; charset=utf-8",
            "application/json;",
            "application/json; a=1; a=1",
            "application/json; q=\"x\\\"y\"",
        ] {
            assert!(is_json_media_type(ok.as_bytes()), "{ok}");
        }
        for bad in [
            "",
            "text/plain",
            "application/json; charset",
            "application/json; a=1; a=2",
            "application/json x",
            "application/json; q=\"open",
        ] {
            assert!(!is_json_media_type(bad.as_bytes()), "{bad}");
        }
        // Go keeps parameter values as bytes: two different non-UTF-8 values of one parameter conflict (415), the
        // same one repeated does not; a non-UTF-8 media type is no token.
        assert!(!is_json_media_type(
            b"application/json; a=\"\xff\"; a=\"\xfe\""
        ));
        assert!(is_json_media_type(
            b"application/json; a=\"\xff\"; a=\"\xff\""
        ));
        assert!(is_json_media_type(b"application/json; a=\"\xff\""));
        assert!(!is_json_media_type(b"application/json\xff"));
        // DEL is no token byte (mime/grammar.go isTokenChar).
        assert!(!is_json_media_type(b"application/json; a=x\x7f"));
        assert!(!is_json_media_type(b"application/json\x7f"));
    }

    #[test]
    fn buckets_refill_and_full_maps_drop_idle_sources() {
        let now = GoTime::unix(0, 0);
        let mut m = HashMap::new();
        assert!(take_keyed(&mut m, "a", now, 1.0, 1.0, 1));
        assert!(!take_keyed(&mut m, "a", now, 1.0, 1.0, 1));
        assert!(!take_keyed(&mut m, "b", now, 1.0, 1.0, 1), "a is busy");
        let later = GoTime::unix(1, 0);
        assert!(
            take_keyed(&mut m, "b", later, 1.0, 1.0, 1),
            "a refilled, so it goes"
        );
    }
}
