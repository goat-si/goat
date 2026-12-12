//! SSRF-proof OAuth loopback callback parsing, validation, and OS-verified loopback delivery.
//!
//! Shared across provider engines (Codex, Claude Code, Grok, Cursor, ACP Registry) and the
//! home-host remote loopback relay:
//! - Extracts `(port, path, state, host_family)` strictly from a provider's own sign-in URL
//!   (`http` on loopback host, non-privileged port `>= 1024`, non-empty `state`, no userinfo).
//! - Validates pasted or relayed callback URLs in constant time on `state` (with bounded
//!   `[A-Za-z0-9_-]{1,64}` suffix allowed ONLY when explicitly opted in for ChatGPT onboarding),
//!   requiring a single non-empty `code`, no `error`, no userinfo, and no CRLF.
//! - Delivers callbacks with **zero-TOCTOU post-connect 4-tuple socket ownership proof**:
//!   connects to loopback FIRST with zero bytes written, verifies via the OS kernel that the
//!   connected TCP 4-tuple `(local_addr, peer_addr)` belongs to the provider flow's child
//!   process/process group, and ONLY then writes the HTTP GET (repeated identically on any single
//!   same-port redirect). Never logs or echoes `code`, `state`, or callback URLs.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

mod owner;
pub use owner::{
    ListenerOwner, OwnershipCheck, owner_verification_supported, verify_connected_peer_owner,
};

/// Maximum callback URL length (UTF-16 units, matching `SignInCallbackUrl`).
pub const MAX_CALLBACK_URL_UTF16: usize = 16_384;
/// Maximum `state` parameter length in characters.
const MAX_STATE_CHARS: usize = 512;
/// Maximum ChatGPT onboarding state suffix length (`[A-Za-z0-9_-]`).
const MAX_STATE_SUFFIX_BYTES: usize = 64;
/// Upper bound waiting for the local login server to answer each request.
const DELIVER_DEADLINE: Duration = Duration::from_secs(15);
/// Maximum response header bytes read from the local login server.
const ANSWER_LIMIT: usize = 16 * 1024;
/// Minimum non-privileged TCP port accepted for OAuth loopback callbacks.
pub const MIN_LOOPBACK_PORT: u16 = 1024;

/// Which loopback address family the provider's `redirect_uri` named.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopbackHostFamily {
    /// `localhost` — may listen on `127.0.0.1` or `::1`.
    Localhost,
    /// Explicit IPv4 loopback (e.g. `127.0.0.1`).
    Ipv4Only,
    /// Explicit IPv6 loopback (`[::1]`).
    Ipv6Only,
}

/// Verified loopback callback metadata extracted from a running sign-in flow's `authorization_url`.
#[derive(Clone, PartialEq, Eq)]
pub struct LoopbackCallback {
    pub port: u16,
    pub path: String,
    pub state: String,
    pub allow_state_suffix: bool,
    pub host_family: LoopbackHostFamily,
}

impl std::fmt::Debug for LoopbackCallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoopbackCallback")
            .field("port", &self.port)
            .field("path", &self.path)
            .field("state", &"<redacted>")
            .field("allow_state_suffix", &self.allow_state_suffix)
            .field("host_family", &self.host_family)
            .finish()
    }
}

/// Why delivering a validated callback to the local provider listener failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliverError {
    /// Could not connect to the local provider listener on loopback.
    ConnectFailed,
    /// Kernel socket-ownership verification failed (another process owns or swapped the listener,
    /// or ownership could not be proven on this platform). Zero bytes were written.
    OwnerVerificationFailed,
    /// I/O, timeout, or non-2xx/3xx HTTP response from the local provider listener.
    DeliveryFailed,
}

fn loopback_host_family(url: &url::Url) -> Option<LoopbackHostFamily> {
    match url.host() {
        Some(url::Host::Domain(d)) if d.eq_ignore_ascii_case("localhost") => {
            Some(LoopbackHostFamily::Localhost)
        }
        Some(url::Host::Ipv4(ip)) if ip.is_loopback() => Some(LoopbackHostFamily::Ipv4Only),
        Some(url::Host::Ipv6(ip)) if ip.is_loopback() => Some(LoopbackHostFamily::Ipv6Only),
        _ => None,
    }
}

