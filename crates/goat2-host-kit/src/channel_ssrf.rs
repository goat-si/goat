//! Layer 1 SSRF & URL/size guards for direct zero-egress bot channel attachment downloads
//! (Slack, Discord, Telegram).
//!
//! Pure network-safety invariants that lower crates (`goat2-host-channels`, `goat2-host-ports`)
//! share without introducing upward dependencies.

use std::net::{IpAddr, SocketAddr};

/// Maximum single channel attachment size in bytes (20 MiB).
pub const CHANNEL_ATTACHMENT_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// Maximum number of attachments processed from a single inbound channel message.
pub const CHANNEL_ATTACHMENT_MAX_FILES_PER_MSG: usize = 10;
/// Maximum cumulative attachment bytes processed from a single inbound channel message (50 MiB).
pub const CHANNEL_ATTACHMENT_MAX_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
/// Maximum manual redirect hops permitted while downloading a channel attachment.
pub const CHANNEL_ATTACHMENT_MAX_REDIRECTS: usize = 3;
/// Automatic HTTP client redirect following is always disabled (redirects are validated manually).
pub const CHANNEL_ATTACHMENT_FOLLOW_REDIRECTS: bool = false;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentUrlError {
    InvalidUrl,
    DisallowedUrl,
    TooLarge,
    DnsLookupFailed,
    ForbiddenIp(IpAddr),
}

impl std::fmt::Display for AttachmentUrlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidUrl => write!(f, "InvalidUrl"),
            Self::DisallowedUrl => write!(f, "DisallowedUrl"),
            Self::TooLarge => write!(f, "TooLarge"),
            Self::DnsLookupFailed => write!(f, "DnsLookupFailed"),
            Self::ForbiddenIp(ip) => write!(f, "ForbiddenIp({ip})"),
        }
    }
}

impl std::error::Error for AttachmentUrlError {}

/// Returns `true` when `ip` is not a globally routable unicast address safe for outbound CDN
/// fetches: loopback, RFC1918 private, link-local, CGNAT (`100.64.0.0/10`), `0.0.0.0/8`,
/// multicast, broadcast/reserved (`240.0.0.0/4`), IPv6 unique-local (`fc00::/7`), IPv6 link-local
/// (`fe80::/10`), deprecated site-local (`fec0::/10`), NAT64 well-known/local prefixes, and
/// IPv4-mapped/compatible IPv6 (`::ffff:0:0/96`, `::0.0.0.0/96`).
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            o[0] == 0
                || v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_multicast()
                || v.is_broadcast()
                || (o[0] == 100 && (64..=127).contains(&o[1]))
                || o[0] >= 240
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            v.to_ipv4_mapped().is_some()
                || v.is_loopback()
                || v.is_unspecified()
                || v.is_multicast()
                || (s[0] & 0xfe00 == 0xfc00) // fc00::/7 unique local
                || (s[0] & 0xffc0 == 0xfe80) // fe80::/10 link-local
                || (s[0] & 0xffc0 == 0xfec0) // fec0::/10 deprecated site-local
                || (s[0] == 0 && s[1] == 0 && s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0) // ::/96 IPv4-compatible / loopback / unspecified
                || (s[0] == 0x0064 && s[1] == 0xff9b && ((s[2] == 0 && s[3] == 0 && s[4] == 0 && s[5] == 0) || s[2] == 1))
        }
    }
}

fn is_valid_dns_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && label
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            && label
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

fn is_subdomain_of(host: &str, base: &str) -> bool {
    host.strip_suffix(base)
        .is_some_and(|prefix| prefix.len() > 1 && prefix.ends_with('.'))
}

/// Validates that `value` is a strictly HTTPS, default-port (443), credential-free URL pointing
/// at an exact platform CDN allowlist host for `channel_kind`.
///
/// Platform allowlists:
/// - `"slack"`: `files.slack.com`, `files-origin.slack.com`, `*.slack-files.com`, `*.slack.com`
/// - `"discord"`: `cdn.discordapp.com`, `media.discordapp.net`
/// - `"telegram"`: `api.telegram.org` with normalized path starting with `/file/bot`
pub fn validate_channel_attachment_url(
    channel_kind: &str,
    value: &str,
) -> Result<url::Url, AttachmentUrlError> {
    if value.is_empty() || value.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(AttachmentUrlError::InvalidUrl);
    }
    let url = url::Url::parse(value).map_err(|_| AttachmentUrlError::InvalidUrl)?;
    let authority = value
        .split_once("://")
        .map(|(_, tail)| tail.split(['/', '?', '#']).next().unwrap_or(""));
    if authority.is_none_or(|a| a.contains('@'))
        || url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return Err(AttachmentUrlError::DisallowedUrl);
    }
    let Some(url::Host::Domain(host)) = url.host() else {
        return Err(AttachmentUrlError::DisallowedUrl);
    };
    if !is_valid_dns_hostname(host) {
        return Err(AttachmentUrlError::DisallowedUrl);
    }
    let allowed = match channel_kind {
        "slack" => {
            host == "files.slack.com"
                || host == "files-origin.slack.com"
                || is_subdomain_of(host, "slack-files.com")
                || is_subdomain_of(host, "slack.com")
        }
        "discord" => host == "cdn.discordapp.com" || host == "media.discordapp.net",
        "telegram" => host == "api.telegram.org" && url.path().starts_with("/file/bot"),
        _ => false,
    };
    if !allowed {
        return Err(AttachmentUrlError::DisallowedUrl);
    }
    Ok(url)
}

