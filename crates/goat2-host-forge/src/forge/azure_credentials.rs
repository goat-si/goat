//! Azure DevOps login of the user, for forge reads when GOAT stores no credential for the host.
//!
//! Only Azure DevOps Services hosts (dev.azure.com, <org>.visualstudio.com); an Azure DevOps Server
//! host needs a stored credential. Order, as 'az devops' resolves it: AZURE_DEVOPS_EXT_PAT from the
//! host environment, then the 'az login' Entra ID token for the Azure DevOps resource. The token's
//! account is established by asking the organization itself (_apis/connectionData on the snapshot's
//! own origin, redirects refused, as Orca (MIT, Copyright (c) 2026 Lovecast Inc.)
//! src/main/azure-devops/client.ts:130-160 @ 1ff2ea4ccf43
//! reads it); without a verified account there is no snapshot. Every snapshot reads the token again
//! (CredentialSource contract, credentials.rs). No token reaches an error, a log, argv or Debug.
//! Plan: docs/design/forge-azure-devops.md section 2.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use sha2::{Digest, Sha256};

use super::cli_credentials::{RunError, normalize_host, run};
use super::credentials::{
    CredentialError, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use crate::secrets::SecretValue;

const CLI_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_BODY_CAP: usize = 64 * 1024;
const ACCOUNT_CACHE_CAP: usize = 64;
/// The Azure DevOps resource id: 'az' hands out a token for Azure DevOps only.
const AZURE_DEVOPS_RESOURCE: &str = "499b84ac-1321-427f-aa17-267ca6975798";
const PAT_VARIABLE: &str = "AZURE_DEVOPS_EXT_PAT";

/// Non-secret variables an az child may see. No token variable is forwarded.
pub(super) const ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "AZURE_CONFIG_DIR",
    "REQUESTS_CA_BUNDLE",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTPS_PROXY",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
    // Windows: az keeps its config under %USERPROFILE%\.azure and its tokens in DPAPI files.
    "SystemRoot",
    "SYSTEMROOT",
    "windir",
    "SystemDrive",
    "APPDATA",
    "LOCALAPPDATA",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "ProgramData",
];

/// One GET of _apis/connectionData. Production uses reqwest; tests use a fake.
#[async_trait]
pub trait IdentityProbe: Send + Sync {
    /// 'authorization' is the full header value; implementations never log it.
    async fn get(&self, url: &str, authorization: &str) -> Result<ProbeResponse, ProbeError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResponse {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeError {
    Unreachable,
    TooLarge,
}

/// Same-origin by construction: redirects are refused, the URL is built from the admitted host.
struct HttpProbe {
    client: reqwest::Client,
}

#[async_trait]
impl IdentityProbe for HttpProbe {
    async fn get(&self, url: &str, authorization: &str) -> Result<ProbeResponse, ProbeError> {
        let mut response = self
            .client
            .get(url)
            .header(reqwest::header::AUTHORIZATION, authorization)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|_| ProbeError::Unreachable)?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| ProbeError::Unreachable)?
        {
            if body.len() + chunk.len() > PROBE_BODY_CAP {
                return Err(ProbeError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(ProbeResponse {
            status,
            content_type,
            body,
        })
    }
}

/// Stands in when the HTTPS client cannot be built: every identity check fails closed.
struct NoProbe;

#[async_trait]
impl IdentityProbe for NoProbe {
    async fn get(&self, _url: &str, _authorization: &str) -> Result<ProbeResponse, ProbeError> {
        Err(ProbeError::Unreachable)
    }
}

/// Where the login is read from. Production uses the defaults; tests inject a fake az, a fixed
/// environment and a fake identity probe.
#[derive(Clone, Default)]
pub struct AzureCredentialConfig {
    /// az executable (or, on Windows, its launcher) to run. None: search PATH, then install folders.
    pub az_program: Option<PathBuf>,
    /// Environment read instead of the host process environment (tests).
    pub env: Option<HashMap<String, OsString>>,
    /// Install folders searched after PATH. None: the platform defaults.
    pub search_dirs: Option<Vec<PathBuf>>,
    /// Deadline for one az run. None: 10 s.
    pub timeout: Option<Duration>,
    /// connectionData reader. None: HTTPS with redirects refused.
    pub probe: Option<Arc<dyn IdentityProbe>>,
}

/// Value-free: the injected environment may hold a PAT.
impl std::fmt::Debug for AzureCredentialConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut keys: Vec<&str> = self
            .env
            .iter()
            .flat_map(|env| env.keys().map(String::as_str))
            .collect();
        keys.sort_unstable();
        f.debug_struct("AzureCredentialConfig")
            .field("az_program", &self.az_program)
            .field("env_keys", &self.env.as_ref().map(|_| keys))
            .field("search_dirs", &self.search_dirs)
            .field("timeout", &self.timeout)
            .field("probe", &self.probe.as_ref().map(|_| "<probe>"))
            .finish()
    }
}

/// Why no Azure login could be used. Messages name the host and what to run, never a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AzureCredentialProblem {
    /// Not an Azure DevOps Services host, or no organization could be named for it.
    NotApplicable,
    AzMissing {
        host: String,
    },
    NotSignedIn {
        host: String,
    },
    Rejected {
        host: String,
        organization: String,
    },
    Unreachable {
        host: String,
    },
    Failed {
        host: String,
    },
    /// The Vault fence is why az did not start.
    Fenced {
        reason: String,
    },
}

