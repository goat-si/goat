//! Shared guarded child-process preparation, spawning, version probing, and spawn-failure
//! classification for ACP probes and CLI sign-in helpers.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::AsyncReadExt;

use super::{GroupGuard, is_missing_probe_tool_result, provider_probe_environment, regex_is};
use crate::registry::command_path;

/// v1 snapshotProbe.ts:159.
pub const MAX_PROBE_OUTPUT_BYTES: usize = 8 * 1024 * 1024;

/// v1 `CommandResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
}

/// Why a CLI probe command produced no result.
#[derive(Debug)]
pub enum CliError {
    /// The process could not be started.
    Spawn(io::Error),
    /// v1 `ProviderCommandNotFoundError`: an offline mise shim reported the tool missing.
    CommandNotFound,
    /// v1 `ProviderProbeOutputLimitError`.
    OutputLimit(&'static str),
    Io(io::Error),
}

/// A spawned child process tracked by both a Unix process-group guard and a Windows job object.
///
/// Field declaration order is significant: on drop, `group` signals `-pgid` before `tree` closes
/// the Windows job handle and before `child` is dropped/reaped, preventing pgid reuse races.
pub(crate) struct GuardedChild {
    group: GroupGuard,
    tree: goat2_engine_api::spawn_guard::ProcessTree,
    pub(crate) child: tokio::process::Child,
}

impl GuardedChild {
    pub(crate) fn id(&self) -> Option<u32> {
        self.child.id()
    }

    /// Close the Windows job handle and disarm the Unix process-group guard once the leader has
    /// been reaped.
    pub(crate) fn finish_reaped(&mut self) {
        self.tree.close();
        self.group.disarm();
    }

    /// Kill the process group and Windows job object, wait for the leader to be reaped (unless
    /// `already_reaped`), and disarm the guard.
    pub(crate) async fn kill_and_reap(&mut self, already_reaped: bool) {
        self.group.kill();
        self.tree.kill(&mut self.child);
        if !already_reaped {
            let _ = self.child.wait().await;
        }
        self.group.disarm();
    }

