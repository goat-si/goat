//! Which journal a store may use where its file lives.
//!
//! A write-ahead log needs shared memory between everyone who opens the database. A folder a virtual machine or a
//! container shares with its host does not give that, and a log there can corrupt the file. A store in such a folder
//! uses a rollback journal and full syncs.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use goat2_thread_store::sqlite_space::exit_wal_for_rollback;
use rusqlite::{Connection, OpenFlags};

pub mod shared_fs;

/// Companion SQLite files created alongside a database file.
const SQLITE_SIDECAR_SUFFIXES: [&str; 3] = ["-wal", "-shm", "-journal"];

/// Failure opening or hardening a private SQLite database and its companion sidecars.
#[derive(Debug, thiserror::Error)]
pub enum PrivateSqliteError {
    /// Path is empty, lacks a file name, or points to a symlink, junction, directory, FIFO, or device.
    #[error("invalid private sqlite path: {0}")]
    InvalidPath(String),
    /// Filesystem or ACL/permission hardening error.
    #[error("private sqlite I/O error: {0}")]
    Io(#[from] io::Error),
    /// SQLite open error.
    #[error("private sqlite open error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

/// Builds the path of a SQLite companion file (for example `"-wal"`, `"-shm"`, `"-journal"`).
pub fn sqlite_sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// A missing main file can mean the process stopped partway through quarantine.
/// Check before even pre-creating a private database file, and refuse unsafe sidecars.
pub fn quarantine_orphan_sidecars(db: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(db) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            quarantine_sqlite(db, false)?;
            Ok(())
        }
        Err(err) => Err(err),
        Ok(meta) if !is_plain_regular_file(&meta) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("refusing non-regular file {}", db.display()),
        )),
        Ok(_) => {
            for suffix in SQLITE_SIDECAR_SUFFIXES {
                let sidecar = sqlite_sidecar_path(db, suffix);
                match std::fs::symlink_metadata(&sidecar) {
                    Ok(meta) if !is_plain_regular_file(&meta) => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            format!("refusing non-regular file {}", sidecar.display()),
                        ));
                    }
                    Ok(_) => {}
                    Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                    Err(err) => return Err(err),
                }
            }
            Ok(())
        }
    }
}

pub fn quarantine_corrupt_sqlite(db: &Path) -> io::Result<PathBuf> {
    quarantine_sqlite(db, true)
}

fn quarantine_sqlite(db: &Path, corrupt: bool) -> io::Result<PathBuf> {
    let kind = if corrupt { "corrupt" } else { "orphan" };
    let dest = sqlite_sidecar_path(db, &format!(".{kind}-{}", uuid::Uuid::new_v4().simple()));
    let mut moves = Vec::new();
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let from = sqlite_sidecar_path(db, suffix);
        let to = sqlite_sidecar_path(&dest, suffix);
        match std::fs::symlink_metadata(&to) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
            Ok(_) => return Err(io::ErrorKind::AlreadyExists.into()),
        }
        match std::fs::symlink_metadata(&from) {
            Ok(meta) if !is_plain_regular_file(&meta) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("refusing non-regular file {}", from.display()),
                ));
            }
            Ok(_) if suffix.is_empty() && !corrupt => {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            Ok(_) => moves.push((from, to)),
            Err(err)
                if err.kind() == io::ErrorKind::NotFound && (!suffix.is_empty() || !corrupt) => {}
            Err(err) => return Err(err),
        }
    }
    if !moves.is_empty() {
        for (from, to) in moves {
            crate::durable_fs::rename_durable(&from, &to)?;
        }
        if let Some(parent) = db.parent().filter(|p| !p.as_os_str().is_empty()) {
            crate::durable_fs::sync_parent_dir(parent)?;
        }
    }
    Ok(dest)
}

