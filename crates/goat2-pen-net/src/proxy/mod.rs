//! Outbound proxy resolution and tunneling for Pen relay sockets:
//! explicit/environment proxies, OS PAC/WPAD auto-proxy with persistent latch-off,
//! HTTP/HTTPS `CONNECT`, and SOCKS4/4a/5/5h tunnels.

pub mod pac;
#[cfg(target_os = "macos")]
mod pac_macos;
#[cfg(target_os = "windows")]
mod pac_windows;
pub mod socks;

use crate::tls::{TlsFailureLogLimiter, default_tls};
use crate::ws::BoxIo;
use base64::Engine as _;
use pac::{PacLatchConfig, PacResolver, default_pac_latch_path};
use socks::{SocksAuth, SocksProtocol};
use std::io;
use std::net::IpAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Default connect/tunnel setup timeout for proxy hops.
pub const DEFAULT_PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

const MAX_CONNECT_RESPONSE_BYTES: usize = 16 * 1024;

/// Supported outbound proxy tunnel schemes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProxyScheme {
    Http,
    Https,
    Socks4,
    Socks4a,
    Socks5,
    Socks5h,
}

impl ProxyScheme {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks4 => "socks4",
            Self::Socks4a => "socks4a",
            Self::Socks5 => "socks5",
            Self::Socks5h => "socks5h",
        }
    }

    pub const fn default_port(self) -> u16 {
        match self {
            Self::Http => 8080,
            Self::Https => 443,
            Self::Socks4 | Self::Socks4a | Self::Socks5 | Self::Socks5h => 1080,
        }
    }
}

/// One proxy hop endpoint. `Debug` and `Display` always omit credentials.
#[derive(Clone, PartialEq, Eq)]
pub struct ProxyEndpoint {
    pub scheme: ProxyScheme,
    pub host: String,
    pub port: u16,
    pub auth: Option<SocksAuth>,
}

impl ProxyEndpoint {
    /// Parses a proxy URL (`http://`, `https://`, `socks4://`, `socks4a://`, `socks5://`, `socks5h://`).
    pub fn parse(raw: &str) -> Result<Self, String> {
        let u = url::Url::parse(raw.trim()).map_err(|_| "invalid proxy URL".to_owned())?;
        let scheme = match u.scheme().to_ascii_lowercase().as_str() {
            "http" => ProxyScheme::Http,
            "https" => ProxyScheme::Https,
            "socks4" => ProxyScheme::Socks4,
            "socks4a" => ProxyScheme::Socks4a,
            "socks5" | "socks" => ProxyScheme::Socks5,
            "socks5h" => ProxyScheme::Socks5h,
            other => return Err(format!("unsupported proxy scheme {other:?}")),
        };
        let host = u
            .host_str()
            .filter(|h| !h.is_empty())
            .ok_or_else(|| "proxy URL missing host".to_owned())?
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let port = u
            .port_or_known_default()
            .unwrap_or_else(|| scheme.default_port());
        let auth = if !u.username().is_empty() || u.password().is_some() {
            Some(SocksAuth {
                username: percent_decode(u.username()),
                password: percent_decode(u.password().unwrap_or_default()),
            })
        } else {
            None
        };
        Ok(Self {
            scheme,
            host,
            port,
            auth,
        })
    }

    /// Credential-free `scheme://host:port` label safe for logs and errors.
    pub fn redacted_label(&self) -> String {
        if self.host.contains(':') {
            format!("{}://[{}]:{}", self.scheme.as_str(), self.host, self.port)
        } else {
            format!("{}://{}:{}", self.scheme.as_str(), self.host, self.port)
        }
    }
}

impl std::fmt::Debug for ProxyEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyEndpoint")
            .field("endpoint", &self.redacted_label())
            .field("has_auth", &self.auth.is_some())
            .finish()
    }
}

impl std::fmt::Display for ProxyEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.redacted_label())
    }
}

/// One resolved route candidate for a target URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProxyRoute {
    Direct,
    Proxy(ProxyEndpoint),
}

/// Outbound proxy configuration for Pen relay dials (`dial_direct` never uses proxies).
#[derive(Clone)]
pub struct ProxyConfig {
    /// Explicit proxy endpoint (takes precedence over environment and OS PAC).
    pub explicit: Option<ProxyEndpoint>,
    /// Comma-separated `NO_PROXY` rules.
    pub no_proxy: Vec<String>,
    /// Optional OS PAC/WPAD resolver with persistent latch-off.
    pub pac: Option<Arc<PacResolver>>,
    /// TLS configuration used when tunneling through an `https://` proxy.
    pub tls: Arc<rustls::ClientConfig>,
    /// Rate-limited logger for TLS handshake failures against `https://` proxies.
    pub tls_log_limiter: Arc<TlsFailureLogLimiter>,
    /// Per-hop connect and tunnel handshake timeout.
    pub connect_timeout: Duration,
    /// Whether to consult standard environment variables (`HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`).
    pub use_env: bool,
}

