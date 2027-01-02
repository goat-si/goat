//! SSRF guard for every URL the OAuth broker calls or hands to a browser (W4-5).
//!
//! The policy comes from the MCP server's own address class: a public server may only use public
//! OAuth endpoints, a server on a private network may also use private ones, and a server on this
//! machine may also use loopback ones. Link-local (cloud metadata at 169.254.169.254), unspecified,
//! multicast, broadcast and reserved addresses are always refused. IPv4-mapped and IPv4-compatible
//! IPv6 addresses are classified as their IPv4 address; IPv4-translated and 6to4 addresses pass
//! only with a public IPv4 end. Host names are resolved once, every
//! resolved address must pass, and the request is pinned to the checked address, so a DNS answer
//! that changes between the check and the call (rebinding) cannot reach another address.
//! Redirects are never followed. Plain `http` is accepted only when every address of the endpoint is loopback.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_acp_mcp_bridge::endpoint_url::canonical_http_url;
use url::{Host, Url};

/// Address class of one IP address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IpClass {
    Public,
    Private,
    Loopback,
    /// Never callable: link-local, unspecified, multicast, broadcast, reserved, documentation.
    Forbidden,
}

/// Which address classes OAuth endpoints for one MCP server may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndpointPolicy {
    pub allow_private: bool,
    pub allow_loopback: bool,
}

impl EndpointPolicy {
    /// Public endpoints only.
    pub const PUBLIC: Self = Self {
        allow_private: false,
        allow_loopback: false,
    };

    /// The policy for a server whose addresses fall in `class`.
    pub fn for_server_class(class: IpClass) -> Self {
        match class {
            IpClass::Loopback => Self {
                allow_private: false,
                allow_loopback: true,
            },
            IpClass::Private => Self {
                allow_private: true,
                allow_loopback: false,
            },
            IpClass::Public | IpClass::Forbidden => Self::PUBLIC,
        }
    }

    fn allows(self, class: IpClass) -> bool {
        match class {
            IpClass::Public => true,
            IpClass::Private => self.allow_private,
            IpClass::Loopback => self.allow_loopback,
            IpClass::Forbidden => false,
        }
    }
}

/// Classifies one address.
pub fn classify_ip(ip: IpAddr) -> IpClass {
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return classify_v4(v4);
            }
            classify_v6(v6)
        }
    }
}

fn classify_v4(ip: Ipv4Addr) -> IpClass {
    let [a, b, c, _] = ip.octets();
    if ip.is_loopback() {
        return IpClass::Loopback;
    }
    if ip.is_unspecified()
        || ip.is_link_local()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || a == 0
        || a >= 240
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b == 18 || b == 19))
    {
        return IpClass::Forbidden;
    }
    if ip.is_private() || (a == 100 && (64..=127).contains(&b)) {
        return IpClass::Private;
    }
    IpClass::Public
}

fn classify_v6(ip: Ipv6Addr) -> IpClass {
    if ip.is_loopback() {
        return IpClass::Loopback;
    }
    let seg = ip.segments();
    // IPv4-compatible (::a.b.c.d, deprecated) and NAT64 (64:ff9b::/96) carry an IPv4 address.
    if seg[..6] == [0, 0, 0, 0, 0, 0] && !ip.is_unspecified() {
        let v4 = Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        );
        return classify_v4(v4);
    }
    if seg[0] == 0x64 && seg[1] == 0xff9b && seg[2..6] == [0, 0, 0, 0] {
        let v4 = Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        );
        return classify_v4(v4);
    }
    // 6to4 (2002::/16) carries an IPv4 address in its next 32 bits.
    if seg[0] == 0x2002 {
        let v4 = Ipv4Addr::new(
            (seg[1] >> 8) as u8,
            seg[1] as u8,
            (seg[2] >> 8) as u8,
            seg[2] as u8,
        );
        return match classify_v4(v4) {
            IpClass::Public => IpClass::Public,
            _ => IpClass::Forbidden,
        };
    }
    // IPv4-translated (::ffff:0:a.b.c.d, RFC 2765 SIIT): like 6to4, only a public IPv4 end passes.
    if seg[..4] == [0, 0, 0, 0] && seg[4] == 0xffff && seg[5] == 0 {
        let v4 = Ipv4Addr::new(
            (seg[6] >> 8) as u8,
            seg[6] as u8,
            (seg[7] >> 8) as u8,
            seg[7] as u8,
        );
        return match classify_v4(v4) {
            IpClass::Public => IpClass::Public,
            _ => IpClass::Forbidden,
        };
    }
    // Tunnels and translation prefixes whose IPv4 end cannot be read safely: Teredo
    // (2001::/32), local-use NAT64 (64:ff9b:1::/48), discard-only (100::/64), ORCHIDv2
    // (2001:20::/28) and benchmarking (2001:2::/48).
    if (seg[0] == 0x2001 && seg[1] == 0)
        || (seg[0] == 0x64 && seg[1] == 0xff9b && seg[2] == 1)
        || (seg[0] == 0x100 && seg[1..4] == [0, 0, 0])
        || (seg[0] == 0x2001 && (seg[1] & 0xfff0) == 0x20)
        || (seg[0] == 0x2001 && seg[1] == 2 && seg[2] == 0)
    {
        return IpClass::Forbidden;
    }
    if ip.is_unspecified()
        || ip.is_multicast()
        || (seg[0] & 0xffc0) == 0xfe80
        || (seg[0] & 0xffc0) == 0xfec0
        || seg[0] == 0x2001 && seg[1] == 0x0db8
    {
        return IpClass::Forbidden;
    }
    if (seg[0] & 0xfe00) == 0xfc00 {
        return IpClass::Private;
    }
    IpClass::Public
}

