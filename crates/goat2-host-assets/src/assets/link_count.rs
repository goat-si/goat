//! How many names (hard links) an open file has, for the home folder's rule in agent_files.rs.

use std::fs::File;

#[cfg(unix)]
pub(super) fn link_count(file: &File) -> std::io::Result<u64> {
    use std::os::unix::fs::MetadataExt;
    Ok(file.metadata()?.nlink())
}

#[cfg(windows)]
pub(super) fn link_count(file: &File) -> std::io::Result<u64> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandleEx(
            handle: *mut std::ffi::c_void,
            class: i32,
            info: *mut std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    // FILE_STANDARD_INFO: two 64-bit sizes, then the 32-bit number of links and two flags.
    const FILE_STANDARD_INFO: i32 = 1;
    let mut info = [0u64; 3];
    // SAFETY: the valid file handle is held throughout the call, and info has the 24 bytes of the structure.
    let read = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FILE_STANDARD_INFO,
            info.as_mut_ptr().cast(),
            std::mem::size_of_val(&info) as u32,
        )
    };
    if read == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(info[2] & u64::from(u32::MAX))
}

#[cfg(not(any(unix, windows)))]
pub(super) fn link_count(_file: &File) -> std::io::Result<u64> {
    Err(std::io::ErrorKind::Unsupported.into())
}