impl std::fmt::Debug for ProxyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProxyConfig")
            .field("explicit", &self.explicit)
            .field("has_pac", &self.pac.is_some())
            .field("use_env", &self.use_env)
            .finish_non_exhaustive()
    }
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            explicit: None,
            no_proxy: Vec::new(),
            pac: None,
            tls: default_tls(),
            tls_log_limiter: Arc::new(TlsFailureLogLimiter::default()),
            connect_timeout: DEFAULT_PROXY_CONNECT_TIMEOUT,
            use_env: true,
        }
    }
}

impl ProxyConfig {
    /// Configures a single explicit proxy URL (HTTP, HTTPS, SOCKS4/4a/5/5h).
    pub fn explicit_url(url: &str) -> Result<Self, String> {
        Ok(Self {
            explicit: Some(ProxyEndpoint::parse(url)?),
            use_env: false,
            ..Self::default()
        })
    }

    /// Configures environment + OS PAC/WPAD resolution with persistent latch-off at `pac_config`.
    pub fn system_with_pac(pac_config: PacLatchConfig) -> Self {
        Self {
            pac: Some(Arc::new(PacResolver::system(pac_config))),
            use_env: true,
            ..Self::default()
        }
    }

    /// Process-default system proxy configuration: environment proxies + OS PAC/WPAD with a
    /// persistent on-disk latch-off file (`default_pac_latch_path()`).
    pub fn system_default() -> Self {
        Self::system_with_pac(PacLatchConfig {
            latch_file: default_pac_latch_path(),
            ..PacLatchConfig::default()
        })
    }

    /// Resolves ordered route candidates for `target_url`.
    pub async fn resolve_routes(&self, target_url: &str) -> Vec<ProxyRoute> {
        let Ok(parsed) = url::Url::parse(target_url) else {
            return vec![ProxyRoute::Direct];
        };
        let host = parsed
            .host_str()
            .unwrap_or_default()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let port = parsed.port_or_known_default();

        if self.is_bypassed(host, port) {
            return vec![ProxyRoute::Direct];
        }
        if let Some(ep) = &self.explicit {
            return vec![ProxyRoute::Proxy(ep.clone())];
        }
        // System/env proxies bypass loopback targets so local relay/dev servers stay direct.
        if is_loopback_host(host) {
            return vec![ProxyRoute::Direct];
        }
        if self.use_env
            && let Some(ep) = env_proxy_for_scheme(parsed.scheme())
        {
            return vec![ProxyRoute::Proxy(ep)];
        }
        if let Some(pac) = &self.pac {
            let pac_url = match parsed.scheme() {
                "wss" => target_url.replacen("wss://", "https://", 1),
                "ws" => target_url.replacen("ws://", "http://", 1),
                _ => target_url.to_owned(),
            };
            return pac.resolve_async(pac_url).await;
        }
        vec![ProxyRoute::Direct]
    }

    fn is_bypassed(&self, host: &str, port: Option<u16>) -> bool {
        for rule in &self.no_proxy {
            if matches_no_proxy_entry(rule, host, port) {
                return true;
            }
        }
        if self.use_env
            && let Some(raw) = env_var_ci("NO_PROXY")
        {
            for rule in raw.split(',') {
                if matches_no_proxy_entry(rule.trim(), host, port) {
                    return true;
                }
            }
        }
        false
    }
}

/// Process-wide system proxy config (env + OS PAC with persistent latch-off) shared across `NetEnv::system()`.
pub fn shared_system_proxy() -> Arc<ProxyConfig> {
    static SHARED: OnceLock<Arc<ProxyConfig>> = OnceLock::new();
    Arc::clone(SHARED.get_or_init(|| Arc::new(ProxyConfig::system_default())))
}

fn is_loopback_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return true;
    }
    lower.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Dials a TCP stream to `(target_host, target_port)` through `route`.
pub async fn dial_tcp_via_route(
    target_host: &str,
    target_port: u16,
    route: &ProxyRoute,
    tls: &Arc<rustls::ClientConfig>,
    tls_log_limiter: &TlsFailureLogLimiter,
    connect_timeout: Duration,
) -> io::Result<BoxIo> {
    let connect_fut = async {
        match route {
            ProxyRoute::Direct => {
                let host = target_host.trim_start_matches('[').trim_end_matches(']');
                let tcp = TcpStream::connect((host, target_port)).await?;
                let _ = tcp.set_nodelay(true);
                Ok(Box::new(tcp) as BoxIo)
            }
            ProxyRoute::Proxy(endpoint) => {
                dial_proxy_tunnel(endpoint, target_host, target_port, tls, tls_log_limiter).await
            }
        }
    };
    tokio::time::timeout(connect_timeout, connect_fut)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "proxy tunnel connect timed out"))?
}

