//! Shared, dependency-free redaction primitives and sensitivity predicates (`M1-G`).

/// Replacement marker substituted for all redacted secret values.
pub const REDACTED_PLACEHOLDER: &str = "[REDACTED]";
pub(super) const REDACTED_BYTES: &[u8] = REDACTED_PLACEHOLDER.as_bytes();

/// Maximum byte size accepted for synchronous redaction before fail-closed truncation.
pub const MAX_REDACT_INPUT_BYTES: usize = 64 * 1024;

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
    "passphrase",
    "passwd",
    "password",
    "pen",
    "code",
    "handoff",
    "handoff_code",
    "secret",
    "session",
    "pwd",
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
    "passphrase",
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

/// A name that means a secret wherever it stands, so "password:x" is one without a space after the colon. The other
/// names also occur in "code:12", "max_tokens:4096" and "secrets:read".
pub(super) fn is_strong_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    ["passw", "passphrase", "pwd", "api_key", "api-key", "apikey"]
        .iter()
        .any(|needle| lower.contains(needle))
        || lower.ends_with("secret")
        || lower.ends_with("token")
        || is_secret_variable(key)
}

/// STRIPE_KEY and db_pass. A key counts only in capitals: "primary_key" is a word of a schema.
pub(super) fn is_secret_variable(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    lower.ends_with("_pass")
        || lower.ends_with("_pwd")
        || (key.ends_with("_KEY") && !key.bytes().any(|b| b.is_ascii_lowercase()))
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

/// Advance past an escaped JSON-interior quoted string starting at `\"` (`backslash_start`).
///
/// Under two escaping layers (quoted value inside a JSON string), a closing quote preceded by `m`
/// literal backslashes serializes as `4m + 1` backslashes + `"` (`bs_count % 4 == 1`: 1, 5, 9, …),
/// whereas an escaped literal quote inside the value serializes as `4m + 3` backslashes + `"`
/// (`bs_count % 4 == 3`: 3, 7, 11, …). Fails closed to `bytes.len()`.
pub(super) fn scan_escaped_quoted_value_fail_closed(bytes: &[u8], backslash_start: usize) -> usize {
    let mut idx = backslash_start + 2;
    while idx < bytes.len() {
        if bytes[idx] == b'\\' {
            let bs_start = idx;
            while idx < bytes.len() && bytes[idx] == b'\\' {
                idx += 1;
            }
            let bs_count = idx - bs_start;
            if idx < bytes.len() && bytes[idx] == b'"' {
                if bs_count % 4 == 1 {
                    return idx + 1;
                }
                idx += 1;
            }
            continue;
        }
        idx += 1;
    }
    bytes.len()
}

/// Returns `true` iff `quote_end` ends on an unescaped outer `"` (even number of preceding `\`).
pub(super) fn has_unescaped_closing_quote(
    bytes: &[u8],
    quote_start: usize,
    quote_end: usize,
) -> bool {
    if quote_end <= quote_start + 1 || bytes[quote_end - 1] != b'"' {
        return false;
    }
    let mut bs_count = 0usize;
    let mut idx = quote_end - 1;
    while idx > quote_start + 1 && bytes[idx - 1] == b'\\' {
        bs_count += 1;
        idx -= 1;
    }
    bs_count.is_multiple_of(2)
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

/// Advance past a JSON array `[...]` or object `{...}` starting at `start`, respecting nested
/// brackets and quoted strings. Fails closed to `bytes.len()` if truncated/unclosed.
pub(super) fn scan_json_container_fail_closed(bytes: &[u8], start: usize) -> usize {
    let mut idx = start;
    let mut depth = 0usize;
    while idx < bytes.len() {
        match bytes[idx] {
            b'"' | b'\'' => {
                idx = scan_quoted_value_fail_closed(bytes, idx);
            }
            b'[' | b'{' => {
                depth += 1;
                idx += 1;
            }
            b']' | b'}' => {
                depth = depth.saturating_sub(1);
                idx += 1;
                if depth == 0 {
                    return idx;
                }
            }
            _ => idx += 1,
        }
    }
    bytes.len()
}

/// Scan an unquoted token, recognizing `[REDACTED]` atomically via byte comparison so repeated
/// redaction is idempotent and never slices mid-UTF-8.
pub(super) fn scan_token_end(bytes: &[u8], start: usize) -> usize {
    if bytes[start..].starts_with(REDACTED_BYTES) {
        return start + REDACTED_BYTES.len();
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

/// Decode JSON string escapes (including `\uXXXX` and simple escapes) in a quoted JSON key so
/// obfuscated property names like `"to\u006ben"` are classified accurately.
pub(super) fn decode_json_key_escapes(raw_inner: &str) -> String {
    if !raw_inner.contains('\\') {
        return raw_inner.to_owned();
    }
    let bytes = raw_inner.as_bytes();
    let mut out = String::with_capacity(raw_inner.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'"' => {
                    out.push('"');
                    i += 2;
                    continue;
                }
                b'\\' => {
                    out.push('\\');
                    i += 2;
                    continue;
                }
                b'/' => {
                    out.push('/');
                    i += 2;
                    continue;
                }
                b'u' if i + 5 < bytes.len() => {
                    if let Some(code) = decode_hex_u16(&bytes[i + 2..i + 6])
                        && let Some(ch) = char::from_u32(u32::from(code))
                    {
                        out.push(ch);
                        i += 6;
                        continue;
                    }
                }
                _ => {}
            }
        }
        let ch_len = next_char_len(raw_inner, i);
        out.push_str(&raw_inner[i..i + ch_len]);
        i += ch_len;
    }
    out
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

fn decode_hex_u16(slice: &[u8]) -> Option<u16> {
    if slice.len() != 4 {
        return None;
    }
    let b0 = u16::from(hex_nibble(slice[0])?);
    let b1 = u16::from(hex_nibble(slice[1])?);
    let b2 = u16::from(hex_nibble(slice[2])?);
    let b3 = u16::from(hex_nibble(slice[3])?);
    Some((b0 << 12) | (b1 << 8) | (b2 << 4) | b3)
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
