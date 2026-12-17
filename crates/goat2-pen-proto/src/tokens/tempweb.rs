//! Temporary web sessions: `login.ValidTempWebOrigin` (pen/internal/login/qr_transcript.go:246-293) and the v2
//! identity line `tempWebIdentityLine` (pen/internal/daemon/identityline.go:80-125).

use super::gourl;
use super::service::{decode_key32, valid_id, valid_service_name};

/// `maxSafeInteger` (pen/internal/daemon/clientops.go:27): 2^53 - 1.
pub const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// `login.ValidTempWebOrigin`: printable ASCII without quotes or backslashes, at most 128 bytes, one of the two hosted
/// web origins, or (with `allow_loopback`) a canonical `http://` loopback origin: `127.0.0.1`, `localhost` or
/// `[::1]`, with an optional port 1 to 65535 without leading zeros, and nothing else Go's `url.Parse` would find.
pub fn valid_temp_web_origin(origin: &str, allow_loopback: bool) -> bool {
    if origin.is_empty() || origin.len() > 128 {
        return false;
    }
    if origin
        .bytes()
        .any(|c| c <= 0x20 || c >= 0x7f || matches!(c, b'"' | b'\\' | b'\''))
    {
        return false;
    }
    if origin == "https://app.trygoat.ai" || origin == "https://nightly.app.trygoat.ai" {
        return true;
    }
    if !allow_loopback {
        return false;
    }
    let Ok(url) = gourl::parse(origin.as_bytes()) else {
        return false;
    };
    if url.scheme != b"http"
        || url.user.is_some()
        || !url.path.is_empty()
        || !url.raw_query.is_empty()
        || !url.fragment.is_empty()
        || url.force_query
    {
        return false;
    }
    // Printable ASCII was checked above, so the host and port are ASCII.
    let (Ok(host), Ok(port)) = (
        std::str::from_utf8(url.hostname()),
        std::str::from_utf8(url.port()),
    ) else {
        return false;
    };
    if host != "127.0.0.1" && host != "localhost" && host != "::1" {
        return false;
    }
    let bracketed = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    if port.is_empty() {
        return origin == format!("http://{bracketed}");
    }
    if port.len() > 1 && port.starts_with('0') {
        return false;
    }
    match port.parse::<u64>() {
        Ok(p) if (1..=65535).contains(&p) => origin == format!("http://{bracketed}:{p}"),
        _ => false,
    }
}

/// `validTempWebID` (identityline.go:64-78): 1 to 64 of `[A-Za-z0-9_-]`.
pub fn valid_temp_web_id(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

/// The caller fields of a temporary web session's identity line.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TempWebIdentity<'a> {
    /// The session id ([`valid_temp_web_id`]).
    pub session_id: &'a str,
    /// The browser's Noise key, canonical base64url.
    pub noise_pub: &'a str,
    /// The web origin ([`valid_temp_web_origin`] with loopback allowed).
    pub origin: &'a str,
    /// Expiry, Unix milliseconds, 1 to 2^53 - 1.
    pub expires_at_ms: u64,
    /// Idle timeout in milliseconds, 1 to 2^53 - 1.
    pub idle_timeout_ms: u64,
    /// The approving phone's 26-character client id.
    pub approver_phone_id: &'a str,
}

/// `tempWebIdentityLine` (identityline.go:99-125): the `"v":2` line, fields in Go's order, or `None` for any value
/// Go refuses.
pub fn temp_web_identity_line(
    mesh: &str,
    node: &str,
    web: &TempWebIdentity<'_>,
    service: &str,
) -> Option<String> {
    if !valid_id(mesh)
        || !valid_id(node)
        || !valid_service_name(service)
        || !valid_temp_web_id(web.session_id)
        || decode_key32(web.noise_pub).is_none()
        || !valid_temp_web_origin(web.origin, true)
        || web.expires_at_ms == 0
        || web.idle_timeout_ms == 0
        || web.expires_at_ms > MAX_SAFE_INTEGER
        || web.idle_timeout_ms > MAX_SAFE_INTEGER
        || !valid_id(web.approver_phone_id)
    {
        return None;
    }
    Some(format!(
        r#"{{"v":2,"mesh":"{mesh}","self":"{node}","tempWeb":{{"sessionId":"{}","noisePub":"{}","origin":"{}","expiresAtMs":{},"idleTimeoutMs":{},"approverPhoneId":"{}"}},"stream":"{service}"}}"#,
        web.session_id,
        web.noise_pub,
        web.origin,
        web.expires_at_ms,
        web.idle_timeout_ms,
        web.approver_phone_id
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins() {
        for ok in [
            "https://app.trygoat.ai",
            "http://127.0.0.1",
            "http://localhost:5173",
            "http://[::1]:65535",
        ] {
            assert!(valid_temp_web_origin(ok, true), "{ok}");
        }
        for bad in [
            "http://127.0.0.1:0",
            "http://127.0.0.1:080",
            "http://127.0.0.1:65536",
            "http://127.0.0.1/",
            "http://127.0.0.1?",
            "http://u@127.0.0.1",
            "HTTP://127.0.0.1",
            "http://[0::1]",
            "https://app.trygoat.ai/",
        ] {
            assert!(!valid_temp_web_origin(bad, true), "{bad}");
        }
        assert!(!valid_temp_web_origin("http://127.0.0.1", false));
    }
}
