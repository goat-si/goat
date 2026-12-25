use crate::push::sign::PushKind;
use std::{sync::Arc, time::Duration};

pub trait PresenceProbe: Send + Sync {
    fn idle_for(&self) -> Option<Duration>;
}

pub const DESKTOP_ACTIVE_SUPPRESS_SECS: u64 = 60;

/// Hardware HID event source state (`kCGEventSourceStateHIDSystemState = 1`).
/// Excludes synthetic events posted via `CGEventPost` so automated desktop input never looks like
/// a person actively sitting at the machine.
#[cfg(any(target_os = "macos", test))]
pub const MACOS_HID_SYSTEM_STATE: i32 = 1;

struct SystemProbe;

impl PresenceProbe for SystemProbe {
    fn idle_for(&self) -> Option<Duration> {
        system_idle()
    }
}

pub fn system_probe() -> Arc<dyn PresenceProbe> {
    Arc::new(SystemProbe)
}

#[cfg(target_os = "macos")]
fn system_idle() -> Option<Duration> {
    use std::ffi::c_void;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayIsAsleep(display: u32) -> i32;
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            alloc: *const c_void,
            bytes: *const u8,
            num_bytes: isize,
            encoding: u32,
            is_external_representation: u8,
        ) -> *const c_void;
        fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFGetTypeID(cf: *const c_void) -> usize;
        fn CFBooleanGetTypeID() -> usize;
        fn CFBooleanGetValue(boolean: *const c_void) -> u8;
        fn CFRelease(cf: *const c_void);
    }

    struct CfGuard(*const c_void);
    impl Drop for CfGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    unsafe fn dict_bool(dict: *const c_void, key_bytes: &[u8]) -> Option<bool> {
        let key = unsafe {
            CFStringCreateWithBytes(
                std::ptr::null(),
                key_bytes.as_ptr(),
                key_bytes.len() as isize,
                K_CF_STRING_ENCODING_UTF8,
                0,
            )
        };
        if key.is_null() {
            return None;
        }
        let _key_guard = CfGuard(key);
        let value = unsafe { CFDictionaryGetValue(dict, key) };
        if value.is_null() {
            return None;
        }
        let bool_type = unsafe { CFBooleanGetTypeID() };
        if unsafe { CFGetTypeID(value) } != bool_type {
            return None;
        }
        Some(unsafe { CFBooleanGetValue(value) } != 0)
    }

    // Display asleep means the person is away.
    let display = unsafe { CGMainDisplayID() };
    if unsafe { CGDisplayIsAsleep(display) } != 0 {
        return None;
    }

    // No GUI session dictionary (e.g. headless SSH) or locked/off-console session means away.
    let dict = unsafe { CGSessionCopyCurrentDictionary() };
    if dict.is_null() {
        return None;
    }
    let _dict_guard = CfGuard(dict);

    // Public CGSession.h key string (`kCGSessionOnConsoleKey` expands to "kCGSSessionOnConsoleKey").
    // Only an explicit `false` means off-console; an absent key does not suppress HID idle.
    if unsafe { dict_bool(dict, b"kCGSSessionOnConsoleKey") } == Some(false) {
        return None;
    }
    if unsafe { dict_bool(dict, b"CGSSessionScreenIsLocked") } == Some(true) {
        return None;
    }

    let secs = unsafe { CGEventSourceSecondsSinceLastEventType(MACOS_HID_SYSTEM_STATE, u32::MAX) };
    Duration::try_from_secs_f64(secs).ok()
}

#[cfg(target_os = "windows")]
fn system_idle() -> Option<Duration> {
    use std::ffi::c_void;

    const DESKTOP_READOBJECTS: u32 = 0x0001;

    #[repr(C)]
    struct LastInputInfo {
        size: u32,
        time: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn OpenInputDesktop(flags: u32, inherit: i32, desired_access: u32) -> *mut c_void;
        fn CloseDesktop(desktop: *mut c_void) -> i32;
        fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTickCount() -> u32;
    }

    // Locked workstation, screensaver secure desktop, or Session 0 returns NULL.
    let desktop = unsafe { OpenInputDesktop(0, 0, DESKTOP_READOBJECTS) };
    if desktop.is_null() {
        return None;
    }
    let _ = unsafe { CloseDesktop(desktop) };

    let mut info = LastInputInfo {
        size: std::mem::size_of::<LastInputInfo>() as u32,
        time: 0,
    };
    if unsafe { GetLastInputInfo(&mut info) } == 0 {
        return None;
    }
    Some(Duration::from_millis(u64::from(
        unsafe { GetTickCount() }.wrapping_sub(info.time),
    )))
}

