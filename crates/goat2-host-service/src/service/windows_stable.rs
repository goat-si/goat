//! A stable path for the Windows scheduled task's goat2-host across updates (#4263).
//!
//! A task whose action names `<prefix>\versions\<v>\goat2-host.exe` has to be rewritten on every
//! update, and a standard-token updater cannot rewrite a task an administrator session registered
//! (its DACL gives the user read access only): DESKTOP-7ITA50E rolled back every unelevated update
//! that way (fuck-powershell case versioned-task-action-standard-token). The task therefore runs
//! `<prefix>\current\<unit>\goat2-host.exe`, where `<prefix>\current\<unit>` is a directory junction
//! to the active version folder. An update repoints the junction while no host runs for the data
//! directory and never touches the task.
//!
//! Why a junction: the version folder holds hc, goat2-pen, Node and the helpers, which the
//! host finds beside itself, and processes that outlive the host (the hc core) keep files of the old
//! folder open, so a folder copy swapped by rename could be refused. Repointing a junction moves no
//! file. Standard users may create junctions (symbolic links need a privilege or Developer Mode).
//! The reparse buffer carries the print name as well as the substitute name; with an empty print
//! name Win32 path lookups through the junction find nothing (fuck-powershell case
//! junction-empty-print-name).

use std::path::{Path, PathBuf};

/// Folder under the prefix holding each service's junction.
pub const CURRENT_DIR: &str = "current";
/// The host executable a Windows install runs.
pub const HOST_EXE: &str = "goat2-host.exe";

/// Where one data directory's service runs from inside a managed install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stable {
    /// The install prefix, canonical in its plain Win32 form.
    pub prefix: PathBuf,
    /// `<prefix>\current\<unit>`: the junction.
    pub link: PathBuf,
    /// `<prefix>\current\<unit>\goat2-host.exe`: the task's command.
    pub exe: PathBuf,
}

impl Stable {
    /// The stable path of `data_dir`'s service under `prefix` (already canonical and plain).
    pub fn new(prefix: &Path, data_dir: &Path) -> Self {
        let link = prefix.join(CURRENT_DIR).join(super::unit_base(data_dir));
        Self {
            prefix: prefix.to_path_buf(),
            exe: link.join(HOST_EXE),
            link,
        }
    }
}

/// The prefix and version folder of a managed `<prefix>\versions\<v>\goat2-host.exe`, by its
/// components alone (the caller passes a canonical path).
pub fn managed_parts(exe: &Path) -> Option<(PathBuf, PathBuf)> {
    if exe.file_name()? != HOST_EXE {
        return None;
    }
    let version = exe.parent()?;
    let versions = version.parent()?;
    if versions.file_name()? != "versions" || version.file_name()?.is_empty() {
        return None;
    }
    Some((versions.parent()?.to_path_buf(), version.to_path_buf()))
}

/// The folder the junction `link` points at; None when nothing is at `link`. Anything else at
/// `link` (a folder with anything in it, a file, a symbolic link, another reparse point) is an
/// error. An empty plain folder is None too: an older point() made the folder before it set the
/// reparse point, and a crash between the two left one behind (#4763); it holds nothing.
pub fn read(link: &Path) -> std::io::Result<Option<PathBuf>> {
    match std::fs::symlink_metadata(link) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(meta) if leftover_empty_folder(link, &meta)? => Ok(None),
        Ok(_) => imp::read(link).map(Some),
    }
}

/// Whether `link` is a plain (no reparse point) folder with nothing in it.
fn leftover_empty_folder(link: &Path, meta: &std::fs::Metadata) -> std::io::Result<bool> {
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT
        meta.file_attributes() & 0x400 != 0
    };
    #[cfg(not(windows))]
    let reparse = false;
    if !meta.is_dir() || meta.file_type().is_symlink() || reparse {
        return Ok(false);
    }
    Ok(std::fs::read_dir(link)?.next().is_none())
}

