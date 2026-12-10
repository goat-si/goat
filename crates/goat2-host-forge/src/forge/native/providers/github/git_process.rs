//! Credentialed git for the stacked pull request cascade (v1 `githubStackRebase.ts`): a scratch
//! repository in a temporary folder removed on drop, and git children that carry the pinned token
//! only as an `http.<remote>.extraheader` in their own environment, never in argv, a URL or git
//! config on disk.
//!
//! The child environment follows the helper's process boundary: only the variables the host lets
//! the helper see (`helper::ALLOWED_ENV_VARS`), then the helper's git rules
//! (`apps/forge-helper/src/host/process.ts` `processEnvironment`): no repository selectors, no
//! prompts or askpass, `LANGUAGE=C`, `GIT_OPTIONAL_LOCKS=0`, and `safe.bareRepository=explicit`,
//! `maintenance.auto=false`, `gc.auto=0` appended after the caller's config entries.

use std::process::Stdio;
use std::time::Duration;

use base64::Engine as _;
use goat2_engine_api::spawn_guard::NoConsoleWindow;
use tokio::io::AsyncReadExt;
use zeroize::Zeroizing;

use super::transport::{Ctx, GhError};
use crate::forge::helper::ALLOWED_ENV_VARS;

/// v1 `timeoutMs: 120_000` per git step.
const STEP_TIMEOUT: Duration = Duration::from_secs(120);
/// Output a step may print (rev-parse, merge-base): far more than they need.
const MAX_STDOUT: usize = 1024 * 1024;

/// One git step's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitOutput {
    pub exit_code: i32,
    pub stdout: String,
}

/// A scratch repository whose git children may talk to one remote with the pinned token.
pub(crate) struct CredentialedGit {
    directory: tempfile::TempDir,
    remote: String,
    config: Vec<(String, Zeroizing<String>)>,
}

impl std::fmt::Debug for CredentialedGit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CredentialedGit")
            .field("remote", &self.remote)
            .finish_non_exhaustive()
    }
}

impl CredentialedGit {
    /// v1 `remoteUrl`: `https://<host>/<owner>/<repo>.git`, or the caller's remote.
    pub fn remote_url(host: &str, repository: &str) -> String {
        format!(
            "https://{}/{repository}.git",
            host.trim().to_ascii_lowercase()
        )
    }

    /// The remote URL git is told to use.
    pub fn remote(&self) -> &str {
        &self.remote
    }

    /// Run `git <args>` in the scratch repository. A non-zero exit fails unless `allow_nonzero`;
    /// spawn failures and timeouts fail. Stderr is discarded: it is never shown or logged.
    pub async fn run(&self, args: &[&str], allow_nonzero: bool) -> Result<GitOutput, GhError> {
        let mut command = tokio::process::Command::new("git");
        command
            .args(args)
            .current_dir(self.directory.path())
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .no_console_window();
        for name in ALLOWED_ENV_VARS {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        for (name, value) in [
            ("LANGUAGE", "C"),
            ("GIT_OPTIONAL_LOCKS", "0"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GCM_INTERACTIVE", "never"),
            ("GIT_ASKPASS", ""),
            ("SSH_ASKPASS", ""),
            ("SSH_ASKPASS_REQUIRE", "never"),
        ] {
            command.env(name, value);
        }
        let safe = [
            ("safe.bareRepository", "explicit"),
            ("maintenance.auto", "false"),
            ("gc.auto", "0"),
        ];
        for (index, (key, value)) in self.config.iter().enumerate() {
            command.env(format!("GIT_CONFIG_KEY_{index}"), key);
            command.env(format!("GIT_CONFIG_VALUE_{index}"), value.as_str());
        }
        for (offset, (key, value)) in safe.iter().enumerate() {
            let index = self.config.len() + offset;
            command.env(format!("GIT_CONFIG_KEY_{index}"), key);
            command.env(format!("GIT_CONFIG_VALUE_{index}"), value);
        }
        command.env(
            "GIT_CONFIG_COUNT",
            (self.config.len() + safe.len()).to_string(),
        );
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            .map_err(|_| GhError::Request)?;
        let mut stdout = child.stdout.take().ok_or(GhError::Request)?;
        let work = async {
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let read = stdout
                    .read(&mut chunk)
                    .await
                    .map_err(|_| GhError::Request)?;
                if read == 0 {
                    break;
                }
                if buffer.len() + read > MAX_STDOUT {
                    return Err(GhError::Request);
                }
                buffer.extend_from_slice(&chunk[..read]);
            }
            let status = child.wait().await.map_err(|_| GhError::Request)?;
            Ok((status, buffer))
        };
        let (status, buffer) = tokio::time::timeout(STEP_TIMEOUT, work)
            .await
            .map_err(|_| GhError::Request)??;
        let exit_code = status.code().unwrap_or(-1);
        if exit_code != 0 && !allow_nonzero {
            return Err(GhError::Request);
        }
        Ok(GitOutput {
            exit_code,
            stdout: String::from_utf8_lossy(&buffer).into_owned(),
        })
    }
}

impl Ctx {
    /// A scratch repository for git steps against `remote` under the pinned credential
    /// (`AUTHORIZATION: basic base64(x-access-token:<token>)` as the remote's extra header, and the
    /// committer GOAT <noreply@goat.invalid>). The folder is removed when the value drops.
    pub fn credentialed_git(&self, remote: &str) -> Result<CredentialedGit, GhError> {
        let directory = tempfile::Builder::new()
            .prefix("goat-stack-rebase-")
            .tempdir()
            .map_err(|_| GhError::Request)?;
        let credential = Zeroizing::new(format!("x-access-token:{}", self.token().expose()));
        let authorization = Zeroizing::new(format!(
            "AUTHORIZATION: basic {}",
            base64::engine::general_purpose::STANDARD.encode(credential.as_bytes())
        ));
        Ok(CredentialedGit {
            directory,
            remote: remote.to_owned(),
            config: vec![
                (format!("http.{remote}.extraheader"), authorization),
                ("user.name".to_owned(), Zeroizing::new("GOAT".to_owned())),
                (
                    "user.email".to_owned(),
                    Zeroizing::new("noreply@goat.invalid".to_owned()),
                ),
            ],
        })
    }
}
