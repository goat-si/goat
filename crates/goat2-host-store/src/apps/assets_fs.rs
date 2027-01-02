//! Low-level held-folder, symlink-safe, and platform-specific filesystem operations for
//! `AppAssetStore`.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io;
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use goat2_host_kit::anchored::{EntryKind, HeldFolder};
use goat2_host_kit::durable_fs::sync_parent_dir;
use goat2_host_kit::primitives::is_sha256_lower_hex;

use super::AppAssetError;

/// Dedicated snapshot staging directory under `<root>/.snapshots/`, isolated from per-app cleanup.
pub(super) const SNAPSHOTS_DIR: &str = ".snapshots";
const MAX_APP_ID_LEN: usize = 64;

pub(super) struct HeldTempGuard<'a> {
    dir: &'a HeldFolder,
    name: Option<String>,
}

impl<'a> HeldTempGuard<'a> {
    pub(super) fn new(dir: &'a HeldFolder, name: String) -> Self {
        Self {
            dir,
            name: Some(name),
        }
    }

    pub(super) fn disarm(&mut self) {
        self.name = None;
    }
}

impl Drop for HeldTempGuard<'_> {
    fn drop(&mut self) {
        if let Some(name) = self.name.take() {
            let _ = self.dir.remove(OsStr::new(&name));
        }
    }
}

pub(super) struct UsageScan {
    pub(super) blob_count: u64,
    pub(super) total_bytes: u64,
    pub(super) max_blob_bytes: u64,
}

pub(super) fn scan_app_usage(sha_held: &HeldFolder) -> Result<UsageScan, AppAssetError> {
    let mut scan = UsageScan {
        blob_count: 0,
        total_bytes: 0,
        max_blob_bytes: 0,
    };
    visit_blobs(sha_held, |_sha, size| {
        scan.blob_count += 1;
        scan.total_bytes = scan.total_bytes.saturating_add(size);
        scan.max_blob_bytes = scan.max_blob_bytes.max(size);
    })?;
    Ok(scan)
}

pub(super) fn visit_blobs(
    sha_held: &HeldFolder,
    mut on_blob: impl FnMut(&str, u64),
) -> Result<(), AppAssetError> {
    for ab_os in sha_held.names()? {
        let Some(ab) = ab_os.to_str() else {
            continue;
        };
        let Some(ab_held) = open_child_dir(sha_held, ab)? else {
            continue;
        };
        for cd_os in ab_held.names()? {
            let Some(cd) = cd_os.to_str() else {
                continue;
            };
            let Some(cd_held) = open_child_dir(&ab_held, cd)? else {
                continue;
            };
            for name_os in cd_held.names()? {
                let Some(name) = name_os.to_str() else {
                    continue;
                };
                let Some(sha) = blob_sha_of_name(name) else {
                    continue;
                };
                let Some(entry) = cd_held.entry(OsStr::new(name))? else {
                    continue;
                };
                if entry.kind == EntryKind::Link {
                    return Err(AppAssetError::SymlinkRefused);
                }
                if entry.kind != EntryKind::File {
                    continue;
                }
                let size = cd_held
                    .open_file(OsStr::new(name))
                    .map_err(map_open_err)?
                    .metadata()?
                    .len();
                on_blob(sha, size);
            }
        }
    }
    Ok(())
}

pub(super) fn open_blob_under_app(
    app_held: &HeldFolder,
    sha256: &str,
) -> Result<File, AppAssetError> {
    let Some(sha_held) = open_child_dir(app_held, "sha256")? else {
        return Err(AppAssetError::NotFound);
    };
    let Some(ab_held) = open_child_dir(&sha_held, &sha256[0..2])? else {
        return Err(AppAssetError::NotFound);
    };
    let Some(cd_held) = open_child_dir(&ab_held, &sha256[2..4])? else {
        return Err(AppAssetError::NotFound);
    };
    let blob_name = format!("{sha256}.blob");
    match cd_held.entry(OsStr::new(&blob_name))? {
        None => return Err(AppAssetError::NotFound),
        Some(entry) if entry.kind == EntryKind::Link => return Err(AppAssetError::SymlinkRefused),
        Some(entry) if entry.kind != EntryKind::File => {
            return Err(AppAssetError::Invalid("asset path is not a regular file"));
        }
        Some(_) => {}
    }
    let file = cd_held
        .open_file(OsStr::new(&blob_name))
        .map_err(map_open_err)?;
    if !file.metadata()?.is_file() {
        return Err(AppAssetError::Invalid("asset path is not a regular file"));
    }
    Ok(file)
}