impl AzureCredentialProblem {
    pub fn message(&self) -> String {
        match self {
            Self::Fenced { reason } => reason.clone(),
            Self::NotApplicable => {
                "No forge credential is configured for this Azure DevOps host.".to_owned()
            }
            Self::AzMissing { host } => format!(
                "No forge credential is configured for {host}, and Azure CLI (az) was not found on this host. Install az from https://aka.ms/azure-cli and run `az login`, or set {PAT_VARIABLE} to a personal access token, then retry."
            ),
            Self::NotSignedIn { host } => format!(
                "No forge credential is configured for {host}, and Azure CLI is not signed in. Run `az login` (or set {PAT_VARIABLE} to a personal access token), then retry."
            ),
            Self::Rejected { host, organization } => format!(
                "Azure DevOps rejected the login for {host}/{organization}. Run `az login` again, or replace {PAT_VARIABLE} with a token that can read this organization, then retry."
            ),
            Self::Unreachable { host } => format!(
                "Could not reach {host} to check the Azure DevOps login. Check the network, then retry."
            ),
            Self::Failed { host } => format!(
                "Azure CLI could not read its login for {host}. Run `az account show` to check it, then retry."
            ),
        }
    }
}

/// The organization a host and PR repository name, checked before any child or request runs.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    host: String,
    organization: String,
}

impl Target {
    fn organization_url(&self) -> String {
        if self.host == "dev.azure.com" {
            format!("https://dev.azure.com/{}", self.organization)
        } else {
            format!("https://{}", self.host)
        }
    }
}

/// Azure organization names: letters, digits and inner hyphens (Orca
/// src/shared/git/remotes/azure-devops-organization-name.ts), like a host label.
fn valid_organization(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// v1 Azure repository keys: dev.azure.com '<org>/<project>/_git/<repo>' (or '<org>/_git/<repo>'),
/// <org>.visualstudio.com '[defaultcollection/]<project>/_git/<repo>'.
fn target(host: &str, repository: Option<&str>) -> Option<Target> {
    let host = normalize_host(host)?;
    let parts: Option<Vec<&str>> = repository.map(|repository| repository.split('/').collect());
    if let Some(parts) = &parts
        && (parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == "..")
            || parts.len() < 2
            || !parts[parts.len() - 2].eq_ignore_ascii_case("_git"))
    {
        return None;
    }
    if host == "dev.azure.com" {
        let parts = parts?;
        if !(3..=4).contains(&parts.len()) {
            return None;
        }
        let organization = parts[0].to_ascii_lowercase();
        return valid_organization(&organization).then_some(Target { host, organization });
    }
    let organization = host.strip_suffix(".visualstudio.com")?.to_owned();
    if !valid_organization(&organization) {
        return None;
    }
    if let Some(parts) = &parts {
        // Only DefaultCollection may stand before the project; another first segment names a
        // collection (or organization) this host does not serve.
        let fits = match parts.len() {
            2 | 3 => true,
            4 => parts[0].eq_ignore_ascii_case("defaultcollection"),
            _ => false,
        };
        if !fits {
            return None;
        }
    }
    Some(Target { host, organization })
}

enum Token {
    Pat(String),
    Entra(String),
}

