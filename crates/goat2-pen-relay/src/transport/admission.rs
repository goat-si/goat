//! Who may open a socket, with no entitlement verifier, JWT verifier or revocation store wired in: Go's answers when
//! `Server.Entitlements` and `Server.JWTVerifier` are nil (`verifyUplinkEntitlement`, `verifyClientOrTunnelAuth`,
//! `verifyClientEntitlement`, `extractEntitlementToken`, `hasForbiddenAuthQuery`, `parseTunnelSubprotocols`;
//! `relayserver.go:1004-1060`, `entitlement.go:822-832`, `ws_ticket.go:143-186,425-442`). A relay that requires
//! entitlements then refuses everyone, as Go's does.
//!
//! The verifier itself, tickets, revocations and owner lineage are lane P3-C's (`policy/`); wiring it in replaces
//! these answers with its verdicts.

use hyper::Response;
use hyper::StatusCode;
use hyper::header::HeaderMap;

use super::http::{header_get, header_values, http_error, query_pairs};
use crate::hooks::Role;
use crate::service::Body;

/// `reasonEntitlementRequired`.
pub const REASON_ENTITLEMENT_REQUIRED: &str = "relay entitlement required";
/// The answer to a token when no verifier is configured.
pub const REASON_NO_VERIFIER: &str = "relay entitlement verifier not configured";
/// The only subprotocol a tunnel upgrade echoes (`WSTunnelSubprotocol`).
pub const WS_TUNNEL_SUBPROTOCOL: &str = "pen-v2";
/// The prefix of a browser ticket offered as a subprotocol (`WSTicketSubprotocolPrefix`).
pub const WS_TICKET_SUBPROTOCOL_PREFIX: &str = "pen-ticket.";
/// The longest ticket token (`maxWSTicketTokenChars`).
pub const MAX_WS_TICKET_TOKEN_CHARS: usize = 256;

/// The bearer token of the `Authorization` header, else `X-Pen-Entitlement`, trimmed (`extractEntitlementToken`).
pub fn entitlement_token(h: &HeaderMap) -> String {
    let auth = header_get(h, "authorization").trim();
    if auth.len() > 7 && auth.as_bytes()[..7].eq_ignore_ascii_case(b"bearer ") {
        let tok = auth.get(7..).unwrap_or("").trim();
        if !tok.is_empty() {
            return tok.to_owned();
        }
    }
    header_get(h, "x-pen-entitlement").trim().to_owned()
}