    /// Kill the process group and Windows job object immediately (disarming the guard) and wait up
    /// to `wait_bound` for the leader to be reaped.
    pub(crate) async fn kill_and_reap_within(&mut self, wait_bound: Duration) {
        self.group.kill_now();
        self.tree.kill(&mut self.child);
        let _ = tokio::time::timeout(wait_bound, self.child.wait()).await;
    }
}

/// Prepare a child `Command` with full GOAT 2 spawn hygiene:
/// - resolves bare names against `env`'s `PATH` and unwraps Windows npm shims (`resolve_launch`),
/// - strips Node inspector argv flags (`strip_inspector_args`) and `NODE_OPTIONS`
///   (`remove_inspector_node_options`),
/// - suppresses Windows console windows (`NoConsoleWindow`),
/// - clears the inherited environment and applies `env`,
/// - sets `cwd` when supplied.
pub(crate) fn prepare_child_command(
    program: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
) -> io::Result<tokio::process::Command> {
    // A bare name is resolved against the child's own PATH first: with a cleared environment std
    // would fork+exec instead of posix_spawn (crate::process module docs).
    // On Windows an npm shim is followed to what it runs (crate::process::resolve_launch).
    let (resolved, lead_args) = crate::process::resolve_launch(
        program,
        &|name| env_get(env, name).map(std::ffi::OsString::from),
        cwd,
    )?;
    // No Node inspector in the child, in its argv or its environment (goat2_engine_api::node_inspector);
    // the arguments after a followed shim's script are judged as the configured program's.
    let env_set: Vec<(std::ffi::OsString, std::ffi::OsString)> =
        env.iter().map(|(k, v)| (k.into(), v.into())).collect();
    let argv: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    let (argv, _) = goat2_engine_api::node_inspector::strip_inspector_args(
        if lead_args.is_empty() {
            resolved.as_os_str()
        } else {
            program.as_os_str()
        },
        &argv,
        &env_set,
        false,
        cwd,
    );
    let mut command = tokio::process::Command::new(resolved);
    goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(&mut command);
    command.args(lead_args).args(argv).env_clear().envs(env);
    goat2_engine_api::node_inspector::remove_inspector_node_options(command.as_std_mut(), false);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    Ok(command)
}

/// Spawn `command` in its own Unix process group and Windows job object after checking the vault
/// fence (`vault_fence::refuse_unasked`), retrying `ETXTBSY`.
pub(crate) fn spawn_guarded_child(
    command: &mut tokio::process::Command,
) -> io::Result<GuardedChild> {
    goat2_engine_api::vault_fence::refuse_unasked()?;
    command.kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    let (child, tree) = goat2_engine_api::spawn_guard::ProcessTree::spawn(
        command,
        crate::process::spawn_retrying_text_busy,
    )?;
    let group = GroupGuard::new(child.id());
    Ok(GuardedChild { group, tree, child })
}

/// Resolve the active [crate::agents::grok_slots::GrokAuthSlot] from a launch command's
/// environment pairs (last matching entry wins).
pub(crate) fn active_slot_from_env(
    env: &[(String, String)],
) -> crate::agents::grok_slots::GrokAuthSlot {
    use crate::agents::grok_slots::{
        GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE, GROK_SLOT_NAMESPACE_ENV, GrokAuthSlot,
    };
    env.iter()
        .rev()
        .find(|(k, _)| goat2_engine_api::process::env_name_matches(k, GROK_SLOT_NAMESPACE_ENV))
        .map(|(_, v)| {
            if v == GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE {
                GrokAuthSlot::LegacySub
            } else {
                GrokAuthSlot::Unified
            }
        })
        .unwrap_or_default()
}

/// Resolve using the same child environment as `resolve_launch`. Keep the shim path so
/// each spawn can recover both the Node executable and its leading script argument.
pub(crate) fn cli_candidates(
    program: &Path,
    env: &BTreeMap<String, String>,
) -> impl Iterator<Item = PathBuf> + use<> {
    goat2_engine_api::cli::candidates_with_pathext(
        program,
        env_get(env, "PATH").map(std::ffi::OsStr::new),
        env_get(env, "PATHEXT").map(std::ffi::OsStr::new),
    )
}

/// A PATH candidate has not earned the provider credentials. In particular the
/// Grok slot's stored key is added by `finish_launch` before the version probe.
pub(crate) fn version_environment(
    env: &BTreeMap<String, String>,
    sensitive: &[String],
) -> BTreeMap<String, String> {
    let mut clean = env.clone();
    clean.retain(|key, _| {
        !goat2_engine_api::process::is_child_tool_scrubbed_env_key(key)
            && !key.eq_ignore_ascii_case("GROK_AUTH")
            && !key.eq_ignore_ascii_case("OPENCODE_CONFIG_CONTENT")
            && (key == "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"
                || !goat2_secret_redaction::is_secret_name(key))
            && !sensitive
                .iter()
                .any(|name| goat2_engine_api::process::env_name_matches(key, name))
    });
    provider_probe_environment(&mut clean);
    clean
}

// A command reporting an authentication refusal has reached the provider.
// Stop on either stream, without returning any of the provider's text.
fn version_auth_refused(output: &CommandResult) -> bool {
    const REFUSAL: &str = concat!(
        r"(?i)\b(?:unauthori[sz]ed|unauthenticated|auth(?:entication)?[ _-]+(?:required|failed)|",
        r"not[ _-]+(?:authenticated|logged[ _-]+in|signed[ _-]+in)|",
        r"(?:log[ _-]?in|sign[ _-]?in)[ _-]+required|(?:invalid|incorrect)[ _-]+api[ _-]?key|",
        r"(?:token|api[ _-]?key)[ _-]+expired|401|403)\b",
    );
    regex_is(REFUSAL, &output.stderr) || regex_is(REFUSAL, &output.stdout)
}

/// Run `<candidate> --version`, memoizing successful (`code == 0`) native-binary answers via
/// `VersionCache` so repeated probes of unchanged CLIs never re-spawn `--version`.
async fn cached_probe_version_candidate(
    candidate: &Path,
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
    remaining: Duration,
) -> Result<Option<CommandResult>, CliError> {
    use goat2_engine_api::version_cache::VersionCache;
    static VERSIONS: VersionCache<CommandResult> = VersionCache::empty();

    let resolve = || {
        crate::process::resolve_launch(
            candidate,
            &|name| env_get(env, name).map(std::ffi::OsString::from),
            cwd,
        )
        .ok()
        .and_then(|(path, lead)| lead.is_empty().then_some(path))
    };
    let mut non_cached_outcome: Option<Result<Option<CommandResult>, CliError>> = None;
    let cached = VERSIONS
        .probe(resolve, (candidate, env, cwd), (), async {
            let result =
                spawn_and_collect(candidate, &["--version".into()], env, cwd, remaining).await;
            match result {
                Ok(Some(output)) if output.code == 0 => Ok(output),
                other => {
                    non_cached_outcome = Some(other);
                    Err(())
                }
            }
        })
        .await;
    match cached {
        Ok(output) => Ok(Some(output)),
        Err(()) => match non_cached_outcome {
            Some(outcome) => outcome,
            None => spawn_and_collect(candidate, &["--version".into()], env, cwd, remaining).await,
        },
    }
}

/// Only the read-only version query may advance on nonzero exit. All attempts
/// share a deadline. Timeout, I/O and output limit errors stop the search.
pub(crate) async fn probe_version(
    candidates: impl Iterator<Item = PathBuf>,
    env: &BTreeMap<String, String>,
    sensitive: &[String],
    cwd: Option<&Path>,
    timeout: Duration,
) -> (PathBuf, Result<Option<CommandResult>, CliError>) {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut candidates = candidates.peekable();
    let Some(mut candidate) = candidates.next() else {
        return (PathBuf::new(), Err(CliError::CommandNotFound));
    };
    let clean;
    let env = if candidates.peek().is_some() {
        clean = version_environment(env, sensitive);
        &clean
    } else {
        env
    };
    let mut node_failure = None;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return (candidate, Ok(None));
        }
        let result = cached_probe_version_candidate(&candidate, env, cwd, remaining).await;
        match &result {
            Ok(Some(output)) if output.code != 0 && !version_auth_refused(output) => {
                if let Some(cause) = goat2_engine_api::cli::node_startup_cause(&output.stderr) {
                    node_failure = Some((
                        candidate.clone(),
                        CommandResult {
                            stdout: String::new(),
                            stderr: cause,
                            code: output.code,
                        },
                    ));
                }
            }
            Err(CliError::Spawn(_) | CliError::CommandNotFound) => {}
            _ => return (candidate, result),
        }
        let Some(next) = candidates.next() else {
            return match node_failure {
                Some((path, failure)) => (path, Ok(Some(failure))),
                None => (candidate, result),
            };
        };
        candidate = next;
    }
}