/// Opens or creates a private SQLite database at `path` with strict symlink/device refusal and
/// owner-only permissions on the database file and its `-wal`/`-shm`/`-journal` sidecars.
///
/// - Parent-only canonicalization: resolves symlinks/junctions in the parent directory once (for
///   macOS `/var -> /private/var` compatibility under `SQLITE_OPEN_NOFOLLOW`) while refusing
///   symlinks, junctions, directories, FIFOs, and device files at the database or sidecar paths.
/// - Creates missing parent directories privately (`0o700` on Unix; protected owner-only DACL via
///   [`crate::owner_acl::Pinned::create`] on Windows).
/// - Pre-creates a missing database file with `0o600` + `O_CREAT | O_EXCL | O_NOFOLLOW` on Unix or
///   protected owner-only DACL via [`crate::owner_acl::Pinned::create`] on Windows before SQLite
///   writes any pages, then opens with `SQLITE_OPEN_READ_WRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_NOFOLLOW`.
/// - Returns the opened [`Connection`] and the parent-canonicalized database [`PathBuf`] for
///   subsequent [`harden_sqlite_sidecars`] calls.
pub fn open_private_sqlite_nofollow(
    path: &Path,
) -> Result<(Connection, PathBuf), PrivateSqliteError> {
    if path.as_os_str().is_empty() {
        return Err(PrivateSqliteError::InvalidPath(
            "database path is empty".to_owned(),
        ));
    }
    let name = path.file_name().filter(|n| !n.is_empty()).ok_or_else(|| {
        PrivateSqliteError::InvalidPath(format!(
            "database path has no file name: {}",
            path.display()
        ))
    })?;

    ensure_regular_file_or_missing(path)?;
    for suffix in SQLITE_SIDECAR_SUFFIXES {
        ensure_regular_file_or_missing(&sqlite_sidecar_path(path, suffix))?;
    }

    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        create_private_dir_if_missing(parent)?;
    }

    // SQLITE_OPEN_NOFOLLOW refuses a symlink anywhere in the path, and macOS system paths such as
    // /var -> /private/var are symlinks: canonicalize the parent directory once while keeping the
    // database and sidecar paths strictly non-symlink regular files.
    let db_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => std::fs::canonicalize(parent)?.join(name),
        _ => path.to_path_buf(),
    };

    ensure_regular_file_or_missing(&db_path)?;
    for suffix in SQLITE_SIDECAR_SUFFIXES {
        ensure_regular_file_or_missing(&sqlite_sidecar_path(&db_path, suffix))?;
    }

    #[cfg(windows)]
    let pin = precreate_and_harden_db(&db_path)?;
    #[cfg(not(windows))]
    precreate_and_harden_db(&db_path)?;

    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn = Connection::open_with_flags(&db_path, flags)?;
    #[cfg(windows)]
    drop(pin);
    harden_sqlite_sidecars(&db_path)?;
    Ok((conn, db_path))
}

/// Hardens permissions on `db_path` and any existing `-wal`, `-shm`, or `-journal` companion
/// files without following symlinks, opening FIFOs/devices, or dropping POSIX `fcntl` database
/// locks (Linux `O_PATH` + `/proc/self/fd` `chmod`, macOS `fchmodat(..., AT_SYMLINK_NOFOLLOW)`,
/// Windows [`crate::owner_acl::Pinned`]).
pub fn harden_sqlite_sidecars(db_path: &Path) -> Result<(), PrivateSqliteError> {
    restrict_sqlite_file(db_path)?;
    for suffix in SQLITE_SIDECAR_SUFFIXES {
        restrict_sqlite_file(&sqlite_sidecar_path(db_path, suffix))?;
    }
    Ok(())
}

fn ensure_regular_file_or_missing(path: &Path) -> Result<(), PrivateSqliteError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if is_plain_regular_file(&meta) => Ok(()),
        Ok(_) => Err(PrivateSqliteError::InvalidPath(format!(
            "database path must be a regular file (symlinks and special files are refused): {}",
            path.display()
        ))),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(PrivateSqliteError::Io(err)),
    }
}

fn is_plain_regular_file(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        meta.file_type().is_file() && (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_file()
    }
}

