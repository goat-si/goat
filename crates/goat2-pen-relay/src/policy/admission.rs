//! Entitlement admission: what a socket's entitlement lets it do at the upgrade (`verifyClientEntitlement`,
//! `verifyUplinkEntitlement`), the upgrade's revocation JWT, revocation and owner-lineage checks, the in-band renewal
//! of an uplink's entitlement, and revoking entitlements with the kicks that follow.
//!
//! Ports: `pen/internal/relayserver/relayserver.go` (`entitlementRequired`, `multiTenantEntitlement`,
//! `verifyEntitlementTokenFor`, `verifyClientEntitlement`, `verifyUplinkEntitlement`, `uplinkScopeOK`,
//! `RevokeEntitlement`, `RevokeAccountEntitlements*`, `RevokeNodeEntitlements*`, the JWT and owner-lineage steps of
//! the upgrade, lines 610-650, and the re-check after a socket joins, lines 782-800), `authrefresh.go`
//! (`authRefreshOffered`, `renewUplinkAuth`), `observe.go` (`reasonEntitlementRequired`).

use goat2_pen_proto::renewal;
use goat2_pen_proto::wire::close_code;
use hyper::header::HeaderMap;

use super::core::Policy;
use super::entitlement::{Entitlement, EntitlementError, extract_entitlement_token};
use super::gostr::trim_space;
use super::gotime::GoTime;
use super::jwt::first_non_empty;
use super::revocation::{CODE_OWNER_CONFLICT, CODE_REVOKED};
use super::route_auth::{decode_route_token_hash, equal_route_token_digest};
use super::sockets::SocketKicks;

/// The refusal of a token-less socket under `require_entitlement`; the observe counters count by it.
pub const REASON_ENTITLEMENT_REQUIRED: &str = "relay entitlement required";

/// Scopes a client or tunnel needs outside multi-tenant mode (any one, or a legacy token without scopes).
const CLIENT_SCOPES: &[&str] = &[
    "relay",
    "client",
    "relay:client",
    "tunnel",
    "relay:tunnel",
    "uplink",
    "relay:uplink",
    "control",
    "relay:control",
];

/// A socket refused after the upgrade: accepted, then closed with `code` and `reason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CloseRefusal {
    pub code: u16,
    pub reason: &'static str,
}

/// How an uplink's entitlement check refuses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UplinkRefusal {
    /// An HTTP answer (`http.Error(w, reason, status)`), before any upgrade.
    Http { status: u16, reason: &'static str },
    /// Accepted, then closed.
    Close(CloseRefusal),
}

/// An HTTP refusal of an upgrade.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HttpRefusal {
    pub status: u16,
    pub reason: &'static str,
}

/// What the upgrade's JWT step binds to the socket (zero values when it carried none).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SocketJwt {
    pub jti: String,
    pub sub: String,
    pub iat: GoTime,
    pub expires_at: GoTime,
    pub owner_account_id: String,
    pub owner_lineage_id: String,
}

/// One answer to an in-band renewal (`renewUplinkAuth`).
#[derive(Clone, Debug, PartialEq)]
pub enum Renewal {
    /// Malformed: end the uplink with [`close_code::UNSUPPORTED_DATA`].
    Fail,
    /// Send this `auth-no:<seq>:<reason>` text; nothing changes.
    No(String),
    /// Verified. Under the core's lock, refuse with `revoked` when [`Policy::renewal_revoked`] says so; else make
    /// `ent` the uplink's entitlement, rebind its quota, re-arm its expiry and, if that leaves the uplink open, send
    /// `ok`.
    Accept {
        ent: Box<Entitlement>,
        ok: String,
        revoked: String,
    },
}

/// An uplink's renewal state (`lastAuthRefresh`).
#[derive(Clone, Copy, Debug, Default)]
pub struct RenewalState {
    pub last: GoTime,
}

fn close(code: u16, reason: &'static str) -> CloseRefusal {
    CloseRefusal { code, reason }
}

impl Policy {
    /// `entitlementRequired`.
    pub fn entitlement_required(&self) -> bool {
        self.config.require_entitlement
    }

    /// `multiTenantEntitlement`: entitlements required without a single-mesh room, so explicit scopes rule.
    pub fn multi_tenant_entitlement(&self) -> bool {
        self.entitlement_required()
            && self
                .entitlements
                .as_ref()
                .is_some_and(|v| v.expected_room.is_empty())
    }

    /// `verifyEntitlementTokenFor`: verify `token` presented on a socket whose request origin is `origin`; an `aud`
    /// claim must name that origin unless the verifier fixes the audience itself.
    pub fn verify_entitlement_token_for(
        &self,
        token: &[u8],
        origin: &str,
    ) -> Result<Entitlement, EntitlementError> {
        let Some(v) = &self.entitlements else {
            return Err(EntitlementError::Untrusted(None));
        };
        let ent = v.verify_at(token, self.entitlement_now())?;
        if !ent.audience.is_empty()
            && v.expected_audience.is_empty()
            && !origin.is_empty()
            && ent.audience != origin
        {
            return Err(EntitlementError::Audience);
        }
        Ok(ent)
    }

