//! SSRF guard for outbound webhook targets (B-07).
//!
//! NetGuard::strict accepts https only and refuses every non-global address. The names
//! localhost, *.localhost, *.local and *.internal are refused before DNS.
//! NetGuard::isolated_test_loopback also allows http plus 127.0.0.0/8 and ::1.
//! Errors stay value-free: the URL, host and address are never copied into them.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use goat2_host_kit::channel_ssrf::is_forbidden_ip;
use url::Host;

/// Longest accepted target URL, in bytes.
pub const MAX_URL_BYTES: usize = 2048;
/// Bound on one DNS lookup.
pub const DNS_TIMEOUT: Duration = Duration::from_secs(5);

/// Value-free reason a target was refused (never echoes the URL, host or address).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NetGuardError {
    #[error("invalid webhook URL")]
    InvalidUrl,
    #[error("webhook URL scheme not allowed")]
    SchemeNotAllowed,
    #[error("webhook URL must not carry credentials")]
    CredentialsInUrl,
    #[error("webhook target resolves to a forbidden address")]
    ForbiddenAddress,
    #[error("webhook target DNS lookup failed")]
    DnsFailed,
    #[error("webhook redirect downgrades https to http")]
    Downgrade,
}

impl NetGuardError {
    /// Stable low-cardinality code stored in the delivery log.
    pub const fn code(self) -> &'static str {
        match self {
            Self::InvalidUrl => "invalid_url",
            Self::SchemeNotAllowed => "scheme_not_allowed",
            Self::CredentialsInUrl => "credentials_in_url",
            Self::ForbiddenAddress => "ssrf_blocked",
            Self::DnsFailed => "dns_failed",
            Self::Downgrade => "redirect_downgrade",
        }
    }
}

/// A validated URL with the addresses the connection must be pinned to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedTarget {
    pub url: url::Url,
    /// The host name as written in the URL (IP literals without brackets).
    pub host: String,
    /// Every resolved address, each already checked; never empty.
    pub addrs: Vec<SocketAddr>,
}

/// SSRF policy for outbound webhook targets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NetGuard {
    allow_loopback: bool,
    allow_http: bool,
}

impl NetGuard {
    /// Production policy: https only, every non-global address refused.
    pub const fn strict() -> Self {
        Self {
            allow_loopback: false,
            allow_http: false,
        }
    }

    /// Isolated test harness policy: also allows http and loopback (127.0.0.0/8, ::1) so tests can
    /// reach a local server. Every other non-global range stays refused.
    #[cfg(any(test, feature = "test-support"))]
    pub const fn isolated_test_loopback() -> Self {
        Self {
            allow_loopback: true,
            allow_http: true,
        }
    }

    /// Whether plain http targets are accepted.
    pub const fn allows_http(self) -> bool {
        self.allow_http
    }

    /// Syntax and policy checks without DNS.
    pub fn validate_url(&self, raw: &str) -> Result<url::Url, NetGuardError> {
        self.parse_and_check(raw, self.allow_http)
    }

    /// Whether one address may be connected to.
    pub fn check_ip(&self, ip: IpAddr) -> Result<(), NetGuardError> {
        if self.allow_loopback && is_allowed_loopback(ip) {
            return Ok(());
        }
        if is_forbidden_ip(ip) || is_additional_forbidden(ip) {
            return Err(NetGuardError::ForbiddenAddress);
        }
        Ok(())
    }

    /// Validates the URL, resolves its host (bounded by DNS_TIMEOUT) and checks every address.
    pub async fn resolve(&self, url: &url::Url) -> Result<PinnedTarget, NetGuardError> {
        let url = self.validate_url(url.as_str())?;
        let port = url
            .port_or_known_default()
            .ok_or(NetGuardError::InvalidUrl)?;
        let host = match url.host() {
            Some(Host::Domain(domain)) => domain.to_owned(),
            Some(Host::Ipv4(ip)) => return self.pin_literal(url, IpAddr::V4(ip), port),
            Some(Host::Ipv6(ip)) => return self.pin_literal(url, IpAddr::V6(ip), port),
            None => return Err(NetGuardError::InvalidUrl),
        };
        let addrs = self.lookup_domain(&host, port).await?;
        Ok(PinnedTarget { url, host, addrs })
    }

