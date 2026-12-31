//! Held folders on Windows, which has no `openat`.
//!
//! A folder is held without sharing deletion, so neither it nor a folder above it can be renamed or removed.
//! Its path therefore stays true, and names are used below that path.

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    FileIdInfo, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
    GetVolumeInformationByHandleW, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

use super::{Entry, EntryKind};

/// A file or folder, whatever its name is now.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaceId(Id);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Id {
    /// The number of its drive and its own there. It stays when the file or a folder above it is moved.
    Number { drive: u64, file: [u8; 16] },
    /// The real path in one letter case, on network and FAT drives, whose numbers cannot be relied on.
    Path(String),
}

/// `FILE_SUPPORTS_OPEN_BY_FILE_ID` from winnt.h: the drive gives each file a number that stays.
const HAS_FILE_NUMBERS: u32 = 0x0100_0000;

impl PlaceId {
    /// What `path` leads to, through links.
    pub fn of(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        Self::of_file(&file)
    }

    pub fn of_file(file: &File) -> io::Result<Self> {
        match number_of(file)? {
            Some(id) => Ok(Self(id)),
            None => Ok(Self::of_real(&real_path(file)?)),
        }
    }

    fn of_real(real: &Path) -> Self {
        Self(Id::Path(real.to_string_lossy().to_lowercase()))
    }
}

/// None when the drive has no numbers that stay.
fn number_of(file: &File) -> io::Result<Option<Id>> {
    let mut flags = 0u32;
    let nothing = std::ptr::null_mut;
    // SAFETY: a live handle and one number to write to. Everything else may be left out.
    let answered = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            nothing(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut flags,
            nothing(),
            0,
        )
    };
    // Some network drives do not answer.
    if answered == 0 || flags & HAS_FILE_NUMBERS == 0 {
        return Ok(None);
    }
    // SAFETY: the structure is plain numbers, for which zeros are valid.
    let mut about: FILE_ID_INFO = unsafe { std::mem::zeroed() };
    // SAFETY: a live handle and a structure of the size that is given.
    let answered = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut about).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if answered == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Some(Id::Number {
        drive: about.VolumeSerialNumber,
        file: about.FileId.Identifier,
    }))
}

/// A file and the state of its contents, to see whether it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    created: u64,
    modified: u64,
    len: u64,
}

impl Stamp {
    pub fn of(file: &File) -> io::Result<Self> {
        Ok(Self::from_metadata(&file.metadata()?))
    }

    fn from_metadata(meta: &Metadata) -> Self {
        Self {
            created: meta.creation_time(),
            modified: meta.last_write_time(),
            len: meta.file_size(),
        }
    }

    /// Whether both are one file, whatever was written to it.
    pub fn is_same_file(&self, other: &Self) -> bool {
        self.created == other.created
    }
}

fn is_reparse_point(meta: &Metadata) -> bool {
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

/// Windows shows neither open files nor processes as files in a folder.
pub const SYSTEM_FOLDERS: [&str; 0] = [];

/// See [SYSTEM_FOLDERS].
pub fn system_folders() -> io::Result<HashSet<PlaceId>> {
    Ok(HashSet::new())
}

/// See [system_folders].
pub fn is_on_system_files(_file: &File) -> io::Result<bool> {
    Ok(false)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Where an open file or folder really is.
fn real_path(file: &File) -> io::Result<PathBuf> {
    let mut buffer = vec![0u16; 512];
    loop {
        let size = u32::try_from(buffer.len()).map_err(io::Error::other)?;
        // SAFETY: a live handle and a buffer of `size` units.
        let length = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle(), buffer.as_mut_ptr(), size, 0)
        } as usize;
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        if length < buffer.len() {
            return Ok(PathBuf::from(OsString::from_wide(&buffer[..length])));
        }
        // The answer did not fit, and is the size that is needed.
        buffer.resize(length + 1, 0);
    }
}

/// An open folder.
#[derive(Debug)]
pub struct HeldFolder {
    real: PathBuf,
    /// Keeps the folder where it is.
    handle: File,
}

impl HeldFolder {
    /// The top folder of the absolute `path`, where a walk along it starts.
    pub fn top_of(path: &Path) -> io::Result<Self> {
        let top: PathBuf = (path.components())
            .take_while(|part| matches!(part, Component::Prefix(_) | Component::RootDir))
            .collect();
        Self::hold(&top)
    }

    /// The folder at an absolute path that is resolved already. A link on the way is refused, and so is `..`.
    pub fn at(path: &Path) -> io::Result<Self> {
        let mut folder = Self::top_of(path)?;
        for component in path.components() {
            match component {
                Component::Prefix(_) | Component::RootDir => {}
                Component::Normal(name) => folder = folder.child(name)?,
                Component::CurDir | Component::ParentDir => {
                    return Err(io::Error::from(io::ErrorKind::InvalidInput));
                }
            }
        }
        Ok(folder)
    }

