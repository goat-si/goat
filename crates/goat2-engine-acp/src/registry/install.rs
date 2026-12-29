//! Managed installs of registry agents, from v1 `AcpRegistrySupport.ts` at 916b5ccc1b2: the command
//! runner (`:717-800`), package install receipts (`:169-180,802-881`), npm and uv discovery and
//! install (`:883-1151`), the install lock (`:1153-1178`), install-root checks (`:1180-1207`),
//! binary download and extraction (`:1209-1444`), managed binary directories (`:229-318`) and
//! uninstall (`:1867-1957`). Messages and limits are v1's.
//!
//! Everything lives under caller-supplied directories: `cache_dir` (v1 `providerStatusCacheDir`,
//! holding `acp-registry/`) and `tools_dir` (v1 `<baseDir>/tools`). Nothing here knows `~/.goat2`.

mod binary;
mod download;
mod error;
mod managed;
mod package;
mod receipt;

#[cfg(all(test, unix))]
mod receipt_tests;
#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
mod windows_tree_tests;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

#[cfg(all(test, unix))]
use async_trait::async_trait;
#[cfg(all(test, unix))]
use futures::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

use super::command_path::{self, Environment};
use super::contracts::AcpRegistryOperationErrorReason as Reason;
use super::index::Agent;
use super::platform_target;

pub use binary::BinaryPaths;
pub use download::{ArchiveDownload, ByteStream, HttpsDownload};
pub use error::RegistryError;
pub use receipt::{PackageInstallReceipt, PackageKind};

#[cfg(test)]
pub(crate) use download::http_stream;
pub(crate) use error::{Fault, OrRegistry};
pub(crate) use receipt::bounded_agent_id;

/// v1 `AcpRegistrySupport.ts:74-88`.
pub const MAX_ARCHIVE_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_COMMAND_OUTPUT_BYTES: usize = 1024 * 1024;
/// Install errors become the provider status message; npm and uv print the actionable error last.
pub const MAX_COMMAND_ERROR_TAIL_CHARS: usize = 1_000;
pub const MAX_PACKAGE_MANIFEST_BYTES: u64 = 1024 * 1024;
pub const ARCHIVE_REQUEST_TIMEOUT: Duration = Duration::from_secs(20 * 60);
pub const PACKAGE_INSTALL_TIMEOUT: Duration = Duration::from_secs(20 * 60);
pub const PACKAGE_QUERY_TIMEOUT: Duration = Duration::from_secs(30);
/// How long an install waits for another install of the same agent (#4769): the other one's
/// download or package install plus its checks. v1 (`AcpRegistrySupport.ts:468-471`) waited 30 s and
/// took over a lock untouched for 5 minutes, which a 20 minute download could still hold.
pub const INSTALL_LOCK_WAIT: Duration = Duration::from_secs(22 * 60);
pub const PREPARED_BINARY_RESERVATION: Duration = Duration::from_secs(30);

/// JavaScript `encodeURIComponent` (versions become directory names).
pub fn encode_uri_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn exists(path: &Path) -> bool {
    path.try_exists().unwrap_or(false)
}

/// `segments` (a normalized command path) under `root`.
fn join_segments(root: PathBuf, segments: &[String]) -> PathBuf {
    segments
        .iter()
        .fold(root, |path, segment| path.join(segment))
}

/// The first `length` hexadecimal characters of `text`'s SHA-256, for file names.
fn hex_digest(text: &str, length: usize) -> String {
    let mut digest: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    digest.truncate(length);
    digest
}

/// Options for [run_command] (v1 `runCommand` options).
pub(crate) struct RunOptions<'a> {
    pub env: Option<&'a Environment>,
    pub timeout: Option<Duration>,
    pub truncated_reason: Reason,
    pub max_stdout: usize,
    /// How messages name the command (`npm`, `uv`); None names it by its path with the home
    /// directory written as `~`.
    pub label: Option<&'a str>,
}

impl Default for RunOptions<'_> {
    fn default() -> Self {
        Self {
            env: None,
            timeout: None,
            truncated_reason: Reason::ArchiveInvalid,
            max_stdout: MAX_COMMAND_OUTPUT_BYTES,
            label: None,
        }
    }
}

