//! The entitlement verifier (`EntitlementVerifier`): signature, claim and clock checks, and its three bounded revocation
//! tables (by jti, by account and by node) with Go's eviction order: when a table is full, the entry that expires first
//! goes, and entries without an expiry go last, oldest first.
//!
//! Ports: `pen/internal/relayserver/entitlement.go` (`EntitlementVerifier`, `entRevocationTable`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, RwLock, RwLockWriteGuard};
use std::time::Duration;

use ed25519_dalek::{Signature, Verifier as _, VerifyingKey};
use goat2_pen_proto::control::go_quote;
use goat2_pen_proto::strictjson::fold_eq;

use super::entitlement::{
    DEFAULT_ENTITLEMENT_SKEW, DEFAULT_MAX_ENTITLEMENT_REVOCATIONS, Entitlement, EntitlementError,
    MAX_COUNT, valid_account_id, valid_jti, valid_room_id, valid_scope, valid_vm_id,
};
use super::gojson::{self, Raw, b64url_decode};
use super::gotime::{GoTime, duration_nanos};
use super::route_auth::valid_route_token_hash;
use crate::clock::Clock;

const MAX_TOKEN_LEN: usize = 8192;
const MAX_KEY_ID_LEN: usize = 128;
const MAX_SCOPES: usize = 64;

fn malformed(detail: impl Into<String>) -> EntitlementError {
    EntitlementError::Malformed(Some(detail.into()))
}

#[derive(Clone, Copy, Debug)]
struct RevEntry {
    revoked_at: GoTime,
    until: GoTime,
    seq: u64,
}

type OrderKey = (bool, GoTime, u64, String);

fn order_key(key: &str, e: &RevEntry) -> OrderKey {
    // Finite expiries first, earliest first; indefinite ones after, oldest first (entRevocationHeap.Less).
    (e.until.is_zero(), e.until, e.seq, key.to_owned())
}

/// One bounded revocation table (`entRevocationTable`).
#[derive(Debug, Default)]
struct RevTable {
    entries: HashMap<String, RevEntry>,
    order: BTreeSet<OrderKey>,
    next_seq: u64,
}

impl RevTable {
    fn pop_first(&mut self) {
        if let Some(k) = self.order.pop_first() {
            self.entries.remove(&k.3);
        }
    }

    fn prune_expired(&mut self, now: GoTime) {
        while let Some((indefinite, until, _, _)) = self.order.first() {
            if *indefinite || now.before(*until) {
                break;
            }
            self.pop_first();
        }
    }

    fn delete_if_expired(&mut self, key: &str, now: GoTime) {
        let Some(e) = self.entries.get(key).copied() else {
            return;
        };
        if e.until.is_zero() || now.before(e.until) {
            return;
        }
        self.order.remove(&order_key(key, &e));
        self.entries.remove(key);
    }

    fn upsert(
        &mut self,
        key: &str,
        mut revoked_at: GoTime,
        mut until: GoTime,
        now: GoTime,
        max: usize,
        scoped: bool,
    ) {
        self.prune_expired(now);
        if !until.is_zero() && !now.before(until) {
            return;
        }
        if let Some(prev) = self.entries.get(key).copied() {
            if scoped && prev.revoked_at.after(revoked_at) {
                revoked_at = prev.revoked_at;
            }
            if prev.until.is_zero() || (!until.is_zero() && prev.until.after(until)) {
                until = prev.until;
            }
            self.order.remove(&order_key(key, &prev));
            self.next_seq += 1;
            let e = RevEntry {
                revoked_at,
                until,
                seq: self.next_seq,
            };
            self.order.insert(order_key(key, &e));
            self.entries.insert(key.to_owned(), e);
            return;
        }
        while self.entries.len() >= max && !self.order.is_empty() {
            self.pop_first();
        }
        self.next_seq += 1;
        let e = RevEntry {
            revoked_at,
            until,
            seq: self.next_seq,
        };
        self.order.insert(order_key(key, &e));
        self.entries.insert(key.to_owned(), e);
    }
}

#[derive(Debug, Default)]
struct Tables {
    jtis: RevTable,
    accounts: RevTable,
    nodes: RevTable,
}

/// A key resolver for kids missing from [`EntitlementVerifier::keys`] (`Lookup`).
pub type KeyLookup = Arc<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;
/// An external revocation check run after the built-in ones (`IsRevoked`).
pub type RevokedHook = Arc<dyn Fn(&Entitlement) -> bool + Send + Sync>;

