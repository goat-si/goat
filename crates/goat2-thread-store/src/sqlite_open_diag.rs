//! Non-mutating storage diagnostic probe for SQLite `CANTOPEN` and `IOERR` open failures.
//!
//! Runs lazily only after SQLite fails to open a database file, collecting read-only `statfs`
//! free-space / mount-flag metadata and `W_OK` access checks to attach structured remediation
//! context without modifying disk state.

use std::fmt;
use std::path::{Path, PathBuf};

use rusqlite::ErrorCode;
use serde::Serialize;

/// Threshold below which free space is reported as effectively exhausted for SQLite WAL/journal
/// creation (64 KiB = 16 default 4 KiB pages).
const LOW_FREE_SPACE_BYTES: u64 = 64 * 1024;

/// Machine-readable remediation classification for SQLite open storage failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SqliteOpenRemediationCode {
    DiskFull,
    ReadOnlyFilesystem,
    PermissionDenied,
    ParentDirectoryMissing,
    IoOrLockFailure,
}

impl fmt::Display for SqliteOpenRemediationCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self {
            Self::DiskFull => "disk_full",
            Self::ReadOnlyFilesystem => "read_only_filesystem",
            Self::PermissionDenied => "permission_denied",
            Self::ParentDirectoryMissing => "parent_directory_missing",
            Self::IoOrLockFailure => "io_or_lock_failure",
        };
        f.write_str(label)
    }
}

/// Structured non-mutating diagnostic snapshot captured after a SQLite `CANTOPEN`/`IOERR` open
/// failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SqliteOpenDiagnostic {
    pub db_path: PathBuf,
    pub probe_path: PathBuf,
    pub sqlite_code: String,
    pub sqlite_extended_code: i32,
    pub db_exists: bool,
    pub parent_exists: bool,
    pub available_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub read_only_mount: Option<bool>,
    pub filesystem_type: Option<String>,
    pub parent_writable: Option<bool>,
    pub parent_access_errno: Option<i32>,
    pub db_writable: Option<bool>,
    pub db_access_errno: Option<i32>,
    pub remediation_code: SqliteOpenRemediationCode,
    pub remediation: String,
}

impl fmt::Display for SqliteOpenDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "code={} ext={} remediation_code={} available_bytes={:?} read_only_mount={:?} parent_writable={:?} db_writable={:?}: {}",
            self.sqlite_code,
            self.sqlite_extended_code,
            self.remediation_code,
            self.available_bytes,
            self.read_only_mount,
            self.parent_writable,
            self.db_writable,
            self.remediation
        )
    }
}