    /// `verifyClientEntitlement`: the entitlement of a client or tunnel upgrade (`None` for an anonymous one), or
    /// the close it gets.
    pub fn verify_client_entitlement(
        &self,
        headers: &HeaderMap,
        origin: &str,
    ) -> Result<Option<Entitlement>, CloseRefusal> {
        let token = extract_entitlement_token(headers);
        if token.is_empty() {
            if self.entitlement_required() {
                return Err(close(close_code::NOT_ADMITTED, REASON_ENTITLEMENT_REQUIRED));
            }
            return Ok(None);
        }
        if self.entitlements.is_none() {
            return Err(close(
                close_code::NOT_ADMITTED,
                "relay entitlement verifier not configured",
            ));
        }
        let ent = match self.verify_entitlement_token_for(&token, origin) {
            Ok(e) => e,
            Err(EntitlementError::Revoked) => {
                return Err(close(close_code::RELAY_AUTH, "relay entitlement revoked"));
            }
            Err(_) => return Err(close(close_code::NOT_ADMITTED, "invalid relay entitlement")),
        };
        if ent.onboarding() {
            return Ok(Some(ent));
        }
        if !ent.can_relay() {
            return Err(close(
                close_code::NOT_ADMITTED,
                "relay disabled for entitlement",
            ));
        }
        let scoped = if self.multi_tenant_entitlement() {
            ent.has_client_scope()
        } else {
            ent.allows_scope(CLIENT_SCOPES)
        };
        if !scoped {
            return Err(close(close_code::RELAY_AUTH, "entitlement scope denied"));
        }
        Ok(Some(ent))
    }

    /// `verifyUplinkEntitlement`: the entitlement of an uplink upgrade for `node_id` (`None` for an anonymous one).
    pub fn verify_uplink_entitlement(
        &self,
        headers: &HeaderMap,
        origin: &str,
        node_id: &str,
    ) -> Result<Option<Entitlement>, UplinkRefusal> {
        let http = |reason| UplinkRefusal::Http {
            status: 403,
            reason,
        };
        let token = extract_entitlement_token(headers);
        if token.is_empty() {
            if self.entitlement_required() {
                return Err(http(REASON_ENTITLEMENT_REQUIRED));
            }
            return Ok(None);
        }
        if self.entitlements.is_none() {
            return Err(http("relay entitlement verifier not configured"));
        }
        let ent = match self.verify_entitlement_token_for(&token, origin) {
            Ok(e) => e,
            Err(EntitlementError::Revoked) => return Err(http("relay entitlement revoked")),
            Err(_) => return Err(http("invalid relay entitlement")),
        };
        if !ent.can_relay() {
            return Err(http("relay disabled for entitlement"));
        }
        if !self.uplink_scope_ok(&ent) {
            if self.multi_tenant_entitlement() {
                return Err(UplinkRefusal::Close(close(
                    close_code::RELAY_AUTH,
                    "entitlement uplink scope required",
                )));
            }
            return Err(http("entitlement scope denied"));
        }
        if ent.node_id.is_empty() || ent.node_id != node_id {
            return Err(http("entitlement node mismatch"));
        }
        Ok(Some(ent))
    }

    /// `uplinkScopeOK`.
    pub fn uplink_scope_ok(&self, ent: &Entitlement) -> bool {
        if self.multi_tenant_entitlement() {
            ent.has_uplink_scope()
        } else {
            ent.allows_scope(&["relay", "uplink", "relay:uplink"])
        }
    }

    /// Whether a client or tunnel that declared the control channel (`?channel=control`) gets it: with entitlements in
    /// play only a non-onboarding entitlement with the control scope does; on an anonymous relay every one does.
    pub fn control_channel(&self, ent: Option<&Entitlement>) -> bool {
        if self.entitlement_required() || ent.is_some() {
            ent.is_some_and(|e| !e.onboarding() && e.has_control_scope())
        } else {
            true
        }
    }