    /// Resolves a redirect location against base and validates it (no DNS).
    ///
    /// An https to http change is NetGuardError::Downgrade when the target otherwise passes.
    /// A forbidden address still wins, including when the policy would refuse http on its own,
    /// so a downgrade onto metadata or a private range is recorded as ssrf_blocked.
    pub fn validate_redirect(
        &self,
        base: &url::Url,
        location: &str,
    ) -> Result<url::Url, NetGuardError> {
        let joined = base.join(location).map_err(|_| NetGuardError::InvalidUrl)?;
        let downgrade = base.scheme() == "https" && joined.scheme() == "http";
        let url = self.parse_and_check(joined.as_str(), self.allow_http || downgrade)?;
        if downgrade {
            Err(NetGuardError::Downgrade)
        } else {
            Ok(url)
        }
    }

    fn parse_and_check(&self, raw: &str, allow_http: bool) -> Result<url::Url, NetGuardError> {
        if raw.is_empty()
            || raw.len() > MAX_URL_BYTES
            || raw.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(NetGuardError::InvalidUrl);
        }
        let mut url = url::Url::parse(raw).map_err(|_| NetGuardError::InvalidUrl)?;
        if url.scheme() != "https" && !(allow_http && url.scheme() == "http") {
            return Err(NetGuardError::SchemeNotAllowed);
        }
        if has_userinfo(raw, &url) {
            return Err(NetGuardError::CredentialsInUrl);
        }
        match url.host() {
            None => return Err(NetGuardError::InvalidUrl),
            Some(Host::Domain(domain)) => {
                if domain.trim_end_matches('.').is_empty() {
                    return Err(NetGuardError::InvalidUrl);
                }
                if refuses_domain(domain, self.allow_loopback) {
                    return Err(NetGuardError::ForbiddenAddress);
                }
            }
            Some(Host::Ipv4(ip)) => self.check_ip(IpAddr::V4(ip))?,
            Some(Host::Ipv6(ip)) => self.check_ip(IpAddr::V6(ip))?,
        }
        url.set_fragment(None);
        Ok(url)
    }

    fn pin_literal(
        &self,
        url: url::Url,
        ip: IpAddr,
        port: u16,
    ) -> Result<PinnedTarget, NetGuardError> {
        self.check_ip(ip)?;
        Ok(PinnedTarget {
            host: ip.to_string(),
            addrs: vec![SocketAddr::new(ip, port)],
            url,
        })
    }

    async fn lookup_domain(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, NetGuardError> {
        let resolved =
            match tokio::time::timeout(DNS_TIMEOUT, tokio::net::lookup_host((host, port))).await {
                Ok(Ok(iter)) => iter,
                Ok(Err(_)) | Err(_) => return Err(NetGuardError::DnsFailed),
            };
        let mut addrs = Vec::new();
        for addr in resolved {
            if addrs.contains(&addr) {
                continue;
            }
            self.check_ip(addr.ip())?;
            addrs.push(addr);
        }
        if addrs.is_empty() {
            return Err(NetGuardError::DnsFailed);
        }
        Ok(addrs)
    }
}

/// Loopback the isolated harness may dial: 127.0.0.0/8 and ::1 only.
fn is_allowed_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback(),
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

/// Ranges is_forbidden_ip does not cover. ULA (fc00::/7, including fd00:ec2::254) is already
/// refused there.
fn is_additional_forbidden(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            // 192.0.0.0/24 IETF protocol assignments.
            // 192.0.2.0/24 TEST-NET-1, 198.51.100.0/24 TEST-NET-2, 203.0.113.0/24 TEST-NET-3.
            // 198.18.0.0/15 benchmarking.
            matches!(
                (a, b, c),
                (192, 0, 0) | (192, 0, 2) | (198, 51, 100) | (203, 0, 113)
            ) || (a == 198 && (b == 18 || b == 19))
        }
        IpAddr::V6(v6) => {
            // 2001:db8::/32 documentation.
            let [first, second, ..] = v6.segments();
            first == 0x2001 && second == 0x0db8
        }
    }
}

fn refuses_domain(domain: &str, allow_loopback: bool) -> bool {
    let name = domain.trim_end_matches('.');
    if name.eq_ignore_ascii_case("localhost") {
        return !allow_loopback;
    }
    [".localhost", ".internal", ".local"]
        .iter()
        .any(|suffix| ends_with_ignore_ascii_case(name, suffix))
}