#[cfg(unix)]
pub(super) fn create_private_snapshot(
    _root: &Path,
    snaps_held: &HeldFolder,
) -> Result<File, AppAssetError> {
    let snap_name = format!(".snap-{}.tmp", uuid::Uuid::new_v4().simple());
    let file = snaps_held
        .create_new(OsStr::new(&snap_name), true)
        .map_err(map_open_err)?;
    snaps_held.remove(OsStr::new(&snap_name))?;
    Ok(file)
}

#[cfg(windows)]
pub(super) fn create_private_snapshot(
    root: &Path,
    _snaps_held: &HeldFolder,
) -> Result<File, AppAssetError> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_DELETE_ON_CLOSE, FILE_FLAG_OPEN_REPARSE_POINT,
    };

    let snap_name = format!(".snap-{}.tmp", uuid::Uuid::new_v4().simple());
    let path = root.join(SNAPSHOTS_DIR).join(snap_name);
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    Ok(file)
}

#[cfg(unix)]
#[allow(clippy::too_many_arguments)] // -- keeps Unix/Windows publish signatures identical
pub(super) fn publish_held_temp(
    root: &Path,
    app_dir_name: &str,
    tmp_held: &HeldFolder,
    cd_held: &HeldFolder,
    tmp_name: &str,
    ab: &str,
    cd: &str,
    blob_name: &str,
    expected_bytes: u64,
    min_dest_free_bytes: u64,
) -> Result<(), AppAssetError> {
    let app_path = root.join(app_dir_name);
    let tmp_path = app_path.join("tmp");
    let cd_path = app_path.join("sha256").join(ab).join(cd);
    match try_renameat_verified(&tmp_path, tmp_held, tmp_name, &cd_path, cd_held, blob_name) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => stage_and_rename_in_dir(
            &cd_path,
            tmp_held,
            tmp_name,
            cd_held,
            blob_name,
            expected_bytes,
            min_dest_free_bytes,
        ),
        Err(err) => Err(map_open_err(err)),
    }
}

/// Opens `dir_path` with `O_DIRECTORY | O_NOFOLLOW` and proves its `(dev, ino)` matches `held`
/// before issuing `renameat`, so a concurrent directory swap can never redirect the rename.
#[cfg(unix)]
fn try_renameat_verified(
    tmp_path: &Path,
    tmp_held: &HeldFolder,
    tmp_name: &str,
    cd_path: &Path,
    cd_held: &HeldFolder,
    blob_name: &str,
) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;

    let tmp_dir = open_verified_dir_file(tmp_path, tmp_held)?;
    let cd_dir = open_verified_dir_file(cd_path, cd_held)?;
    let from_c =
        CString::new(tmp_name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let to_c = CString::new(blob_name).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: both fds are open verified directory descriptors and both names are NUL-terminated.
    let rc = unsafe {
        libc::renameat(
            tmp_dir.as_raw_fd(),
            from_c.as_ptr(),
            cd_dir.as_raw_fd(),
            to_c.as_ptr(),
        )
    };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(unix)]