/// Turns a host name into addresses. Tests replace it; production uses the system resolver.
#[async_trait]
pub trait Resolve: Send + Sync {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>>;
}

/// The system resolver (`tokio::net::lookup_host`).
pub struct SystemResolver;

#[async_trait]
impl Resolve for SystemResolver {
    async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        Ok(tokio::net::lookup_host((host, port)).await?.collect())
    }
}

/// Why a URL was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuardRefusal {
    /// Not http(s), userinfo present, fragment present, no host, or an address that can be read in two ways
    /// ([canonical_http_url]).
    Shape,
    /// Plain http to a non-loopback address.
    InsecureScheme,
    /// An address the policy does not allow.
    Address,
    /// The name did not resolve.
    Resolve,
}

/// A URL that passed the guard, with the address to pin the request to.
#[derive(Debug, Clone)]
pub struct CheckedUrl {
    pub url: Url,
    pub host: String,
    pub pinned: Option<SocketAddr>,
    pub class: IpClass,
}

/// The guard: resolver plus timeouts.
#[derive(Clone)]
pub struct NetGuard {
    resolver: Arc<dyn Resolve>,
    timeout: Duration,
}

impl NetGuard {
    pub fn new(resolver: Arc<dyn Resolve>) -> Self {
        Self {
            resolver,
            timeout: Duration::from_secs(10),
        }
    }

    pub fn system() -> Self {
        Self::new(Arc::new(SystemResolver))
    }

    /// The least trusted class across a host's addresses (used for the MCP server itself): a
    /// name with one public and one private answer is public, so its OAuth endpoints may only be
    /// public; any forbidden answer makes the whole name forbidden.
    pub async fn server_class(&self, raw: &str) -> Result<IpClass, GuardRefusal> {
        let url = canonical_http_url(raw).map_err(|_| GuardRefusal::Shape)?;
        let addrs = self.addresses(&url).await?;
        let classes: Vec<IpClass> = addrs.iter().map(|a| classify_ip(a.ip())).collect();
        if classes.is_empty() || classes.contains(&IpClass::Forbidden) {
            return Ok(IpClass::Forbidden);
        }
        Ok(classes.into_iter().min().unwrap_or(IpClass::Forbidden))
    }

    async fn addresses(&self, url: &Url) -> Result<Vec<SocketAddr>, GuardRefusal> {
        let port = url.port_or_known_default().ok_or(GuardRefusal::Shape)?;
        match url.host() {
            Some(Host::Ipv4(ip)) => Ok(vec![SocketAddr::new(IpAddr::V4(ip), port)]),
            Some(Host::Ipv6(ip)) => Ok(vec![SocketAddr::new(IpAddr::V6(ip), port)]),
            Some(Host::Domain(name)) => {
                let found = tokio::time::timeout(self.timeout, self.resolver.resolve(name, port))
                    .await
                    .map_err(|_| GuardRefusal::Resolve)?
                    .map_err(|_| GuardRefusal::Resolve)?;
                if found.is_empty() {
                    return Err(GuardRefusal::Resolve);
                }
                Ok(found)
            }
            None => Err(GuardRefusal::Shape),
        }
    }