/// Pick once before running login or other one-shot actions. Explicit programs,
/// single installations and vendor fallbacks keep their original launch behavior.
pub(crate) async fn select_for_action(
    candidates: impl IntoIterator<Item = PathBuf>,
    env: &BTreeMap<String, String>,
    sensitive: &[String],
    timeout: Duration,
) -> Result<PathBuf, String> {
    let mut candidates = candidates.into_iter().peekable();
    let first = candidates.next().ok_or("Could not find the CLI on PATH.")?;
    if candidates.peek().is_none() {
        return Ok(first);
    }
    let all = std::iter::once(first).chain(candidates);
    let (path, result) = probe_version(all, env, sensitive, None, timeout).await;
    match result {
        Ok(Some(output)) if output.code == 0 => Ok(path),
        Ok(None) => Err("The CLI version check timed out.".into()),
        Ok(Some(output)) => Err(goat2_engine_api::cli::node_startup_cause(&output.stderr)
            .unwrap_or_else(|| "The CLI version check failed.".into())),
        Err(_) => Err("Could not start the CLI version check.".into()),
    }
}

/// Run a probe command and collect its output (v1 `spawnAndCollect`, snapshotProbe.ts:182-220).
/// `Ok(None)` is a timeout (v1 `Effect.timeoutOption`); the child is killed when it is dropped.
pub async fn spawn_and_collect(
    program: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    cwd: Option<&Path>,
    timeout: Duration,
) -> Result<Option<CommandResult>, CliError> {
    let mut command = prepare_child_command(program, args, env, cwd).map_err(CliError::Spawn)?;
    command.stdin(std::process::Stdio::null());
    let run = async {
        let result = collect_command(command).await?;
        if env.get("MISE_OFFLINE").map(String::as_str) == Some("1")
            && is_missing_probe_tool_result(&result)
        {
            return Err(CliError::CommandNotFound);
        }
        Ok(result)
    };
    match tokio::time::timeout(timeout, run).await {
        Err(_) => Ok(None),
        Ok(result) => result.map(Some),
    }
}

