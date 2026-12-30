//! Account rooms and push share [`EntitlementGate`] for request identity and verification. [`Grant`] exposes
//! verified claims. Ports of `pen/internal/relayserver/accountroom.go`, `push.go`, `push_http.go`,
//! `push_provider.go`, `push_jwt.go`, `push_apns.go` and `push_fcm.go`.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use hyper::http::request::Parts;

use crate::service::Peer;

pub mod account_room;
pub mod push;

/// Verified entitlement fields available to extensions (`entitlement.go:117-260`).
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
    /// A positive cap enables account-room metering even when disabled globally (`accountroom.go:208`).
    fn cap_bytes(&self) -> u64;
    /// A positive rate enables account-room quotas even when disabled globally (`accountroom.go:225`).
    fn effective_rate_bytes_per_sec(&self) -> f64;
    /// `IssuedAt`, Unix seconds; 0 when the token has none. Revocations cut off by issue time compare against it.
    fn issued_at(&self) -> i64;
    /// `IsUnmetered`: the account's metered sessions are not charged against a cap.
    fn is_unmetered(&self) -> bool;
    /// Entitlement control allowance, zero if unset (`meter.go`'s `applyEntitlement`).
    fn control_rate(&self) -> f64;
    fn control_burst(&self) -> f64;

    /// Expose the full [`crate::policy::Entitlement`] when available for revocation checks and kicks.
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
    /// Without a verifier all account-room and push requests fail with 403.
    fn configured(&self) -> bool;
    /// Prefer the bearer token over `X-Pen-Entitlement`. Return empty if neither is present.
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
    /// Source IPv4, IPv6 /64 or trusted proxy's forwarded address.
    fn source_key(&self, req: &Parts, peer: Peer) -> String;
    /// `requestOrigin`: the public origin, else `wss://<Host>` over TLS and `ws://<Host>` without.
    fn request_origin(&self, req: &Parts, peer: Peer) -> String;
}
