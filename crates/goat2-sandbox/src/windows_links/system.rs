//! What the system itself answers, and the questions of the rest of the crate.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_NAME_OPENED, GetDriveTypeW,
    GetFinalPathNameByHandleW, QueryDosDeviceW, VOLUME_NAME_NT,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

use super::{
    Disk, Entry, LINK_UNREADABLE, Leads, NAME_UNCLEAR, NO_DRIVE_PATH, Refusal, Target, UNREADABLE,
    follow, read_link,
};
use crate::error::SandboxError;
use crate::windows_acl::wide;
use crate::windows_paths::unavailable_volume;

const FSCTL_GET_REPARSE_POINT: u32 = 0x0009_00A8;
/// MAXIMUM_REPARSE_DATA_BUFFER_SIZE.
const MAX_REPARSE_BYTES: usize = 16 * 1024;
/// The longest path Windows knows, in UTF-16 units.
const MAX_PATH_UNITS: usize = 32 * 1024;

const DANGLING: &str = "a link in the path leads to nothing";
/// The field of a path that names a program.
pub(crate) const PROGRAM: &str = "program";
const LOCKED: &str = "the path is on a locked drive";
/// What a launch drops when its drive is locked, and what only has to stay unseen.
const MAY_BE_LOCKED: [&str; 4] = ["read_paths", "write_paths", "scratch_paths", "masked_paths"];

struct System;

/// Open what is under the last name itself, and ask for no right on it.
fn open_itself(path: &str) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

fn text(units: &[u16]) -> io::Result<String> {
    String::from_utf16(units).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn reparse_data(path: &str) -> io::Result<Vec<u8>> {
    let link = open_itself(path)?;
    let mut data = vec![0u8; MAX_REPARSE_BYTES];
    let mut length = 0;
    // SAFETY: a live handle, no input, a buffer of the stated size and an out pointer.
    let done = unsafe {
        DeviceIoControl(
            link.as_raw_handle(),
            FSCTL_GET_REPARSE_POINT,
            null(),
            0,
            data.as_mut_ptr().cast(),
            data.len() as u32,
            &mut length,
            null_mut(),
        )
    };
    if done == 0 {
        return Err(io::Error::last_os_error());
    }
    data.truncate(length as usize);
    Ok(data)
}

impl Disk for System {
    fn device(&self, name: &str) -> io::Result<String> {
        let mut units = vec![0u16; MAX_PATH_UNITS];
        // SAFETY: a NUL-terminated name and a buffer of the stated size.
        let length = unsafe {
            QueryDosDeviceW(
                wide(name.as_ref()).as_ptr(),
                units.as_mut_ptr(),
                units.len() as u32,
            )
        };
        if length == 0 {
            return Err(io::Error::last_os_error());
        }
        // The first of several names is the one in force.
        text(units.split(|unit| *unit == 0).next().unwrap_or(&[]))
    }

    fn drive_type(&self, root: &str) -> u32 {
        // SAFETY: a NUL-terminated name.
        unsafe { GetDriveTypeW(wide(root.as_ref()).as_ptr()) }
    }

    fn look(&self, path: &str) -> io::Result<Entry> {
        // Rust says this of every reparse point that stands for another name.
        if std::fs::symlink_metadata(path)?.file_type().is_symlink() {
            return reparse_data(path).map(Entry::Link);
        }
        Ok(Entry::Plain)
    }

    fn device_path(&self, path: &str) -> io::Result<Option<String>> {
        let file = match open_itself(path) {
            Ok(file) => file,
            Err(error) => {
                let code = error.raw_os_error().map_or(0, i32::cast_unsigned);
                let closed = matches!(code, ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION);
                return if closed || unavailable_volume(code) {
                    Ok(None)
                } else {
                    Err(error)
                };
            }
        };
        let mut units = vec![0u16; MAX_PATH_UNITS];
        // SAFETY: a live handle and a buffer of the stated size.
        let length = unsafe {
            GetFinalPathNameByHandleW(
                file.as_raw_handle(),
                units.as_mut_ptr(),
                units.len() as u32,
                VOLUME_NAME_NT | FILE_NAME_OPENED,
            )
        } as usize;
        match units.get(..length) {
            Some(name) if length > 0 => text(name).map(Some),
            _ => Err(io::Error::last_os_error()),
        }
    }

    fn is_unavailable(&self, root: &str) -> bool {
        std::fs::metadata(root).is_err_and(|error| {
            error
                .raw_os_error()
                .is_some_and(|code| unavailable_volume(code.cast_unsigned()))
        })
    }
}

/// Where "raw" leads when a program of this computer opens it.
pub(crate) fn leads(raw: &str) -> Result<Leads, Refusal> {
    // The host hands over names that are no Unicode with this sign in them, and that would be another file.
    if raw.contains(char::REPLACEMENT_CHARACTER) {
        return Err(Refusal::Unclear(NAME_UNCLEAR));
    }
    if raw.starts_with(r"\\?\") {
        return follow(&System, raw);
    }
    // Text work only: the folder this process is in, "..", and what Windows drops at the end of names.
    let full = std::path::absolute(raw).ok();
    let full = full.as_deref().and_then(Path::to_str);
    follow(&System, full.ok_or(Refusal::Unclear(NO_DRIVE_PATH))?)
}

/// Why "raw" must not be used for "field". Where a program with a bare name is looked for is not said here.
pub(crate) fn refusal(field: &str, raw: &str) -> Option<&'static str> {
    if field == PROGRAM && !raw.contains(['/', '\\', ':']) {
        return None;
    }
    match leads(raw) {
        Ok(Leads::Here(_) | Leads::Missing(_)) => None,
        Ok(Leads::Locked) if MAY_BE_LOCKED.contains(&field) => None,
        Ok(Leads::Locked) => Some(LOCKED),
        Ok(Leads::Nowhere) => Some(DANGLING),
        Err(Refusal::Remote(reason) | Refusal::Unclear(reason)) => Some(reason),
    }
}

fn refused(path: &Path, reason: &'static str) -> SandboxError {
    SandboxError::InvalidPath {
        field: "path",
        path: path.to_string_lossy().into_owned(),
        reason,
    }
}

/// Where "path" leads, or the error that refuses it.
pub(crate) fn resolve(path: &Path) -> Result<Leads, SandboxError> {
    let raw = path.to_str().ok_or_else(|| refused(path, NAME_UNCLEAR))?;
    leads(raw).map_err(|refusal| match refusal {
        Refusal::Remote(reason) | Refusal::Unclear(reason) => refused(path, reason),
    })
}

/// The same for a path that has to lead somewhere.
pub(crate) fn resolve_whole(path: &Path) -> Result<Leads, SandboxError> {
    match resolve(path)? {
        Leads::Nowhere => Err(refused(path, DANGLING)),
        leads => Ok(leads),
    }
}

/// Where the link at "path" leads, as a path that can be walked on. The folders above it were looked at already.
pub(crate) fn link_target(path: &Path) -> Result<PathBuf, SandboxError> {
    let raw = path.to_str().ok_or_else(|| refused(path, NAME_UNCLEAR))?;
    match System.look(raw) {
        Ok(Entry::Link(data)) => match read_link(&data) {
            Ok(Target::Absolute { path, .. }) => Ok(PathBuf::from(path.text())),
            Ok(Target::Relative(target)) => Ok(PathBuf::from(target)),
            Err(Refusal::Remote(reason) | Refusal::Unclear(reason)) => Err(refused(path, reason)),
        },
        Ok(_) => Err(refused(path, LINK_UNREADABLE)),
        Err(_) => Err(refused(path, UNREADABLE)),
    }
}
