//! When a pinned file or folder last changed, for telling whether something is still what it was at an
//! earlier moment.

use std::os::raw::c_void;

use windows_sys::Win32::Storage::FileSystem::{
    FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx,
};
use windows_sys::Win32::System::IO::DeviceIoControl;

use super::Pinned;

/// FSCTL_READ_FILE_USN_DATA (winioctl.h).
const READ_FILE_USN_DATA: u32 = 0x0009_00EB;

impl Pinned {
    /// The object's change number: its newest entry in the volume's change journal (USN). The file
    /// system raises it on every write, permission, attribute, timestamp and name change, always
    /// above every number given out before, and no program can set it, so the larger of two is the
    /// later change. None where the volume keeps no journal. A folder's number does not move when
    /// something is added to or removed from it ([Pinned::times] does).
    pub fn change_number(&self) -> std::io::Result<Option<i64>> {
        // A record is 60 bytes (version 2) or 76 (version 3) and a name of up to 255 UTF-16 units.
        let mut record = [0u64; 128];
        let mut len = 0u32;
        // SAFETY: the handle is open; no input; record is a writable buffer of the given size.
        let ok = unsafe {
            DeviceIoControl(
                self.handle,
                READ_FILE_USN_DATA,
                std::ptr::null(),
                0,
                record.as_mut_ptr().cast::<c_void>(),
                std::mem::size_of_val(&record) as u32,
                &mut len,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        // RecordLength: u32, MajorVersion: u16, MinorVersion: u16, then two file ids of 8 bytes
        // (version 2) or 16 (version 3), then the number.
        let number = match (record[0] >> 32) as u16 {
            2 if len >= 32 => record[3],
            3 if len >= 48 => record[5],
            _ => 0,
        };
        Ok(i64::try_from(number).ok().filter(|number| *number > 0))
    }

    /// When the object was created and when anything about it (for a folder, also what it holds) last
    /// changed, in the file system's own units.
    pub fn times(&self) -> std::io::Result<(i64, i64)> {
        // SAFETY: an all-zero FILE_BASIC_INFO is valid.
        let mut info: FILE_BASIC_INFO = unsafe { std::mem::zeroed() };
        // SAFETY: the handle is open; info is a valid out pointer of the given size.
        let ok = unsafe {
            GetFileInformationByHandleEx(
                self.handle,
                FileBasicInfo,
                (&raw mut info).cast(),
                std::mem::size_of::<FILE_BASIC_INFO>() as u32,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((info.CreationTime, info.ChangeTime))
    }
}