impl Token {
    fn value(&self) -> &str {
        match self {
            Self::Pat(value) | Self::Entra(value) => value,
        }
    }
    fn authorization(&self) -> String {
        match self {
            Self::Pat(pat) => format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode(format!(":{pat}"))
            ),
            Self::Entra(token) => format!("Bearer {token}"),
        }
    }
}

/// Reads the Azure login on demand; every call reads the token again.
pub struct AzureCredentials {
    config: AzureCredentialConfig,
    probe: Arc<dyn IdentityProbe>,
    accounts: Mutex<HashMap<[u8; 32], String>>,
}

impl std::fmt::Debug for AzureCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AzureCredentials").finish_non_exhaustive()
    }
}

impl AzureCredentials {
    pub fn new(config: AzureCredentialConfig) -> Arc<Self> {
        let probe = config.probe.clone().unwrap_or_else(|| {
            // A client without the redirect refusal, HTTPS-only rule and timeout is never used:
            // if it cannot be built, no identity can be verified and no snapshot is made.
            match reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(PROBE_TIMEOUT)
                .https_only(true)
                .build()
            {
                Ok(client) => Arc::new(HttpProbe { client }) as Arc<dyn IdentityProbe>,
                Err(_) => Arc::new(NoProbe),
            }
        });
        Arc::new(Self {
            config,
            probe,
            accounts: Mutex::new(HashMap::new()),
        })
    }

    /// A source for an Azure DevOps Services host, or None when this host gets no CLI/env login
    /// (another forge, an Azure DevOps Server host, or dev.azure.com without a repository naming
    /// the organization). The source reads the login again for every snapshot.
    pub fn source(
        self: &Arc<Self>,
        host: &str,
        repository: Option<&str>,
    ) -> Option<Arc<dyn CredentialSource>> {
        let target = target(host, repository)?;
        Some(Arc::new(AzureCredentialSource {
            credentials: self.clone(),
            target,
        }))
    }

    /// One fresh snapshot, or the reason none can be made. Dropping the future kills the az child.
    pub async fn resolve(
        self: &Arc<Self>,
        host: &str,
        repository: Option<&str>,
    ) -> Result<CredentialSnapshot, AzureCredentialProblem> {
        let target = target(host, repository).ok_or(AzureCredentialProblem::NotApplicable)?;
        self.read(&target).await
    }

    async fn read(&self, target: &Target) -> Result<CredentialSnapshot, AzureCredentialProblem> {
        let token = match self.environment_pat() {
            Some(pat) => Token::Pat(pat),
            None => Token::Entra(self.az_token(target).await?),
        };
        let account = self.account(target, &token).await?;
        CredentialSnapshot::external(
            CredentialMetadata {
                provider: "azure-devops".to_owned(),
                origin: format!("https://{}", target.host),
                account: Some(account),
                secret_kind: None,
            },
            SecretValue::new(token.value().to_owned()),
        )
        .map_err(|_| AzureCredentialProblem::Failed {
            host: target.host.clone(),
        })
    }

    fn var(&self, key: &str) -> Option<OsString> {
        match &self.config.env {
            Some(env) => env.get(key).cloned(),
            None => std::env::var_os(key),
        }
    }

    /// az devops' own variable. It only ever reaches dev.azure.com or <org>.visualstudio.com:
    /// 'target' admits no other host.
    fn environment_pat(&self) -> Option<String> {
        let value = self.var(PAT_VARIABLE)?.into_string().ok()?;
        let value = value.trim();
        valid_token(value).then(|| value.to_owned())
    }