async fn dial_proxy_tunnel(
    endpoint: &ProxyEndpoint,
    target_host: &str,
    target_port: u16,
    tls: &Arc<rustls::ClientConfig>,
    tls_log_limiter: &TlsFailureLogLimiter,
) -> io::Result<BoxIo> {
    let tcp = TcpStream::connect((endpoint.host.as_str(), endpoint.port)).await?;
    let _ = tcp.set_nodelay(true);
    match endpoint.scheme {
        ProxyScheme::Http => {
            let mut io: BoxIo = Box::new(tcp);
            http_connect(&mut io, target_host, target_port, endpoint.auth.as_ref()).await?;
            Ok(io)
        }
        ProxyScheme::Https => {
            let name = rustls::pki_types::ServerName::try_from(endpoint.host.clone())
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;
            let tls_stream = tokio_rustls::TlsConnector::from(Arc::clone(tls))
                .connect(name, tcp)
                .await
                .map_err(|err| {
                    let proxy_label = format!("{}:{}", endpoint.host, endpoint.port);
                    let kind = tls_log_limiter.log_io_failure(&proxy_label, &err);
                    io::Error::new(err.kind(), format!("https proxy tls ({kind}): {err}"))
                })?;
            let mut io: BoxIo = Box::new(tls_stream);
            http_connect(&mut io, target_host, target_port, endpoint.auth.as_ref()).await?;
            Ok(io)
        }
        ProxyScheme::Socks4 => {
            let mut io: BoxIo = Box::new(tcp);
            socks::handshake(
                &mut io,
                SocksProtocol::Socks4,
                target_host,
                target_port,
                endpoint.auth.as_ref(),
            )
            .await?;
            Ok(io)
        }
        ProxyScheme::Socks4a => {
            let mut io: BoxIo = Box::new(tcp);
            socks::handshake(
                &mut io,
                SocksProtocol::Socks4a,
                target_host,
                target_port,
                endpoint.auth.as_ref(),
            )
            .await?;
            Ok(io)
        }
        ProxyScheme::Socks5 => {
            let mut io: BoxIo = Box::new(tcp);
            socks::handshake(
                &mut io,
                SocksProtocol::Socks5,
                target_host,
                target_port,
                endpoint.auth.as_ref(),
            )
            .await?;
            Ok(io)
        }
        ProxyScheme::Socks5h => {
            let mut io: BoxIo = Box::new(tcp);
            socks::handshake(
                &mut io,
                SocksProtocol::Socks5h,
                target_host,
                target_port,
                endpoint.auth.as_ref(),
            )
            .await?;
            Ok(io)
        }
    }
}

async fn http_connect(
    stream: &mut BoxIo,
    target_host: &str,
    target_port: u16,
    auth: Option<&SocksAuth>,
) -> io::Result<()> {
    let clean_host = target_host.trim_start_matches('[').trim_end_matches(']');
    if clean_host.is_empty()
        || clean_host
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid HTTP CONNECT target host",
        ));
    }
    let authority = if clean_host.contains(':') {
        format!("[{clean_host}]:{target_port}")
    } else {
        format!("{clean_host}:{target_port}")
    };
    let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some(creds) = auth {
        let encoded = base64::engine::general_purpose::STANDARD
            .encode(format!("{}:{}", creds.username, creds.password));
        req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes()).await?;
    stream.flush().await?;

    // Read 1 byte at a time until CRLFCRLF (or LFLF) so zero tunneled payload bytes are over-read.
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    loop {
        let n = stream.read(&mut byte).await?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "proxy closed connection during HTTP CONNECT",
            ));
        }
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") || head.ends_with(b"\n\n") {
            break;
        }
        if head.len() >= MAX_CONNECT_RESPONSE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "proxy HTTP CONNECT response headers exceed limit",
            ));
        }
    }
    let head_text = String::from_utf8_lossy(&head);
    let status_line = head_text.lines().next().unwrap_or_default();
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or_default();
    let status_token = parts.next().unwrap_or_default();
    if !(version == "HTTP/1.0" || version == "HTTP/1.1")
        || status_token.len() != 3
        || !status_token.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "malformed HTTP CONNECT status line",
        ));
    }
    let status_code = status_token.parse::<u16>().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "malformed HTTP CONNECT status code",
        )
    })?;
    if !(200..300).contains(&status_code) {
        return Err(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            format!("proxy CONNECT rejected with HTTP {status_code}"),
        ));
    }
    Ok(())
}

