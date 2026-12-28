//! Strict callback URL parsing, constant-time state verification, and zeroizing payload
//! extraction for [`super::SignInHandoffDriver`].

use std::borrow::Cow;

use goat2_host_ports::mcp::provider_lifecycle::validate_remote_oauth_callback_value;
use goat2_host_secrets::ZeroizingString;
use sha2::{Digest, Sha256};

use super::{
    ArmedSession, HandoffCallbackPayload, HandoffDelivery, HandoffDeliveryTarget,
    HandoffRejectReason,
};

/// Maximum callback URL length in UTF-16 units (matching `SignInCallbackUrl`).
const MAX_CALLBACK_URL_UTF16: usize = 16_384;
/// Maximum `state` parameter length in characters.
const MAX_STATE_CHARS: usize = 512;
/// Longest suffix that ChatGPT's onboarding may add to `state`.
const MAX_STATE_SUFFIX_BYTES: usize = 64;
/// Maximum `flow_id` length in characters.
const MAX_FLOW_ID_CHARS: usize = 128;

const STATE_HASH_DOMAIN: &[u8] = b"goat2-signin-handoff-state\0";

pub(super) struct ParsedCallback {
    origin: String,
    path: String,
    state: Option<ZeroizingString>,
    state_duplicated: bool,
    code: Option<ZeroizingString>,
    code_duplicated: bool,
    has_error: bool,
    canonical_url: ZeroizingString,
}

fn cow_into_zeroizing(v: Cow<'_, str>) -> ZeroizingString {
    match v {
        Cow::Owned(s) => ZeroizingString::new(s),
        Cow::Borrowed(s) => ZeroizingString::new(s),
    }
}

pub(super) fn parse_incoming_callback(
    raw_callback_url: &str,
) -> Result<ParsedCallback, HandoffRejectReason> {
    // Reject control chars, whitespace, and any fragment `#` BEFORE parsing (WHATWG url::Url
    // strips \r/\n/\t silently).
    if raw_callback_url.is_empty()
        || raw_callback_url.encode_utf16().count() > MAX_CALLBACK_URL_UTF16
        || raw_callback_url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '#')
    {
        return Err(HandoffRejectReason::InvalidCallbackUrl);
    }

    // Split BEFORE `?` so secret query strings (`code=`, `state=`, `access_token=`) NEVER enter
    // an unzeroized `url::Url` heap buffer.
    let (base_without_query, raw_query) = match raw_callback_url.split_once('?') {
        Some((base, query)) => (base, Some(query)),
        None => (raw_callback_url, None),
    };

    // Reject bare `@` userinfo, backslashes, `//` paths, dot segments, and encoded path traversal
    // before WHATWG normalization.
    if has_unsafe_raw_base_url(base_without_query) {
        return Err(HandoffRejectReason::InvalidCallbackUrl);
    }

    let parsed_base =
        url::Url::parse(base_without_query).map_err(|_| HandoffRejectReason::InvalidCallbackUrl)?;
    if !matches!(parsed_base.scheme(), "http" | "https")
        || !parsed_base.origin().is_tuple()
        || !parsed_base.username().is_empty()
        || parsed_base.password().is_some()
        || parsed_base.port() == Some(0)
        || parsed_base.query().is_some()
        || parsed_base.fragment().is_some()
    {
        return Err(HandoffRejectReason::InvalidCallbackUrl);
    }

    let mut state: Option<ZeroizingString> = None;
    let mut state_duplicated = false;
    let mut code: Option<ZeroizingString> = None;
    let mut code_duplicated = false;
    let mut has_error = false;

    if let Some(query) = raw_query {
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            // Move every owned value into ZeroizingString immediately so even duplicate or
            // unrelated secret params (e.g., access_token) are zeroized on drop.
            let zeroized_v = cow_into_zeroizing(v);
            match k.as_ref() {
                "state" => {
                    if state.is_some() {
                        state_duplicated = true;
                        drop(zeroized_v);
                    } else {
                        state = Some(zeroized_v);
                    }
                }
                "code" => {
                    if code.is_some() {
                        code_duplicated = true;
                        drop(zeroized_v);
                    } else {
                        code = Some(zeroized_v);
                    }
                }
                "error" => {
                    has_error = true;
                    drop(zeroized_v);
                }
                _ => drop(zeroized_v),
            }
        }
    }

    let origin = parsed_base.origin().ascii_serialization();
    let path = parsed_base.path().to_owned();
    let query_extra = raw_query.map_or(0, |q| 1 + q.len());
    let mut canonical = String::with_capacity(origin.len() + path.len() + query_extra);
    canonical.push_str(&origin);
    canonical.push_str(&path);
    if let Some(q) = raw_query {
        canonical.push('?');
        canonical.push_str(q);
    }
    let canonical_url = ZeroizingString::new(canonical);

    Ok(ParsedCallback {
        origin,
        path,
        state,
        state_duplicated,
        code,
        code_duplicated,
        has_error,
        canonical_url,
    })
}

