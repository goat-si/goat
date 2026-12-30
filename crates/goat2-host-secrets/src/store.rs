//! Owner-only secret files.
//!
//! Port of GOAT v1 `apps/server/src/auth/ServerSecretStore.ts` @ 916b5ccc1b2: one file per name,
//! `<dir>/<name>.bin`, the directory 0700 and every file 0600 (:185-194, :266-272); `set` writes a
//! temporary file and renames it over the name (:254-290); `create` writes and syncs a temporary
//! file opened exclusively, then hard-links it to the name, so a reader never sees a partly written
//! value and a second create fails with `AlreadyExists` (:292-330); `remove` of a missing name is
//! fine (:384-402); a name with a path separator or NUL is refused (:219-223).
//!
//! On Windows `set` retries a refused rename like v1 `lockedRenameRetry` (:19-22, see
//! [replace_file]).
//!
//! Not carried: v1's directory watch and revision counter (:196-217) feed v1's settings cache,
//! which GOAT 2 does not have.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_engine_api::private_fs;
use rand::RngCore;
use zeroize::Zeroizing;

/// v1 `emptySecretRepair` (:224): one repair of an empty value at a time.
static EMPTY_SECRET_REPAIR: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// A store failure. The text never names the secret: callers log [StoreError::kind] alone, since
/// a request value's store name is derived from its ref.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("Refused a secret name: a secret name cannot contain a path separator.")]
    Name,
    #[error("Failed to read a secret.")]
    Read(#[source] io::Error),
    #[error("Failed to persist a secret.")]
    Persist(#[source] io::Error),
    #[error("Failed to remove a secret.")]
    Remove(#[source] io::Error),
    #[error("Failed to secure the secrets directory.")]
    Secure(#[source] io::Error),
    #[error(
        "Encrypted secret store is locked (keychain master key mismatch or sealed file tamper)."
    )]
    Locked(String),
}

impl StoreError {
    /// Whether another process kept the store's lock for the whole wait: nothing was read or written.
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Read(e) if e.kind() == io::ErrorKind::TimedOut)
    }

    /// v1 `isSecretAlreadyExistsError` (:157-158).
    pub fn is_already_exists(&self) -> bool {
        matches!(self, Self::Persist(e) if e.kind() == io::ErrorKind::AlreadyExists)
    }

    /// A fixed tag for logs (v1 logs `errorTag` only, `SecretRequests.ts:335-343`).
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Read(_) => "read",
            Self::Persist(_) => "persist",
            Self::Remove(_) => "remove",
            Self::Secure(_) => "secure",
            Self::Locked(_) => "locked",
        }
    }
}

/// v1 `ServerSecretStore` service shape (:160-175). Every call touches one small file.
pub trait SecretStore: Send + Sync {
    /// The directory the files live in; `None` for a store without files (tests).
    fn directory(&self) -> Option<&Path>;
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError>;
    /// Replaces the value. Contract: on an error the old value is still in place (an
    /// implementation never publishes the new value and then fails); callers rely on it to know
    /// what is stored after a failed write.
    fn set(&self, name: &str, value: &[u8]) -> Result<(), StoreError>;
    /// Fails with an `AlreadyExists` [StoreError::Persist] when the name is taken.
    fn create(&self, name: &str, value: &[u8]) -> Result<(), StoreError>;
    /// Stores a person's answer for at most `life`. Only a store that keeps its values in memory takes one.
    fn create_held(
        &self,
        _name: &str,
        _value: &[u8],
        _thread: &ThreadId,
        _life: Duration,
    ) -> Result<(), StoreError> {
        Err(StoreError::Persist(io::ErrorKind::Unsupported.into()))
    }
    fn remove(&self, name: &str) -> Result<(), StoreError>;
    /// Removes `name` and says whether it was there: a one-use value counts as used only by the
    /// caller whose removal took it. Must be atomic: of two concurrent callers, at most one sees
    /// `true`.
    fn remove_present(&self, name: &str) -> Result<bool, StoreError>;
    /// The lock every service using this store holds around its store calls (v1 `consumeLock`),
    /// so services sharing a store, with or without a directory, never hand one ref out twice.
    fn consume_lock(&self) -> Arc<Mutex<()>>;
    /// Removes temporary copies an interrupted or failed write left behind, older than
    /// [STALE_TEMPORARY_MS] at `now_ms`; returns how many. A store without files has none.
    fn remove_stale_temporaries(&self, _now_ms: i64) -> usize {
        0
    }
    /// Every stored name (without `.bin`), for the expiry sweep.
    fn names(&self) -> Result<Vec<String>, StoreError>;

