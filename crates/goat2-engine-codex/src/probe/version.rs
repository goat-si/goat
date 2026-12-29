//! The Codex CLI version read, start failures and binary resolution.

use super::*;

pub(crate) fn version_from_user_agent(user_agent: &str) -> Option<String> {
    let after = &user_agent[user_agent.find('/')? + 1..];
    let version: String = after.chars().take_while(|c| !c.is_whitespace()).collect();
    (!version.is_empty()).then_some(version)
}

/// Parse a strict Codex CLI `--version` banner (e.g. `codex-cli 0.179.0`, `codex 0.179.0-rc.1`).
///
/// The entire trimmed output must be a single line consisting solely of `codex-cli` or `codex`
/// followed by a valid semantic version (optional leading `v`, optional prerelease and build
/// metadata), so another binary placed at the Codex path never reports its own version as Codex.
pub fn version_from_cli_output(stdout: &str) -> Option<String> {
    let trimmed = stdout.trim();
    if trimmed.is_empty() || trimmed.contains(['\n', '\r']) {
        return None;
    }
    let mut words = trimmed.split_ascii_whitespace();
    let program = words.next()?;
    if !program.eq_ignore_ascii_case("codex-cli") && !program.eq_ignore_ascii_case("codex") {
        return None;
    }
    let word = words.next()?;
    if words.next().is_some() {
        return None;
    }
    parse_semver(word)
}

fn parse_semver(raw: &str) -> Option<String> {
    let suffix_char = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
    let word = raw.strip_prefix('v').unwrap_or(raw);
    let core_end = word.find(['-', '+']).unwrap_or(word.len());
    let parts: Vec<&str> = word[..core_end].split('.').collect();
    let core = parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    let mut rest = &word[core_end..];
    if let Some(pre) = rest.strip_prefix('-') {
        let end = pre.find('+').unwrap_or(pre.len());
        if end == 0 || !pre[..end].chars().all(suffix_char) {
            return None;
        }
        rest = &pre[end..];
    }
    if let Some(build) = rest.strip_prefix('+') {
        if build.is_empty() || !build.chars().all(suffix_char) {
            return None;
        }
        rest = "";
    }
    (core && rest.is_empty()).then(|| word.to_string())
}

/// v1 `probeCodexCliVersion` then the failure result.
pub(super) async fn failure_after_version(
    options: &CodexEngineOptions,
    program: &Path,
    cwd: &Path,
    checked_at: String,
    binary_path: Option<String>,
    message: String,
) -> ProviderProbeResult {
    match cli_version(options, program, cwd, binary_path.as_deref()).await {
        Err(()) => failed(
            checked_at,
            false,
            Some(ServerProviderCli::Missing),
            None,
            binary_path,
            could_not_start(program),
        ),
        Ok(Some(version)) => failed(
            checked_at,
            true,
            Some(ServerProviderCli::Present),
            Some(version),
            binary_path,
            message,
        ),
        Ok(None) => failed(checked_at, true, None, None, binary_path, message),
    }
}

/// `codex --version` in its own process group, ended on every outcome (v1 runs it scoped with
/// a forced kill). `Err(())` = the command is missing; `Ok(None)` = no usable answer.
/// Native executable version answers are memoized via `VersionCache` so repeated probes,
/// session starts, and text-generation calls do not re-spawn `codex --version`.
pub(crate) async fn cli_version(
    options: &CodexEngineOptions,
    program: &Path,
    cwd: &Path,
    binary_path: Option<&str>,
) -> Result<Option<String>, ()> {
    use goat2_engine_api::version_cache::VersionCache;
    static VERSIONS: VersionCache<String> = VersionCache::empty();

    let resolve = || {
        binary_path
            .map(PathBuf::from)
            .or_else(|| resolve_binary(program, options).map(PathBuf::from))
    };
    let probe = async {
        match cli_version_uncached(options, program, cwd, binary_path).await {
            Ok(Some(version)) => Ok(version),
            Ok(None) => Err(Some(())),
            Err(()) => Err(None),
        }
    };
    match VERSIONS
        .probe(resolve, (program, &options.env_set), Some(()), probe)
        .await
    {
        Ok(version) => Ok(Some(version)),
        Err(Some(())) => Ok(None),
        Err(None) => Err(()),
    }
}