    /// The upgrade's JWT step (`relayserver.go:610-650`): verify the revocation JWT, bind it to `node_id` and the
    /// entitlement's account, refuse a revoked one, and check the owner lineage it claims.
    pub fn check_upgrade_jwt(
        &self,
        headers: &HeaderMap,
        node_id: &str,
        ent: Option<&Entitlement>,
        kicks: &dyn SocketKicks,
    ) -> Result<SocketJwt, HttpRefusal> {
        let refuse = |status, reason| HttpRefusal { status, reason };
        let mut claims = None;
        if let Some(v) = &self.jwt {
            claims = v
                .verify_request(headers, self.now())
                .map_err(|_| refuse(401, "unauthorized"))?;
            match &claims {
                None if self.config.jwt_required => return Err(refuse(401, "unauthorized")),
                Some(c) if !c.node_id.is_empty() && c.node_id != node_id => {
                    return Err(refuse(403, "forbidden"));
                }
                Some(c)
                    if ent.is_some_and(|e| {
                        !c.account_id.is_empty()
                            && !e.account_id.is_empty()
                            && c.account_id != e.account_id
                    }) =>
                {
                    return Err(refuse(403, "forbidden"));
                }
                _ => {}
            }
        }
        let mut out = SocketJwt::default();
        if let Some(c) = &claims {
            out = SocketJwt {
                jti: c.jti.clone(),
                sub: c.subject.clone(),
                iat: c.issued_at,
                expires_at: c.expires_at,
                owner_account_id: first_non_empty(&c.account_id, &c.subject),
                owner_lineage_id: c.owner_lineage_id.clone(),
            };
        }
        if (claims.is_some() || ent.is_none())
            && self.is_jwt_revoked_at(&out.jti, &out.sub, node_id, out.iat)
        {
            return Err(refuse(401, "token revoked"));
        }
        if !out.owner_account_id.is_empty()
            && !out.owner_lineage_id.is_empty()
            && self
                .verify_owner_lineage_handshake(&out.owner_account_id, &out.owner_lineage_id, kicks)
                .is_err()
        {
            return Err(refuse(409, "owner lineage conflict"));
        }
        Ok(out)
    }

    /// The re-check once a socket joined (`relayserver.go:782-800`), so a revocation or transfer racing the handshake
    /// still ends it: the close code, or `None` to keep it. `competing_owner` is what the core saw when it registered
    /// the socket.
    pub fn recheck_joined(
        &self,
        node_id: &str,
        ent: Option<&Entitlement>,
        jwt: &SocketJwt,
        competing_owner: bool,
    ) -> Option<u16> {
        if let (Some(e), Some(v)) = (ent, &self.entitlements)
            && v.is_revoked_at(e, self.entitlement_now())
        {
            return Some(close_code::RELAY_AUTH);
        }
        // Go reads the clock afresh for each check (relayserver.go:791-798, revocation.go:797-799).
        if ((!jwt.jti.is_empty() || !jwt.sub.is_empty() || ent.is_none())
            && self.is_jwt_revoked_at(&jwt.jti, &jwt.sub, node_id, jwt.iat))
            || (!jwt.expires_at.is_zero() && !jwt.expires_at.after(self.now()))
        {
            return Some(CODE_REVOKED);
        }
        if competing_owner
            || (!jwt.owner_account_id.is_empty()
                && !jwt.owner_lineage_id.is_empty()
                && self
                    .owner_slots
                    .verify_connection(&jwt.owner_account_id, &jwt.owner_lineage_id, self.now())
                    .is_err())
        {
            return Some(CODE_OWNER_CONFLICT);
        }
        None
    }

    /// `authRefreshOffered`: the relay takes in-band renewals, checks entitlements, the uplink authenticated with one,
    /// and no JWT expiry bounds it.
    pub fn auth_refresh_offered(&self, has_entitlement: bool, jwt_expires_at: GoTime) -> bool {
        !self.config.no_auth_refresh
            && self.entitlements.is_some()
            && has_entitlement
            && jwt_expires_at.is_zero()
    }

    /// `renewUplinkAuth` up to the swap: one `auth:<seq>:<token>` from the uplink of `node_id` holding `current`.
    pub fn renew_uplink_auth(
        &self,
        state: &mut RenewalState,
        node_id: &str,
        current: &Entitlement,
        origin: &str,
        text: &str,
    ) -> Renewal {
        self.renew_uplink_auth_with_route_token(state, node_id, current, origin, text, None)
    }