/// Spawn `command` with piped stdout and stderr in its own process group and collect both, at
/// most [MAX_PROBE_OUTPUT_BYTES] each (v1 `spawnAndCollect`, snapshotProbe.ts:182-205, with
/// `collectUint8StreamText` caps and `ProviderProbeOutputLimitError`). The moment either stream
/// passes its cap the group is killed and the child reaped, and the call fails with
/// [CliError::OutputLimit]; nothing past the cap is kept (final review 6 finding B1).
pub async fn collect_command(
    mut command: tokio::process::Command,
) -> Result<CommandResult, CliError> {
    command
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut guarded = spawn_guarded_child(&mut command).map_err(CliError::Spawn)?;
    let stdout = collect(guarded.child.stdout.take());
    let stderr = collect(guarded.child.stderr.take());
    tokio::pin!(stdout, stderr);
    let (mut out, mut err, mut status) = (None, None, None);
    let outcome = loop {
        let oversized = match (&out, &err) {
            (Some((_, true)), _) => Some("stdout"),
            (_, Some((_, true))) => Some("stderr"),
            _ => None,
        };
        if let Some(stream) = oversized {
            break Err(CliError::OutputLimit(stream));
        }
        if let (Some(_), Some(_), Some(_)) = (&out, &err, &status) {
            break Ok(());
        }
        let step = tokio::select! {
            read = &mut stdout, if out.is_none() => read.map(|r| out = Some(r)),
            read = &mut stderr, if err.is_none() => read.map(|r| err = Some(r)),
            exit = guarded.child.wait(), if status.is_none() => exit.map(|s| status = Some(s)),
        };
        if let Err(error) = step {
            break Err(CliError::Io(error));
        }
    };
    if let Err(error) = outcome {
        // The group / Windows job may outlive its leader (a child writing on), so kill both.
        guarded.kill_and_reap(status.is_some()).await;
        return Err(error);
    }
    guarded.finish_reaped();
    let ((stdout, _), (stderr, _), status) = (
        out.unwrap_or_default(),
        err.unwrap_or_default(),
        status.expect("reaped"),
    );
    Ok(CommandResult {
        stdout,
        stderr,
        code: status.code().unwrap_or(1),
    })
}