    /// v1 `getOrCreateRandom` (:332-382): an empty stored value is replaced; a create that loses
    /// to a concurrent create reads the winner's bytes. Repair of an empty value is serialized and
    /// rechecked (v1 `emptySecretRepair`, :224, :334-343), so one caller never removes another's
    /// fresh replacement.
    fn get_or_create_random(&self, name: &str, bytes: usize) -> Result<Vec<u8>, StoreError> {
        if let Some(existing) = self.get(name)?.filter(|v| !v.is_empty()) {
            return Ok(existing);
        }
        let _repair = EMPTY_SECRET_REPAIR
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match self.get(name)? {
            Some(existing) if !existing.is_empty() => return Ok(existing),
            Some(_) => self.remove(name)?,
            None => {}
        }
        let mut generated = vec![0u8; bytes];
        rand::rng().fill_bytes(&mut generated);
        match self.create(name, &generated) {
            Ok(()) => Ok(generated),
            Err(error) if error.is_already_exists() => self.get(name)?.ok_or_else(|| {
                StoreError::Read(io::Error::other(
                    "secret vanished after concurrent creation",
                ))
            }),
            Err(error) => Err(error),
        }
    }
}

/// Runs `work` after `delay`. Without a runtime (tests, command line) it never runs, so reads check the time too.
pub(crate) fn later(delay: Duration, work: impl FnOnce() + Send + 'static) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        runtime.spawn(async move {
            tokio::time::sleep(delay + Duration::from_millis(50)).await;
            work();
        });
    }
}

struct LengthOnly(usize);

impl Write for LengthOnly {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0 += bytes.len();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// JSON in a buffer that is wiped. Measured first: a buffer that grows leaves copies behind.
pub(crate) fn to_wiped_json(
    value: &impl serde::Serialize,
) -> serde_json::Result<Zeroizing<Vec<u8>>> {
    let mut length = LengthOnly(0);
    serde_json::to_writer(&mut length, value)?;
    let mut out = Zeroizing::new(Vec::with_capacity(length.0));
    serde_json::to_writer(&mut *out, value)?;
    Ok(out)
}

/// The file-backed store under `<data_dir>/secrets`.
#[derive(Debug)]
pub struct FileSecretStore {
    dir: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl FileSecretStore {
    /// Creates the directory if needed and makes it owner-only (v1 :185-194). On Windows the
    /// values already in it (written before owner-only ACLs, R-FP-5) are made owner-only too;
    /// any of these steps failing fails the open.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let dir = dir.into();
        private_fs::create_private_dir_all(&dir).map_err(StoreError::Secure)?;
        private_fs::secure_existing_tree(&dir).map_err(StoreError::Secure)?;
        let lock = lock_for_dir(&dir);
        Ok(Self { dir, lock })
    }

    fn path(&self, name: &str) -> Result<PathBuf, StoreError> {
        if name.is_empty() || name.contains(['/', '\\', '\0']) {
            return Err(StoreError::Name);
        }
        Ok(self.dir.join(format!("{name}.bin")))
    }

    fn temp_path(path: &Path) -> PathBuf {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{}.tmp", uuid::Uuid::new_v4()));
        PathBuf::from(name)
    }
}

/// The file's bytes; `None` when it does not exist.
///
/// Windows answers ERROR_ACCESS_DENIED for a file another caller is deleting at this moment. That
/// ends as soon as the deletion does, so the read is tried again every 5 ms for about 0.2 seconds;
/// a denial that stays still reaches the caller.
#[cfg(not(unix))]
pub(crate) fn read_value(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    const DENIED_READ_RETRIES: u32 = 40;
    const DENIED_READ_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(5);
    let mut result = fs::read(path);
    for _ in 0..DENIED_READ_RETRIES {
        match &result {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {}
            _ => break,
        }
        std::thread::sleep(DENIED_READ_RETRY_DELAY);
        result = fs::read(path);
    }
    match result {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(StoreError::Read(e)),
    }
}

/// The file's bytes; `None` when it does not exist.
// The directory is trusted. Check the opened descriptor so the final component
// cannot redirect a read and opening a FIFO cannot wait for a writer.
#[cfg(unix)]
pub(crate) fn read_value(path: &Path) -> Result<Option<Vec<u8>>, StoreError> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(StoreError::Read(e)),
    };
    if !file.metadata().map_err(StoreError::Read)?.is_file() {
        return Err(StoreError::Read(io::Error::other(
            "expected a regular file",
        )));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(StoreError::Read)?;
    Ok(Some(bytes))
}

