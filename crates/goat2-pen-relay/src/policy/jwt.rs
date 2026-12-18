//! Revocation and owner-lineage JWTs: compact HS256 or EdDSA tokens a WebSocket upgrade carries in
//! [`super::REVOCATION_AUTHORIZATION_HEADER`] (never `Authorization`, which holds the entitlement), and the bearer
//! rules of the revocation and owner-slot control routes.
//!
//! Ports: `pen/internal/relayserver/revocation.go` (`JWTClaims`, `JWTVerifier`, `SignHMACJWT`, `SignEd25519JWT`,
//! `NewHMACJWTVerifier*`, `NewEd25519JWTVerifier*`, `extractBearerFromHeader`, `extractRevocationBearerToken`,
//! `extractRevocationControlBearerToken`, `verifyCompactJWT`, `firstNonEmpty`).

use std::fmt;
use std::time::Duration;

use ed25519_dalek::{Signer as _, SigningKey};
use goat2_pen_proto::strictjson::{Value, fold_eq};
use hmac::{Hmac, Mac as _};
use hyper::header::HeaderMap;
use sha2::Sha256;
use subtle::ConstantTimeEq as _;
use zeroize::Zeroizing;

use super::gojson::{self, Raw, b64url_decode, b64url_encode};
use super::gostr::{equal_fold, trim, trim_space};
use super::gotime::{GoTime, duration_nanos};
use super::verifier::ed25519_verify_raw;
use super::{DEFAULT_REVOCATION_TTL, MAX_REVOCATION_TTL, REVOCATION_AUTHORIZATION_HEADER};

/// `DefaultMaxJWTLifetime`.
pub const DEFAULT_MAX_JWT_LIFETIME: Duration = DEFAULT_REVOCATION_TTL;

/// `ErrInvalidJWT`: a malformed, unsupported, badly signed or out-of-time bearer JWT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidJwt;

impl fmt::Display for InvalidJwt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("relayserver: invalid JWT")
    }
}

impl std::error::Error for InvalidJwt {}

/// Verified claims bound to a relay socket (`JWTClaims`). A zero time is unset.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JwtClaims {
    pub jti: String,
    pub subject: String,
    pub node_id: String,
    pub issued_at: GoTime,
    pub expires_at: GoTime,
    pub not_before: GoTime,
    pub account_id: String,
    pub owner_lineage_id: String,
}

/// Verifies the bearer JWT of an upgrade (`JWTVerifier`): `Ok(None)` when the request presents none.
pub trait JwtVerifier: Send + Sync {
    fn verify_request(
        &self,
        headers: &HeaderMap,
        now: GoTime,
    ) -> Result<Option<JwtClaims>, InvalidJwt>;
}

/// `clampMaxJWTLifetime`: zero means [`DEFAULT_MAX_JWT_LIFETIME`], never above [`MAX_REVOCATION_TTL`].
pub fn clamp_max_jwt_lifetime(d: Duration) -> Duration {
    if d.is_zero() {
        DEFAULT_MAX_JWT_LIFETIME
    } else {
        d.min(MAX_REVOCATION_TTL)
    }
}

fn hs256(key: &[u8], input: &[u8]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256>>::new_from_slice(key)
        .unwrap_or_else(|_| unreachable!("HMAC takes any key length"));
    mac.update(input);
    mac.finalize().into_bytes().into()
}

/// A fail-closed HS256 verifier (`NewHMACJWTVerifierWithMaxLifetime`).
pub struct HmacJwtVerifier {
    key: Zeroizing<Vec<u8>>,
    max_life: Duration,
}

impl HmacJwtVerifier {
    /// `NewHMACJWTVerifier` (`max_life` zero) or `NewHMACJWTVerifierWithMaxLifetime`.
    pub fn new(secret: &[u8], max_life: Duration) -> Self {
        HmacJwtVerifier {
            key: Zeroizing::new(secret.to_vec()),
            max_life: clamp_max_jwt_lifetime(max_life),
        }
    }
}

impl JwtVerifier for HmacJwtVerifier {
    fn verify_request(
        &self,
        headers: &HeaderMap,
        now: GoTime,
    ) -> Result<Option<JwtClaims>, InvalidJwt> {
        let Some(tok) = extract_revocation_bearer_token(headers)? else {
            return Ok(None);
        };
        if self.key.is_empty() {
            return Err(InvalidJwt);
        }
        verify_compact_jwt(&tok, "HS256", now, self.max_life, |input, sig| {
            bool::from(hs256(&self.key, input).as_slice().ct_eq(sig))
        })
        .map(Some)
    }
}

