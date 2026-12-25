//! Native glab credential source; see gitlab.ts `readGitLabCliCredential`, `cliToken`,
//! `cliFingerprint` and `materialize`, and gitlabRedirectProbe.ts `resolveGitLabBinary`.

use super::{GitLabApi, Shared};
use crate::forge::fenced_starts;
use crate::forge::{
    ForgeError,
    credentials::{
        CredentialError, CredentialIdentity, CredentialMetadata, CredentialSnapshot,
        CredentialSource,
    },
};
use crate::secrets::SecretValue;
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{io::AsyncReadExt, process::Command};

#[derive(Clone, Debug, Default)]
pub(crate) struct Glab {
    executable: Option<PathBuf>,
}

#[derive(Clone)]
pub(crate) struct Binary {
    path: PathBuf,
    pub(crate) version: String,
    digest: String,
}

impl Glab {
    pub(crate) fn from_path() -> Self {
        Self::default()
    }
    #[cfg(test)]
    pub(crate) fn at(executable: PathBuf) -> Self {
        Self {
            executable: Some(executable),
        }
    }

    /// gitlabRedirectProbe.ts `resolveGitLabBinary`.
    pub(crate) async fn resolve(&self) -> Option<Binary> {
        let paths: Vec<PathBuf> = match &self.executable {
            Some(path) => vec![path.clone()],
            None => std::env::var_os("PATH")
                .map(|p| {
                    goat2_engine_api::path_env::split_paths(&p)
                        .filter(|p| !p.as_os_str().is_empty())
                        .map(|p| p.join(if cfg!(windows) { "glab.exe" } else { "glab" }))
                        .collect()
                })
                .unwrap_or_default(),
        };
        for path in paths {
            let Ok(path) = tokio::fs::canonicalize(path).await else {
                continue;
            };
            let Ok(meta) = tokio::fs::metadata(&path).await else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if meta.permissions().mode() & 0o111 == 0 {
                    continue;
                }
            }
            let Ok(version) = run(&path, &["--version"], None, None, 4096).await else {
                continue;
            };
            let version = version.trim().to_owned();
            if version.is_empty() {
                continue;
            }
            let Ok(digest) = binary_digest(&path).await else {
                continue;
            };
            return Some(Binary {
                path,
                version,
                digest,
            });
        }
        None
    }
}

async fn binary_digest(path: &Path) -> Result<String, ForgeError> {
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|_| ForgeError::Unavailable)?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 16384];
    loop {
        let n = file
            .read(&mut buffer)
            .await
            .map_err(|_| ForgeError::Unavailable)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// Run a child with an allowlisted environment and bounded output. It never calls `glab api`:
/// native HTTP uses ForgeHttpClient's origin and redirect checks, so the CLI redirect probe is unnecessary.
async fn run(
    path: &Path,
    args: &[&str],
    cwd: Option<&Path>,
    host: Option<&str>,
    cap: usize,
) -> Result<String, ForgeError> {
    let configure = |cmd: &mut std::process::Command| {
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(cmd);
        cmd.args(args).env_clear();
        for name in [
            "PATH",
            "HOME",
            "USER",
            "LOGNAME",
            "XDG_CONFIG_HOME",
            "GLAB_CONFIG_DIR",
            "GITLAB_CONFIG_DIR",
            "LANG",
            "LC_ALL",
            "TMPDIR",
            "DBUS_SESSION_BUS_ADDRESS",
        ]
        .into_iter()
        .chain(crate::forge::child_env::WINDOWS_BASE_ENV)
        {
            if let Some(value) = std::env::var_os(name) {
                cmd.env(name, value);
            }
        }
        if let Some(host) = host {
            cmd.env("GITLAB_HOST", host);
        }
        if let Some(cwd) = cwd {
            cmd.current_dir(cwd);
        }
    };
    let plain = |cmd: &mut Command| {
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            .map(|child| (child, goat2_engine_api::spawn_guard::ProcessTree::default()))
    };
    let folder = cwd.map_or_else(fenced_starts::anywhere, Path::to_path_buf);
    let mut child = fenced_starts::start(path, &folder, &[], false, configure, plain)
        .await
        .map_err(|_| ForgeError::Unavailable)?
        .ignore_errors()
        .child;
    let stdout = child.stdout.take().ok_or(ForgeError::Unavailable)?;
    let operation = async {
        let mut bytes = Vec::new();
        stdout
            .take((cap + 1) as u64)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| ForgeError::Unavailable)?;
        if bytes.len() > cap {
            return Err(ForgeError::Unavailable);
        }
        let status = child.wait().await.map_err(|_| ForgeError::Unavailable)?;
        if !status.success() {
            return Err(ForgeError::Unavailable);
        }
        String::from_utf8(bytes).map_err(|_| ForgeError::Unavailable)
    };
    tokio::time::timeout(Duration::from_secs(5), operation)
        .await
        .map_err(|_| ForgeError::Unavailable)?
}

