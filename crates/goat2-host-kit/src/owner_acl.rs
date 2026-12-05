//! Windows: make a file or folder this user's alone and prove it (GOAT 2 Windows lane,
//! durable MCP keys). `make_staging_private` only grants this user and removes inheritance, so a
//! reopened folder keeps explicit grants for other accounts; here the whole DACL is replaced and
//! then read back, and any doubt is an error (callers fail closed).
//!
//! The check is pen's state.OwnerOnly rule as goat2-mesh applies it to the control socket
//! (`crates/goat2-mesh/src/pen/control_windows.rs` `owner_only`): the DACL exists, has at least
//! one ACE, and every ACE allows this process's user and nobody else (no SYSTEM, no
//! Administrators). On top of that the owner must be this user, since an owner keeps the right
//! to rewrite the DACL whatever it says.

use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::fs::MetadataExt as _;
use std::path::Path;

use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    GetNamedSecurityInfoW, SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_REVISION, AddAccessAllowedAceEx,
    CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetLengthSid,
    InitializeAcl, OBJECT_INHERIT_ACE, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
};

/// ACCESS_ALLOWED_ACE_TYPE (winnt.h).
const ACCESS_ALLOWED: u8 = 0;
/// FILE_ALL_ACCESS (winnt.h).
const FILE_ALL_ACCESS: u32 = 0x001F_01FF;
/// FILE_ATTRIBUTE_REPARSE_POINT (winnt.h): symlinks and junctions.
const REPARSE_POINT: u32 = 0x400;

/// Replace `path`'s owner and DACL with this user alone (a folder's single ACE is inherited by
/// what is created inside), then verify it with [is_owner_only]. An error when `path` is a
/// symlink or junction, when either step fails, or when the result is not owner-only.
pub fn make_owner_only(path: &Path) -> std::io::Result<()> {
    restrict(path)?;
    if !is_owner_only(path)? {
        return Err(std::io::Error::other(format!(
            "{} is not private to this user",
            path.display()
        )));
    }
    Ok(())
}

/// True when `path` is owned by this user and its DACL grants this user only (see the module
/// docs). A symlink or junction is never owner-only: its target is what would be checked.
pub fn is_owner_only(path: &Path) -> std::io::Result<bool> {
    if is_reparse_point(path)? {
        return Ok(false);
    }
    let user = TokenUser::current()?;
    let wide = wide(path);
    let mut owner: PSID = std::ptr::null_mut();
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: wide is NUL-terminated; the out pointers are valid; sd is freed below with
    // LocalFree, which also frees owner and dacl (they point into sd).
    let err = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(err as i32));
    }
    let verdict = (|| {
        // SAFETY: owner, when set, is a valid SID inside sd; user.sid() is valid while user lives.
        if owner.is_null() || unsafe { EqualSid(owner, user.sid()) } == 0 {
            return Ok(false);
        }
        // A missing DACL grants everyone everything.
        if dacl.is_null() {
            return Ok(false);
        }
        // SAFETY: dacl is a valid ACL inside sd, which lives until LocalFree below.
        let count = unsafe { (*dacl).AceCount };
        for i in 0..u32::from(count) {
            let mut ace: *mut core::ffi::c_void = std::ptr::null_mut();
            // SAFETY: i < AceCount; GetAce points ace into the ACL.
            if unsafe { GetAce(dacl, i, &mut ace) } == 0 {
                return Err(std::io::Error::last_os_error());
            }
            // SAFETY: every ACE starts with an ACE_HEADER; an ACCESS_ALLOWED one is an
            // ACCESS_ALLOWED_ACE whose SID starts at SidStart.
            let allowed_user = unsafe {
                (*ace.cast::<ACE_HEADER>()).AceType == ACCESS_ALLOWED
                    && EqualSid(
                        (&raw mut (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart).cast(),
                        user.sid(),
                    ) != 0
            };
            if !allowed_user {
                return Ok(false);
            }
        }
        Ok(count > 0)
    })();
    // SAFETY: sd was allocated by GetNamedSecurityInfoW for this call.
    unsafe { LocalFree(sd) };
    verdict
}