/// A fail-closed EdDSA verifier (`NewEd25519JWTVerifierWithMaxLifetime`).
pub struct Ed25519JwtVerifier {
    key: Vec<u8>,
    max_life: Duration,
}

impl Ed25519JwtVerifier {
    /// `NewEd25519JWTVerifier` (`max_life` zero) or `NewEd25519JWTVerifierWithMaxLifetime`; a key that is not 32
    /// bytes refuses every token.
    pub fn new(public: &[u8], max_life: Duration) -> Self {
        Ed25519JwtVerifier {
            key: public.to_vec(),
            max_life: clamp_max_jwt_lifetime(max_life),
        }
    }
}

impl JwtVerifier for Ed25519JwtVerifier {
    fn verify_request(
        &self,
        headers: &HeaderMap,
        now: GoTime,
    ) -> Result<Option<JwtClaims>, InvalidJwt> {
        let Some(tok) = extract_revocation_bearer_token(headers)? else {
            return Ok(None);
        };
        if self.key.len() != 32 {
            return Err(InvalidJwt);
        }
        verify_compact_jwt(&tok, "EdDSA", now, self.max_life, |input, sig| {
            sig.len() == 64 && ed25519_verify_raw(&self.key, input, sig)
        })
        .map(Some)
    }
}

/// `extractBearerFromHeader`: `Ok(None)` when the header is absent or blank; two values, a scheme other than
/// `Bearer` or an empty token are [`InvalidJwt`].
pub fn extract_bearer_from_header(
    headers: &HeaderMap,
    name: &str,
) -> Result<Option<Vec<u8>>, InvalidJwt> {
    let mut vals = headers.get_all(name).iter();
    let Some(first) = vals.next() else {
        return Ok(None);
    };
    if vals.next().is_some() {
        return Err(InvalidJwt);
    }
    let auth = trim_space(first.as_bytes());
    if auth.is_empty() {
        return Ok(None);
    }
    let Some(sp) = auth.iter().position(|&c| c == b' ') else {
        return Err(InvalidJwt);
    };
    if !equal_fold(&auth[..sp], "Bearer") {
        return Err(InvalidJwt);
    }
    let tok = trim_space(&auth[sp + 1..]);
    if tok.is_empty() {
        return Err(InvalidJwt);
    }
    Ok(Some(tok.to_vec()))
}

/// `extractRevocationBearerToken`: only [`REVOCATION_AUTHORIZATION_HEADER`].
pub fn extract_revocation_bearer_token(headers: &HeaderMap) -> Result<Option<Vec<u8>>, InvalidJwt> {
    extract_bearer_from_header(headers, REVOCATION_AUTHORIZATION_HEADER)
}

/// `extractRevocationControlBearerToken`: [`REVOCATION_AUTHORIZATION_HEADER`] when present (a blank one is an
/// error, never a fall back), else `Authorization`.
pub fn extract_revocation_control_bearer_token(
    headers: &HeaderMap,
) -> Result<Option<Vec<u8>>, InvalidJwt> {
    if headers.contains_key(REVOCATION_AUTHORIZATION_HEADER) {
        return match extract_bearer_from_header(headers, REVOCATION_AUTHORIZATION_HEADER)? {
            None => Err(InvalidJwt),
            some => Ok(some),
        };
    }
    extract_bearer_from_header(headers, "authorization")
}

#[derive(Default)]
struct JwtPayload {
    jti: String,
    sub: String,
    iat: Option<i64>,
    exp: Option<i64>,
    nbf: Option<i64>,
    node_id: String,
    node_id_snake: String,
    account_id: String,
    account_id_snake: String,
    owner_lineage: String,
    owner_lineage_snake: String,
}

const PAYLOAD_FIELDS: &[&str] = &[
    "jti",
    "sub",
    "iat",
    "exp",
    "nbf",
    "nodeId",
    "node_id",
    "accountId",
    "account_id",
    "ownerLineageId",
    "owner_lineage_id",
];