#[cfg(unix)]
fn create_private_dir_if_missing(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(windows)]
fn create_private_dir_if_missing(dir: &Path) -> io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
        create_private_dir_if_missing(parent)?;
    }
    match crate::owner_acl::Pinned::create(dir, crate::owner_acl::Kind::Dir) {
        Ok(_) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(err),
    }
}

#[cfg(not(any(unix, windows)))]
fn create_private_dir_if_missing(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)
}

#[cfg(unix)]
fn precreate_and_harden_db(db_path: &Path) -> Result<(), PrivateSqliteError> {
    use std::os::unix::fs::OpenOptionsExt as _;
    if matches!(
        std::fs::symlink_metadata(db_path),
        Err(ref err) if err.kind() == io::ErrorKind::NotFound
    ) {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(db_path)
        {
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                ensure_regular_file_or_missing(db_path)?;
            }
            Err(err) => return Err(PrivateSqliteError::Io(err)),
        }
    }
    restrict_sqlite_file(db_path)
}

#[cfg(windows)]
fn precreate_and_harden_db(
    db_path: &Path,
) -> Result<Option<crate::owner_acl::Pinned>, PrivateSqliteError> {
    // Hold the pin across SQLite's open so the file cannot be swapped between creation/hardening
    // and `Connection::open_with_flags` (both use FILE_SHARE_READ | FILE_SHARE_WRITE).
    match crate::owner_acl::Pinned::create(db_path, crate::owner_acl::Kind::File) {
        Ok(pinned) => Ok(Some(pinned)),
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            restrict_sqlite_file(db_path)?;
            Ok(None)
        }
        Err(err) => Err(PrivateSqliteError::Io(err)),
    }
}

#[cfg(not(any(unix, windows)))]
fn precreate_and_harden_db(_db_path: &Path) -> Result<(), PrivateSqliteError> {
    Ok(())
}

/// Hardens a single SQLite file on Linux without opening an ordinary descriptor (closing any
/// normal fd on Unix releases all POSIX `fcntl` advisory locks held by this process on that
/// inode, including SQLite's own WAL/SHM locks). `O_PATH` descriptors do not participate in
/// POSIX record-lock release on `close()`.
#[cfg(target_os = "linux")]
fn restrict_sqlite_file(path: &Path) -> Result<(), PrivateSqliteError> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt as _;

    ensure_regular_file_or_missing(path)?;
    let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        PrivateSqliteError::InvalidPath(format!(
            "database path contains NUL byte: {}",
            path.display()
        ))
    })?;
    // SAFETY: `c_path` is NUL-terminated; O_PATH | O_NOFOLLOW | O_CLOEXEC never follows symlinks,
    // never blocks on FIFOs, and does not drop POSIX fcntl locks when closed.
    let raw_fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if raw_fd < 0 {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::NotFound {
            return Ok(());
        }
        if err.raw_os_error() == Some(libc::ELOOP) {
            return Err(PrivateSqliteError::InvalidPath(format!(
                "database path is a symlink: {}",
                path.display()
            )));
        }
        return Err(PrivateSqliteError::Io(err));
    }
    // SAFETY: `raw_fd >= 0` is a freshly opened descriptor owned here.
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    // SAFETY: zeroed `libc::stat` is valid and populated by `fstat`.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is a valid open descriptor and `st` is a valid out pointer.
    if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
        return Err(PrivateSqliteError::Io(io::Error::last_os_error()));
    }
    if (st.st_mode & libc::S_IFMT) != libc::S_IFREG {
        return Err(PrivateSqliteError::InvalidPath(format!(
            "database path must be a regular file: {}",
            path.display()
        )));
    }
    let proc_fd = CString::new(format!("/proc/self/fd/{}", fd.as_raw_fd())).map_err(|_| {
        PrivateSqliteError::InvalidPath("invalid /proc/self/fd descriptor path".to_owned())
    })?;
    // SAFETY: `proc_fd` is NUL-terminated; `chmod` on `/proc/self/fd/<O_PATH>` acts on the pinned
    // inode without opening or closing a normal fd, preserving all POSIX fcntl locks.
    if unsafe { libc::chmod(proc_fd.as_ptr(), 0o600) } == 0 {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    if err.kind() == io::ErrorKind::NotFound {
        // Minimal container without `/proc`: fall back to path `chmod` after re-checking `lstat`.
        ensure_regular_file_or_missing(path)?;
        // SAFETY: `c_path` is NUL-terminated.
        if unsafe { libc::chmod(c_path.as_ptr(), 0o600) } != 0 {
            let fallback_err = io::Error::last_os_error();
            if fallback_err.kind() != io::ErrorKind::NotFound {
                return Err(PrivateSqliteError::Io(fallback_err));
            }
        }
        return Ok(());
    }
    Err(PrivateSqliteError::Io(err))
}

