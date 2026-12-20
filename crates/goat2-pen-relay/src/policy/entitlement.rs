//! Entitlements: the Ed25519-signed compact JWS (`alg` EdDSA) that grants relay use, its scopes and metering
//! claims, signing, and where a request carries one. The verifier is in [`super::verifier`].
//!
//! Ports: `pen/internal/relayserver/entitlement.go`.

use std::fmt;
use std::time::Duration;

use ed25519_dalek::{Signer as _, SigningKey};
use goat2_pen_proto::strictjson::{Value, fold_eq};
use hyper::header::HeaderMap;

use super::gojson::{self, Raw, b64url_encode};
use super::gostr::{equal_fold, trim_space};

/// `DefaultEntitlementSkew`: the clock skew allowed on `exp`, `nbf` and `iat`.
pub const DEFAULT_ENTITLEMENT_SKEW: Duration = Duration::from_secs(5 * 60);
const MAX_ID_LEN: usize = 128;
const MAX_KEY_ID_LEN: usize = 128;
const MAX_SCOPE_LEN: usize = 64;
/// `DefaultMaxEntitlementRevocations`.
pub const DEFAULT_MAX_ENTITLEMENT_REVOCATIONS: usize = super::DEFAULT_MAX_REVOCATIONS;
/// `maxCount` (`meterstate.go`): the largest `capBytes` an entitlement may carry.
pub const MAX_COUNT: u64 = 1 << 62;
/// `maxOnboardingLifetime`.
const MAX_ONBOARDING_LIFETIME: i64 = 15 * 60;

/// Why an entitlement was refused (Go's `ErrEntitlement*`, with the detail Go wraps around them).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntitlementError {
    /// `ErrEntitlementMalformed`.
    Malformed(Option<String>),
    /// `ErrEntitlementUntrusted`.
    Untrusted(Option<String>),
    /// `ErrEntitlementExpired` ("expired", "not yet valid", "issued in the future").
    Expired(&'static str),
    /// `ErrEntitlementIssuer`.
    Issuer,
    /// `ErrEntitlementAudience`.
    Audience,
    /// `ErrEntitlementDenied`.
    Denied,
    /// `ErrEntitlementRevoked`.
    Revoked,
}

impl fmt::Display for EntitlementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (base, detail): (&str, Option<&str>) = match self {
            EntitlementError::Malformed(d) => {
                ("relayserver: malformed entitlement token", d.as_deref())
            }
            EntitlementError::Untrusted(d) => {
                ("relayserver: untrusted entitlement signature", d.as_deref())
            }
            EntitlementError::Expired(d) => (
                "relayserver: entitlement expired or not yet valid",
                Some(*d),
            ),
            EntitlementError::Issuer => ("relayserver: entitlement issuer mismatch", None),
            EntitlementError::Audience => ("relayserver: entitlement audience mismatch", None),
            EntitlementError::Denied => ("relayserver: relay access denied by entitlement", None),
            EntitlementError::Revoked => ("relayserver: entitlement revoked", None),
        };
        f.write_str(base)?;
        if let Some(d) = detail {
            write!(f, ": {d}")?;
        }
        Ok(())
    }
}

impl std::error::Error for EntitlementError {}

fn alnum(c: u8) -> bool {
    c.is_ascii_alphanumeric()
}

/// `ValidAccountID`: 1 to 128 bytes, an ASCII letter or digit first, then `[A-Za-z0-9._:-]`, no `..`.
pub fn valid_account_id(id: &str) -> bool {
    let b = id.as_bytes();
    if b.is_empty() || b.len() > MAX_ID_LEN || !alnum(b[0]) || id.contains("..") {
        return false;
    }
    b[1..]
        .iter()
        .all(|&c| alnum(c) || matches!(c, b'_' | b'-' | b'.' | b':'))
}

/// `ValidJTI`: 1 to 128 bytes of `[A-Za-z0-9._:-]`, no `..`.
pub fn valid_jti(id: &str) -> bool {
    let b = id.as_bytes();
    if b.is_empty() || b.len() > MAX_ID_LEN || id.contains("..") {
        return false;
    }
    b.iter()
        .all(|&c| alnum(c) || matches!(c, b'_' | b'-' | b'.' | b':'))
}

/// `ValidRoomID`.
pub fn valid_room_id(id: &str) -> bool {
    valid_account_id(id)
}

/// `ValidVMID`.
pub fn valid_vm_id(id: &str) -> bool {
    valid_account_id(id)
}

