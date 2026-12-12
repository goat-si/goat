//! Pinned 32 KiB Zstandard dictionary and capability constants for `client_ws.zstd/1` (P14-3).
//!
//! Both the Rust host (`goat2-host-ws`) and TypeScript clients (`@goat2/contracts-rs/client-ws-dict`)
//! load the exact same 32 KiB dictionary file (`packages/contracts-rs/dict/goat2-hostframe-v1.dict`),
//! pinned by its 16-hex-char SHA-256 prefix (`CLIENT_WS_ZSTD_DICT_SHA256_16`).

/// Capability advertised in `phone_hello` and negotiated via `transport_negotiate`.
pub const CLIENT_WS_ZSTD_CAP: &str = "client_ws.zstd/1";
/// First 16 lowercase hex characters of SHA-256(`CLIENT_WS_ZSTD_DICT`).
pub const CLIENT_WS_ZSTD_DICT_SHA256_16: &str = "09b78446ef28d6cc";
/// Dictionary capability token advertised alongside [CLIENT_WS_ZSTD_CAP].
pub const CLIENT_WS_ZSTD_DICT_CAP: &str = "dict:09b78446ef28d6cc";
/// Prefix for dictionary hash tokens in `transport_negotiate` / `phone_hello`.
pub const CLIENT_WS_ZSTD_DICT_PREFIX: &str = "dict:";
/// Zstandard formatted dictionary ID (`"G2W1"` little-endian).
pub const CLIENT_WS_ZSTD_DICT_ID: u32 = 0x4732_5731;
/// Hard ceiling on the shipped client WebSocket dictionary size (32 KiB).
pub const CLIENT_WS_ZSTD_DICT_MAX_BYTES: usize = 32 * 1024;
/// Deterministic 32 KiB trained dictionary shared between host and clients.
pub const CLIENT_WS_ZSTD_DICT: &[u8] =
    include_bytes!("../../../packages/contracts-rs/dict/goat2-hostframe-v1.dict");

/// Validates that `token` is `dict:<16 lowercase hex chars>` and returns the 16-char hash.
pub fn parse_dict_hash_token(token: &str) -> Option<&str> {
    let hash = token.strip_prefix(CLIENT_WS_ZSTD_DICT_PREFIX)?;
    if hash.len() == 16
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        Some(hash)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn pinned_dictionary_matches_hash_magic_and_id() {
        assert!(!CLIENT_WS_ZSTD_DICT.is_empty());
        assert!(CLIENT_WS_ZSTD_DICT.len() <= CLIENT_WS_ZSTD_DICT_MAX_BYTES);
        assert_eq!(
            &CLIENT_WS_ZSTD_DICT[0..4],
            &0xEC30_A437u32.to_le_bytes(),
            "formatted zstd dictionary magic"
        );
        assert_eq!(
            &CLIENT_WS_ZSTD_DICT[4..8],
            &CLIENT_WS_ZSTD_DICT_ID.to_le_bytes(),
            "formatted zstd dictionary id"
        );
        let digest = Sha256::digest(CLIENT_WS_ZSTD_DICT);
        let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, CLIENT_WS_ZSTD_DICT_SHA256_16);
        assert_eq!(
            CLIENT_WS_ZSTD_DICT_CAP,
            format!("{CLIENT_WS_ZSTD_DICT_PREFIX}{CLIENT_WS_ZSTD_DICT_SHA256_16}")
        );
        assert_eq!(
            parse_dict_hash_token(CLIENT_WS_ZSTD_DICT_CAP),
            Some(CLIENT_WS_ZSTD_DICT_SHA256_16)
        );
        assert_eq!(parse_dict_hash_token("dict:NOTHEX1234567890"), None);
        assert_eq!(parse_dict_hash_token("dict:0123456789abcdef0"), None);
        assert_eq!(parse_dict_hash_token("dict:short"), None);
    }

    #[test]
    fn dictionary_contains_no_secret_prefixes() {
        for forbidden in [
            b"goat2pen1_".as_slice(),
            b"goat2devpen1_".as_slice(),
            b"Bearer ".as_slice(),
            b"sk-".as_slice(),
        ] {
            assert!(
                !CLIENT_WS_ZSTD_DICT
                    .windows(forbidden.len())
                    .any(|w| w == forbidden),
                "dictionary must never contain secret-like prefix"
            );
        }
    }

    #[test]
    fn ts_client_ws_dict_matches_rust_constants_and_bytes() {
        let ts = include_str!("../../../packages/contracts-rs/src/clientWsDict.ts");
        assert!(ts.contains(&format!(
            "export const CLIENT_WS_ZSTD_CAP = \"{CLIENT_WS_ZSTD_CAP}\""
        )));
        assert!(ts.contains(&format!(
            "export const CLIENT_WS_ZSTD_DICT_SHA256_16 = \"{CLIENT_WS_ZSTD_DICT_SHA256_16}\""
        )));
        assert!(ts.contains(&format!(
            "export const CLIENT_WS_ZSTD_DICT_CAP = \"{CLIENT_WS_ZSTD_DICT_CAP}\""
        )));
        assert!(ts.contains(&format!(
            "export const CLIENT_WS_ZSTD_DICT_BYTES = {}",
            CLIENT_WS_ZSTD_DICT.len()
        )));
        // Decode DICT_BASE64 string literals from clientWsDict.ts and verify exact byte-for-byte parity.
        let body = ts
            .split("const DICT_BASE64: string =")
            .nth(1)
            .and_then(|rest| rest.split(';').next())
            .expect("DICT_BASE64 declaration");
        let b64: String = body
            .lines()
            .filter_map(|line| {
                let t = line.trim().trim_end_matches('+').trim();
                t.strip_prefix('"')?.strip_suffix('"')
            })
            .collect();
        let decode_val = |c: u8| -> u8 {
            match c {
                b'A'..=b'Z' => c - b'A',
                b'a'..=b'z' => c - b'a' + 26,
                b'0'..=b'9' => c - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => panic!("invalid base64 byte {c}"),
            }
        };
        let bytes = b64.as_bytes();
        assert_eq!(bytes.len() % 4, 0);
        let mut decoded = Vec::with_capacity(bytes.len() * 3 / 4);
        for chunk in bytes.chunks_exact(4) {
            let v0 = decode_val(chunk[0]) as u32;
            let v1 = decode_val(chunk[1]) as u32;
            let v2 = if chunk[2] == b'=' {
                0
            } else {
                decode_val(chunk[2]) as u32
            };
            let v3 = if chunk[3] == b'=' {
                0
            } else {
                decode_val(chunk[3]) as u32
            };
            let triple = (v0 << 18) | (v1 << 12) | (v2 << 6) | v3;
            decoded.push(((triple >> 16) & 0xff) as u8);
            if chunk[2] != b'=' {
                decoded.push(((triple >> 8) & 0xff) as u8);
            }
            if chunk[3] != b'=' {
                decoded.push((triple & 0xff) as u8);
            }
        }
        assert_eq!(decoded.as_slice(), CLIENT_WS_ZSTD_DICT);
    }
}