/// v1's lock timeout (AcpRegistrySupport.ts:1173-1176) names the lock path, which lives under the
/// tools directory in the home directory: here a leading home directory is written as ~ (round 7
/// part 6a.1).
fn lock_timeout_message(lock: &Path, homes: &[String]) -> String {
    format!(
        "Timed out waiting for ACP Registry install lock {}.",
        crate::probe::support::redact_home(&lock.display().to_string(), homes)
    )
}

/// The home directories install messages hide: the host's and the install environment's.
fn install_homes(env: Option<&Environment>) -> Vec<String> {
    match env {
        Some(env) => crate::probe::support::probe_homes(env),
        None => crate::stderr::home_directories(),
    }
}

/// v1 `AcpRegistrySupport.ts:717-800`: run a package-manager command without a shell, keep at
/// most `max_stdout` bytes of stdout and the last 1000 characters of stderr. The child is killed
/// when the timeout drops it. (Windows: a manager installed by npm as a package's cmd-shim runs as the
/// `node.exe` and script the shim names, crate::process::resolve_launch; any other `.cmd`, npm's own
/// `npm.cmd` included (it picks its script by running Node), runs through `cmd.exe` with Rust's own
/// argument escaping, where v1 builds the escaped line itself, `shell.ts:774-845`.)
///
/// v1 names the command by its path and keeps the raw stderr tail (`:760-790`). GOAT 2 names it by
/// [RunOptions::label] (else its path from `~`) and cleans stderr line by line before keeping it
/// (home directories become `~`, tokens and sign-in links are replaced, as for agent stderr,
/// [crate::stderr::sanitize_stderr_excerpt]); final review 6 finding C2.
pub(crate) async fn run_command(
    command: &str,
    args: &[String],
    options: RunOptions<'_>,
) -> Result<String, RegistryError> {
    let homes = install_homes(options.env);
    let shown = match options.label {
        Some(label) => label.to_owned(),
        None => crate::probe::support::redact_home(command, &homes),
    };
    let could_not_run = || {
        RegistryError::install_failed(format!(
            "Could not run ACP Registry install command '{shown}'."
        ))
    };
    let run = async {
        // A bare name is resolved against the child's PATH first so std keeps posix_spawn
        // (crate::process module docs). Callers pass resolved paths today; this keeps it so.
        let child_var = |name: &str| match options.env {
            Some(env) => crate::probe::support::env_get(env, name).map(std::ffi::OsString::from),
            None => std::env::var_os(name),
        };
        goat2_engine_api::vault_fence::refuse_unasked()
            .map_err(|error| RegistryError::install_failed(error.to_string()))?;
        let (program, lead_args) =
            crate::process::resolve_launch(std::path::Path::new(command), &child_var, None)
                .map_err(|_| could_not_run())?;
        let mut cmd = tokio::process::Command::new(program);
        goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut cmd);
        cmd.args(lead_args)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        // Its own process group, killed whole when this ends: on a timeout or a caller cancel
        // (the future is dropped) and after it exited, so nothing npm or uv started keeps running
        // or writing into the prefix (round 7 part 6a.2; v1 starts it detached and kills the group
        // on release, @effect/platform-node-shared NodeChildProcessSpawner.js:372,384,497).
        // Windows: the direct child only, as kill_on_drop.
        #[cfg(unix)]
        cmd.process_group(0);
        // Never GOAT's own identity (the host's UI token, thread ids): npm and uv run package
        // lifecycle scripts, which are the registry package's code (review of bc1835a62c, 1).
        let identity = crate::probe::support::is_host_identity;
        match options.env {
            Some(env) => {
                cmd.env_clear()
                    .envs(env.iter().filter(|(name, _)| !identity(name)));
            }
            None => {
                goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
                for (name, _) in std::env::vars_os() {
                    if name.to_str().is_some_and(identity) {
                        cmd.env_remove(name);
                    }
                }
            }
        }
        goat2_engine_api::node_inspector::remove_inspector_node_options(
            cmd.as_std_mut(),
            options.env.is_none(),
        );
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard). On
        // Windows `_tree`'s job holds npm/uv and every lifecycle script they start; it is dropped
        // with this future (done, timed out or cancelled), which ends them all (WA-3).
        let (mut child, _tree) =
            goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut cmd, |cmd| {
                goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
            })
            .map_err(|_| could_not_run())?;
        let mut group = crate::probe::support::GroupGuard { pgid: child.id() };
        let mut stdout = child.stdout.take().ok_or_else(could_not_run)?;
        let mut stderr = child.stderr.take().ok_or_else(could_not_run)?;
        let max = options.max_stdout;
        // The leader's exit is observed without reaping it (WNOWAIT), the group is killed while
        // its id is still surely ours (an unreaped leader keeps it), and only then is the leader
        // reaped: the guard never signals a pgid the system may have reused (final review 8B).
        // Windows: the leader is reaped as it exits and the job closed then, so a lifecycle script
        // that kept stdout or stderr open cannot hold the reads (WA-3).
        let leader = async {
            // Ends on any failure too: then nothing can be learned about the leader before its reap.
            #[cfg(unix)]
            if let Some(pid) = child.id() {
                let _ = crate::process::exited_unreaped(pid).await;
            }
            #[cfg(windows)]
            {
                let status = child.wait().await;
                _tree.close();
                Some(status)
            }
            #[cfg(not(windows))]
            None::<std::io::Result<std::process::ExitStatus>>
        };
        let (out, err, leader) = tokio::join!(
            read_capped(&mut stdout, max),
            read_clean_tail(&mut stderr, &homes),
            leader
        );
        group.kill_now();
        let status = match leader {
            Some(status) => status,
            None => child.wait().await,
        };
        let (out, truncated) = out.map_err(|_| could_not_run())?;
        let err = err.map_err(|_| could_not_run())?;
        let status = status.map_err(|_| could_not_run())?;
        let code = status.code().unwrap_or({
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                128 + status.signal().unwrap_or(0)
            }
            #[cfg(not(unix))]
            {
                1
            }
        });
        if code != 0 {
            return Err(RegistryError::install_failed(format!(
                "ACP Registry install command '{shown}' exited with code {code}: {}",
                err.trim()
            )));
        }
        // Truncated listings would bypass archive traversal validation.
        if truncated {
            return Err(RegistryError::new(
                options.truncated_reason,
                format!(
                    "ACP Registry install command '{shown}' produced more output than expected."
                ),
            ));
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    };
    match options.timeout {
        None => run.await,
        Some(limit) => tokio::time::timeout(limit, run).await.unwrap_or_else(|_| {
            Err(RegistryError::install_failed(format!(
                "Timed out running ACP Registry install command '{shown}'."
            )))
        }),
    }
}