pub(crate) fn valid_scope(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || b.len() > MAX_SCOPE_LEN || s.contains("..") {
        return false;
    }
    b.iter()
        .all(|&c| alnum(c) || matches!(c, b'_' | b'-' | b'.' | b':' | b'*'))
}

/// The verified payload of an entitlement (`Entitlement`). The JSON names are Go's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entitlement {
    pub account_id: String,
    pub sub: String,
    pub jti: String,
    pub room: String,
    pub scopes: Vec<String>,
    pub vm: String,
    pub tier: String,
    pub cap_bytes: u64,
    pub control_rate: f64,
    pub control_burst: f64,
    pub max_rate_bytes_per_sec: f64,
    pub max_rate_mib_s: f64,
    pub relay_allowed: bool,
    pub browser_workspace: bool,
    pub allow_proxy: bool,
    pub allow_proxy_snake: bool,
    pub node_id: String,
    pub route_token_hash: String,
    pub audience: String,
    pub issued_at: i64,
    pub not_before: i64,
    pub expires_at: i64,
    pub issuer: String,
    /// The header's `kid` (never in the payload).
    pub key_id: String,
}

const ENT_FIELDS: &[&str] = &[
    "accountId",
    "sub",
    "jti",
    "room",
    "scopes",
    "vm",
    "tier",
    "capBytes",
    "controlRate",
    "controlBurst",
    "maxRateBytesPerSec",
    "maxRateMiBs",
    "relayAllowed",
    "browserWorkspace",
    "allowProxy",
    "allow_proxy",
    "nodeId",
    "routeTokenHash",
    "aud",
    "iat",
    "nbf",
    "exp",
    "iss",
];

impl Entitlement {
    /// `json.Unmarshal` of a payload into an entitlement.
    pub fn decode(b: &[u8]) -> gojson::Decoded<Entitlement> {
        let raw = Raw::document(b)?;
        let mut e = Entitlement::default();
        let mut scopes = gojson::GoSlice::<String>::default();
        gojson::decode_struct(raw, ENT_FIELDS, false, &mut e, |e, i, v| match i {
            0 => gojson::set_string(&mut e.account_id, v),
            1 => gojson::set_string(&mut e.sub, v),
            2 => gojson::set_string(&mut e.jti, v),
            3 => gojson::set_string(&mut e.room, v),
            4 => gojson::set_strings(&mut scopes, v),
            5 => gojson::set_string(&mut e.vm, v),
            6 => gojson::set_string(&mut e.tier, v),
            7 => gojson::set_u64(&mut e.cap_bytes, v),
            8 => gojson::set_f64(&mut e.control_rate, v),
            9 => gojson::set_f64(&mut e.control_burst, v),
            10 => gojson::set_f64(&mut e.max_rate_bytes_per_sec, v),
            11 => gojson::set_f64(&mut e.max_rate_mib_s, v),
            12 => gojson::set_bool(&mut e.relay_allowed, v),
            13 => gojson::set_bool(&mut e.browser_workspace, v),
            14 => gojson::set_bool(&mut e.allow_proxy, v),
            15 => gojson::set_bool(&mut e.allow_proxy_snake, v),
            16 => gojson::set_string(&mut e.node_id, v),
            17 => gojson::set_string(&mut e.route_token_hash, v),
            18 => gojson::set_string(&mut e.audience, v),
            19 => gojson::set_i64(&mut e.issued_at, v),
            20 => gojson::set_i64(&mut e.not_before, v),
            21 => gojson::set_i64(&mut e.expires_at, v),
            _ => gojson::set_string(&mut e.issuer, v),
        })?;
        e.scopes = scopes.items().unwrap_or_default();
        Ok(e)
    }