/// Parses `loginctl show-session <id> -p LockedHint -p IdleHint -p IdleSinceHintMonotonic` output.
/// Returns `None` when locked, unreadable, or lacking idle proof (fail-open so alerts still fire).
pub fn parse_linux_logind_session(output: &str, now_monotonic_usec: u64) -> Option<Duration> {
    let mut locked: Option<bool> = None;
    let mut idle_hint: Option<bool> = None;
    let mut idle_since_usec: Option<u64> = None;
    for line in output.lines() {
        let Some((key, value)) = line.trim().split_once('=') else {
            continue;
        };
        match key {
            "LockedHint" => locked = parse_yes_no(value),
            "IdleHint" => idle_hint = parse_yes_no(value),
            "IdleSinceHintMonotonic" => idle_since_usec = value.parse::<u64>().ok(),
            _ => {}
        }
    }
    if locked == Some(true) {
        return None;
    }
    match idle_hint {
        Some(false) => Some(Duration::ZERO),
        Some(true) => {
            let since = idle_since_usec.filter(|&v| v > 0)?;
            Some(Duration::from_micros(
                now_monotonic_usec.saturating_sub(since),
            ))
        }
        None => None,
    }
}

fn parse_yes_no(value: &str) -> Option<bool> {
    if value.eq_ignore_ascii_case("yes") || value.eq_ignore_ascii_case("true") || value == "1" {
        Some(true)
    } else if value.eq_ignore_ascii_case("no")
        || value.eq_ignore_ascii_case("false")
        || value == "0"
    {
        Some(false)
    } else {
        None
    }
}

#[cfg(target_os = "linux")]
fn system_idle() -> Option<Duration> {
    use std::{io::Read, process::Stdio, time::Instant};

    let has_display = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    if !has_display {
        return None;
    }
    let session_id = std::env::var("XDG_SESSION_ID")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty() && !s.starts_with('-'))?;

    let mut cmd = crate::fenced_start::system_command("loginctl")
        .inspect_err(|error| crate::fenced_start::log_refusal("loginctl", error))
        .ok()?;
    cmd.args([
        "show-session",
        &session_id,
        "-p",
        "LockedHint",
        "-p",
        "IdleHint",
        "-p",
        "IdleSinceHintMonotonic",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn()).ok()?;
    let deadline = Instant::now() + Duration::from_millis(500);
    let exited = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    if !exited {
        return None;
    }
    let stdout = child.stdout.take()?;
    let mut buf = Vec::new();
    stdout.take(4096).read_to_end(&mut buf).ok()?;
    let text = std::str::from_utf8(&buf).ok()?;
    let now_usec = monotonic_now_usec()?;
    parse_linux_logind_session(text, now_usec)
}

#[cfg(target_os = "linux")]
fn monotonic_now_usec() -> Option<u64> {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) } != 0 {
        return None;
    }
    let secs = u64::try_from(ts.tv_sec).ok()?;
    let nsecs = u64::try_from(ts.tv_nsec).ok()?;
    Some(secs.saturating_mul(1_000_000).saturating_add(nsecs / 1_000))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn system_idle() -> Option<Duration> {
    None
}

pub fn should_ring(kind: PushKind, idle: Option<Duration>, window: Duration) -> bool {
    kind == PushKind::NeedsYou || idle.is_none_or(|d| d >= window)
}

pub struct FixedProbe(pub Option<Duration>);

impl PresenceProbe for FixedProbe {
    fn idle_for(&self) -> Option<Duration> {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suppression() {
        let w = Duration::from_secs(60);
        assert!(!should_ring(
            PushKind::BotReply,
            Some(Duration::from_secs(10)),
            w
        ));
        assert!(should_ring(PushKind::BotReply, Some(w), w));
        assert!(should_ring(PushKind::BotReply, None, w));
        assert!(should_ring(PushKind::NeedsYou, Some(Duration::ZERO), w));
    }

    #[test]
    fn macos_probe_uses_hid_system_state() {
        assert_eq!(MACOS_HID_SYSTEM_STATE, 1);
    }

    #[test]
    fn linux_logind_parser_handles_locked_active_idle_and_malformed() {
        assert_eq!(
            parse_linux_logind_session(
                "LockedHint=yes\nIdleHint=no\nIdleSinceHintMonotonic=0\n",
                100_000_000
            ),
            None
        );
        assert_eq!(
            parse_linux_logind_session(
                "LockedHint=no\nIdleHint=no\nIdleSinceHintMonotonic=0\n",
                100_000_000
            ),
            Some(Duration::ZERO)
        );
        assert_eq!(
            parse_linux_logind_session(
                "LockedHint=no\nIdleHint=yes\nIdleSinceHintMonotonic=40000000\n",
                100_000_000
            ),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            parse_linux_logind_session(
                "LockedHint=no\nIdleHint=yes\nIdleSinceHintMonotonic=0\n",
                100_000_000
            ),
            None
        );
        assert_eq!(parse_linux_logind_session("", 100_000_000), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_system_idle_is_safe_to_call() {
        let _ = system_idle();
    }
}
