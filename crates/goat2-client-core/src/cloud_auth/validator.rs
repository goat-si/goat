//! Strict origin, URL, JWK, base64url, OAuth callback, and secret-material validators (`M1-B`).

use crate::cloud_auth::types::{
    ALLOWED_OAUTH_SCHEMES, CloudAuthError, MAX_DPOP_NONCE_BYTES, MAX_TOKEN_BYTES,
    OAuthCallbackErrorCode, OriginPolicy, P256_COORDINATE_BYTES,
};
use crate::contracts::{CoreContractError, DpopPublicKeyJwk};
use std::fmt;
use url::{Host, Url};
use zeroize::Zeroizing;

const B64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

const OAUTH_CALLBACK_HOST: &str = "oauth";
const OAUTH_CALLBACK_PATH: &str = "/callback";
const OAUTH_CALLBACK_PATH_TRAILING_SLASH: &str = "/callback/";
const MIN_OAUTH_STATE_LEN: usize = 16;

/// Verified OAuth callback payload with redacted `Debug` formatting.
#[derive(Clone, PartialEq, Eq)]
pub struct OAuthCallbackOutcome {
    pub code: Zeroizing<String>,
    pub state: Zeroizing<String>,
}

impl fmt::Debug for OAuthCallbackOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthCallbackOutcome")
            .field("code", &"[REDACTED]")
            .field("state", &"[REDACTED]")
            .finish()
    }
}

/// Encode bytes as unpadded RFC 4648 §5 base64url.
pub fn base64url_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let chunks = input.chunks_exact(3);
    let rem = chunks.remainder();

    for chunk in chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(B64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        out.push(B64URL_ALPHABET[(n & 0x3f) as usize] as char);
    }

    match rem {
        [a] => {
            let n = (*a as u32) << 16;
            out.push(B64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
        }
        [a, b] => {
            let n = ((*a as u32) << 16) | ((*b as u32) << 8);
            out.push(B64URL_ALPHABET[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64URL_ALPHABET[((n >> 12) & 0x3f) as usize] as char);
            out.push(B64URL_ALPHABET[((n >> 6) & 0x3f) as usize] as char);
        }
        _ => {}
    }

    out
}

/// Strictly decode unpadded canonical RFC 4648 §5 base64url.
///
/// Rejects `=` padding, non-alphabet characters, invalid lengths (`len % 4 == 1`), and non-zero
/// trailing unused bits.
pub fn base64url_decode_strict(input: &str) -> Result<Vec<u8>, &'static str> {
    let bytes = input.as_bytes();
    if bytes.len() % 4 == 1 {
        return Err("invalid base64url length");
    }

    let mut out = Vec::with_capacity((bytes.len() / 4) * 3 + 2);
    let chunks = bytes.chunks_exact(4);
    let rem = chunks.remainder();

    for chunk in chunks {
        let v0 = decode_b64url_sextet(chunk[0])?;
        let v1 = decode_b64url_sextet(chunk[1])?;
        let v2 = decode_b64url_sextet(chunk[2])?;
        let v3 = decode_b64url_sextet(chunk[3])?;
        out.push((v0 << 2) | (v1 >> 4));
        out.push((v1 << 4) | (v2 >> 2));
        out.push((v2 << 6) | v3);
    }

    match rem {
        [] => {}
        [c0, c1] => {
            let v0 = decode_b64url_sextet(*c0)?;
            let v1 = decode_b64url_sextet(*c1)?;
            if (v1 & 0x0f) != 0 {
                return Err("non-canonical base64url trailing bits");
            }
            out.push((v0 << 2) | (v1 >> 4));
        }
        [c0, c1, c2] => {
            let v0 = decode_b64url_sextet(*c0)?;
            let v1 = decode_b64url_sextet(*c1)?;
            let v2 = decode_b64url_sextet(*c2)?;
            if (v2 & 0x03) != 0 {
                return Err("non-canonical base64url trailing bits");
            }
            out.push((v0 << 2) | (v1 >> 4));
            out.push((v1 << 4) | (v2 >> 2));
        }
        _ => return Err("invalid base64url remainder"),
    }

    Ok(out)
}

