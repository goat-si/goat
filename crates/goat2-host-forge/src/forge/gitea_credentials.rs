//! Gitea / Forgejo login of the user: a host-bound environment token or tea's saved login.
//!
//! `resolve_credential_source_typed` (host.rs) consults [`GiteaCredentials::source_for`] after the
//! stored credential (Settings token). It answers only for a host that the environment or tea's config
//! names as a Gitea server, so a repository remote naming another host never receives a token.
//!
//! Sources, freshly read for every snapshot (CredentialSource contract, credentials.rs):
//! 1. Environment, each token bound to exactly one server URL: `GITEA_SERVER_TOKEN` to
//!    `GITEA_SERVER_URL` (tea), `GITEA_TOKEN` to the first set of `GITEA_CLI_HOST`,
//!    `GITEA_INSTANCE_URL`, `GITEA_SERVER_URL` (gt), whatever host is asked for, so a token never
//!    reaches a second server named by another variable. Orca binds its token the same way (src/main/gitea/auth-config.ts:79-95
//!    @ 1ff2ea4ccf4, MIT, Copyright (c) 2026 Lovecast Inc.). The environment wins over tea, as
//!    GH_TOKEN wins over gh.
//! 2. tea's `config.yml` `logins` whose `url` is this host. Several: the `default: true` one, else
//!    none. A URL with a path (Gitea under a subpath) is skipped: a snapshot origin has no path.
//!
//! The token's account is read with that token through the helper's Forgejo viewer read before the
//! snapshot is made, and cached by origin and token fingerprint. A tea login recording another user,
//! an unreachable server or any doubt yields no snapshot. No token reaches an error, a log, a Debug
//! string or a child process (none is started).

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use sha2::{Digest, Sha256};

use super::cli_credentials::normalize_host;
use super::credentials::{
    CredentialError, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use super::helper::HelperBackend;
use crate::secrets::SecretValue;

const CONFIG_CAP: u64 = 1024 * 1024;
const ACCOUNT_CACHE_CAP: usize = 64;
/// (token variable, server URL variables that bind it), in precedence order.
const ENV_TOKENS: &[(&str, &[&str])] = &[
    ("GITEA_SERVER_TOKEN", &["GITEA_SERVER_URL"]),
    (
        "GITEA_TOKEN",
        &["GITEA_CLI_HOST", "GITEA_INSTANCE_URL", "GITEA_SERVER_URL"],
    ),
];

/// Reads the account of a token on `origin` with that token (the helper's viewer read).
#[async_trait]
pub trait GiteaAccountReader: Send + Sync {
    async fn account(&self, origin: &str, token: &SecretValue) -> Result<String, CredentialError>;
}

#[async_trait]
impl GiteaAccountReader for HelperBackend {
    async fn account(&self, origin: &str, token: &SecretValue) -> Result<String, CredentialError> {
        self.forgejo_token_account(origin, token).await
    }
}

/// Where the login is read from. Production uses the defaults (process environment, tea's
/// platform config path); tests inject both.
#[derive(Clone, Default)]
pub struct GiteaCredentialConfig {
    /// Environment read instead of the host process environment (tests).
    pub env: Option<HashMap<String, OsString>>,
    /// tea config file read instead of the platform default (tests).
    pub tea_config: Option<PathBuf>,
}

/// Value-free: the injected environment may hold token variables.
impl std::fmt::Debug for GiteaCredentialConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut keys: Vec<&str> = self
            .env
            .iter()
            .flat_map(|env| env.keys().map(String::as_str))
            .collect();
        keys.sort_unstable();
        f.debug_struct("GiteaCredentialConfig")
            .field("env_keys", &self.env.as_ref().map(|_| keys))
            .field("tea_config", &self.tea_config)
            .finish()
    }
}

/// One token for one origin, before its account is known.
struct Candidate {
    origin: String,
    token: SecretValue,
    /// The user tea recorded for this login, if any; it must match the verified account.
    recorded_user: Option<String>,
}

