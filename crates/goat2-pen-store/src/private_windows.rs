//! Windows privacy for the data home: one protected ACE for this process's user, inherited by new files and folders,
//! as `pen/internal/state/private_windows.go`. Mode bits protect nothing on Windows.

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GetNamedSecurityInfoW, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SET_ACCESS,
    SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAce,
    GetSecurityDescriptorControl, GetTokenInformation, NO_INHERITANCE, OBJECT_INHERIT_ACE,
    PROTECTED_DACL_SECURITY_INFORMATION, SE_DACL_PROTECTED, SUB_CONTAINERS_AND_OBJECTS_INHERIT,
    TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// winnt.h's `ACCESS_ALLOWED_ACE_TYPE` (0). windows-sys exposes it only behind the `Win32_System_SystemServices`
/// feature, which this crate does not enable; the ACE header stores it as a byte.
const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;

/// `FILE_ALL_ACCESS` (`STANDARD_RIGHTS_REQUIRED | SYNCHRONIZE | 0x1ff`): a specific mask, so an inheritable ACE stays
/// one ACE instead of splitting into an effective and an inherit-only one.
const FILE_ALL_ACCESS: u32 = 0x001F_01FF;

fn wide(p: &Path) -> Vec<u16> {
    p.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn win_err(code: u32) -> io::Error {
    io::Error::from_raw_os_error(code as i32)
}

/// This process's user SID, in its `TOKEN_USER` buffer.
struct UserSid {
    buf: Vec<u64>,
}

impl UserSid {
    fn current() -> io::Result<UserSid> {
        let mut token: HANDLE = null_mut();
        // SAFETY: GetCurrentProcess returns a pseudo-handle; OpenProcessToken writes a real handle we close below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0u32;
        // SAFETY: a size query with a null buffer; len receives the needed size.
        unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut len) };
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: buf holds at least len bytes, 8-aligned for TOKEN_USER.
        let ok = unsafe {
            GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len)
        };
        let err = io::Error::last_os_error();
        // SAFETY: token came from OpenProcessToken.
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(err);
        }
        Ok(UserSid { buf })
    }

    fn sid(&self) -> *mut c_void {
        // SAFETY: buf was filled by GetTokenInformation(TokenUser) and outlives the returned pointer's uses.
        unsafe { (*self.buf.as_ptr().cast::<TOKEN_USER>()).User.Sid }
    }
}

/// A security descriptor from `GetNamedSecurityInfoW`, freed on drop.
struct Descriptor {
    sd: *mut c_void,
    dacl: *mut ACL,
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        if !self.sd.is_null() {
            // SAFETY: sd was allocated by GetNamedSecurityInfoW with LocalAlloc.
            unsafe { LocalFree(self.sd) };
        }
    }
}

fn descriptor(p: &Path) -> io::Result<Descriptor> {
    let name = wide(p);
    let mut d = Descriptor {
        sd: null_mut(),
        dacl: null_mut(),
    };
    // SAFETY: name is NUL-terminated; the out pointers are valid.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut d.dacl,
            null_mut(),
            &mut d.sd,
        )
    };
    if rc != 0 {
        return Err(win_err(rc));
    }
    Ok(d)
}

/// `ownerOnly`: every ACE of `p` allows this user and nobody else (inheritable when `inherit`; a protected DACL when
/// `protected`).
fn owner_only_with(p: &Path, inherit: bool, protected: bool) -> io::Result<bool> {
    let d = descriptor(p)?;
    if protected {
        let mut control = 0u16;
        let mut rev = 0u32;
        // SAFETY: d.sd is a valid descriptor.
        if unsafe { GetSecurityDescriptorControl(d.sd, &mut control, &mut rev) } == 0 {
            return Err(io::Error::last_os_error());
        }
        if control & (SE_DACL_PROTECTED as u16) == 0 {
            return Ok(false);
        }
    }
    if d.dacl.is_null() {
        // A missing DACL grants everyone everything.
        return Ok(false);
    }
    let user = UserSid::current()?;
    // SAFETY: d.dacl points into d.sd, alive for this function.
    let count = unsafe { (*d.dacl).AceCount };
    let inherits = (OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE) as u8;
    for i in 0..u32::from(count) {
        let mut ace: *mut c_void = null_mut();
        // SAFETY: i < AceCount.
        if unsafe { GetAce(d.dacl, i, &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
        // SAFETY: GetAce returned a pointer to an ACE inside the DACL; SidStart begins its SID for an allowed ACE.
        let (typ, flags, sid) = unsafe {
            (
                (*ace).Header.AceType,
                (*ace).Header.AceFlags,
                std::ptr::addr_of_mut!((*ace).SidStart).cast::<c_void>(),
            )
        };
        // SAFETY: both SIDs are valid for this call.
        if typ != ACCESS_ALLOWED_ACE_TYPE || unsafe { EqualSid(sid, user.sid()) } == 0 {
            return Ok(false);
        }
        if inherit && flags & inherits != inherits {
            return Ok(false);
        }
    }
    Ok(count > 0)
}

/// `restrict`: replaces the DACL of `p` with one protected ACE for this user (inherited by new files and folders when
/// `inherit`), unless it already is exactly that.
fn restrict(p: &Path, inherit: bool) -> io::Result<()> {
    if owner_only_with(p, inherit, true).unwrap_or(false) {
        return Ok(());
    }
    let user = UserSid::current()?;
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_ALL_ACCESS,
        grfAccessMode: SET_ACCESS,
        grfInheritance: if inherit {
            SUB_CONTAINERS_AND_OBJECTS_INHERIT
        } else {
            NO_INHERITANCE
        },
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_USER,
            ptstrName: user.sid().cast(),
        },
    };
    let mut acl: *mut ACL = null_mut();
    // SAFETY: one valid entry; acl receives a LocalAlloc'd ACL freed below.
    let rc = unsafe { SetEntriesInAclW(1, &entry, null(), &mut acl) };
    if rc != 0 {
        return Err(win_err(rc));
    }
    let name = wide(p);
    // SAFETY: name is NUL-terminated; acl is valid.
    let rc = unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            acl,
            null(),
        )
    };
    // SAFETY: acl came from SetEntriesInAclW.
    unsafe { LocalFree(acl.cast()) };
    if rc != 0 {
        return Err(win_err(rc));
    }
    Ok(())
}

/// `RestrictDir`.
pub fn restrict_dir(d: &Path) -> io::Result<()> {
    restrict(d, true)
}

/// `RestrictFile`.
pub fn restrict_file(p: &Path) -> io::Result<()> {
    restrict(p, false)
}

/// `OwnerOnly`.
pub fn owner_only(p: &Path) -> io::Result<bool> {
    owner_only_with(p, false, false)
}
