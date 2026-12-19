//! Helpers for extracting credentials and validating account IDs on socket routes. Full entitlement, ticket,
//! revocation and owner-lineage verdicts are handled by [`crate::policy::Policy`].

use hyper::header::HeaderMap;

use super::http::{header_get, header_values, query_pairs};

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
        use std::sync::Arc;

        use crate::clock::SystemClock;
        use crate::hooks::Role;
        use crate::policy::{Policy, PolicyConfig, PolicyHandles};

        let check = |query: Option<&str>, h: &HeaderMap, role: Role, req: bool| {
            let cfg = PolicyConfig {
                require_entitlement: req,
                ..PolicyConfig::default()
            };
            let p = Policy::new(cfg, false, Arc::new(SystemClock), PolicyHandles::default());
            p.verify_client_or_tunnel_auth(h, query, role, "aaaaaaaaaaaaaaaaaaaaaaaaaa", "")
                .result
                .err()
                .map(|c| (c.code, c.reason))
        };
        let none = HeaderMap::new();
        assert_eq!(check(None, &none, Role::Client, false), None);
        assert_eq!(
            check(Some("channel=control"), &none, Role::Client, false),
            None
        );
        assert_eq!(
            check(None, &none, Role::Client, true),
            Some((4401, "relay entitlement required"))
        );
        assert_eq!(
            check(Some("Token=x"), &none, Role::Client, false),
            Some((4403, "query auth forbidden"))
        );
        let ticket = headers(&[("sec-websocket-protocol", "pen-v2, pen-ticket.abc")]);
        assert_eq!(
            check(None, &ticket, Role::Client, false),
            Some((4403, "ws ticket only valid on tunnel"))
        );
        let twice = headers(&[
            ("sec-websocket-protocol", "pen-ticket.a"),
            ("sec-websocket-protocol", "pen-ticket.b"),
        ]);
        assert_eq!(
            check(None, &twice, Role::Client, false),
            Some((4403, "duplicate ws ticket"))
        );
        let bearer = headers(&[("authorization", "Bearer t")]);
        assert_eq!(
            check(None, &bearer, Role::Client, false),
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
