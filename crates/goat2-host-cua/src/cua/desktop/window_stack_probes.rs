//! Platform-specific public OS window-stack probes for G-06 (`window_stack.rs`).
//!
//! Strictly public OS APIs ONLY (REJ-06):
//! - macOS: public `CGWindowListCopyWindowInfo`, `CGPreflightScreenCaptureAccess`, `CFBundleCreate`,
//!   `CFBundleGetIdentifier`, and `libproc` (`inspect_live_pid`).
//! - Windows: public Win32 `EnumWindows`, `IsWindowVisible`, `IsIconic`,
//!   `DwmGetWindowAttribute(DWMWA_CLOAKED)`, `OpenProcess`, and `QueryFullProcessImageNameW`.
//! - Zero private SkyLight / CGS / SLPS / `_AXUIElementGetWindow` symbols.

#[cfg(target_os = "macos")]
pub(super) mod macos {
    use super::super::{LiveWindowRecord, Rect};
    use crate::cua::pid_ownership::{inspect_live_pid, is_host_owned_pid};
    use std::collections::HashMap;
    use std::ffi::{CStr, c_char, c_void};
    use std::path::Path;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRelease(cf: *const c_void);
        fn CFArrayGetCount(the_array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(the_array: *const c_void, idx: isize) -> *const c_void;
        fn CFDictionaryGetValue(the_dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFStringGetCString(
            the_string: *const c_void,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> bool;
        fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void)
        -> bool;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(boolean: *const c_void) -> bool;
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: *const c_void,
            buffer: *const u8,
            buf_len: isize,
            is_directory: bool,
        ) -> *const c_void;
        fn CFBundleCreate(allocator: *const c_void, bundle_url: *const c_void) -> *const c_void;
        fn CFBundleGetIdentifier(bundle: *const c_void) -> *const c_void;
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT64_TYPE: isize = 4;
    const K_CF_NUMBER_FLOAT64_TYPE: isize = 6;
    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
    const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;

    struct CfOwned(*const c_void);
    impl Drop for CfOwned {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: retained CoreFoundation object from Create/Copy.
                unsafe { CFRelease(self.0) };
            }
        }
    }

    fn cf_key(name: &CStr) -> Option<CfOwned> {
        // SAFETY: valid NUL-terminated ASCII C string.
        let ptr = unsafe {
            CFStringCreateWithCString(std::ptr::null(), name.as_ptr(), K_CF_STRING_ENCODING_UTF8)
        };
        (!ptr.is_null()).then_some(CfOwned(ptr))
    }

    fn cf_string_to_rust(val: *const c_void) -> Option<String> {
        if val.is_null() {
            return None;
        }
        let mut buf = [0u8; 1024];
        // SAFETY: writable stack buffer with exact capacity.
        let ok = unsafe {
            CFStringGetCString(
                val,
                buf.as_mut_ptr().cast::<c_char>(),
                buf.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        if !ok {
            return None;
        }
        let cstr = CStr::from_bytes_until_nul(&buf).ok()?;
        Some(cstr.to_string_lossy().into_owned())
    }

    fn dict_i64(dict: *const c_void, key: &CfOwned) -> Option<i64> {
        // SAFETY: valid CFDictionary and CFString key.
        let val = unsafe { CFDictionaryGetValue(dict, key.0) };
        if val.is_null() {
            return None;
        }
        let mut out: i64 = 0;
        // SAFETY: `out` matches `K_CF_NUMBER_SINT64_TYPE`.
        let ok = unsafe { CFNumberGetValue(val, K_CF_NUMBER_SINT64_TYPE, (&raw mut out).cast()) };
        ok.then_some(out)
    }

    fn dict_f64(dict: *const c_void, key: &CfOwned) -> Option<f64> {
        // SAFETY: valid CFDictionary and CFString key.
        let val = unsafe { CFDictionaryGetValue(dict, key.0) };
        if val.is_null() {
            return None;
        }
        let mut out: f64 = 0.0;
        // SAFETY: `out` matches `K_CF_NUMBER_FLOAT64_TYPE`.
        let ok = unsafe { CFNumberGetValue(val, K_CF_NUMBER_FLOAT64_TYPE, (&raw mut out).cast()) };
        (ok && out.is_finite()).then_some(out)
    }

    fn dict_bool(dict: *const c_void, key: &CfOwned) -> Option<bool> {
        // SAFETY: valid CFDictionary and CFString key.
        let val = unsafe { CFDictionaryGetValue(dict, key.0) };
        if val.is_null() {
            return None;
        }
        // SAFETY: checks CFTypeID before CFBooleanGetValue.
        let is_bool = unsafe { CFGetTypeID(val) == CFBooleanGetTypeID() };
        if is_bool {
            Some(unsafe { CFBooleanGetValue(val) })
        } else {
            dict_i64(dict, key).map(|n| n != 0)
        }
    }

    fn dict_string(dict: *const c_void, key: &CfOwned) -> Option<String> {
        // SAFETY: valid CFDictionary and CFString key.
        let val = unsafe { CFDictionaryGetValue(dict, key.0) };
        cf_string_to_rust(val)
    }

    /// Resolves a macOS bundle identifier from an executable path using strictly public
    /// CoreFoundation (`CFBundleCreate` + `CFBundleGetIdentifier`).
    pub(in crate::cua::desktop::window_stack) fn resolve_bundle_id_from_exe_path(
        exe_path: &Path,
    ) -> Option<String> {
        for ancestor in exe_path.ancestors() {
            let ext = ancestor.extension().and_then(|e| e.to_str());
            if !matches!(ext, Some("app" | "bundle" | "xpc" | "appex")) {
                continue;
            }
            let bytes = ancestor.as_os_str().as_encoded_bytes();
            if bytes.is_empty() {
                continue;
            }
            // SAFETY: public CoreFoundation file URL + bundle lookup, released via `CfOwned`.
            let url_ptr = unsafe {
                CFURLCreateFromFileSystemRepresentation(
                    std::ptr::null(),
                    bytes.as_ptr(),
                    bytes.len() as isize,
                    true,
                )
            };
            if url_ptr.is_null() {
                continue;
            }
            let url = CfOwned(url_ptr);
            let bundle_ptr = unsafe { CFBundleCreate(std::ptr::null(), url.0) };
            if bundle_ptr.is_null() {
                continue;
            }
            let bundle = CfOwned(bundle_ptr);
            let ident_ptr = unsafe { CFBundleGetIdentifier(bundle.0) };
            if let Some(id) = cf_string_to_rust(ident_ptr)
                && !id.is_empty()
            {
                return Some(id);
            }
        }
        None
    }

    fn fallback_bundle_from_owner_name(owner: &str) -> Option<String> {
        match owner {
            "SecurityAgent" => Some("com.apple.SecurityAgent".to_owned()),
            "loginwindow" => Some("com.apple.loginwindow".to_owned()),
            "UserNotificationCenter" => Some("com.apple.UserNotificationCenter".to_owned()),
            "CoreServicesUIAgent" => Some("com.apple.CoreServicesUIAgent".to_owned()),
            "Keychain Access" => Some("com.apple.keychainaccess".to_owned()),
            "Safari" => Some("com.apple.Safari".to_owned()),
            "Google Chrome" => Some("com.google.Chrome".to_owned()),
            "Firefox" => Some("org.mozilla.firefox".to_owned()),
            "Arc" => Some("company.thebrowser.Browser".to_owned()),
            "Brave Browser" => Some("com.brave.Browser".to_owned()),
            "Microsoft Edge" => Some("com.microsoft.edgemac".to_owned()),
            "1Password" => Some("com.1password.1password".to_owned()),
            _ => None,
        }
    }

    fn is_goat_overlay_bundle(bundle_id: Option<&str>, is_host_owned: bool) -> bool {
        is_host_owned
            && bundle_id.is_some_and(|b| {
                matches!(
                    b.to_ascii_lowercase().as_str(),
                    "si.goat.goat2.computer-use"
                        | "si.goat.goat2.dev.computer-use"
                        | "si.goat.goat2.nightly.computer-use"
                )
            })
    }

    #[derive(Clone)]
    struct CachedPidMeta {
        is_host_owned: bool,
        bundle_id: Option<String>,
        is_goat_overlay: bool,
    }

    pub(in crate::cua::desktop::window_stack) fn snapshot_live_windows()
    -> Option<Vec<LiveWindowRecord>> {
        // SAFETY: strictly public CoreGraphics preflight + window list query (zero private SPI).
        let title_readable = unsafe { CGPreflightScreenCaptureAccess() };
        let arr_ptr = unsafe {
            CGWindowListCopyWindowInfo(
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
                0,
            )
        };
        if arr_ptr.is_null() {
            return None;
        }
        let arr = CfOwned(arr_ptr);
        let (
            Some(k_num),
            Some(k_pid),
            Some(k_layer),
            Some(k_alpha),
            Some(k_bounds),
            Some(k_onscreen),
            Some(k_name),
            Some(k_owner),
            Some(k_x),
            Some(k_y),
            Some(k_w),
            Some(k_h),
        ) = (
            cf_key(c"kCGWindowNumber"),
            cf_key(c"kCGWindowOwnerPID"),
            cf_key(c"kCGWindowLayer"),
            cf_key(c"kCGWindowAlpha"),
            cf_key(c"kCGWindowBounds"),
            cf_key(c"kCGWindowIsOnscreen"),
            cf_key(c"kCGWindowName"),
            cf_key(c"kCGWindowOwnerName"),
            cf_key(c"X"),
            cf_key(c"Y"),
            cf_key(c"Width"),
            cf_key(c"Height"),
        )
        else {
            return None;
        };

        // Cache per-PID host ownership & bundle ID once per snapshot to avoid redundant syscalls.
        let mut pid_cache: HashMap<u32, CachedPidMeta> = HashMap::new();

        // SAFETY: `arr.0` is a valid CFArrayRef.
        let count = unsafe { CFArrayGetCount(arr.0) };
        let mut records = Vec::with_capacity(usize::try_from(count).unwrap_or(0));
        for i in 0..count {
            // SAFETY: `0 <= i < count`.
            let dict = unsafe { CFArrayGetValueAtIndex(arr.0, i) };
            if dict.is_null() {
                continue;
            }
            let Some(window_id) = dict_i64(dict, &k_num)
                .and_then(|n| u64::try_from(n).ok())
                .filter(|&id| id > 0)
            else {
                continue;
            };
            let Some(pid) = dict_i64(dict, &k_pid).and_then(|n| u32::try_from(n).ok()) else {
                continue;
            };
            let layer = dict_i64(dict, &k_layer)
                .and_then(|n| i32::try_from(n).ok())
                .unwrap_or(0);
            let alpha = dict_f64(dict, &k_alpha).unwrap_or(1.0);
            let is_on_screen = dict_bool(dict, &k_onscreen).unwrap_or(true);
            // SAFETY: valid CFDictionary lookup.
            let bounds_dict = unsafe { CFDictionaryGetValue(dict, k_bounds.0) };
            let bounds = if bounds_dict.is_null() {
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                }
            } else {
                Rect {
                    x: dict_f64(bounds_dict, &k_x).unwrap_or(0.0),
                    y: dict_f64(bounds_dict, &k_y).unwrap_or(0.0),
                    w: dict_f64(bounds_dict, &k_w).unwrap_or(0.0),
                    h: dict_f64(bounds_dict, &k_h).unwrap_or(0.0),
                }
            };
            let title = if title_readable {
                dict_string(dict, &k_name)
            } else {
                None
            };
            let meta = pid_cache
                .entry(pid)
                .or_insert_with(|| {
                    let is_host_owned = is_host_owned_pid(pid);
                    let bundle_id = inspect_live_pid(pid)
                        .and_then(|id| id.executable_path)
                        .and_then(|p| resolve_bundle_id_from_exe_path(Path::new(&p)))
                        .or_else(|| {
                            dict_string(dict, &k_owner)
                                .as_deref()
                                .and_then(fallback_bundle_from_owner_name)
                        });
                    let is_goat_overlay =
                        is_goat_overlay_bundle(bundle_id.as_deref(), is_host_owned);
                    CachedPidMeta {
                        is_host_owned,
                        bundle_id,
                        is_goat_overlay,
                    }
                })
                .clone();
            let z_order = records.len();
            records.push(LiveWindowRecord {
                window_id,
                pid,
                bundle_id: meta.bundle_id,
                title,
                title_readable,
                bounds,
                layer,
                z_order,
                is_on_screen,
                alpha,
                is_host_owned: meta.is_host_owned,
                is_goat_overlay: meta.is_goat_overlay,
            });
        }
        Some(records)
    }
}

