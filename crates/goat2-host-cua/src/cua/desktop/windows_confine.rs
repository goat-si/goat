//! Windows confinement for desktop input and capture.
//!
//! A failed background pointer dispatch never promotes the window. Legacy GDI 32-bit captures
//! store a zero alpha byte for an opaque pixel; those bytes are forced to `0xFF` before the
//! picture is kept. Interaction lease directories must be readable by the current user only.

use serde_json::{Map, Value, json};

/// Codes whose failure must not become a foreground retry.
const POINTER_FAILURE_CODES: &[&str] = &["background_pointer_failed", "background_uipi_blocked"];

/// What to do after a background pointer dispatch fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerFailureAction {
    /// Do not promote. A later call may ask for headed delivery explicitly.
    FailClosed,
}

/// A failed background dispatch is never promoted, even when the caller may use headed delivery
/// on a later call.
pub fn after_background_pointer_failure(_explicit_headed: bool) -> PointerFailureAction {
    PointerFailureAction::FailClosed
}

/// Drop a driver's foreground escalation hint on a background pointer failure so nothing downstream
/// can treat the failure as permission to raise the window.
pub fn strip_silent_foreground_promotion(map: &mut Map<String, Value>) {
    let code = map.get("code").and_then(Value::as_str);
    if !code.is_some_and(|code| POINTER_FAILURE_CODES.contains(&code)) {
        return;
    }
    map.remove("escalation");
    map.insert("promotion".into(), json!("refused"));
    map.insert("headed_required".into(), Value::Bool(true));
}

/// True when every ACE names only `user_sid` and at least one ACE is present.
/// A null or empty DACL is not user-only.
pub fn aces_are_user_only(ace_sids: &[&[u8]], user_sid: &[u8]) -> bool {
    !ace_sids.is_empty() && ace_sids.iter().all(|sid| *sid == user_sid)
}

/// Force the alpha byte of a legacy GDI 32-bit `BI_RGB` bitmap to opaque `0xFF`.
/// Returns whether `bytes` was that kind of bitmap and was rewritten.
pub fn normalize_legacy_gdi_alpha(bytes: &mut [u8]) -> bool {
    if bytes.len() < 54 || bytes[0] != b'B' || bytes[1] != b'M' {
        return false;
    }
    let Ok(off_bytes) = bytes[10..14].try_into() else {
        return false;
    };
    let Ok(header_bytes) = bytes[14..18].try_into() else {
        return false;
    };
    let off = u32::from_le_bytes(off_bytes) as usize;
    let header = u32::from_le_bytes(header_bytes);
    if header < 40 || off > bytes.len() {
        return false;
    }
    let Ok(width_bytes) = bytes[18..22].try_into() else {
        return false;
    };
    let Ok(height_bytes) = bytes[22..26].try_into() else {
        return false;
    };
    let Ok(planes_bytes) = bytes[26..28].try_into() else {
        return false;
    };
    let Ok(bpp_bytes) = bytes[28..30].try_into() else {
        return false;
    };
    let Ok(comp_bytes) = bytes[30..34].try_into() else {
        return false;
    };
    let width = i32::from_le_bytes(width_bytes);
    let height = i32::from_le_bytes(height_bytes);
    let planes = u16::from_le_bytes(planes_bytes);
    let bpp = u16::from_le_bytes(bpp_bytes);
    let compression = u32::from_le_bytes(comp_bytes);
    if planes != 1 || bpp != 32 || compression != 0 || width <= 0 || height == 0 {
        return false;
    }
    let width = width as usize;
    let height = height.unsigned_abs() as usize;
    let Some(stride) = width.checked_mul(4) else {
        return false;
    };
    let Some(rows) = stride.checked_mul(height) else {
        return false;
    };
    let Some(end) = off.checked_add(rows) else {
        return false;
    };
    if end > bytes.len() {
        return false;
    }
    for row in 0..height {
        let start = off + row * stride;
        for px in 0..width {
            bytes[start + px * 4 + 3] = 0xFF;
        }
    }
    true
}

