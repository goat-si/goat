//! Blocked browser hosts (Track 6A-2): hosts a person forbids agent browser tabs to reach.
//!
//! Normalization follows v1 `normalizeBlockedBrowserHost` (packages/v1/contracts/src/blockedBrowserHosts.ts:5-19): a
//! bare host with an optional port, no scheme, path, user info, query or fragment, reduced to the WHATWG URL hostname
//! (lowercase, IDNA, IPv4 forms canonical, IPv6 bracketed) without a trailing dot. Matching follows GOAT 1
//! `isBlockedBrowserUrl` (packages/shared/src/preview.ts:12-25 on dev): a listed name blocks itself and every
//! subdomain; an IP literal blocks only itself; ports never matter. Electron's egress guard
//! (apps/desktop/src/preview/automation/blockedHosts.ts) and the Rust DirectCDP backend
//! (crates/goat2-host-screen/src/direct_cdp/) apply the same rule to every request an agent tab makes.

use serde::{Deserialize, Deserializer, de};

/// Most hosts the list may hold.
pub const MAX_BLOCKED_BROWSER_HOSTS: usize = 256;

/// The canonical form of one entry, or None when it is not a bare host (with optional port).
pub fn normalize(value: &str) -> Option<String> {
    let input = value.trim();
    if input.is_empty()
        || input
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '/' | '@' | '?' | '#' | '\\'))
    {
        return None;
    }
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let shape_ok = if let Some(rest) = input.strip_prefix('[') {
        let (inside, after) = rest.split_once(']')?;
        !inside.is_empty()
            && inside
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            && (after.is_empty() || after.strip_prefix(':').is_some_and(digits))
    } else {
        match input.split_once(':') {
            None => true,
            Some((name, port)) => !name.is_empty() && digits(port),
        }
    };
    if !shape_ok {
        return None;
    }
    let url = url::Url::parse(&format!("http://{input}/")).ok()?;
    let host = url.host_str()?.trim_end_matches('.');
    (!host.is_empty()).then(|| host.to_owned())
}

fn is_ip_entry(entry: &str) -> bool {
    entry.starts_with('[') || entry.parse::<std::net::Ipv4Addr>().is_ok()
}

/// Whether a URL hostname (as `url::Url::host_str` gives it) is blocked by `hosts` (normalized entries).
pub fn host_is_blocked(host: &str, hosts: &[String]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    !host.is_empty()
        && hosts.iter().any(|entry| {
            host == *entry
                || (!is_ip_entry(entry)
                    && host.len() > entry.len()
                    && host.ends_with(entry.as_str())
                    && host.as_bytes()[host.len() - entry.len() - 1] == b'.')
        })
}

/// Whether a URL an agent tab would load is blocked. blob: URLs are judged by their origin; URLs without a host
/// (about:, data:) are not blocked; an unparseable URL with a non-empty list is treated as blocked (fail closed).
pub fn url_is_blocked(url: &str, hosts: &[String]) -> bool {
    if hosts.is_empty() {
        return false;
    }
    match url::Url::parse(url) {
        Ok(parsed) if parsed.scheme() == "blob" => url_is_blocked(parsed.path(), hosts),
        Ok(parsed) => parsed.host_str().is_some_and(|h| host_is_blocked(h, hosts)),
        Err(_) => true,
    }
}

/// The list an `update_settings` writes: every entry must normalize; repeats collapse; at most
/// [MAX_BLOCKED_BROWSER_HOSTS]. The error names no entry.
pub fn clean(hosts: Vec<String>) -> Result<Vec<String>, &'static str> {
    let mut out: Vec<String> = Vec::new();
    for host in hosts {
        let host = normalize(&host)
            .ok_or("blocked browser hosts hold an entry that is not a host name")?;
        if !out.contains(&host) {
            out.push(host);
        }
    }
    if out.len() > MAX_BLOCKED_BROWSER_HOSTS {
        return Err("blocked browser hosts list more than 256 hosts");
    }
    Ok(out)
}

/// For [crate::HostSettings::blocked_browser_hosts] (settings file and host frames). Strict like [clean]: a list
/// that cannot be kept whole is never trimmed (a dropped host would become reachable); the settings file then cannot
/// be read, and the host turns agent browser access off until a person fixes it (goat2-host-kit settings).
pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    clean(Vec::<String>::deserialize(d)?).map_err(de::Error::custom)
}

/// For the `update_settings` field: absent stays absent, null and invalid entries are refused.
pub fn deserialize_present<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<String>>, D::Error> {
    clean(Vec::<String>::deserialize(d)?)
        .map(Some)
        .map_err(de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn normalizes_like_v1() {
        assert_eq!(normalize(" Example.COM. ").as_deref(), Some("example.com"));
        assert_eq!(
            normalize("example.com:8443").as_deref(),
            Some("example.com")
        );
        assert_eq!(normalize("[::1]:80").as_deref(), Some("[::1]"));
        assert_eq!(normalize("0x7f.1").as_deref(), Some("127.0.0.1"));
        assert_eq!(normalize("bücher.de").as_deref(), Some("xn--bcher-kva.de"));
        for bad in [
            "",
            "  ",
            "https://example.com",
            "example.com/path",
            "user@example.com",
            "a b",
            "example.com:x",
            "[zz::1]",
            "example.com?q",
            "a\\b",
        ] {
            assert_eq!(normalize(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn matches_host_and_subdomains_but_ip_literals_exactly() {
        let hosts = list(&["example.com", "10.0.0.5", "[::1]"]);
        assert!(url_is_blocked("https://example.com/a", &hosts));
        assert!(url_is_blocked("https://WWW.Example.com.:8443/a", &hosts));
        assert!(url_is_blocked("wss://deep.api.example.com/socket", &hosts));
        assert!(!url_is_blocked("https://notexample.com/", &hosts));
        assert!(!url_is_blocked("https://example.com.evil.net/", &hosts));
        assert!(url_is_blocked("http://10.0.0.5:3000/", &hosts));
        assert!(!url_is_blocked("http://10.0.0.50/", &hosts));
        assert!(url_is_blocked("http://[::1]:5173/", &hosts));
        assert!(!url_is_blocked("about:blank", &hosts));
        assert!(!url_is_blocked("data:text/html,hi", &hosts));
        assert!(url_is_blocked(
            "blob:https://www.example.com/0b7e-uuid",
            &hosts
        ));
        assert!(!url_is_blocked("blob:https://other.org/0b7e-uuid", &hosts));
        assert!(
            url_is_blocked("not a url", &hosts),
            "unparseable fails closed"
        );
        assert!(
            !url_is_blocked("not a url", &[]),
            "an empty list blocks nothing"
        );
    }

    #[test]
    fn clean_refuses_invalid_entries_and_overlong_lists() {
        assert_eq!(
            clean(list(&["A.com", "a.com:1", "b.org"])).unwrap(),
            list(&["a.com", "b.org"])
        );
        assert!(clean(list(&["a.com", "http://b.org"])).is_err());
        let many: Vec<String> = (0..300).map(|i| format!("h{i}.example")).collect();
        assert!(clean(many).is_err());
        let file = serde_json::json!({"version": 1, "settings": {"blockedBrowserHosts": ["ok.dev", "http://x"]}});
        assert!(
            serde_json::from_value::<crate::HostSettingsFile>(file).is_err(),
            "a bad entry is never dropped"
        );
    }
}
