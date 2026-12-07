//! GitHub login of the user, for forge reads when GOAT stores no credential for the host.
//!
//! Order (GOAT 1 origin/dev packages/source-control-github/src/server/GitHubCredentials.ts:123-138,
//! 154-191, 225-241): the host's stored credential wins (resolved by the caller), then
//! GH_TOKEN/GITHUB_TOKEN for github.com, GH_ENTERPRISE_TOKEN/GITHUB_ENTERPRISE_TOKEN only for the
//! host named in GH_HOST, then 'gh auth token --hostname <host>'. gh answers only for hosts the user
//! signed in to, so a repository remote naming another host never receives a token. The token's
//! account is established with 'gh api user' before the snapshot is made, and every snapshot reads
//! the token again (CredentialSource contract, credentials.rs). No token reaches an error, a log or
//! a Debug string.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::credentials::{
    CredentialError, CredentialMetadata, CredentialSnapshot, CredentialSource,
};
use crate::secrets::SecretValue;
use crate::worktree::git::GroupGuard;

const CLI_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a killed gh child may take to be reaped before it is left to kill_on_drop.
const REAP_GRACE: Duration = Duration::from_secs(2);
const OUTPUT_CAP: u64 = 64 * 1024;
const ACCOUNT_CACHE_CAP: usize = 64;

/// Non-secret variables a gh child may see. Token variables are never forwarded; the one token a
/// child needs is set explicitly.
const ENV_ALLOWLIST: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "LANG",
    "LC_ALL",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "GH_CONFIG_DIR",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTPS_PROXY",
    "https_proxy",
    "NO_PROXY",
    "no_proxy",
    // Windows: gh keeps its config under %AppData% and its token in the credential manager.
    "SystemRoot",
    "SYSTEMROOT",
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

/// Where the CLI login is read from. Production uses the defaults (the host process environment,
/// PATH plus the usual install folders); tests point it at a fake gh and a fixed environment.
#[derive(Clone, Default)]
pub struct CliCredentialConfig {
    /// gh executable to run. None: search PATH, then the platform's usual install folders.
    pub gh_program: Option<PathBuf>,
    /// Environment read instead of the host process environment (tests).
    pub env: Option<HashMap<String, OsString>>,
    /// Install folders searched after PATH. None: the platform defaults.
    pub search_dirs: Option<Vec<PathBuf>>,
    /// Deadline for one gh run. None: 10 s.
    pub timeout: Option<Duration>,
}

/// Value-free: the injected environment may hold token variables.
impl std::fmt::Debug for CliCredentialConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut keys: Vec<&str> = self
            .env
            .iter()
            .flat_map(|env| env.keys().map(String::as_str))
            .collect();
        keys.sort_unstable();
        f.debug_struct("CliCredentialConfig")
            .field("gh_program", &self.gh_program)
            .field("env_keys", &self.env.as_ref().map(|_| keys))
            .field("search_dirs", &self.search_dirs)
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Why no CLI login could be used. Messages name the host and the command to run, never a value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliCredentialProblem {
    InvalidHost,
    GhMissing { host: String },
    NotSignedIn { host: String },
    Rejected { host: String },
    Unreachable { host: String },
    Failed { host: String },
}

impl CliCredentialProblem {
    pub fn message(&self) -> String {
        match self {
            Self::InvalidHost => "The repository's forge host name is not valid.".to_owned(),
            Self::GhMissing { host } => format!(
                "No forge credential is configured for {host}, and GitHub CLI (gh) was not found on this host. Install gh from https://cli.github.com, run `gh auth login --hostname {host}`, then retry."
            ),
            Self::NotSignedIn { host } if host == "github.com" => "GitHub CLI is not signed in to github.com on this host. Run `gh auth login --hostname github.com`, then retry.".to_owned(),
            Self::NotSignedIn { host } => format!(
                "No forge credential is configured for {host}. For GitHub Enterprise, run `gh auth login --hostname {host}` on this host, then retry."
            ),
            Self::Rejected { host } => format!(
                "GitHub rejected the login for {host}. Run `gh auth refresh --hostname {host}` (or `gh auth login --hostname {host}`), then retry."
            ),
            Self::Unreachable { host } => format!(
                "Could not reach {host} to check the GitHub login. Check the network, then retry."
            ),
            Self::Failed { host } => format!(
                "GitHub CLI could not read its login for {host}. Run `gh auth status --hostname {host}` to check it, then retry."
            ),
        }
    }
}