    async fn az_token(&self, target: &Target) -> Result<String, AzureCredentialProblem> {
        let host = || target.host.clone();
        let Some((program, prefix)) = self.find_az() else {
            return Err(AzureCredentialProblem::AzMissing { host: host() });
        };
        let mut args: Vec<&str> = prefix.iter().map(String::as_str).collect();
        args.extend([
            "account",
            "get-access-token",
            "--resource",
            AZURE_DEVOPS_RESOURCE,
            "--query",
            "accessToken",
            "--output",
            "tsv",
            "--only-show-errors",
        ]);
        let output = run(
            &program,
            &args,
            self.child_env(&program),
            None,
            self.config.timeout.unwrap_or(CLI_TIMEOUT),
        )
        .await
        .map_err(|error| match error {
            RunError::NotFound => AzureCredentialProblem::AzMissing { host: host() },
            RunError::Failed | RunError::TimedOut => {
                AzureCredentialProblem::Failed { host: host() }
            }
            RunError::Fenced(reason) => AzureCredentialProblem::Fenced { reason },
        })?;
        if !output.success {
            return Err(AzureCredentialProblem::NotSignedIn { host: host() });
        }
        String::from_utf8(output.stdout)
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|token| valid_token(token))
            .ok_or(AzureCredentialProblem::NotSignedIn { host: host() })
    }

    /// (program, leading arguments). On Windows az is a batch launcher; its bundled interpreter is
    /// run directly (v1/T3 azureCliLauncher.ts:20-45), so no cmd.exe stands between GOAT and az.
    fn find_az(&self) -> Option<(PathBuf, Vec<String>)> {
        let launcher = match &self.config.az_program {
            Some(program) => Some(program.clone()),
            None => {
                let mut dirs: Vec<PathBuf> = self
                    .var("PATH")
                    .map(|path| goat2_engine_api::path_env::executable_folders(&path).collect())
                    .unwrap_or_default();
                match &self.config.search_dirs {
                    Some(extra) => dirs.extend(extra.iter().cloned()),
                    None => dirs.extend(default_install_dirs(|key| self.var(key))),
                }
                let names: &[&str] = if cfg!(windows) {
                    &["az.cmd", "az.bat"]
                } else {
                    &["az"]
                };
                dirs.into_iter()
                    .filter(|dir| dir.is_absolute())
                    .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
                    .find(|candidate| is_file(candidate))
            }
        }?;
        if cfg!(windows) {
            windows_interpreter(&launcher).map(|python| {
                (
                    python,
                    WINDOWS_AZ_ARGS
                        .iter()
                        .map(|arg| (*arg).to_owned())
                        .collect(),
                )
            })
        } else {
            Some((launcher, Vec::new()))
        }
    }

    fn child_env(&self, program: &Path) -> Vec<(String, OsString)> {
        let mut env: Vec<(String, OsString)> = ENV_ALLOWLIST
            .iter()
            .filter_map(|key| self.var(key).map(|value| ((*key).to_owned(), value)))
            .collect();
        if let Some(dir) = program.parent() {
            let mut paths = vec![dir.to_path_buf()];
            if let Some(path) = self.var("PATH") {
                paths.extend(goat2_engine_api::path_env::executable_folders(&path));
            }
            if let Ok(joined) = std::env::join_paths(paths) {
                env.retain(|(key, _)| key != "PATH");
                env.push(("PATH".to_owned(), joined));
            }
        }
        env.push(("AZURE_CORE_COLLECT_TELEMETRY".to_owned(), "no".into()));
        env.push(("AZURE_CORE_NO_COLOR".to_owned(), "true".into()));
        env.push(("AZURE_CORE_ONLY_SHOW_ERRORS".to_owned(), "true".into()));
        env.push(("AZURE_CORE_SURVEY_MESSAGE".to_owned(), "false".into()));
        env
    }

    async fn account(
        &self,
        target: &Target,
        token: &Token,
    ) -> Result<String, AzureCredentialProblem> {
        let key: [u8; 32] = Sha256::new()
            .chain_update(target.host.as_bytes())
            .chain_update([0u8])
            .chain_update(target.organization.as_bytes())
            .chain_update([0u8])
            .chain_update(token.value().as_bytes())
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
        let rejected = || AzureCredentialProblem::Rejected {
            host: target.host.clone(),
            organization: target.organization.clone(),
        };
        let unreachable = || AzureCredentialProblem::Unreachable {
            host: target.host.clone(),
        };
        let authorization = token.authorization();
        let base = format!("{}/_apis/connectionData", target.organization_url());
        // Orca's negotiation (azure-devops-api-request.ts:40-60): an API that only answers as
        // preview says so once with VssInvalidPreviewVersionException.
        let mut response = None;
        for version in ["7.1", "7.1-preview"] {
            let answer = self
                .probe
                .get(&format!("{base}?api-version={version}"), &authorization)
                .await
                .map_err(|_| unreachable())?;
            if answer.status == 400 && version == "7.1" && preview_required(&answer.body) {
                continue;
            }
            response = Some(answer);
            break;
        }
        let response = response.ok_or_else(unreachable)?;
        let media = response
            .content_type
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        // 203 + HTML and 3xx are Azure sending an unusable token to its sign-in page.
        match response.status {
            200 if media == "application/json" => {}
            200 | 203 | 300..=399 | 401 | 403 | 404 => return Err(rejected()),
            _ => return Err(unreachable()),
        }
        let account = serde_json::from_slice::<serde_json::Value>(&response.body)
            .ok()
            .and_then(|value| account_of(&value))
            .filter(|account| !account.contains(token.value()))
            .ok_or_else(rejected)?;
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        if accounts.len() >= ACCOUNT_CACHE_CAP {
            accounts.clear();
        }
        accounts.insert(key, account.clone());
        Ok(account)
    }
}

