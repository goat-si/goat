use crate::push::sign::PushKind;
use std::{sync::Arc, time::Duration};
pub trait PresenceProbe: Send + Sync {
    fn idle_for(&self) -> Option<Duration>;
}
pub const DESKTOP_ACTIVE_SUPPRESS_SECS: u64 = 60;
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
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state: i32, event: u32) -> f64;
    }
    let secs = unsafe { CGEventSourceSecondsSinceLastEventType(0, u32::MAX) };
    Duration::try_from_secs_f64(secs).ok()
}
#[cfg(target_os = "windows")]
fn system_idle() -> Option<Duration> {
    #[repr(C)]
    struct LastInputInfo {
        size: u32,
        time: u32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetLastInputInfo(info: *mut LastInputInfo) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetTickCount() -> u32;
    }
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
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn system_idle() -> Option<Duration> {
    None
}
pub fn should_ring(kind: PushKind, idle: Option<Duration>, window: Duration) -> bool {
    kind == PushKind::NeedsYou || idle.is_none_or(|d| d >= window)
}
#[cfg(test)]
pub struct FixedProbe(pub Option<Duration>);
#[cfg(test)]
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
}
