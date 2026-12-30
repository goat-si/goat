//! Connection-time HTTPS destination & transport hardening for managed bare repositories (P0-1).
//!
//! Enforces:
//! - Isolated Git config (`GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, fresh
//!   `GIT_CONFIG_COUNT` starting at 0) so inherited `url.*.insteadOf`, proxies, or protocol
//!   overrides cannot retarget the fetch.
//! - Strict protocol allowlist (`protocol.allow=never`, `protocol.https.allow=always`, all other
//!   schemes denied) and `http.followRedirects=false` so external servers cannot redirect Git to
//!   internal destinations or non-HTTPS schemes.
//! - Ephemeral loopback HTTP `CONNECT` guard (`HttpsConnectGuard`) authenticated with a per-call
//!   random token that only accepts `CONNECT <canonical_host>:<canonical_port>`, resolves DNS
//!   itself, checks every answer against the public-IP and fake-IP egress policy, and
//!   connects directly to the validated `SocketAddr` — eliminating DNS rebinding while preserving
//!   end-to-end TLS + SNI + CA verification inside `git-remote-https`.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{HttpsRepoUrl, is_public_routable_ip};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::{ManagedRepoError, null_hooks_path};
use crate::worktree::git::NON_INTERACTIVE_ENV;

const MAX_CONNECT_HEADER_BYTES: usize = 8 * 1024;
const CONNECT_HEADER_TIMEOUT: Duration = Duration::from_secs(10);
const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_CONCURRENT_TUNNELS: usize = 16;

