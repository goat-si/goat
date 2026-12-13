//! Crash journal for a managed computer-use helper upgrade (Part 9-02 §5.1).
//!
//! The installer writes this file before it moves `active`. A later process recovers only when the
//! writer is gone. A live writer (same boot, pid still alive, journal still young) is left alone:
//! its `.staging-*` directory is not deleted and `active` is not swapped back underneath it.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::is_valid_cdhash;

pub(super) const UPGRADE_JOURNAL_FILE: &str = ".upgrade-journal.json";
const STALE: Duration = Duration::from_secs(2 * 3600);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct UpgradeJournal {
    pub pid: u32,
    pub started_ms: u64,
    pub boot_time_ms: u64,
    pub previous_generation: Option<String>,
    pub wanted_generation: String,
    pub app_name: String,
    pub staging_dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Recovery {
    Absent,
    /// Another live installer owns this journal. Do not recover and do not delete its staging dir.
    Deferred,
    Settled,
}

/// Removes the journal on drop. A crash skips this, which is what the next launch recovers.
pub(super) struct JournalGuard {
    root: PathBuf,
}

impl Drop for JournalGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.root.join(UPGRADE_JOURNAL_FILE));
    }
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

pub(super) fn arm_journal(root: &Path, journal: &UpgradeJournal) -> Result<JournalGuard, String> {
    validate(journal, &journal.app_name)?;
    if !is_real_directory(root) {
        return Err("helper root is not a real directory".into());
    }
    let path = root.join(UPGRADE_JOURNAL_FILE);
    refuse_symlink(&path)?;
    let bytes = serde_json::to_vec(journal).map_err(|e| e.to_string())?;
    write_private(&path, &bytes)?;
    Ok(JournalGuard {
        root: root.to_path_buf(),
    })
}

pub(super) fn recover_interrupted_helper_upgrade(
    root: &Path,
    app_name: &str,
    alive: impl Fn(u32) -> bool,
    boot_time_ms: u64,
) -> Result<Recovery, String> {
    let path = root.join(UPGRADE_JOURNAL_FILE);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Recovery::Absent),
        Err(e) => return Err(format!("cannot read helper upgrade journal: {e}")),
    };
    let journal: UpgradeJournal = match serde_json::from_slice(&bytes) {
        Ok(journal) => journal,
        Err(_) => {
            let _ = fs::remove_file(&path);
            return Ok(Recovery::Settled);
        }
    };
    if validate(&journal, app_name).is_err() {
        let _ = fs::remove_file(&path);
        return Ok(Recovery::Settled);
    }
    let age_ms = now_ms().saturating_sub(journal.started_ms);
    let young = age_ms < u64::try_from(STALE.as_millis()).unwrap_or(u64::MAX);
    if journal.pid != std::process::id()
        && journal.boot_time_ms == boot_time_ms
        && young
        && alive(journal.pid)
    {
        return Ok(Recovery::Deferred);
    }
    settle(root, &journal)?;
    let _ = fs::remove_file(&path);
    Ok(Recovery::Settled)
}

/// Settles an upgrade whose writer is gone. Whatever sits at `active` was never health-checked, so it is never kept
/// on trust: when the previous generation was moved aside it goes back, and a fresh install (no previous generation)
/// is removed so the next resolve installs and probes it again.
fn settle(root: &Path, journal: &UpgradeJournal) -> Result<(), String> {
    let active = root.join(&journal.app_name);
    match journal.previous_generation.as_deref() {
        Some(prev) => {
            let previous = root.join("generations").join(prev).join(&journal.app_name);
            // Still at `active` when the swap never started: then there is nothing to undo.
            if is_real_directory(&previous) {
                remove_failed_fresh_install(&active);
                fs::rename(&previous, &active)
                    .map_err(|e| format!("cannot restore the previous helper generation: {e}"))?;
            }
        }
        None => remove_failed_fresh_install(&active),
    }
    let staging = root.join("generations").join(&journal.staging_dir);
    if is_real_directory(&staging) {
        fs::remove_dir_all(&staging).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn validate(journal: &UpgradeJournal, app_name: &str) -> Result<(), String> {
    if journal.app_name != app_name || !single_component(app_name) {
        return Err("helper upgrade journal names another app".into());
    }
    if !is_valid_cdhash(&journal.wanted_generation) {
        return Err("helper upgrade journal has a bad wanted generation".into());
    }
    if let Some(prev) = journal.previous_generation.as_deref()
        && !is_valid_cdhash(prev)
    {
        return Err("helper upgrade journal has a bad previous generation".into());
    }
    if !valid_staging(&journal.staging_dir) {
        return Err("helper upgrade journal has a bad staging directory".into());
    }
    Ok(())
}

fn single_component(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
}

fn valid_staging(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(".staging-") else {
        return false;
    };
    !rest.is_empty()
        && rest.len() <= 64
        && rest.bytes().all(|b| b.is_ascii_hexdigit())
        && single_component(name)
}

fn is_real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !meta.file_type().is_symlink())
}

/// Deletes a real directory. A symlink is removed as a symlink and its target is left in place.
pub(super) fn remove_failed_fresh_install(active: &Path) {
    let Ok(meta) = fs::symlink_metadata(active) else {
        return;
    };
    if meta.file_type().is_symlink() {
        let _ = fs::remove_file(active);
        return;
    }
    if meta.is_dir() {
        let _ = fs::remove_dir_all(active);
    }
}

