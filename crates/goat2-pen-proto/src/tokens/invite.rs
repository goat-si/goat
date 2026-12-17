//! Invite tokens and their relay rules: `pen/internal/mesh/join.go` (`Token`, `ParseToken`, `ValidRelayList`,
//! `relayScheme`, `loopback`) and `pen/internal/wire/wire.go:127-150` (`RelayOrigin`), on top of the Go `net/url`
//! port in [`super::gourl`].
//!
//! One deliberate difference: Go keeps a relay URL whose bytes are not UTF-8 (its `strings.ToLower` turns each bad
//! byte into U+FFFD and the origin still compares). Rust strings cannot hold such a URL, so every API here refuses it
//! with [`RelayError::NotUtf8`] or [`TokenError::RelayNotUtf8`]: fail closed, never a different origin.

use super::gourl::{self, UrlError};
use crate::wire::ChannelTag;
use base64::{
    Engine as _,
    alphabet::URL_SAFE,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use thiserror::Error;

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

/// Decodes like Go's non-strict `base64.RawURLEncoding.DecodeString`: CR and LF are skipped wherever they are.
pub fn decode_go_raw_url(s: &str) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = s.bytes().filter(|&b| b != b'\r' && b != b'\n').collect();
    GO_RAW_URL.decode(cleaned).ok()
}

/// Why a relay URL or relay list is refused.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum RelayError {
    /// Go's `url.Parse` refuses the URL.
    #[error("relay URL: {0}")]
    Url(#[from] UrlError),
    /// The scheme is not https, wss, http or ws (`wire: relay URL scheme %q`, `scheme must be https or wss`).
    #[error("relay URL scheme must be https or wss")]
    Scheme,
    /// http or ws to a host that is not loopback (join.go:116).
    #[error("plain http only for loopback hosts")]
    PlainHttp,
    /// The URL names no host (wire.go:142).
    #[error("wire: relay URL has no host")]
    NoHost,
    /// The host is not UTF-8 once unescaped (`%ff`): refused, where Go would compare a U+FFFD spelling.
    #[error("relay URL host is not UTF-8")]
    NotUtf8,
    /// A version 2 list holds 0 or more than 8 relays (join.go:84).
    #[error("{0} relays (1 to 8)")]
    Count(usize),
    /// A version 2 relay is empty or over 256 bytes (join.go:89).
    #[error("relay URL empty or over 256 bytes")]
    Length,
    /// Two relays name one origin (join.go:100).
    #[error("duplicate relay")]
    Duplicate,
}