fn decode_b64url_sextet(byte: u8) -> Result<u8, &'static str> {
    match byte {
        b'A'..=b'Z' => Ok(byte - b'A'),
        b'a'..=b'z' => Ok(byte - b'a' + 26),
        b'0'..=b'9' => Ok(byte - b'0' + 52),
        b'-' => Ok(62),
        b'_' => Ok(63),
        _ => Err("invalid base64url character"),
    }
}

/// Constant-time byte slice equality check for OAuth `state` verification.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

fn has_control_char(value: &str) -> bool {
    value
        .chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
}

fn is_loopback_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(domain)) => domain.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

fn parse_policy_checked_url(raw: &str, policy: OriginPolicy) -> Result<Url, CloudAuthError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || has_control_char(trimmed) {
        return Err(CloudAuthError::OriginRejected {
            reason: "URL is empty or contains control characters".into(),
        });
    }
    let parsed = Url::parse(trimmed).map_err(|_| CloudAuthError::OriginRejected {
        reason: "malformed URL".into(),
    })?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(CloudAuthError::OriginRejected {
            reason: "URL must not embed credentials".into(),
        });
    }
    if parsed.host().is_none() {
        return Err(CloudAuthError::OriginRejected {
            reason: "URL must include a host".into(),
        });
    }
    match parsed.scheme() {
        "https" => Ok(parsed),
        "http" if policy.allow_loopback_http && is_loopback_host(&parsed) => Ok(parsed),
        "http" => Err(CloudAuthError::OriginRejected {
            reason: "plaintext HTTP is forbidden unless dev loopback is explicitly enabled".into(),
        }),
        _ => Err(CloudAuthError::OriginRejected {
            reason: "URL scheme must be https".into(),
        }),
    }
}

/// Validate an origin URL under [`OriginPolicy`] and return its canonical `scheme://host[:port]` origin.
pub fn validate_origin(raw: &str, policy: OriginPolicy) -> Result<String, CloudAuthError> {
    let parsed = parse_policy_checked_url(raw, policy)?;
    Ok(parsed.origin().ascii_serialization())
}

/// Validate a DPoP target URL under [`OriginPolicy`], strip query and fragment (RFC 9449 §4.2),
/// and return `(normalized_htu, normalized_origin)`.
pub fn normalize_dpop_htu(
    raw: &str,
    policy: OriginPolicy,
) -> Result<(String, String), CloudAuthError> {
    let mut parsed = parse_policy_checked_url(raw, policy)?;
    let origin = parsed.origin().ascii_serialization();
    parsed.set_query(None);
    parsed.set_fragment(None);
    Ok((parsed.to_string(), origin))
}

/// Validate and canonicalize an HTTP method for DPoP `htm`.
pub fn validate_http_method(method: &str) -> Result<&'static str, CloudAuthError> {
    match method.trim().to_ascii_uppercase().as_str() {
        "GET" => Ok("GET"),
        "POST" => Ok("POST"),
        "PUT" => Ok("PUT"),
        "PATCH" => Ok("PATCH"),
        "DELETE" => Ok("DELETE"),
        "HEAD" => Ok("HEAD"),
        "OPTIONS" => Ok("OPTIONS"),
        _ => Err(CloudAuthError::DpopFailed {
            reason: "unsupported HTTP method for DPoP proof".into(),
        }),
    }
}

/// Validate a P-256 public JWK (`kty == "EC"`, `crv == "P-256"`, 32-byte unpadded base64url `x`/`y`).
pub fn validate_dpop_public_jwk(jwk: &DpopPublicKeyJwk) -> Result<(), CloudAuthError> {
    if jwk.kty != "EC" || jwk.crv != "P-256" {
        return Err(CloudAuthError::DpopFailed {
            reason: "DPoP public JWK must be EC P-256".into(),
        });
    }
    validate_p256_coord(&jwk.x)?;
    validate_p256_coord(&jwk.y)?;
    Ok(())
}

