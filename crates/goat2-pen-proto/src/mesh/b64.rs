//! Go's `ident.B64` (`base64.RawURLEncoding`, not strict): the encoding of keys, hashes, nonces and signed bodies.
//!
//! Decoding follows Go exactly, which is more lenient than canonical base64url: CR and LF anywhere are skipped, padding
//! is refused, and non-zero bits after the last whole byte are accepted (so one key has more than one spelling; Go keys
//! records and members by the spelling, and so does this port).

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// `ident.B64.EncodeToString`.
pub fn encode(b: &[u8]) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for chunk in b.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &c)| n | (u32::from(c) << (16 - 8 * i)));
        let digits = chunk.len() + 1;
        for k in 0..digits {
            out.push(char::from(ALPHABET[((n >> (18 - 6 * k)) & 63) as usize]));
        }
    }
    out
}

/// `ident.B64.DecodeString`.
pub fn decode(s: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(s.len());
    for c in s.bytes() {
        if c == b'\r' || c == b'\n' {
            continue;
        }
        let d = ALPHABET.iter().position(|&a| a == c)?;
        vals.push(d as u32);
    }
    if vals.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(vals.len() * 3 / 4);
    for chunk in vals.chunks(4) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &d)| n | (d << (18 - 6 * i)));
        let bytes = n.to_be_bytes();
        out.extend_from_slice(&bytes[1..chunk.len()]);
    }
    Some(out)
}

/// `ident.DecodeKey`: a lenient base64url string that decodes to 32 bytes.
pub fn decode_key(s: &str) -> Option<[u8; 32]> {
    decode(s)?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lenient_as_go() {
        assert_eq!(encode(&[1, 2, 3, 250]), "AQID-g");
        assert_eq!(decode("AQID-g"), Some(vec![1, 2, 3, 250]));
        // Trailing bits and line breaks are accepted, padding and a dangling digit are not.
        assert_eq!(decode("AQID-h"), Some(vec![1, 2, 3, 250]));
        assert_eq!(decode("AQ\r\nID-g"), Some(vec![1, 2, 3, 250]));
        assert_eq!(decode("AQID-g=="), None);
        assert_eq!(decode("AQIDA"), None);
        assert_eq!(decode(""), Some(vec![]));
    }
}