type Resolution = Result<CredentialSnapshot, CliCredentialProblem>;

/// Reads the CLI login on demand; every call runs gh again (no token is kept between calls).
pub struct CliCredentials {
    config: CliCredentialConfig,
    accounts: Mutex<HashMap<[u8; 32], String>>,
}

impl std::fmt::Debug for CliCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CliCredentials").finish_non_exhaustive()
    }
}

impl CliCredentials {
    pub(super) fn is_github_host(&self, host: &str) -> bool {
        host == "github.com"
            || host.ends_with(".ghe.com")
            || self
                .var("GH_HOST")
                .and_then(|v| v.into_string().ok())
                .and_then(|v| normalize_host(&v))
                .is_some_and(|v| v == host)
    }

    pub(super) fn gitlab_environment_token(&self, host: &str) -> Option<String> {
        if host != "gitlab.com" && !self.is_gitlab_host(host) {
            return None;
        }
        ["GITLAB_TOKEN", "GITLAB_ACCESS_TOKEN", "OAUTH_TOKEN"]
            .iter()
            .find_map(|key| {
                let value = self.var(key)?.into_string().ok()?;
                let value = value.trim();
                valid_token(value).then(|| value.to_owned())
            })
    }

    pub(super) fn gitlab_source(self: &Arc<Self>, host: &str) -> GitLabEnvSource {
        GitLabEnvSource {
            credentials: self.clone(),
            host: host.to_owned(),
        }
    }

    pub(super) async fn resolve_gitlab_env(&self, host: &str) -> Resolution {
        let host = normalize_host(host).ok_or(CliCredentialProblem::InvalidHost)?;
        let token = self
            .gitlab_environment_token(&host)
            .ok_or_else(|| CliCredentialProblem::NotSignedIn { host: host.clone() })?;
        let program = self
            .find_program("glab")
            .ok_or_else(|| CliCredentialProblem::GhMissing { host: host.clone() })?;
        let key: [u8; 32] = Sha256::new()
            .chain_update(b"gitlab\0")
            .chain_update(host.as_bytes())
            .chain_update([0])
            .chain_update(token.as_bytes())
            .finalize()
            .into();
        let cached = self
            .accounts
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned();
        let account = if let Some(account) = cached {
            account
        } else {
            let dir = tempfile::Builder::new()
                .prefix("goat2-glab-account-")
                .tempdir()
                .map_err(|_| CliCredentialProblem::Failed { host: host.clone() })?;
            let mut env = self.base_env(&program);
            env.retain(|(k, _)| !matches!(k.as_str(), "HOME" | "USERPROFILE" | "XDG_CONFIG_HOME"));
            for name in [
                "HOME",
                "USERPROFILE",
                "XDG_CONFIG_HOME",
                "GLAB_CONFIG_DIR",
                "GITLAB_CONFIG_DIR",
            ] {
                env.push((name.to_owned(), dir.path().into()));
            }
            env.push(("GITLAB_HOST".into(), host.clone().into()));
            env.push(("GITLAB_TOKEN".into(), token.clone().into()));
            let output = run(
                &program,
                &["api", "user", "--hostname", &host],
                env,
                self.timeout(),
            )
            .await
            .map_err(|e| e.problem(&host))?;
            if !output.success {
                return Err(CliCredentialProblem::Rejected { host });
            }
            let value: serde_json::Value = serde_json::from_slice(&output.stdout)
                .map_err(|_| CliCredentialProblem::Failed { host: host.clone() })?;
            let account = value
                .get("username")
                .and_then(|v| v.as_str())
                .filter(|v| valid_account(v) && !v.contains(&token))
                .ok_or_else(|| CliCredentialProblem::Failed { host: host.clone() })?
                .to_owned();
            let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
            if accounts.len() >= ACCOUNT_CACHE_CAP {
                accounts.clear();
            }
            accounts.insert(key, account.clone());
            account
        };
        CredentialSnapshot::external(
            CredentialMetadata {
                provider: "gitlab".into(),
                origin: format!("https://{host}"),
                account: Some(account),
                secret_kind: None,
            },
            SecretValue::new(token),
        )
        .map_err(|_| CliCredentialProblem::Failed { host })
    }
    pub(super) fn is_gitlab_host(&self, host: &str) -> bool {
        self.var("GITLAB_HOST")
            .and_then(|value| value.into_string().ok())
            .and_then(|value| normalize_host(&value))
            .is_some_and(|configured| configured == host)
    }