/// Hardens a single SQLite file on macOS via `fchmodat(..., AT_SYMLINK_NOFOLLOW)`, which never
/// opens/closes a file descriptor (preserving all POSIX `fcntl` locks held by SQLite) and never
/// follows a symlink if one races in after `lstat`.
#[cfg(target_os = "macos")]
fn restrict_sqlite_file(path: &Path) -> Result<(), PrivateSqliteError> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;

    ensure_regular_file_or_missing(path)?;
    let c_path = CString::new(path.as_os_str().as_bytes()).map_err(|_| {
        PrivateSqliteError::InvalidPath(format!(
            "database path contains NUL byte: {}",
            path.display()
        ))
    })?;
    // SAFETY: `c_path` is NUL-terminated; `AT_SYMLINK_NOFOLLOW` never follows symlinks and
    // `fchmodat` does not open or close any descriptor, preserving SQLite's POSIX locks.
    if unsafe {
        libc::fchmodat(
            libc::AT_FDCWD,
            c_path.as_ptr(),
            0o600,
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } == 0
    {
        return Ok(());
    }
    let err = io::Error::last_os_error();
    if err.kind() == io::ErrorKind::NotFound {
        return Ok(());
    }
    Err(PrivateSqliteError::Io(err))
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn restrict_sqlite_file(path: &Path) -> Result<(), PrivateSqliteError> {
    use std::os::unix::fs::PermissionsExt as _;
    ensure_regular_file_or_missing(path)?;
    match std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(PrivateSqliteError::Io(err)),
    }
}

