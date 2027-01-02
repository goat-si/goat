//! `goat2 doctor` without a flag: one read-only look at this machine's GOAT, its databases, the provider CLIs and
//! what they need, with a fix for whatever is wrong. It works with the host running, stopped or hung, installs
//! and repairs nothing, and shows no account name, key or token. Exit 0 when nothing failed, else 1.

use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::ServerProviderEntry;
use goat2_host_diagnostics::doctor::{Area, Check, Report, Status, data_dir, hook_validation};
use goat2_thread_store::Store;

use crate::cli::client::HostClient;
use crate::cli::{CliOutcome, EXIT_ERROR};
use crate::server::HostJson;

#[path = "doctor_audits.rs"]
pub mod audits;
#[path = "doctor_machine.rs"]
mod machine;
#[path = "doctor_providers.rs"]
mod providers;

/// A host this young may still be starting.
const STARTING: Duration = Duration::from_secs(60);
/// The running host's provider list is what it already knows; it checks nothing again for it.
const HOST_ANSWER: Duration = Duration::from_secs(10);
const LOW_SPACE_BYTES: u64 = 5_000_000_000;
const NO_SPACE_BYTES: u64 = 500_000_000;

/// `goat2 doctor`.
pub async fn execute(data_dir: &Path) -> CliOutcome {
    let dir = data_dir.to_path_buf();
    let local = tokio::task::spawn_blocking(move || {
        let host = HostState::read(&dir);
        let mut checks = host_checks(&dir, &host);
        let at_rest = matches!(host.lock, Ok(false));
        let read_through = |path: &Path| {
            goat2_thread_store::sqlite_space::quick_check_at_rest(path).map_err(|e| e.to_string())
        };
        checks.extend(data_dir::database_checks(&dir, at_rest, &read_through));
        if let Some(places) = hook_validation::StartupHookPlaces::from_system(None) {
            checks.extend(hook_validation::doctor_hook_checks(
                &places,
                Some(&goat2_host_skills::parse_toml_to_json),
            ));
            let quarantined = goat2_host_skills::GlobalSkills::for_data_dir(&dir)
                .quarantined_skills(&goat2_host_skills::SkillListOptions {
                    cwd: places.cwd.as_deref(),
                    home_dir: Some(&places.home),
                    ..Default::default()
                });
            for report in quarantined {
                checks.push(
                    Check::new(
                        Area::Host,
                        "skills.quarantined",
                        Status::Warn,
                        report.format_report(),
                    )
                    .fix(format!(
                        "Remove the flagged skill or add \"{}\" to approved-skill-hashes.json in the data folder after inspecting it.",
                        report.tree_hash
                    )),
                );
            }
        }
        (host.answering, checks)
    });
    let machine = tokio::task::spawn_blocking(|| {
        let found = providers::scan();
        let checks = machine::checks(&found);
        (found, checks)
    });
    let ((answering, mut checks), (found, machine)) = match tokio::join!(local, machine) {
        (Ok(local), Ok(machine)) => (local, machine),
        (Err(e), _) | (_, Err(e)) => {
            return CliOutcome::error("doctor_failed", format!("a check stopped: {e}"));
        }
    };
    let entries = if answering {
        host_providers(data_dir).await
    } else {
        Err("GOAT is not running, so only this terminal's view is shown.".to_owned())
    };
    checks.extend(providers::checks(&found, entries.as_deref()));
    checks.extend(machine);
    let version = goat2_host_kit::build_info::version();
    outcome(Report::new(version, shown(data_dir), checks))
}

fn outcome(report: Report) -> CliOutcome {
    outcome_of(report.health, &report)
}

fn outcome_of(health: Status, report: &impl serde::Serialize) -> CliOutcome {
    let failed = health == Status::Fail;
    match serde_json::to_value(report) {
        Ok(payload) if failed => CliOutcome::Exited {
            exit_code: EXIT_ERROR,
            payload,
        },
        Ok(payload) => CliOutcome::Applied(payload),
        Err(e) => CliOutcome::error("doctor_failed", e.to_string()),
    }
}

/// Human output of [execute]'s payload.
pub(crate) fn render_human(value: &serde_json::Value) -> Option<String> {
    let report: Report = serde_json::from_value(value.clone()).ok()?;
    Some(report.render())
}

/// The providers as the running host sees them.
async fn host_providers(data_dir: &Path) -> Result<Vec<ServerProviderEntry>, String> {
    let ask = async {
        let mut client = HostClient::connect(data_dir).await?;
        let entries = client.get_providers().await;
        client.close().await;
        entries
    };
    match tokio::time::timeout(HOST_ANSWER, ask).await {
        Ok(Ok(entries)) => Ok(entries),
        Ok(Err(CliOutcome::Error { message, .. })) => {
            Err(format!("GOAT did not list its providers: {message}"))
        }
        Ok(Err(_)) | Err(_) => Err("GOAT did not list its providers in time.".to_owned()),
    }
}

