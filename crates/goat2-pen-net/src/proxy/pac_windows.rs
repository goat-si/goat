//! Windows WinHTTP (`WinHttpGetIEProxyConfigForCurrentUser` + `WinHttpGetProxyForUrl`)
//! PAC/WPAD auto-proxy evaluation with bounded timeouts and RAII resource cleanup.

use super::pac::{PacError, winhttp_proxy_list_to_pac_answer};
use std::ffi::c_void;
use std::time::Duration;
use windows_sys::Win32::Foundation::{GetLastError, GlobalFree};
use windows_sys::Win32::Networking::WinHttp::{
    ERROR_WINHTTP_AUTO_PROXY_SERVICE_ERROR, ERROR_WINHTTP_AUTODETECTION_FAILED,
    ERROR_WINHTTP_BAD_AUTO_PROXY_SCRIPT, ERROR_WINHTTP_TIMEOUT,
    ERROR_WINHTTP_UNABLE_TO_DOWNLOAD_SCRIPT, WINHTTP_ACCESS_TYPE_NO_PROXY,
    WINHTTP_AUTO_DETECT_TYPE_DHCP, WINHTTP_AUTO_DETECT_TYPE_DNS_A, WINHTTP_AUTOPROXY_AUTO_DETECT,
    WINHTTP_AUTOPROXY_CONFIG_URL, WINHTTP_AUTOPROXY_OPTIONS, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG,
    WINHTTP_PROXY_INFO, WinHttpCloseHandle, WinHttpGetIEProxyConfigForCurrentUser,
    WinHttpGetProxyForUrl, WinHttpOpen, WinHttpSetTimeouts,
};

struct GlobalPwstr(*mut u16);

impl GlobalPwstr {
    fn to_string_opt(&self) -> Option<String> {
        if self.0.is_null() {
            return None;
        }
        // SAFETY: WinHTTP allocates NUL-terminated UTF-16 strings with GlobalAlloc.
        let mut len = 0usize;
        while unsafe { *self.0.add(len) } != 0 {
            len += 1;
        }
        let slice = unsafe { std::slice::from_raw_parts(self.0, len) };
        let s = String::from_utf16_lossy(slice);
        (!s.trim().is_empty()).then_some(s)
    }
}

impl Drop for GlobalPwstr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: WinHTTP proxy info strings are freed via GlobalFree per Microsoft docs.
            unsafe { GlobalFree(self.0.cast::<c_void>()) };
        }
    }
}

struct WinHttpSession(*mut c_void);

