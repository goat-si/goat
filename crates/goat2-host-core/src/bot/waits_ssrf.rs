//! URL validation and DNS pinning for bot waits.
// used by bot::waits (next slice)
#![allow(dead_code)]
use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};
use url::{Host, Url};

pub(crate) const URL_MAX_REDIRECTS: usize = 3;
pub(crate) const URL_BODY_CAP: usize = 256 * 1024;
pub(crate) const URL_TIMEOUT: Duration = Duration::from_secs(10);
#[derive(Clone, Copy)]
pub(crate) enum SsrfPolicy {
    Strict,
    #[cfg(test)]
    AllowLoopbackForTests,
}
#[derive(Debug)]
pub(crate) struct SsrfBlock(&'static str);
impl fmt::Display for SsrfBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
#[derive(Debug)]
pub(crate) enum FetchOutcome {
    Ok {
        status: u16,
        body: String,
        truncated: bool,
    },
    Http {
        status: u16,
        retry_after: Option<Duration>,
    },
    Blocked {
        reason: String,
    },
    Network {
        error: String,
    },
}
fn prefix4(ip: u32, base: u32, bits: u32) -> bool {
    (ip >> (32 - bits)) == (base >> (32 - bits))
}
fn prefix6(ip: u128, base: u128, bits: u32) -> bool {
    (ip >> (128 - bits)) == (base >> (128 - bits))
}
pub(crate) fn ip_blocked(ip: IpAddr, policy: SsrfPolicy) -> bool {
    let _ = policy;
    match ip {
        IpAddr::V4(ip) => {
            let n = u32::from(ip);
            #[cfg(test)]
            if matches!(policy, SsrfPolicy::AllowLoopbackForTests) && prefix4(n, 0x7f000000, 8) {
                return false;
            }
            [
                (0x00000000, 8),
                (0x0a000000, 8),
                (0x64400000, 10),
                (0x7f000000, 8),
                (0xa9fe0000, 16),
                (0xac100000, 12),
                (0xc0000000, 24),
                (0xc0000200, 24),
                (0xc0a80000, 16),
                (0xc6120000, 15),
                (0xc6336400, 24),
                (0xcb007100, 24),
                (0xe0000000, 4),
                (0xf0000000, 4),
            ]
            .into_iter()
            .any(|(base, bits)| prefix4(n, base, bits))
        }
        IpAddr::V6(ip) => {
            let n = u128::from(ip);
            if (n >> 32 == 0 && n > 1)
                || (n >> 32 == 0xffff)
                || (n >> 32 == (u128::from(0x0064ff9bu32) << 64))
            {
                return ip_blocked(IpAddr::V4(Ipv4Addr::from(n as u32)), policy);
            }
            #[cfg(test)]
            if matches!(policy, SsrfPolicy::AllowLoopbackForTests) && n == 1 {
                return false;
            }
            n <= 1
                || [
                    (0xfc00u128 << 112, 7),
                    (0xfe80u128 << 112, 10),
                    (0xff00u128 << 112, 8),
                    (0x20010db8u128 << 96, 32),
                ]
                .into_iter()
                .any(|(base, bits)| prefix6(n, base, bits))
        }
    }
}
pub(crate) fn parse_target(raw: &str, policy: SsrfPolicy) -> Result<Url, SsrfBlock> {
    let url = Url::parse(raw).map_err(|_| SsrfBlock("invalid URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(SsrfBlock("unsupported scheme"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(SsrfBlock("credentials in URL"));
    }
    match url.host().ok_or(SsrfBlock("missing host"))? {
        Host::Domain(name) => {
            let name = name.trim_end_matches('.').to_ascii_lowercase();
            if name.is_empty()
                || name == "localhost"
                || [".localhost", ".local", ".internal"]
                    .iter()
                    .any(|suffix| name.ends_with(suffix))
            {
                return Err(SsrfBlock("blocked host name"));
            }
        }
        Host::Ipv4(ip) if ip_blocked(ip.into(), policy) => {
            return Err(SsrfBlock("blocked address"));
        }
        Host::Ipv6(ip) if ip_blocked(ip.into(), policy) => {
            return Err(SsrfBlock("blocked address"));
        }
        _ => {}
    }
    Ok(url)
}
#[derive(Debug)]
pub(crate) enum ResolveFailure {
    Blocked(SsrfBlock),
    Network(&'static str),
}

pub(crate) async fn resolve_checked(
    url: &Url,
    policy: SsrfPolicy,
) -> Result<Vec<SocketAddr>, ResolveFailure> {
    let port = url
        .port_or_known_default()
        .ok_or(ResolveFailure::Blocked(SsrfBlock("missing port")))?;
    let addrs: Vec<_> = match url
        .host()
        .ok_or(ResolveFailure::Blocked(SsrfBlock("missing host")))?
    {
        Host::Ipv4(ip) => vec![SocketAddr::new(ip.into(), port)],
        Host::Ipv6(ip) => vec![SocketAddr::new(ip.into(), port)],
        Host::Domain(host) => {
            tokio::time::timeout(URL_TIMEOUT, tokio::net::lookup_host((host, port)))
                .await
                .map_err(|_| ResolveFailure::Network("DNS lookup timed out"))?
                .map_err(|_| ResolveFailure::Network("DNS lookup failed"))?
                .collect()
        }
    };
    if addrs.is_empty() {
        return Err(ResolveFailure::Network("DNS returned no addresses"));
    }
    if addrs.iter().any(|addr| ip_blocked(addr.ip(), policy)) {
        return Err(ResolveFailure::Blocked(SsrfBlock("blocked address")));
    }
    Ok(addrs)
}
pub(crate) async fn fetch(raw: &str, policy: SsrfPolicy) -> FetchOutcome {
    let mut current = raw.to_owned();
    for redirects in 0..=URL_MAX_REDIRECTS {
        let url = match parse_target(&current, policy) {
            Ok(url) => url,
            Err(e) => {
                return FetchOutcome::Blocked {
                    reason: e.to_string(),
                };
            }
        };
        let addrs = match resolve_checked(&url, policy).await {
            Ok(a) => a,
            Err(ResolveFailure::Blocked(e)) => {
                return FetchOutcome::Blocked {
                    reason: e.to_string(),
                };
            }
            Err(ResolveFailure::Network(error)) => {
                return FetchOutcome::Network {
                    error: error.into(),
                };
            }
        };
        let host = match url.host() {
            Some(Host::Domain(h)) => h.to_owned(),
            Some(Host::Ipv4(h)) => h.to_string(),
            Some(Host::Ipv6(h)) => h.to_string(),
            None => {
                return FetchOutcome::Blocked {
                    reason: "missing host".into(),
                };
            }
        };
        let client = match reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(URL_TIMEOUT)
            .resolve_to_addrs(&host, &addrs)
            .build()
        {
            Ok(c) => c,
            Err(_) => {
                return FetchOutcome::Network {
                    error: "client construction failed".into(),
                };
            }
        };
        let mut response = match client.get(url.clone()).send().await {
            Ok(r) => r,
            Err(_) => {
                return FetchOutcome::Network {
                    error: "request failed".into(),
                };
            }
        };
        let status = response.status();
        if status.is_redirection()
            && let Some(location) = response.headers().get(reqwest::header::LOCATION)
        {
            if redirects == URL_MAX_REDIRECTS {
                return FetchOutcome::Network {
                    error: "too many redirects".into(),
                };
            }
            current = match location.to_str().ok().and_then(|s| url.join(s).ok()) {
                Some(u) => u.to_string(),
                None => {
                    return FetchOutcome::Network {
                        error: "invalid redirect".into(),
                    };
                }
            };
            continue;
        }
        if status.is_success() {
            let mut bytes = Vec::new();
            let mut truncated = false;
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) => {
                        let remaining = URL_BODY_CAP - bytes.len();
                        if chunk.len() > remaining {
                            bytes.extend_from_slice(&chunk[..remaining]);
                            truncated = true;
                            break;
                        }
                        bytes.extend_from_slice(&chunk);
                    }
                    Ok(None) => break,
                    Err(_) => {
                        return FetchOutcome::Network {
                            error: "response read failed".into(),
                        };
                    }
                }
            }
            let body = String::from_utf8_lossy(&bytes).into_owned();
            // Lossy conversion can expand invalid bytes; cap the resulting UTF-8 string too.
            let mut end = body.len().min(URL_BODY_CAP);
            while !body.is_char_boundary(end) {
                end -= 1;
            }
            let truncated = truncated || end < body.len();
            return FetchOutcome::Ok {
                status: status.as_u16(),
                body: body[..end].to_owned(),
                truncated,
            };
        }
        if status.is_client_error() || status.is_server_error() {
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok())
                .map(Duration::from_secs);
            return FetchOutcome::Http {
                status: status.as_u16(),
                retry_after,
            };
        }
        return FetchOutcome::Network {
            error: "unexpected HTTP status".into(),
        };
    }
    FetchOutcome::Network {
        error: "too many redirects".into(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dns_failure_is_network_not_blocked() {
        let result = fetch("http://does-not-exist.invalid/", SsrfPolicy::Strict).await;
        assert!(matches!(result, FetchOutcome::Network { .. }), "{result:?}");
    }
    #[test]
    fn targets_and_addresses() {
        for host in [
            "127.0.0.1",
            "10.1.2.3",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "[::1]",
            "[::ffff:127.0.0.1]",
            "[::ffff:169.254.169.254]",
            "[fd00::1]",
            "[fe80::1]",
            "0.0.0.0",
            "foo.localhost",
            "x.internal",
            "printer.local",
        ] {
            assert!(
                parse_target(&format!("http://{host}"), SsrfPolicy::Strict).is_err(),
                "{host}"
            );
        }
        for raw in [
            "http://user:pass@example.com",
            "http://user@example.com",
            "ftp://example.com",
            "file:///etc/passwd",
        ] {
            assert!(parse_target(raw, SsrfPolicy::Strict).is_err());
        }
        for raw in ["https://example.com/x", "http://93.184.216.34/"] {
            assert!(parse_target(raw, SsrfPolicy::Strict).is_ok());
        }
        for ip in ["64:ff9b::a9fe:a9fe", "2001:db8::1"] {
            assert!(ip_blocked(ip.parse().unwrap(), SsrfPolicy::Strict));
        }
        for ip in ["8.8.8.8", "2606:4700::1111"] {
            assert!(!ip_blocked(ip.parse().unwrap(), SsrfPolicy::Strict));
        }
        for (ip, blocked) in [
            ("127.0.0.1", false),
            ("10.0.0.1", true),
            ("169.254.169.254", true),
        ] {
            assert_eq!(
                ip_blocked(ip.parse().unwrap(), SsrfPolicy::AllowLoopbackForTests),
                blocked
            );
        }
    }
    #[tokio::test]
    async fn mock_http() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                tokio::spawn(async move {
                    let mut buf = [0; 4096];
                    let n = socket.read(&mut buf).await.unwrap();
                    let request = String::from_utf8_lossy(&buf[..n]);
                    let path = request.split_whitespace().nth(1).unwrap_or("/");
                    let response = match path { "/blocked" => "HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/latest/meta-data\r\nContent-Length: 0\r\n\r\n".to_string(), "/relative" => "HTTP/1.1 302 Found\r\nLocation: /ok\r\nContent-Length: 0\r\n\r\n".to_string(), "/0" | "/1" | "/2" | "/3" => { let next = path[1..].parse::<u8>().unwrap() + 1; format!("HTTP/1.1 302 Found\r\nLocation: /{next}\r\nContent-Length: 0\r\n\r\n") }, "/large" => format!("HTTP/1.1 200 OK\r\nContent-Length: 307200\r\n\r\n{}", "a".repeat(307200)), "/retry" => "HTTP/1.1 503 Error\r\nRetry-After: 120\r\nContent-Length: 0\r\n\r\n".to_string(), _ => "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok".to_string() };
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        let base = format!("http://{addr}");
        let p = SsrfPolicy::AllowLoopbackForTests;
        assert!(
            matches!(fetch(&format!("{base}/ok"), p).await, FetchOutcome::Ok { status: 200, body, truncated: false } if body == "ok")
        );
        assert!(matches!(
            fetch(&format!("{base}/blocked"), p).await,
            FetchOutcome::Blocked { .. }
        ));
        assert!(matches!(
            fetch(&format!("{base}/relative"), p).await,
            FetchOutcome::Ok { .. }
        ));
        assert!(
            matches!(fetch(&format!("{base}/0"), p).await, FetchOutcome::Network { error } if error == "too many redirects")
        );
        assert!(
            matches!(fetch(&format!("{base}/large"), p).await, FetchOutcome::Ok { body, truncated: true, .. } if body.len() <= URL_BODY_CAP)
        );
        assert!(
            matches!(fetch(&format!("{base}/retry"), p).await, FetchOutcome::Http { status: 503, retry_after: Some(d) } if d == Duration::from_secs(120))
        );
        assert!(matches!(
            fetch(&base, SsrfPolicy::Strict).await,
            FetchOutcome::Blocked { .. }
        ));
        server.abort();
    }
}