fn preview_required(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|value| value.get("typeKey")?.as_str().map(str::to_owned))
        .is_some_and(|key| key == "VssInvalidPreviewVersionException")
}

/// The sign-in name connectionData states, or None for no identity or the anonymous one.
fn account_of(value: &serde_json::Value) -> Option<String> {
    let user = value.get("authenticatedUser")?;
    let id = user.get("id")?.as_str()?;
    if !is_guid(id) || id.eq_ignore_ascii_case("aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa") {
        return None;
    }
    if let Some(descriptor) = user.get("descriptor").and_then(|d| d.as_str()) {
        let lower = descriptor.to_ascii_lowercase();
        if lower.starts_with("system:publicaccess") || lower.starts_with("system:anonymousrequest")
        {
            return None;
        }
    }
    let clean = |value: Option<&serde_json::Value>| {
        value
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control))
            .map(str::to_owned)
    };
    clean(user.pointer("/properties/Account/$value"))
        .or_else(|| clean(user.get("providerDisplayName")))
        .or_else(|| Some(id.to_ascii_lowercase()))
}

fn is_guid(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// 'CredentialSource' over the user's Azure login for one organization.
struct AzureCredentialSource {
    credentials: Arc<AzureCredentials>,
    target: Target,
}

#[async_trait]
impl CredentialSource for AzureCredentialSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        self.credentials
            .read(&self.target)
            .await
            .map_err(|_| CredentialError::Unavailable)
    }
}

fn valid_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 16 * 1024 && token.bytes().all(|b| b.is_ascii_graphic())
}

fn is_file(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file())
}

/// Arguments for the bundled interpreter on Windows (v1 AzureDevOpsCli.ts:416). `-I` (isolated mode) implies `-E`,
/// so Python ignores PYTHONUTF8 and PYTHONIOENCODING and its stdio would use the ANSI code page; `-X utf8` is an
/// option, which isolated mode keeps, so az's output and errors stay UTF-8
/// (fuck-powershell python-isolated-mode-ignores-utf8-env).
pub(super) const WINDOWS_AZ_ARGS: &[&str] = &["-X", "utf8", "-IBm", "azure.cli"];

/// v1/T3 azureCliLauncher.ts:20-45: the MSI and ZIP builds launch '<install>\python.exe -IBm
/// azure.cli' from 'wbin' and 'bin'; another tool's az.cmd beside a python.exe is not the CLI.
fn windows_interpreter(launcher: &Path) -> Option<PathBuf> {
    let extension = launcher.extension()?.to_str()?.to_ascii_lowercase();
    if extension != "cmd" && extension != "bat" {
        return None;
    }
    let directory = launcher.parent()?;
    let name = directory.file_name()?.to_str()?.to_ascii_lowercase();
    if name != "wbin" && name != "bin" {
        return None;
    }
    let install = directory.parent()?;
    let package = install
        .join("Lib")
        .join("site-packages")
        .join("azure")
        .join("cli");
    let interpreter = install.join("python.exe");
    (package.is_dir() && is_file(&interpreter)).then_some(interpreter)
}

fn default_install_dirs(var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = var(key) {
                dirs.push(
                    PathBuf::from(base)
                        .join("Microsoft SDKs")
                        .join("Azure")
                        .join("CLI2")
                        .join("wbin"),
                );
            }
        }
    } else {
        if cfg!(target_os = "macos") {
            dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        } else {
            dirs.extend(
                [
                    "/usr/bin",
                    "/usr/local/bin",
                    "/home/linuxbrew/.linuxbrew/bin",
                    "/snap/bin",
                ]
                .map(PathBuf::from),
            );
        }
        if let Some(home) = var("HOME").map(PathBuf::from) {
            dirs.push(home.join(".local").join("bin"));
        }
    }
    dirs
}

#[cfg(test)]
#[path = "azure_credentials_tests.rs"]
mod tests;