pub(crate) fn matches_no_proxy_entry(rule: &str, host: &str, port: Option<u16>) -> bool {
    let rule = rule.trim();
    if rule.is_empty() {
        return false;
    }
    if rule == "*" {
        return true;
    }
    let (rule_host, rule_port) = split_rule_host_port(rule);
    if let Some(rp) = rule_port
        && port != Some(rp)
    {
        return false;
    }
    let host_l = host.to_ascii_lowercase();
    let rule_l = rule_host.to_ascii_lowercase();
    if let (Ok(ip), Some((net_ip, prefix))) = (host_l.parse::<IpAddr>(), parse_cidr(&rule_l)) {
        return ip_in_cidr(ip, net_ip, prefix);
    }
    let trimmed = rule_l.trim_start_matches('.');
    if trimmed.is_empty() {
        return false;
    }
    if host_l == trimmed {
        return true;
    }
    host_l
        .strip_suffix(trimmed)
        .is_some_and(|prefix| prefix.ends_with('.'))
}

fn split_rule_host_port(rule: &str) -> (&str, Option<u16>) {
    if let Some(rest) = rule.strip_prefix('[')
        && let Some((ip, tail)) = rest.split_once(']')
    {
        let port = tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
        return (ip, port);
    }
    if rule.matches(':').count() == 1
        && let Some((h, p)) = rule.rsplit_once(':')
        && let Ok(port) = p.parse::<u16>()
    {
        return (h, Some(port));
    }
    (rule, None)
}

fn parse_cidr(rule: &str) -> Option<(IpAddr, u8)> {
    let (ip_s, prefix_s) = rule.split_once('/')?;
    let ip: IpAddr = ip_s.parse().ok()?;
    let prefix: u8 = prefix_s.parse().ok()?;
    let max = match ip {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    (prefix <= max).then_some((ip, prefix))
}

fn ip_in_cidr(ip: IpAddr, net: IpAddr, prefix: u8) -> bool {
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            if prefix == 0 {
                return true;
            }
            let mask = u32::MAX << (32 - prefix);
            (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            if prefix == 0 {
                return true;
            }
            let mask = u128::MAX << (128 - prefix);
            (u128::from(a) & mask) == (u128::from(b) & mask)
        }
        _ => false,
    }
}

fn env_var_ci(upper: &str) -> Option<String> {
    std::env::var(upper)
        .ok()
        .or_else(|| std::env::var(upper.to_ascii_lowercase()).ok())
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn env_proxy_for_scheme(scheme: &str) -> Option<ProxyEndpoint> {
    let primary = match scheme {
        "https" | "wss" => env_var_ci("HTTPS_PROXY"),
        "http" | "ws" => env_var_ci("HTTP_PROXY"),
        _ => None,
    };
    let raw = primary.or_else(|| env_var_ci("ALL_PROXY"))?;
    ProxyEndpoint::parse(&raw).ok()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn proxy_endpoint_display_and_debug_redact_credentials() {
        let ep = ProxyEndpoint::parse("socks5h://alice:s3cr3t@proxy.corp:1080").unwrap();
        let rendered = format!("{ep} {ep:?}");
        assert!(!rendered.contains("s3cr3t"));
        assert!(!rendered.contains("alice"));
        assert!(rendered.contains("socks5h://proxy.corp:1080"));
        assert_eq!(
            ProxyEndpoint::parse("http://proxy.corp:80").unwrap().port,
            80
        );
    }

    #[tokio::test]
    async fn http_connect_tunnel_sends_basic_auth_and_preserves_post_header_bytes() {
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let proxy_addr = proxy_listener.local_addr().expect("addr");
        let seen_req = Arc::new(std::sync::Mutex::new(String::new()));
        let seen_clone = Arc::clone(&seen_req);
        tokio::spawn(async move {
            let (mut sock, _) = proxy_listener.accept().await.expect("accept");
            let mut buf = [0u8; 512];
            let n = sock.read(&mut buf).await.expect("read");
            *seen_clone.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).into_owned();
            let _ = sock
                .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\nBANNER")
                .await;
        });

        let route = ProxyRoute::Proxy(
            ProxyEndpoint::parse(&format!("http://bob:pw@{proxy_addr}")).expect("parse"),
        );
        let mut io = dial_tcp_via_route(
            "relay.example",
            443,
            &route,
            &default_tls(),
            &TlsFailureLogLimiter::default(),
            Duration::from_secs(5),
        )
        .await
        .expect("http connect");
        let mut banner = [0u8; 6];
        io.read_exact(&mut banner).await.expect("banner");
        assert_eq!(&banner, b"BANNER");
        let req_text = seen_req.lock().unwrap().clone();
        assert!(req_text.starts_with("CONNECT relay.example:443 HTTP/1.1\r\n"));
        assert!(req_text.contains("Proxy-Authorization: Basic Ym9iOnB3\r\n"));
    }
}