    fn hold(path: &Path) -> io::Result<Self> {
        let handle = OpenOptions::new()
            // Only a handle that can read keeps others from renaming the folder.
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        let meta = handle.metadata()?;
        if is_reparse_point(&meta) || !meta.is_dir() {
            return Err(io::Error::from(io::ErrorKind::NotADirectory));
        }
        Ok(Self {
            real: real_path(&handle)?,
            handle,
        })
    }

    /// Refuse what was opened by a name in this folder and is not in it.
    fn check_in_here(&self, real: &Path) -> io::Result<()> {
        if real.parent().map(PlaceId::of_real) == Some(PlaceId::of_real(&self.real)) {
            Ok(())
        } else {
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }

    /// The folder `name` in this one. Fails when it is a link.
    pub fn child(&self, name: &OsStr) -> io::Result<Self> {
        let child = Self::hold(&self.real.join(name))?;
        self.check_in_here(&child.real)?;
        Ok(child)
    }

    /// Make the folder `name`.
    pub fn make_child(&self, name: &OsStr) -> io::Result<()> {
        std::fs::create_dir(self.real.join(name))
    }

    /// Open `name` for reading. Fails when it is a link. The caller checks the kind.
    pub fn open_file(&self, name: &OsStr) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.real.join(name))?;
        if is_reparse_point(&file.metadata()?) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        self.check_in_here(&real_path(&file)?)?;
        Ok(file)
    }

    /// Make the file `name`. Fails when the name is taken. It inherits its permissions from the folder.
    pub fn create_new(&self, name: &OsStr, _private: bool) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(self.real.join(name))
    }

    /// What `name` stands for now. None when the name is free.
    pub fn entry(&self, name: &OsStr) -> io::Result<Option<Entry>> {
        let path = self.real.join(name);
        let meta = match std::fs::symlink_metadata(&path) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
            meta => meta?,
        };
        let is_link = is_reparse_point(&meta);
        let kind = match () {
            () if is_link => EntryKind::Link,
            () if meta.is_dir() => EntryKind::Folder,
            () if meta.is_file() => EntryKind::File,
            () => EntryKind::Other,
        };
        Ok(Some(Entry {
            kind,
            // Where a link leads does not matter, because it is never followed.
            id: if is_link {
                PlaceId::of_real(&path)
            } else {
                PlaceId::of(&path)?
            },
            stamp: Stamp::from_metadata(&meta),
        }))
    }

    /// The names in this folder, in no order.
    pub fn names(&self) -> io::Result<Vec<OsString>> {
        std::fs::read_dir(&self.real)?
            .map(|entry| Ok(entry?.file_name()))
            .collect()
    }

    pub fn id(&self) -> io::Result<PlaceId> {
        PlaceId::of_file(&self.handle)
    }

    /// See [system_folders].
    pub fn is_on_system_files(&self) -> io::Result<bool> {
        Ok(false)
    }

    /// This folder and all folders above it, up to the top.
    pub fn levels(&self) -> io::Result<Vec<PlaceId>> {
        let id = |folder: &Path| match PlaceId::of(folder) {
            // A folder above may be closed to this user, who then has no data folder there either.
            Err(err) if err.kind() == io::ErrorKind::PermissionDenied => {
                Ok(PlaceId::of_real(folder))
            }
            id => id,
        };
        self.real.ancestors().map(id).collect()
    }

    /// Give `from` the name `to`. Fails with `AlreadyExists` when `to` is taken.
    pub fn publish_new(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        let (from, to) = (wide(&self.real.join(from)), wide(&self.real.join(to)));
        // SAFETY: both are NUL-terminated and live across the call.
        if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Windows cannot let two files trade names in one step.
    pub fn exchange(&self, _a: &OsStr, _b: &OsStr) -> io::Result<()> {
        Err(io::Error::from(io::ErrorKind::Unsupported))
    }

    /// Give `from` the name `to` and drop what had it.
    pub fn rename_over(&self, from: &OsStr, to: &OsStr) -> io::Result<()> {
        crate::durable_fs::rename_durable(&self.real.join(from), &self.real.join(to))
    }

    /// Remove the file `name`.
    pub fn remove(&self, name: &OsStr) -> io::Result<()> {
        std::fs::remove_file(self.real.join(name))
    }

    /// Renames here are written through already.
    pub fn sync(&self) -> io::Result<()> {
        Ok(())
    }
}