    pub fn new(config: CliCredentialConfig) -> Arc<Self> {
        Arc::new(Self {
            config,
            accounts: Mutex::new(HashMap::new()),
        })
    }

    /// A source that reads the login again on every snapshot.
    pub fn source(self: &Arc<Self>, host: &str) -> CliCredentialSource {
        CliCredentialSource {
            credentials: self.clone(),
            host: host.to_owned(),
        }
    }

    /// One fresh snapshot for 'host', or the reason none can be made. Dropping the future kills the
    /// gh child it is waiting on (process group guard and kill_on_drop in 'run').
    pub async fn resolve(self: &Arc<Self>, host: &str) -> Resolution {
        let host = normalize_host(host).ok_or(CliCredentialProblem::InvalidHost)?;
        self.read(&host).await
    }

    async fn read(&self, host: &str) -> Resolution {
        let env_token = self.environment_token(host);
        let gh = self.find_gh();
        let Some(gh) = gh else {
            // Without gh the account of an environment token cannot be established: fail closed.
            return Err(CliCredentialProblem::GhMissing {
                host: host.to_owned(),
            });
        };
        let token = match env_token {
            Some(token) => token,
            None => self.gh_token(&gh, host).await?,
        };
        let account = self.account(&gh, host, &token).await?;
        CredentialSnapshot::external(
            CredentialMetadata {
                provider: "github".to_owned(),
                origin: format!("https://{host}"),
                account: Some(account),
                secret_kind: None,
            },
            SecretValue::new(token),
        )
        .map_err(|_| CliCredentialProblem::Failed {
            host: host.to_owned(),
        })
    }

    fn timeout(&self) -> Duration {
        self.config.timeout.unwrap_or(CLI_TIMEOUT)
    }

    fn var(&self, key: &str) -> Option<OsString> {
        match &self.config.env {
            Some(env) => env.get(key).cloned(),
            None => std::env::var_os(key),
        }
    }

    fn environment_token(&self, host: &str) -> Option<String> {
        let names: &[&str] = if host == "github.com" {
            &["GH_TOKEN", "GITHUB_TOKEN"]
        } else if self
            .var("GH_HOST")
            .and_then(|v| v.into_string().ok())
            .is_some_and(|v| v.trim().to_ascii_lowercase() == host)
        {
            &["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"]
        } else {
            &[]
        };
        names.iter().find_map(|name| {
            let value = self.var(name)?.into_string().ok()?;
            let value = value.trim();
            valid_token(value).then(|| value.to_owned())
        })
    }

    fn find_gh(&self) -> Option<PathBuf> {
        if let Some(program) = &self.config.gh_program {
            return Some(program.clone());
        }
        self.find_program("gh")
    }

