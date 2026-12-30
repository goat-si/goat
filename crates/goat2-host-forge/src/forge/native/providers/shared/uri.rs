//! Shared URI component encoding (`encodeURIComponent`) and segment percent-decoding modes.

use std::fmt::Write as _;

/// JavaScript `encodeURIComponent` (unreserved: `A-Z a-z 0-9 - _ . ! ~ * ' ( )`).
pub(crate) fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `decodeURIComponent`: a malformed `%` escape or non-UTF-8 result is an error.
pub(crate) fn percent_decode_strict(value: &str) -> Result<String, ()> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let (Some(&hi), Some(&lo)) = (bytes.get(index + 1), bytes.get(index + 2)) else {
                return Err(());
            };
            let (Some(high), Some(low)) = (hex_nibble(hi), hex_nibble(lo)) else {
                return Err(());
            };
            out.push(high * 16 + low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|_| ())
}

/// `decodeURIComponent` for a path segment: invalid `%` escapes stay literal and valid later
/// escapes decode; non-UTF-8 output falls back to the original segment unchanged.
pub(crate) fn percent_decode_lossy(segment: &str) -> String {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && index + 2 < bytes.len()
            && let (Some(high), Some(low)) =
                (hex_nibble(bytes[index + 1]), hex_nibble(bytes[index + 2]))
        {
            out.push(high * 16 + low);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| segment.to_owned())
}

/// Decode a URI segment, returning the original string unchanged if any `%` escape or UTF-8
/// sequence is malformed.
pub(crate) fn percent_decode_all_or_nothing(value: &str) -> String {
    percent_decode_strict(value).unwrap_or_else(|()| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_uri_components() {
        assert_eq!(encode_component("a b+c~(d)!*'()"), "a%20b%2Bc~(d)!*'()");
        assert_eq!(encode_component("heads/a!~한"), "heads%2Fa!~%ED%95%9C");
        assert_eq!(percent_decode_strict("a%2Fb%20c").unwrap(), "a/b c");
        assert!(percent_decode_strict("a%2").is_err());
        assert!(percent_decode_strict("%FF").is_err());
        assert_eq!(percent_decode_lossy("bad%zz%20ok"), "bad%zz ok");
        assert_eq!(percent_decode_lossy("%FF"), "%FF");
        assert_eq!(percent_decode_all_or_nothing("bad%zz%20ok"), "bad%zz%20ok");
        assert_eq!(percent_decode_all_or_nothing("a%20b"), "a b");
    }
}
