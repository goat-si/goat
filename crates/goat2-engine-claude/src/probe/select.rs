//! Only --version can move on to another install. Pin before sending credentials,
//! session instructions (including initialize), or a one-shot prompt.
use std::ffi::OsString;
use std::path::PathBuf;

use goat2_engine_api::cli::{candidates_with_pathext, node_startup_cause};

use super::*;

pub(crate) fn lookup_env(options: &LaunchOptions, key: &str) -> Option<OsString> {
    options
        .env
        .iter()
        .rev()
        .find(|(k, _)| goat2_engine_api::process::env_name_matches(k, key))
        .map(|(_, v)| OsString::from(v))
        .or_else(|| std::env::var_os(key))
}

fn programs(options: &LaunchOptions) -> impl Iterator<Item = PathBuf> + use<> {
    let path = lookup_env(options, "PATH");
    let pathext = lookup_env(options, "PATHEXT");
    let found = candidates_with_pathext(&options.binary, path.as_deref(), pathext.as_deref());
    #[cfg(windows)]
    let found = crate::windows_program::with_native_install(
        found,
        &options.binary,
        lookup_env(options, "USERPROFILE"),
    );
    found
}

pub(crate) fn command_parts(options: &LaunchOptions) -> std::io::Result<(PathBuf, Vec<OsString>)> {
    if cfg!(windows) {
        crate::windows_program::command_parts(
            &options.binary,
            lookup_env(options, "PATH").as_deref(),
            lookup_env(options, "PATHEXT").as_deref(),
        )
    } else {
        Ok((options.binary.clone(), Vec::new()))
    }
}

pub(super) fn single_existing_candidate(options: &LaunchOptions) -> Option<PathBuf> {
    let mut paths = programs(options);
    let first = paths.next()?;
    if paths.next().is_some() {
        return None;
    }
    if first.file_name() == Some(first.as_os_str()) {
        return None;
    }
    first.is_file().then_some(first)
}

pub(super) async fn select_version(
    options: &mut LaunchOptions,
    force: bool,
) -> Result<Option<String>, ProbeRunError> {
    let mut candidates = programs(options).peekable();
    let started = Instant::now();
    let mut failure = None;
    while let Some(program) = candidates.next() {
        options.binary = program;
        if options.binary.file_name() == Some(options.binary.as_os_str()) {
            break;
        }
        let single = failure.is_none() && candidates.peek().is_none();
        if !force && single {
            return Ok(None);
        }
        let remaining = PROBE_TIMEOUT.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(ProbeRunError::TimedOut(
                "Claude version check timed out.".into(),
            ));
        }
        let error = match cached_version_probe(options, remaining, single).await {
            Ok(version) => return Ok(version),
            Err(error @ ProbeRunError::TimedOut(_)) => return Err(error),
            Err(error) => error,
        };
        if failure.is_none() || matches!(error, ProbeRunError::Broken(Some(_))) {
            failure = Some((options.binary.clone(), error));
        }
    }
    if let Some((program, error)) = failure {
        options.binary = program;
        return Err(error);
    }
    let path = lookup_env(options, "PATH").unwrap_or_default();
    if goat2_engine_api::path_env::executable_folders(&path)
        .any(|dir| dir.join(&options.binary).exists())
    {
        return Err(ProbeRunError::PermissionDenied(
            "Claude Code cannot be executed.".into(),
        ));
    }
    Err(ProbeRunError::NotFound(
        "Claude Code CLI was not found.".into(),
    ))
}

async fn cached_version_probe(
    options: &LaunchOptions,
    remaining: Duration,
    single: bool,
) -> Result<Option<String>, ProbeRunError> {
    use goat2_engine_api::version_cache::VersionCache;
    static VERSIONS: VersionCache<String> = VersionCache::empty();

    let binary = options.binary.clone();
    let context: Vec<_> = options
        .env
        .iter()
        .filter(|(key, _)| key != crate::launch::CLAUDE_TASK_LIST_ID_ENV)
        .collect();
    let resolve = || binary.is_absolute().then(|| binary.clone());
    // Use VersionCache for successful semver answers on native binaries; fallback directly on
    // unparseable single-candidate output or errors without ever memoizing failures.
    let mut non_semver_single_ok = false;
    let cached = VERSIONS
        .probe(
            resolve,
            (&options.binary, &context),
            ProbeRunError::Broken(None),
            async {
                match run_output_detailed(options, &["--version"], remaining).await {
                    Ok((true, stdout, stderr)) => {
                        if let Some(version) =
                            parse_version(&stdout).or_else(|| parse_version(&stderr))
                        {
                            Ok(version)
                        } else if single {
                            non_semver_single_ok = true;
                            Err(ProbeRunError::Broken(None))
                        } else {
                            Err(ProbeRunError::Broken(node_startup_cause(&stderr)))
                        }
                    }
                    Ok((false, _, stderr)) => {
                        Err(ProbeRunError::Broken(node_startup_cause(&stderr)))
                    }
                    Err(error) => Err(error),
                }
            },
        )
        .await;
    match cached {
        Ok(version) => Ok(Some(version)),
        Err(_) if non_semver_single_ok => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) async fn preflight(options: &mut LaunchOptions) -> Result<Option<String>, String> {
    select_version(options, false)
        .await
        .map_err(ProbeRunError::startup_message)
}

/// The host asks for the interactive resume command on a blocking worker.
/// Reuse the bounded, scrubbed probe only when there is a choice of installs.
pub(crate) fn terminal_program(options: &mut LaunchOptions) -> Result<(), String> {
    let mut paths = programs(options);
    if let Some(first) = paths.next()
        && paths.next().is_none()
        && first.file_name() != Some(first.as_os_str())
    {
        options.binary = first;
        return Ok(());
    }
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "Could not start Claude version check.")?;
                runtime.block_on(preflight(options)).map(|_| ())
            })
            .join()
            .map_err(|_| "Claude version check failed.")?
    })
}
