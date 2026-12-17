//! Invite tokens and their relay rules: `pen/internal/mesh/join.go` (`Token`, `ParseToken`, `ValidRelayList`,
//! `relayScheme`, `loopback`) and `pen/internal/wire/wire.go:127-152` (`RelayOrigin`), on top of the Go `net/url`
//! port in [`super::gourl`]. Every refusal prints Go's `err.Error()` text.
//!
//! The relay rules work on bytes, as Go strings do: a host that is not UTF-8 lowercases to U+FFFD per bad byte, as Go's
//! `strings.ToLower` does. One difference stays: an [`InviteToken`] holds its relays as Rust strings, so a token Go
//! accepts with relay bytes that are not UTF-8 is refused with [`TokenError::RelayNotUtf8`] after every Go rule passed.

use super::gourl::{self, UrlError};
use crate::control::go_quote;
use crate::wire::ChannelTag;
use base64::{
    Engine as _,
    alphabet::URL_SAFE,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use thiserror::Error;
use zeroize::Zeroizing;

/// `mesh.MaxTokenRelays` (join.go:32).
pub const MAX_TOKEN_RELAYS: usize = 8;
/// `mesh.MaxTokenRelayLen` (join.go:33).
pub const MAX_TOKEN_RELAY_LEN: usize = 256;

/// Go's `base64.RawURLEncoding` as `ident.B64` decodes (pen/internal/ident/ident.go:21): no padding, and the
/// non-strict decoder accepts nonzero trailing bits. Go also skips CR and LF anywhere; [`decode_go_raw_url`] strips
/// them first.
const GO_RAW_URL: GeneralPurpose = GeneralPurpose::new(
    &URL_SAFE,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone),
);

/// Decodes like Go's non-strict `base64.RawURLEncoding.DecodeString`: CR and LF are skipped wherever they are. The
/// input is a token, so the stripped copy and the result are wiped when dropped, on success and on refusal.
pub fn decode_go_raw_url(s: &str) -> Option<Zeroizing<Vec<u8>>> {
    let cleaned: Zeroizing<Vec<u8>> =
        Zeroizing::new(s.bytes().filter(|&b| b != b'\r' && b != b'\n').collect());
    // The decoder's own bound: 3 bytes per 4 characters, rounded up.
    let mut out = Zeroizing::new(vec![0u8; cleaned.len().div_ceil(4) * 3]);
    let n = GO_RAW_URL
        .decode_slice(cleaned.as_slice(), out.as_mut_slice())
        .ok()?;
    out.truncate(n);
    Some(out)
}

/// Appends Go's `base64.RawURLEncoding.EncodeToString(b)` to `out`: 4 characters per 3 bytes, the last group cut
/// to 2 or 3 characters, no padding.
fn push_raw_url(b: &[u8], out: &mut String) {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    for group in b.chunks(3) {
        let n = (u32::from(group[0]) << 16)
            | (u32::from(group.get(1).copied().unwrap_or(0)) << 8)
            | u32::from(group.get(2).copied().unwrap_or(0));
        for i in 0..=group.len() {
            let sextet = (n >> (18 - 6 * i)) & 63;
            out.push(char::from(ALPHABET[sextet as usize])); // reason: sextet < 64
        }
    }
}

/// Why a relay URL or relay list is refused, printing Go's error text.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum RelayError {
    /// Go's `url.Parse` refuses the URL; Go returns its `*url.Error` as is.
    #[error(transparent)]
    Url(#[from] UrlError),
    /// `relay %q: scheme must be https or wss` (join.go:118).
    #[error("relay {}: scheme must be https or wss", go_quote(.0))]
    Scheme(Vec<u8>),
    /// `relay %q: plain http only for loopback hosts` (join.go:116): http or ws to a host that is not loopback.
    #[error("relay {}: plain http only for loopback hosts", go_quote(.0))]
    PlainHttp(Vec<u8>),
    /// `wire: relay URL scheme %q` with the parsed scheme (wire.go:139), from [`relay_origin`] alone.
    #[error("wire: relay URL scheme {}", go_quote(.0))]
    OriginScheme(Vec<u8>),
    /// The URL names no host (wire.go:143).
    #[error("wire: relay URL has no host")]
    NoHost,
    /// A version 2 list holds 0 or more than 8 relays (join.go:84).
    #[error("{0} relays (1 to 8)")]
    Count(usize),
    /// A version 2 relay is empty or over 256 bytes (join.go:89).
    #[error("relay URL empty or over 256 bytes")]
    Length,
    /// Two relays name one origin (join.go:100).
    #[error("duplicate relay {}", go_quote(.0))]
    Duplicate(Vec<u8>),
}

