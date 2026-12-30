//! Authenticator (TOTP) setup keys and codes.
//!
//! Port of GOAT v1 `apps/server/src/secrets/Authenticator.ts` @ 916b5ccc1b2 (all 96 lines): a
//! base32 key or an `otpauth://totp/...` URI becomes a setup (SHA1 / SHA256 / SHA512, 6 or 8
//! digits, a 15-120 second period); [generate_code] is RFC 6238. The seed stays in the host: only
//! a generated code is ever filled (PRD `secrets.md` row 5).

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};

/// v1 `AuthenticatorSetup`. Its JSON is v1's (`{"secret","algorithm","digits","period"}`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthenticatorSetup {
    pub secret: String,
    pub algorithm: Algorithm,
    pub digits: Digits,
    pub period: u64,
}

impl std::fmt::Debug for AuthenticatorSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("AuthenticatorSetup(<redacted>)")
    }
}

impl Drop for AuthenticatorSetup {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.secret);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Algorithm {
    #[serde(rename = "SHA1")]
    Sha1,
    #[serde(rename = "SHA256")]
    Sha256,
    #[serde(rename = "SHA512")]
    Sha512,
}

/// 6 or 8 digits, a JSON number as in v1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum Digits {
    Six,
    Eight,
}

impl TryFrom<u8> for Digits {
    type Error = String;
    fn try_from(value: u8) -> Result<Self, String> {
        match value {
            6 => Ok(Self::Six),
            8 => Ok(Self::Eight),
            _ => Err("digits must be 6 or 8".into()),
        }
    }
}

impl From<Digits> for u8 {
    fn from(value: Digits) -> u8 {
        match value {
            Digits::Six => 6,
            Digits::Eight => 8,
        }
    }
}

const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// v1 `decodeBase32` (:13-33).
fn decode_base32(value: &str) -> Option<Vec<u8>> {
    let normalized = value.replace(' ', "").to_uppercase();
    // /^[A-Z2-7]+={0,6}$/
    let raw = normalized.trim_end_matches('=');
    let padding = normalized.len() - raw.len();
    if raw.is_empty()
        || padding > 6
        || !raw
            .bytes()
            .all(|b| b.is_ascii_uppercase() || (b'2'..=b'7').contains(&b))
    {
        return None;
    }
    if ![0, 2, 4, 5, 7].contains(&(raw.len() % 8)) {
        return None;
    }
    if padding > 0 && !normalized.len().is_multiple_of(8) {
        return None;
    }
    let mut bits = 0u32;
    let mut accumulator = 0u32;
    let mut bytes = Vec::with_capacity(raw.len() * 5 / 8);
    for character in raw.bytes() {
        let index = ALPHABET.iter().position(|&a| a == character)? as u32;
        accumulator = (accumulator << 5) | index;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push(((accumulator >> bits) & 255) as u8);
            accumulator &= (1 << bits) - 1;
        }
    }
    (accumulator == 0 && !bytes.is_empty()).then_some(bytes)
}

/// ECMAScript `String.prototype.trim` whitespace (WhiteSpace and LineTerminator).
fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// v1 `parseSetupKey` (:35-85). `None` for anything v1 refuses.
pub fn parse_setup_key(value: &str) -> Option<AuthenticatorSetup> {
    let input = value.trim_matches(is_js_space);
    let mut secret = input.to_owned();
    let mut algorithm = Algorithm::Sha1;
    let mut digits = Digits::Six;
    let mut period = 30u64;
    // `get` never splits a character: a key like "1234567é" is simply not a URI.
    if input
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("otpauth:"))
    {
        let uri = url::Url::parse(input).ok()?;
        if uri.scheme() != "otpauth"
            || uri.host_str() != Some("totp")
            || uri.path().len() < 2
            || uri.fragment().is_some_and(|f| !f.is_empty())
            || !uri.username().is_empty()
            || uri.password().is_some_and(|p| !p.is_empty())
            || uri.port().is_some()
        {
            return None;
        }
        let first = |key: &str| {
            let mut values = uri.query_pairs().filter(|(k, _)| k == key).map(|(_, v)| v);
            let value = values.next();
            (values.next().is_none(), value.map(|v| v.into_owned()))
        };
        let (secret_once, secret_value) = first("secret");
        let (algorithm_once, algorithm_value) = first("algorithm");
        let (digits_once, digits_value) = first("digits");
        let (period_once, period_value) = first("period");
        if !(secret_once && algorithm_once && digits_once && period_once) {
            return None;
        }
        secret = secret_value.unwrap_or_default();
        algorithm = match algorithm_value
            .unwrap_or_else(|| "SHA1".into())
            .to_uppercase()
            .as_str()
        {
            "SHA1" => Algorithm::Sha1,
            "SHA256" => Algorithm::Sha256,
            "SHA512" => Algorithm::Sha512,
            _ => return None,
        };
        digits = match digits_value.as_deref().unwrap_or("6") {
            "6" => Digits::Six,
            "8" => Digits::Eight,
            _ => return None,
        };
        let requested = period_value.unwrap_or_else(|| "30".into());
        if requested.is_empty() || !requested.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        // Longer digit strings than u64 holds are far above 120 anyway.
        period = requested.parse().unwrap_or(u64::MAX);
        if !(15..=120).contains(&period) {
            return None;
        }
    }
    decode_base32(&secret)?;
    Some(AuthenticatorSetup {
        secret: secret.replace(' ', "").trim_end_matches('=').to_uppercase(),
        algorithm,
        digits,
        period,
    })
}