pub struct GiteaCredentials {
    config: GiteaCredentialConfig,
    reader: Arc<dyn GiteaAccountReader>,
    accounts: Mutex<HashMap<[u8; 32], String>>,
}

impl std::fmt::Debug for GiteaCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GiteaCredentials").finish_non_exhaustive()
    }
}

impl GiteaCredentials {
    pub fn new(config: GiteaCredentialConfig, reader: Arc<dyn GiteaAccountReader>) -> Arc<Self> {
        Arc::new(Self {
            config,
            reader,
            accounts: Mutex::new(HashMap::new()),
        })
    }

    /// Whether the environment or tea's config names `host` (`name[:port]`) as a Gitea server.
    pub async fn configures(&self, host: &str) -> bool {
        is_configured_host(&self.config, host).await
    }

    /// A source for `host` that reads the login again on every snapshot, or None when nothing
    /// configures `host` as a Gitea server.
    pub async fn source_for(self: &Arc<Self>, host: &str) -> Option<Arc<dyn CredentialSource>> {
        let host = normalize_host(host)?;
        if !self.configures(&host).await {
            return None;
        }
        Some(Arc::new(GiteaCredentialSource {
            credentials: self.clone(),
            host,
        }))
    }

    /// One fresh, account-verified snapshot for `host`.
    pub async fn resolve(&self, host: &str) -> Result<CredentialSnapshot, CredentialError> {
        let host = normalize_host(host).ok_or(CredentialError::Invalid)?;
        let candidate = candidate(&self.config, &host)
            .await?
            .ok_or(CredentialError::Unavailable)?;
        let account = self.account(&candidate).await?;
        if candidate
            .recorded_user
            .as_deref()
            .is_some_and(|user| !user.eq_ignore_ascii_case(&account))
        {
            return Err(CredentialError::Unavailable);
        }
        CredentialSnapshot::external(
            CredentialMetadata {
                provider: "forgejo".to_owned(),
                origin: candidate.origin,
                account: Some(account),
                secret_kind: None,
            },
            candidate.token,
        )
    }

    async fn account(&self, candidate: &Candidate) -> Result<String, CredentialError> {
        // Keyed by origin and token: one token value on two servers can be two accounts.
        let key: [u8; 32] = Sha256::new()
            .chain_update(candidate.origin.as_bytes())
            .chain_update([0])
            .chain_update(candidate.token.expose().as_bytes())
            .finalize()
            .into();
        if let Some(account) = self
            .accounts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
        {
            return Ok(account.clone());
        }
        let account = self
            .reader
            .account(&candidate.origin, &candidate.token)
            .await?;
        if !valid_account(&account) || account.contains(candidate.token.expose()) {
            return Err(CredentialError::Unavailable);
        }
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        if accounts.len() >= ACCOUNT_CACHE_CAP {
            accounts.clear();
        }
        accounts.insert(key, account.clone());
        Ok(account)
    }
}

pub struct GiteaCredentialSource {
    credentials: Arc<GiteaCredentials>,
    host: String,
}

impl std::fmt::Debug for GiteaCredentialSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GiteaCredentialSource")
            .field("host", &self.host)
            .finish()
    }
}

#[async_trait]
impl CredentialSource for GiteaCredentialSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        self.credentials.resolve(&self.host).await
    }
}

/// Whether the environment or tea's config names `host` as a Gitea server (no token is checked).
pub async fn is_configured_host(config: &GiteaCredentialConfig, host: &str) -> bool {
    let Some(host) = normalize_host(host) else {
        return false;
    };
    if env_bindings(config)
        .iter()
        .any(|(origin, _)| authority(origin).as_deref() == Some(host.as_str()))
    {
        return true;
    }
    tea_logins(config)
        .await
        .iter()
        .any(|login| authority(&login.origin).as_deref() == Some(host.as_str()))
}