/// Go's `strings.ToLower` on valid UTF-8: ASCII lowercase, or `unicode.ToLower` (simple case mapping) per rune.
pub fn go_to_lower(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.chars().map(go_simple_lower).collect()
}

/// Go's `strings.ToLower` on any bytes: [`go_to_lower`] on the valid runes, and U+FFFD for each byte that is not
/// part of one (`strings.Map` decodes each such byte as `utf8.RuneError` of width 1 and writes the mapped rune).
pub fn go_to_lower_bytes(s: &[u8]) -> String {
    let mut out = String::with_capacity(s.len());
    for chunk in s.utf8_chunks() {
        out.push_str(&go_to_lower(chunk.valid()));
        out.extend(chunk.invalid().iter().map(|_| char::REPLACEMENT_CHARACTER));
    }
    out
}

/// Go's `unicode.ToLower`: Unicode's simple lowercase mapping. Rust's `char::to_lowercase` adds SpecialCasing, whose
/// only unconditional multi-character lowercase is U+0130, simply mapped to U+0069.
pub fn go_simple_lower(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ if c == '\u{130}' => 'i',
        _ => c,
    }
}

/// Go's `strings.EqualFold(s, "localhost")` (join.go:124). Go folds by `unicode.SimpleFold`; of the letters in
/// "localhost" only `s` has a non-ASCII fold partner, U+017F LATIN SMALL LETTER LONG S.
fn equal_fold_localhost(host: &[u8]) -> bool {
    let Ok(host) = std::str::from_utf8(host) else {
        return false;
    };
    host.chars().count() == 9
        && host
            .chars()
            .zip("localhost".bytes())
            .all(|(c, t)| c.eq_ignore_ascii_case(&char::from(t)) || (t == b's' && c == '\u{17f}'))
}

/// `mesh.loopback` (join.go:123-129): "localhost" under Unicode case folding, or `net.ParseIP` loopback.
pub fn is_loopback_host(host: &[u8]) -> bool {
    equal_fold_localhost(host) || gourl::is_loopback_ip(host)
}

/// `mesh.relayScheme` (join.go:107-121): https or wss, or http or ws to a loopback host.
pub fn relay_scheme<R: AsRef<[u8]> + ?Sized>(raw: &R) -> Result<(), RelayError> {
    let raw = raw.as_ref();
    let url = gourl::parse(raw)?;
    match url.scheme.as_slice() {
        b"https" | b"wss" => Ok(()),
        b"http" | b"ws" if is_loopback_host(url.hostname()) => Ok(()),
        b"http" | b"ws" => Err(RelayError::PlainHttp(raw.to_vec())),
        _ => Err(RelayError::Scheme(raw.to_vec())),
    }
}

/// `wire.RelayOrigin` (wire.go:127-152): `ws(s)://` plus the lowercased host, IPv6 in brackets, and the port when
/// it is not the scheme's default. The port is compared as text, so `:0443` stays.
pub fn relay_origin<R: AsRef<[u8]> + ?Sized>(raw: &R) -> Result<String, RelayError> {
    let url = gourl::parse(raw.as_ref())?;
    let (scheme, default_port) = match url.scheme.as_slice() {
        b"https" | b"wss" => ("wss://", &b"443"[..]),
        b"http" | b"ws" => ("ws://", &b"80"[..]),
        _ => return Err(RelayError::OriginScheme(url.scheme)),
    };
    let mut host = go_to_lower_bytes(url.hostname());
    if host.is_empty() {
        return Err(RelayError::NoHost);
    }
    if host.contains(':') {
        host = format!("[{host}]");
    }
    let port = url.port();
    if !port.is_empty() && port != default_port {
        host.push(':');
        // ASCII digits (gourl::valid_optional_port), so nothing is replaced.
        host.push_str(&String::from_utf8_lossy(port));
    }
    Ok(format!("{scheme}{host}"))
}