/// Read `reader` to its end, keeping at most `max` bytes; true when more arrived. A read error
/// fails the command (v1 AcpRegistrySupport.ts:742-758 fails when a stream fails).
async fn read_capped<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    max: usize,
) -> io::Result<(Vec<u8>, bool)> {
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        let room = max.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
        truncated |= n > room;
    }
    Ok((kept, truncated))
}

/// Read `reader` to its end, keeping the last [MAX_COMMAND_ERROR_TAIL_CHARS] characters. Each line
/// is cleaned before it is kept ([crate::stderr::StderrTail]: `homes` become `~`, credentials and
/// sign-in links are replaced), so the cut to the tail can never split a secret. A read error
/// fails the command, as for stdout.
async fn read_clean_tail<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
    homes: &[String],
) -> io::Result<String> {
    let mut tail = crate::stderr::StderrTail::new(homes.to_vec());
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = reader.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        tail.push(&buf[..n]);
    }
    let text = tail.text();
    let count = text.chars().count();
    Ok(text
        .chars()
        .skip(count.saturating_sub(MAX_COMMAND_ERROR_TAIL_CHARS))
        .collect())
}

/// The install half of v1's catalog: directories, platform and transports.
pub struct Installer {
    pub cache_dir: PathBuf,
    pub tools_dir: PathBuf,
    pub platform: String,
    pub architecture: String,
    pub host_environment: Environment,
    pub(crate) download: Arc<dyn ArchiveDownload>,
}

