//! Codex keeps its logs in databases and text files that any account of the machine can read. The ones a
//! process GOAT started makes are closed to everyone but their owner.
//!
//! Only files made since that process started are touched: a log that was there before keeps the mode
//! its owner gave it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use crate::engine::CodexEngineOptions;
use crate::home_layout::HomeLayout;

/// File times come from a clock that can be a few milliseconds behind the system's.
const CLOCK_STEP: Duration = Duration::from_millis(100);
/// A folder on a stalled volume never holds a start or a stop back for longer.
const WAIT: Duration = Duration::from_secs(2);

/// Codex opens its log database before its first answer, and SQLite gives the files beside a database its
/// mode. This is for any other log it starts later: starts at 5s and backs off up to 15s while quiet,
/// skipping `read_dir`/file-open sweeps whenever directory metadata is unchanged and past the coarse-tick window.
const WATCH_INITIAL: Duration = Duration::from_secs(5);
const WATCH_MAX: Duration = Duration::from_secs(15);
const COARSE_TICK_MARGIN: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DirStamp {
    modified: Option<SystemTime>,
    #[cfg(unix)]
    ctime: (i64, i64),
}

fn dir_stamp(path: &Path) -> Option<DirStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(DirStamp {
        modified: meta.modified().ok(),
        #[cfg(unix)]
        ctime: {
            use std::os::unix::fs::MetadataExt;
            (meta.ctime(), meta.ctime_nsec())
        },
    })
}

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
    /// Held while the folders are read, also past [WAIT]: a stalled volume keeps one thread, never more.
    scan: Arc<tokio::sync::Mutex<()>>,
}

impl NewLogFiles {
    /// For a process about to start.
    pub(crate) fn from_now(state_dirs: &[PathBuf]) -> Self {
        let now = SystemTime::now();
        Self {
            state_dirs: state_dirs.to_vec(),
            since: now.checked_sub(CLOCK_STEP).unwrap_or(now),
            scan: Arc::default(),
        }
    }

    /// Closes later files too, until the task is aborted.
    pub(crate) fn watch(&self) -> Option<tokio::task::JoinHandle<()>> {
        if cfg!(not(unix)) || self.state_dirs.is_empty() {
            return None;
        }
        let logs = self.clone();
        Some(tokio::spawn(async move {
            let mut last_stamps: std::collections::HashMap<PathBuf, Option<DirStamp>> =
                std::collections::HashMap::new();
            let mut interval = WATCH_INITIAL;
            loop {
                tokio::time::sleep(interval).await;
                let (changed, next_stamps) = logs.close_if_dirs_changed(last_stamps).await;
                last_stamps = next_stamps;
                if changed {
                    interval = WATCH_INITIAL;
                } else {
                    interval = (interval * 2).min(WATCH_MAX);
                }
            }
        }))
    }

    async fn close_if_dirs_changed(
        &self,
        last_stamps: std::collections::HashMap<PathBuf, Option<DirStamp>>,
    ) -> (bool, std::collections::HashMap<PathBuf, Option<DirStamp>>) {
        self.close_if_dirs_changed_at(last_stamps, SystemTime::now())
            .await
    }

    async fn close_if_dirs_changed_at(
        &self,
        mut last_stamps: std::collections::HashMap<PathBuf, Option<DirStamp>>,
        now: SystemTime,
    ) -> (bool, std::collections::HashMap<PathBuf, Option<DirStamp>>) {
        if cfg!(not(unix)) || self.state_dirs.is_empty() {
            return (false, last_stamps);
        }
        let (dirs, since) = (self.state_dirs.clone(), self.since);
        let scan = Arc::clone(&self.scan).lock_owned();
        let fallback_stamps = last_stamps.clone();
        let work = async move {
            let alone = scan.await;
            tokio::task::spawn_blocking(move || {
                let _alone = alone;
                let mut any_changed = false;
                let is_fresh = |stamp: Option<DirStamp>| {
                    stamp
                        .and_then(|s| s.modified)
                        .and_then(|m| now.duration_since(m).ok())
                        .is_some_and(|age| age < COARSE_TICK_MARGIN)
                };
                for dir in &dirs {
                    let root_stamp = dir_stamp(dir);
                    if last_stamps.get(dir) != Some(&root_stamp) || is_fresh(root_stamp) {
                        last_stamps.insert(dir.clone(), root_stamp);
                        if root_stamp.is_some() {
                            close_in(dir, since, is_log_database);
                            any_changed = true;
                        }
                    }
                    let log_dir = dir.join("log");
                    let log_stamp = dir_stamp(&log_dir);
                    if last_stamps.get(&log_dir) != Some(&log_stamp) || is_fresh(log_stamp) {
                        last_stamps.insert(log_dir.clone(), log_stamp);
                        if log_stamp.is_some() {
                            close_in(&log_dir, since, |name| name.ends_with(".log"));
                            any_changed = true;
                        }
                    }
                }
                (any_changed, last_stamps)
            })
            .await
            .unwrap_or((false, fallback_stamps))
        };
        tokio::time::timeout(WAIT, work)
            .await
            .unwrap_or_else(|_| (false, std::collections::HashMap::new()))
    }

    /// Makes the files made until now readable and writable by their owner only. Best effort: a
    /// session never fails because Codex keeps its logs on a file system without modes.
    pub(crate) async fn close_to_others(&self) {
        if cfg!(not(unix)) || self.state_dirs.is_empty() {
            return;
        }
        let (dirs, since) = (self.state_dirs.clone(), self.since);
        let scan = Arc::clone(&self.scan).lock_owned();
        let work = async move {
            let alone = scan.await;
            let read = tokio::task::spawn_blocking(move || {
                let _alone = alone;
                for dir in &dirs {
                    close_in(dir, since, is_log_database);
                    close_in(&dir.join("log"), since, |name| name.ends_with(".log"));
                }
            });
            let _ = read.await;
        };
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

    #[cfg(unix)]
    #[tokio::test]
    async fn a_scan_that_hangs_is_never_joined_by_a_second_one() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("goat2-codex-logs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let logs = super::NewLogFiles::from_now(std::slice::from_ref(&dir));
        let log = dir.join("logs_2.sqlite");
        std::fs::write(&log, b"entry").unwrap();
        std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mode = || std::fs::metadata(&log).unwrap().permissions().mode() & 0o777;

        let hanging = std::sync::Arc::clone(&logs.scan).lock_owned().await;
        logs.close_to_others().await;
        assert_eq!(mode(), 0o644, "no second scan started");
        drop(hanging);
        logs.close_to_others().await;
        assert_eq!(mode(), 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn dir_stamp_watcher_skips_unchanged_dirs_and_closes_new_logs() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let logs = super::NewLogFiles::from_now(&[dir.path().to_path_buf()]);
        let log1 = dir.path().join("logs_1.sqlite");
        std::fs::write(&log1, b"first").unwrap();
        std::fs::set_permissions(&log1, std::fs::Permissions::from_mode(0o644)).unwrap();

        let (changed1, stamps) = logs.close_if_dirs_changed(Default::default()).await;
        assert!(
            changed1,
            "initial scan should run and tighten logs_1.sqlite"
        );
        assert_eq!(
            std::fs::metadata(&log1).unwrap().permissions().mode() & 0o777,
            0o600
        );

        let (changed2, _stamps2) = logs
            .close_if_dirs_changed_at(
                stamps,
                std::time::SystemTime::now()
                    + super::COARSE_TICK_MARGIN
                    + std::time::Duration::from_secs(1),
            )
            .await;
        assert!(
            !changed2,
            "unchanged directory past coarse-tick window must skip rescan"
        );
    }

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
