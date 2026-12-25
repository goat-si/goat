//! `goat2 doctor` without a flag: one read-only look at this machine's GOAT, its databases, the provider CLIs and
//! what they need, with a fix for whatever is wrong. It works with the host running, stopped or hung, installs
//! and repairs nothing, and shows no account name, key or token. Exit 0 when nothing failed, else 1.

use std::path::Path;
use std::time::Duration;

use goat2_contracts::ServerProviderEntry;
use goat2_host_diagnostics::doctor::{Area, Check, Report, Status, data_dir};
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
        checks.extend(versions(
            &record.version,
            &goat2_host_kit::build_info::version(),
        ));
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

/// A CLI of another version than the host it talks to.
fn versions(host: &str, own: &str) -> Option<Check> {
    (!host.is_empty() && host != own).then(|| {
        Check::new(
            Area::Host,
            "host.version",
            Status::Warn,
            format!("This goat2 is {own}, and the running GOAT is {host}."),
        )
        .fix("Restart GOAT to finish an update. If they still differ, the goat2 on your PATH is from another install.")
    })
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
