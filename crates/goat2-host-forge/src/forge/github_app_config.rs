//! GitHub App sign-in configuration, endpoints and OAuth answer checks (forge lane L2,
//! docs/design/forge-github-app.md). Split from github_app.rs; adapted from the same T3 Code source
//! (github.com/pingdotgg/t3code @ 1516df5c74d, packages/source-control-github/src/server/GitHubAppSignIn.ts:30-63,
//! Copyright (c) 2026 T3 Tools Inc., MIT, LICENSES/T3-Code-MIT.txt).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::ForgeGithubAppPrompt;
use serde::Deserialize;

use super::super::cli_credentials::normalize_host;
use super::super::credentials::CredentialId;
use crate::secrets::SecretValue;

pub(super) const CONFIG_FILE: &str = "github-app.json";
const CONFIG_CAP: u64 = 16 * 1024;
const BODY_CAP: usize = 64 * 1024;
const MAX_TOKEN_LIFETIME_S: i64 = 366 * 24 * 60 * 60;
const MAX_REFRESH_LIFETIME_S: i64 = 2 * 366 * 24 * 60 * 60;

pub(super) const NOT_CONFIGURED: &str =
    "To turn it on, add the GitHub App's clientId to github-app.json in the GOAT data folder.";

// ---------------------------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------------------------

/// The public side of a GitHub App: a device-flow client needs no client secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubAppConfig {
    pub client_id: String,
    pub app_name: String,
    /// Bare lowercase host names (optional port) the app may sign in to.
    pub hosts: Vec<String>,
    pub install_url: Option<String>,
}