/// Go's `strings.ToLower` on valid UTF-8: ASCII lowercase, or `unicode.ToLower` (simple case mapping) per rune.
pub fn go_to_lower(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    s.chars().map(go_simple_lower).collect()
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
pub fn relay_scheme(raw: &str) -> Result<(), RelayError> {
    let url = gourl::parse(raw.as_bytes())?;
    match url.scheme.as_slice() {
        b"https" | b"wss" => Ok(()),
        b"http" | b"ws" if is_loopback_host(url.hostname()) => Ok(()),
        b"http" | b"ws" => Err(RelayError::PlainHttp),
        _ => Err(RelayError::Scheme),
    }
}

/// `wire.RelayOrigin` (wire.go:127-150): `ws(s)://` plus the lowercased host, IPv6 in brackets, and the port when
/// it is not the scheme's default. The port is compared as text, so `:0443` stays.
pub fn relay_origin(raw: &str) -> Result<String, RelayError> {
    let url = gourl::parse(raw.as_bytes())?;
    let (scheme, default_port) = match url.scheme.as_slice() {
        b"https" | b"wss" => ("wss://", &b"443"[..]),
        b"http" | b"ws" => ("ws://", &b"80"[..]),
        _ => return Err(RelayError::Scheme),
    };
    let hostname = std::str::from_utf8(url.hostname()).map_err(|_| RelayError::NotUtf8)?;
    let mut host = go_to_lower(hostname);
    if host.is_empty() {
        return Err(RelayError::NoHost);
    }
    if host.contains(':') {
        host = format!("[{host}]");
    }
    let port = url.port();
    if !port.is_empty() && port != default_port {
        host.push(':');
        // The port is ASCII digits (gourl::valid_optional_port).
        host.push_str(std::str::from_utf8(port).map_err(|_| RelayError::NotUtf8)?);
    }
    Ok(format!("{scheme}{host}"))
}

/// `mesh.ValidRelayList` (join.go:81-104): 1 to 8 URLs of 1 to 256 bytes, each passing [`relay_scheme`] and
/// [`relay_origin`], naming distinct origins.
pub fn valid_relay_list<S: AsRef<str>>(relays: &[S]) -> Result<(), RelayError> {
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
            return Err(RelayError::Duplicate);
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

/// Why an invite token is refused.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum TokenError {
    /// The trimmed text does not start with this channel's prefix (join.go:55).
    #[error("not a {0} invite token")]
    Prefix(&'static str),
    /// Bad base64url, under 98 bytes, or a version other than 1 or 2 (join.go:58).
    #[error("malformed invite token")]
    Malformed,
    /// A relay's bytes are not UTF-8 (Go would go on; see the module documentation).
    #[error("invite token relay is not UTF-8")]
    RelayNotUtf8,
    /// The relay (version 1) or relay list (version 2) breaks the relay rules.
    #[error("invite token relays: {0}")]
    Relay(#[from] RelayError),
}

/// `mesh.Token` (join.go:23-28): what an invite hands a joiner.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InviteToken {
    /// The inviter's Ed25519 key.
    pub sign_pub: [u8; 32],
    /// The inviter's X25519 key.
    pub noise_pub: [u8; 32],
    /// The invite secret.
    pub secret: [u8; 32],
    /// Relay URLs: one makes version 1, several version 2.
    pub relays: Vec<String>,
}

impl InviteToken {
    /// `Token.String` (join.go:38-49): prefix + base64url(version || keys || secret || relays joined by LF). Like Go
    /// it never refuses: an invalid relay list makes a token [`InviteToken::parse`] refuses.
    pub fn encode(&self, channel: ChannelTag) -> String {
        let mut b = Vec::with_capacity(97 + self.relays.iter().map(|r| r.len() + 1).sum::<usize>());
        b.push(if self.relays.len() > 1 { 2 } else { 1 });
        b.extend_from_slice(&self.sign_pub);
        b.extend_from_slice(&self.noise_pub);
        b.extend_from_slice(&self.secret);
        b.extend_from_slice(self.relays.join("\n").as_bytes());
        format!("{}{}", token_prefix(channel), GO_RAW_URL.encode(b))
    }

    /// `mesh.ParseToken` (join.go:52-78) for `channel`: Go's `strings.TrimSpace` (Unicode White_Space at both
    /// ends), the channel prefix, non-strict base64url, then the version 1 or version 2 relay rules.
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
            let relay = std::str::from_utf8(tail).map_err(|_| TokenError::RelayNotUtf8)?;
            relay_scheme(relay)?;
            relay_origin(relay)?;
            vec![relay.to_owned()]
        } else {
            let relays = tail
                .split(|&c| c == b'\n')
                .map(|r| std::str::from_utf8(r).map(str::to_owned))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| TokenError::RelayNotUtf8)?;
            valid_relay_list(&relays)?;
            relays
        };
        Ok(Self {
            sign_pub: key(1),
            noise_pub: key(33),
            secret: key(65),
            relays,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(relay_origin("https://%ff"), Err(RelayError::NotUtf8));
        assert_eq!(relay_origin("https:///x"), Err(RelayError::NoHost));
        assert!(relay_scheme("http://localho\u{17f}t:1").is_ok());
        assert!(relay_scheme("http://LOCALHOST").is_ok());
        assert!(relay_scheme("ws://127.1.2.3").is_ok());
        assert_eq!(
            relay_scheme("http://example.com"),
            Err(RelayError::PlainHttp)
        );
        assert_eq!(relay_scheme("ftp://x"), Err(RelayError::Scheme));
        assert_eq!(
            valid_relay_list(&["https://a.example", "wss://A.example:443"]),
            Err(RelayError::Duplicate)
        );
        assert_eq!(valid_relay_list::<&str>(&[]), Err(RelayError::Count(0)));
    }

    #[test]
    fn token_round_trip_and_trim() {
        let token = InviteToken {
            sign_pub: [1; 32],
            noise_pub: [2; 32],
            secret: [3; 32],
            relays: vec!["https://a.example".into(), "wss://b.example".into()],
        };
        let text = token.encode(ChannelTag::Dev);
        assert!(text.starts_with("goat2devpen1_"));
        let wrapped = format!("\u{3000} {}\r\n{} \n", &text[..40], &text[40..]);
        assert_eq!(InviteToken::parse(ChannelTag::Dev, &wrapped), Ok(token));
        assert_eq!(
            InviteToken::parse(ChannelTag::Release, &text),
            Err(TokenError::Prefix("goat2pen1_"))
        );
    }
}
