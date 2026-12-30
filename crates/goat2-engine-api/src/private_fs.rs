//! Files and folders only this user can open, on every platform (R-FP-5,
//! `windows-posix-mode-does-not-secure-acl`).
//!
//! A POSIX mode secures nothing on Windows: `0600` / `0700` are Unix-only, and a file created
//! there inherits its folder's entries, so another local account could read a secret, token or
//! sign-in file. Every store of such a file goes through this module instead of setting a mode:
//!
//! - Unix: folders 0700, files 0600 (as before).
//! - Windows: [crate::owner_acl]'s exact descriptor (owner = this user, protected DACL, one entry
//!   allowing this user full control, OI|CI on a folder), set on an open handle that refuses a
//!   symlink or junction and read back before it counts.
//!
//! Every failure is an error: a caller never writes a secret into a file or folder it could not
//! make private (fail closed).

use std::fs::File;
use std::io;
use std::path::Path;

/// Make the existing folder `dir` this user's alone (Unix 0700; Windows the exact owner-only
/// descriptor, read back). A symlink or junction at `dir` is refused on Windows.
pub fn restrict_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(windows)]
    {
        make_exact(dir, crate::owner_acl::Kind::Dir)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(unsupported(dir))
    }
}

/// Make the existing file `path` this user's alone (Unix 0600; Windows the exact owner-only
/// descriptor, read back). A symlink at `path` is refused on Windows.
pub fn restrict_file(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
    }
    #[cfg(windows)]
    {
        make_exact(path, crate::owner_acl::Kind::File)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(unsupported(path))
    }
}

/// Why [hold_private_dir] refused, with the code a caller reports. It names no account.
#[derive(Debug)]
pub struct ForeignControl;

impl ForeignControl {
    pub const CODE: &'static str = "windows_token_parent_foreign_control";

    /// True when err carries this refusal.
    pub fn is(err: &io::Error) -> bool {
        err.get_ref()
            .is_some_and(|inner| inner.is::<ForeignControl>())
    }
}

impl std::fmt::Display for ForeignControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: another Windows account can change this folder or the folder that holds it",
            Self::CODE
        )
    }
}

impl std::error::Error for ForeignControl {}

/// Keeps a private folder and the folder that holds it from being renamed or replaced while it
/// lives (Windows; empty elsewhere).
#[derive(Debug)]
pub struct DirHold {
    #[cfg(windows)]
    _pins: [crate::owner_acl::Pinned; 2],
}

/// Checks that no other account can change the existing folder dir or swap it through its parent,
/// and holds both.
///
/// Windows: a private dir is not enough, because whoever may delete children of its parent can put
/// another folder in its place. Either one that an account other than this user, SYSTEM and
/// Administrators may change is refused with [ForeignControl]. The parent may be reached through a
/// junction (a moved data folder) and is checked where it lives; dir itself may not be one.
///
/// Unix: nothing to do here. Callers check the mode and the folders above on their own.
pub fn hold_private_dir(dir: &Path) -> io::Result<DirHold> {
    #[cfg(windows)]
    {
        use crate::owner_acl::{Kind, Pinned};
        let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                ForeignControl,
            ));
        };
        let parent = std::fs::canonicalize(parent)?;
        let pins = [
            Pinned::open_readonly(&parent, Kind::Dir)?,
            Pinned::open_readonly(&parent.join(name), Kind::Dir)?,
        ];
        for pin in &pins {
            if pin.foreign_writer()?.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    ForeignControl,
                ));
            }
        }
        Ok(DirHold { _pins: pins })
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        Ok(DirHold {})
    }
}