fn validate_p256_coord(coord: &str) -> Result<(), CloudAuthError> {
    let decoded = base64url_decode_strict(coord).map_err(|_| CloudAuthError::DpopFailed {
        reason: "DPoP JWK coordinate must be canonical unpadded base64url".into(),
    })?;
    if decoded.len() != P256_COORDINATE_BYTES {
        return Err(CloudAuthError::DpopFailed {
            reason: "DPoP JWK coordinate must decode to 32 bytes".into(),
        });
    }
    if decoded.iter().all(|&b| b == 0) {
        return Err(CloudAuthError::DpopFailed {
            reason: "DPoP JWK coordinate cannot be all zeros".into(),
        });
    }
    Ok(())
}

/// Validate a DPoP proof unique identifier (`jti`).
pub fn validate_dpop_jti(jti: &str) -> Result<(), CloudAuthError> {
    if jti.len() < 16 || jti.len() > 128 {
        return Err(CloudAuthError::DpopFailed {
            reason: "DPoP jti must be between 16 and 128 ASCII characters".into(),
        });
    }
    if !jti.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(CloudAuthError::DpopFailed {
            reason: "DPoP jti must contain only printable non-whitespace ASCII".into(),
        });
    }
    Ok(())
}

/// Validate a server-supplied `DPoP-Nonce` value.
pub fn validate_dpop_nonce(nonce: &str) -> Result<(), CloudAuthError> {
    if nonce.is_empty() || nonce.len() > MAX_DPOP_NONCE_BYTES {
        return Err(CloudAuthError::DpopFailed {
            reason: "DPoP nonce must be 1..=512 ASCII characters".into(),
        });
    }
    if !nonce.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(CloudAuthError::DpopFailed {
            reason: "DPoP nonce must contain only printable non-whitespace ASCII".into(),
        });
    }
    Ok(())
}

/// Validate opaque token material without ever echoing token contents in errors.
pub fn validate_token_material(field: &str, token: &str) -> Result<(), CloudAuthError> {
    if token.is_empty() || token.len() > MAX_TOKEN_BYTES {
        return Err(CloudAuthError::Contract(CoreContractError::InvalidInput {
            field: field.into(),
            reason: "token must be non-empty and within size limit".into(),
        }));
    }
    if !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(CloudAuthError::Contract(CoreContractError::InvalidInput {
            field: field.into(),
            reason: "token contains invalid whitespace or control characters".into(),
        }));
    }
    Ok(())
}

/// Validate an account identifier.
pub fn validate_account_id(account_id: &str) -> Result<(), CloudAuthError> {
    if account_id.is_empty()
        || account_id.len() > 256
        || account_id.trim() != account_id
        || has_control_char(account_id)
    {
        return Err(CloudAuthError::Contract(CoreContractError::InvalidInput {
            field: "account_id".into(),
            reason: "must be a non-empty identifier without control characters".into(),
        }));
    }
    Ok(())
}

struct RawOAuthUri<'a> {
    scheme: &'a str,
    authority: &'a str,
    path: &'a str,
    query: Option<&'a str>,
    fragment: Option<&'a str>,
}

/// Split raw custom-scheme URI components before WHATWG `Url::parse` normalization so dot-segment
/// resolution (`/callback/.`, `/callback/extra/..`, `/x/../callback`), empty userinfo/port
/// stripping (`@`, `:@`, `:`), and trailing-space trimming cannot bypass redirect validation.
fn split_raw_oauth_uri(raw: &str) -> Option<RawOAuthUri<'_>> {
    let (scheme, rest) = raw.split_once("://")?;
    let (before_frag, fragment) = match rest.split_once('#') {
        Some((head, frag)) => (head, Some(frag)),
        None => (rest, None),
    };
    let (before_query, query) = match before_frag.split_once('?') {
        Some((head, q)) => (head, Some(q)),
        None => (before_frag, None),
    };
    let (authority, path) = match before_query.find('/') {
        Some(idx) => (&before_query[..idx], &before_query[idx..]),
        None => (before_query, ""),
    };
    Some(RawOAuthUri {
        scheme,
        authority,
        path,
        query,
        fragment,
    })
}