/// Pixel size of a legacy 32-bit GDI bitmap, after or before alpha normalization.
pub fn legacy_gdi_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 54 || bytes[0] != b'B' || bytes[1] != b'M' {
        return None;
    }
    let header = u32::from_le_bytes(bytes[14..18].try_into().ok()?);
    if header < 40 {
        return None;
    }
    let width = i32::from_le_bytes(bytes[18..22].try_into().ok()?);
    let height = i32::from_le_bytes(bytes[22..26].try_into().ok()?);
    let bpp = u16::from_le_bytes(bytes[28..30].try_into().ok()?);
    if width <= 0 || height == 0 || bpp != 32 {
        return None;
    }
    Some((width as u32, height.unsigned_abs()))
}

/// Force every 4th byte of a packed BGRA buffer to opaque `0xFF`.
pub fn normalize_bgra_alpha(bytes: &mut [u8]) -> bool {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(4) {
        return false;
    }
    for px in bytes.chunks_exact_mut(4) {
        px[3] = 0xFF;
    }
    true
}

#[cfg(windows)]
pub fn require_user_only_dacl(dir: &std::path::Path) -> std::io::Result<()> {
    let sids = read_dacl_sids(dir)?;
    let user = current_user_sid()?;
    let refs: Vec<&[u8]> = sids.iter().map(Vec::as_slice).collect();
    if aces_are_user_only(&refs, &user) {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "interaction lease directory DACL is not limited to the current user",
        ))
    }
}

#[cfg(windows)]
fn read_dacl_sids(dir: &std::path::Path) -> std::io::Result<Vec<Vec<u8>>> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn GetNamedSecurityInfoW(
            name: *const u16,
            object_type: u32,
            info: u32,
            owner: *mut *mut c_void,
            group: *mut *mut c_void,
            dacl: *mut *mut c_void,
            sacl: *mut *mut c_void,
            sd: *mut *mut c_void,
        ) -> u32;
        fn GetAclInformation(acl: *mut c_void, info: *mut c_void, len: u32, class: u32) -> i32;
        fn GetAce(acl: *mut c_void, index: u32, ace: *mut *mut c_void) -> i32;
        fn LocalFree(mem: *mut c_void) -> *mut c_void;
    }

    #[repr(C)]
    struct AclSize {
        ace_count: u32,
        bytes_in_use: u32,
        bytes_free: u32,
    }

    const SE_FILE_OBJECT: u32 = 1;
    const DACL_SECURITY_INFORMATION: u32 = 4;
    const ACL_SIZE_INFORMATION: u32 = 2;

    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut dacl: *mut c_void = std::ptr::null_mut();
    let mut sd: *mut c_void = std::ptr::null_mut();
    // SAFETY: wide is a NUL-terminated path; the API writes the DACL pointer into sd's allocation.
    let rc = unsafe {
        GetNamedSecurityInfoW(
            wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut dacl,
            std::ptr::null_mut(),
            &mut sd,
        )
    };
    if rc != 0 || sd.is_null() {
        return Err(std::io::Error::other("could not read the directory DACL"));
    }
    if dacl.is_null() {
        // SAFETY: sd came from GetNamedSecurityInfoW.
        unsafe { LocalFree(sd) };
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "interaction lease directory has a null DACL",
        ));
    }
    let mut size = AclSize {
        ace_count: 0,
        bytes_in_use: 0,
        bytes_free: 0,
    };
    // SAFETY: dacl is the DACL inside sd.
    let ok = unsafe {
        GetAclInformation(
            dacl,
            (&mut size as *mut AclSize).cast(),
            std::mem::size_of::<AclSize>() as u32,
            ACL_SIZE_INFORMATION,
        )
    };
    if ok == 0 {
        unsafe { LocalFree(sd) };
        return Err(std::io::Error::other("could not read DACL size"));
    }
    let mut sids = Vec::new();
    for index in 0..size.ace_count {
        let mut ace: *mut c_void = std::ptr::null_mut();
        // SAFETY: index is in range of the ACL.
        let got = unsafe { GetAce(dacl, index, &mut ace) };
        if got == 0 || ace.is_null() {
            unsafe { LocalFree(sd) };
            return Err(std::io::Error::other("could not read a DACL ACE"));
        }
        // ACCESS_ALLOWED_ACE / ACCESS_DENIED_ACE: header (4) + mask (4), then the SID.
        // SAFETY: GetAce returns an ACE inside the ACL allocation.
        let header = unsafe { std::slice::from_raw_parts(ace.cast::<u8>(), 8) };
        let ace_size = u16::from_le_bytes([header[2], header[3]]) as usize;
        if ace_size <= 8 {
            unsafe { LocalFree(sd) };
            return Err(std::io::Error::other("DACL ACE is too small"));
        }
        let sid = unsafe { std::slice::from_raw_parts(ace.cast::<u8>().add(8), ace_size - 8) };
        sids.push(sid.to_vec());
    }
    unsafe { LocalFree(sd) };
    Ok(sids)
}

