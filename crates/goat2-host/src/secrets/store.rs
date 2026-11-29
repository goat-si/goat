//! Owner-only secret files.
//!
//! Port of GOAT v1 `apps/server/src/auth/ServerSecretStore.ts` @ 916b5ccc1b2: one file per name,
//! `<dir>/<name>.bin`, the directory 0700 and every file 0600 (:185-194, :266-272); `set` writes a
//! temporary file and renames it over the name (:254-290); `create` writes and syncs a temporary
//! file opened exclusively, then hard-links it to the name, so a reader never sees a partly written
//! value and a second create fails with `AlreadyExists` (:292-330); `remove` of a missing name is
//! fine (:384-402); a name with a path separator or NUL is refused (:219-223).
//!
//! Not carried: v1's directory watch and revision counter (:196-217) feed v1's settings cache,
//! which GOAT 2 does not have; v1's Windows rename retry (:19-22) waits for Windows work.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rand::RngCore;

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
}

impl StoreError {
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
        }
    }
}

/// v1 `ServerSecretStore` service shape (:160-175). Every call touches one small file.
pub trait SecretStore: Send + Sync {
    /// The directory the files live in; `None` for a store without files (tests).
    fn directory(&self) -> Option<&Path>;
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError>;
    fn set(&self, name: &str, value: &[u8]) -> Result<(), StoreError>;
    /// Fails with an `AlreadyExists` [StoreError::Persist] when the name is taken.
    fn create(&self, name: &str, value: &[u8]) -> Result<(), StoreError>;
    fn remove(&self, name: &str) -> Result<(), StoreError>;
    /// Removes `name` and says whether it was there: a one-use value counts as used only by the
    /// caller whose removal took it.
    fn remove_present(&self, name: &str) -> Result<bool, StoreError> {
        let present = self.get(name)?.is_some();
        self.remove(name)?;
        Ok(present)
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

/// The file-backed store under `<data_dir>/secrets`.
#[derive(Debug)]
pub struct FileSecretStore {
    dir: PathBuf,
}

impl FileSecretStore {
    /// Creates the directory if needed and makes it owner-only (v1 :185-194).
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let dir = dir.into();
        fs::create_dir_all(&dir).map_err(StoreError::Secure)?;
        set_mode(&dir, 0o700).map_err(StoreError::Secure)?;
        Ok(Self { dir })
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

impl SecretStore for FileSecretStore {
    fn directory(&self) -> Option<&Path> {
        Some(&self.dir)
    }

    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        match fs::read(self.path(name)?) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(StoreError::Read(e)),
        }
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<(), StoreError> {
        let path = self.path(name)?;
        let temp = Self::temp_path(&path);
        // The temp file is created 0600, so the rename is the last step: `set` either fails with
        // the old value in place or succeeds (no failure after the new value is published).
        let result = write_exclusive(&temp, value, false).and_then(|()| fs::rename(&temp, &path));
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
        match fs::remove_file(self.path(name)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(StoreError::Remove(e)),
        }
    }

    fn remove_present(&self, name: &str) -> Result<bool, StoreError> {
        match fs::remove_file(self.path(name)?) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(StoreError::Remove(e)),
        }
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

/// Opens `path` exclusively with mode 0600 (v1 `flag: "wx", mode: 0o600`), never following or
/// replacing an existing path, writes `value`, and syncs it when `sync` is set.
pub(crate) fn write_exclusive(path: &Path, value: &[u8], sync: bool) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(value)?;
    if sync {
        file.sync_all()?;
    }
    drop(file);
    set_mode(path, 0o600)
}

#[cfg(unix)]
pub(crate) fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
pub(crate) fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}
