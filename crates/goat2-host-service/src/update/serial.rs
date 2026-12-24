//! Monotonic host-feed serial (Part 9-02 §2.3).
//!
//! A verified feed serial is recorded under `<prefix>/versions/.feed-serial.json`. The lock is a
//! sibling file that is never replaced, so two updaters cannot each trust a stale floor. A serial
//! below the stored floor is a rollback and is refused. The record is mode `0600` and is never
//! followed if a symlink is planted at its path.

use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    path::Path,
    thread,
    time::Duration,
};

use serde::{Deserialize, Serialize};

/// The floor record. Not the lock: replacing this file must not drop mutual exclusion.
pub const FEED_SERIAL_FILE: &str = ".feed-serial.json";
/// Dedicated lock. Created once and never unlinked by the updater.
pub const FEED_SERIAL_LOCK: &str = ".feed-serial.lock";

const LOCK_ATTEMPTS: u32 = 40;
const LOCK_PAUSE: Duration = Duration::from_millis(25);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct FeedSerialRecord {
    channels: BTreeMap<String, u64>,
}

/// [commit_feed_serial] for a feed that carries a serial; for one that carries none, refuses once `channel` has a
/// floor (checked under the same lock) and accepts it, recording nothing, while it has none.
pub fn admit_feed_serial(
    versions: &Path,
    channel: &str,
    serial: Option<u64>,
) -> Result<(), String> {
    if let Some(serial) = serial {
        return commit_feed_serial(versions, channel, serial);
    }
    if !valid_channel(channel) {
        return Err("feed serial channel is not a release channel name".into());
    }
    ensure_real_dir(versions)?;
    let _lock = lock_serial(&versions.join(FEED_SERIAL_LOCK))?;
    let record_path = versions.join(FEED_SERIAL_FILE);
    refuse_non_regular(&record_path, true)?;
    match read_record(&record_path)?.channels.get(channel).copied() {
        Some(floor) if floor > 0 => Err(format!(
            "refusing a release feed without a serial: this install already accepted serial {floor} for {channel}"
        )),
        _ => Ok(()),
    }
}

/// The highest serial this install accepted for `channel`, read without recording anything.
pub fn feed_serial_floor(versions: &Path, channel: &str) -> Result<Option<u64>, String> {
    let record_path = versions.join(FEED_SERIAL_FILE);
    refuse_non_regular(&record_path, true)?;
    let floor = read_record(&record_path)?.channels.get(channel).copied();
    Ok(floor.filter(|floor| *floor > 0))
}

/// Records `serial` for `channel` when it is not below the stored floor.
///
/// Equal to the floor is idempotent (the same signed feed again). Greater advances the floor.
/// Lower refuses. The check and the write both happen while `.feed-serial.lock` is held, after a
/// fresh read, so a concurrent updater cannot publish a serial that was only compared to a stale
/// floor.
pub fn commit_feed_serial(versions: &Path, channel: &str, serial: u64) -> Result<(), String> {
    if !valid_channel(channel) {
        return Err("feed serial channel is not a release channel name".into());
    }
    if serial == 0 {
        return Err("feed serial must be a positive integer".into());
    }
    ensure_real_dir(versions)?;
    let lock_path = versions.join(FEED_SERIAL_LOCK);
    let _lock = lock_serial(&lock_path)?;
    let record_path = versions.join(FEED_SERIAL_FILE);
    refuse_non_regular(&record_path, true)?;
    let mut record = read_record(&record_path)?;
    let floor = record.channels.get(channel).copied().unwrap_or(0);
    if serial < floor {
        return Err(format!(
            "refusing release feed serial {serial}: this install already accepted {floor} for {channel}"
        ));
    }
    if serial == floor {
        return Ok(());
    }
    record.channels.insert(channel.to_owned(), serial);
    let bytes = serde_json::to_vec(&record).map_err(|e| format!("feed serial: {e}"))?;
    write_private_no_symlink(&record_path, &bytes)
}

fn valid_channel(channel: &str) -> bool {
    let mut chars = channel.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if channel.len() > 64 || !first.is_ascii_alphanumeric() || !first.is_ascii_lowercase() {
        return false;
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-'))
}

fn ensure_real_dir(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("update versions directory: {e}"))?;
    if meta.file_type().is_symlink() || !meta.is_dir() || is_reparse(&meta) {
        return Err("update versions directory is not a real directory".into());
    }
    Ok(())
}

/// `missing_ok`: a floor file that does not exist yet is fine. A symlink or a directory is not.
fn refuse_non_regular(path: &Path, missing_ok: bool) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(e) if missing_ok && e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("feed serial record: {e}")),
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() || is_reparse(&meta) => {
            Err("feed serial record is not a regular file".into())
        }
        Ok(_) => Ok(()),
    }
}

fn is_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