impl JwtPayload {
    fn decode(b: &[u8]) -> gojson::Decoded<JwtPayload> {
        let mut p = JwtPayload::default();
        gojson::decode_struct(
            Raw::document(b)?,
            PAYLOAD_FIELDS,
            false,
            &mut p,
            |p, i, v| match i {
                0 => gojson::set_string(&mut p.jti, v),
                1 => gojson::set_string(&mut p.sub, v),
                2 => gojson::set_opt_i64(&mut p.iat, v),
                3 => gojson::set_opt_i64(&mut p.exp, v),
                4 => gojson::set_opt_i64(&mut p.nbf, v),
                5 => gojson::set_string(&mut p.node_id, v),
                6 => gojson::set_string(&mut p.node_id_snake, v),
                7 => gojson::set_string(&mut p.account_id, v),
                8 => gojson::set_string(&mut p.account_id_snake, v),
                9 => gojson::set_string(&mut p.owner_lineage, v),
                _ => gojson::set_string(&mut p.owner_lineage_snake, v),
            },
        )?;
        Ok(p)
    }
}

/// `firstNonEmpty`: the first of the two that is not blank, trimmed.
pub fn first_non_empty(a: &str, b: &str) -> String {
    let a = trim(a);
    if a.is_empty() { trim(b) } else { a }.to_owned()
}

/// `verifyCompactJWT`.
pub fn verify_compact_jwt(
    token: &[u8],
    want_alg: &str,
    now: GoTime,
    max_life: Duration,
    verify_sig: impl Fn(&[u8], &[u8]) -> bool,
) -> Result<JwtClaims, InvalidJwt> {
    let parts: Vec<&[u8]> = token.split(|&c| c == b'.').collect();
    if parts.len() != 3 || parts.iter().any(|p| p.is_empty()) {
        return Err(InvalidJwt);
    }
    let hdr = b64url_decode(parts[0]).ok_or(InvalidJwt)?;
    let (mut alg, mut typ) = (String::new(), String::new());
    gojson::decode_struct(
        Raw::document(&hdr).map_err(|_| InvalidJwt)?,
        &["alg", "typ"],
        false,
        &mut (&mut alg, &mut typ),
        |(a, t), i, v| match i {
            0 => gojson::set_string(a, v),
            _ => gojson::set_string(t, v),
        },
    )
    .map_err(|_| InvalidJwt)?;
    if alg != want_alg || (!typ.is_empty() && !fold_eq(&typ, "JWT")) {
        return Err(InvalidJwt);
    }
    let sig = b64url_decode(parts[2]).ok_or(InvalidJwt)?;
    let input = &token[..parts[0].len() + 1 + parts[1].len()];
    if !verify_sig(input, &sig) {
        return Err(InvalidJwt);
    }
    let pay = b64url_decode(parts[1]).ok_or(InvalidJwt)?;
    let p = JwtPayload::decode(&pay).map_err(|_| InvalidJwt)?;
    let exp = p.exp.ok_or(InvalidJwt)?;
    let now_unix = now.unix_secs();
    if now_unix >= exp {
        return Err(InvalidJwt);
    }
    let exp_time = GoTime::unix(exp, 0);
    if exp_time.nanos_since(now) > duration_nanos(clamp_max_jwt_lifetime(max_life)) {
        return Err(InvalidJwt);
    }
    if p.nbf.is_some_and(|nbf| now_unix < nbf) {
        return Err(InvalidJwt);
    }
    Ok(JwtClaims {
        jti: trim(&p.jti).to_owned(),
        subject: trim(&p.sub).to_owned(),
        node_id: first_non_empty(&p.node_id, &p.node_id_snake),
        account_id: first_non_empty(&p.account_id, &p.account_id_snake),
        owner_lineage_id: first_non_empty(&p.owner_lineage, &p.owner_lineage_snake),
        expires_at: exp_time,
        issued_at: p.iat.map_or(GoTime::ZERO, |v| GoTime::unix(v, 0)),
        not_before: p.nbf.map_or(GoTime::ZERO, |v| GoTime::unix(v, 0)),
    })
}

fn sign_compact_jwt(alg: &str, c: &JwtClaims, sign: impl Fn(&[u8]) -> Vec<u8>) -> String {
    let hdr = Value::Object(vec![
        ("alg".into(), Value::str(alg)),
        ("typ".into(), Value::str("JWT")),
    ]);
    let mut m: Vec<(String, Value)> = Vec::new();
    let push_str = |m: &mut Vec<(String, Value)>, k: &str, v: &str| {
        if !v.is_empty() {
            m.push((k.into(), Value::str(v)));
        }
    };
    push_str(&mut m, "jti", &c.jti);
    push_str(&mut m, "sub", &c.subject);
    for (k, t) in [
        ("iat", c.issued_at),
        ("exp", c.expires_at),
        ("nbf", c.not_before),
    ] {
        if !t.is_zero() {
            m.push((k.into(), Value::int(t.unix_secs())));
        }
    }
    push_str(&mut m, "nodeId", &c.node_id);
    push_str(&mut m, "accountId", &c.account_id);
    push_str(&mut m, "ownerLineageId", &c.owner_lineage_id);
    let input = format!(
        "{}.{}",
        b64url_encode(&gojson::marshal(&hdr)),
        b64url_encode(&gojson::marshal(&Value::Object(m)))
    );
    let sig = sign(input.as_bytes());
    format!("{input}.{}", b64url_encode(&sig))
}