    /// `renewUplinkAuth` with Stage 3 route-token-hash binding enforcement.
    pub fn renew_uplink_auth_with_route_token(
        &self,
        state: &mut RenewalState,
        node_id: &str,
        current: &Entitlement,
        origin: &str,
        text: &str,
        uplink_route_token_hash: Option<[u8; 32]>,
    ) -> Renewal {
        let body = text.strip_prefix(renewal::PREFIX).unwrap_or(text);
        let Some((seq, tok)) = body.split_once(':') else {
            return Renewal::Fail;
        };
        if seq.is_empty()
            || seq.len() > renewal::MAX_SEQ_DIGITS
            || !seq.bytes().all(|c| c.is_ascii_digit())
        {
            return Renewal::Fail;
        }
        let no = |reason: &str| Renewal::No(format!("{}{seq}:{reason}", renewal::NO_PREFIX));
        let now = self.entitlement_now();
        let every = super::gotime::duration_nanos(renewal::RELAY_MIN_INTERVAL);
        if !state.last.is_zero() && now.nanos_since(state.last) < every {
            return no("too soon");
        }
        state.last = now;
        let ent = match self.verify_entitlement_token_for(trim_space(tok.as_bytes()), origin) {
            Ok(e) => e,
            Err(_) => return no("invalid entitlement"),
        };
        if !ent.can_relay() {
            return no("relay disabled for entitlement");
        }
        if !self.uplink_scope_ok(&ent) {
            return no("entitlement scope denied");
        }
        if ent.node_id.is_empty() || ent.node_id != node_id {
            return no("entitlement node mismatch");
        }
        if ent.account_id != current.account_id {
            return no("entitlement account mismatch");
        }
        if ent.expires_at <= current.expires_at {
            return no("entitlement not later");
        }
        if !ent.route_token_hash.is_empty() {
            let want = decode_route_token_hash(&ent.route_token_hash);
            let ok = match (uplink_route_token_hash, want) {
                (Some(got), Some(w)) => equal_route_token_digest(&got, &w),
                _ => false,
            };
            if !ok {
                return no("entitlement route token mismatch");
            }
        } else if !current.route_token_hash.is_empty() {
            return no("entitlement route token mismatch");
        }
        let ok = format!("{}{seq}:{}", renewal::OK_PREFIX, ent.expires_at);
        let Renewal::No(revoked) = no("relay entitlement revoked") else {
            return Renewal::Fail;
        };
        Renewal::Accept {
            ent: Box::new(ent),
            ok,
            revoked,
        }
    }

    /// The check a renewal makes under the core's lock before the swap.
    pub fn renewal_revoked(&self, ent: &Entitlement) -> bool {
        self.entitlements
            .as_ref()
            .is_some_and(|v| v.is_revoked_at(ent, self.entitlement_now()))
    }

    /// `RevokeEntitlement`: revoke `jti` until `until` (zero: indefinitely) and end every socket and account room
    /// authenticated with it. Returns how many were ended.
    pub fn revoke_entitlement(&self, jti: &str, until: GoTime, kicks: &dyn SocketKicks) -> usize {
        if jti.is_empty() {
            return 0;
        }
        if let Some(v) = &self.entitlements {
            v.revoke_jti_at(jti, until, self.entitlement_now());
        }
        kicks.kick_entitlements(&|e| e.jti == jti)
    }

    /// `RevokeAccountEntitlementsBefore`: revoke the account's entitlements issued at or before `revoked_at` (zero:
    /// now) and end the sockets holding one.
    pub fn revoke_account_entitlements_before(
        &self,
        account_id: &str,
        revoked_at: GoTime,
        until: GoTime,
        kicks: &dyn SocketKicks,
    ) -> usize {
        if account_id.is_empty() {
            return 0;
        }
        let now = self.entitlement_now();
        let at = if revoked_at.is_zero() {
            now
        } else {
            revoked_at
        };
        if let Some(v) = &self.entitlements {
            v.revoke_account_before(account_id, at, until, now);
        }
        kicks.kick_entitlements(&|e| e.account_id == account_id && issued_by(e, at))
    }

    /// `RevokeAccountEntitlements`.
    pub fn revoke_account_entitlements(
        &self,
        account_id: &str,
        until: GoTime,
        kicks: &dyn SocketKicks,
    ) -> usize {
        self.revoke_account_entitlements_before(account_id, self.entitlement_now(), until, kicks)
    }

    /// `RevokeNodeEntitlementsBefore`.
    pub fn revoke_node_entitlements_before(
        &self,
        node_id: &str,
        revoked_at: GoTime,
        until: GoTime,
        kicks: &dyn SocketKicks,
    ) -> usize {
        if node_id.is_empty() {
            return 0;
        }
        let now = self.entitlement_now();
        let at = if revoked_at.is_zero() {
            now
        } else {
            revoked_at
        };
        if let Some(v) = &self.entitlements {
            v.revoke_node_before(node_id, at, until, now);
        }
        kicks.kick_entitlements(&|e| e.node_id == node_id && issued_by(e, at))
    }

    /// `RevokeNodeEntitlements`.
    pub fn revoke_node_entitlements(
        &self,
        node_id: &str,
        until: GoTime,
        kicks: &dyn SocketKicks,
    ) -> usize {
        self.revoke_node_entitlements_before(node_id, self.entitlement_now(), until, kicks)
    }
}

/// Issued at or before `at`, or without `iat`.
fn issued_by(e: &Entitlement, at: GoTime) -> bool {
    e.issued_at <= 0 || !GoTime::unix(e.issued_at, 0).after(at)
}
