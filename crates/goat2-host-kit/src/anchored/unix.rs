//! Held folders on Unix.

use std::collections::HashSet;
use std::ffi::{CStr, CString, OsStr, OsString};
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::{Entry, EntryKind};

/// Opening a folder only to look names up in it. Folders above a workspace may refuse to be listed.
#[cfg(any(target_os = "linux", target_os = "android"))]
const LOOK_UP: libc::c_int = libc::O_PATH | libc::O_DIRECTORY;
#[cfg(target_vendor = "apple")]
const LOOK_UP: libc::c_int = libc::O_SEARCH;
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
const LOOK_UP: libc::c_int = libc::O_RDONLY | libc::O_DIRECTORY;

/// A file or folder whatever its name is: another spelling, a link to it or a second mount of it gives the
/// same value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaceId {
    dev: u64,
    ino: u64,
}

impl PlaceId {
    /// What `path` leads to, through links.
    pub fn of(path: &Path) -> io::Result<Self> {
        Ok(Self::from_metadata(&std::fs::metadata(path)?))
    }

    pub fn of_file(file: &File) -> io::Result<Self> {
        Ok(Self::from_metadata(&file.metadata()?))
    }

    fn from_metadata(meta: &std::fs::Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
        }
    }
}

/// A file and the state of its contents, to see whether it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    id: PlaceId,
    len: u64,
    modified: (i64, i64),
}

