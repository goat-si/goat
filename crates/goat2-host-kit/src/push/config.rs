use serde::Deserialize;
use std::{
    io::{ErrorKind, Read},
    path::Path,
    time::Duration,
};

/// Environment variable overriding or disabling the host push relay base URL.
/// Empty or `0`/`off`/`false`/`none` (case-insensitive) disables push delivery.
pub const PUSH_RELAY_URL_ENV: &str = "GOAT2_PUSH_RELAY_URL";

const MAX_CONFIG_FILE_BYTES: usize = 64 * 1024;

pub fn validate_base_url(s: &str) -> Option<String> {
    if s.bytes().any(|b| b.is_ascii_control()) {
        return None;
    }
    let s = s.trim();
    if s.is_empty() || s.bytes().any(|b| b.is_ascii_whitespace() || b == b'\\') || s.ends_with("//")
    {
        return None;
    }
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

#[derive(Default)]
enum BaseUrlField {
    #[default]
    Missing,
    Disabled,
    Value(String),
}

fn deserialize_base_url<'de, D>(deserializer: D) -> Result<BaseUrlField, D::Error>
where
    D: serde::Deserializer<'de>,
{
    match Option::<String>::deserialize(deserializer)? {
        None => Ok(BaseUrlField::Disabled),
        Some(s) if s.trim().is_empty() => Ok(BaseUrlField::Disabled),
        Some(s) => Ok(BaseUrlField::Value(s)),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    #[serde(default, deserialize_with = "deserialize_base_url")]
    base_url: BaseUrlField,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    desktop_active_suppress_secs: Option<u64>,
    #[serde(default)]
    seal_v1_enabled: Option<bool>,
}

fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, &'static str> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("read_error"),
    };
    let mut bytes = Vec::new();
    file.take((MAX_CONFIG_FILE_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| "read_error")?;
    if bytes.len() > MAX_CONFIG_FILE_BYTES {
        return Err("oversized");
    }
    Ok(Some(bytes))
}

fn is_disabled_env_value(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "off" | "false" | "none"
    )
}

impl PushRelayConfig {
    /// Reads `push-relay.json` only (no environment override or default fallback).
    pub fn load(data_dir: &Path) -> Option<Self> {
        Self::resolve(data_dir, None, || None)
    }

    /// Resolves push relay configuration from `GOAT2_PUSH_RELAY_URL`, `push-relay.json`, or `default_base_url`.
    /// Fails closed on non-UTF8 env values, malformed/unreadable config files, or invalid URLs.
    pub fn load_with_default(
        data_dir: &Path,
        default_base_url: impl FnOnce() -> Option<String>,
    ) -> Option<Self> {
        match std::env::var(PUSH_RELAY_URL_ENV) {
            Ok(raw) => Self::resolve(data_dir, Some(&raw), default_base_url),
            Err(std::env::VarError::NotPresent) => Self::resolve(data_dir, None, default_base_url),
            Err(std::env::VarError::NotUnicode(_)) => {
                tracing::warn!(reason = "non_utf8_env", "ignoring push relay config");
                None
            }
        }
    }

