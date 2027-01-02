//! Shared low-level text, UTF-8 truncation, ASCII hex, and JSON/serde utilities for
//! `goat2-client-core` and `goat2-client-ffi`.

use serde_json::Value;

/// Decodes a single ASCII hexadecimal digit into its 4-bit value (`0..=15`).
#[inline]
pub fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decodes two ASCII hexadecimal digits (`hi`, `lo`) into a byte.
#[inline]
pub fn decode_hex_pair(hi: u8, lo: u8) -> Option<u8> {
    Some((hex_nibble(hi)? << 4) | hex_nibble(lo)?)
}

/// Returns the longest valid UTF-8 prefix of `input` whose byte length is at most `max_bytes`.
#[inline]
pub fn truncate_utf8_str(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    &input[..input.floor_char_boundary(max_bytes)]
}

/// Truncates `input` to at most `max_bytes` UTF-8 bytes without splitting a scalar value.
pub fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    truncate_utf8_str(input, max_bytes).to_owned()
}

/// Serde default helper returning `true`.
#[inline]
pub const fn default_true() -> bool {
    true
}

/// Extracts a trimmed, non-empty `&str` from an optional JSON value.
#[inline]
pub fn non_empty_json_str(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Extracts a trimmed, non-empty owned `String` from an optional JSON value.
#[inline]
pub fn non_empty_json_string(value: Option<&Value>) -> Option<String> {
    non_empty_json_str(value).map(str::to_owned)
}