impl Stamp {
    pub fn of(file: &File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self {
            id: PlaceId::from_metadata(&meta),
            len: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
        })
    }

    /// Whether both are one file, whatever was written to it.
    pub fn is_same_file(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes == b"." || bytes == b".." || bytes.contains(&b'/') {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    }
    CString::new(bytes).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

fn check(code: libc::c_int) -> io::Result<()> {
    if code < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Folders that show devices, open files and processes as files. More file systems are mounted in them.
pub const SYSTEM_FOLDERS: [&str; 2] = ["/dev", "/proc"];

/// The system folders of this machine as they are now.
pub fn system_folders() -> io::Result<HashSet<PlaceId>> {
    let mut found = HashSet::new();
    for path in SYSTEM_FOLDERS {
        match PlaceId::of(Path::new(path)) {
            // macOS has no `/proc`.
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            id => {
                found.insert(id?);
            }
        }
    }
    Ok(found)
}

/// Whether the file system of an open file is one that shows devices, open files or processes, wherever it is
/// mounted. An answer of no is not enough for `/dev` on Linux, see [system_folders].
pub fn is_on_system_files(file: &File) -> io::Result<bool> {
    is_system_type(file.as_fd())
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn is_system_type(fd: BorrowedFd<'_>) -> io::Result<bool> {
    // SAFETY: an all-zero `statfs` is a valid value.
    let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid descriptor and a buffer to write to.
    check(unsafe { libc::fstatfs(fd.as_raw_fd(), &mut stat) })?;
    #[cfg(target_vendor = "apple")]
    {
        // SAFETY: the system ends the name with NUL within its array.
        let name = unsafe { CStr::from_ptr(stat.f_fstypename.as_ptr()) };
        Ok([c"devfs", c"fdesc"].contains(&name))
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        #[allow(clippy::unnecessary_cast)] // -- the widths of these fields differ between systems
        let (found, system) = (
            stat.f_type as i64,
            [
                libc::PROC_SUPER_MAGIC as i64,
                libc::DEVPTS_SUPER_MAGIC as i64,
            ],
        );
        Ok(system.contains(&found))
    }
}

/// The Vault fence does not run on other systems. Nothing is opened there while folders are guarded.
#[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
fn is_system_type(_fd: BorrowedFd<'_>) -> io::Result<bool> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// How [HeldFolder::rename_with] treats the name it renames to.
#[derive(Clone, Copy)]
enum Target {
    MustBeFree,
    Exchange,
}

/// A folder that is being listed.
#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
struct Listing(*mut libc::DIR);

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
impl Drop for Listing {
    fn drop(&mut self) {
        // SAFETY: `fdopendir` gave it, and it is closed once.
        unsafe { libc::closedir(self.0) };
    }
}

#[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
fn error_number() -> *mut libc::c_int {
    // SAFETY: infallible queries.
    #[cfg(target_vendor = "apple")]
    return unsafe { libc::__error() };
    #[cfg(target_os = "linux")]
    return unsafe { libc::__errno_location() };
    #[cfg(target_os = "android")]
    return unsafe { libc::__errno() };
}

/// An open folder.
#[derive(Debug)]
pub struct HeldFolder(OwnedFd);

impl HeldFolder {
    /// The top folder of the absolute `path`, where a walk along it starts.
    pub fn top_of(_path: &Path) -> io::Result<Self> {
        // SAFETY: a valid NUL-terminated string.
        let fd = unsafe { libc::open(c"/".as_ptr(), LOOK_UP | libc::O_CLOEXEC) };
        check(fd)?;
        // SAFETY: the descriptor was just opened and nothing else owns it.
        Ok(Self(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    /// The folder at an absolute path. Links on the way are followed once, before anything is held.
    pub fn at(path: &Path) -> io::Result<Self> {
        let real = std::fs::canonicalize(path)?;
        let mut folder = Self::top_of(&real)?;
        for component in real.components() {
            if let std::path::Component::Normal(name) = component {
                folder = folder.child(name)?;
            }
        }
        Ok(folder)
    }

    /// The folder `name` in this one. Fails when it is a link.
    pub fn child(&self, name: &OsStr) -> io::Result<Self> {
        Ok(Self(self.open_at(
            &c_name(name)?,
            LOOK_UP | libc::O_NOFOLLOW,
            0,
        )?))
    }

    /// Make the folder `name`.
    pub fn make_child(&self, name: &OsStr) -> io::Result<()> {
        let name = c_name(name)?;
        // SAFETY: a valid descriptor and a NUL-terminated name.
        check(unsafe { libc::mkdirat(self.0.as_raw_fd(), name.as_ptr(), 0o777) })
    }

    /// Open `name` for reading. Fails when it is a link. A pipe does not block, and the caller checks the kind.
    pub fn open_file(&self, name: &OsStr) -> io::Result<File> {
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY;
        Ok(File::from(self.open_at(&c_name(name)?, flags, 0)?))
    }

    /// Make the file `name`. Fails when the name is taken. `private` keeps other users out until its owner
    /// gives it other permissions.
    pub fn create_new(&self, name: &OsStr, private: bool) -> io::Result<File> {
        self.create_new_as(name, if private { 0o600 } else { 0o666 })
    }

    /// [Self::create_new] with these permissions, less what the process leaves out.
    pub fn create_new_as(&self, name: &OsStr, mode: u32) -> io::Result<File> {
        let flags = libc::O_RDWR | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW;
        Ok(File::from(self.open_at(
            &c_name(name)?,
            flags,
            mode as _,
        )?))
    }

    /// Make the link `name` that leads to `target`. Fails when the name is taken.
    pub fn make_link(&self, name: &OsStr, target: &[u8]) -> io::Result<()> {
        let (name, target) = (c_name(name)?, CString::new(target)?);
        // SAFETY: a valid descriptor and NUL-terminated names.
        check(unsafe { libc::symlinkat(target.as_ptr(), self.0.as_raw_fd(), name.as_ptr()) })
    }

    fn open_at(&self, name: &CStr, flags: libc::c_int, mode: libc::c_uint) -> io::Result<OwnedFd> {
        // SAFETY: a valid descriptor and a NUL-terminated name.
        let fd = unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                name.as_ptr(),
                flags | libc::O_CLOEXEC,
                mode,
            )
        };
        check(fd)?;
        // SAFETY: the descriptor was just opened and nothing else owns it.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// What `name` stands for now. None when the name is free.
    #[allow(clippy::unnecessary_cast)] // -- the widths of these fields differ between systems
    pub fn entry(&self, name: &OsStr) -> io::Result<Option<Entry>> {
        let stat = match self.stat_at(&c_name(name)?) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            stat => stat?,
        };
        let kind = match stat.st_mode & libc::S_IFMT {
            libc::S_IFREG => EntryKind::File,
            libc::S_IFDIR => EntryKind::Folder,
            libc::S_IFLNK => EntryKind::Link,
            _ => EntryKind::Other,
        };
        let id = place_id(&stat);
        Ok(Some(Entry {
            kind,
            id: id.clone(),
            stamp: Stamp {
                id,
                len: stat.st_size as u64,
                modified: (stat.st_mtime as i64, stat.st_mtime_nsec as i64),
            },
        }))
    }

    fn stat_at(&self, path: &CStr) -> io::Result<libc::stat> {
        // SAFETY: an all-zero `stat` is a valid value.
        let mut stat: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a valid descriptor, a NUL-terminated path and a buffer to write to.
        check(unsafe {
            libc::fstatat(
                self.0.as_raw_fd(),
                path.as_ptr(),
                &mut stat,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        })?;
        Ok(stat)
    }

    /// The names in this folder, without `.` and `..` and in no order.
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    pub fn names(&self) -> io::Result<Vec<OsString>> {
        // A folder opened for looking names up cannot be listed itself.
        let folder = self.open_at(c".", libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        // SAFETY: a valid descriptor of a folder.
        let listing = unsafe { libc::fdopendir(folder.as_raw_fd()) };
        if listing.is_null() {
            return Err(io::Error::last_os_error());
        }
        // The listing owns the descriptor from here on.
        let _ = folder.into_raw_fd();
        let listing = Listing(listing);
        let mut names = Vec::new();
        loop {
            // SAFETY: the address of this thread's error number. Only it tells an error from the end.
            unsafe { *error_number() = 0 };
            // SAFETY: an open listing that nothing else uses.
            let entry = unsafe { libc::readdir(listing.0) };
            if entry.is_null() {
                let err = io::Error::last_os_error();
                return if err.raw_os_error() == Some(0) {
                    Ok(names)
                } else {
                    Err(err)
                };
            }
            // SAFETY: the system ends the name with NUL, and it stays until the next call.
            let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
            if name != b"." && name != b".." {
                names.push(OsStr::from_bytes(name).to_os_string());
            }
        }
    }

    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    pub fn names(&self) -> io::Result<Vec<OsString>> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    pub fn id(&self) -> io::Result<PlaceId> {
        Ok(place_id(&self.stat_at(c".")?))
    }

    /// [is_on_system_files] for this folder.
    pub fn is_on_system_files(&self) -> io::Result<bool> {
        is_system_type(self.0.as_fd())
    }

    /// This folder and all folders above it, up to the top. The folder itself is asked for them, because a
    /// path cannot be trusted here: macOS opens `/.vol/<device>/<number>`, which names no folder above.
    pub fn levels(&self) -> io::Result<Vec<PlaceId>> {
        let top = PlaceId::of(Path::new("/"))?;
        let mut levels = vec![self.id()?];
        let mut up = String::from("..");
        // A walk that never ends fails when the path gets too long.
        loop {
            let above = place_id(&self.stat_at(&CString::new(up.as_str())?)?);
            // Only the top folder is its own parent. A second mount of the top is not.
            if above == top && levels.last() == Some(&above) {
                return Ok(levels);
            }
            levels.push(above);
            up.push_str("/..");
        }
    }

    /// Give `from` the name `to`. Fails with `AlreadyExists` when `to` is taken.
    pub fn publish_new(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        match self.rename_with(from, to, Target::MustBeFree) {
            Err(err) if err.kind() == io::ErrorKind::Unsupported => {
                self.publish_by_reserving(from, to)
            }
            result => result,
        }
    }

    /// [Self::publish_new] for file systems that cannot do it in one step, such as exFAT. An empty file takes the
    /// name first, which fails when the name is taken, and is then replaced.
    pub(super) fn publish_by_reserving(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let reserved = Stamp::of(&self.create_new(to, false)?)?;
        self.rename_over(from, to).inspect_err(|_| {
            if (self.entry(to)).is_ok_and(|now| now.is_some_and(|now| now.stamp == reserved)) {
                let _ = self.remove(to);
            }
        })
    }

    /// Let the files `a` and `b` trade names in one step. `Unsupported` where the file system cannot.
    pub fn exchange(&self, a: &OsStr, b: &OsStr) -> io::Result<()> {
        self.rename_with(a, b, Target::Exchange)
    }

    /// Give `from` the name `to` and drop what had it. A link at `to` is dropped, never followed.
    pub fn rename_over(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let (from, to, dir) = (c_name(from)?, c_name(to)?, self.0.as_raw_fd());
        // SAFETY: a valid descriptor and NUL-terminated names.
        check(unsafe { libc::renameat(dir, from.as_ptr(), dir, to.as_ptr()) })
    }

    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    fn rename_with(&self, from: &OsStr, to: &OsStr, target: Target) -> io::Result<()> {
        let (from, to, dir) = (c_name(from)?, c_name(to)?, self.0.as_raw_fd());
        #[cfg(target_vendor = "apple")]
        // SAFETY: a valid descriptor and NUL-terminated names.
        let code = unsafe {
            let flags = match target {
                Target::MustBeFree => libc::RENAME_EXCL,
                Target::Exchange => libc::RENAME_SWAP,
            };
            libc::renameatx_np(dir, from.as_ptr(), dir, to.as_ptr(), flags)
        };
        #[cfg(not(target_vendor = "apple"))]
        // SAFETY: a valid descriptor and NUL-terminated names.
        let code = unsafe {
            let flags = match target {
                Target::MustBeFree => libc::RENAME_NOREPLACE,
                Target::Exchange => libc::RENAME_EXCHANGE,
            };
            libc::renameat2(dir, from.as_ptr(), dir, to.as_ptr(), flags as _)
        };
        check(code).map_err(|err| match err.raw_os_error() {
            Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP) => {
                io::Error::from(io::ErrorKind::Unsupported)
            }
            _ => err,
        })
    }

    #[cfg(not(any(target_os = "linux", target_os = "android", target_vendor = "apple")))]
    fn rename_with(&self, _from: &OsStr, _to: &OsStr, _target: Target) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    /// Remove the file or link `name`.
    pub fn remove(&self, name: &OsStr) -> io::Result<()> {
        let name = c_name(name)?;
        // SAFETY: a valid descriptor and a NUL-terminated name.
        check(unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), 0) })
    }

    /// Remove the folder `name`, which must be empty.
    pub fn remove_empty(&self, name: &OsStr) -> io::Result<()> {
        let name = c_name(name)?;
        let code =
            // SAFETY: a valid descriptor and a NUL-terminated name.
            unsafe { libc::unlinkat(self.0.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) };
        check(code)
    }

    /// Remove `name` with everything in it. Links are removed, never followed.
    pub fn remove_all(&self, name: &OsStr) -> io::Result<()> {
        self.remove_below(name, 0)
    }

    /// What somebody else removes meanwhile is gone too.
    fn remove_below(&self, name: &OsStr, depth: usize) -> io::Result<()> {
        match self.try_remove_below(name, depth) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            removed => removed,
        }
    }

    fn try_remove_below(&self, name: &OsStr, depth: usize) -> io::Result<()> {
        // Each level holds a descriptor.
        const DEEPEST: usize = 64;
        match self.entry(name)?.map(|entry| entry.kind) {
            None => return Ok(()),
            Some(EntryKind::Folder) if depth < DEEPEST => {}
            Some(EntryKind::Folder) => return Err(io::Error::other("too many folders in folders")),
            Some(_) => return self.remove(name),
        }
        let folder = self.child(name)?;
        for inner in folder.names()? {
            folder.remove_below(&inner, depth + 1)?;
        }
        self.remove_empty(name)
    }

    /// Move the file `from` of the folder `source` here as `to`. What had that name is dropped. Between disks it is copied.
    pub fn take(&self, source: &Self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let (old, new) = (c_name(from)?, c_name(to)?);
        // SAFETY: valid descriptors and NUL-terminated names.
        let moved = check(unsafe {
            let (source, dir) = (source.0.as_raw_fd(), self.0.as_raw_fd());
            libc::renameat(source, old.as_ptr(), dir, new.as_ptr())
        });
        match moved {
            Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
                self.copy_from(source, from, to)?;
                source.remove(from)
            }
            moved => moved,
        }
    }

    /// Fails when the name `to` is taken. Nothing stays of a copy that failed.
    pub(super) fn copy_from(&self, source: &Self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let mut source = source.open_file(from)?;
        let mut copy = self.create_new(to, true)?;
        io::copy(&mut source, &mut copy).map(drop).inspect_err(|_| {
            let _ = self.remove(to);
        })
    }

    /// Hand the names in this folder to the disk. Unlike [Self::sync] it does not wait for the disk's own cache on macOS.
    pub fn flush(&self) -> io::Result<()> {
        let folder = self.open_at(c".", libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        // SAFETY: a valid descriptor.
        check(unsafe { libc::fsync(folder.as_raw_fd()) })
    }

    /// Make the names in this folder last through a power cut.
    pub fn sync(&self) -> io::Result<()> {
        // A folder opened for looking names up cannot be synced itself.
        let folder = self.open_at(c".", libc::O_RDONLY | libc::O_DIRECTORY, 0)?;
        crate::durable_fs::sync_file_durable(&File::from(folder))
    }
}

#[allow(clippy::unnecessary_cast)] // -- the widths of these fields differ between systems
fn place_id(stat: &libc::stat) -> PlaceId {
    PlaceId {
        dev: stat.st_dev as u64,
        ino: stat.st_ino as u64,
    }
}