/// Whether the query carries a credential the relay refuses to see in a URL (`hasForbiddenAuthQuery`).
pub fn has_forbidden_auth_query(raw: Option<&str>) -> bool {
    let Some(raw) = raw.filter(|q| !q.is_empty()) else {
        return false;
    };
    query_pairs(raw).iter().any(|(k, _)| {
        matches!(
            k.trim().to_lowercase().as_str(),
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

/// The offered subprotocols: whether `pen-v2` is among them, at most one ticket, or why they are refused
/// (`parseTunnelSubprotocols`).
pub fn tunnel_subprotocols(h: &HeaderMap) -> (bool, String, Option<&'static str>) {
    let mut has_pen_v2 = false;
    let mut ticket = String::new();
    let mut seen_ticket = false;
    for hdr in header_values(h, "sec-websocket-protocol") {
        for part in hdr.split(',') {
            let tok = part.trim();
            if tok.is_empty() {
                continue;
            }
            if tok == WS_TUNNEL_SUBPROTOCOL {
                has_pen_v2 = true;
                continue;
            }
            if let Some(raw) = tok.strip_prefix(WS_TICKET_SUBPROTOCOL_PREFIX) {
                if seen_ticket {
                    return (has_pen_v2, String::new(), Some("duplicate ws ticket"));
                }
                seen_ticket = true;
                if raw.is_empty() || raw.len() > MAX_WS_TICKET_TOKEN_CHARS {
                    return (has_pen_v2, String::new(), Some("invalid ws ticket"));
                }
                ticket = raw.to_owned();
            }
        }
    }
    (has_pen_v2, ticket, None)
}

/// An uplink's refusal before the upgrade, if any (`verifyUplinkEntitlement` with no verifier).
pub fn uplink(h: &HeaderMap, require_entitlement: bool) -> Option<Response<Body>> {
    if entitlement_token(h).is_empty() {
        return require_entitlement
            .then(|| http_error(StatusCode::FORBIDDEN, REASON_ENTITLEMENT_REQUIRED, &[]));
    }
    Some(http_error(StatusCode::FORBIDDEN, REASON_NO_VERIFIER, &[]))
}

/// A client's refusal, closed after the upgrade with a code and reason (`verifyClientOrTunnelAuth` with no verifier).
pub fn client(
    query: Option<&str>,
    h: &HeaderMap,
    role: Role,
    require_entitlement: bool,
) -> Option<(u16, &'static str)> {
    use goat2_pen_proto::wire::close_code::{NOT_ADMITTED, RELAY_AUTH};
    let (_, ticket, proto_err) = tunnel_subprotocols(h);
    if has_forbidden_auth_query(query) {
        return Some((RELAY_AUTH, "query auth forbidden"));
    }
    if let Some(reason) = proto_err {
        return Some((RELAY_AUTH, reason));
    }
    if !ticket.is_empty() && role != Role::Tunnel {
        return Some((RELAY_AUTH, "ws ticket only valid on tunnel"));
    }
    if entitlement_token(h).is_empty() {
        return require_entitlement.then_some((NOT_ADMITTED, REASON_ENTITLEMENT_REQUIRED));
    }
    Some((NOT_ADMITTED, REASON_NO_VERIFIER))
}

/// Whether an account room id is well formed (`ValidAccountID`): 1-128 bytes of letters, digits, `_-.:`, starting
/// with a letter or digit, with no `..`.
pub fn valid_account_id(id: &str) -> bool {
    let b = id.as_bytes();
    if b.is_empty() || b.len() > 128 || !b[0].is_ascii_alphanumeric() || id.contains("..") {
        return false;
    }
    b[1..]
        .iter()
        .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
}

#[cfg(test)]
mod tests {
    use hyper::header::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn tokens_come_from_bearer_or_the_entitlement_header() {
        assert_eq!(
            entitlement_token(&headers(&[("authorization", "Bearer  abc ")])),
            "abc"
        );
        assert_eq!(
            entitlement_token(&headers(&[("authorization", "bearer x")])),
            "x"
        );
        assert_eq!(
            entitlement_token(&headers(&[("authorization", "Bearer ")])),
            ""
        );
        assert_eq!(
            entitlement_token(&headers(&[("authorization", "Basic abc")])),
            ""
        );
        assert_eq!(
            entitlement_token(&headers(&[("x-pen-entitlement", " t ")])),
            "t"
        );
    }

    #[test]
    fn clients_are_refused_as_go_refuses_them_without_a_verifier() {
        let none = HeaderMap::new();
        assert_eq!(client(None, &none, Role::Client, false), None);
        assert_eq!(
            client(Some("channel=control"), &none, Role::Client, false),
            None
        );
        assert_eq!(
            client(None, &none, Role::Client, true),
            Some((4401, "relay entitlement required"))
        );
        assert_eq!(
            client(Some("Token=x"), &none, Role::Client, false),
            Some((4403, "query auth forbidden"))
        );
        let ticket = headers(&[("sec-websocket-protocol", "pen-v2, pen-ticket.abc")]);
        assert_eq!(
            client(None, &ticket, Role::Client, false),
            Some((4403, "ws ticket only valid on tunnel"))
        );
        let twice = headers(&[
            ("sec-websocket-protocol", "pen-ticket.a"),
            ("sec-websocket-protocol", "pen-ticket.b"),
        ]);
        assert_eq!(
            client(None, &twice, Role::Client, false),
            Some((4403, "duplicate ws ticket"))
        );
        let bearer = headers(&[("authorization", "Bearer t")]);
        assert_eq!(
            client(None, &bearer, Role::Client, false),
            Some((4401, "relay entitlement verifier not configured"))
        );
    }

    #[test]
    fn account_ids_validate_as_go() {
        for ok in ["a", "acct-1", "A:b_c.d", &"x".repeat(128)] {
            assert!(valid_account_id(ok), "{ok}");
        }
        for bad in ["", "-a", "a..b", "a/b", "a b", &"x".repeat(129)] {
            assert!(!valid_account_id(bad), "{bad}");
        }
    }
}