/// `mesh.ValidRelayList` (join.go:81-104): 1 to 8 URLs of 1 to 256 bytes, each passing [`relay_scheme`] and
/// [`relay_origin`], naming distinct origins.
pub fn valid_relay_list<R: AsRef<[u8]>>(relays: &[R]) -> Result<(), RelayError> {
    if relays.is_empty() || relays.len() > MAX_TOKEN_RELAYS {
        return Err(RelayError::Count(relays.len()));
    }
    let mut seen = std::collections::HashSet::new();
    for relay in relays {
        let relay = relay.as_ref();
        if relay.is_empty() || relay.len() > MAX_TOKEN_RELAY_LEN {
            return Err(RelayError::Length);
        }
        relay_scheme(relay)?;
        if !seen.insert(relay_origin(relay)?) {
            return Err(RelayError::Duplicate(relay.to_vec()));
        }
    }
    Ok(())
}

/// `state.TokenPrefix()` (pen/internal/state/names.go:92-97).
pub const fn token_prefix(channel: ChannelTag) -> &'static str {
    match channel {
        ChannelTag::Release => "goat2pen1_",
        ChannelTag::Dev => "goat2devpen1_",
    }
}

/// Why an invite token is refused, printing `mesh.ParseToken`'s error text (join.go:52-79).
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum TokenError {
    /// The trimmed text does not start with this channel's prefix (join.go:56).
    #[error("not a {0} invite token")]
    Prefix(&'static str),
    /// Bad base64url, under 98 bytes, or a version other than 1 or 2 (join.go:60).
    #[error("malformed invite token")]
    Malformed,
    /// The version 1 relay breaks the relay rules (join.go:65,68).
    #[error("invite token relay: {0}")]
    Relay(RelayError),
    /// The version 2 relay list breaks the relay rules (join.go:74).
    #[error("invite token relays: {0}")]
    Relays(RelayError),
    /// Go accepts the token, but a relay's bytes are not UTF-8 (see the module documentation). Rust only.
    #[error("invite token relay is not UTF-8")]
    RelayNotUtf8,
}

/// `mesh.Token` (join.go:23-28): what an invite hands a joiner. The secret is wiped on drop and `Debug` leaves it out.
#[derive(Clone, Eq, PartialEq)]
pub struct InviteToken {
    /// The inviter's Ed25519 key.
    pub sign_pub: [u8; 32],
    /// The inviter's X25519 key.
    pub noise_pub: [u8; 32],
    /// The invite secret.
    pub secret: Zeroizing<[u8; 32]>,
    /// Relay URLs: one makes version 1, several version 2.
    pub relays: Vec<String>,
}

impl std::fmt::Debug for InviteToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InviteToken")
            .field("sign_pub", &self.sign_pub)
            .field("noise_pub", &self.noise_pub)
            .field("secret", &"<redacted>")
            .field("relays", &self.relays)
            .finish()
    }
}

impl InviteToken {
    /// `Token.String` (join.go:38-49): prefix + base64url(version || keys || secret || relays joined by LF). Like Go
    /// it never refuses: an invalid relay list makes a token [`InviteToken::parse`] refuses. The text carries the
    /// secret, so it and the raw body are wiped when dropped.
    pub fn encode(&self, channel: ChannelTag) -> Zeroizing<String> {
        let relay_len = self.relays.iter().map(String::len).sum::<usize>() + self.relays.len();
        let mut b = Zeroizing::new(Vec::with_capacity(97 + relay_len));
        b.push(if self.relays.len() > 1 { 2 } else { 1 });
        b.extend_from_slice(&self.sign_pub);
        b.extend_from_slice(&self.noise_pub);
        b.extend_from_slice(self.secret.as_slice());
        for (i, relay) in self.relays.iter().enumerate() {
            if i > 0 {
                b.push(b'\n');
            }
            b.extend_from_slice(relay.as_bytes());
        }
        let prefix = token_prefix(channel);
        // Written straight into a buffer sized for every character, so nothing is reallocated (a reallocation would
        // leave an unwiped copy of the secret behind) and no encoder keeps a scratch copy.
        let mut out = Zeroizing::new(String::with_capacity(
            prefix.len() + b.len().div_ceil(3) * 4,
        ));
        out.push_str(prefix);
        push_raw_url(&b, &mut out);
        out
    }