/// Create every missing folder up to `dir`, then make `dir` this user's alone ([restrict_dir]).
/// Unix creates each missing folder 0700; Windows creates a missing `dir` with the owner-only
/// descriptor already in place, so it never holds anyone else's entries.
pub fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    #[cfg(windows)]
    {
        if let Some(parent) = dir.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        match crate::owner_acl::Pinned::create(dir, crate::owner_acl::Kind::Dir) {
            Ok(_) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    restrict_dir(dir)
}

/// Create a new file at `path` (an error when anything exists there, a symlink included) that is
/// this user's alone from its first byte, open for writing.
///
/// Windows: the file is created with the exact owner-only descriptor (verified), and the write
/// handle is opened while that pin is held (no rename or delete possible meanwhile) and checked to
/// be the same file, so the bytes can only land in the private file.
pub fn create_private_file(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        /// FILE_FLAG_OPEN_REPARSE_POINT: never follow a link put in its place.
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let pin = crate::owner_acl::Pinned::create(path, crate::owner_acl::Kind::File)?;
        let file = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(OPEN_REPARSE_POINT)
            .open(path)?;
        if !pin.same_file(&file)? {
            return Err(io::Error::other(format!(
                "{} changed while it was being opened",
                path.display()
            )));
        }
        Ok(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(unsupported(path))
    }
}

/// True when `path` (file or folder) is this user's alone: Unix, owned by this user with no group
/// or other bits; Windows, [crate::owner_acl::is_owner_only].
pub fn is_private(path: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path)?;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        Ok(!meta.file_type().is_symlink() && meta.uid() == me && meta.mode() & 0o077 == 0)
    }
    #[cfg(windows)]
    {
        crate::owner_acl::is_owner_only(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(unsupported(path))
    }
}

/// [is_private], and in the form this module gives the files it makes, which [open_private_append]
/// asks for. On Windows a file whose one entry is inherited is private too, but is not known to have
/// been so always: a log like that is rewritten into a new private file, not appended to.
pub fn is_private_as_made(path: &Path) -> io::Result<bool> {
    #[cfg(windows)]
    {
        use crate::owner_acl::{Kind, Pinned, Verdict};
        if !is_private(path)? {
            return Ok(false);
        }
        let kind = match std::fs::symlink_metadata(path)?.is_dir() {
            true => Kind::Dir,
            false => Kind::File,
        };
        Ok(Pinned::open_readonly(path, kind)?.verdict()? == Verdict::Exact)
    }
    #[cfg(not(windows))]
    {
        is_private(path)
    }
}

/// Open `path` for appending, creating it this user's alone when missing. An existing file must
/// already be this user's alone, or this is an error (fail closed): a file someone else could open
/// before may still be open in their hands, so a caller with an older, wider file rewrites it into a
/// new private one ([create_private_file] + rename) first.
///
/// Windows: the file is pinned (no rename or delete, links refused), checked or created with the
/// exact owner-only descriptor, and the append handle is opened while pinned and checked to be it.
pub fn open_private_append(path: &Path) -> io::Result<File> {
    open_private_existing_or_create(path, true)
}

/// Open `path` for writing (without truncating), creating it this user's alone when missing.
/// An existing file must already be this user's alone, and links are never followed.
/// Useful for private lock files (`File::lock` requires write access on Windows).
pub fn open_private_write(path: &Path) -> io::Result<File> {
    open_private_existing_or_create(path, false)
}

fn open_private_existing_or_create(path: &Path, append: bool) -> io::Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut options = std::fs::OpenOptions::new();
        options
            .append(append)
            .write(!append)
            .create(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let file = options.open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
            return Err(not_private(path));
        }
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }
    #[cfg(windows)]
    {
        use crate::owner_acl::{Kind, Pinned, Verdict};
        use std::os::windows::fs::OpenOptionsExt;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        let pin = match Pinned::create(path, Kind::File) {
            Ok(pin) => pin,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let pin = Pinned::open(path, Kind::File)?;
                if pin.verdict()? != Verdict::Exact {
                    return Err(not_private(path));
                }
                pin
            }
            Err(e) => return Err(e),
        };
        let mut options = std::fs::OpenOptions::new();
        options
            .append(append)
            .write(!append)
            .custom_flags(OPEN_REPARSE_POINT);
        let file = options.open(path)?;
        if !pin.same_file(&file)? {
            return Err(io::Error::other(format!(
                "{} changed while it was being opened",
                path.display()
            )));
        }
        Ok(file)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = append;
        Err(unsupported(path))
    }
}

fn open_no_follow(path: &Path, dir: bool) -> io::Result<File> {
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        let _ = dir;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT (| FILE_FLAG_BACKUP_SEMANTICS for directories).
        options.custom_flags(if dir { 0x0220_0000 } else { 0x0020_0000 });
    }
    #[cfg(not(any(unix, windows)))]
    let _ = dir;
    options.open(path)
}

