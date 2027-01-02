//! macOS SystemConfiguration + CFNetwork PAC/WPAD auto-proxy evaluation.
//!
//! Reads the active dynamic store proxy dictionary via `SCDynamicStoreCopyProxies`, queries
//! `CFNetworkCopyProxiesForURL`, and evaluates PAC scripts or PAC URLs with a bounded
//! `CFRunLoopRunInMode` deadline so hung corporate PAC endpoints fail cleanly.

use super::pac::PacError;
use std::ffi::{c_char, c_void};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type CF = *const c_void;
const CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const CF_NUMBER_SINT64_TYPE: isize = 4;

#[repr(C)]
struct CFStreamClientContext {
    version: isize,
    info: *mut c_void,
    retain: Option<unsafe extern "C" fn(*mut c_void) -> *mut c_void>,
    release: Option<unsafe extern "C" fn(*mut c_void)>,
    copy_description: Option<unsafe extern "C" fn(*mut c_void) -> CF>,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopDefaultMode: CF;
    fn CFRelease(value: CF);
    fn CFStringCreateWithBytes(
        alloc: CF,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external: u8,
    ) -> CF;
    fn CFStringGetLength(s: CF) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(s: CF, buf: *mut c_char, buf_size: isize, encoding: u32) -> u8;
    fn CFURLCreateWithString(alloc: CF, url_str: CF, base_url: CF) -> CF;
    fn CFURLGetString(url: CF) -> CF;
    fn CFEqual(a: CF, b: CF) -> u8;
    fn CFGetTypeID(value: CF) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFURLGetTypeID() -> usize;
    fn CFNumberGetValue(number: CF, number_type: isize, value_ptr: *mut c_void) -> u8;
    fn CFArrayGetCount(array: CF) -> isize;
    fn CFArrayGetValueAtIndex(array: CF, idx: isize) -> CF;
    fn CFDictionaryGetValue(dict: CF, key: CF) -> CF;
    fn CFRunLoopGetCurrent() -> CF;
    fn CFRunLoopAddSource(rl: CF, source: CF, mode: CF);
    fn CFRunLoopRemoveSource(rl: CF, source: CF, mode: CF);
    fn CFRunLoopSourceInvalidate(source: CF);
    fn CFRunLoopRunInMode(mode: CF, seconds: f64, return_after_source_handled: u8) -> i32;
    fn CFRunLoopStop(rl: CF);
}

#[link(name = "SystemConfiguration", kind = "framework")]
unsafe extern "C" {
    fn SCDynamicStoreCopyProxies(store: CF) -> CF;
}

#[link(name = "CFNetwork", kind = "framework")]
unsafe extern "C" {
    static kCFProxyTypeKey: CF;
    static kCFProxyHostNameKey: CF;
    static kCFProxyPortNumberKey: CF;
    static kCFProxyAutoConfigurationURLKey: CF;
    static kCFProxyAutoConfigurationJavaScriptKey: CF;
    static kCFProxyTypeNone: CF;
    static kCFProxyTypeHTTP: CF;
    static kCFProxyTypeHTTPS: CF;
    static kCFProxyTypeSOCKS: CF;
    static kCFProxyTypeAutoConfigurationURL: CF;
    static kCFProxyTypeAutoConfigurationJavaScript: CF;
    fn CFNetworkCopyProxiesForURL(url: CF, proxy_settings: CF) -> CF;
    fn CFNetworkCopyProxiesForAutoConfigurationScript(
        pac_script: CF,
        target_url: CF,
        error: *mut CF,
    ) -> CF;
    fn CFNetworkExecuteProxyAutoConfigurationURL(
        pac_url: CF,
        target_url: CF,
        cb: unsafe extern "C" fn(*mut c_void, CF, CF),
        client_context: *mut CFStreamClientContext,
    ) -> CF;
}

struct Owned(CF);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `Owned` only wraps retained CoreFoundation references from Copy/Create/Execute APIs.
            unsafe { CFRelease(self.0) };
        }
    }
}

fn cf_string(s: &str) -> Option<Owned> {
    let len = isize::try_from(s.len()).ok()?;
    // SAFETY: `s.as_ptr()` is valid UTF-8 for `len` bytes.
    let raw = unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            s.as_ptr(),
            len,
            CF_STRING_ENCODING_UTF8,
            0,
        )
    };
    (!raw.is_null()).then_some(Owned(raw))
}

fn cf_url(s: &str) -> Option<Owned> {
    let raw_str = cf_string(s)?;
    // SAFETY: `raw_str.0` is a valid CFStringRef.
    let url = unsafe { CFURLCreateWithString(std::ptr::null(), raw_str.0, std::ptr::null()) };
    (!url.is_null()).then_some(Owned(url))
}