#[cfg(windows)]
fn restrict_sqlite_file(path: &Path) -> Result<(), PrivateSqliteError> {
    use crate::owner_acl::{Kind, Pinned, Verdict, WrongObject, is_transient_lock};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;

    const RETRY_DELAYS_MS: [u64; 4] = [10, 25, 50, 100];

    for attempt in 0..=RETRY_DELAYS_MS.len() {
        match Pinned::open(path, Kind::File) {
            Ok(pinned) => {
                if pinned.verdict()? != Verdict::Exact {
                    pinned.make_exact()?;
                }
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) if WrongObject::is(&err) => {
                return Err(PrivateSqliteError::InvalidPath(err.to_string()));
            }
            // Retry transient sharing/lock violations and ERROR_ACCESS_DENIED (which Windows
            // returns briefly while a companion -journal/-wal sidecar is delete-pending).
            Err(err)
                if (is_transient_lock(&err)
                    || err.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)) =>
            {
                if let Some(&delay_ms) = RETRY_DELAYS_MS.get(attempt) {
                    std::thread::sleep(Duration::from_millis(delay_ms));
                    continue;
                }
                return Err(PrivateSqliteError::Io(err));
            }
            Err(err) => return Err(PrivateSqliteError::Io(err)),
        }
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn restrict_sqlite_file(path: &Path) -> Result<(), PrivateSqliteError> {
    ensure_regular_file_or_missing(path)
}

/// Databases this process already took out of WAL. Held while one is converted, so another connection of the same file
/// waits for the result.
static CONVERTED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

/// The journal of one connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use = "Journal::apply sets it"]
pub enum Journal {
    Wal,
    Rollback,
}

impl Journal {
    /// Call after `busy_timeout` and before anything reads the file: the `auto_vacuum` setup may rewrite it, which must
    /// not go through an old write-ahead log on a shared folder. An error means the file could not leave WAL there.
    pub fn prepare(conn: &Connection, store: &'static str) -> rusqlite::Result<Self> {
        let Some(path) = conn.path().filter(|path| !path.is_empty()) else {
            return Ok(Self::Wal);
        };
        let path = Path::new(path);
        let Some(filesystem) = shared_filesystem(path) else {
            return Ok(Self::Wal);
        };
        let mut converted = CONVERTED.lock().unwrap_or_else(PoisonError::into_inner);
        if converted.contains(path) {
            rollback(conn)?;
        } else {
            leave_wal(conn)?;
            converted.insert(path.to_owned());
            tracing::warn!(
                store,
                filesystem,
                path = %path.display(),
                journal_mode = "delete",
                synchronous = "full",
                "this folder is shared with another machine: the store uses a rollback journal"
            );
        }
        Ok(Self::Rollback)
    }

    /// Call after the `auto_vacuum` setup, which must come before the first page. `wal_synchronous` is the store's own
    /// level with a write-ahead log. Answers the mode SQLite is in, for a store that insists on [Self::mode].
    pub fn apply(self, conn: &Connection, wal_synchronous: &str) -> rusqlite::Result<String> {
        let (mode, synchronous) = match self {
            Self::Wal => {
                let mode = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
                (mode, wal_synchronous)
            }
            Self::Rollback => (rollback(conn)?, "FULL"),
        };
        conn.pragma_update(None, "synchronous", synchronous)?;
        Ok(mode)
    }

    pub fn mode(self) -> &'static str {
        match self {
            Self::Wal => "wal",
            Self::Rollback => "delete",
        }
    }
}

/// Takes the file out of WAL if it is in it. Only then: the exit takes the whole file for itself, which writes the first
/// page of a new one (too early for `auto_vacuum`) and fails beside any other connection.
fn leave_wal(conn: &Connection) -> rusqlite::Result<()> {
    // The first read of a WAL file in this mode keeps the log's index in this process's own memory.
    conn.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    let left = conn
        .query_row("PRAGMA journal_mode", [], |row| row.get::<_, String>(0))
        .and_then(|mode| match mode.eq_ignore_ascii_case("wal") {
            true => exit_wal_for_rollback(conn).map(|_| ()),
            false => Ok(()),
        });
    // SQLite gives the lock back at the next read after the change.
    let restored = conn.pragma_update(None, "locking_mode", "NORMAL");
    let _ = conn.query_row("SELECT 1 FROM sqlite_master LIMIT 1", [], |_| Ok(()));
    left.and(restored)
}

fn rollback(conn: &Connection) -> rusqlite::Result<String> {
    let mode: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    if mode.eq_ignore_ascii_case("delete") {
        return Ok(mode);
    }
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
        Some(format!("journal_mode is {mode}, not delete")),
    ))
}

fn shared_filesystem(path: &Path) -> Option<&'static str> {
    #[cfg(any(test, feature = "test-support"))]
    if testing::is_shared(path) {
        return Some("virtiofs");
    }
    shared_fs::shared_filesystem(path)
}

/// Lets a test treat a local folder as shared.
#[cfg(any(test, feature = "test-support"))]
pub mod testing {
    use super::{BTreeSet, Mutex, Path, PathBuf, PoisonError};

    static SHARED: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

    /// Databases below `dir` are on a shared folder from now on.
    pub fn share(dir: &Path) {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.insert(dir.to_owned());
        shared.extend(dir.canonicalize());
    }

    pub(super) fn is_shared(path: &Path) -> bool {
        let shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.iter().any(|dir| path.starts_with(dir))
    }