/// True when `dir` is a real directory (never a symlink or Windows reparse point/junction),
/// opened without following links or blocking on FIFOs.
pub fn is_real_dir_no_follow(dir: &Path) -> bool {
    open_no_follow(dir, true).is_ok_and(|file| {
        file.metadata()
            .is_ok_and(|meta| meta.file_type().is_dir() && !is_link_or_reparse_point(&meta))
    })
}

/// Read a bounded regular file without following symlinks/reparse points or blocking on FIFOs.
/// Returns `Ok(None)` when absent (`NotFound` / `NotADirectory`), and `Err` for symlinks,
/// non-regular files, oversized files (`> max_bytes`), or I/O errors.
pub fn read_regular_file_no_follow(path: &Path, max_bytes: u64) -> io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let file = match open_no_follow(path, false) {
        Ok(file) => file,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.file_type().is_file() || is_link_or_reparse_point(&meta) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let too_big = || io::Error::new(io::ErrorKind::InvalidData, "file exceeds size limit");
    if meta.len() > max_bytes {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(too_big());
    }
    Ok(Some(bytes))
}

/// Atomically write `bytes` to `path` with owner-only permissions (0600 on Unix, exact owner-only
/// DACL on Windows) via a synced sibling temp file. Refuses links and non-regular destinations.
pub fn write_private_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    reject_non_regular_dest(path)?;
    let (parent, tmp) = write_private_temp(path, bytes)?;
    if let Err(err) = reject_non_regular_dest(path).and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    sync_parent_dir(&parent);
    Ok(())
}

/// Atomically create `path` with `bytes` and owner-only permissions only if absent (via synced
/// private temp file + `hard_link`). Returns `Ok(true)` if created, `Ok(false)` if it existed.
pub fn write_private_new(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let (parent, tmp) = write_private_temp(path, bytes)?;
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Ok(()) => {
            sync_parent_dir(&parent);
            Ok(true)
        }
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(err) => Err(err),
    }
}

fn reject_non_regular_dest(path: &Path) -> io::Result<()> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && (is_link_or_reparse_point(&meta) || !meta.is_file())
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "destination is a link or not a regular file",
        ));
    }
    Ok(())
}

fn write_private_temp(
    path: &Path,
    bytes: &[u8],
) -> io::Result<(std::path::PathBuf, std::path::PathBuf)> {
    use std::io::Write;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no file name"))?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf();
    for _ in 0..8 {
        let mut name = std::ffi::OsString::from(".");
        name.push(file_name);
        name.push(format!(
            ".{}.{}.tmp",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let tmp = parent.join(name);
        let mut file = match create_private_file(&tmp) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        };
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        if let Err(err) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(err);
        }
        return Ok((parent, tmp));
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique temp file",
    ))
}

fn sync_parent_dir(parent: &Path) {
    #[cfg(unix)]
    if let Ok(dir) = std::fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    #[cfg(not(unix))]
    let _ = parent;
}

/// Make the existing folder `dir` this user's alone ([restrict_dir]) and, on Windows, every file and
/// folder below it too. For stores written before R-FP-5, whose files inherited the folder's old,
/// wider entries (changing a folder's entries on its handle does not reach what it already holds).
/// A symlink or junction anywhere below is an error, never followed or skipped: in a store someone
/// else could write before, a link could send a credential read or write outside it (fail closed).
/// Unix files keep their own modes: their writers set them.
pub fn secure_existing_tree(dir: &Path) -> io::Result<()> {
    restrict_dir(dir)?;
    #[cfg(windows)]
    secure_children(dir)?;
    Ok(())
}

#[cfg(windows)]
fn secure_children(dir: &Path) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let meta = std::fs::symlink_metadata(entry.path())?;
        if meta.file_type().is_symlink()
            || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} is a link inside a private folder",
                    entry.path().display()
                ),
            ));
        }
        if meta.is_dir() {
            restrict_dir(&entry.path())?;
            secure_children(&entry.path())?;
        } else {
            restrict_file(&entry.path())?;
        }
    }
    Ok(())
}

/// True when `meta` (from `std::fs::symlink_metadata`) describes a symbolic link or, on Windows,
/// any reparse point (including directory junctions).
pub fn is_link_or_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

/// Whether the file at path, if there is one, is reached by this path alone: no link, and on Unix no second hard
/// link. A file whose state cannot be read is not.
pub fn is_unshared_file(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt as _;
                if meta.nlink() > 1 {
                    return false;
                }
            }
            meta.is_file() && !is_link_or_reparse_point(&meta)
        }
        Err(err) => err.kind() == io::ErrorKind::NotFound,
    }
}