/// True when `err` is a SQLite `CANTOPEN` or `IOERR` storage open failure that warrants a
/// non-mutating `statfs` + `W_OK` diagnostic probe.
pub fn is_open_storage_error(err: &rusqlite::Error) -> bool {
    matches!(
        err.sqlite_error_code(),
        Some(ErrorCode::CannotOpen | ErrorCode::SystemIoFailure)
    )
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct StatfsInfo {
    available_bytes: Option<u64>,
    total_bytes: Option<u64>,
    read_only_mount: Option<bool>,
    filesystem_type: Option<String>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct AccessInfo {
    writable: Option<bool>,
    errno: Option<i32>,
}

/// Runs a non-mutating `statfs` + `W_OK` diagnostic probe for a failed SQLite open on `db_path`.
pub fn probe_sqlite_open_failure(db_path: &Path, err: &rusqlite::Error) -> SqliteOpenDiagnostic {
    let (sqlite_code, sqlite_extended_code) = match err {
        rusqlite::Error::SqliteFailure(ffi_err, _) => (
            match ffi_err.code {
                ErrorCode::CannotOpen => "SQLITE_CANTOPEN".to_owned(),
                ErrorCode::SystemIoFailure => "SQLITE_IOERR".to_owned(),
                other => format!("{other:?}"),
            },
            ffi_err.extended_code,
        ),
        _ => ("SQLITE_ERROR".to_owned(), 0),
    };
    let parent = db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let parent_exists = std::fs::symlink_metadata(parent).is_ok_and(|m| m.is_dir());
    let db_exists = std::fs::symlink_metadata(db_path).is_ok();
    let probe_path = nearest_existing_ancestor(parent);
    let statfs = probe_statfs(&probe_path);
    let parent_access = probe_w_ok(if parent_exists { parent } else { &probe_path });
    let db_access = if db_exists {
        probe_w_ok(db_path)
    } else {
        AccessInfo::default()
    };

    build_diagnostic(
        db_path.to_path_buf(),
        probe_path,
        sqlite_code,
        sqlite_extended_code,
        db_exists,
        parent_exists,
        statfs,
        parent_access,
        db_access,
    )
}

#[allow(clippy::too_many_arguments)] // -- internal pure builder keeping probe I/O separated from classification
fn build_diagnostic(
    db_path: PathBuf,
    probe_path: PathBuf,
    sqlite_code: String,
    sqlite_extended_code: i32,
    db_exists: bool,
    parent_exists: bool,
    statfs: StatfsInfo,
    parent_access: AccessInfo,
    db_access: AccessInfo,
) -> SqliteOpenDiagnostic {
    let (remediation_code, remediation) =
        classify_remediation(parent_exists, &statfs, parent_access, db_access);
    SqliteOpenDiagnostic {
        db_path,
        probe_path,
        sqlite_code,
        sqlite_extended_code,
        db_exists,
        parent_exists,
        available_bytes: statfs.available_bytes,
        total_bytes: statfs.total_bytes,
        read_only_mount: statfs.read_only_mount,
        filesystem_type: statfs.filesystem_type,
        parent_writable: parent_access.writable,
        parent_access_errno: parent_access.errno,
        db_writable: db_access.writable,
        db_access_errno: db_access.errno,
        remediation_code,
        remediation,
    }
}

fn is_erofs(errno: Option<i32>) -> bool {
    #[cfg(unix)]
    {
        errno == Some(libc::EROFS)
    }
    #[cfg(not(unix))]
    {
        let _ = errno;
        false
    }
}

fn classify_remediation(
    parent_exists: bool,
    statfs: &StatfsInfo,
    parent_access: AccessInfo,
    db_access: AccessInfo,
) -> (SqliteOpenRemediationCode, String) {
    if statfs.read_only_mount == Some(true)
        || is_erofs(parent_access.errno)
        || is_erofs(db_access.errno)
    {
        return (
            SqliteOpenRemediationCode::ReadOnlyFilesystem,
            "The volume containing the SQLite database is mounted read-only; remount read-write or move the data directory to a writable local volume.".to_owned(),
        );
    }
    if statfs
        .available_bytes
        .is_some_and(|avail| avail < LOW_FREE_SPACE_BYTES)
    {
        return (
            SqliteOpenRemediationCode::DiskFull,
            "Free disk space on the SQLite volume is exhausted; free space on the volume before retrying.".to_owned(),
        );
    }
    if !parent_exists {
        return (
            SqliteOpenRemediationCode::ParentDirectoryMissing,
            "The parent directory for the SQLite database does not exist or is not accessible; verify the data directory path and mount.".to_owned(),
        );
    }
    if parent_access.writable == Some(false) || db_access.writable == Some(false) {
        return (
            SqliteOpenRemediationCode::PermissionDenied,
            "Write permission (W_OK) is denied on the SQLite database or its parent directory; fix file/directory ownership and permissions.".to_owned(),
        );
    }
    (
        SqliteOpenRemediationCode::IoOrLockFailure,
        "Storage I/O or SQLite file locking failed despite free space and write permission; check disk health, FUSE/NFS mount stability, and concurrent locks.".to_owned(),
    )
}

fn nearest_existing_ancestor(path: &Path) -> PathBuf {
    for ancestor in path.ancestors() {
        if !ancestor.as_os_str().is_empty() && std::fs::symlink_metadata(ancestor).is_ok() {
            return ancestor.to_path_buf();
        }
    }
    PathBuf::from(".")
}

#[cfg(unix)]
fn path_to_cstring(path: &Path) -> Option<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).ok()
}

