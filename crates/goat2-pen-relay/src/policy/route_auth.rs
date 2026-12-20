//! Stateless `rt-*` publisher route preimage verification (`pen/internal/relayserver/route_auth.go`).
//!
//! A publisher connecting to `/v1/node/<nodeId>` may present an `X-GOAT-Route-Token: rt-<secret>` preimage
//! header. The relay never retains the raw preimage: it hashes it with a domain-separated SHA-256 commitment
//! and compares digests in constant time (`subtle::ConstantTimeEq`) BEFORE acquiring or evicting live daemon
//! ownership.

use hyper::header::HeaderMap;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use super::admission::HttpRefusal;
use super::entitlement::Entitlement;

/// HTTP header carrying an optional stateless publisher route preimage token (`rt-...`).
pub const ROUTE_TOKEN_HEADER: &str = "X-GOAT-Route-Token";
/// Required prefix of every valid publisher route preimage token.
pub const ROUTE_TOKEN_PREFIX: &str = "rt-";

const ROUTE_TOKEN_MIN_BODY_LEN: usize = 16;
const ROUTE_TOKEN_MAX_BODY_LEN: usize = 256;
const ROUTE_TOKEN_DIGEST_DOMAIN: &[u8] = b"goat2-pen-relay-route-token-v1\0";