async fn cli_version_uncached(
    options: &CodexEngineOptions,
    program: &Path,
    cwd: &Path,
    binary_path: Option<&str>,
) -> Result<Option<String>, ()> {
    let mut launch = Launch::new(program)
        .without_host_identity()
        .without_unrelated_provider_credentials(&["OPENAI_API_KEY", "CODEX_API_KEY"])
        .arg("--version");
    launch.cwd = Some(cwd.to_path_buf());
    launch.kill_grace = FORCE_KILL_AFTER;
    launch.env_set.extend(options.env_set.iter().cloned());
    let mut child = match ChildProcess::start(&launch).await {
        Ok(child) => child,
        Err(error) if command_missing(&error, binary_path, cwd) => return Err(()),
        Err(_) => return Ok(None),
    };
    // Nothing is written to it; a program waiting on stdin sees end of input at once.
    drop(child.take_stdin());
    let stdout = child.take_stdout();
    let read = async move {
        let mut out = Vec::new();
        if let Some(stdout) = stdout {
            let mut limited = stdout.take(MAX_VERSION_STDOUT_BYTES);
            let _ = limited.read_to_end(&mut out).await;
            // Drain any remaining bytes into a fixed scratch buffer (within VERSION_TIMEOUT) so a
            // finite noisy CLI does not exit non-zero on SIGPIPE after the 64 KiB cap.
            let mut rest = limited.into_inner();
            let mut discard = [0u8; 4096];
            while matches!(rest.read(&mut discard).await, Ok(n) if n > 0) {}
        }
        out
    };
    let output = tokio::time::timeout(VERSION_TIMEOUT, read).await;
    let summary = match output {
        Ok(_) => child.shutdown().await,
        Err(_) => child.terminate_group().await,
    };
    let Ok(output) = output else {
        return Ok(None);
    };
    if !summary.status.is_some_and(|s| s.success()) {
        return Ok(None);
    }
    Ok(version_from_cli_output(&String::from_utf8_lossy(&output))
        .or_else(|| version_from_cli_output(&child.stderr_tail())))
}

pub(super) fn could_not_start(program: &Path) -> String {
    let shown = program.display().to_string();
    format!(
        "Could not start Codex CLI (\u{60}{shown}\u{60}). Check Settings → Providers → Codex → Binary path on the server.{}",
        if shown == "codex" {
            " Installing ChatGPT or Codex desktop may not add codex to PATH."
        } else {
            " Make sure the configured executable exists and can be run."
        }
    )
}

pub(super) fn failed(
    checked_at: String,
    installed: bool,
    cli: Option<ServerProviderCli>,
    version: Option<String>,
    binary_path: Option<String>,
    message: String,
) -> ProviderProbeResult {
    ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed,
        version,
        installed_version: None,
        cli,
        binary_path,
        status: ServerProviderState::Error,
        auth: auth(ServerProviderAuthStatus::Unknown),
        provider_sources: None,
        models: Vec::new(),
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at,
        message: Some(message),
    }
}

/// The executable the probe runs: the path as given when it has a directory, else the first
/// match on PATH (the factory's PATH override first). On Windows it is exactly the file
/// [crate::process::resolve_program] starts (PATHEXT, native .exe/.com only), and None
/// where the spawn refuses (a miss, a script, a drive-relative `C:codex`).
pub(crate) fn resolve_binary(program: &Path, options: &CodexEngineOptions) -> Option<String> {
    let path_setting = || {
        options
            .env_set
            .iter()
            .rev()
            .find(|(k, _)| crate::process::path_key(k))
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var_os("PATH"))
    };
    if cfg!(windows) {
        return crate::process::resolve_program(program, path_setting().as_deref(), None)
            .ok()
            .filter(|p| p.is_file())
            .map(|p| p.display().to_string());
    }
    if program.components().count() > 1 {
        return program.is_file().then(|| program.display().to_string());
    }
    let path = path_setting()?;
    goat2_engine_api::path_env::executable_folders(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| is_executable(candidate))
        .map(|p: PathBuf| p.display().to_string())
}

pub(super) fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}