    /// Pure resolution helper taking an explicit environment override so tests stay parallel-safe.
    pub fn resolve(
        data_dir: &Path,
        env_override: Option<&str>,
        default_base_url: impl FnOnce() -> Option<String>,
    ) -> Option<Self> {
        let env_url = match env_override {
            Some(raw) if is_disabled_env_value(raw) => return None,
            Some(raw) => match validate_base_url(raw) {
                Some(url) => Some(url),
                None => {
                    tracing::warn!(reason = "invalid_env_url", "ignoring push relay config");
                    return None;
                }
            },
            None => None,
        };

        let file = match read_bounded(&data_dir.join("push-relay.json")) {
            Ok(None) => None,
            Ok(Some(bytes)) => match serde_json::from_slice::<Config>(&bytes) {
                Ok(c) => Some(c),
                Err(_) => {
                    tracing::warn!(reason = "invalid_json", "ignoring push relay config");
                    return None;
                }
            },
            Err(reason) => {
                tracing::warn!(reason, "ignoring push relay config");
                return None;
            }
        };

        let base_url = if let Some(url) = env_url {
            url
        } else if let Some(ref c) = file {
            if c.enabled == Some(false) {
                return None;
            }
            match &c.base_url {
                BaseUrlField::Disabled => return None,
                BaseUrlField::Value(raw) => match validate_base_url(raw) {
                    Some(url) => url,
                    None => {
                        tracing::warn!(reason = "invalid_url", "ignoring push relay config");
                        return None;
                    }
                },
                BaseUrlField::Missing => validate_base_url(&default_base_url()?)?,
            }
        } else {
            validate_base_url(&default_base_url()?)?
        };

        Some(Self {
            base_url,
            account_override: file.as_ref().and_then(|c| c.account_id.clone()),
            suppress_window: Duration::from_secs(
                file.as_ref()
                    .and_then(|c| c.desktop_active_suppress_secs)
                    .unwrap_or(crate::presence::DESKTOP_ACTIVE_SUPPRESS_SECS),
            ),
            seal_v1_enabled: file
                .as_ref()
                .and_then(|c| c.seal_v1_enabled)
                .unwrap_or(true),
        })
    }

    /// Re-validates push relay policy against the expected startup relay URL and account override
    /// before loading Pen credentials, closing runtime opt-out/private-relay credential-leak windows.
    pub fn load_guarded_credentials(
        data_dir: &Path,
        pen_home: &Path,
        expected_base_url: &str,
        expected_account_override: Option<&str>,
        default_base_url: impl FnOnce() -> Option<String>,
    ) -> Result<super::credentials::PushCredentials, super::credentials::CredError> {
        let Some(cur) = Self::load_with_default(data_dir, default_base_url) else {
            return Err(super::credentials::CredError::Read);
        };
        if cur.base_url != expected_base_url
            || cur.account_override.as_deref() != expected_account_override
        {
            return Err(super::credentials::CredError::Read);
        }
        super::credentials::load(pen_home, expected_account_override)
    }
}

/// Derives the channel's primary dedicated Pen push relay URL (`allowed_relays[0]`) when the
/// Pen node is neither left nor marked down, matches `expected_channel` if a `channel` record
/// exists, and `pen/config.json` allows the default public relay.
pub fn default_pen_push_relay(
    pen_home: &Path,
    allowed_relays: &[String],
    expected_channel: &str,
) -> Option<String> {
    if pen_home.join("left").exists() || pen_home.join("down").exists() {
        return None;
    }
    match read_bounded(&pen_home.join("channel")) {
        Ok(None) => {}
        Ok(Some(bytes)) => {
            let Ok(text) = std::str::from_utf8(&bytes) else {
                return None;
            };
            if text.trim() != expected_channel {
                return None;
            }
        }
        Err(_) => return None,
    }
    pen_config_allows_default_relay(pen_home, allowed_relays)
        .then(|| allowed_relays.first().cloned())
        .flatten()
}

/// Resolves push relay config from `GOAT2_PUSH_RELAY_URL`, `push-relay.json`, or channel default.
pub fn push_relay_config(
    data_dir: &Path,
    pen_home: &Path,
    allowed_relays: &[String],
    expected_channel: &str,
    allow_default: bool,
) -> Option<PushRelayConfig> {
    PushRelayConfig::load_with_default(data_dir, || {
        allow_default.then(|| default_pen_push_relay(pen_home, allowed_relays, expected_channel))?
    })
}

/// Where a machine's phones send push requests: resolved push relay and node entitlement account.
pub fn push_target(
    data_dir: &Path,
    pen_home: &Path,
    allowed_relays: &[String],
    expected_channel: &str,
) -> Option<goat2_contracts::PhonePushTarget> {
    let cfg = push_relay_config(data_dir, pen_home, allowed_relays, expected_channel, true)?;
    let creds = super::credentials::load(pen_home, cfg.account_override.as_deref()).ok()?;
    Some(goat2_contracts::PhonePushTarget {
        base_url: cfg.base_url,
        account_id: creds.account_id,
    })
}