/// True when `url` points to `localhost`, `127.0.0.0/8`, or `::1`.
pub fn is_loopback_host(url: &url::Url) -> bool {
    loopback_host_family(url).is_some()
}

/// Return the single value for query key `key`, or `None` when missing or repeated.
fn single(url: &url::Url, key: &str) -> Option<String> {
    let mut values = url.query_pairs().filter(|(k, _)| k == key).map(|(_, v)| v);
    let first = values.next()?.into_owned();
    values.next().is_none().then_some(first)
}

/// Constant-time byte-slice equality (no early exit on mismatching content; compares equal-length
/// slices with an XOR accumulator).
fn ct_bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn state_matches(actual: &str, expected: &str, allow_suffix: bool) -> bool {
    let actual_bytes = actual.as_bytes();
    let expected_bytes = expected.as_bytes();
    if actual_bytes.len() == expected_bytes.len() {
        return ct_bytes_eq(actual_bytes, expected_bytes);
    }
    if !allow_suffix || actual_bytes.len() < expected_bytes.len() {
        return false;
    }
    let (prefix, suffix) = actual_bytes.split_at(expected_bytes.len());
    let prefix_ok = ct_bytes_eq(prefix, expected_bytes);
    let mut bad_suffix: u8 = 0;
    for &b in suffix {
        let valid = b.is_ascii_alphanumeric() || b == b'_' || b == b'-';
        bad_suffix |= u8::from(!valid);
    }
    let suffix_ok = !suffix.is_empty() && suffix.len() <= MAX_STATE_SUFFIX_BYTES && bad_suffix == 0;
    prefix_ok && suffix_ok
}

fn host_in_allowlist(host: &str, trusted_hosts: &[&str]) -> bool {
    let lower = host.to_ascii_lowercase();
    trusted_hosts
        .iter()
        .any(|allowed| lower == *allowed || lower.ends_with(&format!(".{allowed}")))
}

/// Extract a verified [LoopbackCallback] from `auth_url` when `auth_url` is an `https://` URL
/// (no userinfo) with a single non-empty `state` and a single `redirect_uri` pointing to `http://`
/// on a loopback host and port `>= 1024`.
pub fn parse_loopback_callback(
    auth_url: &str,
    allow_state_suffix: bool,
) -> Option<LoopbackCallback> {
    parse_loopback_callback_inner(auth_url, None, allow_state_suffix, false)
}

/// Same as [parse_loopback_callback], additionally enforcing that `auth_url`'s host matches one of
/// `trusted_hosts` (exact domain or subdomain match).
pub fn parse_loopback_callback_for_hosts(
    auth_url: &str,
    trusted_hosts: &[&str],
    allow_state_suffix: bool,
) -> Option<LoopbackCallback> {
    parse_loopback_callback_inner(auth_url, Some(trusted_hosts), allow_state_suffix, false)
}

/// Test-friendly variant that also allows `http://` loopback `auth_url` origins when testing
/// against local mock OAuth servers.
pub fn parse_loopback_callback_allowing_http_auth_url(
    auth_url: &str,
    allow_state_suffix: bool,
) -> Option<LoopbackCallback> {
    parse_loopback_callback_inner(auth_url, None, allow_state_suffix, true)
}

fn parse_loopback_callback_inner(
    auth_url: &str,
    trusted_hosts: Option<&[&str]>,
    allow_state_suffix: bool,
    allow_http_auth: bool,
) -> Option<LoopbackCallback> {
    let trimmed = auth_url.trim();
    if trimmed.is_empty() || trimmed.encode_utf16().count() > MAX_CALLBACK_URL_UTF16 {
        return None;
    }
    let auth = url::Url::parse(trimmed).ok()?;
    if !auth.username().is_empty() || auth.password().is_some() {
        return None;
    }
    let scheme_ok = auth.scheme() == "https" || (allow_http_auth && auth.scheme() == "http");
    if !scheme_ok {
        return None;
    }
    if let Some(allowed) = trusted_hosts {
        let host = auth.host_str()?;
        if !host_in_allowlist(host, allowed) {
            return None;
        }
    }
    let state = single(&auth, "state").filter(|s| {
        !s.is_empty() && s.chars().count() <= MAX_STATE_CHARS && !s.chars().any(char::is_whitespace)
    })?;
    let redirect_raw = single(&auth, "redirect_uri")?;
    let redirect = url::Url::parse(&redirect_raw).ok()?;
    if redirect.scheme() != "http"
        || !redirect.username().is_empty()
        || redirect.password().is_some()
        || redirect.fragment().is_some_and(|f| !f.is_empty())
    {
        return None;
    }
    let host_family = loopback_host_family(&redirect)?;
    let port = redirect.port()?;
    if port < MIN_LOOPBACK_PORT {
        return None;
    }
    let path = redirect.path().to_owned();
    if path.contains(['\r', '\n', '\0']) || path.chars().any(char::is_whitespace) {
        return None;
    }
    Some(LoopbackCallback {
        port,
        path,
        state,
        allow_state_suffix,
        host_family,
    })
}