impl SecretStore for FileSecretStore {
    fn directory(&self) -> Option<&Path> {
        Some(&self.dir)
    }

    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        read_value(&self.path(name)?)
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        let path = self.path(name)?;
        let temp = Self::temp_path(&path);
        // The temp file is created 0600, so the rename is the last step: `set` either fails with
        // the old value in place or succeeds (no failure after the new value is published).
        // Before publishing, every other temporary name of this value goes, and must go: a link
        // `create` failed to unlink still holds the old envelope, which may carry a value this
        // write is replacing because it was used (final review 5).
        let result = write_exclusive(&temp, value, false)
            .and_then(|()| self.remove_temporaries_except(&path, Some(&temp)))
            .and_then(|()| replace_file(&temp, &path));
        result.map_err(|e| {
            let _ = fs::remove_file(&temp);
            StoreError::Persist(e)
        })
    }

    fn create(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        let path = self.path(name)?;
        let temp = Self::temp_path(&path);
        let result = write_exclusive(&temp, value, true).and_then(|()| fs::hard_link(&temp, &path));
        let _ = fs::remove_file(&temp);
        result.map_err(StoreError::Persist)
    }

    fn remove(&self, name: &str) -> Result<(), StoreError> {
        let path = self.path(name)?;
        // A temporary copy that cannot be removed fails the removal before the value goes, so a
        // value is never reported removed (or handed out) while a copy remains (stage 1 P2s).
        self.remove_temporaries_except(&path, None)
            .map_err(StoreError::Remove)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StoreError::Remove(e)),
        }
    }

    fn remove_present(&self, name: &str) -> Result<bool, StoreError> {
        let path = self.path(name)?;
        // A temporary name a crash or a failed unlink left behind (a hard link to the same
        // value, from `create`) goes with it (final review 4).
        // A temporary copy that cannot be removed fails the removal before the value goes, so a
        // value is never reported removed (or handed out) while a copy remains (stage 1 P2s).
        self.remove_temporaries_except(&path, None)
            .map_err(StoreError::Remove)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(StoreError::Remove(e)),
        }
    }

    fn consume_lock(&self) -> Arc<Mutex<()>> {
        self.lock.clone()
    }

    fn remove_stale_temporaries(&self, now_ms: i64) -> usize {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return 0;
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            // `<name>.bin.<uuid>.tmp` and its like from atomic writes.
            let ours = [
                ".bin.",
                ".sealed.",
                ".vault.",
                ".wrapped.",
                "vault-state.json.",
            ]
            .iter()
            .any(|part| name.contains(part));
            if !(name.ends_with(".tmp") && ours) {
                continue;
            }
            if is_stale(&entry, now_ms) && fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    fn names(&self) -> Result<Vec<String>, StoreError> {
        let mut names = Vec::new();
        for entry in fs::read_dir(&self.dir).map_err(StoreError::Read)? {
            let entry = entry.map_err(StoreError::Read)?;
            if let Some(name) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".bin"))
            {
                names.push(name.to_owned());
            }
        }
        Ok(names)
    }
}

/// Opens `path` exclusively and owner-only (v1 `flag: "wx", mode: 0o600`; on Windows the
/// owner-only DACL, [private_fs::create_private_file]), never following or replacing an existing
/// path, writes `value`, and syncs it when `sync` is set.
pub fn write_exclusive(path: &Path, value: &[u8], sync: bool) -> io::Result<()> {
    let mut file = private_fs::create_private_file(path)?;
    file.write_all(value)?;
    if sync {
        file.sync_all()?;
    }
    Ok(())
}