fn hmac_digest<M: Mac + hmac::digest::KeyInit>(key: &[u8], message: &[u8]) -> Vec<u8> {
    let mut mac = <M as hmac::digest::KeyInit>::new_from_slice(key).expect("HMAC takes any key");
    mac.update(message);
    mac.finalize().into_bytes().to_vec()
}

/// v1 `generateCode` (:87-96): RFC 6238 for `now_millis`. `None` when the stored key does not
/// decode (v1 throws).
pub fn generate_code(setup: &AuthenticatorSetup, now_millis: u64) -> Option<String> {
    let key = decode_base32(&setup.secret)?;
    let counter = (now_millis / 1000 / setup.period.max(1)).to_be_bytes();
    let digest = match setup.algorithm {
        Algorithm::Sha1 => hmac_digest::<Hmac<sha1::Sha1>>(&key, &counter),
        Algorithm::Sha256 => hmac_digest::<Hmac<sha2::Sha256>>(&key, &counter),
        Algorithm::Sha512 => hmac_digest::<Hmac<sha2::Sha512>>(&key, &counter),
    };
    let offset = (digest[digest.len() - 1] & 15) as usize;
    let word = u32::from_be_bytes(digest[offset..offset + 4].try_into().ok()?) & 0x7fff_ffff;
    let digits = u8::from(setup.digits) as u32;
    let code = word % 10u32.pow(digits);
    Some(format!("{code:0width$}", width = digits as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    // v1 Authenticator.test.ts @ 916b5ccc1b2.
    #[test]
    fn accepts_base32_and_totp_uris_with_parameters() {
        let setup = parse_setup_key("  jbsw y3dp  ").unwrap();
        assert_eq!(setup.secret, "JBSWY3DP");
        assert_eq!(
            (setup.algorithm, setup.digits, setup.period),
            (Algorithm::Sha1, Digits::Six, 30)
        );
        let setup = parse_setup_key(
            "otpauth://totp/example?secret=JBSWY3DP&algorithm=SHA512&digits=8&period=60",
        )
        .unwrap();
        assert_eq!(setup.secret, "JBSWY3DP");
        assert_eq!(
            (setup.algorithm, setup.digits, setup.period),
            (Algorithm::Sha512, Digits::Eight, 60)
        );
        assert_eq!(
            serde_json::to_string(&setup).unwrap(),
            r#"{"secret":"JBSWY3DP","algorithm":"SHA512","digits":8,"period":60}"#
        );
    }

    #[test]
    fn rejects_invalid_base32_hotp_and_invalid_uri_parameters() {
        for value in [
            "",
            "ABC1",
            "A",
            "otpauth://hotp/x?secret=JBSWY3DP",
            "otpauth://totp/x?secret=ABC1",
            "otpauth://totp/x?secret=JBSWY3DP&algorithm=MD5",
            "otpauth://totp/x?secret=JBSWY3DP&digits=7",
            "otpauth://totp/x?secret=JBSWY3DP&period=14",
            "otpauth://totp/x?secret=JBSWY3DP&period=121",
            "otpauth://totp/x?secret=JBSWY3DP&secret=JBSWY3DP",
        ] {
            assert!(parse_setup_key(value).is_none(), "{value}");
        }
    }

    #[test]
    fn matches_the_rfc_6238_appendix_b_vectors_and_a_six_digit_code() {
        let vectors: [(&str, Algorithm, [&str; 6]); 3] = [
            (
                "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ",
                Algorithm::Sha1,
                [
                    "94287082", "07081804", "14050471", "89005924", "69279037", "65353130",
                ],
            ),
            (
                "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZA",
                Algorithm::Sha256,
                [
                    "46119246", "68084774", "67062674", "91819424", "90698825", "77737706",
                ],
            ),
            (
                "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQGEZDGNA",
                Algorithm::Sha512,
                [
                    "90693936", "25091201", "99943326", "93441116", "38618901", "47863826",
                ],
            ),
        ];
        let times = [
            59u64,
            1111111109,
            1111111111,
            1234567890,
            2000000000,
            20000000000,
        ];
        for (secret, algorithm, expected) in vectors {
            for (index, seconds) in times.iter().enumerate() {
                let setup = AuthenticatorSetup {
                    secret: secret.into(),
                    algorithm,
                    digits: Digits::Eight,
                    period: 30,
                };
                assert_eq!(
                    generate_code(&setup, seconds * 1000).as_deref(),
                    Some(expected[index])
                );
            }
        }
        let setup = AuthenticatorSetup {
            secret: vectors[0].0.into(),
            algorithm: Algorithm::Sha1,
            digits: Digits::Six,
            period: 30,
        };
        assert_eq!(generate_code(&setup, 59000).as_deref(), Some("287082"));
    }

    #[test]
    fn debug_never_prints_the_seed() {
        let setup = parse_setup_key("JBSWY3DP").unwrap();
        assert!(!format!("{setup:?}").contains("JBSWY3DP"));
    }
    // Review r1: a key whose eighth byte falls inside a character is not a URI, and never panics.
    #[test]
    fn a_unicode_key_never_splits_a_character() {
        assert!(parse_setup_key("1234567é").is_none());
        assert!(parse_setup_key("otpauth\u{e9}://totp/x?secret=JBSWY3DP").is_none());
        assert!(parse_setup_key("ébswy3dp").is_none());
    }
}