/// `SignHMACJWT`: `claims` as a compact HS256 JWT.
pub fn sign_hmac_jwt(secret: &[u8], claims: &JwtClaims) -> Result<String, &'static str> {
    if secret.is_empty() {
        return Err("relayserver: empty HMAC secret");
    }
    Ok(sign_compact_jwt("HS256", claims, |input| {
        hs256(secret, input).to_vec()
    }))
}

/// `SignEd25519JWT`: `claims` as a compact EdDSA JWT under the Ed25519 `seed`.
pub fn sign_ed25519_jwt(seed: &[u8; 32], claims: &JwtClaims) -> String {
    let key = SigningKey::from_bytes(seed);
    sign_compact_jwt("EdDSA", claims, |input| key.sign(input).to_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(v: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(REVOCATION_AUTHORIZATION_HEADER, v.parse().unwrap());
        h
    }

    #[test]
    fn hmac_round_trip_and_lifetime_bound() {
        let now = GoTime::unix(1_000, 0);
        let claims = JwtClaims {
            jti: " j1 ".into(),
            subject: "acct".into(),
            node_id: "n1".into(),
            issued_at: GoTime::unix(900, 0),
            expires_at: GoTime::unix(2_000, 0),
            ..JwtClaims::default()
        };
        let tok = sign_hmac_jwt(b"secret", &claims).unwrap();
        let v = HmacJwtVerifier::new(b"secret", Duration::ZERO);
        let got = v
            .verify_request(&headers(&format!("Bearer {tok}")), now)
            .unwrap()
            .unwrap();
        assert_eq!(
            (got.jti.as_str(), got.subject.as_str(), got.node_id.as_str()),
            ("j1", "acct", "n1")
        );
        assert_eq!(got.issued_at, GoTime::unix(900, 0));
        assert_eq!(v.verify_request(&HeaderMap::new(), now), Ok(None));
        assert_eq!(
            v.verify_request(&headers(&format!("Basic {tok}")), now),
            Err(InvalidJwt)
        );
        assert_eq!(v.verify_request(&headers("Bearer"), now), Err(InvalidJwt));
        let long = JwtClaims {
            expires_at: GoTime::unix(1_000 + 25 * 3600, 0),
            ..claims.clone()
        };
        let tok = sign_hmac_jwt(b"secret", &long).unwrap();
        assert_eq!(
            v.verify_request(&headers(&format!("Bearer {tok}")), now),
            Err(InvalidJwt)
        );
        let other = HmacJwtVerifier::new(b"other", Duration::ZERO);
        let tok = sign_hmac_jwt(b"secret", &claims).unwrap();
        assert_eq!(
            other.verify_request(&headers(&format!("bearer {tok}")), now),
            Err(InvalidJwt)
        );
    }

    #[test]
    fn ed25519_round_trip_and_control_route_header_rules() {
        let seed = [3u8; 32];
        let public = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
        let claims = JwtClaims {
            subject: "acct".into(),
            owner_lineage_id: "L1".into(),
            expires_at: GoTime::unix(2_000, 0),
            ..JwtClaims::default()
        };
        let tok = sign_ed25519_jwt(&seed, &claims);
        let v = Ed25519JwtVerifier::new(&public, Duration::ZERO);
        let got = v
            .verify_request(&headers(&format!("Bearer {tok}")), GoTime::unix(1_500, 0))
            .unwrap()
            .unwrap();
        assert_eq!(got.owner_lineage_id, "L1");
        let mut h = HeaderMap::new();
        h.insert("authorization", "Bearer admin".parse().unwrap());
        assert_eq!(
            extract_revocation_control_bearer_token(&h),
            Ok(Some(b"admin".to_vec()))
        );
        h.insert(REVOCATION_AUTHORIZATION_HEADER, " ".parse().unwrap());
        assert_eq!(extract_revocation_control_bearer_token(&h), Err(InvalidJwt));
        assert_eq!(first_non_empty("  ", " b "), "b");
    }
}