#[cfg(unix)]
fn probe_w_ok(path: &Path) -> AccessInfo {
    let Some(c_path) = path_to_cstring(path) else {
        return AccessInfo::default();
    };
    // SAFETY: `c_path` is a valid NUL-terminated path string and `access(W_OK)` is non-mutating.
    let rc = unsafe { libc::access(c_path.as_ptr(), libc::W_OK) };
    if rc == 0 {
        AccessInfo {
            writable: Some(true),
            errno: None,
        }
    } else {
        AccessInfo {
            writable: Some(false),
            errno: std::io::Error::last_os_error().raw_os_error(),
        }
    }
}

#[cfg(not(unix))]
fn probe_w_ok(path: &Path) -> AccessInfo {
    match std::fs::metadata(path) {
        Ok(meta) => AccessInfo {
            writable: Some(!meta.permissions().readonly()),
            errno: None,
        },
        Err(err) => AccessInfo {
            writable: Some(false),
            errno: err.raw_os_error(),
        },
    }
}

#[cfg(target_os = "macos")]
fn probe_statfs(path: &Path) -> StatfsInfo {
    let Some(c_path) = path_to_cstring(path) else {
        return StatfsInfo::default();
    };
    // SAFETY: `libc::statfs` is plain old data; zero-initialization is valid.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is NUL-terminated and `st` is writable storage for `statfs`.
    if unsafe { libc::statfs(c_path.as_ptr(), &mut st) } != 0 {
        return StatfsInfo::default();
    }
    let block_size = u64::from(st.f_bsize);
    let available_bytes = st.f_bavail.saturating_mul(block_size);
    let total_bytes = st.f_blocks.saturating_mul(block_size);
    let read_only_mount = Some((st.f_flags & libc::MNT_RDONLY as u32) != 0);
    // SAFETY: `f_fstypename` is a NUL-terminated C string populated by the kernel.
    let filesystem_type = unsafe { std::ffi::CStr::from_ptr(st.f_fstypename.as_ptr()) }
        .to_str()
        .ok()
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    StatfsInfo {
        available_bytes: Some(available_bytes),
        total_bytes: Some(total_bytes),
        read_only_mount,
        filesystem_type,
    }
}

#[cfg(target_os = "linux")]
fn probe_statfs(path: &Path) -> StatfsInfo {
    let Some(c_path) = path_to_cstring(path) else {
        return StatfsInfo::default();
    };
    // SAFETY: `libc::statvfs` is plain old data; zero-initialization is valid.
    let mut vfs: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is NUL-terminated and `vfs` is writable storage for `statvfs`.
    let (available_bytes, total_bytes, read_only_mount) =
        if unsafe { libc::statvfs(c_path.as_ptr(), &mut vfs) } == 0 {
            let frsize = if vfs.f_frsize > 0 {
                u64::try_from(vfs.f_frsize).ok()
            } else {
                u64::try_from(vfs.f_bsize).ok()
            };
            let avail = frsize.and_then(|f| {
                u64::try_from(vfs.f_bavail)
                    .ok()
                    .map(|a| a.saturating_mul(f))
            });
            let total = frsize.and_then(|f| {
                u64::try_from(vfs.f_blocks)
                    .ok()
                    .map(|t| t.saturating_mul(f))
            });
            let ro = (vfs.f_flag & libc::ST_RDONLY) != 0;
            (avail, total, Some(ro))
        } else {
            (None, None, None)
        };
    // SAFETY: `libc::statfs` is plain old data; zero-initialization is valid.
    let mut st: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is NUL-terminated and `st` is writable storage for `statfs`.
    let filesystem_type = if unsafe { libc::statfs(c_path.as_ptr(), &mut st) } == 0 {
        // discipline-allow: suppression-reason Linux statfs f_type width varies across architectures
        #[allow(clippy::unnecessary_cast)]
        Some(linux_fs_name(st.f_type as i64))
    } else {
        None
    };
    StatfsInfo {
        available_bytes,
        total_bytes,
        read_only_mount,
        filesystem_type,
    }
}

