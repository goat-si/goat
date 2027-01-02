//! Shared host primitives: wall-clock ms, hex, SHA-256, loopback checks, UTF-8/UTF-16 helpers,
//! and serde defaults.

use std::io::{self, Read};
use std::net::IpAddr;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rand::RngCore;
use sha2::{Digest, Sha256};

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub fn now_ms_i64() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX_LOWER[(b >> 4) as usize] as char);
        out.push(HEX_LOWER[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn hex_lower_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    }
}

pub fn hex_decode(raw: &str) -> Option<Vec<u8>> {
    let bytes = raw.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        out.push((hex_nibble(pair[0])? << 4) | hex_nibble(pair[1])?);
    }
    Some(out)
}

pub fn hex_decode_fixed<const N: usize>(raw: &str) -> Option<[u8; N]> {
    let bytes = raw.as_bytes();
    if bytes.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (slot, pair) in out.iter_mut().zip(bytes.chunks_exact(2)) {
        *slot = (hex_nibble(pair[0])? << 4) | hex_nibble(pair[1])?;
    }
    Some(out)
}

pub fn hex_decode_lower_fixed<const N: usize>(raw: &str) -> Option<[u8; N]> {
    let bytes = raw.as_bytes();
    if bytes.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (slot, pair) in out.iter_mut().zip(bytes.chunks_exact(2)) {
        *slot = (hex_lower_nibble(pair[0])? << 4) | hex_lower_nibble(pair[1])?;
    }
    Some(out)
}

pub fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub fn random_hex(num_bytes: usize) -> String {
    let mut bytes = vec![0u8; num_bytes];
    rand::rng().fill_bytes(&mut bytes);
    hex_encode(&bytes)
}

pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&sha256_bytes(bytes))
}

pub fn is_sha256_hex(s: &str) -> bool {
    is_hex(s, 64)
}

pub fn is_sha256_lower_hex(s: &str) -> bool {
    is_lower_hex(s, 64)
}

pub fn sha256_reader<R: Read>(reader: &mut R) -> io::Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        hasher.update(&buf[..n]);
    }
    Ok((size, hex_encode(&hasher.finalize())))
}

pub fn sha256_file(path: &Path) -> io::Result<(u64, String)> {
    let mut file = std::fs::File::open(path)?;
    sha256_reader(&mut file)
}

pub fn is_loopback_ip(ip: IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

pub fn is_loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .is_ok_and(is_loopback_ip)
}

pub fn is_loopback_host_literal(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

pub fn truncate_chars_checked(text: &str, max_chars: usize) -> (String, bool) {
    for (count, (idx, _)) in text.char_indices().enumerate() {
        if count == max_chars {
            return (format!("{}…", &text[..idx]), true);
        }
    }
    (text.to_owned(), false)
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    truncate_chars_checked(text, max_chars).0
}

pub fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

pub fn truncate_utf8_in_place(value: &mut String, max_bytes: usize) {
    if value.len() > max_bytes {
        let end = truncate_utf8_bytes(value, max_bytes).len();
        value.truncate(end);
    }
}

pub const fn default_true() -> bool {
    true
}

pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn utf16_prefix_byte_len(text: &str, max_units: usize) -> usize {
    let mut units = 0;
    for (idx, ch) in text.char_indices() {
        let len = ch.len_utf16();
        if len > max_units - units {
            return idx;
        }
        units += len;
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_true_and_utf16_helpers_handle_surrogates_and_bounds() {
        assert!(default_true());
        assert_eq!(utf16_len("a가😀"), 4);
        assert_eq!(utf16_prefix_byte_len("a가😀b", 0), 0);
        assert_eq!(utf16_prefix_byte_len("a가😀b", 2), "a가".len());
        assert_eq!(utf16_prefix_byte_len("a가😀b", 3), "a가".len());
        assert_eq!(utf16_prefix_byte_len("a가😀b", 4), "a가😀".len());
        assert_eq!(utf16_prefix_byte_len("a가😀b", usize::MAX), "a가😀b".len());
    }
}