/// `path` with the home folder as `~`.
fn shown(path: &Path) -> String {
    let homes: Vec<String> = goat2_engine_api::home::home_dir()
        .map(|home| home.display().to_string())
        .into_iter()
        .collect();
    crate::providers::cli_scan::redact_home(&path.display().to_string(), &homes)
}

/// What the data folder says about its host, read once.
struct HostState {
    /// Whether a host holds the store.
    lock: Result<bool, String>,
    record: Option<HostJson>,
    /// A record is there but cannot be read.
    unreadable: bool,
    /// The recorded host answered as itself.
    answering: bool,
    /// The recorded process has ended.
    gone: bool,
    now_ms: u64,
}

impl HostState {
    fn read(data_dir: &Path) -> Self {
        let path = data_dir.join("host.json");
        let record = crate::server::read_host_json(&path);
        let gone = record.as_ref().is_some_and(crate::server::record_gone);
        Self {
            lock: Store::lock_held(data_dir).map_err(|e| e.to_string()),
            unreadable: record.is_none() && std::fs::symlink_metadata(&path).is_ok(),
            answering: crate::server::status(data_dir)["running"] == true,
            gone,
            record,
            now_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_millis() as u64),
        }
    }
}

fn host_checks(dir: &Path, host: &HostState) -> Vec<Check> {
    let mut checks = vec![data_dir::folder(dir, &shown(dir))];
    checks.extend(process(host));
    if let Some(record) = host.record.as_ref().filter(|_| host.answering) {
        let own = goat2_host_kit::build_info::version();
        if !record.version.is_empty() && record.version != own {
            let invoked = invoked_cli_path();
            let host_exe = running_program(record.pid);
            let home = goat2_engine_api::home::home_dir();
            let local_app_data = std::env::var_os("LOCALAPPDATA")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from);
            let bundled = discover_bundled_cli(
                &record.version,
                host_exe.as_deref(),
                home.as_deref(),
                local_app_data.as_deref(),
                invoked.as_deref(),
            );
            checks.extend(versions_with_paths(
                &record.version,
                &own,
                invoked.as_deref(),
                bundled.as_deref(),
            ));
        }
    }
    checks.extend(space(goat2_host_store::artifacts::available_bytes(dir)));
    checks
}

fn end_process(pid: u32) -> String {
    if cfg!(windows) {
        format!("Quit GOAT. If process {pid} stays, end it in Task Manager, then start GOAT again.")
    } else {
        format!("Quit GOAT. If process {pid} stays, end it with kill {pid}, then start GOAT again.")
    }
}

/// The lock, the record and the answer of the host together: any one alone can mislead.
fn process(host: &HostState) -> Vec<Check> {
    let check = |status, summary: String| Check::new(Area::Host, "host.process", status, summary);
    let held = match &host.lock {
        Ok(held) => *held,
        Err(error) => {
            return vec![
                check(
                    Status::Fail,
                    format!("The data folder's lock cannot be read: {error}."),
                )
                .fix("Give your account access to store.lock in the data folder."),
            ];
        }
    };
    let found = match (&host.record, held) {
        (Some(record), true) if host.answering => check(
            Status::Ok,
            format!(
                "GOAT is running (process {}, port {}).",
                record.pid, record.port
            ),
        ),
        (Some(record), true)
            if host.now_ms.saturating_sub(record.started_at_ms) < STARTING.as_millis() as u64 =>
        {
            check(
                Status::Warn,
                format!(
                    "GOAT (process {}) started a moment ago and does not answer yet.",
                    record.pid
                ),
            )
            .fix("Run goat2 doctor again in a minute.")
        }
        (Some(record), true) if !host.gone => check(
            Status::Fail,
            format!(
                "GOAT (process {}) has the data folder open but does not answer.",
                record.pid
            ),
        )
        .fix(end_process(record.pid)),
        (_, true) => check(
            Status::Fail,
            "A program has the data folder open, and it is not the GOAT recorded there.".to_owned(),
        )
        .fix("Quit every GOAT (also one another account runs), then start it again."),
        (None, false) if host.unreadable => check(
            Status::Fail,
            "GOAT is not running, and the record of its last run cannot be read.".to_owned(),
        )
        .fix("Delete host.json in the data folder. GOAT writes a new one when it starts."),
        (None, false) => check(Status::Ok, "GOAT is not running.".to_owned()),
        (Some(record), false) if host.gone => check(
            Status::Ok,
            format!(
                "GOAT is not running. Its last run (process {}) ended without cleaning up, which the next start does.",
                record.pid
            ),
        ),
        (Some(record), false) => check(
            Status::Warn,
            format!(
                "GOAT is not running, but process {} from its last run's record is there.",
                record.pid
            ),
        )
        .fix(end_process(record.pid)),
    };
    vec![found]
}