async fn collect<R: tokio::io::AsyncRead + Unpin>(reader: Option<R>) -> io::Result<(String, bool)> {
    let Some(reader) = reader else {
        return Ok((String::new(), false));
    };
    let mut bytes = Vec::new();
    reader
        .take(MAX_PROBE_OUTPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .await?;
    let truncated = bytes.len() > MAX_PROBE_OUTPUT_BYTES;
    bytes.truncate(MAX_PROBE_OUTPUT_BYTES);
    Ok((String::from_utf8_lossy(&bytes).into_owned(), truncated))
}

/// v1 `SpawnFailure` (spawnFailure.ts:7-12).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnFailure {
    Missing,
    CwdInaccessible,
    PermissionDenied,
    ExecFailed,
    Unknown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ErrCode {
    Enoent,
    Eacces,
    #[cfg(unix)]
    Enotdir,
    Other,
}

fn err_code(error: &io::Error) -> ErrCode {
    #[cfg(unix)]
    if error.raw_os_error() == Some(libc::ENOTDIR) {
        return ErrCode::Enotdir;
    }
    match error.kind() {
        io::ErrorKind::NotFound => ErrCode::Enoent,
        io::ErrorKind::PermissionDenied => ErrCode::Eacces,
        _ => ErrCode::Other,
    }
}

/// v1 `classifySpawnFailure` (spawnFailure.ts:14-90).
pub fn classify_spawn_failure(
    error: &CliError,
    cwd: Option<&Path>,
    binary: &str,
    env: &BTreeMap<String, String>,
) -> SpawnFailure {
    let code = match error {
        CliError::CommandNotFound => return SpawnFailure::Missing,
        CliError::Spawn(error) | CliError::Io(error) => err_code(error),
        CliError::OutputLimit(_) => ErrCode::Other,
    };
    let Some(cwd) = cwd else {
        if code != ErrCode::Other && std::env::current_dir().is_err() {
            return SpawnFailure::CwdInaccessible;
        }
        if code != ErrCode::Enoent {
            return SpawnFailure::Unknown;
        }
        return if executable_exists(binary, None, env) == Some(false) {
            SpawnFailure::Missing
        } else {
            SpawnFailure::Unknown
        };
    };
    if code == ErrCode::Other {
        return SpawnFailure::Unknown;
    }
    match std::fs::metadata(cwd) {
        Ok(meta) if !meta.is_dir() => return SpawnFailure::CwdInaccessible,
        Ok(_) => {
            if !directory_searchable(cwd) {
                return SpawnFailure::CwdInaccessible;
            }
        }
        Err(error) => {
            return if err_code(&error) == ErrCode::Other {
                SpawnFailure::Unknown
            } else {
                SpawnFailure::CwdInaccessible
            };
        }
    }
    match code {
        ErrCode::Enoent => match executable_exists(binary, Some(cwd), env) {
            None => SpawnFailure::Unknown,
            Some(true) => SpawnFailure::ExecFailed,
            Some(false) => SpawnFailure::Missing,
        },
        ErrCode::Eacces => SpawnFailure::PermissionDenied,
        _ => SpawnFailure::Unknown,
    }
}

#[cfg(unix)]
fn directory_searchable(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: c_path is a valid NUL-terminated string for the duration of the call.
    unsafe { libc::access(c_path.as_ptr(), libc::X_OK) == 0 }
}

#[cfg(not(unix))]
fn directory_searchable(_path: &Path) -> bool {
    true
}

fn path_separator() -> char {
    if cfg!(windows) { ';' } else { ':' }
}

/// `env[name]`; on Windows, where variable names have no case (PC1's block holds `Path`), the
/// first key equal to it ignoring ASCII case.
/// A variable of a child environment: on Windows whatever the case of its name (fuck-powershell
/// `env-path-vs-PATH-casing`: Windows reports the inherited PATH as `Path`).
pub(crate) fn env_get<'a>(env: &'a BTreeMap<String, String>, name: &str) -> Option<&'a String> {
    env_get_for(env, name, cfg!(windows))
}

fn env_get_for<'a>(
    env: &'a BTreeMap<String, String>,
    name: &str,
    windows: bool,
) -> Option<&'a String> {
    env.get(name).or_else(|| {
        windows
            .then(|| {
                env.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v)
            })
            .flatten()
    })
}

