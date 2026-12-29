//! Shared low-level text and ASCII hex utilities for `goat2-client-core` and `goat2-client-ffi`.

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

/// Truncates `input` to at most `max_bytes` UTF-8 bytes without splitting a scalar value.
pub fn truncate_utf8(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input[..end].to_owned()
}