    /// Checks one endpoint URL against `policy`.
    pub async fn check(
        &self,
        raw: &str,
        policy: EndpointPolicy,
    ) -> Result<CheckedUrl, GuardRefusal> {
        let url = canonical_http_url(raw).map_err(|_| GuardRefusal::Shape)?;
        if url.fragment().is_some() {
            return Err(GuardRefusal::Shape);
        }
        let host = url.host_str().ok_or(GuardRefusal::Shape)?.to_owned();
        let addrs = self.addresses(&url).await?;
        let mut worst = IpClass::Public;
        let mut all_loopback = true;
        for addr in &addrs {
            let class = classify_ip(addr.ip());
            if !policy.allows(class) {
                return Err(GuardRefusal::Address);
            }
            worst = worst.max(class);
            all_loopback &= class == IpClass::Loopback;
        }
        // Every answer, not just the worst: the request is pinned to the first answer, which
        // for a name with a public and a loopback answer may be the public one.
        if url.scheme() == "http" && !all_loopback {
            return Err(GuardRefusal::InsecureScheme);
        }
        let pinned = match url.host() {
            Some(Host::Domain(_)) => addrs.first().copied(),
            _ => None,
        };
        Ok(CheckedUrl {
            url,
            host,
            pinned,
            class: worst,
        })
    }

    /// A one-request client pinned to the checked address: no redirects, no system proxy (a
    /// proxy would resolve the name again), a bounded total time.
    pub fn client_for(&self, checked: &CheckedUrl) -> Result<reqwest::Client, GuardRefusal> {
        self.pinned_client(checked, Some(Duration::from_secs(20)))
    }

    /// Like [Self::client_for] without a total time, for the gateway's streamed MCP answers.
    pub fn streaming_client_for(
        &self,
        checked: &CheckedUrl,
    ) -> Result<reqwest::Client, GuardRefusal> {
        self.pinned_client(checked, None)
    }