fn open_verified_dir_file(path: &Path, expected: &HeldFolder) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;

    use goat2_host_kit::anchored::PlaceId;

    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // SAFETY: `c_path` is NUL-terminated; O_DIRECTORY | O_NOFOLLOW refuses symlinks.
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd >= 0` is a freshly opened descriptor owned by `file`.
    let file = unsafe { File::from_raw_fd(fd) };
    if PlaceId::of_file(&file)? != expected.id()? {
        return Err(io::Error::from(io::ErrorKind::NotADirectory));
    }
    Ok(file)
}

/// Cross-mount (`EXDEV`) publish fallback: checks destination volume headroom, stages a bounded
/// copy into a sibling temp inside `cd_held`, sets read-only permissions, flushes durably,
/// rechecks destination headroom, atomically renames over `blob_name`, then unlinks `tmp_name`.
#[cfg(unix)]
pub(super) fn stage_and_rename_in_dir(
    cd_path: &Path,
    tmp_held: &HeldFolder,
    tmp_name: &str,
    cd_held: &HeldFolder,
    blob_name: &str,
    expected_bytes: u64,
    min_dest_free_bytes: u64,
) -> Result<(), AppAssetError> {
    use std::os::unix::fs::PermissionsExt as _;

    let check_dest_space = |extra: u64| -> Result<(), AppAssetError> {
        if min_dest_free_bytes == 0 {
            return Ok(());
        }
        let required = min_dest_free_bytes.saturating_add(extra);
        match crate::artifacts::disk::available_bytes(cd_path) {
            Some(free) if free >= required => Ok(()),
            _ => Err(AppAssetError::DiskSpaceLow),
        }
    };
    check_dest_space(expected_bytes)?;

    let stage_name = format!(".stage-{}.tmp", uuid::Uuid::new_v4().simple());
    let mut src = tmp_held
        .open_file(OsStr::new(tmp_name))
        .map_err(map_open_err)?;
    let mut staged = cd_held
        .create_new(OsStr::new(&stage_name), true)
        .map_err(map_open_err)?;
    let mut stage_guard = HeldTempGuard::new(cd_held, stage_name.clone());

    let mut buf = [0u8; 64 * 1024];
    let mut copied: u64 = 0;
    loop {
        let n = match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(AppAssetError::Io(e)),
        };
        let next = copied.saturating_add(n as u64);
        if next > expected_bytes {
            return Err(AppAssetError::Invalid(
                "staged temp file grew beyond expected size",
            ));
        }
        staged.write_all(&buf[..n])?;
        copied = next;
    }
    if copied != expected_bytes {
        return Err(AppAssetError::Invalid(
            "staged temp file did not match expected size",
        ));
    }
    staged.set_permissions(fs::Permissions::from_mode(0o400))?;
    goat2_host_kit::durable_fs::sync_file_durable(&staged)?;
    drop(staged);
    drop(src);

    check_dest_space(0)?;
    cd_held
        .rename_over(OsStr::new(&stage_name), OsStr::new(blob_name))
        .map_err(map_open_err)?;
    stage_guard.disarm();
    let _ = tmp_held.remove(OsStr::new(tmp_name));
    Ok(())
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)] // -- keeps Unix/Windows publish signatures identical
pub(super) fn publish_held_temp(
    root: &Path,
    app_dir_name: &str,
    _tmp_held: &HeldFolder,
    _cd_held: &HeldFolder,
    tmp_name: &str,
    ab: &str,
    cd: &str,
    blob_name: &str,
    _expected_bytes: u64,
    _min_dest_free_bytes: u64,
) -> Result<(), AppAssetError> {
    // Caller holds pinned non-FILE_SHARE_DELETE handles on tmp and cd across the rename.
    let app_path = root.join(app_dir_name);
    let tmp_path = app_path.join("tmp").join(tmp_name);
    let final_path = app_path.join("sha256").join(ab).join(cd).join(blob_name);
    goat2_host_kit::durable_fs::rename_durable(&tmp_path, &final_path)?;
    Ok(())
}

pub(super) fn clear_held_tree(dir_held: &HeldFolder, dir_path: &Path) -> Result<(), AppAssetError> {
    for name_os in dir_held.names()? {
        let Some(entry) = dir_held.entry(&name_os)? else {
            continue;
        };
        match entry.kind {
            EntryKind::Link => return Err(AppAssetError::SymlinkRefused),
            EntryKind::Folder => {
                let child = dir_held.child(&name_os).map_err(map_open_err)?;
                let child_path = dir_path.join(&name_os);
                clear_held_tree(&child, &child_path)?;
                drop(child);
                remove_empty_child_os(dir_held, dir_path, &name_os)?;
            }
            EntryKind::File | EntryKind::Other => match dir_held.remove(&name_os) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(AppAssetError::Io(e)),
            },
        }
    }
    Ok(())
}

pub(super) fn remove_empty_child(
    parent_held: &HeldFolder,
    parent_path: &Path,
    name: &str,
) -> Result<(), AppAssetError> {
    remove_empty_child_os(parent_held, parent_path, OsStr::new(name))
}

#[cfg(unix)]
fn remove_empty_child_os(
    parent_held: &HeldFolder,
    _parent_path: &Path,
    name: &OsStr,
) -> Result<(), AppAssetError> {
    match parent_held.remove_empty(name) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(map_open_err(e)),
    }
}

#[cfg(windows)]
fn remove_empty_child_os(
    parent_held: &HeldFolder,
    parent_path: &Path,
    name: &OsStr,
) -> Result<(), AppAssetError> {
    match parent_held.entry(name)? {
        None => return Ok(()),
        Some(entry) if entry.kind == EntryKind::Link => return Err(AppAssetError::SymlinkRefused),
        Some(entry) if entry.kind != EntryKind::Folder => {
            return Err(AppAssetError::Invalid(
                "expected directory in app asset store",
            ));
        }
        Some(_) => {}
    }
    match fs::remove_dir(parent_path.join(name)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AppAssetError::Io(e)),
    }
}

pub(super) fn sweep_app_tmp_dir(app_held: &HeldFolder) -> Result<usize, AppAssetError> {
    let Some(tmp_held) = open_child_dir(app_held, "tmp")? else {
        return Ok(0);
    };
    let mut removed = 0usize;
    for name_os in tmp_held.names()? {
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if !name.ends_with(".tmp") || name.starts_with(".snap-") {
            continue;
        }
        if let Some(entry) = tmp_held.entry(OsStr::new(name))? {
            if entry.kind == EntryKind::Link {
                return Err(AppAssetError::SymlinkRefused);
            }
            if entry.kind == EntryKind::File {
                match tmp_held.remove(OsStr::new(name)) {
                    Ok(()) => removed += 1,
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(AppAssetError::Io(e)),
                }
            }
        }
    }
    Ok(removed)
}

pub(super) fn ensure_held_child_dir(
    parent: &HeldFolder,
    name: &str,
) -> Result<HeldFolder, AppAssetError> {
    if let Some(existing) = open_child_dir(parent, name)? {
        return Ok(existing);
    }
    match parent.make_child(OsStr::new(name)) {
        Ok(()) => {
            parent.sync()?;
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(map_open_err(e)),
    }
    open_child_dir(parent, name)?.ok_or(AppAssetError::NotFound)
}

pub(super) fn validate_app_id(app_id: &str) -> Result<String, AppAssetError> {
    let valid = !app_id.is_empty()
        && app_id.len() <= MAX_APP_ID_LEN
        && app_id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'));
    if !valid {
        return Err(AppAssetError::Invalid(
            "app_id must be 1..=64 ASCII lowercase letters, digits, '-' or '_'",
        ));
    }
    // Prefix avoids bare Windows reserved device names like `con` or `nul`.
    Ok(format!("app-{app_id}"))
}

pub(super) fn validate_sha256(sha256: &str) -> Result<(), AppAssetError> {
    if !is_sha256_lower_hex(sha256) {
        return Err(AppAssetError::Invalid(
            "sha256 must be 64 lowercase hexadecimal characters",
        ));
    }
    Ok(())
}

pub(super) fn blob_sha_of_name(name: &str) -> Option<&str> {
    name.strip_suffix(".blob")
        .filter(|sha| is_sha256_lower_hex(sha))
}

pub(super) fn open_child_dir(
    parent: &HeldFolder,
    name: &str,
) -> Result<Option<HeldFolder>, AppAssetError> {
    match parent.entry(OsStr::new(name))? {
        None => Ok(None),
        Some(entry) if entry.kind == EntryKind::Link => Err(AppAssetError::SymlinkRefused),
        Some(entry) if entry.kind != EntryKind::Folder => Err(AppAssetError::Invalid(
            "expected directory in app asset store",
        )),
        Some(_) => parent
            .child(OsStr::new(name))
            .map(Some)
            .map_err(map_open_err),
    }
}

pub(super) fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        (meta.file_attributes() & 0x0400) != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub(super) fn check_no_symlink(path: &Path) -> Result<(), AppAssetError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_symlink_or_reparse(&meta) => Err(AppAssetError::SymlinkRefused),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AppAssetError::Io(e)),
    }
}

pub(super) fn ensure_real_dir(path: &Path) -> Result<(), AppAssetError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if is_symlink_or_reparse(&meta) => return Err(AppAssetError::SymlinkRefused),
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(AppAssetError::Invalid(
                "app asset store path is not a directory",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(AppAssetError::Io(e)),
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    match builder.create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let meta = fs::symlink_metadata(path)?;
            if is_symlink_or_reparse(&meta) {
                return Err(AppAssetError::SymlinkRefused);
            }
            if !meta.is_dir() {
                return Err(AppAssetError::Invalid(
                    "app asset store path is not a directory",
                ));
            }
            return Ok(());
        }
        Err(e) => return Err(AppAssetError::Io(e)),
    }
    if let Some(parent) = path.parent() {
        sync_parent_dir(parent)?;
    }
    Ok(())
}

pub(super) fn resolve_root_ancestors(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => fs::canonicalize(parent)
            .map(|canon| canon.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

pub(super) fn existing_ancestor(path: &Path) -> PathBuf {
    let mut cur = path;
    while !cur.exists() {
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent;
    }
    cur.to_path_buf()
}

pub(super) fn map_open_err(err: io::Error) -> AppAssetError {
    if err.kind() == io::ErrorKind::NotFound {
        return AppAssetError::NotFound;
    }
    #[cfg(unix)]
    if err.raw_os_error() == Some(libc::ELOOP) {
        return AppAssetError::SymlinkRefused;
    }
    if err.kind() == io::ErrorKind::NotADirectory {
        return AppAssetError::SymlinkRefused;
    }
    AppAssetError::Io(err)
}