/// Set this user as owner and a protected DACL of one ACE: this user, full control (inherited
/// by files and folders made inside when `path` is a folder). Inherited and explicit entries for
/// anyone else are gone afterwards.
fn restrict(path: &Path) -> std::io::Result<()> {
    if is_reparse_point(path)? {
        return Err(std::io::Error::other(format!(
            "{} is a symlink or junction",
            path.display()
        )));
    }
    let is_dir = std::fs::symlink_metadata(path)?.is_dir();
    let user = TokenUser::current()?;
    // SAFETY: user.sid() is a valid SID while user lives.
    let sid_len = unsafe { GetLengthSid(user.sid()) };
    // ACL header + one ACCESS_ALLOWED_ACE whose SidStart (a u32) is replaced by the SID.
    let acl_len = (std::mem::size_of::<ACL>() + std::mem::size_of::<ACCESS_ALLOWED_ACE>()
        - std::mem::size_of::<u32>()) as u32
        + sid_len;
    let mut buf = vec![0u64; (acl_len as usize).div_ceil(8)];
    let acl = buf.as_mut_ptr().cast::<ACL>();
    // SAFETY: buf holds at least acl_len bytes, 8-byte aligned (ACL needs 4).
    if unsafe { InitializeAcl(acl, acl_len, ACL_REVISION) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let flags = if is_dir {
        OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE
    } else {
        0
    };
    // SAFETY: acl was initialised above with room for exactly this ACE; the SID is valid.
    if unsafe { AddAccessAllowedAceEx(acl, ACL_REVISION, flags, FILE_ALL_ACCESS, user.sid()) } == 0
    {
        return Err(std::io::Error::last_os_error());
    }
    let wide = wide(path);
    // SAFETY: wide is NUL-terminated; the SID and ACL stay valid for the call.
    let err = unsafe {
        SetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION
                | DACL_SECURITY_INFORMATION
                | PROTECTED_DACL_SECURITY_INFORMATION,
            user.sid(),
            std::ptr::null_mut(),
            acl,
            std::ptr::null(),
        )
    };
    if err != ERROR_SUCCESS {
        return Err(std::io::Error::from_raw_os_error(err as i32));
    }
    Ok(())
}

fn is_reparse_point(path: &Path) -> std::io::Result<bool> {
    let meta = std::fs::symlink_metadata(path)?;
    Ok(meta.file_type().is_symlink() || meta.file_attributes() & REPARSE_POINT != 0)
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

/// This process's TOKEN_USER, kept in an 8-byte aligned buffer (as goat2-mesh's pen control).
struct TokenUser {
    buf: Vec<u64>,
}

impl TokenUser {
    fn current() -> std::io::Result<TokenUser> {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::Security::{
            GetTokenInformation, TOKEN_QUERY, TokenUser as TokenUserClass,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: the pseudo handle of the current process needs no closing; token is closed below.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut len = 0u32;
        // SAFETY: a size query with no buffer; it fails with ERROR_INSUFFICIENT_BUFFER and sets len.
        unsafe { GetTokenInformation(token, TokenUserClass, std::ptr::null_mut(), 0, &mut len) };
        let mut buf = vec![0u64; (len as usize).div_ceil(8).max(1)];
        // SAFETY: buf holds at least len bytes.
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenUserClass,
                buf.as_mut_ptr().cast(),
                len,
                &mut len,
            )
        };
        let err = std::io::Error::last_os_error();
        // SAFETY: token came from OpenProcessToken above.
        unsafe { CloseHandle(token) };
        if ok == 0 {
            return Err(err);
        }
        Ok(TokenUser { buf })
    }

    fn sid(&self) -> PSID {
        // SAFETY: buf holds the TOKEN_USER GetTokenInformation wrote; its SID points into buf.
        unsafe {
            (*self
                .buf
                .as_ptr()
                .cast::<windows_sys::Win32::Security::TOKEN_USER>())
            .User
            .Sid
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Adds an explicit ACE for Everyone (S-1-1-0) with icacls, independent of this module.
    fn grant_everyone(path: &Path, inherit: bool) {
        let grant = if inherit {
            "*S-1-1-0:(OI)(CI)R"
        } else {
            "*S-1-1-0:R"
        };
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(["/grant", grant])
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls /grant failed");
    }

    #[test]
    fn an_extra_grant_for_another_account_is_removed_and_verified() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("keys");
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("db");
        std::fs::write(&file, b"x").unwrap();
        // A fresh temp folder inherits more than this user (SYSTEM, Administrators).
        assert!(!is_owner_only(&dir).unwrap());
        make_owner_only(&dir).unwrap();
        make_owner_only(&file).unwrap();
        assert!(is_owner_only(&dir).unwrap() && is_owner_only(&file).unwrap());
        // The reopened-folder case: explicit grants survive inheritance removal and must go.
        grant_everyone(&dir, true);
        grant_everyone(&file, false);
        assert!(!is_owner_only(&dir).unwrap(), "explicit grant not seen");
        assert!(!is_owner_only(&file).unwrap(), "explicit grant not seen");
        make_owner_only(&dir).unwrap();
        make_owner_only(&file).unwrap();
        assert!(is_owner_only(&dir).unwrap() && is_owner_only(&file).unwrap());
        // A file made inside inherits the folder's single ACE.
        let child = dir.join("child");
        std::fs::write(&child, b"y").unwrap();
        assert!(is_owner_only(&child).unwrap());
    }

    #[test]
    fn a_junction_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let link = root.path().join("link");
        let out = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&target)
            .output()
            .unwrap();
        assert!(out.status.success(), "mklink /J failed");
        make_owner_only(&target).unwrap();
        assert!(!is_owner_only(&link).unwrap());
        assert!(make_owner_only(&link).is_err());
    }
}
