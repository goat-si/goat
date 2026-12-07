//! File and volume identity: which file `goat.jsonl` is (inode, generation, Windows file id) and
//! which data-dir volumes the store refuses.

use super::*;

/// Unique keys for slots' append handles (see [Slot::log_key]).
pub(super) static NEXT_LOG_KEY: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Identity of an open file. Each platform builds only its own variants, and identities compare
/// only within one variant (derived PartialEq): a value from another scheme is never "the same".
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FileId {
    /// Unix: device and inode, from fstat of the open handle, plus what tells a new file from the
    /// one it replaced when the file system hands the freed inode number out again (ext4 does so
    /// at once, fuck-powershell case ext4-inode-reuse): the birth time (statx, None where the
    /// file system does not record it) and on Linux the inode generation (FS_IOC_GETVERSION, None
    /// where the file system does not answer it). Neither changes when the store appends, and a
    /// value missing on one side and present on the other never compares equal. Where a file
    /// system offers neither, only device and inode remain, as before.
    Unix {
        dev: u64,
        ino: u64,
        birth: Option<(u64, u32)>,
        generation: Option<u32>,
    },
    /// Windows `FileIdInfo`: 64-bit volume serial number and 128-bit file id (unique on NTFS
    /// and ReFS).
    WinIdInfo { serial: u64, id: u128 },
    /// Windows, NTFS only, where `FileIdInfo` is unsupported: 32-bit volume serial number and
    /// 64-bit file index (unique on NTFS; Microsoft documents it as not unique on ReFS).
    WinNtfsIndex { serial: u32, index: u64 },
}

/// Why `GetFileInformationByHandleEx(FileIdInfo)` gave no answer.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FileIdInfoError {
    /// The file system does not implement the class (invalid parameter / function, not
    /// supported).
    Unsupported,
    /// Any other error, possibly transient.
    Failed,
}

/// Identity of the open handle `file` at `path`; `meta` must come from `file.metadata()`.
/// Unix reads device and inode from `meta` (fstat of the same handle). Windows asks the handle
/// itself (see [windows_identity]) and trusts it only on a local NTFS or ReFS drive. None when the
/// identity cannot be read with certainty: the store then refuses to append and the recovery check
/// refuses (see [Store::writer] and `check_recovery_head`).
pub(super) fn file_id(file: &File, meta: &std::fs::Metadata, path: &Path) -> Option<FileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Some(FileId::Unix {
            dev: meta.dev(),
            ino: meta.ino(),
            birth: meta
                .created()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| (d.as_secs(), d.subsec_nanos())),
            generation: inode_generation(file),
        })
    }
    #[cfg(windows)]
    {
        let _ = meta;
        windows_file_id(file, path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, meta, path);
        None
    }
}

/// The inode generation of the open handle (ext4, XFS, Btrfs and others answer
/// FS_IOC_GETVERSION). A file system hands a reused inode number a new generation, so this tells
/// a recreated file from the one it replaced. None where the file system does not answer.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn inode_generation(file: &File) -> Option<u32> {
    use std::os::fd::AsRawFd;
    // The kernel writes an int (ext4, XFS and Btrfs all put_user an int to the argument).
    let mut generation: libc::c_int = 0;
    // SAFETY: the descriptor is open for the call's duration and the argument points to an int
    // the kernel may write.
    let rc = unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            libc::FS_IOC_GETVERSION,
            &mut generation as *mut libc::c_int,
        )
    };
    (rc == 0).then_some(generation as u32)
}
#[cfg(all(unix, not(any(target_os = "linux", target_os = "android"))))]
pub(super) fn inode_generation(_file: &File) -> Option<u32> {
    None
}

/// The Windows identity from the handle's answers (pure, so tests can inject them). `fs_name` is
/// the file system of a LOCAL volume (None for a network drive, or when it cannot be read).
/// Trusted only on NTFS and ReFS: `FileIdInfo` there; the 64-bit file index only on NTFS when
/// `FileIdInfo` is unsupported. Everything else is None: FAT/exFAT and network shares (where
/// Microsoft documents that file ids may change), unknown file systems, and a failed
/// `FileIdInfo` lookup on a volume that has it (never a silent switch to the index). With None
/// the store fails closed: thread writes on such a volume are refused with a message that names
/// the volume and asks to move the data folder (GOAT2_DATA_DIR / --data-dir) to an NTFS or ReFS
/// drive, instead of risking a write to a file it cannot prove is its own.
#[allow(dead_code)]
pub(super) fn windows_identity(
    file_id_info: std::result::Result<(u64, u128), FileIdInfoError>,
    fs_name: impl FnOnce() -> Option<String>,
    file_index: impl FnOnce() -> Option<(u32, u64)>,
) -> Option<FileId> {
    let fs = fs_name();
    match (fs.as_deref(), file_id_info) {
        (Some("NTFS" | "ReFS"), Ok((serial, id))) => Some(FileId::WinIdInfo { serial, id }),
        (Some("NTFS"), Err(FileIdInfoError::Unsupported)) => {
            file_index().map(|(serial, index)| FileId::WinNtfsIndex { serial, index })
        }
        _ => None,
    }
}