impl GithubAppConfig {
    /// Validate a configuration. Errors are fixed texts naming the field, never its value.
    pub fn new(
        client_id: &str,
        app_name: Option<&str>,
        hosts: Option<&[String]>,
        install_url: Option<&str>,
    ) -> Result<Self, String> {
        let client_id = client_id.trim();
        if client_id.is_empty()
            || client_id.len() > 64
            || !client_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return Err("github-app.json: clientId is not a GitHub App client ID.".to_owned());
        }
        let app_name = match app_name.map(str::trim) {
            None | Some("") => "GitHub App".to_owned(),
            Some(name) if name.chars().count() <= 64 && !name.chars().any(char::is_control) => {
                name.to_owned()
            }
            Some(_) => return Err("github-app.json: appName is too long.".to_owned()),
        };
        let hosts = match hosts {
            None => vec!["github.com".to_owned()],
            Some(list) => {
                if list.is_empty() || list.len() > 16 {
                    return Err("github-app.json: hosts must list 1 to 16 hosts.".to_owned());
                }
                let mut out = Vec::new();
                for host in list {
                    let host = normalize_host(host)
                        .ok_or_else(|| "github-app.json: hosts has an invalid host.".to_owned())?;
                    if !out.contains(&host) {
                        out.push(host);
                    }
                }
                out
            }
        };
        let install_url = match install_url.map(str::trim) {
            None | Some("") => None,
            Some(raw) => {
                let url = url::Url::parse(raw)
                    .map_err(|_| "github-app.json: installUrl is not a URL.".to_owned())?;
                if url.scheme() != "https"
                    || !url.username().is_empty()
                    || url.password().is_some()
                    || url.host_str().is_none()
                {
                    return Err("github-app.json: installUrl must be an https URL.".to_owned());
                }
                Some(url.to_string())
            }
        };
        Ok(Self {
            client_id: client_id.to_owned(),
            app_name,
            hosts,
            install_url,
        })
    }

    pub(super) fn allows(&self, host: &str) -> bool {
        self.hosts.iter().any(|h| h == host)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ConfigFile {
    client_id: String,
    #[serde(default)]
    app_name: Option<String>,
    #[serde(default)]
    hosts: Option<Vec<String>>,
    #[serde(default)]
    install_url: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) enum ConfigState {
    On(GithubAppConfig),
    Off(String),
}

/// `<data dir>/github-app.json` first, then the build-time GOAT2_GITHUB_APP_* values; neither
/// means the feature is off. Nothing is hard-coded.
pub(super) fn load_config(data_dir: &Path) -> ConfigState {
    let path = data_dir.join(CONFIG_FILE);
    match std::fs::metadata(&path) {
        Ok(meta) => {
            if !meta.is_file() || meta.len() > CONFIG_CAP {
                return ConfigState::Off("github-app.json is not a small JSON file.".to_owned());
            }
            let Ok(bytes) = std::fs::read(&path) else {
                return ConfigState::Off("github-app.json could not be read.".to_owned());
            };
            let Ok(file) = serde_json::from_slice::<ConfigFile>(&bytes) else {
                return ConfigState::Off(
                    "github-app.json is not valid: expected clientId and optional appName, hosts \
                     and installUrl."
                        .to_owned(),
                );
            };
            match GithubAppConfig::new(
                &file.client_id,
                file.app_name.as_deref(),
                file.hosts.as_deref(),
                file.install_url.as_deref(),
            ) {
                Ok(config) => ConfigState::On(config),
                Err(reason) => ConfigState::Off(reason),
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => build_time_config(),
        Err(_) => ConfigState::Off("github-app.json could not be read.".to_owned()),
    }
}

fn build_time_config() -> ConfigState {
    match option_env!("GOAT2_GITHUB_APP_CLIENT_ID").filter(|id| !id.trim().is_empty()) {
        Some(id) => match GithubAppConfig::new(
            id,
            option_env!("GOAT2_GITHUB_APP_NAME"),
            None,
            option_env!("GOAT2_GITHUB_APP_INSTALL_URL"),
        ) {
            Ok(config) => ConfigState::On(config),
            Err(reason) => ConfigState::Off(reason),
        },
        None => ConfigState::Off(NOT_CONFIGURED.to_owned()),
    }
}

/// Where one host's sign-in and API live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GithubEndpoints {
    /// Origin of the web host (device code, token and verification page), ending in '/'.
    pub web: url::Url,
    /// REST API base, ending in '/'.
    pub api: url::Url,
}

/// github.com, GitHub Enterprise Cloud with data residency (`<tenant>.ghe.com`) and GitHub
/// Enterprise Server. `host` must already be normalized.
pub fn endpoints_for(host: &str) -> Option<GithubEndpoints> {
    let parse = |s: String| url::Url::parse(&s).ok();
    let (web, api) = if host == "github.com" {
        (
            "https://github.com/".to_owned(),
            "https://api.github.com/".to_owned(),
        )
    } else if host.ends_with(".ghe.com") && !host.contains(':') {
        (format!("https://{host}/"), format!("https://api.{host}/"))
    } else {
        (
            format!("https://{host}/"),
            format!("https://{host}/api/v3/"),
        )
    };
    Some(GithubEndpoints {
        web: parse(web)?,
        api: parse(api)?,
    })
}

pub(super) type EndpointFn = Arc<dyn Fn(&str) -> Option<GithubEndpoints> + Send + Sync>;
pub(super) type ClockFn = Arc<dyn Fn() -> i64 + Send + Sync>;

/// Production defaults: config from the data dir, public GitHub endpoints, https only, background
/// refresher on. Tests replace the config, the endpoints (a loopback fake), the clock and the poll
/// unit, and drive refreshes themselves.
#[derive(Clone)]
pub struct GithubAppOptions {
    pub config: Option<GithubAppConfig>,
    pub endpoints: Option<EndpointFn>,
    pub refresher: bool,
    /// One device-flow interval second lasts this long (tests shorten it).
    pub poll_unit: Duration,
    pub clock: Option<ClockFn>,
}

impl Default for GithubAppOptions {
    fn default() -> Self {
        Self {
            config: None,
            endpoints: None,
            refresher: true,
            poll_unit: Duration::from_secs(1),
            clock: None,
        }
    }
}

impl std::fmt::Debug for GithubAppOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubAppOptions")
            .field("config", &self.config)
            .field("endpoints", &self.endpoints.is_some())
            .field("refresher", &self.refresher)
            .field("poll_unit", &self.poll_unit)
            .field("clock", &self.clock.is_some())
            .finish()
    }
}

// ---------------------------------------------------------------------------------------------
// HTTP (GitHub OAuth endpoints and GET /user)
// ---------------------------------------------------------------------------------------------