/// Verifies compact Ed25519 entitlement tokens (`EntitlementVerifier`). Set the fields, then share it.
#[derive(Default)]
pub struct EntitlementVerifier {
    /// Trusted keys by kid; a key that is not 32 bytes is ignored, as in Go.
    pub keys: HashMap<String, Vec<u8>>,
    pub lookup: Option<KeyLookup>,
    /// When set, `iss` must equal it.
    pub issuer: String,
    /// When set, `aud` must equal it.
    pub expected_audience: String,
    /// When set, `room` must equal it (single-mesh relays).
    pub expected_room: String,
    /// Zero means [`DEFAULT_ENTITLEMENT_SKEW`].
    pub skew: Duration,
    /// The verifier's own clock (Go's `Now`); `None` means the relay's.
    pub now: Option<Arc<dyn Clock>>,
    pub is_revoked: Option<RevokedHook>,
    /// Bound of each revocation table; 0 means [`DEFAULT_MAX_ENTITLEMENT_REVOCATIONS`].
    pub max_revocations: usize,
    /// The revocations recorded so far (start empty: [`RevocationTables::default`]).
    pub tables: RevocationTables,
}

/// The verifier's revocation tables by jti, account and node (Go's unexported fields behind `revokeMu`).
#[derive(Debug, Default)]
pub struct RevocationTables(RwLock<Tables>);

impl fmt::Debug for EntitlementVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntitlementVerifier")
            .field("kids", &self.keys.keys().collect::<Vec<_>>())
            .field("issuer", &self.issuer)
            .field("expected_audience", &self.expected_audience)
            .field("expected_room", &self.expected_room)
            .field("skew", &self.skew)
            .finish_non_exhaustive()
    }
}

impl EntitlementVerifier {
    fn max_revocations(&self) -> usize {
        crate::contract::or_default(self.max_revocations, DEFAULT_MAX_ENTITLEMENT_REVOCATIONS)
    }

    /// The skew in force (`skew`).
    pub fn skew(&self) -> Duration {
        if self.skew.is_zero() {
            DEFAULT_ENTITLEMENT_SKEW
        } else {
            self.skew
        }
    }

    /// The verifier's clock, else `fallback` (Go's `entitlementNow`).
    pub fn now_or(&self, fallback: &dyn Clock) -> GoTime {
        GoTime::from_system(match &self.now {
            Some(c) => c.now(),
            None => fallback.now(),
        })
    }