/// Returns `true` iff `token` is a well-formed publisher route preimage: starts with `"rt-"` followed by
/// `16..=256` ASCII URL-safe bytes `[A-Za-z0-9_-]` with no leading/trailing whitespace.
pub fn valid_route_token(token: &str) -> bool {
    let Some(body) = token.strip_prefix(ROUTE_TOKEN_PREFIX) else {
        return false;
    };
    if body.len() < ROUTE_TOKEN_MIN_BODY_LEN || body.len() > ROUTE_TOKEN_MAX_BODY_LEN {
        return false;
    }
    body.bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// Returns `true` iff `hash` is a canonical 64-character lowercase hex SHA-256 digest.
pub fn valid_route_token_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Computes the domain-separated SHA-256 commitment of a valid `"rt-*"` preimage (including the `"rt-"` prefix).
pub fn route_token_digest(token: &str) -> Option<[u8; 32]> {
    if !valid_route_token(token) {
        return None;
    }
    let mut hasher = Sha256::new();
    hasher.update(ROUTE_TOKEN_DIGEST_DOMAIN);
    hasher.update(token.as_bytes());
    Some(hasher.finalize().into())
}

/// Computes the canonical 64-character lowercase hex SHA-256 commitment for a valid `"rt-*"` preimage.
pub fn route_token_hash(token: &str) -> Option<String> {
    route_token_digest(token).map(hex::encode)
}

/// Parses a canonical 64-character lowercase hex route token commitment into its 32-byte digest.
pub fn decode_route_token_hash(hash: &str) -> Option<[u8; 32]> {
    if !valid_route_token_hash(hash) {
        return None;
    }
    let mut out = [0u8; 32];
    hex::decode_to_slice(hash.as_bytes(), &mut out).ok()?;
    Some(out)
}

/// Compares two 32-byte route token digests in constant time.
pub fn equal_route_token_digest(a: &[u8; 32], b: &[u8; 32]) -> bool {
    bool::from(a.ct_eq(b))
}

/// Verifies in constant time that `token` is a valid `"rt-*"` preimage for `expected`.
pub fn verify_route_token_preimage(token: &str, expected: &[u8; 32]) -> bool {
    route_token_digest(token).is_some_and(|got| equal_route_token_digest(&got, expected))
}

/// Inspects all `X-GOAT-Route-Token` header values to prevent multi-header smuggling.
/// Absent -> `Ok(None)`. Duplicate headers, blank, whitespace-padded, non-ASCII, or malformed tokens -> `403`.
/// Valid preimage -> immediately hashed to `Ok(Some([u8; 32]))` without retaining the raw secret.
pub fn extract_route_token_header(headers: &HeaderMap) -> Result<Option<[u8; 32]>, HttpRefusal> {
    let invalid = HttpRefusal {
        status: 403,
        reason: "invalid route token",
    };
    let mut vals = headers.get_all(ROUTE_TOKEN_HEADER).iter();
    let Some(first) = vals.next() else {
        return Ok(None);
    };
    if vals.next().is_some() {
        return Err(invalid);
    }
    let Ok(s) = first.to_str() else {
        return Err(invalid);
    };
    let Some(digest) = route_token_digest(s) else {
        return Err(invalid);
    };
    Ok(Some(digest))
}

/// Stage 1 stateless preimage verification on a `/v1/node/<nodeId>` upgrade BEFORE `reserve()` or
/// unauthenticated-slot eviction.
pub fn check_uplink_route_token(
    headers: &HeaderMap,
    require_route_token: bool,
    ent: Option<&Entitlement>,
    active_hash: Option<[u8; 32]>,
) -> Result<Option<[u8; 32]>, HttpRefusal> {
    let digest = extract_route_token_header(headers)?;
    if digest.is_none() && require_route_token {
        return Err(HttpRefusal {
            status: 403,
            reason: "route token required",
        });
    }
    if let Some(e) = ent
        && !e.route_token_hash.is_empty()
    {
        let want = decode_route_token_hash(&e.route_token_hash);
        let ok = match (digest, want) {
            (Some(got), Some(w)) => equal_route_token_digest(&got, &w),
            _ => false,
        };
        if !ok {
            return Err(HttpRefusal {
                status: 403,
                reason: "invalid route token preimage",
            });
        }
    }
    if let Some(active) = active_hash {
        let ok = digest.is_some_and(|got| equal_route_token_digest(&got, &active));
        if !ok {
            return Err(HttpRefusal {
                status: 403,
                reason: "invalid route token preimage",
            });
        }
    }
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::{HeaderName, HeaderValue};

    #[test]
    fn route_token_format_hash_and_constant_time_verify() {
        let good = "rt-0123456789abcdef_XYZ";
        assert!(valid_route_token(good));
        let digest = route_token_digest(good).expect("digest");
        let hex_hash = route_token_hash(good).expect("hex hash");
        assert_eq!(
            hex_hash,
            "c3ed7bead30021651257863bdba4f17e546f840cbcadfe64c2edbd77b844e72e"
        );
        assert!(valid_route_token_hash(&hex_hash));
        assert!(!valid_route_token_hash(&hex_hash.to_ascii_uppercase()));
        let decoded = decode_route_token_hash(&hex_hash).expect("decode");
        assert!(equal_route_token_digest(&decoded, &digest));
        assert!(verify_route_token_preimage(good, &digest));
        assert!(!verify_route_token_preimage(
            "rt-wrong0123456789ab",
            &digest
        ));

        let too_long = format!("rt-{}", "a".repeat(257));
        for bad in [
            "",
            "not-rt-0123456789abcdef",
            "rt-short",
            " rt-0123456789abcdef",
            "rt-0123456789abcdef ",
            "rt-0123456789abcde!",
            too_long.as_str(),
        ] {
            assert!(!valid_route_token(bad), "{bad:?}");
            assert!(!verify_route_token_preimage(bad, &digest), "{bad:?}");
        }
    }

    #[test]
    fn duplicate_and_malformed_headers_are_rejected() {
        let mut h = HeaderMap::new();
        assert_eq!(extract_route_token_header(&h), Ok(None));

        let name = HeaderName::from_static("x-goat-route-token");
        h.append(
            name.clone(),
            HeaderValue::from_static("rt-0123456789abcdef"),
        );
        h.append(
            name.clone(),
            HeaderValue::from_static("rt-fedcba9876543210"),
        );
        assert_eq!(
            extract_route_token_header(&h),
            Err(HttpRefusal {
                status: 403,
                reason: "invalid route token"
            })
        );

        let mut blank = HeaderMap::new();
        blank.insert(name, HeaderValue::from_static(""));
        assert_eq!(
            extract_route_token_header(&blank),
            Err(HttpRefusal {
                status: 403,
                reason: "invalid route token"
            })
        );
    }
}
