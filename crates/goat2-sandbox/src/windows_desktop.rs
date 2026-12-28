//! Lifetime of the private desktop used by a Windows launch.

use std::ffi::OsStr;
use std::mem::size_of_val;
use std::ptr::null;

use super::{SandboxError, failed, os_failed, wide};

/// A desktop belongs to the launcher's current station. An invisible service
/// or SSH station inherits its existing desktop and gets no interactive handles.
pub(super) struct Desktop {
    handle: windows_sys::Win32::System::StationsAndDesktops::HDESK,
    pub(super) path: Vec<u16>,
}

impl Desktop {
    pub(super) fn create() -> Result<Option<Self>, SandboxError> {
        use windows_sys::Win32::System::StationsAndDesktops::{
            CreateDesktopW, DESKTOP_CREATEWINDOW, GetProcessWindowStation,
            GetUserObjectInformationW, UOI_FLAGS, UOI_NAME, USEROBJECTFLAGS,
        };
        // SAFETY: The process owns the borrowed station handle. Both buffers
        // are writable for the byte lengths passed to the system.
        unsafe {
            let station = GetProcessWindowStation();
            if station.is_null() {
                return Ok(None);
            }
            let mut flags = USEROBJECTFLAGS::default();
            let mut needed = 0;
            if GetUserObjectInformationW(
                station,
                UOI_FLAGS,
                (&raw mut flags).cast(),
                size_of_val(&flags) as u32,
                &mut needed,
            ) == 0
            {
                return Err(os_failed("cannot query window station"));
            }
            if flags.dwFlags & 1 == 0 {
                return Ok(None);
            } // WSF_VISIBLE
            let mut buffer = [0u16; 256];
            if GetUserObjectInformationW(
                station,
                UOI_NAME,
                buffer.as_mut_ptr().cast(),
                size_of_val(&buffer) as u32,
                &mut needed,
            ) == 0
            {
                return Err(os_failed("cannot name window station"));
            }
            let end = buffer
                .iter()
                .position(|n| *n == 0)
                .ok_or_else(|| failed("invalid window station name"))?;
            let station = String::from_utf16(&buffer[..end])
                .map_err(|_| failed("invalid window station name"))?;
            let mut nonce = [0; 16];
            crate::egress_proxy::fill_random(&mut nonce)
                .map_err(|_| failed("cannot name private desktop"))?;
            let name = format!("goat-{:032x}", u128::from_le_bytes(nonce));
            let path = crate::windows_paths::desktop_path(Some(&station), &name)
                .ok_or_else(|| failed("empty window station name"))?;
            let handle = CreateDesktopW(
                wide(OsStr::new(&name)).as_ptr(),
                null(),
                null(),
                0,
                DESKTOP_CREATEWINDOW,
                null(),
            );
            if handle.is_null() {
                return Err(os_failed("cannot create private desktop"));
            }
            Ok(Some(Self {
                handle,
                path: wide(OsStr::new(&path)),
            }))
        }
    }
}
impl Drop for Desktop {
    fn drop(&mut self) {
        // SAFETY: the desktop is owned until the child has exited.
        unsafe { windows_sys::Win32::System::StationsAndDesktops::CloseDesktop(self.handle) };
    }
}