fn refuse_symlink(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            Err("helper upgrade journal is not a regular file".into())
        }
        Ok(_) => Ok(()),
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let result = (|| -> Result<(), String> {
        let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())?;
        file.sync_all().map_err(|e| e.to_string())?;
        fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn journal(staging: &str) -> UpgradeJournal {
        UpgradeJournal {
            pid: 4242,
            started_ms: now_ms(),
            boot_time_ms: 10,
            previous_generation: Some("prevhash1".into()),
            wanted_generation: "wanthash1".into(),
            app_name: "GOAT Computer Use.app".into(),
            staging_dir: staging.into(),
        }
    }

    #[test]
    fn recovery_restores_the_previous_generation_and_only_its_staging_dir() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let app = "GOAT Computer Use.app";
        let previous = root.join("generations").join("prevhash1").join(app);
        fs::create_dir_all(&previous).unwrap();
        fs::write(previous.join("ok"), "prev").unwrap();
        let own = root.join("generations").join(".staging-aa");
        let other = root.join("generations").join(".staging-bb");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("keep"), "sibling").unwrap();
        let mut record = journal(".staging-aa");
        record.pid = std::process::id().wrapping_add(1);
        record.boot_time_ms = 10;
        let bytes = serde_json::to_vec(&record).unwrap();
        fs::write(root.join(UPGRADE_JOURNAL_FILE), bytes).unwrap();
        let recovery = recover_interrupted_helper_upgrade(root, app, |_| false, 10).unwrap();
        assert_eq!(recovery, Recovery::Settled);
        assert_eq!(
            fs::read_to_string(root.join(app).join("ok")).unwrap(),
            "prev"
        );
        assert!(!own.exists());
        assert_eq!(fs::read_to_string(other.join("keep")).unwrap(), "sibling");
        assert!(!root.join(UPGRADE_JOURNAL_FILE).exists());
    }

    #[test]
    fn a_crashed_fresh_install_is_removed_and_a_crashed_swap_goes_back() {
        let app = "GOAT Computer Use.app";
        let write = |root: &Path, previous: Option<&str>| {
            let mut record = journal(".staging-aa");
            record.pid = std::process::id().wrapping_add(1);
            record.previous_generation = previous.map(str::to_owned);
            fs::write(
                root.join(UPGRADE_JOURNAL_FILE),
                serde_json::to_vec(&record).unwrap(),
            )
            .unwrap();
        };

        // Fresh install: the swapped-in build was never probed, so it does not stay active.
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(app).join("new")).unwrap();
        write(dir.path(), None);
        let recovery = recover_interrupted_helper_upgrade(dir.path(), app, |_| false, 10).unwrap();
        assert_eq!(recovery, Recovery::Settled);
        assert!(!dir.path().join(app).exists());

        // Upgrade that crashed after the swap: the previous generation replaces the unprobed build.
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(app)).unwrap();
        fs::write(dir.path().join(app).join("which"), "new").unwrap();
        let previous = dir.path().join("generations").join("prevhash1").join(app);
        fs::create_dir_all(&previous).unwrap();
        fs::write(previous.join("which"), "old").unwrap();
        write(dir.path(), Some("prevhash1"));
        recover_interrupted_helper_upgrade(dir.path(), app, |_| false, 10).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(app).join("which")).unwrap(),
            "old"
        );
        assert!(!previous.exists());

        // Upgrade that crashed before the swap: the active build is still the old one and stays.
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(app)).unwrap();
        fs::write(dir.path().join(app).join("which"), "old").unwrap();
        write(dir.path(), Some("prevhash1"));
        recover_interrupted_helper_upgrade(dir.path(), app, |_| false, 10).unwrap();
        assert_eq!(
            fs::read_to_string(dir.path().join(app).join("which")).unwrap(),
            "old"
        );
    }

    #[test]
    fn a_live_pid_on_this_boot_defers() {
        let dir = tempfile::tempdir().unwrap();
        let mut record = journal(".staging-aa");
        record.pid = std::process::id().wrapping_add(9);
        record.boot_time_ms = 77;
        fs::create_dir_all(dir.path().join("generations").join(".staging-aa")).unwrap();
        fs::write(
            dir.path().join(UPGRADE_JOURNAL_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let recovery = recover_interrupted_helper_upgrade(
            dir.path(),
            "GOAT Computer Use.app",
            |pid| pid == record.pid,
            77,
        )
        .unwrap();
        assert_eq!(recovery, Recovery::Deferred);
        assert!(dir.path().join("generations").join(".staging-aa").is_dir());
        assert!(dir.path().join(UPGRADE_JOURNAL_FILE).is_file());
    }

    #[test]
    fn a_bad_staging_name_does_not_delete_siblings() {
        let dir = tempfile::tempdir().unwrap();
        let sibling = dir.path().join("generations").join(".staging-cc");
        fs::create_dir_all(&sibling).unwrap();
        fs::write(sibling.join("keep"), "x").unwrap();
        let mut record = journal("../.staging-cc");
        record.staging_dir = "../.staging-cc".into();
        fs::write(
            dir.path().join(UPGRADE_JOURNAL_FILE),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
        let recovery =
            recover_interrupted_helper_upgrade(dir.path(), "GOAT Computer Use.app", |_| false, 10)
                .unwrap();
        assert_eq!(recovery, Recovery::Settled);
        assert_eq!(fs::read_to_string(sibling.join("keep")).unwrap(), "x");
    }

    #[cfg(unix)]
    #[test]
    fn removing_a_failed_fresh_install_does_not_follow_a_symlink() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real");
        fs::create_dir_all(target.join("keep")).unwrap();
        let link = dir.path().join("GOAT Computer Use.app");
        symlink(&target, &link).unwrap();
        remove_failed_fresh_install(&link);
        assert!(!link.exists());
        assert!(target.join("keep").is_dir());
    }
}