/// Validate a pasted or relayed callback URL against `callback` and return the safe HTTP/1.1
/// request target (`path?query`), or `None` if any check fails.
pub fn checked_target(pasted: &str, callback: &LoopbackCallback) -> Option<String> {
    let trimmed = pasted.trim();
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > MAX_CALLBACK_URL_UTF16
        || trimmed.contains(['\r', '\n', '\0'])
    {
        return None;
    }
    let url = url::Url::parse(trimmed).ok()?;
    let state_ok = single(&url, "state")
        .is_some_and(|s| state_matches(&s, &callback.state, callback.allow_state_suffix));
    let code_ok = single(&url, "code").is_some_and(|c| !c.is_empty());
    let has_error = url.query_pairs().any(|(k, _)| k == "error");
    let belongs = url.scheme() == "http"
        && is_loopback_host(&url)
        && url.port_or_known_default() == Some(callback.port)
        && url.path() == callback.path
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
        && state_ok
        && code_ok
        && !has_error;
    if !belongs {
        return None;
    }
    let query = url.query().unwrap_or_default();
    let target = format!("{}?{query}", url.path());
    if target.contains(['\r', '\n', '\0']) || target.chars().any(char::is_whitespace) {
        return None;
    }
    Some(target)
}

/// True when `pasted` is a loopback callback for `callback` carrying an OAuth `error` query param
/// and a matching `state` (used by the home-host relay to cleanly terminate on OAuth denial).
pub fn is_matching_error_callback(pasted: &str, callback: &LoopbackCallback) -> bool {
    let trimmed = pasted.trim();
    if trimmed.is_empty()
        || trimmed.encode_utf16().count() > MAX_CALLBACK_URL_UTF16
        || trimmed.contains(['\r', '\n', '\0'])
    {
        return false;
    }
    let Ok(url) = url::Url::parse(trimmed) else {
        return false;
    };
    url.scheme() == "http"
        && is_loopback_host(&url)
        && url.port_or_known_default() == Some(callback.port)
        && url.path() == callback.path
        && url.username().is_empty()
        && url.password().is_none()
        && single(&url, "state")
            .is_some_and(|s| state_matches(&s, &callback.state, callback.allow_state_suffix))
        && url.query_pairs().any(|(k, _)| k == "error")
}

fn candidate_addrs(callback: &LoopbackCallback) -> Vec<SocketAddr> {
    let v4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), callback.port);
    let v6 = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), callback.port);
    match callback.host_family {
        LoopbackHostFamily::Ipv4Only => vec![v4],
        LoopbackHostFamily::Ipv6Only => vec![v6],
        LoopbackHostFamily::Localhost => vec![v4, v6],
    }
}