/// Point the junction `link` at `target` (an absolute plain folder path), creating it when
/// nothing is at `link`. An existing junction is repointed in place in one call; anything else at
/// `link` is refused. A new junction is made at a sibling temporary name and renamed onto `link`,
/// so no crash leaves a plain folder at `link`; an empty one an older build left is replaced.
pub fn point(link: &Path, target: &Path) -> std::io::Result<()> {
    if !target.is_absolute() {
        return Err(std::io::Error::other("junction target must be absolute"));
    }
    if read(link)?.is_some() {
        return imp::set(link, target);
    }
    let name = link
        .file_name()
        .ok_or_else(|| std::io::Error::other("junction path has no name"))?;
    let temp = link.with_file_name(format!(
        ".{}.new-{}",
        name.to_string_lossy(),
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir(&temp)?;
    let published = imp::set(&temp, target).and_then(|()| {
        // Only an empty plain folder (read answered None) may be in the way.
        if std::fs::symlink_metadata(link).is_ok() {
            std::fs::remove_dir(link)?;
        }
        std::fs::rename(&temp, link)
    });
    if published.is_err() {
        // RemoveDirectoryW on a junction removes the link only.
        let _ = std::fs::remove_dir(&temp);
    }
    published
}

/// Remove the junction `link` itself (never its target's contents); nothing at `link` is fine.
pub fn remove(link: &Path) -> std::io::Result<()> {
    match read(link)? {
        // An empty folder left behind (see [read]) goes too.
        None if std::fs::symlink_metadata(link).is_ok() => std::fs::remove_dir(link),
        None => Ok(()),
        // RemoveDirectoryW on a junction removes the link only.
        Some(_) => std::fs::remove_dir(link),
    }
}

/// The `REPARSE_DATA_BUFFER` of a mount point (junction) to `target`: header, substitute name
/// `\??\<target>`, NUL, print name `<target>`, NUL. Pure, tested on every OS.
pub fn mount_point_buffer(target: &str) -> std::io::Result<Vec<u8>> {
    let substitute: Vec<u16> = format!(r"\??\{target}").encode_utf16().collect();
    let print: Vec<u16> = target.encode_utf16().collect();
    let substitute_bytes = substitute.len() * 2;
    let print_bytes = print.len() * 2;
    // Mount point header (4 x u16) plus both names and their NULs.
    let data_len = 8 + substitute_bytes + 2 + print_bytes + 2;
    if data_len > 16 * 1024 - 8 {
        return Err(std::io::Error::other("junction target is too long"));
    }
    let u16_of = |n: usize| {
        u16::try_from(n).map_err(|_| std::io::Error::other("junction target is too long"))
    };
    let mut buffer = Vec::with_capacity(8 + data_len);
    buffer.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    buffer.extend(u16_of(data_len)?.to_le_bytes());
    buffer.extend(0u16.to_le_bytes());
    buffer.extend(0u16.to_le_bytes());
    buffer.extend(u16_of(substitute_bytes)?.to_le_bytes());
    buffer.extend(u16_of(substitute_bytes + 2)?.to_le_bytes());
    buffer.extend(u16_of(print_bytes)?.to_le_bytes());
    for unit in substitute.iter().chain(&[0]).chain(&print).chain(&[0]) {
        buffer.extend(unit.to_le_bytes());
    }
    Ok(buffer)
}

/// The target of a mount point reparse buffer, from its substitute name; any other tag or a
/// substitute name without the `\??\` prefix is an error. Pure, tested on every OS.
pub fn parse_mount_point(buffer: &[u8]) -> std::io::Result<PathBuf> {
    let invalid = || std::io::Error::other("not a junction");
    let u16_at = |at: usize| -> std::io::Result<usize> {
        buffer
            .get(at..at + 2)
            .map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
            .ok_or_else(invalid)
    };
    let tag = buffer
        .get(..4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(invalid)?;
    if tag != IO_REPARSE_TAG_MOUNT_POINT {
        return Err(invalid());
    }
    let (offset, len) = (u16_at(8)?, u16_at(10)?);
    let names = buffer.get(16..).ok_or_else(invalid)?;
    let bytes = names.get(offset..offset + len).ok_or_else(invalid)?;
    if len % 2 != 0 {
        return Err(invalid());
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    let name = String::from_utf16(&units).map_err(|_| invalid())?;
    let target = name.strip_prefix(r"\??\").ok_or_else(invalid)?;
    if target.is_empty() {
        return Err(invalid());
    }
    Ok(PathBuf::from(target))
}

const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;

#[cfg(windows)]
mod imp {
    use std::io;
    use std::os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    };
    use std::path::{Path, PathBuf};
    use windows_sys::Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::IO::DeviceIoControl,
    };

    // winioctl.h
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
    const MAXIMUM_REPARSE_DATA_BUFFER_SIZE: usize = 16 * 1024;

    /// The reparse point itself (never its target), opened for reading or writing.
    fn open(link: &Path, write: bool) -> io::Result<OwnedHandle> {
        let wide: Vec<u16> = link.as_os_str().encode_wide().chain([0]).collect();
        let access = if write {
            GENERIC_READ | GENERIC_WRITE
        } else {
            GENERIC_READ
        };
        // SAFETY: `wide` is NUL-terminated and outlives the call; null security attributes and
        // template are allowed.
        let handle = unsafe {
            CreateFileW(
                wide.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a valid handle that nothing else owns.
        Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
    }

    pub fn read(link: &Path) -> io::Result<PathBuf> {
        let handle = open(link, false)?;
        let mut buffer = vec![0u8; MAXIMUM_REPARSE_DATA_BUFFER_SIZE];
        let mut returned = 0u32;
        // SAFETY: the output buffer is writable for its whole length; no overlapped I/O.
        let ok = unsafe {
            DeviceIoControl(
                handle.as_raw_handle(),
                FSCTL_GET_REPARSE_POINT,
                std::ptr::null(),
                0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            // A folder or file without a reparse point (ERROR_NOT_A_REPARSE_POINT) is not ours.
            let error = io::Error::last_os_error();
            return Err(io::Error::other(format!("not a junction ({error})")));
        }
        buffer.truncate(returned as usize);
        super::parse_mount_point(&buffer)
    }

    pub fn set(link: &Path, target: &Path) -> io::Result<()> {
        let target = target
            .to_str()
            .ok_or_else(|| io::Error::other("junction target is not UTF-16 text"))?;
        if target.starts_with(r"\\") {
            return Err(io::Error::other(
                "junction target must be a local drive path",
            ));
        }
        let buffer = super::mount_point_buffer(target)?;
        let handle = open(link, true)?;
        let mut returned = 0u32;
        // SAFETY: the input buffer is readable for its whole length; no output, no overlapped I/O.
        let ok = unsafe {
            DeviceIoControl(
                handle.as_raw_handle(),
                FSCTL_SET_REPARSE_POINT,
                buffer.as_ptr().cast(),
                buffer.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use std::path::{Path, PathBuf};

    pub fn read(_: &Path) -> std::io::Result<PathBuf> {
        Err(std::io::Error::other("junctions exist on Windows only"))
    }
    pub fn set(_: &Path, _: &Path) -> std::io::Result<()> {
        Err(std::io::Error::other("junctions exist on Windows only"))
    }
}

#[cfg(test)]
#[path = "windows_stable_tests.rs"]
mod tests;