impl Drop for WinHttpSession {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was opened by `WinHttpOpen`.
            unsafe { WinHttpCloseHandle(self.0) };
        }
    }
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Evaluates Windows IE/WinHTTP PAC & WPAD settings for `target_url` with bounded timeouts.
pub(super) fn evaluate_os_pac(
    target_url: &str,
    timeout: Duration,
) -> Result<Option<String>, PacError> {
    let mut ie_cfg = WINHTTP_CURRENT_USER_IE_PROXY_CONFIG::default();
    // SAFETY: `ie_cfg` is zero-initialized and owned for this call.
    if unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut ie_cfg) } == 0 {
        let code = unsafe { GetLastError() };
        return Err(PacError::EvalFailed(format!(
            "WinHttpGetIEProxyConfigForCurrentUser failed ({code})"
        )));
    }
    let auto_config_url = GlobalPwstr(ie_cfg.lpszAutoConfigUrl);
    let static_proxy = GlobalPwstr(ie_cfg.lpszProxy);
    let static_bypass = GlobalPwstr(ie_cfg.lpszProxyBypass);

    let auto_detect = ie_cfg.fAutoDetect != 0;
    let has_pac_url = !auto_config_url.0.is_null();

    if !auto_detect && !has_pac_url {
        let Some(proxy_list) = static_proxy.to_string_opt() else {
            return Ok(None);
        };
        let bypass = static_bypass.to_string_opt();
        return Ok(winhttp_proxy_list_to_pac_answer(
            target_url,
            &proxy_list,
            bypass.as_deref(),
        ));
    }

    let agent = to_wide_nul("goat2-pen-net/1");
    // SAFETY: `agent` is NUL-terminated UTF-16; unused pointer args are null.
    let session_raw = unsafe {
        WinHttpOpen(
            agent.as_ptr(),
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            std::ptr::null(),
            std::ptr::null(),
            0,
        )
    };
    if session_raw.is_null() {
        let code = unsafe { GetLastError() };
        return Err(PacError::EvalFailed(format!("WinHttpOpen failed ({code})")));
    }
    let session = WinHttpSession(session_raw);

    let ms = i32::try_from(timeout.as_millis().clamp(250, 30_000)).unwrap_or(3_000);
    // SAFETY: `session.0` is a valid WinHTTP session handle.
    unsafe { WinHttpSetTimeouts(session.0, ms, ms, ms, ms) };

    let mut opts = WINHTTP_AUTOPROXY_OPTIONS {
        dwFlags: 0,
        dwAutoDetectFlags: 0,
        lpszAutoConfigUrl: std::ptr::null(),
        lpvReserved: std::ptr::null_mut(),
        dwReserved: 0,
        // Keep domain auto-logon off by default so untrusted WPAD responders cannot elicit credentials.
        fAutoLogonIfChallenged: 0,
    };
    if auto_detect {
        opts.dwFlags |= WINHTTP_AUTOPROXY_AUTO_DETECT;
        opts.dwAutoDetectFlags = WINHTTP_AUTO_DETECT_TYPE_DHCP | WINHTTP_AUTO_DETECT_TYPE_DNS_A;
    }
    if has_pac_url {
        opts.dwFlags |= WINHTTP_AUTOPROXY_CONFIG_URL;
        opts.lpszAutoConfigUrl = auto_config_url.0;
    }

    let target_w = to_wide_nul(target_url);
    let mut info = WINHTTP_PROXY_INFO::default();
    // SAFETY: session, UTF-16 URL, options, and output struct are all valid for this call.
    let ok = unsafe { WinHttpGetProxyForUrl(session.0, target_w.as_ptr(), &mut opts, &mut info) };
    let resolved_proxy = GlobalPwstr(info.lpszProxy);
    let resolved_bypass = GlobalPwstr(info.lpszProxyBypass);

    if ok == 0 {
        let code = unsafe { GetLastError() };
        // On non-WPAD networks with no explicit PAC URL, absence of WPAD is normal: fall back to static proxy or DIRECT.
        if code == ERROR_WINHTTP_AUTODETECTION_FAILED && !has_pac_url {
            if let Some(proxy_list) = static_proxy.to_string_opt() {
                let bypass = static_bypass.to_string_opt();
                return Ok(winhttp_proxy_list_to_pac_answer(
                    target_url,
                    &proxy_list,
                    bypass.as_deref(),
                ));
            }
            return Ok(None);
        }
        return Err(match code {
            ERROR_WINHTTP_TIMEOUT => PacError::Timeout,
            ERROR_WINHTTP_AUTODETECTION_FAILED => {
                PacError::EvalFailed("WinHTTP WPAD auto-detection failed".into())
            }
            ERROR_WINHTTP_UNABLE_TO_DOWNLOAD_SCRIPT => {
                PacError::EvalFailed("WinHTTP unable to download PAC script".into())
            }
            ERROR_WINHTTP_BAD_AUTO_PROXY_SCRIPT => {
                PacError::EvalFailed("WinHTTP bad PAC script".into())
            }
            ERROR_WINHTTP_AUTO_PROXY_SERVICE_ERROR => {
                PacError::EvalFailed("WinHTTP auto-proxy service error".into())
            }
            other => PacError::EvalFailed(format!("WinHttpGetProxyForUrl failed ({other})")),
        });
    }

    let Some(proxy_list) = resolved_proxy.to_string_opt() else {
        return Ok(Some("DIRECT".to_owned()));
    };
    let bypass = resolved_bypass.to_string_opt();
    Ok(winhttp_proxy_list_to_pac_answer(
        target_url,
        &proxy_list,
        bypass.as_deref(),
    ))
}