#[cfg(windows)]
fn current_user_sid() -> std::io::Result<Vec<u8>> {
    use std::ffi::c_void;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn GetTokenInformation(
            token: *mut c_void,
            class: u32,
            info: *mut c_void,
            len: u32,
            ret: *mut u32,
        ) -> i32;
        fn GetLengthSid(sid: *mut c_void) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_USER: u32 = 1;
    let mut token: *mut c_void = std::ptr::null_mut();
    // SAFETY: GetCurrentProcess is the pseudo-handle; OpenProcessToken writes a real token.
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    if opened == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let mut need = 0_u32;
    unsafe { GetTokenInformation(token, TOKEN_USER, std::ptr::null_mut(), 0, &mut need) };
    let mut buf = vec![0_u8; need as usize];
    let ok =
        unsafe { GetTokenInformation(token, TOKEN_USER, buf.as_mut_ptr().cast(), need, &mut need) };
    if ok == 0 {
        unsafe { CloseHandle(token) };
        return Err(std::io::Error::last_os_error());
    }
    // TOKEN_USER starts with a pointer-sized SID pointer.
    let sid_ptr = unsafe { std::ptr::read_unaligned(buf.as_ptr().cast::<*mut c_void>()) };
    let len = unsafe { GetLengthSid(sid_ptr) } as usize;
    let sid = unsafe { std::slice::from_raw_parts(sid_ptr.cast::<u8>(), len) }.to_vec();
    unsafe { CloseHandle(token) };
    Ok(sid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_failure_never_promotes_and_strips_escalation() {
        assert_eq!(
            after_background_pointer_failure(true),
            PointerFailureAction::FailClosed
        );
        assert!(!aces_are_user_only(&[], b"user"));
        assert!(aces_are_user_only(&[b"user"], b"user"));
        assert!(!aces_are_user_only(&[b"user", b"other"], b"user"));
        let mut map = json!({"code": "background_pointer_failed", "escalation": {"recommended": "foreground"}});
        strip_silent_foreground_promotion(map.as_object_mut().unwrap());
        assert!(map.get("escalation").is_none());
        assert_eq!(map["promotion"], "refused");
        assert_eq!(map["headed_required"], true);
    }

    #[test]
    fn legacy_gdi_alpha_becomes_opaque() {
        let mut bmp = vec![0_u8; 58];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[10..14].copy_from_slice(&54_u32.to_le_bytes());
        bmp[14..18].copy_from_slice(&40_u32.to_le_bytes());
        bmp[18..22].copy_from_slice(&1_i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&1_i32.to_le_bytes());
        bmp[26..28].copy_from_slice(&1_u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&32_u16.to_le_bytes());
        bmp[54] = 1;
        bmp[55] = 2;
        bmp[56] = 3;
        bmp[57] = 0;
        assert!(normalize_legacy_gdi_alpha(&mut bmp));
        assert_eq!(bmp[57], 0xFF);
        assert_eq!(legacy_gdi_size(&bmp), Some((1, 1)));
        assert_eq!(&bmp[54..57], &[1, 2, 3]);
    }
}
