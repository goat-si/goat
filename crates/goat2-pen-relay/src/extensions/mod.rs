//! Extensions beside the node and client sessions: account rooms (`/v1/account-room/<account>`, members proving an
//! account with an entitlement and the `pen-account-room-v1` challenge) and push (`/v1/push/*`: device
//! registration, signed notify requests, per-device, per-host and per-source rate limits, coalescing and dedupe,
//! delivery workers, and the APNs (ES256 provider tokens, HTTP/2) and FCM (RS256 service-account OAuth) providers).
//! The push service is a handle passed to the core, as Go's `Server.Push`.
//!
//! Both extensions need a verified entitlement and a few facts only the core knows (a request's source key and
//! origin, the entitlement clock, revocations). P3-C ports `Entitlement` and its verifier and P3-A owns the core, so
//! the extensions reach them through the ports in this file: [`Grant`] (what an extension reads from a verified
//! entitlement) and [`EntitlementGate`] (Go's `s.Entitlements` and the `Server` helpers around it). P3-A's
//! wiring implements them over P3-C's types; the tests here implement them over fakes.
//!
//! Ports: `pen/internal/relayserver/accountroom.go`, `push.go`, `push_http.go`, `push_provider.go`,
//! `push_jwt.go`, `push_apns.go`, `push_fcm.go`.
//!
//! Owner: lane P3-D (with `serve/`).

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use hyper::http::request::Parts;

use crate::service::Peer;

pub mod account_room;
pub mod push;

/// What an extension reads from a verified entitlement (P3-C's `Entitlement`, `entitlement.go:117-260`). The
/// methods keep Go's names and meaning; P3-C's type implements this trait in the wiring PR.
pub trait Grant: Send + Sync + 'static {
    /// `AccountID`.
    fn account_id(&self) -> &str;
    /// `NodeID`, empty when the entitlement names no node.
    fn node_id(&self) -> &str;
    /// `ExpiresAt`, Unix seconds; 0 when it never expires.
    fn expires_at(&self) -> i64;
    /// `CanRelay`.
    fn can_relay(&self) -> bool;
    /// `HasScope`.
    fn has_scope(&self, scope: &str) -> bool;
    /// `AllowsScope`: true when the entitlement lists no scopes or any of `scopes`.
    fn allows_scope(&self, scopes: &[&str]) -> bool;
    /// `HasUplinkScope`.
    fn has_uplink_scope(&self) -> bool;
    /// `HasClientScope`.
    fn has_client_scope(&self) -> bool;
    /// `JTI`, empty when the token has none: revocation by jti kicks account-room members through it.
    fn jti(&self) -> &str;
    /// `CapBytes`: a per-entitlement metered cap; above 0 an account room attaches the account's meter even when the
    /// relay does not meter (`accountroom.go:208`).
    fn cap_bytes(&self) -> u64;
    /// `EffectiveRateBytesPerSec`: above 0 an account room attaches a quota bucket even when the relay enforces no
    /// quota (`accountroom.go:225`).
    fn effective_rate_bytes_per_sec(&self) -> f64;
    /// `IssuedAt`, Unix seconds; 0 when the token has none. Revocations cut off by issue time compare against it.
    fn issued_at(&self) -> i64;
    /// `IsUnmetered`: the account's metered sessions are not charged against a cap.
    fn is_unmetered(&self) -> bool;
    /// `ControlRate` and `ControlBurst`: the entitlement's own control allowance, 0 when it sets none
    /// (`meter.go` `applyEntitlement`).
    fn control_rate(&self) -> f64;
    fn control_burst(&self) -> f64;

    /// Returns the concrete [`crate::policy::Entitlement`] when backed by one, so revocation checks and kicks see
    /// the full verified entitlement without losing fields.
    fn as_entitlement(&self) -> Option<&crate::policy::Entitlement> {
        None
    }
}

impl Grant for crate::policy::Entitlement {
    fn account_id(&self) -> &str {
        &self.account_id
    }
    fn node_id(&self) -> &str {
        &self.node_id
    }
    fn expires_at(&self) -> i64 {
        self.expires_at
    }
    fn can_relay(&self) -> bool {
        self.can_relay()
    }
    fn has_scope(&self, scope: &str) -> bool {
        self.has_scope(scope)
    }
    fn allows_scope(&self, scopes: &[&str]) -> bool {
        self.allows_scope(scopes)
    }
    fn has_uplink_scope(&self) -> bool {
        self.has_uplink_scope()
    }
    fn has_client_scope(&self) -> bool {
        self.has_client_scope()
    }
    fn jti(&self) -> &str {
        &self.jti
    }
    fn cap_bytes(&self) -> u64 {
        self.cap_bytes
    }
    fn effective_rate_bytes_per_sec(&self) -> f64 {
        self.effective_rate_bytes_per_sec()
    }
    fn issued_at(&self) -> i64 {
        self.issued_at
    }
    fn is_unmetered(&self) -> bool {
        self.is_unmetered()
    }
    fn control_rate(&self) -> f64 {
        self.control_rate
    }
    fn control_burst(&self) -> f64 {
        self.control_burst
    }
    fn as_entitlement(&self) -> Option<&crate::policy::Entitlement> {
        Some(self)
    }
}

/// Why a presented entitlement token was refused (Go's `ErrEntitlementRevoked` against every other error).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntitlementRefusal {
    /// `ErrEntitlementRevoked`: "relay entitlement revoked".
    Revoked,
    /// Any other verification error: "invalid relay entitlement".
    Invalid,
}

/// The relay's entitlement verifier and the `Server` helpers the extensions call around it.
pub trait EntitlementGate: Send + Sync + 'static {
    /// Whether a verifier is configured (Go's `s.Entitlements != nil`). Without one every account-room and push
    /// request is refused 403 "relay entitlement verifier not configured".
    fn configured(&self) -> bool;
    /// `extractEntitlementToken`: the bearer token of `Authorization`, else `X-Pen-Entitlement`; empty when
    /// neither carries one.
    fn token(&self, req: &Parts) -> String;
    /// `verifyEntitlementToken(r, token)`: verify against the request's origin and the entitlement clock.
    fn verify(
        &self,
        req: &Parts,
        peer: Peer,
        token: &str,
    ) -> Result<Arc<dyn Grant>, EntitlementRefusal>;
    /// `multiTenantEntitlement`: entitlements are required and not pinned to one room.
    fn multi_tenant(&self) -> bool;
    /// `s.Entitlements.isRevokedAt(ent, s.entitlementNow())`; false without a verifier.
    fn is_revoked(&self, grant: &dyn Grant) -> bool;
    /// `entitlementNow`.
    fn now(&self) -> SystemTime;
    /// `s.Entitlements.skew()`, or `DefaultEntitlementSkew` without a verifier.
    fn skew(&self) -> Duration;
    /// `clientSourceKey`: the per-source key (an IPv4 address or an IPv6 /64, or a trusted proxy's forwarded
    /// address).
    fn source_key(&self, req: &Parts, peer: Peer) -> String;
    /// `requestOrigin`: the public origin, else `wss://<Host>` over TLS and `ws://<Host>` without.
    fn request_origin(&self, req: &Parts, peer: Peer) -> String;
}
