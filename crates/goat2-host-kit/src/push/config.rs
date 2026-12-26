use serde::Deserialize;
use std::{path::Path, time::Duration};

pub fn validate_base_url(s: &str) -> Option<String> {
    let authority = s.split_once("://")?.1.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    let url = url::Url::parse(s).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let host = url.host()?;
    let loopback = match host {
        url::Host::Domain(d) => d.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    };
    if url.scheme() != "https" && !(url.scheme() == "http" && loopback) {
        return None;
    }
    Some(s.strip_suffix('/').unwrap_or(s).to_owned())
}

pub struct PushRelayConfig {
    pub base_url: String,
    pub account_override: Option<String>,
    pub suppress_window: Duration,
    /// Whether phones that hold a key get sealed pushes (sealV1Enabled: on unless the file turns it off).
    pub seal_v1_enabled: bool,
}

impl std::fmt::Debug for PushRelayConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PushRelayConfig")
            .field("base_url", &self.base_url)
            .field("account_override_set", &self.account_override.is_some())
            .field("suppress_window", &self.suppress_window)
            .field("seal_v1_enabled", &self.seal_v1_enabled)
            .finish()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    base_url: String,
    account_id: Option<String>,
    desktop_active_suppress_secs: Option<u64>,
    seal_v1_enabled: Option<bool>,
}

impl PushRelayConfig {
    pub fn load(data_dir: &Path) -> Option<Self> {
        let c: Config =
            serde_json::from_slice(&std::fs::read(data_dir.join("push-relay.json")).ok()?).ok()?;
        Some(Self {
            base_url: validate_base_url(&c.base_url)?,
            account_override: c.account_id,
            suppress_window: Duration::from_secs(
                c.desktop_active_suppress_secs
                    .unwrap_or(crate::presence::DESKTOP_ACTIVE_SUPPRESS_SECS),
            ),
            seal_v1_enabled: c.seal_v1_enabled.unwrap_or(true),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_redacts_account_override() {
        let c = PushRelayConfig {
            base_url: "https://example.com".into(),
            account_override: Some("privateaccount".into()),
            suppress_window: Duration::ZERO,
            seal_v1_enabled: true,
        };
        let debug = format!("{c:?}");
        assert!(!debug.contains("privateaccount"));
        assert!(debug.contains("true"));
    }

    #[test]
    fn urls() {
        for (s, want) in [
            ("https://example.com/path/", "https://example.com/path"),
            (" https://example.com/ ", "https://example.com"),
            ("http://localhost:23/", "http://localhost:23"),
            ("http://127.2.3.4", "http://127.2.3.4"),
            ("http://[::1]", "http://[::1]"),
        ] {
            assert_eq!(validate_base_url(s).as_deref(), Some(want), "{s}");
        }
        for s in [
            "http://example.com",
            "https://user@host",
            "https://@host",
            "https://host/?x",
            "https://host/#x",
            "https://",
            "https://example.com//",
            "https://example.com\n",
            "https://example.com\\path",
            "https://example.com/a b",
        ] {
            assert!(validate_base_url(s).is_none(), "{s}");
        }
    }
}