    fn pinned_client(
        &self,
        checked: &CheckedUrl,
        total: Option<Duration>,
    ) -> Result<reqwest::Client, GuardRefusal> {
        let mut builder = goat2_host_kit::outbound::hardened_client_builder_for(&checked.url, None)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(self.timeout)
            .user_agent(concat!("goat2-mcp-oauth/", env!("CARGO_PKG_VERSION")));
        if let Some(total) = total {
            builder = builder.timeout(total);
        }
        if let Some(addr) = checked.pinned {
            builder = builder.resolve(&checked.host, addr);
        }
        builder.build().map_err(|_| GuardRefusal::Resolve)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    struct FakeResolver(HashMap<&'static str, Vec<IpAddr>>);

    #[async_trait]
    impl Resolve for FakeResolver {
        async fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
            Ok(self
                .0
                .get(host)
                .map(|ips| ips.iter().map(|ip| SocketAddr::new(*ip, port)).collect())
                .unwrap_or_default())
        }
    }

    fn guard() -> NetGuard {
        let mut map = HashMap::new();
        map.insert("public.example", vec!["93.184.216.34".parse().unwrap()]);
        map.insert(
            "rebind.example",
            vec![
                "93.184.216.34".parse().unwrap(),
                "10.0.0.7".parse().unwrap(),
            ],
        );
        map.insert("metadata.example", vec!["169.254.169.254".parse().unwrap()]);
        map.insert("mapped.example", vec!["::ffff:127.0.0.1".parse().unwrap()]);
        map.insert(
            "split.example",
            vec![
                "93.184.216.34".parse().unwrap(),
                "127.0.0.1".parse().unwrap(),
            ],
        );
        NetGuard::new(Arc::new(FakeResolver(map)))
    }

    #[test]
    fn classifies_the_ranges_an_attacker_would_aim_at() {
        for (ip, class) in [
            ("127.0.0.1", IpClass::Loopback),
            ("::1", IpClass::Loopback),
            ("::ffff:127.0.0.1", IpClass::Loopback),
            ("::ffff:169.254.169.254", IpClass::Forbidden),
            ("169.254.169.254", IpClass::Forbidden),
            ("fe80::1", IpClass::Forbidden),
            ("0.0.0.0", IpClass::Forbidden),
            ("::", IpClass::Forbidden),
            ("224.0.0.1", IpClass::Forbidden),
            ("10.1.2.3", IpClass::Private),
            ("172.16.0.1", IpClass::Private),
            ("192.168.1.1", IpClass::Private),
            ("100.64.0.1", IpClass::Private),
            ("fd00::1", IpClass::Private),
            ("::10.0.0.1", IpClass::Private),
            ("64:ff9b::a9fe:a9fe", IpClass::Forbidden),
            ("2002:a9fe:a9fe::", IpClass::Forbidden),
            ("2002:0a00:0001::", IpClass::Forbidden),
            ("2002:5db8:d822::1", IpClass::Public),
            ("2001:0:4136:e378:8000:63bf:3fff:fdd2", IpClass::Forbidden),
            ("64:ff9b:1::a9fe:a9fe", IpClass::Forbidden),
            ("100::1", IpClass::Forbidden),
            ("93.184.216.34", IpClass::Public),
            ("2606:4700::1111", IpClass::Public),
            // IPv4-translated (::ffff:0:0/96, RFC 2765) carries an IPv4 address too.
            ("::ffff:0:a9fe:a9fe", IpClass::Forbidden),
            ("::ffff:0:7f00:1", IpClass::Forbidden),
            ("::ffff:0:a00:1", IpClass::Forbidden),
            ("::ffff:0:5db8:d822", IpClass::Public),
        ] {
            assert_eq!(classify_ip(ip.parse().unwrap()), class, "{ip}");
        }
    }

    #[tokio::test]
    async fn a_public_server_cannot_point_oauth_at_private_loopback_or_metadata_addresses() {
        let g = guard();
        let p = EndpointPolicy::PUBLIC;
        assert!(g.check("https://public.example/token", p).await.is_ok());
        for url in [
            "https://10.0.0.1/token",
            "https://127.0.0.1/token",
            "https://[::ffff:127.0.0.1]/token",
            "https://metadata.example/latest",
            "https://mapped.example/token",
            "https://rebind.example/token",
        ] {
            assert_eq!(
                g.check(url, p).await.unwrap_err(),
                GuardRefusal::Address,
                "{url}"
            );
        }
        assert_eq!(
            g.check("http://public.example/token", p).await.unwrap_err(),
            GuardRefusal::InsecureScheme
        );
        for url in [
            "https://user:pw@public.example/token",
            "https://public.example:/token",
            "https://public\u{3002}example/token",
            "file:///etc/passwd",
            "https://public.example/token#frag",
        ] {
            assert_eq!(
                g.check(url, p).await.unwrap_err(),
                GuardRefusal::Shape,
                "{url}"
            );
        }
        assert_eq!(
            g.check("https://nowhere.example/", p).await.unwrap_err(),
            GuardRefusal::Resolve
        );
    }

    #[tokio::test]
    async fn a_loopback_server_may_use_loopback_but_never_private_or_metadata() {
        let g = guard();
        let p = EndpointPolicy::for_server_class(IpClass::Loopback);
        let ok = g.check("http://127.0.0.1:9/token", p).await.unwrap();
        assert_eq!(ok.class, IpClass::Loopback);
        assert_eq!(
            g.check("http://10.0.0.1/token", p).await.unwrap_err(),
            GuardRefusal::Address
        );
        assert_eq!(
            g.check("http://169.254.169.254/", p).await.unwrap_err(),
            GuardRefusal::Address
        );
        // Plain http only when every answer is loopback: a name that also resolves to a public
        // address could be pinned to it and carry tokens in clear text.
        assert_eq!(
            g.check("http://split.example/token", p).await.unwrap_err(),
            GuardRefusal::InsecureScheme
        );
        assert!(g.check("https://split.example/token", p).await.is_ok());
    }

    #[tokio::test]
    async fn domain_names_are_pinned_to_the_checked_address() {
        let g = guard();
        // A name with a public and a private answer is public: its OAuth endpoints get no
        // private or loopback allowance.
        assert_eq!(
            g.server_class("https://rebind.example/mcp").await.unwrap(),
            IpClass::Public
        );
        assert_eq!(
            g.server_class("https://metadata.example/mcp")
                .await
                .unwrap(),
            IpClass::Forbidden
        );
        let g = guard();
        let checked = g
            .check("https://public.example/token", EndpointPolicy::PUBLIC)
            .await
            .unwrap();
        assert_eq!(checked.pinned.unwrap().ip().to_string(), "93.184.216.34");
    }

    #[tokio::test]
    async fn client_for_enforces_tls_1_2_floor_and_refuses_tls_1_1() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await;
            // Minimal TLS 1.1 (0x03, 0x02) ServerHello record.
            let mut body = vec![0x03, 0x02];
            body.extend_from_slice(&[0x55; 32]);
            body.extend_from_slice(&[0x00, 0x00, 0x2f, 0x00]);
            let len = body.len();
            let mut hs = vec![0x02, 0x00, ((len >> 8) & 0xff) as u8, (len & 0xff) as u8];
            hs.extend_from_slice(&body);
            let rlen = hs.len() as u16;
            let mut rec = vec![0x16, 0x03, 0x02, (rlen >> 8) as u8, (rlen & 0xff) as u8];
            rec.extend_from_slice(&hs);
            let _ = sock.write_all(&rec).await;
            let _ = sock.shutdown().await;
        });

        let g = NetGuard::system();
        let policy = EndpointPolicy::for_server_class(IpClass::Loopback);
        let checked = g
            .check(&format!("https://127.0.0.1:{}/token", addr.port()), policy)
            .await
            .unwrap();
        let client = g.client_for(&checked).unwrap();
        let err = client.get(checked.url).send().await.unwrap_err();
        assert_eq!(
            goat2_host_kit::outbound::classify_reqwest_tls_error(&err),
            Some(goat2_host_kit::outbound::TlsHandshakeFailureKind::ProtocolVersion)
        );
        server.await.unwrap();
    }
}