async fn candidate(
    config: &GiteaCredentialConfig,
    host: &str,
) -> Result<Option<Candidate>, CredentialError> {
    if let Some((origin, token)) = env_bindings(config)
        .into_iter()
        .find(|(origin, _)| authority(origin).as_deref() == Some(host))
    {
        return Ok(Some(Candidate {
            origin,
            token: SecretValue::new(token),
            recorded_user: None,
        }));
    }
    let mut matching: Vec<TeaLogin> = tea_logins(config)
        .await
        .into_iter()
        .filter(|login| authority(&login.origin).as_deref() == Some(host))
        .collect();
    let chosen = match matching.len() {
        0 => return Ok(None),
        1 => matching.pop(),
        _ => {
            let mut defaults: Vec<TeaLogin> = matching.into_iter().filter(|l| l.default).collect();
            if defaults.len() != 1 {
                // Several logins and no single default: which account is meant is unknown.
                return Err(CredentialError::Unavailable);
            }
            defaults.pop()
        }
    };
    Ok(chosen.map(|login| Candidate {
        origin: login.origin,
        token: login.token,
        recorded_user: login.user,
    }))
}

fn var(config: &GiteaCredentialConfig, key: &str) -> Option<String> {
    let value = match &config.env {
        Some(env) => env.get(key).cloned(),
        None => std::env::var_os(key),
    }?;
    let value = value.into_string().ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

/// (origin, token) for each set token variable, bound to the first of its URL variables that is
/// set. That choice never depends on the host being resolved; an unusable first URL binds nothing.
fn env_bindings(config: &GiteaCredentialConfig) -> Vec<(String, String)> {
    ENV_TOKENS
        .iter()
        .filter_map(|(token_name, url_names)| {
            let token = var(config, token_name).filter(|t| valid_token(t))?;
            let url = url_names.iter().find_map(|name| var(config, name))?;
            Some((origin_of(&url)?, token))
        })
        .collect()
}

/// The origin of a server URL with no path, user, query or fragment (`gitea.example.com` is https).
fn origin_of(value: &str) -> Option<String> {
    let value = value.trim();
    let with_scheme = if value.contains("://") {
        value.to_owned()
    } else {
        format!("https://{value}")
    };
    let url = url::Url::parse(&with_scheme).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || !url.path().trim_end_matches('/').is_empty()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

/// `name[:port]` of an origin, the port only when it is not the scheme's default.
pub(crate) fn authority(origin: &str) -> Option<String> {
    let url = url::Url::parse(origin).ok()?;
    let name = url.host_str()?.to_ascii_lowercase();
    normalize_host(&match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name,
    })
}

pub(crate) struct TeaLogin {
    origin: String,
    token: SecretValue,
    user: Option<String>,
    default: bool,
}

fn tea_config_path(config: &GiteaCredentialConfig) -> Option<PathBuf> {
    if let Some(path) = &config.tea_config {
        return Some(path.clone());
    }
    // tea uses adrg/xdg: XDG_CONFIG_HOME when set, else the platform's config folder.
    if let Some(dir) = var(config, "XDG_CONFIG_HOME").map(PathBuf::from)
        && dir.is_absolute()
    {
        return Some(dir.join("tea").join("config.yml"));
    }
    let base = if cfg!(windows) {
        PathBuf::from(var(config, "LOCALAPPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(var(config, "HOME")?)
            .join("Library")
            .join("Application Support")
    } else {
        PathBuf::from(var(config, "HOME")?).join(".config")
    };
    base.is_absolute()
        .then(|| base.join("tea").join("config.yml"))
}

async fn tea_logins(config: &GiteaCredentialConfig) -> Vec<TeaLogin> {
    let Some(path) = tea_config_path(config) else {
        return Vec::new();
    };
    match read_capped(&path).await {
        Some(text) => parse_tea_logins(&text),
        None => Vec::new(),
    }
}

async fn read_capped(path: &Path) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await.ok()?;
    let mut text = String::new();
    file.take(CONFIG_CAP + 1)
        .read_to_string(&mut text)
        .await
        .ok()?;
    (text.len() as u64 <= CONFIG_CAP).then_some(text)
}

/// Reads the `logins` list tea writes (gopkg.in/yaml.v3 block style, flat `key: value` scalars).
/// Only `url`, `token`, `user` and `default` are kept. A login with anything this reader does not
/// understand (nested values, block scalars, unknown escapes) is skipped, never guessed.
pub(crate) fn parse_tea_logins(text: &str) -> Vec<TeaLogin> {
    let mut logins = Vec::new();
    let mut in_logins = false;
    let mut item_indent: Option<usize> = None;
    let mut current: Option<HashMap<String, String>> = None;
    let mut broken = false;
    let finish = |current: &mut Option<HashMap<String, String>>,
                  broken: &mut bool,
                  logins: &mut Vec<TeaLogin>| {
        if let Some(fields) = current.take()
            && !std::mem::take(broken)
            && let Some(login) = tea_login(fields)
        {
            logins.push(login);
        }
        *broken = false;
    };
    for raw in text.lines() {
        let line = raw.trim_end();
        let content = line.trim_start();
        if content.is_empty() || content.starts_with('#') {
            continue;
        }
        let indent = line.len() - content.len();
        if indent == 0 {
            finish(&mut current, &mut broken, &mut logins);
            in_logins = content == "logins:";
            item_indent = None;
            continue;
        }
        if !in_logins {
            continue;
        }
        let (field, item_start) = match content.strip_prefix("- ") {
            Some(rest) if item_indent.is_none_or(|i| i == indent) => {
                finish(&mut current, &mut broken, &mut logins);
                item_indent = Some(indent);
                current = Some(HashMap::new());
                (rest, true)
            }
            _ => (content, false),
        };
        let (Some(fields), Some(item)) = (current.as_mut(), item_indent) else {
            continue;
        };
        if !item_start && indent != item + 2 {
            // Deeper (nested) or shallower lines inside a login are not tea's flat shape.
            broken = true;
            continue;
        }
        match field.split_once(':') {
            Some((key, value)) if !key.is_empty() && !key.contains(' ') => {
                match scalar(value.trim()) {
                    Some(value) => {
                        fields.insert(key.to_owned(), value);
                    }
                    None => broken = true,
                }
            }
            _ => broken = true,
        }
    }
    finish(&mut current, &mut broken, &mut logins);
    logins
}

fn tea_login(fields: HashMap<String, String>) -> Option<TeaLogin> {
    let origin = origin_of(fields.get("url")?)?;
    let token = fields.get("token").filter(|t| valid_token(t))?.clone();
    let user = match fields.get("user").map(String::as_str) {
        None | Some("") => None,
        Some(user) if valid_account(user) => Some(user.to_owned()),
        Some(_) => return None,
    };
    let default = match fields.get("default").map(String::as_str) {
        None | Some("false") => false,
        Some("true") => true,
        Some(_) => return None,
    };
    Some(TeaLogin {
        origin,
        token: SecretValue::new(token),
        user,
        default,
    })
}

/// A plain, single-quoted or double-quoted YAML scalar; None for anything else.
fn scalar(value: &str) -> Option<String> {
    if value.is_empty() {
        return Some(String::new());
    }
    if value.starts_with(['|', '>', '&', '*', '!', '{', '[']) {
        return None;
    }
    if let Some(inner) = value.strip_prefix('"') {
        let inner = inner.strip_suffix('"')?;
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            match c {
                '\\' => match chars.next()? {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '/' => out.push('/'),
                    _ => return None,
                },
                '"' => return None,
                c => out.push(c),
            }
        }
        return Some(out);
    }
    if let Some(inner) = value.strip_prefix('\'') {
        let inner = inner.strip_suffix('\'')?;
        if inner.replace("''", "").contains('\'') {
            return None;
        }
        return Some(inner.replace("''", "'"));
    }
    if value.contains(" #") || value.contains(": ") {
        return None;
    }
    Some(value.to_owned())
}

fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 4096
        && !token.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Gitea user names: letters, digits, `-`, `_` and `.`.
fn valid_account(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 100
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

#[cfg(test)]
#[path = "gitea_credentials_tests.rs"]
mod tests;