    /// `json.Marshal(e)`; `None` where Go fails (a float that is not finite).
    pub fn to_json(&self) -> Option<Value> {
        let mut m: Vec<(String, Value)> = Vec::new();
        let mut s = |k: &str, v: &str| {
            if !v.is_empty() {
                m.push((k.into(), Value::str(v)));
            }
        };
        s("accountId", &self.account_id);
        s("sub", &self.sub);
        s("jti", &self.jti);
        s("room", &self.room);
        if !self.scopes.is_empty() {
            m.push(("scopes".into(), Value::strings(Some(&self.scopes))));
        }
        let mut s = |k: &str, v: &str| {
            if !v.is_empty() {
                m.push((k.into(), Value::str(v)));
            }
        };
        s("vm", &self.vm);
        s("tier", &self.tier);
        if self.cap_bytes != 0 {
            m.push(("capBytes".into(), Value::int(self.cap_bytes)));
        }
        for (k, f) in [
            ("controlRate", self.control_rate),
            ("controlBurst", self.control_burst),
            ("maxRateBytesPerSec", self.max_rate_bytes_per_sec),
            ("maxRateMiBs", self.max_rate_mib_s),
        ] {
            if f != 0.0 {
                m.push((k.into(), Value::Number(gojson::go_float(f)?)));
            }
        }
        m.push(("relayAllowed".into(), Value::Bool(self.relay_allowed)));
        for (k, b) in [
            ("browserWorkspace", self.browser_workspace),
            ("allowProxy", self.allow_proxy),
            ("allow_proxy", self.allow_proxy_snake),
        ] {
            if b {
                m.push((k.into(), Value::Bool(true)));
            }
        }
        for (k, v) in [
            ("nodeId", &self.node_id),
            ("routeTokenHash", &self.route_token_hash),
            ("aud", &self.audience),
        ] {
            if !v.is_empty() {
                m.push((k.into(), Value::str(v.as_str())));
            }
        }
        for (k, n) in [("iat", self.issued_at), ("nbf", self.not_before)] {
            if n != 0 {
                m.push((k.into(), Value::int(n)));
            }
        }
        m.push(("exp".into(), Value::int(self.expires_at)));
        if !self.issuer.is_empty() {
            m.push(("iss".into(), Value::str(self.issuer.as_str())));
        }
        Some(Value::Object(m))
    }

    /// `CanRelay`: `relayAllowed` and a tier other than `anonymous` (case-folded).
    pub fn can_relay(&self) -> bool {
        self.relay_allowed && !fold_eq(&self.tier, "anonymous")
    }

    /// `Onboarding`: the literal `onboarding` scope on a token that may not relay, names an account and a node, and
    /// lives at most 15 minutes.
    pub fn onboarding(&self) -> bool {
        if self.relay_allowed
            || self.account_id.is_empty()
            || self.node_id.is_empty()
            || fold_eq(&self.tier, "anonymous")
        {
            return false;
        }
        if self.issued_at <= 0 || self.expires_at <= self.issued_at {
            return false;
        }
        // time.Duration(exp-iat)*time.Second, which wraps in Go like this multiplication.
        let life = (self.expires_at.wrapping_sub(self.issued_at)).wrapping_mul(1_000_000_000);
        if life > MAX_ONBOARDING_LIFETIME * 1_000_000_000 {
            return false;
        }
        self.scopes.iter().any(|s| s == "onboarding")
    }

    /// `HasScope`: `scope` or `*` listed.
    pub fn has_scope(&self, scope: &str) -> bool {
        !scope.is_empty() && self.scopes.iter().any(|s| s == "*" || s == scope)
    }

    /// `AllowsScope`: any of `scopes`, or no scopes at all (legacy tokens).
    pub fn allows_scope(&self, scopes: &[&str]) -> bool {
        self.scopes.is_empty() || scopes.iter().any(|s| self.has_scope(s))
    }

    /// `HasControlScope`.
    pub fn has_control_scope(&self) -> bool {
        self.has_scope("control") || self.has_scope("relay:control") || self.has_scope("*")
    }

    /// `HasUplinkScope`.
    pub fn has_uplink_scope(&self) -> bool {
        self.has_scope("uplink") || self.has_scope("relay:uplink") || self.has_scope("*")
    }

    /// `HasClientScope`.
    pub fn has_client_scope(&self) -> bool {
        [
            "client",
            "relay:client",
            "tunnel",
            "relay:tunnel",
            "uplink",
            "relay:uplink",
            "*",
        ]
        .iter()
        .any(|s| self.has_scope(s))
    }

    /// `HasProxyScope`.
    pub fn has_proxy_scope(&self) -> bool {
        self.has_scope("proxy") || self.has_scope("relay:proxy") || self.has_scope("*")
    }

    /// `HasForbiddenProxyClaim`.
    pub fn has_forbidden_proxy_claim(&self) -> bool {
        self.allow_proxy
            || self.allow_proxy_snake
            || self.has_scope("proxy")
            || self.has_scope("relay:proxy")
    }

    /// `IsUnmetered`: tier `ultra` (case-folded) or the `unmetered` scope.
    pub fn is_unmetered(&self) -> bool {
        fold_eq(&self.tier, "ultra") || self.has_scope("unmetered")
    }