fn cli_bin_filename() -> &'static str {
    if cfg!(windows) { "goat2.exe" } else { "goat2" }
}

#[cfg(target_os = "linux")]
fn running_program(pid: u32) -> Option<PathBuf> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    match path.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
        Some(replaced) => Some(PathBuf::from(replaced)),
        None => Some(path),
    }
}

#[cfg(target_os = "macos")]
fn running_program(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut buf = vec![0u8; 4096];
    let size = u32::try_from(buf.len()).ok()?;
    // SAFETY: proc_pidpath writes at most `size` bytes into `buf` and returns how many it wrote.
    let written = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), size) };
    buf.truncate(usize::try_from(written).ok().filter(|n| *n > 0)?);
    Some(PathBuf::from(std::ffi::OsString::from_vec(buf)))
}

#[cfg(windows)]
fn running_program(pid: u32) -> Option<PathBuf> {
    crate::service::windows_process::executable(pid).ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn running_program(_: u32) -> Option<PathBuf> {
    None
}

fn invoked_cli_path() -> Option<PathBuf> {
    let argv0 = std::env::args_os().next();
    let path_env = std::env::var_os("PATH");
    let current_exe = std::env::current_exe().ok();
    invoked_cli_path_from(
        argv0.as_deref(),
        path_env.as_deref(),
        current_exe.as_deref(),
    )
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn invoked_cli_path_from(
    argv0: Option<&std::ffi::OsStr>,
    path_env: Option<&std::ffi::OsStr>,
    current_exe: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(raw) = argv0.filter(|s| !s.is_empty()) {
        let candidate = PathBuf::from(raw);
        let has_sep = candidate.components().count() > 1;
        if has_sep {
            return std::path::absolute(&candidate).ok().or(Some(candidate));
        }
        if let Some(path_env) = path_env {
            let found = goat2_engine_api::path_env::executable_folders(path_env)
                .flat_map(|dir| {
                    let mut list = vec![dir.join(&candidate)];
                    if cfg!(windows) && candidate.extension().is_none() {
                        let mut with_exe = candidate.as_os_str().to_os_string();
                        with_exe.push(".exe");
                        list.push(dir.join(with_exe));
                    }
                    list
                })
                .find(|p| {
                    is_executable_file(p) && current_exe.is_none_or(|exe| same_binary(p, exe))
                });
            if let Some(found) = found {
                return Some(found);
            }
        }
    }
    current_exe.map(Path::to_path_buf)
}

fn same_binary(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    real(a) == real(b)
}

/// Finds the bundled `goat2` CLI matching the running host: first beside the running `goat2-host`
/// binary, then in the server install prefix, then in standard desktop app install locations.
fn discover_bundled_cli(
    host_version: &str,
    host_exe: Option<&Path>,
    home: Option<&Path>,
    local_app_data: Option<&Path>,
    invoked_cli: Option<&Path>,
) -> Option<PathBuf> {
    let bin = cli_bin_filename();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(exe) = host_exe {
        candidates.push(exe.with_file_name(bin));
    }
    if cfg!(windows) {
        if let Some(base) = local_app_data {
            let server = base.join("goat2-host");
            if !host_version.is_empty() {
                candidates.push(server.join("versions").join(host_version).join(bin));
            }
            candidates.push(server.join("current").join(bin));
            for app in ["GOAT 2", "GOAT 2 (Nightly)"] {
                candidates.push(
                    base.join("Programs")
                        .join(app)
                        .join("resources")
                        .join("bin")
                        .join(bin),
                );
            }
        }
    } else if let Some(home) = home {
        let server = home.join(".local").join("share").join("goat2-host");
        if !host_version.is_empty() {
            candidates.push(server.join("versions").join(host_version).join(bin));
        }
        candidates.push(server.join("current").join(bin));
        if cfg!(target_os = "macos") {
            for root in [PathBuf::from("/Applications"), home.join("Applications")] {
                for app in ["GOAT 2.app", "GOAT 2 (Nightly).app", "GOAT 2 (Dev).app"] {
                    candidates.push(
                        root.join(app)
                            .join("Contents")
                            .join("Resources")
                            .join("bin")
                            .join(bin),
                    );
                }
            }
        } else {
            candidates.push(
                home.join(".local")
                    .join("share")
                    .join("goat2-desktop")
                    .join("resources")
                    .join("bin")
                    .join(bin),
            );
            for app in ["GOAT 2", "GOAT 2 (Nightly)"] {
                candidates.push(
                    PathBuf::from("/opt")
                        .join(app)
                        .join("resources")
                        .join("bin")
                        .join(bin),
                );
            }
        }
    }
    let _ = local_app_data;
    candidates
        .into_iter()
        .find(|path| path.is_file() && invoked_cli.is_none_or(|inv| !same_binary(path, inv)))
}

/// A CLI of another version than the host it talks to.
#[cfg_attr(
    not(test),
    allow(dead_code, reason = "convenience wrapper used in unit tests")
)]
fn versions(host: &str, own: &str) -> Option<Check> {
    versions_with_paths(host, own, invoked_cli_path().as_deref(), None)
}