    fn tables(&self) -> RwLockWriteGuard<'_, Tables> {
        self.tables.0.write().unwrap_or_else(|e| e.into_inner())
    }

    /// `RevokeJTIAt`: revoke `jti` until `until` (zero: indefinitely).
    pub fn revoke_jti_at(&self, jti: &str, until: GoTime, now: GoTime) {
        if jti.is_empty() {
            return;
        }
        let max = self.max_revocations();
        self.tables()
            .jtis
            .upsert(jti, GoTime::ZERO, until, now, max, false);
    }

    /// `RevokeAccountBefore`: revoke the account's entitlements issued at or before `revoked_at` (zero: `now`).
    pub fn revoke_account_before(
        &self,
        account_id: &str,
        revoked_at: GoTime,
        until: GoTime,
        now: GoTime,
    ) {
        if account_id.is_empty() {
            return;
        }
        let at = if revoked_at.is_zero() {
            now
        } else {
            revoked_at
        };
        let max = self.max_revocations();
        self.tables()
            .accounts
            .upsert(account_id, at, until, now, max, true);
    }

    /// `RevokeAccountAt`.
    pub fn revoke_account_at(&self, account_id: &str, until: GoTime, now: GoTime) {
        self.revoke_account_before(account_id, now, until, now);
    }

    /// `RevokeNodeBefore`.
    pub fn revoke_node_before(
        &self,
        node_id: &str,
        revoked_at: GoTime,
        until: GoTime,
        now: GoTime,
    ) {
        if node_id.is_empty() {
            return;
        }
        let at = if revoked_at.is_zero() {
            now
        } else {
            revoked_at
        };
        let max = self.max_revocations();
        self.tables()
            .nodes
            .upsert(node_id, at, until, now, max, true);
    }

    /// `RevokeNodeAt`.
    pub fn revoke_node_at(&self, node_id: &str, until: GoTime, now: GoTime) {
        self.revoke_node_before(node_id, now, until, now);
    }

    /// `IsJTIRevokedAt`; an expired entry is pruned.
    pub fn is_jti_revoked_at(&self, jti: &str, now: GoTime) -> bool {
        if jti.is_empty() {
            return false;
        }
        let mut t = self.tables();
        let Some(e) = t.jtis.entries.get(jti).copied() else {
            return false;
        };
        if e.until.is_zero() || now.before(e.until) {
            return true;
        }
        t.jtis.delete_if_expired(jti, now);
        false
    }

    /// Entries in the jti, account and node tables.
    pub fn revocation_lens(&self) -> (usize, usize, usize) {
        let t = self.tables();
        (
            t.jtis.entries.len(),
            t.accounts.entries.len(),
            t.nodes.entries.len(),
        )
    }

    /// `isRevokedAt`: the jti, the account (for tokens issued at or before its revocation, or without `iat`), the
    /// node (likewise), then the external hook. Expired entries met on the way are pruned.
    pub fn is_revoked_at(&self, e: &Entitlement, now: GoTime) -> bool {
        let issued_before =
            |at: GoTime| e.issued_at <= 0 || !GoTime::unix(e.issued_at, 0).after(at);
        {
            let mut t = self.tables();
            let mut hit = false;
            if !e.jti.is_empty()
                && let Some(x) = t.jtis.entries.get(&e.jti).copied()
            {
                if x.until.is_zero() || now.before(x.until) {
                    hit = true;
                } else {
                    t.jtis.delete_if_expired(&e.jti, now);
                }
            }
            if !hit
                && !e.account_id.is_empty()
                && let Some(x) = t.accounts.entries.get(&e.account_id).copied()
            {
                if x.until.is_zero() || now.before(x.until) {
                    hit = issued_before(x.revoked_at);
                } else {
                    t.accounts.delete_if_expired(&e.account_id, now);
                }
            }
            if !hit
                && !e.node_id.is_empty()
                && let Some(x) = t.nodes.entries.get(&e.node_id).copied()
            {
                if x.until.is_zero() || now.before(x.until) {
                    hit = issued_before(x.revoked_at);
                } else {
                    t.nodes.delete_if_expired(&e.node_id, now);
                }
            }
            if hit {
                return true;
            }
        }
        self.is_revoked.as_ref().is_some_and(|f| f(e))
    }

    /// `key`: the 32-byte key for `kid` from `keys`, else from `lookup`.
    fn key(&self, kid: &str) -> Option<Vec<u8>> {
        if kid.is_empty() || kid.len() > MAX_KEY_ID_LEN {
            return None;
        }
        if let Some(k) = self.keys.get(kid).filter(|k| k.len() == 32) {
            return Some(k.clone());
        }
        self.lookup
            .as_ref()
            .and_then(|f| f(kid))
            .filter(|k| k.len() == 32)
    }

    /// `VerifyAt`: parse and verify `token` at `now`.
    pub fn verify_at(&self, token: &[u8], now: GoTime) -> Result<Entitlement, EntitlementError> {
        if token.is_empty() || token.len() > MAX_TOKEN_LEN {
            return Err(EntitlementError::Malformed(None));
        }
        let p1 = match token.iter().position(|&c| c == b'.') {
            Some(p) if p > 0 => p,
            _ => return Err(EntitlementError::Malformed(None)),
        };
        let rest = &token[p1 + 1..];
        let p2 = match rest.iter().position(|&c| c == b'.') {
            Some(p) if p > 0 => p,
            _ => return Err(EntitlementError::Malformed(None)),
        };
        let sig_b64 = &rest[p2 + 1..];
        if sig_b64.contains(&b'.') || sig_b64.is_empty() {
            return Err(EntitlementError::Malformed(None));
        }
        let hdr_bytes = b64url_decode(&token[..p1]).ok_or_else(|| malformed("header encoding"))?;
        let hdr = JwsHeader::decode(&hdr_bytes).map_err(|_| malformed("header json"))?;
        if hdr.alg != "EdDSA" {
            return Err(malformed(format!(
                "unsupported alg {}",
                go_quote(hdr.alg.as_bytes())
            )));
        }
        if !hdr.typ.is_empty()
            && !fold_eq(&hdr.typ, "JWT")
            && !fold_eq(&hdr.typ, "pen-entitlement+jwt")
        {
            return Err(malformed(format!(
                "unsupported typ {}",
                go_quote(hdr.typ.as_bytes())
            )));
        }
        if hdr.kid.is_empty() || hdr.kid.len() > MAX_KEY_ID_LEN {
            return Err(malformed("missing kid"));
        }
        let Some(key) = self.key(&hdr.kid) else {
            return Err(EntitlementError::Untrusted(Some(format!(
                "unknown kid {}",
                go_quote(hdr.kid.as_bytes())
            ))));
        };
        let sig = b64url_decode(sig_b64)
            .and_then(|s| <[u8; 64]>::try_from(s.as_slice()).ok())
            .ok_or_else(|| malformed("signature encoding"))?;
        if !ed25519_verify_raw(&key, &token[..p1 + 1 + p2], &sig) {
            return Err(EntitlementError::Untrusted(Some(
                "invalid signature".into(),
            )));
        }
        let pay = b64url_decode(&rest[..p2]).ok_or_else(|| malformed("payload encoding"))?;
        let mut e = Entitlement::decode(&pay).map_err(|_| malformed("payload json"))?;
        if !e.account_id.is_empty() && !e.sub.is_empty() && e.account_id != e.sub {
            return Err(malformed("conflicting accountId and sub"));
        }
        if e.account_id.is_empty() {
            e.account_id = e.sub.clone();
        }
        if !valid_account_id(&e.account_id) {
            return Err(malformed("invalid accountId"));
        }
        if !e.jti.is_empty() && !valid_jti(&e.jti) {
            return Err(malformed("invalid jti"));
        }
        if !e.room.is_empty() && !valid_room_id(&e.room) {
            return Err(malformed("invalid room"));
        }
        if !self.expected_room.is_empty() && e.room != self.expected_room {
            return Err(malformed("room mismatch"));
        }
        if !e.vm.is_empty() && !valid_vm_id(&e.vm) {
            return Err(malformed("invalid vm"));
        }
        if !e.route_token_hash.is_empty() && !valid_route_token_hash(&e.route_token_hash) {
            return Err(malformed("invalid routeTokenHash"));
        }
        if e.scopes.len() > MAX_SCOPES {
            return Err(malformed("too many scopes"));
        }
        let mut seen = HashSet::new();
        for sc in &e.scopes {
            if !valid_scope(sc) {
                return Err(malformed("invalid scope"));
            }
            if !seen.insert(sc.as_str()) {
                return Err(malformed("duplicate scope"));
            }
        }
        if !self.issuer.is_empty() && e.issuer != self.issuer {
            return Err(EntitlementError::Issuer);
        }
        if !self.expected_audience.is_empty() && e.audience != self.expected_audience {
            return Err(EntitlementError::Audience);
        }
        if e.expires_at <= 0 {
            return Err(malformed("missing exp"));
        }
        let skew = duration_nanos(self.skew());
        if !now.before(GoTime::unix(e.expires_at, 0).add_nanos(skew)) {
            return Err(EntitlementError::Expired("expired"));
        }
        if e.not_before > 0 && GoTime::unix(e.not_before, 0).after(now.add_nanos(skew)) {
            return Err(EntitlementError::Expired("not yet valid"));
        }
        if e.issued_at > 0 && GoTime::unix(e.issued_at, 0).after(now.add_nanos(skew)) {
            return Err(EntitlementError::Expired("issued in the future"));
        }
        if e.cap_bytes > MAX_COUNT {
            return Err(malformed("capBytes out of range"));
        }
        for (v, name) in [
            (e.control_rate, "controlRate"),
            (e.control_burst, "controlBurst"),
            (e.max_rate_bytes_per_sec, "maxRateBytesPerSec"),
            (e.max_rate_mib_s, "maxRateMiBs"),
        ] {
            if !v.is_finite() || v < 0.0 {
                return Err(malformed(format!("invalid {name}")));
            }
        }
        e.key_id = hdr.kid;
        if self.is_revoked_at(&e, now) {
            return Err(EntitlementError::Revoked);
        }
        Ok(e)
    }

    /// `Verify`: [`EntitlementVerifier::verify_at`] on the verifier's clock, else the system clock.
    pub fn verify(&self, token: &[u8]) -> Result<Entitlement, EntitlementError> {
        self.verify_at(token, self.now_or(&crate::clock::SystemClock))
    }
}