fn read_cf_string(raw: CF) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    // SAFETY: type check before CFString queries.
    if unsafe { CFGetTypeID(raw) != CFStringGetTypeID() } {
        return None;
    }
    // SAFETY: `raw` is verified to be a CFStringRef.
    let len = unsafe { CFStringGetLength(raw) };
    let max_len = unsafe { CFStringGetMaximumSizeForEncoding(len, CF_STRING_ENCODING_UTF8) };
    if max_len < 0 {
        return None;
    }
    let cap = usize::try_from(max_len).ok()?.saturating_add(1);
    let mut buf = vec![0u8; cap];
    let ok = unsafe {
        CFStringGetCString(
            raw,
            buf.as_mut_ptr().cast::<c_char>(),
            isize::try_from(cap).ok()?,
            CF_STRING_ENCODING_UTF8,
        )
    };
    if ok == 0 {
        return None;
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8(buf[..nul].to_vec()).ok()
}

fn read_cf_port(raw: CF) -> Option<u16> {
    if raw.is_null() {
        return None;
    }
    // SAFETY: type check before CFNumberGetValue.
    if unsafe { CFGetTypeID(raw) != CFNumberGetTypeID() } {
        return None;
    }
    let mut out: i64 = 0;
    let ok = unsafe {
        CFNumberGetValue(
            raw,
            CF_NUMBER_SINT64_TYPE,
            (&mut out as *mut i64).cast::<c_void>(),
        )
    };
    if ok == 0 {
        return None;
    }
    u16::try_from(out).ok().filter(|&p| p > 0)
}