/// Strictly validate an OAuth redirect URI against the GOAT mobile custom-scheme allowlist.
pub fn is_allowed_oauth_redirect_uri(uri: &str) -> bool {
    if uri.is_empty() || uri.trim() != uri || has_control_char(uri) {
        return false;
    }
    let Some(raw) = split_raw_oauth_uri(uri) else {
        return false;
    };
    if !ALLOWED_OAUTH_SCHEMES
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(raw.scheme))
    {
        return false;
    }
    if !raw.authority.eq_ignore_ascii_case(OAUTH_CALLBACK_HOST)
        || raw.path != OAUTH_CALLBACK_PATH
        || raw.query.is_some()
        || raw.fragment.is_some()
    {
        return false;
    }
    let Ok(parsed) = Url::parse(uri) else {
        return false;
    };
    let scheme = parsed.scheme();
    if !ALLOWED_OAUTH_SCHEMES
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(scheme))
    {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some() {
        return false;
    }
    if parsed.host_str().map(str::to_ascii_lowercase).as_deref() != Some(OAUTH_CALLBACK_HOST) {
        return false;
    }
    if parsed.path() != OAUTH_CALLBACK_PATH {
        return false;
    }
    parsed.query().is_none() && parsed.fragment().is_none()
}

/// Strictly validate an OAuth callback URL using allowlisted redirect URI matching and
/// constant-time `state` verification. Never echoes raw query parameters or codes in errors.
///
/// Canonicalizes ONLY two benign browser/server redirect artifacts (matching iOS
/// `CloudOAuthCallbackVerifier`):
/// - a bare empty trailing fragment `#` (`parsed.fragment() == Some("")`), while rejecting any
///   non-empty fragment fail-closed; and
/// - an exact trailing slash `/callback/` when `expected.path() == "/callback"`, while rejecting
///   any extra or dot-segment path components fail-closed before URL normalization.
pub fn validate_oauth_callback(
    callback_url: &str,
    expected_redirect_uri: &str,
    expected_state: &str,
) -> Result<OAuthCallbackOutcome, CloudAuthError> {
    if !is_allowed_oauth_redirect_uri(expected_redirect_uri)
        || expected_state.len() < MIN_OAUTH_STATE_LEN
        || has_control_char(expected_state)
    {
        return Err(CloudAuthError::invalid_callback(
            OAuthCallbackErrorCode::InvalidSessionParams,
        ));
    }
    if callback_url.is_empty()
        || callback_url.trim_start() != callback_url
        || has_control_char(callback_url)
    {
        return Err(CloudAuthError::invalid_callback(
            OAuthCallbackErrorCode::MalformedUrl,
        ));
    }
    let parsed = Url::parse(callback_url)
        .map_err(|_| CloudAuthError::invalid_callback(OAuthCallbackErrorCode::MalformedUrl))?;
    let expected = Url::parse(expected_redirect_uri).map_err(|_| {
        CloudAuthError::invalid_callback(OAuthCallbackErrorCode::InvalidSessionParams)
    })?;
    let raw = split_raw_oauth_uri(callback_url).ok_or_else(|| {
        CloudAuthError::invalid_callback(OAuthCallbackErrorCode::RedirectMismatch)
    })?;
    if raw.fragment.is_none() && callback_url.trim_end() != callback_url {
        return Err(CloudAuthError::invalid_callback(
            OAuthCallbackErrorCode::MalformedUrl,
        ));
    }

    let raw_path_matches = raw.path == expected.path()
        || (expected.path() == OAUTH_CALLBACK_PATH
            && raw.path == OAUTH_CALLBACK_PATH_TRAILING_SLASH);
    let parsed_path_matches = parsed.path() == expected.path()
        || (expected.path() == OAUTH_CALLBACK_PATH
            && parsed.path() == OAUTH_CALLBACK_PATH_TRAILING_SLASH);

    if !raw.scheme.eq_ignore_ascii_case(expected.scheme())
        || !parsed.scheme().eq_ignore_ascii_case(expected.scheme())
        || !expected
            .host_str()
            .is_some_and(|host| raw.authority.eq_ignore_ascii_case(host))
        || parsed.host_str().map(str::to_ascii_lowercase)
            != expected.host_str().map(str::to_ascii_lowercase)
        || !raw_path_matches
        || !parsed_path_matches
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
    {
        return Err(CloudAuthError::invalid_callback(
            OAuthCallbackErrorCode::RedirectMismatch,
        ));
    }

    if raw.fragment.is_some_and(|frag| !frag.is_empty())
        || parsed.fragment().is_some_and(|frag| !frag.is_empty())
    {
        return Err(CloudAuthError::invalid_callback(
            OAuthCallbackErrorCode::UnexpectedFragment,
        ));
    }

    let mut returned_state: Option<String> = None;
    let mut seen_error = false;
    let mut returned_error = false;
    let mut handoff: Option<String> = None;
    let mut code: Option<String> = None;
    let mut handoff_code: Option<String> = None;

    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "state" => {
                if returned_state.is_some() {
                    return Err(CloudAuthError::invalid_callback(
                        OAuthCallbackErrorCode::DuplicateParam,
                    ));
                }
                returned_state = Some(v.into_owned());
            }
            "error" => {
                if seen_error {
                    return Err(CloudAuthError::invalid_callback(
                        OAuthCallbackErrorCode::DuplicateParam,
                    ));
                }
                seen_error = true;
                if !v.is_empty() {
                    returned_error = true;
                }
            }
            "handoff" => {
                if handoff.is_some() {
                    return Err(CloudAuthError::invalid_callback(
                        OAuthCallbackErrorCode::DuplicateParam,
                    ));
                }
                handoff = Some(v.into_owned());
            }
            "code" => {
                if code.is_some() {
                    return Err(CloudAuthError::invalid_callback(
                        OAuthCallbackErrorCode::DuplicateParam,
                    ));
                }
                code = Some(v.into_owned());
            }
            "handoff_code" => {
                if handoff_code.is_some() {
                    return Err(CloudAuthError::invalid_callback(
                        OAuthCallbackErrorCode::DuplicateParam,
                    ));
                }
                handoff_code = Some(v.into_owned());
            }
            _ => {}
        }
    }

    let state = returned_state
        .ok_or_else(|| CloudAuthError::invalid_callback(OAuthCallbackErrorCode::MissingState))?;
    if !constant_time_eq(state.as_bytes(), expected_state.as_bytes()) {
        return Err(CloudAuthError::invalid_callback(
            OAuthCallbackErrorCode::StateMismatch,
        ));
    }
    if returned_error {
        return Err(CloudAuthError::invalid_callback(
            OAuthCallbackErrorCode::ProviderDenied,
        ));
    }

    let untrimmed_code = handoff.or(code).or(handoff_code);
    if untrimmed_code.as_deref().is_some_and(has_control_char) {
        return Err(CloudAuthError::invalid_callback(
            OAuthCallbackErrorCode::InvalidCodeFormat,
        ));
    }
    let raw_code = untrimmed_code
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| CloudAuthError::invalid_callback(OAuthCallbackErrorCode::MissingCode))?;
    if raw_code.len() > MAX_TOKEN_BYTES {
        return Err(CloudAuthError::invalid_callback(
            OAuthCallbackErrorCode::InvalidCodeFormat,
        ));
    }

    Ok(OAuthCallbackOutcome {
        code: Zeroizing::new(raw_code),
        state: Zeroizing::new(state),
    })
}