    /// `EffectiveRateBytesPerSec`.
    pub fn effective_rate_bytes_per_sec(&self) -> f64 {
        if self.max_rate_bytes_per_sec > 0.0 {
            return self.max_rate_bytes_per_sec;
        }
        if self.max_rate_mib_s > 0.0 {
            return self.max_rate_mib_s * f64::from(1u32 << 20);
        }
        tier_default_bytes_per_sec(&self.tier)
    }
}

/// `EffectiveRateBytesPerSec` of an optional entitlement (Go's nil receiver answers 0).
pub fn effective_rate(ent: Option<&Entitlement>) -> f64 {
    ent.map_or(0.0, Entitlement::effective_rate_bytes_per_sec)
}

/// `TierDefaultBytesPerSec`: free 2 MiB/s, pro 8 MiB/s, ultra 16 MiB/s, else 0.
pub fn tier_default_bytes_per_sec(tier: &str) -> f64 {
    // strings.ToLower maps no non-ASCII rune onto the letters of these three words.
    match super::gostr::trim(tier).to_ascii_lowercase().as_str() {
        "free" => f64::from(2u32 << 20),
        "pro" => f64::from(8u32 << 20),
        "ultra" => f64::from(16u32 << 20),
        _ => 0.0,
    }
}

/// `SignEntitlement`: `e` as a compact EdDSA JWS under the Ed25519 `seed` and `kid`. Go's error texts.
pub fn sign_entitlement(seed: &[u8; 32], kid: &str, e: &Entitlement) -> Result<String, String> {
    if kid.is_empty() || kid.len() > MAX_KEY_ID_LEN {
        return Err("relayserver: invalid kid".into());
    }
    let hdr = Value::Object(vec![
        ("alg".into(), Value::str("EdDSA")),
        ("typ".into(), Value::str("JWT")),
        ("kid".into(), Value::str(kid)),
    ]);
    let pay = e
        .to_json()
        .ok_or_else(|| "json: unsupported value: NaN or Inf".to_string())?;
    let input = format!(
        "{}.{}",
        b64url_encode(&gojson::marshal(&hdr)),
        b64url_encode(&gojson::marshal(&pay))
    );
    let sig = SigningKey::from_bytes(seed).sign(input.as_bytes());
    Ok(format!("{input}.{}", b64url_encode(&sig.to_bytes())))
}

/// `extractEntitlementToken`: `Authorization: Bearer <token>`, else `X-Pen-Entitlement`; never the URL. Empty when
/// neither carries one.
pub fn extract_entitlement_token(headers: &HeaderMap) -> Vec<u8> {
    let get = |name: &str| headers.get(name).map_or(&b""[..], |v| v.as_bytes());
    let auth = trim_space(get("authorization"));
    if auth.len() > 7 && equal_fold(&auth[..7], "bearer ") {
        let tok = trim_space(&auth[7..]);
        if !tok.is_empty() {
            return tok.to_vec();
        }
    }
    trim_space(get("x-pen-entitlement")).to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn scope_rules_match_go() {
        let mut e = ent(1);
        assert!(e.allows_scope(&["x"]), "no scopes: legacy token");
        e.scopes = vec!["client".into(), "control".into()];
        assert!(e.has_client_scope() && e.has_control_scope() && !e.has_uplink_scope());
        e.tier = "ANONYMOU\u{17f}".into();
        assert!(!e.can_relay());
        e.tier = " Pro ".into();
        assert_eq!(e.effective_rate_bytes_per_sec(), 8.0 * 1024.0 * 1024.0);
        e.relay_allowed = false;
        e.tier = String::new();
        e.scopes = vec!["onboarding".into()];
        e.expires_at = 100 + 15 * 60;
        assert!(e.onboarding());
        e.expires_at += 1;
        assert!(!e.onboarding());
    }

    #[test]
    fn extracts_tokens_from_headers_only() {
        let mut h = HeaderMap::new();
        h.insert("authorization", "  BEARER  tok1 ".parse().unwrap());
        h.insert("x-pen-entitlement", "tok2".parse().unwrap());
        assert_eq!(extract_entitlement_token(&h), b"tok1");
        h.insert("authorization", "Basic abc".parse().unwrap());
        assert_eq!(extract_entitlement_token(&h), b"tok2");
        h.clear();
        assert!(extract_entitlement_token(&h).is_empty());
    }
}