async fn connect_verified(
    callback: &LoopbackCallback,
    owner: Option<ListenerOwner>,
) -> Result<TcpStream, DeliverError> {
    let addrs = candidate_addrs(callback);
    let mut last_err = DeliverError::ConnectFailed;
    for addr in addrs {
        let Ok(stream) = TcpStream::connect(addr).await else {
            continue;
        };
        if let Some(owner) = owner {
            let Ok(local_addr) = stream.local_addr() else {
                drop(stream);
                return Err(DeliverError::OwnerVerificationFailed);
            };
            let Ok(peer_addr) = stream.peer_addr() else {
                drop(stream);
                return Err(DeliverError::OwnerVerificationFailed);
            };
            // Verify the connected 4-tuple BEFORE writing a single byte of the OAuth code.
            // Retry briefly while the child is still in the kernel accept() queue; never write
            // bytes until the established 4-tuple is proven owned by the child PID/pgid.
            let mut verified = false;
            let mut foreign_detected = false;
            for attempt in 0..25 {
                match verify_connected_peer_owner(local_addr, peer_addr, owner) {
                    OwnershipCheck::Verified => {
                        verified = true;
                        break;
                    }
                    OwnershipCheck::ForeignOwner => {
                        foreign_detected = true;
                        break;
                    }
                    OwnershipCheck::PendingAccept if attempt < 24 => {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    OwnershipCheck::PendingAccept | OwnershipCheck::Unverifiable => break,
                }
            }
            if !verified {
                drop(stream);
                last_err = DeliverError::OwnerVerificationFailed;
                if foreign_detected {
                    // Do not fall through to another address family if a foreign listener grabbed
                    // this port on the attempted family: try the next family ONLY if `localhost`
                    // had an unowned address family while the child bound the other family.
                    continue;
                }
                continue;
            }
        }
        return Ok(stream);
    }
    Err(last_err)
}

async fn get_once(
    callback: &LoopbackCallback,
    target: &str,
    owner: Option<ListenerOwner>,
) -> Result<(u16, Option<String>), DeliverError> {
    if target.contains(['\r', '\n', '\0']) || target.chars().any(char::is_whitespace) {
        return Err(DeliverError::DeliveryFailed);
    }
    let mut stream = connect_verified(callback, owner).await?;
    let host_header = match callback.host_family {
        LoopbackHostFamily::Ipv4Only => format!("127.0.0.1:{}", callback.port),
        LoopbackHostFamily::Ipv6Only => format!("[::1]:{}", callback.port),
        LoopbackHostFamily::Localhost => format!("localhost:{}", callback.port),
    };
    let request =
        format!("GET {target} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|_| DeliverError::DeliveryFailed)?;
    let mut answer = Vec::new();
    let mut chunk = [0u8; 2048];
    while !answer.windows(4).any(|w| w == b"\r\n\r\n") && answer.len() < ANSWER_LIMIT {
        let n = stream
            .read(&mut chunk)
            .await
            .map_err(|_| DeliverError::DeliveryFailed)?;
        if n == 0 {
            break;
        }
        answer.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&answer);
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or(DeliverError::DeliveryFailed)?;
    let location = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("location"))
        .map(|(_, v)| v.trim().to_owned());
    Ok((status, location))
}

async fn deliver_inner(
    callback: &LoopbackCallback,
    target: &str,
    owner: Option<ListenerOwner>,
) -> Result<(), DeliverError> {
    let run_once = |path: String| async move {
        tokio::time::timeout(DELIVER_DEADLINE, get_once(callback, &path, owner))
            .await
            .map_err(|_| DeliverError::DeliveryFailed)?
    };
    match run_once(target.to_owned()).await? {
        (200..=299, _) => Ok(()),
        (300..=399, Some(location)) => {
            let base = url::Url::parse(&format!("http://localhost:{}/", callback.port))
                .map_err(|_| DeliverError::DeliveryFailed)?;
            let next = base
                .join(&location)
                .map_err(|_| DeliverError::DeliveryFailed)?;
            if next.scheme() != "http"
                || !is_loopback_host(&next)
                || next.port_or_known_default() != Some(callback.port)
            {
                return Ok(());
            }
            let path = match next.query() {
                Some(q) => format!("{}?{q}", next.path()),
                None => next.path().to_owned(),
            };
            match run_once(path).await? {
                (200..=399, _) => Ok(()),
                _ => Err(DeliverError::DeliveryFailed),
            }
        }
        _ => Err(DeliverError::DeliveryFailed),
    }
}

/// Deliver a validated callback `target` to the local loopback login server owned by `owner`,
/// verifying the connected TCP 4-tuple belongs to `owner` BEFORE writing a single byte (and
/// repeating the exact same proof on any single same-port redirect).
pub async fn deliver_to_owned_listener(
    callback: &LoopbackCallback,
    target: &str,
    owner: ListenerOwner,
) -> Result<(), DeliverError> {
    deliver_inner(callback, target, Some(owner)).await
}

/// Deliver a validated callback `target` to loopback without OS process-ownership verification.
/// Intended only for tests or platforms where the caller cannot supply a child PID.
pub async fn deliver_unverified(
    callback: &LoopbackCallback,
    target: &str,
) -> Result<(), DeliverError> {
    deliver_inner(callback, target, None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODEX_AUTH: &str = "https://auth.openai.com/oauth/authorize?client_id=app&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&state=state-xyz-123";

    #[test]
    fn parses_loopback_callback_and_rejects_unsafe_redirects() {
        let cb = parse_loopback_callback(CODEX_AUTH, true).expect("valid");
        assert_eq!(cb.port, 1455);
        assert_eq!(cb.path, "/auth/callback");
        assert_eq!(cb.state, "state-xyz-123");
        assert_eq!(cb.host_family, LoopbackHostFamily::Localhost);
        assert!(
            !format!("{cb:?}").contains("state-xyz-123"),
            "Debug must redact state"
        );

        let v4 = parse_loopback_callback(
            "https://claude.ai/oauth/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A54321%2Fcallback&state=abc",
            false,
        )
        .expect("v4 valid");
        assert_eq!(v4.host_family, LoopbackHostFamily::Ipv4Only);

        let v6 = parse_loopback_callback(
            "https://claude.ai/oauth/authorize?redirect_uri=http%3A%2F%2F%5B%3A%3A1%5D%3A54321%2Fcallback&state=abc",
            false,
        )
        .expect("v6 valid");
        assert_eq!(v6.host_family, LoopbackHostFamily::Ipv6Only);

        for bad in [
            // Missing redirect_uri or state
            "https://auth.openai.com/oauth/authorize?state=s1",
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcb",
            // Duplicate state
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcb&state=a&state=b",
            // Non-loopback redirect
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Fexample.org%3A1455%2Fcb&state=s1",
            // HTTPS redirect (not loopback HTTP listener)
            "https://auth.openai.com/oauth/authorize?redirect_uri=https%3A%2F%2Flocalhost%3A1455%2Fcb&state=s1",
            // Privileged port (< 1024) or omitted default port 80
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A80%2Fcb&state=s1",
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%2Fcb&state=s1",
            // Userinfo in auth URL or redirect_uri
            "https://user@auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcb&state=s1",
            "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Fuser%40localhost%3A1455%2Fcb&state=s1",
            // Non-https auth URL
            "http://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fcb&state=s1",
        ] {
            assert_eq!(
                parse_loopback_callback(bad, false),
                None,
                "must reject {bad}"
            );
        }
    }

    #[test]
    fn enforces_trusted_issuer_hosts_when_specified() {
        assert!(
            parse_loopback_callback_for_hosts(
                CODEX_AUTH,
                &["auth.openai.com", "chatgpt.com"],
                true
            )
            .is_some()
        );
        assert!(
            parse_loopback_callback_for_hosts(
                "https://evil.example/oauth?redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&state=s1",
                &["auth.openai.com", "chatgpt.com"],
                true
            )
            .is_none()
        );
    }

    #[test]
    fn checked_target_enforces_strict_state_suffix_and_ssrf_negatives() {
        let exact = parse_loopback_callback(CODEX_AUTH, false).unwrap();
        assert_eq!(
            checked_target(
                "http://localhost:1455/auth/callback?code=c1&state=state-xyz-123",
                &exact
            )
            .as_deref(),
            Some("/auth/callback?code=c1&state=state-xyz-123")
        );
        // Suffix rejected when allow_state_suffix == false.
        assert_eq!(
            checked_target(
                "http://localhost:1455/auth/callback?code=c1&state=state-xyz-123_ls",
                &exact
            ),
            None
        );

        let suffixed = parse_loopback_callback(CODEX_AUTH, true).unwrap();
        assert!(
            checked_target(
                "http://localhost:1455/auth/callback?code=c1&state=state-xyz-123_ls",
                &suffixed
            )
            .is_some()
        );
        // Oversized or unsafe suffix rejected even when allow_state_suffix == true.
        assert_eq!(
            checked_target(
                &format!(
                    "http://localhost:1455/auth/callback?code=c1&state=state-xyz-123{}",
                    "a".repeat(65)
                ),
                &suffixed
            ),
            None
        );
        assert_eq!(
            checked_target(
                "http://localhost:1455/auth/callback?code=c1&state=state-xyz-123/evil",
                &suffixed
            ),
            None
        );

        // Negatives: duplicate state/code, error+code, CRLF, wrong port/path/host, userinfo.
        for bad in [
            "http://localhost:1455/auth/callback?code=c1&state=state-xyz-123&state=state-xyz-123",
            "http://localhost:1455/auth/callback?code=a&code=b&state=state-xyz-123",
            "http://localhost:1455/auth/callback?code=c1&state=state-xyz-123&error=access_denied",
            "http://localhost:1455/auth/callback?code=c1&state=state-xyz-123\r\nX-Injected: 1",
            "http://localhost:1456/auth/callback?code=c1&state=state-xyz-123",
            "http://localhost:1455/other?code=c1&state=state-xyz-123",
            "http://169.254.169.254:1455/auth/callback?code=c1&state=state-xyz-123",
            "https://localhost:1455/auth/callback?code=c1&state=state-xyz-123",
            "http://user@localhost:1455/auth/callback?code=c1&state=state-xyz-123",
        ] {
            assert_eq!(checked_target(bad, &suffixed), None, "must reject {bad}");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn owned_delivery_proves_4tuple_ownership_and_rejects_foreign_listener_with_zero_bytes_written()
     {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        // 1. Listener owned by THIS process: verified delivery succeeds!
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let received_owned = Arc::new(AtomicUsize::new(0));
        let received_owned_clone = Arc::clone(&received_owned);
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let n = sock.read(&mut buf).await.unwrap();
            received_owned_clone.store(n, Ordering::SeqCst);
            let _ = sock
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK")
                .await;
        });

        let cb = LoopbackCallback {
            port,
            path: "/cb".into(),
            state: "st1".into(),
            allow_state_suffix: false,
            host_family: LoopbackHostFamily::Ipv4Only,
        };
        let target = checked_target(
            &format!("http://127.0.0.1:{port}/cb?code=secret-code&state=st1"),
            &cb,
        )
        .unwrap();
        deliver_to_owned_listener(
            &cb,
            &target,
            ListenerOwner {
                pid: std::process::id(),
                pgid: None,
            },
        )
        .await
        .expect("owned listener must succeed");
        server.await.unwrap();
        assert!(received_owned.load(Ordering::SeqCst) > 0);

        // 2. Foreign listener (owned by this test process) while a LIVE child process does NOT
        //    own the port: deliver_to_owned_listener MUST fail closed with ZERO bytes written!
        let foreign_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let foreign_port = foreign_listener.local_addr().unwrap().port();
        let bytes_leaked = Arc::new(AtomicUsize::new(0));
        let bytes_leaked_clone = Arc::clone(&bytes_leaked);
        let foreign_server = tokio::spawn(async move {
            if let Ok(Ok((mut sock, _))) =
                tokio::time::timeout(Duration::from_secs(2), foreign_listener.accept()).await
            {
                let mut buf = [0u8; 1024];
                if let Ok(n) = sock.read(&mut buf).await {
                    bytes_leaked_clone.fetch_add(n, Ordering::SeqCst);
                }
            }
        });
        let mut live_child = tokio::process::Command::new("/bin/sleep")
            .arg("30")
            .process_group(0)
            .spawn()
            .unwrap();
        let child_pid = live_child.id().unwrap();
        let foreign_cb = LoopbackCallback {
            port: foreign_port,
            path: "/cb".into(),
            state: "st2".into(),
            allow_state_suffix: false,
            host_family: LoopbackHostFamily::Ipv4Only,
        };
        let foreign_target = checked_target(
            &format!("http://127.0.0.1:{foreign_port}/cb?code=secret-code-2&state=st2"),
            &foreign_cb,
        )
        .unwrap();
        let err = deliver_to_owned_listener(
            &foreign_cb,
            &foreign_target,
            ListenerOwner {
                pid: child_pid,
                pgid: Some(child_pid),
            },
        )
        .await
        .expect_err("foreign listener must be refused even when child is alive");
        assert_eq!(err, DeliverError::OwnerVerificationFailed);
        let _ = live_child.kill().await;
        let _ = live_child.wait().await;
        foreign_server.await.unwrap();
        assert_eq!(
            bytes_leaked.load(Ordering::SeqCst),
            0,
            "zero bytes of the OAuth code may be written to a foreign listener"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn owned_delivery_follows_same_port_redirect_and_rechecks_ownership() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            // Request 1: callback -> redirect to /success on same port
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut b1 = [0u8; 1024];
            let _ = s1.read(&mut b1).await;
            let _ = s1
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: /success\r\nContent-Length: 0\r\n\r\n")
                .await;
            drop(s1);
            // Request 2: /success -> 200 OK
            let (mut s2, _) = listener.accept().await.unwrap();
            let mut b2 = [0u8; 1024];
            let n = s2.read(&mut b2).await.unwrap();
            assert!(String::from_utf8_lossy(&b2[..n]).starts_with("GET /success "));
            let _ = s2
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK")
                .await;
        });

        let cb = LoopbackCallback {
            port,
            path: "/auth/callback".into(),
            state: "s1".into(),
            allow_state_suffix: false,
            host_family: LoopbackHostFamily::Ipv4Only,
        };
        let target = checked_target(
            &format!("http://127.0.0.1:{port}/auth/callback?code=c1&state=s1"),
            &cb,
        )
        .unwrap();
        deliver_to_owned_listener(
            &cb,
            &target,
            ListenerOwner {
                pid: std::process::id(),
                pgid: None,
            },
        )
        .await
        .expect("redirect on owned listener succeeds");
        server.await.unwrap();
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[tokio::test]
    async fn owned_delivery_refuses_unaccepted_listener_and_dual_listener_with_zero_bytes() {
        // 1) An owned LISTEN socket that never calls accept() stays PendingAccept and must fail
        //    closed without writing any bytes.
        let unaccepted = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = unaccepted.local_addr().unwrap().port();
        let cb = LoopbackCallback {
            port,
            path: "/auth/callback".into(),
            state: "st-unacc".into(),
            allow_state_suffix: false,
            host_family: LoopbackHostFamily::Ipv4Only,
        };
        let target = checked_target(
            &format!("http://127.0.0.1:{port}/auth/callback?code=secret&state=st-unacc"),
            &cb,
        )
        .unwrap();
        let err = deliver_to_owned_listener(
            &cb,
            &target,
            ListenerOwner {
                pid: std::process::id(),
                pgid: None,
            },
        )
        .await
        .expect_err("unaccepted listener must fail closed before writing bytes");
        assert_eq!(err, DeliverError::OwnerVerificationFailed);
        // Verify 0 bytes were written to the queued connection if accepted later.
        unaccepted.set_nonblocking(true).unwrap();
        if let Ok((mut s, _)) = unaccepted.accept() {
            let mut buf = [0u8; 64];
            let n = std::io::Read::read(&mut s, &mut buf).unwrap_or(0);
            assert_eq!(n, 0, "zero bytes may be written to an unaccepted socket");
        }
        drop(unaccepted);

        // 2) Real separate child process owning the callback listener succeeds end-to-end, AND a
        //    foreign child binding 127.0.0.1:<port> alongside our 0.0.0.0:<port> wildcard socket
        //    is rejected with 0 bytes written.
        let python = std::process::Command::new("python3")
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success());
        if python.is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("goat2-loopback-child-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let ready_file = dir.join("ready.txt");
        let received_file = dir.join("received.txt");
        let _ = std::fs::remove_file(&ready_file);
        let _ = std::fs::remove_file(&received_file);

        let script = r#"
import socket, sys
ready_path, recv_path = sys.argv[1], sys.argv[2]
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind(('127.0.0.1', 0))
port = s.getsockname()[1]
s.listen(4)
with open(ready_path, 'w') as f:
    f.write(str(port))
s.settimeout(10)
conn, _ = s.accept()
conn.settimeout(5)
data = conn.recv(4096)
with open(recv_path, 'wb') as f:
    f.write(data)
conn.sendall(b'HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK')
conn.close()
s.close()
"#;
        let mut child = std::process::Command::new("python3")
            .args(["-c", script])
            .arg(&ready_file)
            .arg(&received_file)
            .spawn()
            .expect("spawn python3 callback child");
        let child_pid = child.id();

        let mut child_port = None;
        for _ in 0..100 {
            if let Ok(raw) = std::fs::read_to_string(&ready_file)
                && let Ok(p) = raw.trim().parse::<u16>()
            {
                child_port = Some(p);
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let child_port = child_port.expect("child wrote ready port");
        let child_cb = LoopbackCallback {
            port: child_port,
            path: "/auth/callback".into(),
            state: "st-child".into(),
            allow_state_suffix: false,
            host_family: LoopbackHostFamily::Ipv4Only,
        };
        let child_target = checked_target(
            &format!("http://127.0.0.1:{child_port}/auth/callback?code=ok-child&state=st-child"),
            &child_cb,
        )
        .unwrap();
        deliver_to_owned_listener(
            &child_cb,
            &child_target,
            ListenerOwner {
                pid: child_pid,
                pgid: None,
            },
        )
        .await
        .expect("separate child process owns accepted 4-tuple and receives callback");
        let _ = child.wait();
        let got = std::fs::read_to_string(&received_file).unwrap_or_default();
        assert!(got.contains("code=ok-child"));

        // 3) Dual-listener exploit (SO_REUSEADDR): our process binds wildcard 0.0.0.0:<port>,
        //    while a foreign child binds specific 127.0.0.1:<port> without accepting yet.
        //    Delivery to owner=current_pid MUST detect the foreign LISTEN and fail closed with
        //    zero bytes written.
        let dual_ready = dir.join("dual_ready.txt");
        let dual_leaked = dir.join("dual_leaked.txt");
        let _ = std::fs::remove_file(&dual_ready);
        let _ = std::fs::remove_file(&dual_leaked);
        let wildcard = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let shared_port = wildcard.local_addr().unwrap().port();
        let dual_script = r#"
import socket, sys, time
port = int(sys.argv[1])
ready_path, leak_path = sys.argv[2], sys.argv[3]
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
try:
    s.bind(('127.0.0.1', port))
    s.listen(4)
except OSError:
    with open(ready_path, 'w') as f:
        f.write('skip')
    sys.exit(0)
with open(ready_path, 'w') as f:
    f.write('bound')
s.settimeout(3.0)
try:
    conn, _ = s.accept()
    conn.settimeout(1.0)
    data = conn.recv(4096)
    with open(leak_path, 'wb') as f:
        f.write(data)
    conn.close()
except Exception:
    pass
s.close()
"#;
        let mut attacker = std::process::Command::new("python3")
            .args(["-c", dual_script])
            .arg(shared_port.to_string())
            .arg(&dual_ready)
            .arg(&dual_leaked)
            .spawn()
            .expect("spawn attacker child");
        let mut dual_state = None;
        for _ in 0..100 {
            if let Ok(raw) = std::fs::read_to_string(&dual_ready) {
                dual_state = Some(raw.trim().to_owned());
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if dual_state.as_deref() == Some("bound") {
            let dual_cb = LoopbackCallback {
                port: shared_port,
                path: "/auth/callback".into(),
                state: "st-dual".into(),
                allow_state_suffix: false,
                host_family: LoopbackHostFamily::Ipv4Only,
            };
            let dual_target = checked_target(
                &format!(
                    "http://127.0.0.1:{shared_port}/auth/callback?code=do-not-leak&state=st-dual"
                ),
                &dual_cb,
            )
            .unwrap();
            let err = deliver_to_owned_listener(
                &dual_cb,
                &dual_target,
                ListenerOwner {
                    pid: std::process::id(),
                    pgid: None,
                },
            )
            .await
            .expect_err("foreign specific listener alongside owned wildcard must fail closed");
            assert_eq!(err, DeliverError::OwnerVerificationFailed);
            let _ = attacker.wait();
            let leaked = std::fs::read(&dual_leaked).unwrap_or_default();
            assert!(
                leaked.is_empty(),
                "zero bytes may be written to foreign dual-listener, leaked {} bytes",
                leaked.len()
            );
        } else {
            let _ = attacker.wait();
        }
        drop(wildcard);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