/// Compares the running host version with this CLI's version and builds an actionable warning
/// naming the invoked CLI path, the bundled binary path (when found), and the exact fix command.
fn versions_with_paths(
    host: &str,
    own: &str,
    invoked_cli: Option<&Path>,
    bundled_cli: Option<&Path>,
) -> Option<Check> {
    if host.is_empty() || host == own {
        return None;
    }
    let invoked_shown = invoked_cli.map(shown);
    let bundled_shown = bundled_cli.map(shown);
    let summary = match (&invoked_shown, &bundled_shown) {
        (Some(inv), Some(bundled)) => format!(
            "This goat2 ({inv}) is {own}, and the running GOAT is {host}. Bundled CLI: {bundled}."
        ),
        (None, Some(bundled)) => {
            format!("This goat2 is {own}, and the running GOAT is {host}. Bundled CLI: {bundled}.")
        }
        (Some(inv), None) => {
            format!("This goat2 ({inv}) is {own}, and the running GOAT is {host}.")
        }
        (None, None) => format!("This goat2 is {own}, and the running GOAT is {host}."),
    };
    let fix = if cfg!(windows) {
        match (&bundled_shown, &invoked_shown) {
            (Some(bundled), Some(inv)) => format!(
                "Update the stale CLI on your PATH with the bundled binary: Copy-Item -Force '{}' '{}' (or restart GOAT if an update is in progress).",
                bundled.replace('\'', "''"),
                inv.replace('\'', "''")
            ),
            (Some(bundled), None) => format!(
                "Put {bundled} ahead of the stale goat2.exe on your PATH, or restart GOAT to finish an update."
            ),
            (None, Some(inv)) => format!(
                "Restart GOAT to finish an update. If they still differ, {inv} on your PATH is stale — replace it with the bundled goat2.exe (Copy-Item -Force '<bundled-goat2.exe>' '{}').",
                inv.replace('\'', "''")
            ),
            (None, None) => {
                "Restart GOAT to finish an update. If they still differ, replace the stale goat2.exe on your PATH with the bundled binary (Copy-Item -Force '<bundled-goat2.exe>' '<stale-goat2.exe>')."
                    .to_owned()
            }
        }
    } else {
        match (&bundled_shown, &invoked_shown) {
            (Some(bundled), Some(inv)) => format!(
                "Update the stale CLI on your PATH to point to the bundled binary: ln -sfn {} {} (or restart GOAT if an update is in progress).",
                data_dir::shell_word(bundled),
                data_dir::shell_word(inv)
            ),
            (Some(bundled), None) => format!(
                "Update the stale CLI on your PATH to point to the bundled binary: ln -sfn {} ~/.local/bin/goat2 (or restart GOAT if an update is in progress).",
                data_dir::shell_word(bundled)
            ),
            (None, Some(inv)) => format!(
                "Restart GOAT to finish an update. If they still differ, {inv} on your PATH is stale — point it to the bundled goat2 binary (ln -sfn <bundled-goat2> {}).",
                data_dir::shell_word(inv)
            ),
            (None, None) => {
                "Restart GOAT to finish an update. If they still differ, point the stale goat2 on your PATH to the bundled binary (ln -sfn <bundled-goat2> ~/.local/bin/goat2)."
                    .to_owned()
            }
        }
    };
    Some(Check::new(Area::Host, "host.version", Status::Warn, summary).fix(fix))
}

fn space(free: Option<u64>) -> Option<Check> {
    let free = free?;
    let said = data_dir::megabytes(free);
    let check = |status, summary| Check::new(Area::Host, "host.diskSpace", status, summary);
    Some(match free {
        0..NO_SPACE_BYTES => check(
            Status::Fail,
            format!(
                "Only {said} are free on the data folder's disk, so GOAT cannot save its work."
            ),
        )
        .fix("Free some disk space."),
        NO_SPACE_BYTES..LOW_SPACE_BYTES => check(
            Status::Warn,
            format!("Only {said} are free on the data folder's disk."),
        )
        .fix("Free some disk space. goat2 storage audit shows what GOAT itself uses."),
        _ => check(
            Status::Ok,
            format!("{said} are free on the data folder's disk."),
        ),
    })
}

#[cfg(test)]
#[path = "doctor_check_tests.rs"]
mod tests;
