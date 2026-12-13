//! Platform-specific public OS window-stack probes for G-06 (`window_stack.rs`).
//!
//! Strictly public OS APIs ONLY (REJ-06):
//! - macOS: public `CGWindowListCopyWindowInfo` + `CGPreflightScreenCaptureAccess` + `libproc`.
//! - Windows: public Win32 `EnumWindows` + `IsWindowVisible` + `IsIconic` + `DwmGetWindowAttribute(DWMWA_CLOAKED)`.
//! - Zero private SkyLight / CGS / SLPS / `_AXUIElementGetWindow` symbols.

#[cfg(target_os = "macos")]
pub(super) mod macos {
    use super::super::{LiveWindowRecord, Rect};
    use crate::cua::pid_ownership::is_host_owned_pid;
    use std::ffi::{CStr, c_char, c_void};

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
            cf_key(c"X"),
            cf_key(c"Y"),
            cf_key(c"Width"),
            cf_key(c"Height"),
        )
        else {
            return None;
        };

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
            let is_host_owned = is_host_owned_pid(pid);
            let z_order = records.len();
            records.push(LiveWindowRecord {
                window_id,
                pid,
                bundle_id: None,
                title,
                title_readable,
                bounds,
                layer,
                z_order,
                is_on_screen,
                alpha,
                is_host_owned,
            });
        }
        Some(records)
    }
}

#[cfg(target_os = "windows")]
pub(super) mod windows {
    use super::super::{LiveWindowRecord, Rect};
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

    unsafe extern "system" fn enum_callback(hwnd: isize, lparam: isize) -> i32 {
        // SAFETY: `lparam` points to our local `Vec<LiveWindowRecord>` for the duration of `EnumWindows`.
        let list = unsafe { &mut *(lparam as *mut Vec<LiveWindowRecord>) };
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
        let self_pid = std::process::id();
        let z_order = list.len();
        list.push(LiveWindowRecord {
            window_id: hwnd as usize as u64,
            pid,
            bundle_id: None,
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
        });
        1
    }

    pub(in crate::cua::desktop::window_stack) fn snapshot_live_windows()
    -> Option<Vec<LiveWindowRecord>> {
        let mut list: Vec<LiveWindowRecord> = Vec::new();
        // SAFETY: `EnumWindows` invokes `enum_callback` synchronously on the current thread.
        let ok = unsafe { EnumWindows(enum_callback, (&raw mut list) as isize) };
        (ok != 0).then_some(list)
    }
}
