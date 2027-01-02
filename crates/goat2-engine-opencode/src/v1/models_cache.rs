//! The model catalog an owned OpenCode 1.x reads (goat-si/goat#5555). OpenCode answers `GET /provider` from
//! `<XDG cache>/opencode/models.json` and, while that file is missing, from the models.dev snapshot built into its
//! binary, which can name models models.dev no longer serves (OpenCode 1.19.6 listed `opencode/flint-40b-free`, gone
//! upstream, so the first chat failed with "model not found"). It refreshes the file only in the background after it
//! starts, so a probe that reads the inventory at once sees the snapshot. Before the probe starts its server, a missing
//! or day-old catalog is refreshed with `opencode models --refresh`, as a person would run it.
use goat2_engine_api::LaunchSpec;
use goat2_engine_sdk::process::{ChildProcess, Launch};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock, PoisonError},
    time::{Duration, Instant, SystemTime},
};

/// How long the refresh may take. models.dev answers in about a second; the bound keeps a stuck fetch from taking much
/// of the factory's 30 s probe budget, which the version check and the server start share with it.
pub(crate) const REFRESH_BOUND: Duration = Duration::from_secs(5);

/// A catalog older than this is refreshed too (OpenCode itself refreshes after 5 minutes, once it runs).
const STALE_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// After a refresh that left the catalog missing or stale (models.dev unreachable), probes skip it this long, so an
/// offline machine does not wait on every probe.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);

/// When a refresh of each catalog file last failed.
fn failed_at() -> &'static Mutex<HashMap<PathBuf, Instant>> {
    static FAILED: OnceLock<Mutex<HashMap<PathBuf, Instant>>> = OnceLock::new();
    FAILED.get_or_init(Default::default)
}

/// Where OpenCode keeps the models.dev catalog for this launch, or None when the launch chose its own catalog
/// (`OPENCODE_MODELS_PATH`, `OPENCODE_MODELS_URL`) or turned fetching off (`OPENCODE_DISABLE_MODELS_FETCH`), or no
/// home is known. OpenCode's cache folder is `$XDG_CACHE_HOME/opencode`, else `<home>/.cache/opencode` on every
/// system (xdg-basedir), where the home is Bun's `os.homedir()`: `USERPROFILE` on Windows, `HOME` elsewhere.
pub(crate) fn catalog_file(launch: Option<&LaunchSpec>) -> Option<PathBuf> {
    let set =
        |key: &str| super::usage_limits::variable(launch, key).filter(|v| !v.trim().is_empty());
    if [
        "OPENCODE_MODELS_PATH",
        "OPENCODE_MODELS_URL",
        "OPENCODE_DISABLE_MODELS_FETCH",
    ]
    .iter()
    .any(|key| set(key).is_some())
    {
        return None;
    }
    let (first, second) = if cfg!(windows) {
        ("USERPROFILE", "HOME")
    } else {
        ("HOME", "USERPROFILE")
    };
    let cache = set("XDG_CACHE_HOME").map(PathBuf::from).or_else(|| {
        set(first)
            .or_else(|| set(second))
            .map(|home| PathBuf::from(home).join(".cache"))
    })?;
    Some(cache.join("opencode").join("models.json"))
}

/// Whether the catalog at `file` is missing or older than a day at `now`.
pub(crate) fn needs_refresh(file: &Path, now: SystemTime) -> bool {
    match std::fs::metadata(file).and_then(|meta| meta.modified()) {
        Ok(modified) => now
            .duration_since(modified)
            .is_ok_and(|age| age > STALE_AFTER),
        Err(_) => true,
    }
}

/// Refresh the catalog before a local probe when it is missing or stale; bounded by `bound`. A refresh that fails or
/// runs out of time leaves the probe as it was (the server then lists what OpenCode has), and the next probes skip it
/// for [RETRY_AFTER].
pub(crate) async fn refresh_if_stale(launch: Option<&LaunchSpec>, cwd: &Path, bound: Duration) {
    let Some(file) = catalog_file(launch) else {
        return;
    };
    if !needs_refresh(&file, SystemTime::now()) {
        return;
    }
    let recently_failed = failed_at()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&file)
        .is_some_and(|at| at.elapsed() < RETRY_AFTER);
    if recently_failed {
        return;
    }
    run_refresh(launch, cwd, bound).await;
    let mut failed = failed_at().lock().unwrap_or_else(PoisonError::into_inner);
    if needs_refresh(&file, SystemTime::now()) {
        failed.insert(file, Instant::now());
    } else {
        failed.remove(&file);
    }
}

/// `opencode models --refresh` with the launch's binary, arguments and environment, stopped at `bound`.
async fn run_refresh(launch: Option<&LaunchSpec>, cwd: &Path, bound: Duration) {
    let mut command = Launch::new(
        launch
            .and_then(|spec| spec.binary.clone())
            .filter(|binary| !binary.as_os_str().is_empty())
            .unwrap_or_else(|| "opencode".into()),
    )
    .without_host_identity();
    if let Some(spec) = launch {
        command.args.extend(spec.args.iter().map(Into::into));
        command
            .env_set
            .extend(spec.env.iter().map(|(k, v)| (k.into(), v.into())));
    }
    command.args.extend(["models", "--refresh"].map(Into::into));
    command.cwd = Some(cwd.to_path_buf());
    crate::runtime::suppress_linux_dbus_autolaunch(&mut command);
    let Ok(mut child) = ChildProcess::spawn(&command) else {
        return;
    };
    // `models` lists every model after refreshing: read it all so the child never blocks on a full pipe.
    let stdout = child.take_stdout();
    let run = async {
        if let Some(mut stdout) = stdout {
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
        }
        let _ = child.wait().await;
    };
    let finished = tokio::time::timeout(bound, run).await.is_ok();
    if !finished {
        tracing::debug!(
            "opencode models --refresh did not finish in {bound:?}; probing with the catalog OpenCode has"
        );
    }
    child.shutdown().await;
}

#[cfg(test)]
#[path = "models_cache_tests.rs"]
mod tests;
