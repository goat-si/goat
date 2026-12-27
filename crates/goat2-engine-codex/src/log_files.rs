//! Codex keeps its logs in databases and text files that any account of the machine can read. The ones a
//! process GOAT started makes are closed to everyone but their owner.
//!
//! Only files made since that process started are touched: a log that was there before keeps the mode
//! its owner gave it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::engine::CodexEngineOptions;
use crate::home_layout::HomeLayout;

/// File times come from a clock that can be a few milliseconds behind the system's.
const CLOCK_STEP: Duration = Duration::from_millis(100);
/// A folder on a stalled volume never holds a start or a stop back for longer.
const WAIT: Duration = Duration::from_secs(2);

/// Codex opens its log database before its first answer, and SQLite gives the files beside a database its
/// mode. This is for any other log it starts later.
const WATCH_EVERY: Duration = Duration::from_secs(5);

/// The folders a Codex started with these settings keeps databases and logs in: the shared ones, and
/// the home of its own that an account's instance has.
pub(crate) fn state_dirs(
    options: &CodexEngineOptions,
    layout: Option<&HomeLayout>,
    env_set: &[(OsString, OsString)],
) -> Vec<PathBuf> {
    let mut dirs = crate::state_volume::resolve_codex_state_paths(options, layout);
    let home = env_set.iter().rev().find(|(key, _)| key == "CODEX_HOME");
    if let Some(home) = home.map(|(_, home)| PathBuf::from(home))
        && home.is_absolute()
        && !dirs.contains(&home)
    {
        dirs.push(home);
    }
    dirs
}

/// The log files one Codex process makes in its state folders.
#[derive(Debug, Clone)]
pub(crate) struct NewLogFiles {
    state_dirs: Vec<PathBuf>,
    since: SystemTime,
}

impl NewLogFiles {
    /// For a process about to start.
    pub(crate) fn from_now(state_dirs: &[PathBuf]) -> Self {
        let now = SystemTime::now();
        Self {
            state_dirs: state_dirs.to_vec(),
            since: now.checked_sub(CLOCK_STEP).unwrap_or(now),
        }
    }

    /// Closes later files too, until the task is aborted.
    pub(crate) fn watch(&self) -> Option<tokio::task::JoinHandle<()>> {
        if cfg!(not(unix)) || self.state_dirs.is_empty() {
            return None;
        }
        let logs = self.clone();
        Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(WATCH_EVERY).await;
                logs.close_to_others().await;
            }
        }))
    }

    /// Makes the files made until now readable and writable by their owner only. Best effort: a
    /// session never fails because Codex keeps its logs on a file system without modes.
    pub(crate) async fn close_to_others(&self) {
        if cfg!(not(unix)) || self.state_dirs.is_empty() {
            return;
        }
        let (dirs, since) = (self.state_dirs.clone(), self.since);
        let work = tokio::task::spawn_blocking(move || {
            for dir in &dirs {
                close_in(dir, since, is_log_database);
                close_in(&dir.join("log"), since, |name| name.ends_with(".log"));
            }
        });
        let _ = tokio::time::timeout(WAIT, work).await;
    }
}

/// `logs_<version>.sqlite` and the files SQLite keeps beside it.
fn is_log_database(name: &str) -> bool {
    name.strip_prefix("logs_")
        .and_then(|rest| rest.split_once(".sqlite"))
        .is_some_and(|(version, beside)| {
            !version.is_empty()
                && version.bytes().all(|b| b.is_ascii_digit())
                && matches!(beside, "" | "-wal" | "-shm" | "-journal")
        })
}

#[cfg(unix)]
fn close_in(dir: &Path, since: SystemTime, is_log: impl Fn(&str) -> bool) {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if !entry.file_name().to_str().is_some_and(&is_log) {
            continue;
        }
        // Checked and changed through one descriptor, so neither a link nor a file put in its place is
        // followed. Closing it drops no lock of SQLite's: this process has none on Codex's logs.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(entry.path());
        let Ok((file, meta)) = file.and_then(|file| file.metadata().map(|meta| (file, meta)))
        else {
            continue;
        };
        let is_new = meta.created().is_ok_and(|made| made >= since);
        if meta.is_file() && is_new && meta.permissions().mode() & 0o077 != 0 {
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
    }
}

#[cfg(not(unix))]
fn close_in(_dir: &Path, _since: SystemTime, _is_log: impl Fn(&str) -> bool) {}

#[cfg(test)]
mod tests {
    use super::is_log_database;

    #[test]
    fn only_codex_log_databases_are_named() {
        for name in ["logs_2.sqlite", "logs_10.sqlite-wal", "logs_2.sqlite-shm"] {
            assert!(is_log_database(name), "{name}");
        }
        for name in [
            "state_5.sqlite",
            "logs_.sqlite",
            "logs_x.sqlite",
            "logs_2.sqlite.bak",
        ] {
            assert!(!is_log_database(name), "{name}");
        }
    }
}