fn host(origin: &str) -> Result<String, ForgeError> {
    let url = url::Url::parse(origin).map_err(|_| ForgeError::Unavailable)?;
    if url.scheme() != "https"
        || url.origin().ascii_serialization() != origin
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(ForgeError::Unavailable);
    }
    let name = url.host_str().ok_or(ForgeError::Unavailable)?;
    Ok(match url.port() {
        Some(port) => format!("{name}:{port}"),
        None => name.to_owned(),
    })
}

async fn token(binary: &Binary, host: &str, cwd: Option<&Path>) -> Result<SecretValue, ForgeError> {
    let text = run(
        &binary.path,
        &["auth", "token", "--hostname", host],
        cwd,
        Some(host),
        16384,
    )
    .await?;
    let text = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    if text.is_empty() || text.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ForgeError::Unavailable);
    }
    Ok(SecretValue::new(text))
}

pub(super) fn fingerprint(
    binary: &Binary,
    host: &str,
    token: &SecretValue,
) -> Result<String, ForgeError> {
    let path = binary.path.to_str().ok_or(ForgeError::Unavailable)?;
    let tuple = serde_json::to_vec(&(path, &binary.version, &binary.digest, host, token.expose()))
        .map_err(|_| ForgeError::Unavailable)?;
    Ok(format!("glab-cli:{:x}", Sha256::digest(tuple)))
}

pub(crate) fn valid_account(account: &str, token: &SecretValue, expected: Option<&str>) -> bool {
    !account.is_empty()
        && account.len() <= 128
        && !account.contains(token.expose())
        && expected.is_none_or(|e| e == account)
        && account.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_alphanumeric() || b == b'_' || (i > 0 && (b == b'.' || b == b'-'))
        })
}

/// gitlab.ts `materialize`: bind the newly read token to the previously admitted binary and token.
pub(crate) async fn materialize(
    shared: &Shared,
    identity: &CredentialIdentity,
) -> Result<SecretValue, ForgeError> {
    let host = host(identity.origin())?;
    let binary = shared.glab.resolve().await.ok_or(ForgeError::Unavailable)?;
    let value = token(&binary, &host, None).await?;
    if binary_digest(&binary.path).await? != binary.digest
        || fingerprint(&binary, &host, &value)? != identity.source_fingerprint()
    {
        return Err(ForgeError::Unavailable);
    }
    Ok(value)
}

struct GlabSource {
    shared: Arc<Shared>,
    cwd: PathBuf,
    origin: String,
    account: Option<String>,
}
#[async_trait]
impl CredentialSource for GlabSource {
    async fn snapshot(&self) -> Result<CredentialSnapshot, CredentialError> {
        if self.cwd.to_str().is_none_or(str::is_empty) {
            return Err(CredentialError::Invalid);
        }
        let work = async {
            let host = host(&self.origin)?;
            let binary = self
                .shared
                .glab
                .resolve()
                .await
                .ok_or(ForgeError::Unavailable)?;
            let value = token(&binary, &host, Some(&self.cwd)).await?;
            let client = self.shared.client(&self.origin)?;
            let temporary = CredentialSnapshot::external(
                CredentialMetadata {
                    provider: "gitlab".into(),
                    origin: self.origin.clone(),
                    account: Some("credential-probe".into()),
                    secret_kind: None,
                },
                value.clone(),
            )
            .map_err(|_| ForgeError::Unavailable)?;
            let api = GitLabApi::new(client, value.clone(), temporary.identity().clone());
            // CredentialError has no rate-limit variant: every failed acquisition is Unavailable.
            let user = api
                .get_json("user")
                .await
                .map_err(|_| ForgeError::Unavailable)?;
            let account = user
                .get("username")
                .and_then(serde_json::Value::as_str)
                .ok_or(ForgeError::Unavailable)?;
            if !valid_account(account, &value, self.account.as_deref())
                || binary_digest(&binary.path).await? != binary.digest
            {
                return Err(ForgeError::Unavailable);
            }
            let current = token(&binary, &host, Some(&self.cwd)).await?;
            if current.expose() != value.expose() {
                return Err(ForgeError::Unavailable);
            }
            let fp = fingerprint(&binary, &host, &value)?;
            CredentialSnapshot::gitlab_cli(
                CredentialMetadata {
                    provider: "gitlab".into(),
                    origin: self.origin.clone(),
                    account: Some(account.to_owned()),
                    secret_kind: None,
                },
                fp,
            )
            .map_err(|_| ForgeError::Unavailable)
        };
        work.await.map_err(|_| CredentialError::Unavailable)
    }
}
pub(crate) fn source(
    shared: Arc<Shared>,
    cwd: PathBuf,
    origin: String,
    account: Option<String>,
) -> Arc<dyn CredentialSource> {
    Arc::new(GlabSource {
        shared,
        cwd,
        origin,
        account,
    })
}