/// Replaces `path` durably: an owner-only temporary file, synced and read back, renamed into place, then the rename
/// synced (the folder on Unix, the renamed file on Windows). An error can come after the rename, so a caller that must
/// know what is there writes the old value back.
pub(crate) fn write_verified(path: &Path, value: &[u8]) -> io::Result<()> {
    let temp = FileSecretStore::temp_path(path);
    let written = write_exclusive(&temp, value, true).and_then(|()| {
        if fs::read(&temp)? != value {
            return Err(io::Error::other("the written file reads back differently"));
        }
        replace_file(&temp, path)
    });
    if let Err(err) = written {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    sync_rename(path)
}

#[cfg(not(windows))]
fn sync_rename(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(dir) => fs::File::open(dir)?.sync_all(),
        None => Ok(()),
    }
}

/// Windows cannot open a folder as a file. Flushing the renamed file also flushes the journal that holds its rename.
#[cfg(windows)]
fn sync_rename(path: &Path) -> io::Result<()> {
    retry_while_locked(|| fs::OpenOptions::new().write(true).open(path))?.sync_all()
}

/// Make `path` owner-only for a POSIX `mode` (callers outside this crate still pass one).
/// Unix: the mode. Windows, where a mode secures nothing (R-FP-5): an owner-only mode (no group or
/// other bits) sets the owner-only ACL ([private_fs::restrict_dir] / [private_fs::restrict_file]);
/// any other mode is refused, never silently ignored.
pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode))
    }
    #[cfg(not(unix))]
    {
        if mode & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "only owner-only modes map to an ACL here",
            ));
        }
        if fs::symlink_metadata(path)?.is_dir() {
            private_fs::restrict_dir(path)
        } else {
            private_fs::restrict_file(path)
        }
    }
}

/// v1 `lockedRenameRetry` (`ServerSecretStore.ts` :19-22) and `isWindowsRenameLock`
/// (`atomicWrite.ts`): Windows refuses to replace a file while another handle holds it open
/// without delete sharing (a virus scanner or the search indexer reading a value just written,
/// a reader in another process), with ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION or
/// ERROR_LOCK_VIOLATION. Every 100 ms, up to 20 retries (about two seconds), so a denial that
/// never clears still reaches the caller. Each failed attempt leaves the old value in place.
/// Public for the host's other replace-by-rename writers (docs/design/windows-landmine-audit.md
/// atomic-rename-loses-to-scanner).
#[cfg(windows)]
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    retry_while_locked(|| fs::rename(from, to))
}

#[cfg(windows)]
fn retry_while_locked<T>(mut call: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    const LOCKED_RENAME_RETRIES: u32 = 20;
    const LOCKED_RENAME_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(100);
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    let is_lock = |e: &io::Error| {
        matches!(
            e.raw_os_error(),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
        )
    };
    let mut result = call();
    for _ in 0..LOCKED_RENAME_RETRIES {
        match &result {
            Err(e) if is_lock(e) => {}
            _ => break,
        }
        std::thread::sleep(LOCKED_RENAME_RETRY_DELAY);
        result = call();
    }
    result
}

#[cfg(not(windows))]
pub fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)
}

impl FileSecretStore {
    /// Removes `<name>.bin.<uuid>.tmp` copies of `path` (see [Self::temp_path]) except `keep`,
    /// failing when one cannot be listed or removed. Called when a value is removed and before a
    /// `set` publishes, both under the consume lock that every in-place write of this store holds.
    fn remove_temporaries_except(&self, path: &Path, keep: Option<&Path>) -> io::Result<()> {
        let Some(prefix) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| format!("{n}."))
        else {
            return Ok(());
        };
        let mut failed = None;
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !(name.starts_with(&prefix) && name.ends_with(".tmp")) {
                continue;
            }
            let entry_path = entry.path();
            if keep.is_some_and(|keep| keep == entry_path) {
                continue;
            }
            match fs::remove_file(&entry_path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => failed = Some(e),
            }
        }
        failed.map_or(Ok(()), Err)
    }
}

/// A temporary copy older than this is from a write that ended (no write takes a minute): the
/// sweep removes it, so a crash or a failed unlink never leaves a secret behind for long.
pub const STALE_TEMPORARY_MS: i64 = 60 * 1000;

/// Whether `entry` was last modified more than [STALE_TEMPORARY_MS] before `now_ms`; an entry
/// whose time cannot be read counts as stale.
pub fn is_stale(entry: &fs::DirEntry, now_ms: i64) -> bool {
    let modified = entry
        .metadata()
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64);
    modified.is_none_or(|mtime| now_ms - mtime > STALE_TEMPORARY_MS)
}