fn ends_with_ignore_ascii_case(name: &str, suffix: &str) -> bool {
    let Some(tail) = name.get(name.len().saturating_sub(suffix.len())..) else {
        return false;
    };
    tail.len() == suffix.len() && tail.eq_ignore_ascii_case(suffix)
}

fn has_userinfo(raw: &str, url: &url::Url) -> bool {
    if !url.username().is_empty() || url.password().is_some() {
        return true;
    }
    let Some((_, rest)) = raw.split_once("://") else {
        return false;
    };
    rest.split(['/', '?', '#'])
        .next()
        .is_some_and(|authority| authority.contains('@'))
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

    use super::*;

    fn parse_ip(raw: &str) -> IpAddr {
        raw.parse().expect("ip literal")
    }

    fn https_literal(raw: &str) -> String {
        match parse_ip(raw) {
            IpAddr::V4(_) => format!("https://{raw}/"),
            IpAddr::V6(_) => format!("https://[{raw}]/"),
        }
    }

    const FORBIDDEN_LITERALS: &[&str] = &[
        "127.0.0.1",
        "10.0.0.1",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "0.0.0.0",
        "::1",
        "fe80::1",
        "fc00::1",
        "::ffff:127.0.0.1",
        "::ffff:169.254.169.254",
        "64:ff9b::7f00:1",
        "198.18.0.1",
        "192.0.2.1",
        "2001:db8::1",
        "224.0.0.1",
        "255.255.255.255",
    ];

    #[test]
    fn codes_are_stable_and_value_free() {
        let cases = [
            (
                NetGuardError::InvalidUrl,
                "invalid_url",
                "invalid webhook URL",
            ),
            (
                NetGuardError::SchemeNotAllowed,
                "scheme_not_allowed",
                "webhook URL scheme not allowed",
            ),
            (
                NetGuardError::CredentialsInUrl,
                "credentials_in_url",
                "webhook URL must not carry credentials",
            ),
            (
                NetGuardError::ForbiddenAddress,
                "ssrf_blocked",
                "webhook target resolves to a forbidden address",
            ),
            (
                NetGuardError::DnsFailed,
                "dns_failed",
                "webhook target DNS lookup failed",
            ),
            (
                NetGuardError::Downgrade,
                "redirect_downgrade",
                "webhook redirect downgrades https to http",
            ),
        ];
        for (error, code, display) in cases {
            assert_eq!(error.code(), code);
            let shown = error.to_string();
            assert_eq!(shown, display);
            assert!(!shown.contains("127.0.0.1"));
            assert!(!shown.contains("example.com"));
            assert!(!shown.contains("https://"));
        }
    }

    #[test]
    fn strict_refuses_http_userinfo_at_sign_and_bad_shape() {
        let guard = NetGuard::strict();
        assert_eq!(
            guard.validate_url("http://example.com/hook"),
            Err(NetGuardError::SchemeNotAllowed)
        );
        assert_eq!(
            guard.validate_url("ftp://example.com/hook"),
            Err(NetGuardError::SchemeNotAllowed)
        );
        for raw in [
            "https://user:pass@example.com/hook",
            "https://user@example.com/hook",
            "https://:pass@example.com/hook",
            "https://example.com@evil.example/hook",
            "https://@example.com/hook",
        ] {
            assert_eq!(
                guard.validate_url(raw),
                Err(NetGuardError::CredentialsInUrl),
                "{raw}"
            );
        }
        assert!(guard.validate_url("https://example.com/pa@th").is_ok());
        assert!(guard.validate_url("https://example.com/?q=@").is_ok());
        assert_eq!(guard.validate_url(""), Err(NetGuardError::InvalidUrl));
        assert_eq!(
            guard.validate_url("https://example.com/a b"),
            Err(NetGuardError::InvalidUrl)
        );
        assert_eq!(
            guard.validate_url("not a url"),
            Err(NetGuardError::InvalidUrl)
        );
        let mut newline = String::from("https://example.com/");
        newline.push(char::from(0x0a));
        assert_eq!(guard.validate_url(&newline), Err(NetGuardError::InvalidUrl));
        let mut control = String::from("https://example.com/");
        control.push(char::from(1));
        assert_eq!(guard.validate_url(&control), Err(NetGuardError::InvalidUrl));
    }

    #[test]
    fn strict_refuses_localhost_internal_and_local_names() {
        let guard = NetGuard::strict();
        for raw in [
            "https://localhost/hook",
            "https://localhost./hook",
            "https://LOCALHOST/hook",
            "https://foo.localhost/hook",
            "https://a.b.localhost/hook",
            "https://foo.internal/hook",
            "https://Foo.INTERNAL/hook",
            "https://printer.local/hook",
            "https://Foo.LOCAL/hook",
        ] {
            assert_eq!(
                guard.validate_url(raw),
                Err(NetGuardError::ForbiddenAddress),
                "{raw}"
            );
        }
        assert!(
            guard
                .validate_url("https://localhost.example.com/hook")
                .is_ok()
        );
        assert!(guard.validate_url("https://example.local.com/hook").is_ok());
        assert!(
            guard
                .validate_url("https://my.internal.example/hook")
                .is_ok()
        );
        assert!(guard.validate_url("https://notlocalhost/hook").is_ok());

        let loopback = NetGuard::isolated_test_loopback();
        assert!(loopback.validate_url("https://localhost/hook").is_ok());
        assert!(loopback.validate_url("http://localhost:8080/hook").is_ok());
        assert_eq!(
            loopback.validate_url("https://foo.localhost/hook"),
            Err(NetGuardError::ForbiddenAddress)
        );
        assert_eq!(
            loopback.validate_url("http://foo.internal/hook"),
            Err(NetGuardError::ForbiddenAddress)
        );
        assert_eq!(
            loopback.validate_url("http://printer.local/hook"),
            Err(NetGuardError::ForbiddenAddress)
        );
    }

    #[test]
    fn strict_refuses_forbidden_literals_and_accepts_public() {
        let guard = NetGuard::strict();
        for raw in FORBIDDEN_LITERALS {
            assert_eq!(
                guard.check_ip(parse_ip(raw)),
                Err(NetGuardError::ForbiddenAddress),
                "{raw}"
            );
            let url = https_literal(raw);
            assert_eq!(
                guard.validate_url(&url),
                Err(NetGuardError::ForbiddenAddress),
                "{url}"
            );
        }
        for raw in [
            "192.0.0.1",
            "192.0.0.255",
            "192.0.2.255",
            "198.18.0.0",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "fd00:ec2::254",
            "2001:db8:ffff::1",
        ] {
            assert_eq!(
                guard.check_ip(parse_ip(raw)),
                Err(NetGuardError::ForbiddenAddress),
                "{raw}"
            );
        }
        assert_eq!(guard.check_ip(parse_ip("1.1.1.1")), Ok(()));
        assert_eq!(guard.check_ip(parse_ip("2606:4700:4700::1111")), Ok(()));
        assert_eq!(guard.check_ip(parse_ip("192.0.1.1")), Ok(()));
        assert_eq!(guard.check_ip(parse_ip("198.17.255.255")), Ok(()));
        assert_eq!(guard.check_ip(parse_ip("2001:db9::1")), Ok(()));
        assert!(guard.validate_url("https://1.1.1.1/hook").is_ok());
        assert!(
            guard
                .validate_url("https://[2606:4700:4700::1111]/hook")
                .is_ok()
        );

        let loopback = NetGuard::isolated_test_loopback();
        assert_eq!(loopback.check_ip(parse_ip("127.0.0.1")), Ok(()));
        assert_eq!(loopback.check_ip(parse_ip("127.255.255.254")), Ok(()));
        assert_eq!(loopback.check_ip(parse_ip("::1")), Ok(()));
        for raw in [
            "10.0.0.1",
            "169.254.169.254",
            "192.168.0.1",
            "::ffff:127.0.0.1",
            "0.0.0.0",
        ] {
            assert_eq!(
                loopback.check_ip(parse_ip(raw)),
                Err(NetGuardError::ForbiddenAddress),
                "{raw}"
            );
        }
    }

    #[tokio::test]
    async fn strict_resolve_refuses_loopback_literal_and_localhost_without_dns() {
        let guard = NetGuard::strict();
        let literal = url::Url::parse("https://127.0.0.1/").expect("url");
        assert_eq!(
            guard.resolve(&literal).await,
            Err(NetGuardError::ForbiddenAddress)
        );
        let localhost = url::Url::parse("https://localhost/hook").expect("url");
        assert_eq!(
            guard.resolve(&localhost).await,
            Err(NetGuardError::ForbiddenAddress)
        );
        let public = guard
            .validate_url("https://[2606:4700:4700::1111]/v#drop")
            .expect("public literal");
        assert!(public.fragment().is_none());
        let pinned = guard.resolve(&public).await.expect("pin");
        assert_eq!(pinned.host, "2606:4700:4700::1111");
        assert!(!pinned.host.contains('['));
        assert_eq!(
            pinned.addrs,
            vec![SocketAddr::new(
                IpAddr::V6(Ipv6Addr::new(0x2606, 0x4700, 0x4700, 0, 0, 0, 0, 0x1111)),
                443
            )]
        );
    }

    #[tokio::test]
    async fn isolated_loopback_resolves_http_loopback_and_still_refuses_private() {
        let guard = NetGuard::isolated_test_loopback();
        let url = guard
            .validate_url("http://127.0.0.1:8080/x")
            .expect("loopback http");
        assert_eq!(url.as_str(), "http://127.0.0.1:8080/x");
        let pinned = guard.resolve(&url).await.expect("pin");
        assert_eq!(pinned.host, "127.0.0.1");
        assert_eq!(
            pinned.addrs,
            vec![SocketAddr::new(
                IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
                8080
            )]
        );
        for raw in [
            "http://10.0.0.1/",
            "http://169.254.169.254/",
            "http://192.168.0.1/",
        ] {
            assert_eq!(
                guard.validate_url(raw),
                Err(NetGuardError::ForbiddenAddress),
                "{raw}"
            );
            let parsed = url::Url::parse(raw).expect("url");
            assert_eq!(
                guard.resolve(&parsed).await,
                Err(NetGuardError::ForbiddenAddress),
                "{raw}"
            );
        }
    }

    #[test]
    fn redirects_join_downgrade_and_metadata() {
        let base = url::Url::parse("https://example.com/a/b").expect("base");
        let guard = NetGuard::strict();
        let joined = guard.validate_redirect(&base, "c").expect("relative");
        assert_eq!(joined.as_str(), "https://example.com/a/c");
        let rooted = guard.validate_redirect(&base, "/z#frag").expect("rooted");
        assert_eq!(rooted.as_str(), "https://example.com/z");
        assert!(rooted.fragment().is_none());

        assert_eq!(
            guard.validate_redirect(&base, "http://example.com/a/c"),
            Err(NetGuardError::Downgrade)
        );
        let loopback = NetGuard::isolated_test_loopback();
        assert_eq!(
            loopback.validate_redirect(&base, "http://example.com/x"),
            Err(NetGuardError::Downgrade)
        );
        for policy in [NetGuard::strict(), NetGuard::isolated_test_loopback()] {
            assert_eq!(
                policy.validate_redirect(&base, "http://169.254.169.254/"),
                Err(NetGuardError::ForbiddenAddress)
            );
        }
        let http_base = url::Url::parse("http://127.0.0.1:8080/x").expect("http base");
        assert_eq!(
            loopback.validate_redirect(&http_base, "http://10.0.0.1/secret"),
            Err(NetGuardError::ForbiddenAddress)
        );
        assert_eq!(
            guard.validate_redirect(&base, "http://[::"),
            Err(NetGuardError::InvalidUrl)
        );
    }

    #[test]
    fn fragment_is_stripped_and_overlong_url_is_refused() {
        let guard = NetGuard::strict();
        let url = guard
            .validate_url("https://example.com/a/b?q=1#section")
            .expect("url");
        assert!(url.fragment().is_none());
        assert_eq!(url.as_str(), "https://example.com/a/b?q=1");

        let prefix = "https://example.com/";
        let mut exact = prefix.to_owned();
        exact.push_str(&"a".repeat(MAX_URL_BYTES - prefix.len()));
        assert_eq!(exact.len(), MAX_URL_BYTES);
        assert!(guard.validate_url(&exact).is_ok());
        exact.push('b');
        assert_eq!(guard.validate_url(&exact), Err(NetGuardError::InvalidUrl));
    }
}