    fn find_program(&self, program: &str) -> Option<PathBuf> {
        let mut dirs: Vec<PathBuf> = self
            .var("PATH")
            .map(|path| goat2_engine_api::path_env::executable_folders(&path).collect())
            .unwrap_or_default();
        match &self.config.search_dirs {
            Some(extra) => dirs.extend(extra.iter().cloned()),
            None => dirs.extend(default_install_dirs(|key| self.var(key))),
        }
        let name = if cfg!(windows) {
            format!("{program}.exe")
        } else {
            program.to_owned()
        };
        dirs.into_iter()
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(&name))
            .find(|candidate| is_executable(candidate))
    }

    fn base_env(&self, gh: &Path) -> Vec<(String, OsString)> {
        let mut env: Vec<(String, OsString)> = ENV_ALLOWLIST
            .iter()
            .filter_map(|key| self.var(key).map(|value| ((*key).to_owned(), value)))
            .collect();
        // gh found outside PATH (launchd/systemd/service PATH): its own folder goes first.
        if let Some(dir) = gh.parent() {
            let mut paths = vec![dir.to_path_buf()];
            if let Some(path) = self.var("PATH") {
                paths.extend(goat2_engine_api::path_env::executable_folders(&path));
            }
            if let Ok(joined) = std::env::join_paths(paths) {
                env.retain(|(key, _)| key != "PATH");
                env.push(("PATH".to_owned(), joined));
            }
        }
        env.push(("GH_PROMPT_DISABLED".to_owned(), "1".into()));
        env.push(("GH_NO_UPDATE_NOTIFIER".to_owned(), "1".into()));
        env.push(("NO_COLOR".to_owned(), "1".into()));
        env
    }

    async fn gh_token(&self, gh: &Path, host: &str) -> Result<String, CliCredentialProblem> {
        let output = run(
            gh,
            &["auth", "token", "--hostname", host],
            self.base_env(gh),
            self.timeout(),
        )
        .await
        .map_err(|error| error.problem(host))?;
        if !output.success {
            return Err(CliCredentialProblem::NotSignedIn {
                host: host.to_owned(),
            });
        }
        let token = String::from_utf8(output.stdout)
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|token| valid_token(token));
        token.ok_or(CliCredentialProblem::NotSignedIn {
            host: host.to_owned(),
        })
    }

    async fn account(
        &self,
        gh: &Path,
        host: &str,
        token: &str,
    ) -> Result<String, CliCredentialProblem> {
        let key: [u8; 32] = Sha256::new()
            .chain_update(host.as_bytes())
            .chain_update([0u8])
            .chain_update(token.as_bytes())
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
        // An empty gh config: gh can only use the token given here, never another stored login,
        // so the account read is the account of this token (or the read fails).
        let config_dir = tempfile::Builder::new()
            .prefix("goat2-gh-account-")
            .tempdir()
            .map_err(|_| CliCredentialProblem::Failed {
                host: host.to_owned(),
            })?;
        let mut env = self.base_env(gh);
        env.retain(|(key, _)| key != "GH_CONFIG_DIR");
        env.push(("GH_CONFIG_DIR".to_owned(), config_dir.path().into()));
        // gh reads GH_TOKEN for github.com and *.ghe.com, GH_ENTERPRISE_TOKEN for other hosts.
        if uses_gh_token(host) {
            env.push(("GH_TOKEN".to_owned(), token.into()));
        } else {
            env.push(("GH_HOST".to_owned(), host.into()));
            env.push(("GH_ENTERPRISE_TOKEN".to_owned(), token.into()));
        }
        let output = run(
            gh,
            &["api", "--hostname", host, "user", "--jq", ".login"],
            env,
            self.timeout(),
        )
        .await
        .map_err(|error| error.problem(host))?;
        if !output.success {
            let stderr = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
            return Err(
                if stderr.contains("http 401") || stderr.contains("bad credentials") {
                    CliCredentialProblem::Rejected {
                        host: host.to_owned(),
                    }
                } else {
                    CliCredentialProblem::Unreachable {
                        host: host.to_owned(),
                    }
                },
            );
        }
        let account = String::from_utf8(output.stdout)
            .ok()
            .map(|text| text.trim().to_owned())
            .filter(|login| valid_account(login) && !login.contains(token))
            .ok_or(CliCredentialProblem::Failed {
                host: host.to_owned(),
            })?;
        let mut accounts = self.accounts.lock().unwrap_or_else(|e| e.into_inner());
        if accounts.len() >= ACCOUNT_CACHE_CAP {
            accounts.clear();
        }
        accounts.insert(key, account.clone());
        Ok(account)
    }
}

pub(super) struct GitLabEnvSource {
    credentials: Arc<CliCredentials>,
    host: String,
}

#[async_trait]
impl CredentialSource for GitLabEnvSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        self.credentials
            .resolve_gitlab_env(&self.host)
            .await
            .map_err(|_| CredentialError::Unavailable)
    }
}

/// 'CredentialSource' over the user's CLI login for one host.
pub struct CliCredentialSource {
    credentials: Arc<CliCredentials>,
    host: String,
}

#[async_trait]
impl CredentialSource for CliCredentialSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        self.credentials
            .resolve(&self.host)
            .await
            .map_err(|_| CredentialError::Unavailable)
    }
}

/// gh's own rule for which variable carries a host's token (gh help environment).
fn uses_gh_token(host: &str) -> bool {
    let name = host.split(':').next().unwrap_or(host);
    name == "github.com" || name.ends_with(".ghe.com")
}