/// One lock per store directory in this process (one GOAT server per machine and data dir,
/// docs/DECISIONS.md), shared by every [FileSecretStore] opened on it.
fn lock_for_dir(dir: &Path) -> Arc<Mutex<()>> {
    static LOCKS: std::sync::OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> =
        std::sync::OnceLock::new();
    let key = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    LOCKS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entry(key)
        .or_default()
        .clone()
}

#[cfg(test)]
mod sealed_temp_cleanup_tests {
    use super::*;

    /// What a crash between the write of a copy and its link or rename leaves is a second name of the value.
    #[test]
    fn a_value_goes_only_together_with_every_leftover_copy() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSecretStore::open(dir.path()).unwrap();
        let copy = dir.path().join("token.bin.0b1c.tmp");
        store.create("token", b"old").unwrap();
        std::fs::hard_link(dir.path().join("token.bin"), &copy).unwrap();
        store.set("token", b"new").unwrap();
        assert!(!copy.exists());

        // A folder stands in for a copy that cannot be deleted: nothing changes and nothing is reported gone.
        std::fs::create_dir(&copy).unwrap();
        assert!(store.set("token", b"newer").is_err());
        assert!(store.remove("token").is_err() && store.remove_present("token").is_err());
        assert_eq!(store.get("token").unwrap().unwrap(), b"new");
        std::fs::remove_dir(&copy).unwrap();

        std::fs::hard_link(dir.path().join("token.bin"), &copy).unwrap();
        assert!(store.remove_present("token").unwrap());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn remove_stale_temporaries_sweeps_sealed_and_bin_temps_only() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSecretStore::open(dir.path().to_path_buf()).unwrap();
        let sealed_tmp = dir.path().join("mcp-oauth.sealed.deadbeef.tmp");
        let bin_tmp = dir.path().join("secret.bin.deadbeef.tmp");
        let keep_sealed = dir.path().join("mcp-oauth.sealed");
        fs::write(&sealed_tmp, b"partial").unwrap();
        fs::write(&bin_tmp, b"partial").unwrap();
        fs::write(&keep_sealed, b"live").unwrap();

        // Far-future timestamp treats all created files as stale (> STALE_TEMPORARY_MS).
        let removed = store.remove_stale_temporaries(i64::MAX / 2);
        assert_eq!(removed, 2);
        assert!(!sealed_tmp.exists());
        assert!(!bin_tmp.exists());
        assert!(keep_sealed.exists());
    }
}

#[cfg(all(unix, test))]
mod read_tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn secret_reads_distinguish_missing_empty_and_regular_values() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSecretStore::open(dir.path()).unwrap();
        assert_eq!(store.get("item").unwrap(), None);
        store.create("item", &[]).unwrap();
        assert_eq!(store.get("item").unwrap(), Some(vec![]));
        store.set("item", &[0, 255]).unwrap();
        assert_eq!(store.get("item").unwrap(), Some(vec![0, 255]));
    }

    #[test]
    fn secret_reads_reject_links_including_dangling_and_never_repair_them() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSecretStore::open(dir.path().join("store")).unwrap();
        let target = dir.path().join("fixture");
        let link = store.path("item").unwrap();
        symlink(&target, &link).unwrap();
        for bytes in [None, Some(&b""[..]), Some(&b"fixture"[..])] {
            if let Some(bytes) = bytes {
                fs::write(&target, bytes).unwrap();
            }
            assert!(matches!(store.get("item"), Err(StoreError::Read(_))));
            assert!(matches!(
                store.get_or_create_random("item", 32),
                Err(StoreError::Read(_))
            ));
            assert!(link.is_symlink());
        }
    }

    #[test]
    fn secret_reads_reject_existing_symlink_and_non_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = FileSecretStore::open(dir.path()).unwrap();
        store.create("other", b"fixture").unwrap();
        symlink("other.bin", store.path("alias").unwrap()).unwrap();
        assert!(matches!(store.get("alias"), Err(StoreError::Read(_))));
        fs::create_dir(store.path("folder").unwrap()).unwrap();
        assert!(matches!(store.get("folder"), Err(StoreError::Read(_))));
        let path = store.path("pipe").unwrap();
        let fifo = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: the NUL-terminated name stays live through mkfifo.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert!(matches!(store.get("pipe"), Err(StoreError::Read(_))));
    }
}