impl Installer {
    pub fn platform_target(&self) -> Option<&'static str> {
        platform_target(&self.platform, &self.architecture)
    }

    pub(crate) fn registry_directory(&self) -> PathBuf {
        self.cache_dir.join("acp-registry")
    }

    /// The install lock for `key` (an install root, or an agent's package): kept out of install
    /// trees, and never deleted (the OS releases it, #4769).
    pub(crate) fn install_lock_path(&self, key: &str) -> PathBuf {
        self.registry_directory()
            .join("install-locks")
            .join(format!("{}.lock", hex_digest(key, 32)))
    }

    fn version_root(&self, agent_id: &str, version: &str) -> PathBuf {
        self.tools_dir
            .join(agent_id)
            .join(encode_uri_component(version))
    }

    /// v1 `AcpRegistrySupport.ts:513-514`.
    pub fn agent_install_root(&self, agent: &Agent) -> PathBuf {
        self.version_root(&agent.id, &agent.version)
    }

    /// The managed install folder of one version of an agent's package.
    fn package_root_in(&self, agent_id: &str, version: &str, kind: PackageKind) -> PathBuf {
        self.version_root(agent_id, version).join(kind.directory())
    }

    /// v1 `AcpRegistrySupport.ts:515-516`.
    pub fn package_install_root(&self, agent: &Agent, kind: PackageKind) -> PathBuf {
        self.package_root_in(&agent.id, &agent.version, kind)
    }

    /// v1 `AcpRegistrySupport.ts:517-520`: Windows npm links commands into the prefix itself.
    fn package_bin_in(&self, agent_id: &str, version: &str, kind: PackageKind) -> PathBuf {
        let root = self.package_root_in(agent_id, version, kind);
        if kind == PackageKind::Npx && self.platform == "win32" {
            root
        } else {
            root.join("bin")
        }
    }

    /// The folder [Self::package_install_root] links this agent's command into.
    pub fn package_bin_directory(&self, agent: &Agent, kind: PackageKind) -> PathBuf {
        self.package_bin_in(&agent.id, &agent.version, kind)
    }

    pub(crate) fn resolve_executable(&self, command: &str, env: &Environment) -> Option<PathBuf> {
        command_path::resolve_executable(command, &self.platform, env)
    }

    /// Hold the install lock for `key` while `agent` is installed.
    async fn lock_install(
        &self,
        agent: &Agent,
        key: &str,
    ) -> Result<goat2_engine_api::install_lock::InstallLock, RegistryError> {
        Self::acquire_install_lock(&self.install_lock_path(key))
            .await
            .or_registry(
                Reason::InstallFailed,
                format!(
                    "Could not acquire install lock for ACP Registry agent {}.",
                    agent.id
                ),
            )
    }

    /// v1 `AcpRegistrySupport.ts:1153-1178` took an exclusive lock file and removed one untouched
    /// for five minutes; a download may run 20. Here the OS lock is held for as long as the
    /// install runs and released when it ends, however it ends (#4769).
    async fn acquire_install_lock(
        lock: &Path,
    ) -> Result<goat2_engine_api::install_lock::InstallLock, Fault> {
        use goat2_engine_api::install_lock::{InstallLockError, acquire};
        match acquire(lock, INSTALL_LOCK_WAIT).await {
            Ok(held) => Ok(held),
            Err(InstallLockError::TimedOut(_)) => Err(RegistryError::install_failed(
                lock_timeout_message(lock, &crate::stderr::home_directories()),
            )
            .into()),
            Err(InstallLockError::Io { .. }) => Err(Fault::Other),
        }
    }
}

// Unix only: the tests run shell fixtures (crate::test_script and symlinks are Unix-only).
#[cfg(all(test, unix))]
#[path = "install_lock_tests.rs"]
mod lock_tests;