fn ed25519_verify(key: &VerifyingKey, msg: &[u8], sig: &[u8; 64]) -> bool {
    // Go checks the top three bits of S before anything else; dalek refuses a non-canonical S too.
    if sig[63] & 224 != 0 {
        return false;
    }
    key.verify(msg, &Signature::from_bytes(sig)).is_ok()
}

/// `ed25519.Verify` with a raw 32-byte public key: false when the key is not a curve point.
pub fn ed25519_verify_raw(public: &[u8], msg: &[u8], sig: &[u8]) -> bool {
    let (Ok(pk), Ok(sig)) = (<[u8; 32]>::try_from(public), <[u8; 64]>::try_from(sig)) else {
        return false;
    };
    match VerifyingKey::from_bytes(&pk) {
        Ok(k) => ed25519_verify(&k, msg, &sig),
        Err(_) => false,
    }
}

struct JwsHeader {
    alg: String,
    typ: String,
    kid: String,
}

impl JwsHeader {
    fn decode(b: &[u8]) -> gojson::Decoded<JwsHeader> {
        let mut h = JwsHeader {
            alg: String::new(),
            typ: String::new(),
            kid: String::new(),
        };
        gojson::decode_struct(
            Raw::document(b)?,
            &["alg", "typ", "kid"],
            false,
            &mut h,
            |h, i, v| match i {
                0 => gojson::set_string(&mut h.alg, v),
                1 => gojson::set_string(&mut h.typ, v),
                _ => gojson::set_string(&mut h.kid, v),
            },
        )?;
        Ok(h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::entitlement::sign_entitlement;
    use ed25519_dalek::SigningKey;

    fn verifier(seed: &[u8; 32]) -> EntitlementVerifier {
        let pk = SigningKey::from_bytes(seed)
            .verifying_key()
            .to_bytes()
            .to_vec();
        EntitlementVerifier {
            keys: HashMap::from([("k1".to_string(), pk)]),
            ..EntitlementVerifier::default()
        }
    }

    fn ent(exp: i64) -> Entitlement {
        Entitlement {
            account_id: "acct-1".into(),
            relay_allowed: true,
            node_id: "n".into(),
            issued_at: 100,
            expires_at: exp,
            ..Entitlement::default()
        }
    }

    #[test]
    fn signs_and_verifies_and_refuses_with_go_messages() {
        let seed = [7u8; 32];
        let v = verifier(&seed);
        let tok = sign_entitlement(&seed, "k1", &ent(10_000)).unwrap();
        let now = GoTime::unix(5_000, 0);
        let got = v.verify_at(tok.as_bytes(), now).unwrap();
        assert_eq!(got.account_id, "acct-1");
        assert_eq!(got.key_id, "k1");
        let late = GoTime::unix(10_000 + 300, 0);
        assert_eq!(
            v.verify_at(tok.as_bytes(), late).unwrap_err().to_string(),
            "relayserver: entitlement expired or not yet valid: expired"
        );
        let other = sign_entitlement(&seed, "k2", &ent(10_000)).unwrap();
        assert_eq!(
            v.verify_at(other.as_bytes(), now).unwrap_err().to_string(),
            "relayserver: untrusted entitlement signature: unknown kid \"k2\""
        );
        assert_eq!(
            v.verify_at(b"a.b", now).unwrap_err().to_string(),
            "relayserver: malformed entitlement token"
        );
    }

    #[test]
    fn revocation_tables_scope_by_issue_time_and_expire() {
        let seed = [9u8; 32];
        let v = verifier(&seed);
        let now = GoTime::unix(1_000, 0);
        let e = ent(10_000);
        v.revoke_account_before("acct-1", GoTime::unix(50, 0), GoTime::ZERO, now);
        assert!(!v.is_revoked_at(&e, now), "issued after the revocation");
        v.revoke_account_before("acct-1", GoTime::unix(100, 0), GoTime::ZERO, now);
        assert!(v.is_revoked_at(&e, now), "issued at the revocation");
        v.revoke_jti_at("j", GoTime::unix(2_000, 0), now);
        assert!(v.is_jti_revoked_at("j", now));
        assert!(!v.is_jti_revoked_at("j", GoTime::unix(2_000, 0)));
        assert_eq!(v.revocation_lens(), (0, 1, 0));
    }

    #[test]
    fn full_tables_evict_the_soonest_finite_entry_first() {
        let v = EntitlementVerifier {
            max_revocations: 2,
            ..EntitlementVerifier::default()
        };
        let now = GoTime::unix(0, 0);
        v.revoke_jti_at("forever", GoTime::ZERO, now);
        v.revoke_jti_at("soon", GoTime::unix(10, 0), now);
        v.revoke_jti_at("later", GoTime::unix(20, 0), now);
        assert!(v.is_jti_revoked_at("forever", now));
        assert!(!v.is_jti_revoked_at("soon", now));
        assert!(v.is_jti_revoked_at("later", now));
    }
}