/// What about a Windows data folder's volume keeps the store from trusting file ids, in words for
/// the person; None for a local NTFS or ReFS drive. `remote`: the drive is a network drive (None:
/// its type could not be read); `fs`: the file system name the volume reports.
#[allow(dead_code)]
pub(super) fn unsupported_volume_kind(remote: Option<bool>, fs: Option<&str>) -> Option<String> {
    match (remote, fs) {
        (Some(true), _) => Some("a network share".into()),
        (None, _) => Some("a drive whose type could not be read".into()),
        (Some(false), Some("NTFS" | "ReFS")) => None,
        (Some(false), None | Some("")) => {
            Some("a volume whose file system could not be read".into())
        }
        (Some(false), Some(fs)) => {
            let article = if fs.starts_with(['a', 'e', 'i', 'o', 'u', 'A', 'E', 'I', 'O', 'U']) {
                "an"
            } else {
                "a"
            };
            Some(format!("{article} {fs} volume"))
        }
    }
}

/// The person-facing text for a data folder on `kind` (see [unsupported_volume_kind]).
pub(super) fn volume_problem_message(kind: &str) -> String {
    format!(
        "the GOAT 2 data folder is on {kind}, and on Windows it must be on a local NTFS or ReFS \
         drive (this volume gives no file identity the store can trust): move the data folder to \
         an NTFS or ReFS drive and point GOAT2_DATA_DIR (or goat2-host --data-dir) at it"
    )
}

/// A data folder the store cannot keep safely (Windows: not on a local NTFS or ReFS drive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeProblem {
    /// The volume in words, e.g. "an exFAT volume", "a network share".
    pub kind: String,
    /// What the person should do, naming GOAT2_DATA_DIR / --data-dir.
    pub message: String,
}

/// Checks the volume of an existing folder (the data dir). Always None off Windows.
pub fn data_dir_volume_problem(dir: &Path) -> Option<VolumeProblem> {
    #[cfg(windows)]
    {
        let (remote, fs) = windows_volume_of_path(dir);
        unsupported_volume_kind(remote, fs.as_deref()).map(|kind| VolumeProblem {
            message: volume_problem_message(&kind),
            kind,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        None
    }
}

/// (is a network drive, file system name) of the volume holding `path`; None where unreadable.
#[cfg(windows)]
pub(super) fn windows_volume_of_path(path: &Path) -> (Option<bool>, Option<String>) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
    };
    // GetDriveTypeW results (WindowsProgramming): unknown, no root dir, remote.
    const DRIVE_UNKNOWN: u32 = 0;
    const DRIVE_NO_ROOT_DIR: u32 = 1;
    const DRIVE_REMOTE: u32 = 4;

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut root = vec![0u16; wide.len().max(261) + 1];
    // SAFETY: `wide` is NUL-terminated; `root` is writable for the length passed.
    let ok = unsafe { GetVolumePathNameW(wide.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
    if ok == 0 {
        return (None, None);
    }
    // SAFETY: `root` holds a NUL-terminated volume path written above.
    let remote = match unsafe { GetDriveTypeW(root.as_ptr()) } {
        DRIVE_UNKNOWN | DRIVE_NO_ROOT_DIR => None,
        DRIVE_REMOTE => Some(true),
        _ => Some(false),
    };
    let mut name = [0u16; 261];
    // SAFETY: `root` is NUL-terminated; every optional out pointer is null (not wanted) and
    // `name` is writable for the length passed.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    let fs = (ok != 0).then(|| {
        let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        String::from_utf16_lossy(&name[..end])
    });
    (remote, fs)
}

#[cfg(windows)]
pub(super) fn windows_file_id(file: &File, path: &Path) -> Option<FileId> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{
        ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ID_128, FILE_ID_INFO, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
    };

    let handle = file.as_raw_handle();
    let mut info = FILE_ID_INFO {
        VolumeSerialNumber: 0,
        FileId: FILE_ID_128 {
            Identifier: [0; 16],
        },
    };
    // SAFETY: `handle` is the open handle owned by `file`, alive for this call; `info` is a
    // writable FILE_ID_INFO and the size passed is its size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            (&raw mut info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    let file_id_info = if ok != 0 {
        Ok((
            info.VolumeSerialNumber,
            u128::from_le_bytes(info.FileId.Identifier),
        ))
    } else {
        let code = std::io::Error::last_os_error()
            .raw_os_error()
            .map(|c| c as u32);
        match code {
            Some(ERROR_INVALID_PARAMETER | ERROR_INVALID_FUNCTION | ERROR_NOT_SUPPORTED) => {
                Err(FileIdInfoError::Unsupported)
            }
            _ => Err(FileIdInfoError::Failed),
        }
    };
    // The file system of the handle's volume, only when the path's drive is local: a network
    // share reports its server's file system (often NTFS) but gives no stable ids.
    let fs_name = || {
        let (remote, _) = windows_volume_of_path(path);
        if remote != Some(false) {
            return None;
        }
        let mut name = [0u16; 261];
        // SAFETY: `handle` is open; every optional out pointer is null (not wanted) and `name`
        // is writable for the length passed.
        let ok = unsafe {
            GetVolumeInformationByHandleW(
                handle,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            )
        };
        (ok != 0).then(|| {
            let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
            String::from_utf16_lossy(&name[..end])
        })
    };
    let file_index = || {
        // SAFETY: an all-zero BY_HANDLE_FILE_INFORMATION is valid (integers and FILETIMEs only).
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: `handle` is the open handle owned by `file`; `info` is writable.
        let ok = unsafe { GetFileInformationByHandle(handle, &raw mut info) };
        (ok != 0).then(|| {
            (
                info.dwVolumeSerialNumber,
                (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
            )
        })
    };
    windows_identity(file_id_info, fs_name, file_index)
}