fn format_host_port(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn directives_from_proxy_array(array: CF) -> Vec<String> {
    if array.is_null() {
        return Vec::new();
    }
    // SAFETY: `array` is a CFArrayRef returned by CFNetwork.
    let count = unsafe { CFArrayGetCount(array) };
    let mut out = Vec::new();
    for idx in 0..count {
        let dict = unsafe { CFArrayGetValueAtIndex(array, idx) };
        if dict.is_null() {
            continue;
        }
        let kind = unsafe { CFDictionaryGetValue(dict, kCFProxyTypeKey) };
        if kind.is_null() {
            continue;
        }
        let is_eq = |expected: CF| unsafe { CFEqual(kind, expected) != 0 };
        if is_eq(unsafe { kCFProxyTypeNone }) {
            out.push("DIRECT".to_owned());
            continue;
        }
        let host = read_cf_string(unsafe { CFDictionaryGetValue(dict, kCFProxyHostNameKey) });
        let port = read_cf_port(unsafe { CFDictionaryGetValue(dict, kCFProxyPortNumberKey) });
        let (Some(host), Some(port)) = (host, port) else {
            continue;
        };
        let hp = format_host_port(&host, port);
        if is_eq(unsafe { kCFProxyTypeHTTP }) {
            out.push(format!("PROXY {hp}"));
        } else if is_eq(unsafe { kCFProxyTypeHTTPS }) {
            out.push(format!("HTTPS {hp}"));
        } else if is_eq(unsafe { kCFProxyTypeSOCKS }) {
            out.push(format!("SOCKS5 {hp}"));
        }
    }
    out
}

struct PacCallbackState {
    run_loop: usize,
    done: bool,
    result: Result<Vec<String>, String>,
}

unsafe extern "C" fn retain_ctx(info: *mut c_void) -> *mut c_void {
    if !info.is_null() {
        // SAFETY: `info` was produced by `Arc::into_raw` on `Mutex<PacCallbackState>`.
        unsafe { Arc::increment_strong_count(info.cast::<Mutex<PacCallbackState>>()) };
    }
    info
}

unsafe extern "C" fn release_ctx(info: *mut c_void) {
    if !info.is_null() {
        // SAFETY: pairs with `Arc::into_raw` / `retain_ctx`.
        unsafe { Arc::decrement_strong_count(info.cast::<Mutex<PacCallbackState>>()) };
    }
}

unsafe extern "C" fn pac_url_callback(client: *mut c_void, proxy_list: CF, error: CF) {
    if client.is_null() {
        return;
    }
    // SAFETY: `client` is kept alive by CFStreamClientContext retain/release callbacks.
    let state = unsafe { &*client.cast::<Mutex<PacCallbackState>>() };
    let rl_addr = {
        let mut guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !error.is_null() {
            guard.result = Err("CFNetwork PAC URL evaluation returned an error".to_owned());
        } else {
            guard.result = Ok(directives_from_proxy_array(proxy_list));
        }
        guard.done = true;
        guard.run_loop
    };
    if rl_addr != 0 {
        // SAFETY: `rl_addr` is the thread's CFRunLoopRef while `evaluate_pac_url` is running it.
        unsafe { CFRunLoopStop(rl_addr as CF) };
    }
}

fn evaluate_pac_url(
    pac_url: CF,
    target_url: CF,
    timeout: Duration,
) -> Result<Vec<String>, PacError> {
    // SAFETY: current thread run loop is valid for this thread's lifetime.
    let run_loop = unsafe { CFRunLoopGetCurrent() };
    let state = Arc::new(Mutex::new(PacCallbackState {
        run_loop: run_loop as usize,
        done: false,
        result: Ok(Vec::new()),
    }));
    let raw_info = Arc::into_raw(Arc::clone(&state)) as *mut c_void;
    let mut ctx = CFStreamClientContext {
        version: 0,
        info: raw_info,
        retain: Some(retain_ctx),
        release: Some(release_ctx),
        copy_description: None,
    };
    // SAFETY: `pac_url` and `target_url` are valid CFURLRefs; `ctx` has balanced retain/release.
    let source_raw = unsafe {
        CFNetworkExecuteProxyAutoConfigurationURL(pac_url, target_url, pac_url_callback, &mut ctx)
    };
    // Balance our own `Arc::into_raw` now that CFNetwork either retained it or failed.
    unsafe { release_ctx(raw_info) };
    if source_raw.is_null() {
        return Err(PacError::EvalFailed(
            "CFNetworkExecuteProxyAutoConfigurationURL returned null".into(),
        ));
    }
    let source = Owned(source_raw);
    let mode = unsafe { kCFRunLoopDefaultMode };
    unsafe { CFRunLoopAddSource(run_loop, source.0, mode) };

    let deadline = Instant::now() + timeout;
    loop {
        let done = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .done;
        if done {
            break;
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        unsafe { CFRunLoopRunInMode(mode, remaining.as_secs_f64(), 1) };
    }

    unsafe {
        CFRunLoopRemoveSource(run_loop, source.0, mode);
        CFRunLoopSourceInvalidate(source.0);
    }

    let mut guard = state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.run_loop = 0;
    if !guard.done {
        return Err(PacError::Timeout);
    }
    guard.result.clone().map_err(PacError::EvalFailed)
}

/// Evaluates macOS SystemConfiguration / CFNetwork proxy & PAC/WPAD settings for `target_url`.
pub(super) fn evaluate_os_pac(
    target_url: &str,
    timeout: Duration,
) -> Result<Option<String>, PacError> {
    // SAFETY: `SCDynamicStoreCopyProxies(NULL)` returns a retained CFDictionaryRef or null.
    let settings_raw = unsafe { SCDynamicStoreCopyProxies(std::ptr::null()) };
    if settings_raw.is_null() {
        return Ok(None);
    }
    let settings = Owned(settings_raw);
    let target_cf = cf_url(target_url)
        .ok_or_else(|| PacError::EvalFailed("invalid target URL for CFURL".into()))?;
    // SAFETY: both arguments are valid CoreFoundation references.
    let proxies_raw = unsafe { CFNetworkCopyProxiesForURL(target_cf.0, settings.0) };
    if proxies_raw.is_null() {
        return Ok(None);
    }
    let proxies = Owned(proxies_raw);
    let count = unsafe { CFArrayGetCount(proxies.0) };
    let mut directives = Vec::new();
    for idx in 0..count {
        let dict = unsafe { CFArrayGetValueAtIndex(proxies.0, idx) };
        if dict.is_null() {
            continue;
        }
        let kind = unsafe { CFDictionaryGetValue(dict, kCFProxyTypeKey) };
        if kind.is_null() {
            continue;
        }
        let is_eq = |expected: CF| unsafe { CFEqual(kind, expected) != 0 };
        if is_eq(unsafe { kCFProxyTypeAutoConfigurationURL }) {
            let pac_url = unsafe { CFDictionaryGetValue(dict, kCFProxyAutoConfigurationURLKey) };
            if pac_url.is_null() {
                return Err(PacError::EvalFailed("PAC dictionary missing URL".into()));
            }
            let owned_pac_url;
            let pac_url_cf = if unsafe { CFGetTypeID(pac_url) == CFURLGetTypeID() } {
                pac_url
            } else if let Some(s) = read_cf_string(pac_url) {
                owned_pac_url = cf_url(&s)
                    .ok_or_else(|| PacError::EvalFailed("malformed PAC URL string".into()))?;
                owned_pac_url.0
            } else {
                return Err(PacError::EvalFailed("unexpected PAC URL CF type".into()));
            };
            let _ = unsafe { CFURLGetString(pac_url_cf) };
            directives.extend(evaluate_pac_url(pac_url_cf, target_cf.0, timeout)?);
        } else if is_eq(unsafe { kCFProxyTypeAutoConfigurationJavaScript }) {
            let script =
                unsafe { CFDictionaryGetValue(dict, kCFProxyAutoConfigurationJavaScriptKey) };
            if script.is_null() {
                return Err(PacError::EvalFailed("PAC dictionary missing script".into()));
            }
            let mut cf_err: CF = std::ptr::null();
            let list_raw = unsafe {
                CFNetworkCopyProxiesForAutoConfigurationScript(script, target_cf.0, &mut cf_err)
            };
            let _err_guard = Owned(cf_err);
            if list_raw.is_null() {
                return Err(PacError::EvalFailed(
                    "CFNetwork PAC JavaScript evaluation failed".into(),
                ));
            }
            let list = Owned(list_raw);
            directives.extend(directives_from_proxy_array(list.0));
        } else {
            let single = directives_from_proxy_array(proxies.0);
            directives.extend(single);
            break;
        }
    }
    if directives.is_empty() {
        Ok(None)
    } else {
        Ok(Some(directives.join("; ")))
    }
}