/// v1 `executableExists` (spawnFailure.ts:92-128): Some(true) found, Some(false) proven absent,
/// None when it cannot tell.
pub fn executable_exists(
    binary: &str,
    cwd: Option<&Path>,
    env: &BTreeMap<String, String>,
) -> Option<bool> {
    let paths: Vec<PathBuf> = if binary.contains('/') || binary.contains('\\') {
        vec![PathBuf::from(binary)]
    } else {
        env_get(env, "PATH")
            .map(String::as_str)
            .unwrap_or("/usr/bin:/bin")
            .split(path_separator())
            .map(|dir| Path::new(if dir.is_empty() { "." } else { dir }).join(binary))
            .collect()
    };
    let extensions: Vec<String> = match env_get(env, "PATHEXT") {
        Some(ext) if Path::new(binary).extension().is_none() => std::iter::once(String::new())
            .chain(ext.split(';').map(str::to_owned))
            .collect(),
        _ => vec![String::new()],
    };
    let mut uncertain = false;
    let found = paths.iter().any(|path| {
        extensions.iter().any(|extension| {
            if cwd.is_none() && !path.is_absolute() {
                return false;
            }
            let base = match cwd {
                Some(cwd) => cwd.join(path),
                None => path.clone(),
            };
            let mut candidate = base.into_os_string();
            candidate.push(extension);
            match std::fs::metadata(&candidate) {
                Ok(meta) => meta.is_file(),
                Err(error) => {
                    match err_code(&error) {
                        ErrCode::Enoent => {}
                        #[cfg(unix)]
                        ErrCode::Enotdir => {}
                        _ => uncertain = true,
                    }
                    false
                }
            }
        })
    });
    if found {
        return Some(true);
    }
    if uncertain || (cwd.is_none() && paths.iter().any(|p| !p.is_absolute())) {
        None
    } else {
        Some(false)
    }
}

/// The executable a child started in `cwd` with `env` runs for `binary` (the host process's own
/// directory when `cwd` is None): a path with a separator is taken from `cwd`, a bare name from
/// the environment's absolute PATH entries, and only a file the platform can
/// execute counts, with Windows' PATHEXT names (v1 AntigravityInstallationLookup.ts:60-70 checks
/// the execute bit, v1 shell.ts:99-154 via [command_path::resolve_executable]; final review
/// finding 19). GOAT 2: the resolved path goes to `ProviderProbeResult.binaryPath`.
pub fn resolve_executable(
    binary: &Path,
    cwd: Option<&Path>,
    env: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    let text = binary.to_string_lossy();
    if text.is_empty() {
        return None;
    }
    let platform = if cfg!(windows) {
        "win32"
    } else {
        std::env::consts::OS
    };
    let anchored = |path: &Path| match cwd {
        Some(cwd) if path.is_relative() => cwd.join(path),
        _ => path.to_path_buf(),
    };
    if text.contains('/') || text.contains('\\') {
        let path = anchored(binary);
        return command_path::resolve_executable(&path.to_string_lossy(), platform, env);
    }
    // Preserve quoted Windows folders and the original resolver's vendor
    // installs. Never turn relative PATH entries into trusted absolute ones.
    cli_candidates(binary, env)
        .find(|path| path.is_absolute())
        .or_else(|| {
            if cfg!(windows) {
                command_path::resolve_executable(&text, platform, env)
            } else {
                None
            }
        })
}