/// GitHub answers both token grants with HTTP 200 and puts refusals in `error` (T3 :44-53).
#[derive(Deserialize, Default)]
pub(super) struct TokenResponse {
    #[serde(default)]
    pub(super) access_token: Option<String>,
    #[serde(default)]
    pub(super) expires_in: Option<i64>,
    #[serde(default)]
    pub(super) refresh_token: Option<String>,
    #[serde(default)]
    pub(super) refresh_token_expires_in: Option<i64>,
    #[serde(default)]
    pub(super) interval: Option<i64>,
    #[serde(default)]
    pub(super) error: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct DeviceCodeResponse {
    #[serde(default)]
    pub(super) device_code: Option<String>,
    #[serde(default)]
    pub(super) user_code: Option<String>,
    #[serde(default)]
    pub(super) verification_uri: Option<String>,
    #[serde(default)]
    pub(super) expires_in: Option<i64>,
    #[serde(default)]
    pub(super) interval: Option<i64>,
    #[serde(default)]
    pub(super) error: Option<String>,
}

#[derive(Debug)]
pub(super) enum HttpError {
    /// Connection, timeout, redirect, non-2xx, oversized or undecodable body.
    Transport,
}

/// A validated token grant.
pub(super) struct Grant {
    pub(super) access: SecretValue,
    pub(super) access_expires_at: Option<i64>,
    pub(super) refresh: Option<(SecretValue, i64)>,
}

pub(super) fn valid_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 4096 && token.bytes().all(|b| b.is_ascii_graphic())
}

pub(super) fn valid_login(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 100
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Accept only grants whose lifetimes make sense (review r1/r2 P2): an expiring access token comes
/// with a bounded expiry and a refresh token with its own bounded expiry. A grant with neither expiry
/// nor refresh token is a non-expiring token (the app has token expiry off).
pub(super) fn validate_grant(response: TokenResponse, now: i64) -> Option<Grant> {
    let access = response.access_token.filter(|t| valid_token(t))?;
    let access_expires_at = match response.expires_in {
        None => None,
        Some(s) if (60..=MAX_TOKEN_LIFETIME_S).contains(&s) => Some(now + s * 1000),
        Some(_) => return None,
    };
    let refresh = match response.refresh_token {
        // An expiring token must come with a way to renew it (review r2 P2); only an app with token
        // expiry off hands out a token with neither.
        None if access_expires_at.is_some() => return None,
        None => None,
        Some(token) => {
            if !valid_token(&token) || access_expires_at.is_none() {
                return None;
            }
            let lifetime = response.refresh_token_expires_in?;
            if !(60..=MAX_REFRESH_LIFETIME_S).contains(&lifetime) {
                return None;
            }
            Some((SecretValue::new(token), now + lifetime * 1000))
        }
    };
    Some(Grant {
        access: SecretValue::new(access),
        access_expires_at,
        refresh,
    })
}

/// Check the device-code answer (review r1 P2): bounded sizes and times, and a verification page on
/// exactly this host's web origin.
pub(super) fn validate_device_code(
    code: DeviceCodeResponse,
    endpoints: &GithubEndpoints,
    now: i64,
) -> Option<(SecretValue, ForgeGithubAppPrompt, i64)> {
    if code.error.is_some() {
        return None;
    }
    let device_code = code
        .device_code
        .filter(|c| !c.is_empty() && c.len() <= 256 && c.bytes().all(|b| b.is_ascii_graphic()))?;
    let user_code = code.user_code.filter(|c| {
        (4..=32).contains(&c.len())
            && c.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
    })?;
    let verification = url::Url::parse(code.verification_uri.as_deref()?).ok()?;
    if verification.origin() != endpoints.web.origin()
        || !verification.username().is_empty()
        || verification.password().is_some()
        || verification.query().is_some()
        || verification.fragment().is_some()
    {
        return None;
    }
    let expires_in = code.expires_in.filter(|s| (1..=1800).contains(s))?;
    let interval = match code.interval {
        None => 5,
        Some(s) if (1..=60).contains(&s) => s,
        Some(_) => return None,
    };
    Some((
        SecretValue::new(device_code),
        ForgeGithubAppPrompt {
            user_code,
            verification_uri: verification.to_string(),
            expires_at: now + expires_in * 1000,
        },
        interval,
    ))
}

pub(super) fn aad(id: &CredentialId, generation: u64) -> String {
    format!("goat2-forge-app-refresh/v1/{}/{generation}", id.as_str())
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(super) fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) || text.len() > 16 * 1024 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

pub(super) async fn read_capped(mut response: reqwest::Response) -> Result<Vec<u8>, HttpError> {
    if !response.status().is_success() {
        return Err(HttpError::Transport);
    }
    if response
        .content_length()
        .is_some_and(|len| len > BODY_CAP as u64)
    {
        return Err(HttpError::Transport);
    }
    let mut buf = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| HttpError::Transport)? {
        if buf.len() + chunk.len() > BODY_CAP {
            return Err(HttpError::Transport);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}