/// Checks that a single attachment byte length does not exceed [`CHANNEL_ATTACHMENT_MAX_BYTES`].
pub fn check_channel_attachment_size(len: u64) -> Result<(), AttachmentUrlError> {
    if len <= CHANNEL_ATTACHMENT_MAX_BYTES {
        Ok(())
    } else {
        Err(AttachmentUrlError::TooLarge)
    }
}

/// Validates a non-empty list of resolved socket addresses, failing closed if ANY address is
/// forbidden by [`is_forbidden_ip`].
pub fn validate_resolved_addrs(addrs: &[SocketAddr]) -> Result<(), AttachmentUrlError> {
    if addrs.is_empty() {
        return Err(AttachmentUrlError::DnsLookupFailed);
    }
    for addr in addrs {
        if is_forbidden_ip(addr.ip()) {
            return Err(AttachmentUrlError::ForbiddenIp(addr.ip()));
        }
    }
    Ok(())
}

/// Resolves `host:port` via system DNS (`tokio::net::lookup_host`) and rejects the lookup if DNS
/// fails, returns zero addresses, or **any** resolved IP is forbidden by [`is_forbidden_ip`].
///
/// Callers pin the returned addresses directly onto `reqwest::ClientBuilder::resolve_to_addrs`
/// so a subsequent DNS rebinding record cannot redirect the TCP connection to a private IP.
pub async fn resolve_and_validate_channel_host(
    host: &str,
    port: u16,
) -> Result<Vec<SocketAddr>, AttachmentUrlError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return if is_forbidden_ip(ip) {
            Err(AttachmentUrlError::ForbiddenIp(ip))
        } else {
            Err(AttachmentUrlError::DisallowedUrl)
        };
    }
    if !is_valid_dns_hostname(host) {
        return Err(AttachmentUrlError::DisallowedUrl);
    }
    let resolved = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| AttachmentUrlError::DnsLookupFailed)?;
    let addrs: Vec<SocketAddr> = resolved.collect();
    validate_resolved_addrs(&addrs)?;
    Ok(addrs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, Ipv6Addr};

    #[test]
    fn forbidden_ip_blocks_all_non_global_ranges() {
        let forbidden: Vec<IpAddr> = vec![
            // Loopback
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(127, 255, 255, 254)),
            IpAddr::V6(Ipv6Addr::LOCALHOST),
            // RFC1918
            IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(172, 31, 255, 254)),
            IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
            // Link-local & AWS IMDS
            IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
            "fe80::1".parse().unwrap(),
            "febf::1".parse().unwrap(),
            // CGNAT 100.64.0.0/10
            IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(100, 127, 255, 254)),
            // 0.0.0.0/8 unspecified/this-network
            IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
            IpAddr::V4(Ipv4Addr::new(0, 1, 2, 3)),
            IpAddr::V6(Ipv6Addr::UNSPECIFIED),
            // Multicast & broadcast/reserved
            IpAddr::V4(Ipv4Addr::new(224, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(239, 255, 255, 255)),
            IpAddr::V4(Ipv4Addr::new(240, 0, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(255, 255, 255, 255)),
            "ff02::1".parse().unwrap(),
            // IPv6 unique local fc00::/7
            "fc00::1".parse().unwrap(),
            "fd00:ec2::254".parse().unwrap(),
            // IPv4-mapped IPv6 ::ffff:0:0/96 (both private and public mapped)
            "::ffff:127.0.0.1".parse().unwrap(),
            "::ffff:10.0.0.1".parse().unwrap(),
            "::ffff:169.254.169.254".parse().unwrap(),
            "::ffff:8.8.8.8".parse().unwrap(),
            // IPv4-compatible IPv6 ::a.b.c.d
            "::127.0.0.1".parse().unwrap(),
            // NAT64
            "64:ff9b::127.0.0.1".parse().unwrap(),
        ];
        for ip in forbidden {
            assert!(is_forbidden_ip(ip), "expected forbidden IP: {ip}");
        }

        let allowed: Vec<IpAddr> = vec![
            IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
            IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
            IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)),
            IpAddr::V4(Ipv4Addr::new(100, 63, 255, 255)),
            IpAddr::V4(Ipv4Addr::new(100, 128, 0, 1)),
            IpAddr::V4(Ipv4Addr::new(172, 15, 255, 255)),
            IpAddr::V4(Ipv4Addr::new(172, 32, 0, 1)),
            "2606:2800:220:1:248:1893:25c8:1946".parse().unwrap(),
        ];
        for ip in allowed {
            assert!(!is_forbidden_ip(ip), "expected allowed public IP: {ip}");
        }
    }

    #[test]
    fn platform_allowlists_enforce_https_host_port_and_paths() {
        // Slack allowed
        for ok in [
            "https://files.slack.com/files-pri/T1-F1/download/a.png",
            "https://files.slack.com:443/files-pri/T1-F1/download/a.png",
            "https://files-origin.slack.com/files-pri/T1-F1/a.png",
            "https://edge.slack-files.com/abc/a.png",
            "https://cdn.files.slack.com/a.png",
        ] {
            assert!(
                validate_channel_attachment_url("slack", ok).is_ok(),
                "expected slack ok: {ok}"
            );
        }
        // Slack rejected
        for bad in [
            "http://files.slack.com/a.png",
            "https://slack.com/a.png",
            "https://slack-files.com/a.png",
            "https://evilslack.com/a.png",
            "https://files.slack.com.evil.com/a.png",
            "https://files.slack.com./a.png",
            "https://files.slack.com:444/a.png",
            "https://user@files.slack.com/a.png",
            "https://user:pass@files.slack.com/a.png",
            "https://127.0.0.1/a.png",
            "https://[::1]/a.png",
            "https://cdn.discordapp.com/attachments/1/2/a.png",
        ] {
            assert!(
                validate_channel_attachment_url("slack", bad).is_err(),
                "expected slack err: {bad}"
            );
        }

        // Discord allowed
        for ok in [
            "https://cdn.discordapp.com/attachments/123/456/img.png",
            "https://media.discordapp.net/attachments/123/456/img.png",
        ] {
            assert!(
                validate_channel_attachment_url("discord", ok).is_ok(),
                "expected discord ok: {ok}"
            );
        }
        // Discord rejected
        for bad in [
            "http://cdn.discordapp.com/attachments/1/2/a.png",
            "https://evil.cdn.discordapp.com/attachments/1/2/a.png",
            "https://discord.com/api/v10/users/@me",
            "https://cdn.discordapp.com:8443/attachments/1/2/a.png",
        ] {
            assert!(
                validate_channel_attachment_url("discord", bad).is_err(),
                "expected discord err: {bad}"
            );
        }

        // Telegram allowed
        assert!(
            validate_channel_attachment_url(
                "telegram",
                "https://api.telegram.org/file/bot12345:ABC/photos/file_0.jpg"
            )
            .is_ok()
        );
        // Telegram rejected (non-/file/bot paths, traversal, wrong host, HTTP)
        for bad in [
            "http://api.telegram.org/file/bot123/a.jpg",
            "https://api.telegram.org/bot123/getMe",
            "https://api.telegram.org/file/bot123/../../bot123/getMe",
            "https://cdn.telegram.org/file/bot123/a.jpg",
            "https://api.telegram.org:444/file/bot123/a.jpg",
        ] {
            assert!(
                validate_channel_attachment_url("telegram", bad).is_err(),
                "expected telegram err: {bad}"
            );
        }

        // Unknown platform
        assert!(
            validate_channel_attachment_url("unknown", "https://files.slack.com/a.png").is_err()
        );
    }

    #[test]
    fn size_and_resolved_addrs_checks() {
        assert!(check_channel_attachment_size(CHANNEL_ATTACHMENT_MAX_BYTES).is_ok());
        assert_eq!(
            check_channel_attachment_size(CHANNEL_ATTACHMENT_MAX_BYTES + 1),
            Err(AttachmentUrlError::TooLarge)
        );
        assert_eq!(
            validate_resolved_addrs(&[]),
            Err(AttachmentUrlError::DnsLookupFailed)
        );
        let pub_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34)), 443);
        let priv_addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5)), 443);
        assert!(validate_resolved_addrs(&[pub_addr]).is_ok());
        // Must reject if ANY resolved IP is forbidden even when mixed with a public IP.
        assert_eq!(
            validate_resolved_addrs(&[pub_addr, priv_addr]),
            Err(AttachmentUrlError::ForbiddenIp(priv_addr.ip()))
        );
    }

    #[tokio::test]
    async fn resolve_and_validate_rejects_localhost_and_ip_literals() {
        let localhost_res = resolve_and_validate_channel_host("localhost", 443).await;
        assert!(
            matches!(localhost_res, Err(AttachmentUrlError::ForbiddenIp(ip)) if is_forbidden_ip(ip)),
            "expected ForbiddenIp for localhost, got {localhost_res:?}"
        );
        assert_eq!(
            resolve_and_validate_channel_host("127.0.0.1", 443).await,
            Err(AttachmentUrlError::ForbiddenIp(IpAddr::V4(
                Ipv4Addr::LOCALHOST
            )))
        );
        assert_eq!(
            resolve_and_validate_channel_host("8.8.8.8", 443).await,
            Err(AttachmentUrlError::DisallowedUrl)
        );
    }
}