#[cfg(target_os = "windows")]
pub(super) mod windows {
    use super::super::{LiveWindowRecord, Rect};
    use std::collections::HashMap;
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Default, Clone, Copy)]
    struct WinRect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    const DWMWA_CLOAKED: u32 = 14;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumWindows(cb: unsafe extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn IsIconic(hwnd: isize) -> i32;
        fn GetWindowRect(hwnd: isize, rect: *mut WinRect) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn GetWindowTextW(hwnd: isize, buf: *mut u16, max_count: i32) -> i32;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmGetWindowAttribute(
            hwnd: isize,
            attribute: u32,
            pv_attribute: *mut c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn QueryFullProcessImageNameW(
            process: *mut c_void,
            flags: u32,
            exe_name: *mut u16,
            size: *mut u32,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn resolve_exe_basename(pid: u32) -> Option<String> {
        if pid == 0 {
            return None;
        }
        // SAFETY: public Win32 limited process image name query; handle always closed.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &raw mut len) };
        unsafe { CloseHandle(handle) };
        if ok == 0 || len == 0 {
            return None;
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_ascii_lowercase())
    }

    struct EnumState {
        list: Vec<LiveWindowRecord>,
        pid_cache: HashMap<u32, Option<String>>,
    }

    unsafe extern "system" fn enum_callback(hwnd: isize, lparam: isize) -> i32 {
        // SAFETY: `lparam` points to our local `EnumState` for the duration of `EnumWindows`.
        let state = unsafe { &mut *(lparam as *mut EnumState) };
        // SAFETY: public Win32 visibility & iconic checks.
        if unsafe { IsWindowVisible(hwnd) } == 0 || unsafe { IsIconic(hwnd) } != 0 {
            return 1;
        }
        // Filter cloaked windows (other virtual desktops, suspended UWP apps) via public DWM API.
        let mut cloaked: u32 = 0;
        let hr = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&raw mut cloaked).cast::<c_void>(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        if hr == 0 && cloaked != 0 {
            return 1;
        }
        let mut rect = WinRect::default();
        if unsafe { GetWindowRect(hwnd, &raw mut rect) } == 0 {
            return 1;
        }
        let w = f64::from(rect.right.saturating_sub(rect.left));
        let h = f64::from(rect.bottom.saturating_sub(rect.top));
        if w <= 0.0 || h <= 0.0 {
            return 1;
        }
        let mut pid: u32 = 0;
        let _ = unsafe { GetWindowThreadProcessId(hwnd, &raw mut pid) };
        let mut title_buf = [0u16; 256];
        let len = unsafe { GetWindowTextW(hwnd, title_buf.as_mut_ptr(), title_buf.len() as i32) };
        let title = if len > 0 {
            Some(String::from_utf16_lossy(&title_buf[..len as usize]))
        } else {
            None
        };
        let bundle_id = state
            .pid_cache
            .entry(pid)
            .or_insert_with(|| resolve_exe_basename(pid))
            .clone();
        let self_pid = std::process::id();
        let z_order = state.list.len();
        state.list.push(LiveWindowRecord {
            window_id: hwnd as usize as u64,
            pid,
            bundle_id,
            title,
            title_readable: true,
            bounds: Rect {
                x: f64::from(rect.left),
                y: f64::from(rect.top),
                w,
                h,
            },
            layer: 0,
            z_order,
            is_on_screen: true,
            alpha: 1.0,
            is_host_owned: pid == self_pid,
            is_goat_overlay: false,
        });
        1
    }

    pub(in crate::cua::desktop::window_stack) fn snapshot_live_windows()
    -> Option<Vec<LiveWindowRecord>> {
        let mut state = EnumState {
            list: Vec::new(),
            pid_cache: HashMap::new(),
        };
        // SAFETY: `EnumWindows` invokes `enum_callback` synchronously on the current thread.
        let ok = unsafe { EnumWindows(enum_callback, (&raw mut state) as isize) };
        (ok != 0).then_some(state.list)
    }
}