#[cfg(target_os = "linux")]
fn linux_fs_name(magic: i64) -> String {
    match magic {
        0xEF53 => "ext4".to_owned(),
        0x0102_1994 => "tmpfs".to_owned(),
        0x6969 => "nfs".to_owned(),
        0x6573_5546 => "fuse".to_owned(),
        0x9123_683E => "btrfs".to_owned(),
        0x5846_5342 => "xfs".to_owned(),
        0x794C_7630 => "overlayfs".to_owned(),
        0xFE53_4D42 | 0xFF53_4D42 => "smb".to_owned(),
        other => format!("0x{other:x}"),
    }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn probe_statfs(path: &Path) -> StatfsInfo {
    let Some(c_path) = path_to_cstring(path) else {
        return StatfsInfo::default();
    };
    // SAFETY: `libc::statvfs` is plain old data; zero-initialization is valid.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c_path` is NUL-terminated and `st` is writable storage for `statvfs`.
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut st) } != 0 {
        return StatfsInfo::default();
    }
    let frsize = if st.f_frsize > 0 {
        st.f_frsize as u64
    } else {
        st.f_bsize as u64
    };
    StatfsInfo {
        available_bytes: Some((st.f_bavail as u64).saturating_mul(frsize)),
        total_bytes: Some((st.f_blocks as u64).saturating_mul(frsize)),
        read_only_mount: Some((st.f_flag & libc::ST_RDONLY) != 0),
        filesystem_type: None,
    }
}

#[cfg(windows)]
fn probe_statfs(path: &Path) -> StatfsInfo {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut avail = 0u64;
    let mut total = 0u64;
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated UTF-16 and the three out-pointers are valid u64 storage.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok == 0 {
        return StatfsInfo::default();
    }
    StatfsInfo {
        available_bytes: Some(avail),
        total_bytes: Some(total),
        read_only_mount: None,
        filesystem_type: None,
    }
}