    /// `mesh.ParseToken` (join.go:52-79) for `channel`: Go's `strings.TrimSpace` (Unicode White_Space at both
    /// ends), the channel prefix, non-strict base64url, then the version 1 or version 2 relay rules, with Go's error
    /// texts. The decoded body is wiped on every path.
    pub fn parse(channel: ChannelTag, s: &str) -> Result<Self, TokenError> {
        let prefix = token_prefix(channel);
        let rest = s
            .trim()
            .strip_prefix(prefix)
            .ok_or(TokenError::Prefix(prefix))?;
        let b = decode_go_raw_url(rest).ok_or(TokenError::Malformed)?;
        if b.len() < 1 + 96 + 1 || (b[0] != 1 && b[0] != 2) {
            return Err(TokenError::Malformed);
        }
        let key = |at: usize| -> [u8; 32] {
            let mut k = [0u8; 32];
            k.copy_from_slice(&b[at..at + 32]);
            k
        };
        let tail = &b[97..];
        let relays = if b[0] == 1 {
            relay_scheme(tail).map_err(TokenError::Relay)?;
            relay_origin(tail).map_err(TokenError::Relay)?;
            vec![tail]
        } else {
            let relays: Vec<&[u8]> = tail.split(|&c| c == b'\n').collect();
            valid_relay_list(&relays).map_err(TokenError::Relays)?;
            relays
        };
        let relays = relays
            .into_iter()
            .map(|r| std::str::from_utf8(r).map(str::to_owned))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| TokenError::RelayNotUtf8)?;
        let mut secret = Zeroizing::new([0u8; 32]);
        secret.copy_from_slice(&b[65..97]);
        Ok(Self {
            sign_pub: key(1),
            noise_pub: key(33),
            secret,
            relays,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal<T>(r: Result<T, impl std::fmt::Display>) -> Option<String> {
        r.err().map(|e| e.to_string())
    }

    #[test]
    fn relay_rules_follow_go() {
        assert_eq!(
            relay_origin("HTTPS://Pen.Example:443/x").unwrap(),
            "wss://pen.example"
        );
        assert_eq!(relay_origin("ws://[::1]:80").unwrap(), "ws://[::1]");
        assert_eq!(relay_origin("wss://a:0443").unwrap(), "wss://a:0443");
        assert_eq!(
            relay_origin("https://\u{130}.example").unwrap(),
            "wss://i.example"
        );
        // Go's strings.ToLower: one U+FFFD per byte that is not UTF-8.
        assert_eq!(
            relay_origin("https://A%ff%e2%82").unwrap(),
            "wss://a\u{fffd}\u{fffd}\u{fffd}"
        );
        assert_eq!(
            refusal(relay_origin("https:///x")).as_deref(),
            Some("wire: relay URL has no host")
        );
        assert_eq!(
            refusal(relay_origin("ftp://x")).as_deref(),
            Some(r#"wire: relay URL scheme "ftp""#)
        );
        assert!(relay_scheme("http://localho\u{17f}t:1").is_ok());
        assert!(relay_scheme("http://LOCALHOST").is_ok());
        assert!(relay_scheme("ws://127.1.2.3").is_ok());
        assert_eq!(
            refusal(relay_scheme("http://example.com")).as_deref(),
            Some(r#"relay "http://example.com": plain http only for loopback hosts"#)
        );
        assert_eq!(
            refusal(relay_scheme(b"ftp://\xff")).as_deref(),
            Some(r#"relay "ftp://\xff": scheme must be https or wss"#)
        );
        assert_eq!(
            refusal(valid_relay_list(&[
                "https://a.example",
                "wss://A.example:443"
            ]))
            .as_deref(),
            Some(r#"duplicate relay "wss://A.example:443""#)
        );
        assert_eq!(
            refusal(valid_relay_list::<&str>(&[])).as_deref(),
            Some("0 relays (1 to 8)")
        );
    }

    #[test]
    fn token_round_trip_trim_and_redaction() {
        let token = InviteToken {
            sign_pub: [1; 32],
            noise_pub: [2; 32],
            secret: Zeroizing::new([0xab; 32]),
            relays: vec!["https://a.example".into(), "wss://b.example".into()],
        };
        let text = token.encode(ChannelTag::Dev);
        assert!(text.starts_with("goat2devpen1_"));
        let wrapped = format!("\u{3000} {}\r\n{} \n", &text[..40], &text[40..]);
        assert_eq!(
            InviteToken::parse(ChannelTag::Dev, &wrapped),
            Ok(token.clone())
        );
        assert_eq!(
            refusal(InviteToken::parse(ChannelTag::Release, &text)).as_deref(),
            Some("not a goat2pen1_ invite token")
        );
        let shown = format!("{token:?}");
        assert!(shown.contains("<redacted>"), "{shown}");
        assert!(!shown.contains("171"), "the secret leaked: {shown}");
    }
}