/// True when `a` and `b` name the exact same underlying filesystem object (e.g. the same path or
/// two hard links to the same inode / NTFS file index), without following symlinks or Windows
/// reparse points. Returns `Ok(false)` when either path does not exist.
pub fn same_file_identity(a: &Path, b: &Path) -> io::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let meta_a = match std::fs::symlink_metadata(a) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        let meta_b = match std::fs::symlink_metadata(b) {
            Ok(meta) => meta,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        Ok(meta_a.dev() == meta_b.dev() && meta_a.ino() == meta_b.ino())
    }
    #[cfg(windows)]
    {
        let Some(handle_a) = open_windows_file_handle(a)? else {
            return Ok(false);
        };
        let Some(handle_b) = open_windows_file_handle(b)? else {
            return Ok(false);
        };
        // Keep both handles open simultaneously so Windows guarantees file index uniqueness.
        let id_a = windows_handle_identity(&handle_a)?;
        let id_b = windows_handle_identity(&handle_b)?;
        Ok(id_a == id_b)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = b;
        Err(unsupported(a))
    }
}

#[cfg(windows)]
fn open_windows_file_handle(path: &Path) -> io::Result<Option<std::os::windows::io::OwnedHandle>> {
    use std::os::windows::{
        ffi::OsStrExt,
        io::{FromRawHandle, OwnedHandle},
    };
    use windows_sys::Win32::{
        Foundation::INVALID_HANDLE_VALUE,
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call; null security attributes and
    // template handle are allowed. Access 0 queries file metadata without requiring read/write
    // rights or following reparse points.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(err);
    }
    // SAFETY: `handle` is a valid Win32 handle exclusively owned by `OwnedHandle`.
    Ok(Some(unsafe { OwnedHandle::from_raw_handle(handle) }))
}

#[cfg(windows)]
fn windows_handle_identity(
    handle: &std::os::windows::io::OwnedHandle,
) -> io::Result<(u32, u32, u32)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    // SAFETY: zero-initialized `BY_HANDLE_FILE_INFORMATION` is valid for Win32 out-parameter use.
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `handle` is an open handle and `info` is a valid writable struct.
    if unsafe { GetFileInformationByHandle(handle.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

fn not_private(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} is not private to this user", path.display()),
    )
}

#[cfg(windows)]
fn make_exact(path: &Path, kind: crate::owner_acl::Kind) -> io::Result<()> {
    use crate::owner_acl::{Pinned, Verdict};
    let pinned = Pinned::open(path, kind)?;
    if pinned.verdict()? == Verdict::Exact {
        return Ok(());
    }
    pinned.make_exact()
}

