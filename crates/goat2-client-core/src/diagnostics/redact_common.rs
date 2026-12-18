//! Shared, dependency-free redaction primitives and sensitivity predicates (`M1-G`).

/// Replacement marker substituted for all redacted secret values.
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";

/// Maximum byte size accepted for synchronous redaction before fail-closed truncation.
pub const MAX_REDACT_INPUT_BYTES: usize = 64 * 1024;

/// Maximum key length scanned in key-value/JSON pairs (keeps scanning strictly linear `O(n)`).
pub(super) const MAX_KV_KEY_SCAN_BYTES: usize = 128;

const SENSITIVE_KEY_EXACT: &[&str] = &[
    "auth",
    "authorization",
    "cookie",
    "set-cookie",
    "set_cookie",
    "dpop",
    "jwt",
    "key",
    "pass",
    "passwd",
    "password",
    "pen",
    "code",
    "handoff",
    "handoff_code",
    "secret",
    "session",
    "sig",
    "signature",
    "token",
    "credential",
    "credentials",
];

const SENSITIVE_KEY_SUBSTRINGS: &[&str] = &[
    "token",
    "secret",
    "password",
    "passwd",
    "apikey",
    "api_key",
    "api-key",
    "authorization",
    "cookie",
    "dpop",
    "private_key",
    "private-key",
    "privatekey",
    "credential",
    "handoff",
    "room_key",
    "room-key",
    "pen_key",
    "pen_invite",
    "session_id",
    "session-id",
    "jwt",
];

/// Returns `true` if a structured field name, query key, or JSON property name is secret-bearing.
pub fn is_sensitive_key(key: &str) -> bool {
    let lower = key.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return false;
    }
    if SENSITIVE_KEY_EXACT.contains(&lower.as_str()) {
        return true;
    }
    SENSITIVE_KEY_SUBSTRINGS
        .iter()
        .any(|needle| lower.contains(needle))
}

pub(super) fn is_key_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

pub(super) fn is_word_boundary_before(bytes: &[u8], pos: usize) -> bool {
    if pos == 0 {
        return true;
    }
    let prev = bytes[pos - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

/// Strict boundary for key-value keys (includes `-` so hyphenated strings cannot cause quadratic
/// rescanning across repeated `-` delimiters).
pub(super) fn is_key_boundary_before(bytes: &[u8], pos: usize) -> bool {
    pos == 0 || !is_key_char(bytes[pos - 1])
}

pub(super) fn skip_ascii_ws(bytes: &[u8], mut idx: usize) -> usize {
    while idx < bytes.len() && bytes[idx].is_ascii_whitespace() {
        idx += 1;
    }
    idx
}

/// Advance past a quoted JSON/header string starting at `quote_start` (`"` or `'`).
/// Fails closed: if the string is truncated without a closing quote, returns `bytes.len()`.
pub(super) fn scan_quoted_value_fail_closed(bytes: &[u8], quote_start: usize) -> usize {
    let quote = bytes[quote_start];
    let mut idx = quote_start + 1;
    let mut escaped = false;
    while idx < bytes.len() {
        let b = bytes[idx];
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if b == quote {
            return idx + 1;
        }
        idx += 1;
    }
    bytes.len()
}

/// Scan an unquoted token, recognizing `[REDACTED]` atomically so repeated redaction is
/// idempotent (`Bearer [REDACTED]` never becomes `Bearer [REDACTED]]`).
pub(super) fn scan_token_end(input: &str, bytes: &[u8], start: usize) -> usize {
    if input[start..].starts_with(REDACTED_PLACEHOLDER) {
        return start + REDACTED_PLACEHOLDER.len();
    }
    let mut idx = start;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_whitespace()
            || matches!(
                b,
                b'"' | b'\'' | b',' | b';' | b')' | b']' | b'}' | b'<' | b'>'
            )
        {
            break;
        }
        idx += 1;
    }
    idx
}

pub(super) fn percent_decode_ascii_lossy(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(decoded) = decode_hex_pair(bytes[i + 1], bytes[i + 2])
        {
            out.push(decoded);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decode_hex_pair(hi: u8, lo: u8) -> Option<u8> {
    let h = hex_nibble(hi)?;
    let l = hex_nibble(lo)?;
    Some((h << 4) | l)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
}

pub(super) fn next_char_len(s: &str, pos: usize) -> usize {
    s[pos..].chars().next().map_or(1, char::len_utf8)
}