/// Host Pen push context: resolves default relay config, phone target, and guarded credentials.
pub struct PenPushContext {
    data_dir: std::path::PathBuf,
    pen_home: std::path::PathBuf,
    allowed_relays: Vec<String>,
    expected_channel: &'static str,
}

impl PenPushContext {
    pub fn new(
        data_dir: &Path,
        pen_home: std::path::PathBuf,
        allowed_relays: Vec<String>,
        is_dev: bool,
    ) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            pen_home,
            allowed_relays,
            expected_channel: if is_dev { "dev" } else { "release" },
        }
    }

    pub fn push_target(&self) -> Option<goat2_contracts::PhonePushTarget> {
        push_target(
            &self.data_dir,
            &self.pen_home,
            &self.allowed_relays,
            self.expected_channel,
        )
    }

    pub fn relay_and_creds(
        self,
        allow_default: bool,
    ) -> Option<(PushRelayConfig, GuardedPenCredentials)> {
        let cfg = push_relay_config(
            &self.data_dir,
            &self.pen_home,
            &self.allowed_relays,
            self.expected_channel,
            allow_default,
        )?;
        let creds = GuardedPenCredentials {
            data_dir: self.data_dir,
            pen_home: self.pen_home,
            allowed_relays: self.allowed_relays,
            expected_channel: self.expected_channel,
            allow_default,
            base_url: cfg.base_url.clone(),
            account_override: cfg.account_override.clone(),
        };
        Some((cfg, creds))
    }
}

/// Runtime-revalidating Pen credential loader for the Doorbell push relay route.
pub struct GuardedPenCredentials {
    data_dir: std::path::PathBuf,
    pen_home: std::path::PathBuf,
    allowed_relays: Vec<String>,
    expected_channel: &'static str,
    allow_default: bool,
    base_url: String,
    account_override: Option<String>,
}

