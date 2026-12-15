//! Inspect the opened object, never a reparse point's destination.
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_ID_INFO, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_STANDARD_INFO,
    FileDispositionInfo, FileIdInfo, FileStandardInfo, GetFileInformationByHandleEx,
    SetFileInformationByHandle,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FileId(u64, [u8; 16]);

fn inspect(file: &File) -> io::Result<(FileId, u32)> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("not a physical file"));
    }
    let mut id = FILE_ID_INFO::default();
    let mut info = FILE_STANDARD_INFO::default();
    // SAFETY: the live handle and both output buffers match their information classes.
    unsafe {
        if GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileIdInfo,
            (&raw mut id).cast(),
            size_of::<FILE_ID_INFO>() as u32,
        ) == 0
            || GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FileStandardInfo,
                (&raw mut info).cast(),
                size_of::<FILE_STANDARD_INFO>() as u32,
            ) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok((
        FileId(id.VolumeSerialNumber, id.FileId.Identifier),
        info.NumberOfLinks,
    ))
}

/// Keep the name pinned against rename/delete while the caller opens SQLite.
pub fn pin_unique(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        // Attribute-only opens do not participate in Windows share checks.
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if inspect(&file)?.1 != 1 {
        return Err(io::Error::other("linked file"));
    }
    Ok(file)
}

pub fn open_read(path: &Path) -> io::Result<(File, FileId, u32)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let (id, links) = inspect(&file)?;
    Ok((file, id, links))
}

/// Delete only by the inspected handle, so swapping the pathname cannot redirect removal.
pub fn remove_matching_second_link(path: &Path, target: FileId) -> io::Result<bool> {
    let file = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if inspect(&file)? != (target, 2) {
        return Ok(false);
    }
    let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the handle is live and the buffer matches FileDispositionInfo.
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const disposition).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(true)
}

#[test]
fn pin_blocks_replacement_only_while_held() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite");
    let moved = dir.path().join("moved");
    std::fs::write(&path, []).unwrap();
    let guard = pin_unique(&path).unwrap();
    assert!(std::fs::rename(&path, &moved).is_err());
    drop(guard);
    std::fs::rename(&path, &moved).unwrap();
}
