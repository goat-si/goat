//! Policy: who may use the relay. Ed25519 entitlement JWTs (verification, scopes, revocation by jti, account and
//! node) and their in-band renewal, revocation and owner-lineage JWTs (HS256 and EdDSA), the revocation store with
//! its push and resumable stream endpoints, the one-slot owner lineage registry and its endpoints, single-use browser
//! WS tickets (`POST /v2/ws-ticket`, the `pen-v2` and `pen-ticket.` subprotocols), multitenancy (sockets per
//! owner account, kicks on revocation), and which proxy headers name a request's source. Its errors keep Go's
//! messages (`relayserver: ...`). The core (P3-A) asks it at each upgrade and in-band renewal; it never holds the
//! core's locks.
//!
//! Ports: `pen/internal/relayserver/entitlement.go`, `authrefresh.go`, `revocation.go`, `ownerslot.go`,
//! `ws_ticket.go`, and the trusted-proxy rules of `relayserver.go` (`isTrustedProxy`, `clientSourceKey`'s
//! header walk).
//!
//! Owner: lane P3-C (with `accounting/`).
//! Scaffolded by P3-0; the scope and gate are in `docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md` ("Phase 3").

pub mod admission;
pub mod core;
pub mod entitlement;
pub mod gojson;
pub mod gostr;
pub mod gotime;
pub mod http;
pub mod jwt;
pub mod ownerslot;
pub mod proxy;
pub mod revocation;
pub mod revstream;
pub mod route_auth;
pub mod sockets;
pub mod verifier;
pub mod ws_ticket;

pub use core::{Policy, PolicyHandles};
pub use entitlement::{Entitlement, EntitlementError};
pub use gotime::GoTime;
pub use sockets::{NoSockets, SocketKicks, SocketView};
pub use verifier::EntitlementVerifier;

use std::fmt;
use std::time::Duration;

use zeroize::Zeroizing;

use crate::contract::or_default;

/// The header that carries revocation and owner-lineage bearer tokens, apart from the entitlement's
/// `Authorization` (`RevocationAuthorizationHeader`).
pub const REVOCATION_AUTHORIZATION_HEADER: &str = "X-GOAT-Revocation-Authorization";
/// `DefaultWSTicketTTL`.
pub const DEFAULT_WS_TICKET_TTL: Duration = Duration::from_secs(30);
/// `DefaultMaxWSTickets`.
pub const DEFAULT_MAX_WS_TICKETS: usize = 16384;
/// `DefaultMaxWSTicketsPerAccount`.
pub const DEFAULT_MAX_WS_TICKETS_PER_ACCOUNT: usize = 64;
/// `DefaultWSTicketRatePerIP`, `DefaultWSTicketBurstPerIP`: pre-auth ticket requests per source.
pub const DEFAULT_WS_TICKET_RATE_PER_IP: f64 = 30.0;
pub const DEFAULT_WS_TICKET_BURST_PER_IP: f64 = 100.0;
/// `DefaultWSTicketAllowedOrigins`: the browser workspace origins.
pub const DEFAULT_WS_TICKET_ALLOWED_ORIGINS: [&str; 2] =
    ["https://nightly.app.trygoat.ai", "https://app.trygoat.ai"];
/// `DefaultMaxRevocations`.
pub const DEFAULT_MAX_REVOCATIONS: usize = 65536;
/// `DefaultRevocationTTL`, `MaxRevocationTTL`.
pub const DEFAULT_REVOCATION_TTL: Duration = Duration::from_secs(24 * 60 * 60);
pub const MAX_REVOCATION_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// `DefaultRevocationKeepalive`.
pub const DEFAULT_REVOCATION_KEEPALIVE: Duration = Duration::from_secs(15);
/// `DefaultMaxOwnerSlots`.
pub const DEFAULT_MAX_OWNER_SLOTS: usize = 65536;

/// An admin or stream bearer token. Empty disables its endpoints (404). Its `Debug` never shows the value.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Token(Zeroizing<String>);

impl Token {
    pub fn new(value: String) -> Self {
        Token(Zeroizing::new(value))
    }

    pub fn is_set(&self) -> bool {
        !self.0.is_empty()
    }

    /// The value, for the constant-time comparison and nothing else.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.is_set() {
            "Token(set)"
        } else {
            "Token(empty)"
        })
    }
}

/// The policy settings of `Server`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PolicyConfig {
    /// Refuse uplinks, clients and tunnels without a verified relay-allowed entitlement (`RequireEntitlement`).
    pub require_entitlement: bool,
    /// Require a valid `rt-*` `X-GOAT-Route-Token` preimage on every `/v1/node/<nodeId>` uplink upgrade
    /// (`RequireRouteToken`). False (default) preserves rollout compatibility while still protecting any
    /// live publisher that registered with a route token or entitlement `routeTokenHash`.
    pub require_route_token: bool,
    /// Neither advertise nor take the in-band entitlement renewal, as a relay from before contract v1.21
    /// (`NoAuthRefresh`).
    pub no_auth_refresh: bool,
    /// CORS origins of `POST /v2/ws-ticket`; empty means [`DEFAULT_WS_TICKET_ALLOWED_ORIGINS`].
    pub ws_ticket_allowed_origins: Vec<String>,
    /// Tickets only for entitlements with `browserWorkspace` (`RequireBrowserWorkspaceClaim`).
    pub require_browser_workspace_claim: bool,
    pub ws_ticket_ttl: Duration,
    pub max_ws_tickets: usize,
    pub max_ws_tickets_per_account: usize,
    pub ws_ticket_rate_per_ip: f64,
    pub ws_ticket_burst_per_ip: f64,
    /// Refuse upgrades without [`REVOCATION_AUTHORIZATION_HEADER`] when a JWT verifier is set (`JWTRequired`).
    pub jwt_required: bool,
    /// Gates `/revocations/push` and `/owner-slot*` (`RevocationAdminToken`); never accepted by the stream.
    pub revocation_admin_token: Token,
    /// Gates `GET /revocations/stream` (`RevocationStreamToken`); never accepted by the admin endpoints.
    pub revocation_stream_token: Token,
    pub revocation_keepalive: Duration,
    pub max_revocations: usize,
    pub revocation_ttl: Duration,
    pub max_owner_slots: usize,
    /// Proxies whose `X-Forwarded-For` (and, with [`PolicyConfig::trust_cf_connecting_ip`],
    /// `CF-Connecting-IP`) name a request's source; empty ignores every proxy header (`TrustProxyCIDRs`).
    pub trust_proxy_cidrs: Vec<ipnet::IpNet>,
    pub trust_cf_connecting_ip: bool,
}