/// v1 `safeProcessCwd` (spawnFailure.ts:146-152).
pub fn safe_process_cwd() -> Option<PathBuf> {
    std::env::current_dir().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// fuck-powershell env-path-vs-PATH-casing: Windows reports the inherited PATH as `Path`; a probe
    /// must still search it (an exact key wins; elsewhere names keep their case).
    #[test]
    fn windows_env_names_match_whatever_their_case() {
        let env = BTreeMap::from([("Path".to_owned(), r"C:\npm".to_owned())]);
        assert_eq!(
            env_get_for(&env, "PATH", true).map(String::as_str),
            Some(r"C:\npm")
        );
        assert_eq!(env_get_for(&env, "PATH", false), None);
        let both = BTreeMap::from([
            ("PATH".to_owned(), "exact".to_owned()),
            ("Path".to_owned(), "other".to_owned()),
        ]);
        assert_eq!(
            env_get_for(&both, "PATH", true).map(String::as_str),
            Some("exact")
        );
    }

    #[test]
    fn spawn_failures_classify_missing_and_existing_executables() {
        let dir = std::env::temp_dir();
        let env = BTreeMap::from([("PATH".to_owned(), "/goat2-test-no-such-dir".to_owned())]);
        let missing = CliError::Spawn(io::Error::from(io::ErrorKind::NotFound));
        assert_eq!(
            classify_spawn_failure(&missing, Some(&dir), "goat2-no-such-cli", &env),
            SpawnFailure::Missing
        );
        let existing = std::env::current_exe().unwrap();
        assert_eq!(
            classify_spawn_failure(&missing, Some(&dir), existing.to_str().unwrap(), &env),
            SpawnFailure::ExecFailed
        );
        let denied = CliError::Spawn(io::Error::from(io::ErrorKind::PermissionDenied));
        assert_eq!(
            classify_spawn_failure(&denied, Some(&dir), "x", &env),
            SpawnFailure::PermissionDenied
        );
        assert_eq!(
            classify_spawn_failure(&CliError::CommandNotFound, Some(&dir), "x", &env),
            SpawnFailure::Missing
        );
        assert_eq!(
            classify_spawn_failure(
                &missing,
                Some(Path::new("/goat2-test-nonexistent-cwd")),
                "x",
                &env
            ),
            SpawnFailure::CwdInaccessible
        );
        assert_eq!(
            super::super::spawn_failure_message(SpawnFailure::PermissionDenied, Some(&dir), "fx")
                .as_deref(),
            Some("The GOAT server process does not have permission to execute `fx`.")
        );
    }

    #[test]
    fn active_slot_from_env_resolves_default_and_last_override() {
        use crate::agents::grok_slots::{
            GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE, GROK_SLOT_NAMESPACE_ENV,
            GROK_UNIFIED_KEYCHAIN_NAMESPACE, GrokAuthSlot,
        };
        assert_eq!(active_slot_from_env(&[]), GrokAuthSlot::Unified);
        assert_eq!(
            active_slot_from_env(&[(
                GROK_SLOT_NAMESPACE_ENV.to_owned(),
                GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE.to_owned(),
            )]),
            GrokAuthSlot::LegacySub
        );
        // Last matching entry wins.
        assert_eq!(
            active_slot_from_env(&[
                (
                    GROK_SLOT_NAMESPACE_ENV.to_owned(),
                    GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE.to_owned(),
                ),
                (
                    GROK_SLOT_NAMESPACE_ENV.to_owned(),
                    GROK_UNIFIED_KEYCHAIN_NAMESPACE.to_owned(),
                ),
            ]),
            GrokAuthSlot::Unified
        );
    }

    #[test]
    fn prepare_child_command_strips_inspector_for_node_and_removes_inspector_node_options() {
        if goat2_engine_api::node_inspector::inspector_allowed() {
            return;
        }
        let env = BTreeMap::from([
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            (
                "NODE_OPTIONS".to_owned(),
                "--inspect-brk=127.0.0.1:0".to_owned(),
            ),
        ]);
        let args = vec![
            "--inspect-brk=127.0.0.1:0".to_owned(),
            "inspect".to_owned(),
            "-v".to_owned(),
        ];
        let cmd = prepare_child_command(Path::new("/usr/bin/node"), &args, &env, None).unwrap();
        let std_cmd = cmd.as_std();
        let passed: Vec<&std::ffi::OsStr> = std_cmd.get_args().collect();
        assert_eq!(passed, vec![std::ffi::OsStr::new("-v")]);
        assert!(
            !std_cmd
                .get_envs()
                .any(|(k, v)| k == "NODE_OPTIONS" && v.is_some()),
            "NODE_OPTIONS with inspector must be removed"
        );

        let benign_env = BTreeMap::from([
            ("PATH".to_owned(), "/usr/bin:/bin".to_owned()),
            (
                "NODE_OPTIONS".to_owned(),
                "--max-old-space-size=256".to_owned(),
            ),
        ]);
        let benign = prepare_child_command(
            Path::new("/usr/bin/node"),
            &["-v".to_owned()],
            &benign_env,
            None,
        )
        .unwrap();
        assert!(benign.as_std().get_envs().any(|(k, v)| {
            k == "NODE_OPTIONS" && v == Some(std::ffi::OsStr::new("--max-old-space-size=256"))
        }));
    }
}