#[cfg(not(any(unix, windows)))]
fn unsupported(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "{}: no owner-only permissions on this platform",
            path.display()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    #[test]
    fn created_folders_and_files_are_private() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a").join("b");
        create_private_dir_all(&dir).unwrap();
        assert!(is_private(&dir).unwrap());
        // Idempotent on an existing private folder.
        create_private_dir_all(&dir).unwrap();
        assert!(is_private(&dir).unwrap());
        let file = dir.join("secret");
        let mut handle = create_private_file(&file).unwrap();
        handle.write_all(b"value").unwrap();
        drop(handle);
        assert!(is_private(&file).unwrap());
        assert_eq!(std::fs::read(&file).unwrap(), b"value");
    }

    #[test]
    fn create_private_file_never_reuses_an_existing_path() {
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("secret");
        std::fs::write(&file, b"old").unwrap();
        let err = create_private_file(&file).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&file).unwrap(), b"old");
    }

    #[test]
    fn append_creates_private_and_refuses_a_wider_existing_file() {
        let root = tempfile::tempdir().unwrap();
        let log = root.path().join("log");
        open_private_append(&log)
            .unwrap()
            .write_all(b"a\n")
            .unwrap();
        open_private_append(&log)
            .unwrap()
            .write_all(b"b\n")
            .unwrap();
        assert!(is_private(&log).unwrap());
        assert_eq!(std::fs::read(&log).unwrap(), b"a\nb\n");
        let wide = root.path().join("wide");
        std::fs::write(&wide, b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&wide, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(windows)]
        icacls(&wide, &["/grant", "*S-1-1-0:R"]);
        let err = open_private_append(&wide).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(&wide).unwrap(), b"x");
    }

    #[cfg(unix)]
    #[test]
    fn append_never_follows_a_symlink() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        std::fs::write(&target, b"x").unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(open_private_append(&link).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"x");
    }

    /// Windows: a store folder from before owner-only ACLs, whose files and subfolders inherited an
    /// entry letting Everyone read, ends with every file and folder this user's alone; a junction
    /// inside is not followed.
    #[cfg(windows)]
    #[test]
    fn secure_existing_tree_reaches_what_the_folder_already_holds_on_windows() {
        let root = tempfile::tempdir().unwrap();
        let store = root.path().join("store");
        std::fs::create_dir(&store).unwrap();
        icacls(&store, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
        let file = store.join("auth.json");
        std::fs::write(&file, b"token").unwrap();
        let sub = store.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let nested = sub.join("nested.json");
        std::fs::write(&nested, b"token").unwrap();
        let outside = root.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        icacls(&outside, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
        for path in [&store, &file, &sub, &nested] {
            assert!(!is_private(path).unwrap());
        }
        secure_existing_tree(&store).unwrap();
        for path in [&store, &file, &sub, &nested] {
            assert!(is_private(path).unwrap(), "{}", path.display());
        }
        // A junction planted inside fails it, never followed.
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(sub.join("link"))
            .arg(&outside)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed");
        let err = secure_existing_tree(&store).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            !is_private(&outside).unwrap(),
            "the junction was not followed"
        );
    }

    #[cfg(unix)]
    #[test]
    fn restrict_tightens_open_modes() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("d");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let file = dir.join("f");
        std::fs::write(&file, b"x").unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(!is_private(&dir).unwrap());
        assert!(!is_private(&file).unwrap());
        restrict_dir(&dir).unwrap();
        restrict_file(&file).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&file), 0o600);
        assert!(is_private(&dir).unwrap());
        assert!(is_private(&file).unwrap());
    }

    #[cfg(windows)]
    fn icacls(path: &Path, args: &[&str]) {
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls {args:?} failed");
    }

    /// A folder and a file another account may read (an explicit grant to Everyone, and the
    /// inherited entries of a temp folder) end with this user's entry alone.
    #[cfg(windows)]
    #[test]
    fn restrict_removes_other_accounts_on_windows() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("d");
        std::fs::create_dir(&dir).unwrap();
        icacls(&dir, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
        let file = root.path().join("f");
        std::fs::write(&file, b"x").unwrap();
        icacls(&file, &["/grant", "*S-1-1-0:R"]);
        assert!(!is_private(&dir).unwrap());
        assert!(!is_private(&file).unwrap());
        restrict_dir(&dir).unwrap();
        restrict_file(&file).unwrap();
        use crate::owner_acl::{Kind, Pinned, Verdict};
        assert_eq!(
            Pinned::open_readonly(&dir, Kind::Dir)
                .unwrap()
                .verdict()
                .unwrap(),
            Verdict::Exact
        );
        assert_eq!(
            Pinned::open_readonly(&file, Kind::File)
                .unwrap()
                .verdict()
                .unwrap(),
            Verdict::Exact
        );
        // An existing folder made private through create_private_dir_all as well.
        let open = root.path().join("open");
        std::fs::create_dir(&open).unwrap();
        icacls(&open, &["/grant", "*S-1-1-0:(OI)(CI)R"]);
        create_private_dir_all(&open).unwrap();
        assert!(is_private(&open).unwrap());
    }

    /// Fail closed: a junction or a missing path is an error, never a silent success.
    #[cfg(windows)]
    #[test]
    fn links_and_missing_paths_fail_closed_on_windows() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let link = root.path().join("link");
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed");
        assert!(restrict_dir(&link).is_err());
        assert!(create_private_dir_all(&link).is_err());
        assert!(restrict_file(&root.path().join("missing")).is_err());
        assert!(restrict_dir(&root.path().join("missing")).is_err());
    }

    #[test]
    fn same_file_identity_distinguishes_hard_links_copies_and_missing_paths() {
        let root = tempfile::tempdir().unwrap();
        let orig = root.path().join("orig.txt");
        let hard = root.path().join("hard.txt");
        let copy = root.path().join("copy.txt");
        let missing = root.path().join("missing.txt");
        std::fs::write(&orig, b"same-bytes").unwrap();
        std::fs::hard_link(&orig, &hard).unwrap();
        std::fs::write(&copy, b"same-bytes").unwrap();

        assert!(same_file_identity(&orig, &orig).unwrap());
        assert!(same_file_identity(&orig, &hard).unwrap());
        assert!(!same_file_identity(&orig, &copy).unwrap());
        assert!(!same_file_identity(&orig, &missing).unwrap());
        assert!(!same_file_identity(&missing, &orig).unwrap());
        assert!(!is_link_or_reparse_point(
            &std::fs::symlink_metadata(&orig).unwrap()
        ));

        #[cfg(unix)]
        {
            let sym = root.path().join("sym.txt");
            std::os::unix::fs::symlink(&orig, &sym).unwrap();
            assert!(is_link_or_reparse_point(
                &std::fs::symlink_metadata(&sym).unwrap()
            ));
            // Must not follow the symlink to the target.
            assert!(!same_file_identity(&orig, &sym).unwrap());
        }
    }

    #[test]
    fn foreign_control_is_recognized_and_names_no_account() {
        let refused = io::Error::new(io::ErrorKind::PermissionDenied, ForeignControl);
        assert!(ForeignControl::is(&refused));
        assert!(refused.to_string().starts_with(ForeignControl::CODE));
        assert!(!ForeignControl::is(&io::Error::other("else")));
    }

    /// Everyone may delete what the parent holds, so it could swap the private folder inside.
    #[cfg(windows)]
    #[test]
    fn a_private_folder_in_a_folder_others_may_change_is_refused() {
        let top = tempfile::tempdir().unwrap();
        let parent = top.path().join("parent");
        create_private_dir_all(&parent).unwrap();
        let dir = parent.join("state");
        create_private_dir_all(&dir).unwrap();
        let hold = hold_private_dir(&dir).unwrap();
        assert!(std::fs::rename(&dir, parent.join("moved")).is_err());
        drop(hold);
        for grant in ["*S-1-1-0:(DC)", "*S-1-5-32-545:(OI)(CI)M"] {
            let granted = std::process::Command::new("icacls")
                .arg(&parent)
                .args(["/grant", grant])
                .output()
                .unwrap();
            assert!(granted.status.success());
            assert!(
                ForeignControl::is(&hold_private_dir(&dir).unwrap_err()),
                "{grant}"
            );
            restrict_dir(&parent).unwrap();
        }
        hold_private_dir(&dir).unwrap();
    }

    #[test]
    fn write_private_atomic_and_new_and_no_follow_readers_work_and_refuse_links() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("sub");
        create_private_dir_all(&dir).unwrap();
        assert!(is_real_dir_no_follow(&dir));
        assert!(!is_real_dir_no_follow(&root.path().join("missing")));

        let target = dir.join("token");
        assert_eq!(read_regular_file_no_follow(&target, 64).unwrap(), None);
        assert!(write_private_new(&target, b"first").unwrap());
        assert!(!write_private_new(&target, b"second").unwrap());
        assert!(is_private(&target).unwrap());
        assert_eq!(
            read_regular_file_no_follow(&target, 64).unwrap().as_deref(),
            Some(&b"first"[..])
        );
        assert!(read_regular_file_no_follow(&target, 4).is_err());

        write_private_atomic(&target, b"updated").unwrap();
        assert!(is_private(&target).unwrap());
        assert_eq!(
            read_regular_file_no_follow(&target, 64).unwrap().as_deref(),
            Some(&b"updated"[..])
        );

        let lock = open_private_write(&dir.join(".lock")).unwrap();
        lock.lock().unwrap();
        assert!(is_private(&dir.join(".lock")).unwrap());
        drop(lock);

        #[cfg(unix)]
        {
            let link_dir = root.path().join("link-dir");
            std::os::unix::fs::symlink(&dir, &link_dir).unwrap();
            assert!(!is_real_dir_no_follow(&link_dir));
            let link_file = dir.join("link-file");
            std::os::unix::fs::symlink(&target, &link_file).unwrap();
            assert!(read_regular_file_no_follow(&link_file, 64).is_err());
            assert!(write_private_atomic(&link_file, b"nope").is_err());
            assert!(!write_private_new(&link_file, b"nope").unwrap());
            assert_eq!(std::fs::read(&target).unwrap(), b"updated");
        }
    }
}