/// Active per-call loopback HTTP `CONNECT` tunnel that enforces destination host, port, and
/// public-IP policy at connection time. Aborts its listener task on drop.
pub(super) struct HttpsConnectGuard {
    proxy_url: String,
    denial_reason: Arc<Mutex<Option<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl HttpsConnectGuard {
    pub(super) async fn start(url: &HttpsRepoUrl) -> Result<Self, ManagedRepoError> {
        let (host, port, _, _) = url.components().ok_or_else(|| {
            ManagedRepoError::InvalidInput("Invalid HTTPS repository URL.".into())
        })?;
        let port = port.unwrap_or(443);
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| {
            ManagedRepoError::Fetch(format!("Could not bind HTTPS destination guard: {e}"))
        })?;
        let local_addr = listener.local_addr().map_err(|e| {
            ManagedRepoError::Fetch(format!("Could not inspect HTTPS destination guard: {e}"))
        })?;
        let nonce = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let expected_auth = format!(
            "Basic {}",
            base64_encode(format!("goat:{nonce}").as_bytes())
        );
        let proxy_url = format!("http://goat:{nonce}@127.0.0.1:{}", local_addr.port());
        let denial_reason: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let denial_for_task = denial_reason.clone();
        let expected_host = host.to_ascii_lowercase();

        let task = tokio::spawn(async move {
            let mut handlers = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    biased;
                    Some(_) = handlers.join_next(), if !handlers.is_empty() => {}
                    accepted = listener.accept() => {
                        let Ok((mut stream, _peer)) = accepted else {
                            break;
                        };
                        while handlers.try_join_next().is_some() {}
                        if handlers.len() >= MAX_CONCURRENT_TUNNELS {
                            write_http_error(
                                &mut stream,
                                "503 Service Unavailable",
                                &[],
                                "Too many concurrent tunnels",
                            )
                            .await;
                            continue;
                        }
                        let expected_host = expected_host.clone();
                        let expected_auth = expected_auth.clone();
                        let denial = denial_for_task.clone();
                        handlers.spawn(async move {
                            let _ = handle_connect_client(
                                stream,
                                &expected_host,
                                port,
                                &expected_auth,
                                &denial,
                            )
                            .await;
                        });
                    }
                }
            }
        });

        Ok(Self {
            proxy_url,
            denial_reason,
            task,
        })
    }

    pub(super) fn proxy_url(&self) -> &str {
        &self.proxy_url
    }

    /// Returns the recorded policy denial reason (e.g., private IP resolution or host mismatch),
    /// if the guard blocked a connection attempt.
    pub(super) fn denial_reason(&self) -> Option<String> {
        self.denial_reason
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

impl Drop for HttpsConnectGuard {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn record_denial(slot: &Arc<Mutex<Option<String>>>, reason: String) {
    let mut guard = slot
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.is_none() {
        *guard = Some(reason);
    }
}

async fn write_http_error(
    stream: &mut TcpStream,
    status: &str,
    extra_headers: &[(&str, &str)],
    body: &str,
) {
    let mut headers = String::new();
    for (k, v) in extra_headers {
        headers.push_str(k);
        headers.push_str(": ");
        headers.push_str(v);
        headers.push_str("\r\n");
    }
    let response = format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

async fn handle_connect_client(
    mut client: TcpStream,
    expected_host: &str,
    expected_port: u16,
    expected_auth: &str,
    denial: &Arc<Mutex<Option<String>>>,
) -> std::io::Result<()> {
    let mut buf = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    let header_end = tokio::time::timeout(CONNECT_HEADER_TIMEOUT, async {
        loop {
            let n = client.read(&mut chunk).await?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "EOF before proxy headers",
                ));
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = find_header_end(&buf) {
                return Ok(pos);
            }
            if buf.len() > MAX_CONNECT_HEADER_BYTES {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Proxy request header too large",
                ));
            }
        }
    })
    .await;

    let Ok(Ok(header_end)) = header_end else {
        write_http_error(&mut client, "400 Bad Request", &[], "Invalid proxy request").await;
        return Ok(());
    };
    let Ok(header_text) = std::str::from_utf8(&buf[..header_end]) else {
        write_http_error(
            &mut client,
            "400 Bad Request",
            &[],
            "Non-UTF-8 proxy request",
        )
        .await;
        return Ok(());
    };
    let mut lines = header_text.split("\r\n");
    let Some(request_line) = lines.next() else {
        write_http_error(&mut client, "400 Bad Request", &[], "Missing request line").await;
        return Ok(());
    };
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let authority = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("");
    if method != "CONNECT" || !version.starts_with("HTTP/1.") || parts.next().is_some() {
        record_denial(
            denial,
            "Refused non-CONNECT network request from managed repository fetch.".into(),
        );
        write_http_error(
            &mut client,
            "403 Forbidden",
            &[],
            "Only CONNECT is permitted",
        )
        .await;
        return Ok(());
    }

    let mut authed = false;
    for line in lines {
        if let Some((name, val)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("proxy-authorization")
            && constant_time_eq(val.trim().as_bytes(), expected_auth.as_bytes())
        {
            authed = true;
        }
    }
    if !authed {
        // RFC 9110 §11.7.1 (P0-1): Git/libcurl sends an initial unauthenticated CONNECT and
        // retries with credentials only when 407 carries a `Proxy-Authenticate: Basic` challenge.
        write_http_error(
            &mut client,
            "407 Proxy Authentication Required",
            &[("Proxy-Authenticate", "Basic realm=\"goat\"")],
            "Proxy auth required",
        )
        .await;
        return Ok(());
    }

    let Some((req_host, req_port)) = parse_connect_authority(authority) else {
        record_denial(
            denial,
            "Refused malformed CONNECT destination during managed repository fetch.".into(),
        );
        write_http_error(
            &mut client,
            "403 Forbidden",
            &[],
            "Invalid CONNECT authority",
        )
        .await;
        return Ok(());
    };
    if !req_host.eq_ignore_ascii_case(expected_host) || req_port != expected_port {
        record_denial(
            denial,
            format!(
                "Refused connection to unexpected destination {req_host}:{req_port} (expected {expected_host}:{expected_port})."
            ),
        );
        write_http_error(
            &mut client,
            "403 Forbidden",
            &[],
            "Destination host mismatch",
        )
        .await;
        return Ok(());
    }

    let addrs = match resolve_and_validate_public_addrs(expected_host, expected_port).await {
        Ok(addrs) => addrs,
        Err(reason) => {
            record_denial(denial, reason);
            write_http_error(&mut client, "403 Forbidden", &[], "Destination IP blocked").await;
            return Ok(());
        }
    };

    let mut upstream = None;
    for addr in addrs {
        if let Ok(Ok(conn)) =
            tokio::time::timeout(UPSTREAM_CONNECT_TIMEOUT, TcpStream::connect(addr)).await
        {
            upstream = Some(conn);
            break;
        }
    }
    let Some(mut upstream) = upstream else {
        write_http_error(
            &mut client,
            "502 Bad Gateway",
            &[],
            "Upstream connect failed",
        )
        .await;
        return Ok(());
    };

    client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await?;
    let trailing = &buf[header_end + 4..];
    if !trailing.is_empty() {
        upstream.write_all(trailing).await?;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn parse_connect_authority(authority: &str) -> Option<(&str, u16)> {
    // IPv6 literals are already rejected by HttpsRepoUrl; expect `host:port`.
    let (host, port_str) = authority.rsplit_once(':')?;
    if host.is_empty() || host.contains(':') || host.contains('/') {
        return None;
    }
    let port = port_str.parse::<u16>().ok()?;
    (port != 0).then_some((host, port))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn is_fake_ip(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if matches!(v4.octets(), [198, 18 | 19, _, _]))
}

fn has_fake_ip_nameserver(config: &str) -> bool {
    config.lines().any(|line| {
        let entry = line.split(['#', ';']).next().unwrap_or_default();
        let mut fields = entry.split_ascii_whitespace();
        fields.next() == Some("nameserver")
            && fields
                .next()
                .and_then(|ip| ip.parse().ok())
                .is_some_and(is_fake_ip)
            && fields.next().is_none()
    })
}

pub(super) async fn resolve_and_validate_public_addrs(
    host: &str,
    port: u16,
) -> Result<Vec<SocketAddr>, String> {
    let addrs = lookup_host_addrs(host, port).await?;
    let opt_in = std::env::var("GOAT2_ALLOW_FAKE_IP_EGRESS").ok();
    let resolv_conf = if cfg!(unix) && addrs.iter().any(|addr| is_fake_ip(addr.ip())) {
        tokio::fs::read_to_string("/etc/resolv.conf")
            .await
            .unwrap_or_default()
    } else {
        String::new()
    };
    validate_resolved_addrs(host, &addrs, opt_in.as_deref(), &resolv_conf)?;
    Ok(addrs)
}

pub(super) fn validate_resolved_addrs(
    host: &str,
    addrs: &[SocketAddr],
    opt_in: Option<&str>,
    resolv_conf: &str,
) -> Result<(), String> {
    if addrs.is_empty() {
        return Err(format!("Could not resolve repository host {host}."));
    }
    let allow_fake_ip = host.parse::<IpAddr>().is_err()
        && (matches!(opt_in, Some("1" | "true")) || has_fake_ip_nameserver(resolv_conf));
    for addr in addrs {
        if !(is_public_routable_ip(addr.ip()) || allow_fake_ip && is_fake_ip(addr.ip())) {
            return Err(format!(
                "Refused managed repository fetch to {host}: resolved to non-public address {}.",
                addr.ip()
            ));
        }
    }
    Ok(())
}

async fn lookup_host_addrs(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(ips) = super::test_hooks::DNS_OVERRIDES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&host.to_ascii_lowercase())
        .cloned()
    {
        return Ok(ips
            .into_iter()
            .map(|ip| SocketAddr::new(ip, port))
            .collect());
    }
    tokio::net::lookup_host((host, port))
        .await
        .map(|iter| iter.collect())
        .map_err(|e| format!("DNS lookup failed for {host}: {e}"))
}

/// Builds the completely isolated Git environment for managed-repository network operations.
///
/// Resets `GIT_CONFIG_COUNT` from 0 (containing only baseline server hardening plus our strict
/// transport rules) and sets `GIT_CONFIG_NOSYSTEM=1` + `GIT_CONFIG_GLOBAL=/dev/null` so inherited
/// global/system/environment `url.*.insteadOf` rewrites, redirects, proxies, or protocol overrides
/// cannot influence the network call. Proxy credentials stay in env only (never argv/command text).
pub(super) fn hardened_network_env(
    guard: Option<&HttpsConnectGuard>,
    allow_file_for_test: bool,
) -> Vec<(String, String)> {
    let null_path = null_hooks_path();
    let file_policy = if cfg!(any(test, feature = "test-support")) && allow_file_for_test {
        "always"
    } else {
        "never"
    };

    let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .into_iter()
        .chain([
            ("LANGUAGE", "C"),
            ("LC_ALL", "C"),
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_CONFIG_GLOBAL", null_path),
            ("HTTP_PROXY", ""),
            ("HTTPS_PROXY", ""),
            ("ALL_PROXY", ""),
            ("NO_PROXY", ""),
            ("http_proxy", ""),
            ("https_proxy", ""),
            ("all_proxy", ""),
            ("no_proxy", ""),
        ])
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();

    let mut configs: Vec<(&str, String)> = vec![
        ("safe.bareRepository", "explicit".into()),
        ("maintenance.auto", "false".into()),
        ("gc.auto", "0".into()),
        ("core.hooksPath", null_path.into()),
        ("protocol.allow", "never".into()),
        ("protocol.https.allow", "always".into()),
        ("protocol.http.allow", "never".into()),
        ("protocol.file.allow", file_policy.into()),
        ("protocol.ssh.allow", "never".into()),
        ("protocol.git.allow", "never".into()),
        ("protocol.ext.allow", "never".into()),
        ("protocol.fd.allow", "never".into()),
        ("http.followRedirects", "false".into()),
    ];
    if let Some(guard) = guard {
        configs.push(("http.proxy", guard.proxy_url().to_owned()));
    } else {
        configs.push(("http.proxy", String::new()));
    }

    env.push(("GIT_CONFIG_COUNT".into(), configs.len().to_string()));
    for (idx, (key, value)) in configs.into_iter().enumerate() {
        env.push((format!("GIT_CONFIG_KEY_{idx}"), key.to_owned()));
        env.push((format!("GIT_CONFIG_VALUE_{idx}"), value));
    }
    env
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use goat2_contracts::HttpsRepoUrl;

    use super::validate_resolved_addrs as validate;

    #[test]
    fn fake_ip_egress_requires_a_domain_and_local_configuration() {
        let host = "repo.example.test";
        let fake = "198.18.128.4:443".parse().unwrap();
        let public = "140.82.114.4:443".parse().unwrap();
        let resolver = "nameserver 1.1.1.1\nnameserver\t198.18.0.53 # proxy";
        for config in [
            "",
            "nameserver 1.1.1.1",
            "# nameserver 198.18.0.53",
            "search 198.18.0.53",
            "nameserver 198.18.0.53.invalid",
            "nameserver 198.17.255.255",
            "nameserver 198.20.0.0",
        ] {
            assert!(validate(host, &[fake], None, config).is_err(), "{config}");
        }
        assert!(validate(host, &[fake], Some("TRUE"), "").is_err());
        assert!(validate(host, &[public], None, "").is_ok());
        assert!(validate(host, &[fake], Some("1"), "").is_ok());
        assert!(validate(host, &[fake], Some("true"), "").is_ok());
        assert!(validate(host, &[fake], None, resolver).is_ok());
        assert!(validate(host, &[public, fake], Some("0"), resolver).is_ok());
        let upper = "198.19.255.255:443".parse().unwrap();
        assert!(validate(host, &[upper], None, "nameserver 198.19.0.1").is_ok());
        assert!(HttpsRepoUrl::parse("https://198.18.128.4/org/repo").is_none());
        assert!(validate("198.18.128.4", &[fake], Some("1"), resolver).is_err());
        assert!(validate(host, &[], None, resolver).is_err());
        for ip in [
            "127.0.0.1",
            "169.254.169.254",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "100.64.0.1",
            "fd00::1",
            "fe80::1",
            "::ffff:198.18.128.4",
        ] {
            let blocked = std::net::SocketAddr::new(ip.parse().unwrap(), 443);
            let mixed = [fake, blocked];
            assert!(validate(host, &mixed, None, resolver).is_err(), "{ip}");
            assert!(validate(host, &mixed, Some("1"), "").is_err(), "{ip}");
        }
    }
}