#[cfg(not(any(unix, windows)))]
fn probe_statfs(_path: &Path) -> StatfsInfo {
    StatfsInfo::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_disk_full_read_only_permission_missing_parent_and_io_fallback() {
        let ro = build_diagnostic(
            PathBuf::from("/mnt/ro/cards.sqlite"),
            PathBuf::from("/mnt/ro"),
            "SQLITE_CANTOPEN".into(),
            14,
            false,
            true,
            StatfsInfo {
                available_bytes: Some(1024 * 1024),
                total_bytes: Some(10 * 1024 * 1024),
                read_only_mount: Some(true),
                filesystem_type: Some("apfs".into()),
            },
            AccessInfo {
                writable: Some(false),
                errno: None,
            },
            AccessInfo::default(),
        );
        assert_eq!(
            ro.remediation_code,
            SqliteOpenRemediationCode::ReadOnlyFilesystem
        );

        let full = build_diagnostic(
            PathBuf::from("/data/cards.sqlite"),
            PathBuf::from("/data"),
            "SQLITE_IOERR".into(),
            10,
            true,
            true,
            StatfsInfo {
                available_bytes: Some(0),
                total_bytes: Some(1024 * 1024),
                read_only_mount: Some(false),
                filesystem_type: Some("ext4".into()),
            },
            AccessInfo {
                writable: Some(true),
                errno: None,
            },
            AccessInfo {
                writable: Some(true),
                errno: None,
            },
        );
        assert_eq!(full.remediation_code, SqliteOpenRemediationCode::DiskFull);

        let missing_parent = build_diagnostic(
            PathBuf::from("/no/such/dir/cards.sqlite"),
            PathBuf::from("/"),
            "SQLITE_CANTOPEN".into(),
            14,
            false,
            false,
            StatfsInfo {
                available_bytes: Some(1024 * 1024 * 1024),
                total_bytes: Some(2 * 1024 * 1024 * 1024),
                read_only_mount: Some(false),
                filesystem_type: Some("ext4".into()),
            },
            AccessInfo {
                writable: Some(true),
                errno: None,
            },
            AccessInfo::default(),
        );
        assert_eq!(
            missing_parent.remediation_code,
            SqliteOpenRemediationCode::ParentDirectoryMissing
        );

        let denied = build_diagnostic(
            PathBuf::from("/locked/cards.sqlite"),
            PathBuf::from("/locked"),
            "SQLITE_CANTOPEN".into(),
            14,
            false,
            true,
            StatfsInfo {
                available_bytes: Some(1024 * 1024 * 1024),
                total_bytes: Some(2 * 1024 * 1024 * 1024),
                read_only_mount: Some(false),
                filesystem_type: Some("ext4".into()),
            },
            AccessInfo {
                writable: Some(false),
                errno: None,
            },
            AccessInfo::default(),
        );
        assert_eq!(
            denied.remediation_code,
            SqliteOpenRemediationCode::PermissionDenied
        );

        let io = build_diagnostic(
            PathBuf::from("/ok/cards.sqlite"),
            PathBuf::from("/ok"),
            "SQLITE_IOERR".into(),
            10,
            true,
            true,
            StatfsInfo {
                available_bytes: Some(1024 * 1024 * 1024),
                total_bytes: Some(2 * 1024 * 1024 * 1024),
                read_only_mount: Some(false),
                filesystem_type: Some("nfs".into()),
            },
            AccessInfo {
                writable: Some(true),
                errno: None,
            },
            AccessInfo {
                writable: Some(true),
                errno: None,
            },
        );
        assert_eq!(
            io.remediation_code,
            SqliteOpenRemediationCode::IoOrLockFailure
        );
    }

    #[test]
    fn real_missing_parent_open_emits_statfs_and_w_ok_without_mutating_disk() {
        let dir = tempfile::tempdir().unwrap();
        let missing_dir = dir.path().join("does-not-exist");
        let db_path = missing_dir.join("cards.sqlite");
        let err = rusqlite::Connection::open(&db_path).unwrap_err();
        assert!(is_open_storage_error(&err), "unexpected error: {err:?}");
        let diag = probe_sqlite_open_failure(&db_path, &err);
        assert!(
            !missing_dir.exists(),
            "probe must not create missing parent"
        );
        assert!(!db_path.exists(), "probe must not create database file");
        assert_eq!(diag.sqlite_code, "SQLITE_CANTOPEN");
        assert!(!diag.parent_exists);
        assert!(!diag.db_exists);
        assert!(diag.available_bytes.is_some());
        assert!(diag.total_bytes.is_some());
        assert_eq!(diag.parent_writable, Some(true));
        assert_eq!(
            diag.remediation_code,
            SqliteOpenRemediationCode::ParentDirectoryMissing
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_only_parent_directory_open_emits_permission_denied_w_ok_diagnostic() {
        use std::os::unix::fs::PermissionsExt;
        // Skip permission assertion only when running as root (uid 0 bypasses W_OK mode checks).
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();

        let db_path = locked.join("cards.sqlite");
        let err = match crate::index::Index::open(&db_path, false) {
            Ok(_) => panic!("opening cards.sqlite inside 0555 directory must fail"),
            Err(err) => err,
        };
        // Restore permissions before asserting so tempdir cleanup always succeeds.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        let diag = err
            .sqlite_open_diagnostic()
            .expect("CANTOPEN must attach SqliteOpenDiagnostic");
        assert_eq!(diag.sqlite_code, "SQLITE_CANTOPEN");
        assert!(diag.parent_exists);
        assert_eq!(diag.parent_writable, Some(false));
        assert!(diag.available_bytes.is_some());
        assert_eq!(
            diag.remediation_code,
            SqliteOpenRemediationCode::PermissionDenied
        );
        let serialized = serde_json::to_value(diag).unwrap();
        assert_eq!(serialized["remediationCode"], "permission_denied");
    }
}
