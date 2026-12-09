//! The `ALL APPLICATION PACKAGES` read and execute ACE on the cell helper binary.
use super::*;

pub(super) const SE_FILE_OBJECT: u32 = 1;
pub(super) const DACL_SECURITY_INFORMATION: u32 = 0x0000_0004;
pub(super) const GRANT_ACCESS: u32 = 1;
pub(super) const NO_INHERITANCE: u32 = 0;
pub(super) const TRUSTEE_IS_SID: u32 = 0;
pub(super) const TRUSTEE_IS_WELL_KNOWN_GROUP: u32 = 5;
pub(super) const GENERIC_READ: u32 = 0x8000_0000;
pub(super) const GENERIC_EXECUTE: u32 = 0x2000_0000;

#[repr(C)]
pub(super) struct TrusteeW {
    p_multiple_trustee: *mut core::ffi::c_void,
    multiple_trustee_operation: u32,
    trustee_form: u32,
    trustee_type: u32,
    ptstr_name: *mut core::ffi::c_void,
}

#[repr(C)]
pub(super) struct ExplicitAccessW {
    grf_access_permissions: u32,
    grf_access_mode: u32,
    grf_inheritance: u32,
    trustee: TrusteeW,
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn ConvertStringSidToSidW(string_sid: *const u16, sid: *mut PSID) -> i32;
    fn GetNamedSecurityInfoW(
        p_object_name: *const u16,
        object_type: u32,
        security_info: u32,
        ppsid_owner: *mut PSID,
        ppsid_group: *mut PSID,
        pp_dacl: *mut *mut core::ffi::c_void,
        pp_sacl: *mut *mut core::ffi::c_void,
        pp_security_descriptor: *mut *mut core::ffi::c_void,
    ) -> u32;
    fn SetEntriesInAclW(
        c_count_of_explicit_entries: u32,
        p_list_of_explicit_entries: *const ExplicitAccessW,
        old_acl: *mut core::ffi::c_void,
        new_acl: *mut *mut core::ffi::c_void,
    ) -> u32;
    fn SetNamedSecurityInfoW(
        p_object_name: *mut u16,
        object_type: u32,
        security_info: u32,
        psid_owner: PSID,
        psid_group: PSID,
        p_dacl: *mut core::ffi::c_void,
        p_sacl: *mut core::ffi::c_void,
    ) -> u32;
}
/// Verify `binary_path` resides in a dedicated cell subfolder (never granting ACE to
/// `%LOCALAPPDATA%\Goat2` root!) and apply/verify an `S-1-15-2-1` (`ALL APPLICATION PACKAGES`)
/// Read+Execute ACE on `binary_path` fail-closed.
pub fn ensure_cell_binary_ace(binary_path: &Path) -> io::Result<()> {
    if !binary_path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "cell helper binary does not exist",
        ));
    }
    let canonical = std::fs::canonicalize(binary_path)?;
    let parent = canonical.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "refusing to grant ACE: helper binary has no parent directory",
        )
    })?;
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let forbidden_root = std::fs::canonicalize(Path::new(&local_app_data).join("Goat2"))
            .unwrap_or_else(|_| Path::new(&local_app_data).join("Goat2"));
        if parent == forbidden_root || parent == Path::new(&local_app_data) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "refusing to grant ALL APPLICATION PACKAGES ACE at %LOCALAPPDATA%\\Goat2 root; helper must live in a dedicated subfolder",
            ));
        }
    }

    let sid_str = to_wide_nul(OsStr::new("S-1-15-2-1"));
    let mut aap_sid: PSID = ptr::null_mut();
    // SAFETY: valid NUL-terminated UTF-16 SID string and out pointer.
    if unsafe { ConvertStringSidToSidW(sid_str.as_ptr(), &mut aap_sid) } == 0 || aap_sid.is_null() {
        return Err(io::Error::last_os_error());
    }
    let _sid_guard = LocalMemGuard(aap_sid);

    let mut path_w = to_wide_nul(canonical.as_os_str());
    let mut old_dacl: *mut core::ffi::c_void = ptr::null_mut();
    let mut sd: *mut core::ffi::c_void = ptr::null_mut();
    // SAFETY: valid NUL-terminated path and out pointers.
    let status = unsafe {
        GetNamedSecurityInfoW(
            path_w.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut old_dacl,
            ptr::null_mut(),
            &mut sd,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _sd_guard = LocalMemGuard(sd);

    let ea = ExplicitAccessW {
        grf_access_permissions: GENERIC_READ | GENERIC_EXECUTE,
        grf_access_mode: GRANT_ACCESS,
        grf_inheritance: NO_INHERITANCE,
        trustee: TrusteeW {
            p_multiple_trustee: ptr::null_mut(),
            multiple_trustee_operation: 0,
            trustee_form: TRUSTEE_IS_SID,
            trustee_type: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstr_name: aap_sid,
        },
    };
    let mut new_dacl: *mut core::ffi::c_void = ptr::null_mut();
    // SAFETY: valid ExplicitAccessW and old_dacl pointer.
    let acl_status = unsafe { SetEntriesInAclW(1, &ea, old_dacl, &mut new_dacl) };
    if acl_status != 0 || new_dacl.is_null() {
        return Err(io::Error::from_raw_os_error(acl_status as i32));
    }
    let _acl_guard = LocalMemGuard(new_dacl);

    // SAFETY: valid path and newly constructed DACL.
    let set_status = unsafe {
        SetNamedSecurityInfoW(
            path_w.as_mut_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            new_dacl,
            ptr::null_mut(),
        )
    };
    if set_status != 0 {
        return Err(io::Error::from_raw_os_error(set_status as i32));
    }
    Ok(())
}