impl PolicyConfig {
    pub fn ws_ticket_ttl(&self) -> Duration {
        if self.ws_ticket_ttl.is_zero() {
            DEFAULT_WS_TICKET_TTL
        } else {
            self.ws_ticket_ttl
        }
    }

    pub fn max_ws_tickets(&self) -> usize {
        or_default(self.max_ws_tickets, DEFAULT_MAX_WS_TICKETS)
    }

    pub fn max_ws_tickets_per_account(&self) -> usize {
        or_default(
            self.max_ws_tickets_per_account,
            DEFAULT_MAX_WS_TICKETS_PER_ACCOUNT,
        )
    }

    pub fn ws_ticket_rate_per_ip(&self) -> f64 {
        if self.ws_ticket_rate_per_ip > 0.0 {
            self.ws_ticket_rate_per_ip
        } else {
            DEFAULT_WS_TICKET_RATE_PER_IP
        }
    }

    pub fn ws_ticket_burst_per_ip(&self) -> f64 {
        if self.ws_ticket_burst_per_ip > 0.0 {
            self.ws_ticket_burst_per_ip
        } else {
            DEFAULT_WS_TICKET_BURST_PER_IP
        }
    }

    pub fn ws_ticket_allowed_origins(&self) -> Vec<&str> {
        if self.ws_ticket_allowed_origins.is_empty() {
            DEFAULT_WS_TICKET_ALLOWED_ORIGINS.to_vec()
        } else {
            self.ws_ticket_allowed_origins
                .iter()
                .map(String::as_str)
                .collect()
        }
    }

    pub fn revocation_keepalive(&self) -> Duration {
        if self.revocation_keepalive.is_zero() {
            DEFAULT_REVOCATION_KEEPALIVE
        } else {
            self.revocation_keepalive
        }
    }

    pub fn max_revocations(&self) -> usize {
        or_default(self.max_revocations, DEFAULT_MAX_REVOCATIONS)
    }

    /// `NewRevocationStore`'s default TTL: the setting or the default, never above [`MAX_REVOCATION_TTL`].
    pub fn revocation_ttl(&self) -> Duration {
        let ttl = if self.revocation_ttl.is_zero() {
            DEFAULT_REVOCATION_TTL
        } else {
            self.revocation_ttl
        };
        ttl.min(MAX_REVOCATION_TTL)
    }

    pub fn max_owner_slots(&self) -> usize {
        or_default(self.max_owner_slots, DEFAULT_MAX_OWNER_SLOTS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_defaults_match_go() {
        let p = PolicyConfig::default();
        assert_eq!(p.ws_ticket_ttl(), Duration::from_secs(30));
        assert_eq!(
            (p.max_ws_tickets(), p.max_ws_tickets_per_account()),
            (16384, 64)
        );
        assert_eq!(
            (p.ws_ticket_rate_per_ip(), p.ws_ticket_burst_per_ip()),
            (30.0, 100.0)
        );
        assert_eq!(
            p.ws_ticket_allowed_origins(),
            ["https://nightly.app.trygoat.ai", "https://app.trygoat.ai"]
        );
        assert_eq!(p.revocation_keepalive(), Duration::from_secs(15));
        assert_eq!(p.max_revocations(), 65536);
        assert_eq!(p.revocation_ttl(), Duration::from_secs(86400));
        assert_eq!(p.max_owner_slots(), 65536);
        assert!(!p.revocation_admin_token.is_set() && !p.revocation_stream_token.is_set());
    }

    #[test]
    fn set_values_win_and_the_revocation_ttl_is_clamped() {
        let p = PolicyConfig {
            ws_ticket_allowed_origins: vec!["https://example.test".into()],
            revocation_ttl: Duration::from_secs(30 * 24 * 60 * 60),
            max_owner_slots: 3,
            ..PolicyConfig::default()
        };
        assert_eq!(p.ws_ticket_allowed_origins(), ["https://example.test"]);
        assert_eq!(p.revocation_ttl(), MAX_REVOCATION_TTL);
        assert_eq!(p.max_owner_slots(), 3);
    }

    #[test]
    fn tokens_never_print_their_value() {
        let p = PolicyConfig {
            revocation_admin_token: Token::new("admin-secret-value".into()),
            ..PolicyConfig::default()
        };
        let shown = format!("{p:?}");
        assert!(!shown.contains("admin-secret-value"), "{shown}");
        assert!(
            shown.contains("Token(set)") && shown.contains("Token(empty)"),
            "{shown}"
        );
        assert_eq!(p.revocation_admin_token.expose(), "admin-secret-value");
    }
}