fn lock_serial(path: &Path) -> Result<File, String> {
    if let Ok(meta) = fs::symlink_metadata(path)
        && (meta.file_type().is_symlink() || !meta.is_file() || is_reparse(&meta))
    {
        return Err("feed serial lock is not a regular file".into());
    }
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true).read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(path)
        .map_err(|e| format!("cannot open feed serial lock: {e}"))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot inspect feed serial lock: {e}"))?;
    if !meta.is_file() || is_reparse(&meta) {
        return Err("feed serial lock is not a regular file".into());
    }
    for attempt in 0..LOCK_ATTEMPTS {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(fs::TryLockError::WouldBlock) if attempt + 1 < LOCK_ATTEMPTS => {
                thread::sleep(LOCK_PAUSE);
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err("another update is recording the feed serial".into());
            }
            Err(fs::TryLockError::Error(e)) => {
                return Err(format!("cannot lock feed serial: {e}"));
            }
        }
    }
    Err("another update is recording the feed serial".into())
}

fn read_record(path: &Path) -> Result<FeedSerialRecord, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = match options.open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(FeedSerialRecord {
                channels: BTreeMap::new(),
            });
        }
        Err(e) => return Err(format!("cannot read feed serial: {e}")),
        Ok(file) => file,
    };
    let meta = file
        .metadata()
        .map_err(|e| format!("cannot inspect feed serial: {e}"))?;
    if !meta.is_file() || meta.len() > 65_536 {
        return Err("feed serial record is not a regular file".into());
    }
    if meta.len() == 0 {
        return Err("feed serial record is empty".into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read feed serial: {e}"))?;
    serde_json::from_slice(&bytes).map_err(|_| "feed serial record is not valid".into())
}

fn write_private_no_symlink(path: &Path, bytes: &[u8]) -> Result<(), String> {
    refuse_non_regular(path, true)?;
    goat2_host_kit::durable_fs::write_file_atomic_with_mode(path, bytes, 0o600)
        .map_err(|e| format!("cannot record feed serial: {e}"))?;
    // `rename` replaces a symlink planted between the check and the write. Refuse that result.
    refuse_non_regular(path, false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)
            .map_err(|e| format!("cannot inspect feed serial: {e}"))?
            .permissions()
            .mode()
            & 0o777;
        if mode != 0o600 {
            return Err("feed serial record is not private".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn versions() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn serial_advances_and_refuses_rollback() {
        let dir = versions();
        commit_feed_serial(dir.path(), "nightly", 100).unwrap();
        commit_feed_serial(dir.path(), "nightly", 100).unwrap();
        let err = commit_feed_serial(dir.path(), "nightly", 99).unwrap_err();
        assert!(err.contains("refusing release feed serial 99"), "{err}");
        commit_feed_serial(dir.path(), "nightly", 150).unwrap();
        commit_feed_serial(dir.path(), "stable", 10).unwrap();
        let err = commit_feed_serial(dir.path(), "stable", 9).unwrap_err();
        assert!(err.contains("stable"), "{err}");
        commit_feed_serial(dir.path(), "nightly", 150).unwrap();
    }

    #[test]
    fn a_feed_without_a_serial_passes_only_until_its_channel_has_a_floor() {
        let dir = versions();
        admit_feed_serial(dir.path(), "nightly", None).unwrap();
        assert!(
            !dir.path().join(FEED_SERIAL_FILE).exists(),
            "nothing recorded without a serial"
        );
        admit_feed_serial(dir.path(), "nightly", Some(40)).unwrap();
        let err = admit_feed_serial(dir.path(), "nightly", None).unwrap_err();
        assert!(
            err.contains("without a serial") && err.contains("40"),
            "{err}"
        );
        admit_feed_serial(dir.path(), "stable", None).unwrap();
        assert!(admit_feed_serial(dir.path(), "nightly", Some(39)).is_err());
    }

    #[test]
    fn zero_serial_and_bad_channel_are_refused() {
        let dir = versions();
        assert!(commit_feed_serial(dir.path(), "nightly", 0).is_err());
        assert!(commit_feed_serial(dir.path(), "Nightly", 1).is_err());
        assert!(commit_feed_serial(dir.path(), "", 1).is_err());
        assert!(commit_feed_serial(dir.path(), "../x", 1).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_floor_or_lock_is_refused_without_being_followed() {
        use std::os::unix::fs::symlink;
        let dir = versions();
        let target = dir.path().join("secret");
        fs::write(&target, "untouched").unwrap();
        symlink(&target, dir.path().join(FEED_SERIAL_FILE)).unwrap();
        let err = commit_feed_serial(dir.path(), "nightly", 5).unwrap_err();
        assert!(err.contains("regular file"), "{err}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "untouched");

        let dir = versions();
        symlink(&target, dir.path().join(FEED_SERIAL_LOCK)).unwrap();
        let err = commit_feed_serial(dir.path(), "nightly", 5).unwrap_err();
        assert!(err.contains("lock"), "{err}");
    }

    #[test]
    fn an_empty_floor_file_fails_closed() {
        let dir = versions();
        fs::write(dir.path().join(FEED_SERIAL_FILE), "").unwrap();
        let err = commit_feed_serial(dir.path(), "nightly", 5).unwrap_err();
        assert!(err.contains("empty"), "{err}");
    }
}