/// Lowercase bare host name with an optional port; anything else never reaches a child process.
pub fn normalize_host(host: &str) -> Option<String> {
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host.as_str(), None),
    };
    if let Some(port) = port
        && (port.is_empty()
            || port.len() > 5
            || !port.bytes().all(|b| b.is_ascii_digit())
            || port.parse::<u32>().map_or(true, |p| p == 0 || p > 65_535))
    {
        return None;
    }
    let labels_ok = name.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    labels_ok.then_some(host)
}

fn valid_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 4096
        && !token.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn valid_account(login: &str) -> bool {
    !login.is_empty()
        && login.len() <= 100
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn default_install_dirs(var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let home = var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let mut dirs: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        for (key, rest) in [
            ("ProgramFiles", "GitHub CLI"),
            ("ProgramFiles(x86)", "GitHub CLI"),
            ("LOCALAPPDATA", "Programs\\GitHub CLI"),
            ("LOCALAPPDATA", "Microsoft\\WinGet\\Links"),
            ("ProgramData", "chocolatey\\bin"),
        ] {
            if let Some(base) = var(key) {
                dirs.push(PathBuf::from(base).join(rest));
            }
        }
        if let Some(home) = &home {
            dirs.push(home.join("scoop").join("shims"));
        }
    } else {
        if cfg!(target_os = "macos") {
            dirs.extend(
                ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"].map(PathBuf::from),
            );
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
        if let Some(home) = &home {
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".linuxbrew").join("bin"));
        }
    }
    dirs
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

struct CliOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

enum RunError {
    NotFound,
    Failed,
    TimedOut,
}

impl RunError {
    fn problem(self, host: &str) -> CliCredentialProblem {
        let host = host.to_owned();
        match self {
            Self::NotFound => CliCredentialProblem::GhMissing { host },
            Self::Failed | Self::TimedOut => CliCredentialProblem::Failed { host },
        }
    }
}

async fn run(
    program: &Path,
    args: &[&str],
    env: Vec<(String, OsString)>,
    timeout: Duration,
) -> Result<CliOutput, RunError> {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .envs(env)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(dir) = program.parent().filter(|dir| dir.is_dir()) {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    cmd.process_group(0);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console window per gh call.
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            RunError::NotFound
        } else {
            RunError::Failed
        }
    })?;
    let mut guard = GroupGuard::new(child.id());
    let mut stdout = child.stdout.take().ok_or(RunError::Failed)?;
    let mut stderr = child.stderr.take().ok_or(RunError::Failed)?;
    let deadline = tokio::time::Instant::now() + timeout;
    let mut out = Vec::new();
    let mut err = Vec::new();
    // Pipes first, then reap: until the leader is reaped its process group id stays reserved, so
    // the guard can never signal a reused group.
    let pipes = async {
        let mut limited_out = (&mut stdout).take(OUTPUT_CAP);
        let mut limited_err = (&mut stderr).take(OUTPUT_CAP);
        let (read_out, read_err) = tokio::join!(
            limited_out.read_to_end(&mut out),
            limited_err.read_to_end(&mut err)
        );
        read_out.and(read_err)
    };
    let failure = match tokio::time::timeout_at(deadline, pipes).await {
        Ok(Ok(_)) => None,
        Ok(Err(_)) => Some(RunError::Failed),
        Err(_) => Some(RunError::TimedOut),
    };
    if let Some(failure) = failure {
        stop(&mut child, &mut guard).await;
        return Err(failure);
    }
    match tokio::time::timeout_at(deadline, child.wait()).await {
        Ok(Ok(status)) => {
            guard.disarm();
            Ok(CliOutput {
                success: status.success(),
                stdout: out,
                stderr: err,
            })
        }
        Ok(Err(_)) => {
            guard.disarm();
            Err(RunError::Failed)
        }
        Err(_) => {
            stop(&mut child, &mut guard).await;
            Err(RunError::TimedOut)
        }
    }
}

/// Kill a gh child that overran or failed: its process group on Unix (descendants included), the
/// child itself on every platform, then a bounded reap. A child that is still not reaped is left
/// to the guard's drop (Unix group kill while the leader is unreaped) and kill_on_drop.
async fn stop(child: &mut tokio::process::Child, guard: &mut GroupGuard) {
    guard.kill();
    let _ = child.start_kill();
    if tokio::time::timeout(REAP_GRACE, child.wait()).await.is_ok() {
        guard.disarm();
    }
}

#[cfg(test)]
#[path = "cli_credentials_tests.rs"]
mod tests;