impl GuardedPenCredentials {
    pub fn load(
        &self,
    ) -> Result<super::credentials::PushCredentials, super::credentials::CredError> {
        PushRelayConfig::load_guarded_credentials(
            &self.data_dir,
            &self.pen_home,
            &self.base_url,
            self.account_override.as_deref(),
            || {
                self.allow_default.then(|| {
                    default_pen_push_relay(
                        &self.pen_home,
                        &self.allowed_relays,
                        self.expected_channel,
                    )
                })?
            },
        )
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PenConfig {
    #[serde(default)]
    relay: Option<String>,
    #[serde(default)]
    relays: Option<Vec<String>>,
    #[serde(default)]
    relays_off: Option<bool>,
}

fn normalized_relay_origin(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
        || raw.ends_with("//")
    {
        return None;
    }
    let authority = raw.split_once("://")?.1.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    if !matches!(url.scheme(), "https" | "wss")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port().is_some()
        || !matches!(url.path(), "" | "/")
    {
        return None;
    }
    url.host_str()
        .filter(|h| !h.is_empty())
        .map(str::to_ascii_lowercase)
}

/// Whether `pen_home/config.json` permits using the channel's default public push relay.
///
/// Permits absent config or empty relay list (when `relaysOff` is not true), or any configured
/// relay whose origin appears on `allowed_relays`. Fails closed on `relaysOff: true`, unreadable
/// or malformed config, or private-only relay meshes so credentials never leak to the public relay.
pub fn pen_config_allows_default_relay(pen_home: &Path, allowed_relays: &[String]) -> bool {
    let bytes = match read_bounded(&pen_home.join("config.json")) {
        Ok(None) => return true,
        Ok(Some(bytes)) => bytes,
        Err(reason) => {
            tracing::warn!(
                reason,
                "disabling default push relay due to unreadable pen config"
            );
            return false;
        }
    };
    let cfg: PenConfig = match serde_json::from_slice(&bytes) {
        Ok(cfg) => cfg,
        Err(_) => {
            tracing::warn!(
                reason = "invalid_pen_config_json",
                "disabling default push relay"
            );
            return false;
        }
    };
    if cfg.relays_off == Some(true) {
        return false;
    }
    let configured: Vec<&str> = match cfg.relays.as_deref() {
        Some(list) if !list.is_empty() => list.iter().map(String::as_str).collect(),
        _ => match cfg.relay.as_deref() {
            Some(r) if !r.is_empty() => vec![r],
            _ => Vec::new(),
        },
    };
    if configured.is_empty() {
        return true;
    }
    let allowed_origins: Vec<String> = allowed_relays
        .iter()
        .filter_map(|r| normalized_relay_origin(r))
        .collect();
    configured
        .iter()
        .any(|r| normalized_relay_origin(r).is_some_and(|origin| allowed_origins.contains(&origin)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEFAULT_RELAY: &str = "https://158-180-76-7.sslip.io";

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

    #[test]
    fn resolve_uses_default_when_file_absent_and_respects_file_and_env_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let default = || Some(DEFAULT_RELAY.to_owned());

        // Absent push-relay.json resolves default.
        let cfg = PushRelayConfig::resolve(dir.path(), None, default).unwrap();
        assert_eq!(cfg.base_url, DEFAULT_RELAY);
        assert!(cfg.seal_v1_enabled);
        assert_eq!(
            cfg.suppress_window,
            Duration::from_secs(crate::presence::DESKTOP_ACTIVE_SUPPRESS_SECS)
        );
        // File-only load stays None when push-relay.json is absent.
        assert!(PushRelayConfig::load(dir.path()).is_none());

        // Explicit env opt-out disables even when default is available.
        for off in ["", "   ", "0", "off", "OFF", "false", "none", "NoNe"] {
            assert!(
                PushRelayConfig::resolve(dir.path(), Some(off), default).is_none(),
                "env={off:?}"
            );
        }

        // Invalid env URL fails closed (never falls back to default).
        assert!(
            PushRelayConfig::resolve(dir.path(), Some("http://evil.example"), default).is_none()
        );

        // Explicit env URL overrides default.
        let env_cfg =
            PushRelayConfig::resolve(dir.path(), Some("https://staging.example/"), default)
                .unwrap();
        assert_eq!(env_cfg.base_url, "https://staging.example");

        // Explicit push-relay.json baseUrl overrides default.
        std::fs::write(
            dir.path().join("push-relay.json"),
            r#"{"baseUrl":"https://custom.example/","accountId":"acct-1","desktopActiveSuppressSecs":12,"sealV1Enabled":false}"#,
        )
        .unwrap();
        let file_cfg = PushRelayConfig::resolve(dir.path(), None, default).unwrap();
        assert_eq!(file_cfg.base_url, "https://custom.example");
        assert_eq!(file_cfg.account_override.as_deref(), Some("acct-1"));
        assert_eq!(file_cfg.suppress_window, Duration::from_secs(12));
        assert!(!file_cfg.seal_v1_enabled);

        // Env URL still overrides file baseUrl while keeping file knobs.
        let both =
            PushRelayConfig::resolve(dir.path(), Some("https://env.example"), default).unwrap();
        assert_eq!(both.base_url, "https://env.example");
        assert_eq!(both.account_override.as_deref(), Some("acct-1"));
        assert!(!both.seal_v1_enabled);

        // Env opt-out overrides explicit file config too.
        assert!(PushRelayConfig::resolve(dir.path(), Some("off"), default).is_none());
    }

    #[test]
    fn resolve_distinguishes_omitted_vs_null_empty_disabled_and_malformed_file() {
        let dir = tempfile::tempdir().unwrap();
        let default = || Some(DEFAULT_RELAY.to_owned());

        // Omitted baseUrl inherits default while applying sealV1Enabled.
        std::fs::write(
            dir.path().join("push-relay.json"),
            r#"{"sealV1Enabled":false,"desktopActiveSuppressSecs":15}"#,
        )
        .unwrap();
        let inherited = PushRelayConfig::resolve(dir.path(), None, default).unwrap();
        assert_eq!(inherited.base_url, DEFAULT_RELAY);
        assert!(!inherited.seal_v1_enabled);
        assert_eq!(inherited.suppress_window, Duration::from_secs(15));

        // Empty object inherits default.
        std::fs::write(dir.path().join("push-relay.json"), "{}").unwrap();
        assert_eq!(
            PushRelayConfig::resolve(dir.path(), None, default)
                .unwrap()
                .base_url,
            DEFAULT_RELAY
        );

        // Explicit disables and invalid/corrupt files fail closed (never fall back to default).
        for body in [
            r#"{"enabled":false}"#,
            r#"{"enabled":false,"baseUrl":"https://custom.example"}"#,
            r#"{"baseUrl":null}"#,
            r#"{"baseUrl":""}"#,
            r#"{"baseUrl":"   "}"#,
            r#"{"baseUrl":123}"#,
            r#"{"baseUrl":"http://insecure.example"}"#,
            r#"{"baseUrl":"https://custom.example//"}"#,
            "not json",
        ] {
            std::fs::write(dir.path().join("push-relay.json"), body).unwrap();
            assert!(
                PushRelayConfig::resolve(dir.path(), None, default).is_none(),
                "must fail closed for body={body}"
            );
        }

        // Oversized config file fails closed.
        let oversized = vec![b' '; MAX_CONFIG_FILE_BYTES + 1];
        std::fs::write(dir.path().join("push-relay.json"), oversized).unwrap();
        assert!(PushRelayConfig::resolve(dir.path(), None, default).is_none());
    }

    #[test]
    fn pen_config_default_relay_gate() {
        let allowed = vec![
            "https://158-180-76-7.sslip.io".to_owned(),
            "https://goat2-pen-relay.pos090001.workers.dev".to_owned(),
            "https://pen-relay.pos090001.workers.dev".to_owned(),
        ];

        // Absent config.json -> allowed.
        let dir = tempfile::tempdir().unwrap();
        assert!(pen_config_allows_default_relay(dir.path(), &allowed));

        // Go's empty relay config (`"relay": ""`, no relays) -> allowed.
        for ok in [
            r#"{"relay":"","name":"mac"}"#,
            r#"{"relay":"","relays":[],"relaysOff":false}"#,
            r#"{"relay":null,"relays":null,"relaysOff":null}"#,
            r#"{"relays":["https://158-180-76-7.sslip.io"]}"#,
            r#"{"relays":["wss://158-180-76-7.sslip.io:443/"]}"#,
            r#"{"relays":["https://pen-relay.pos090001.workers.dev"]}"#,
            r#"{"relay":"https://goat2-pen-relay.pos090001.workers.dev/"}"#,
            r#"{"relays":["https://private.corp.example","https://158-180-76-7.sslip.io"]}"#,
        ] {
            std::fs::write(dir.path().join("config.json"), ok).unwrap();
            assert!(
                pen_config_allows_default_relay(dir.path(), &allowed),
                "expected allowed for {ok}"
            );
        }

        // Explicit relaysOff, private-only relays, malformed origins, or corrupt JSON -> refused.
        for deny in [
            r#"{"relaysOff":true}"#,
            r#"{"relay":"","relaysOff":true}"#,
            r#"{"relays":["https://158-180-76-7.sslip.io"],"relaysOff":true}"#,
            r#"{"relays":["https://private.corp.example"]}"#,
            r#"{"relay":"https://private.corp.example"}"#,
            r#"{"relay":"   "}"#,
            r#"{"relays":[""]}"#,
            r#"{"relays":["https://158-180-76-7.sslip.io/path"]}"#,
            r#"{"relays":["https://158-180-76-7.sslip.io//"]}"#,
            r#"{"relays":["https://158-180-76-7.sslip.io:8443"]}"#,
            r#"{"relays":["https://@158-180-76-7.sslip.io"]}"#,
            r#"{"relays":["https://158-180-76-7.sslip.io#frag"]}"#,
            r#"{"relays":["http://158-180-76-7.sslip.io"]}"#,
            "not json",
        ] {
            std::fs::write(dir.path().join("config.json"), deny).unwrap();
            assert!(
                !pen_config_allows_default_relay(dir.path(), &allowed),
                "expected refused for {deny}"
            );
        }
    }
}
