//! Go's `ident.B64` (`base64.RawURLEncoding`, not strict): the encoding of keys, hashes, nonces and signed bodies.
//!
//! Decoding follows Go exactly, which is more lenient than canonical base64url: CR and LF anywhere are skipped, padding
//! is refused, and non-zero bits after the last whole byte are accepted (so one key has more than one spelling; Go keys
//! records and members by the spelling, and so does this port).

use base64::Engine as _;
use base64::alphabet::URL_SAFE;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use zeroize::Zeroizing;

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

const GO_RAW_URL: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::RequireNone)
        .with_decode_allow_trailing_bits(true),
);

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

/// `ident.B64.DecodeString` into zeroizing, preallocated storage (no unzeroized intermediate digit vector).
pub fn decode_zeroizing(s: &str) -> Option<Zeroizing<Vec<u8>>> {
    let mut cleaned = Zeroizing::new(Vec::with_capacity(s.len()));
    cleaned.extend(s.bytes().filter(|&c| c != b'\r' && c != b'\n'));
    if cleaned.len() % 4 == 1 {
        return None;
    }
    let mut out = Zeroizing::new(vec![0u8; cleaned.len() / 4 * 3 + 3]);
    let n = GO_RAW_URL
        .decode_slice(cleaned.as_slice(), out.as_mut_slice())
        .ok()?;
    out.truncate(n);
    Some(out)
}

/// `ident.B64.DecodeString`.
pub fn decode(s: &str) -> Option<Vec<u8>> {
    decode_zeroizing(s).map(|mut z| std::mem::take(&mut *z))
}

/// `ident.DecodeKey`: a lenient base64url string that decodes to 32 bytes.
pub fn decode_key(s: &str) -> Option<[u8; 32]> {
    let raw = decode_zeroizing(s)?;
    raw.as_slice().try_into().ok()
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