    /// Opens a store on a shared `dir` and checks that its `file` has a rollback journal and no log.
    pub fn opens_in_rollback(dir: &Path, file: &str, open: impl FnOnce(&Path)) {
        share(dir);
        open(dir);
        let found = on_disk(&dir.join(file));
        assert_eq!(found, Ok(("delete".to_owned(), false)));
    }

    /// The `journal_mode` a new connection finds in the file, and whether a log is beside it.
    pub fn on_disk(db: &Path) -> rusqlite::Result<(String, bool)> {
        let conn = rusqlite::Connection::open(db)?;
        let mode = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
        let mut wal = db.as_os_str().to_owned();
        wal.push("-wal");
        Ok((mode, Path::new(&wal).exists()))
    }
}

/// Default `busy_timeout` (ms) restored after non-blocking `PRAGMA wal_checkpoint(TRUNCATE)`.
pub const DEFAULT_SQLITE_BUSY_TIMEOUT_MS: u64 = 5_000;

/// Options for [`maintain_sqlite_with`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SqliteMaintenanceConfig {
    /// Maximum freelist pages to reclaim via `PRAGMA incremental_vacuum(N)`.
    ///
    /// `0` skips incremental vacuuming (`PRAGMA incremental_vacuum(0)` in SQLite means
    /// unbounded vacuum of ALL freelist pages).
    pub vacuum_pages: u32,
    /// Force a non-blocking `PRAGMA wal_checkpoint(TRUNCATE)` even when `PASSIVE` did not
    /// observe uncheckpointed frames.
    pub truncate: bool,
}

impl Default for SqliteMaintenanceConfig {
    fn default() -> Self {
        Self {
            vacuum_pages: 256,
            truncate: false,
        }
    }
}

/// Best-effort SQLite hygiene: bounded `PRAGMA incremental_vacuum(N)` followed by a non-blocking
/// `PRAGMA wal_checkpoint(PASSIVE)` (and non-blocking `TRUNCATE` when idle or `truncate == true`).
///
/// Never fails callers and restores the connection's prior `busy_timeout` (or
/// [`DEFAULT_SQLITE_BUSY_TIMEOUT_MS`] if unreadable) after the zero-timeout `TRUNCATE` probe.
pub fn maintain_sqlite(conn: &Connection, vacuum_pages: u32, truncate: bool) {
    maintain_sqlite_with(
        conn,
        SqliteMaintenanceConfig {
            vacuum_pages,
            truncate,
        },
    );
}

/// Structured variant of [`maintain_sqlite`].
pub fn maintain_sqlite_with(conn: &Connection, config: SqliteMaintenanceConfig) {
    // PRAGMA incremental_vacuum(0) in SQLite performs an unbounded vacuum of ALL freelist
    // pages, so guard vacuum_pages > 0. It yields one row per freed page; step through all rows
    // so up to `config.vacuum_pages` pages are reclaimed rather than stopping after 1 page.
    if config.vacuum_pages > 0
        && let Ok(mut stmt) = conn.prepare(&format!(
            "PRAGMA incremental_vacuum({});",
            config.vacuum_pages
        ))
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(_)) = rows.next() {}
    }
    let passive: rusqlite::Result<(i64, i64, i64)> =
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        });
    let can_truncate = match passive {
        Ok((busy, log, checkpointed)) => {
            config.truncate || (busy == 0 && log > 0 && checkpointed == log)
        }
        Err(_) => false,
    };
    if can_truncate {
        let prev_timeout_ms = conn
            .pragma_query_value(None, "busy_timeout", |r| r.get::<_, i64>(0))
            .ok()
            .and_then(|ms| u64::try_from(ms).ok())
            .unwrap_or(DEFAULT_SQLITE_BUSY_TIMEOUT_MS);
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
        let _ = conn.busy_timeout(Duration::from_millis(prev_timeout_ms));
    }
}

#[cfg(test)]
#[path = "sqlite_journal_tests.rs"]
mod tests;