pub(super) fn validate_against_session(
    session: &ArmedSession,
    parsed: &ParsedCallback,
) -> Option<HandoffRejectReason> {
    if parsed.origin != session.expected_origin {
        return Some(HandoffRejectReason::OriginMismatch);
    }
    if parsed.path != session.expected_path {
        return Some(HandoffRejectReason::PathMismatch);
    }
    if parsed.state_duplicated {
        return Some(HandoffRejectReason::MissingState);
    }
    let Some(actual_state) = parsed.state.as_ref() else {
        return Some(HandoffRejectReason::MissingState);
    };
    if !valid_state_value(actual_state.as_str()) {
        return Some(HandoffRejectReason::StateMismatch);
    }
    if !state_matches(session, actual_state.as_str()) {
        return Some(HandoffRejectReason::StateMismatch);
    }
    if parsed.has_error {
        return Some(HandoffRejectReason::OAuthError);
    }
    if parsed.code_duplicated {
        return Some(HandoffRejectReason::MissingCode);
    }
    let Some(code) = parsed.code.as_ref() else {
        return Some(HandoffRejectReason::MissingCode);
    };
    let code_str = code.as_str();
    if code_str.is_empty() || code_str.trim().is_empty() || code_str.chars().any(char::is_control) {
        return Some(HandoffRejectReason::MissingCode);
    }

    if session.target.is_remote() {
        let remote_ok = match &session.target {
            HandoffDeliveryTarget::CallbackUrl { .. } => {
                validate_remote_oauth_callback_value(true, parsed.canonical_url.as_str()).is_ok()
            }
            HandoffDeliveryTarget::CredentialCode { .. } => {
                validate_remote_oauth_callback_value(false, code_str).is_ok()
            }
        };
        if !remote_ok {
            return Some(HandoffRejectReason::DisallowedRemoteCredential);
        }
    }

    None
}

pub(super) fn build_delivery(session: ArmedSession, parsed: ParsedCallback) -> HandoffDelivery {
    // Each claim is its own request: a page that is opened again later brings another code.
    let client_request_id = format!(
        "handoff:{}:{}",
        session.flow_id,
        uuid::Uuid::new_v4().simple()
    );
    match session.target {
        HandoffDeliveryTarget::CredentialCode {
            instance_id,
            interaction_id,
            field_name,
            machine,
        } => {
            let code = parsed
                .code
                .unwrap_or_else(|| ZeroizingString::new(String::new()));
            HandoffDelivery {
                instance_id,
                flow_id: session.flow_id,
                client_request_id,
                machine,
                payload: HandoffCallbackPayload::CredentialCode {
                    interaction_id,
                    field_name,
                    code,
                },
            }
        }
        HandoffDeliveryTarget::CallbackUrl {
            instance_id,
            machine,
        } => HandoffDelivery {
            instance_id,
            flow_id: session.flow_id,
            client_request_id,
            machine,
            payload: HandoffCallbackPayload::CallbackUrl {
                callback_url: parsed.canonical_url,
            },
        },
    }
}

/// Domain-separated SHA-256 digest of OAuth `state` (enables constant-time verification and
/// replay detection without ever storing plaintext `state`).
pub(super) fn hash_state(state: &str) -> [u8; 32] {
    hash_state_bytes(state.as_bytes())
}

fn hash_state_bytes(state: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(STATE_HASH_DOMAIN);
    hasher.update(state);
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Whether `actual` is the session's state, or that whole state with 1 to 64 more of `[A-Za-z0-9_-]` where the session
/// allows a suffix (the rule of `goat2_engine_api::loopback_callback`).
fn state_matches(session: &ArmedSession, actual: &str) -> bool {
    let whole = ct_eq_32(&session.expected_state_hash, &hash_state(actual));
    let Some(len) = session.suffixed_state_len else {
        return whole;
    };
    let Some((state, suffix)) = actual.as_bytes().split_at_checked(len) else {
        return false;
    };
    let suffix_ok = (1..=MAX_STATE_SUFFIX_BYTES).contains(&suffix.len())
        && suffix
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    whole || (suffix_ok && ct_eq_32(&session.expected_state_hash, &hash_state_bytes(state)))
}

/// Constant-time equality over fixed 32-byte digests (no early exit, no length oracle).
pub(super) fn ct_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff: u8 = 0;
    for i in 0..32 {
        diff |= a[i] ^ b[i];
    }
    std::hint::black_box(diff) == 0
}

pub(super) fn valid_flow_id(flow_id: &str) -> bool {
    !flow_id.is_empty()
        && flow_id.chars().count() <= MAX_FLOW_ID_CHARS
        && !flow_id
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\0')
}

pub(super) fn valid_state_value(state: &str) -> bool {
    !state.is_empty()
        && state.chars().count() <= MAX_STATE_CHARS
        && !state
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\0')
}

pub(super) fn normalize_expected_origin(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > 2048
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let after_scheme = raw.split_once("://")?.1;
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    if authority.contains('@') || authority.contains('\\') {
        return None;
    }
    if let Some((_, rest)) = after_scheme.split_once('/')
        && !rest.is_empty()
    {
        return None;
    }
    let parsed = url::Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.origin().is_tuple()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port() == Some(0)
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.path() != "/"
    {
        return None;
    }
    Some(parsed.origin().ascii_serialization())
}

pub(super) fn valid_expected_path(path: &str) -> bool {
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.len() > 2048
        || path.contains(['?', '#', '\\', '\0'])
        || path.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return false;
    }
    !has_path_traversal_tokens(path)
}

fn has_unsafe_raw_base_url(base_without_query: &str) -> bool {
    let Some((_, after_scheme)) = base_without_query.split_once("://") else {
        return true;
    };
    if after_scheme.contains('\\') {
        return true;
    }
    let (authority, raw_path_tail) = match after_scheme.split_once('/') {
        Some((auth, tail)) => (auth, Some(tail)),
        None => (after_scheme, None),
    };
    if authority.contains('@') {
        return true;
    }
    let Some(tail) = raw_path_tail else {
        return false;
    };
    let raw_path = format!("/{tail}");
    raw_path.starts_with("//") || has_path_traversal_tokens(&raw_path)
}

fn has_path_traversal_tokens(path: &str) -> bool {
    if path.split('/').any(|seg| seg == "." || seg == "..") {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c") || lower.contains("%00")
}
