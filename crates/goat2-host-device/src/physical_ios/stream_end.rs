//! Why a physical iOS video stream ended, and the one host log line that says so.
//!
//! Only fixed words, counts and a per-process salted device hash are logged: never the UDID, a URL
//! (it holds the device id), a ticket, a token, or text a daemon or device wrote.
use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use serde_json::Value;

/// The same device failing the same way is logged at most this often, with the skipped count.
const LOG_INTERVAL: Duration = Duration::from_secs(30);
const MAX_TRACKED: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum StreamEnd {
    /// The stream was refused before any video was requested.
    Refused,
    UpstreamConnectFailed,
    UpstreamClosed,
    UpstreamFailed,
    RedialFailed,
    KeyframeStalled,
    ClientClosed,
    ClientPongTimeout,
    Revoked,
}

impl StreamEnd {
    fn as_str(self) -> &'static str {
        match self {
            Self::Refused => "refused",
            Self::UpstreamConnectFailed => "upstream_connect_failed",
            Self::UpstreamClosed => "upstream_closed",
            Self::UpstreamFailed => "upstream_failed",
            Self::RedialFailed => "redial_failed",
            Self::KeyframeStalled => "keyframe_stalled",
            Self::ClientClosed => "client_closed",
            Self::ClientPongTimeout => "client_pong_timeout",
            Self::Revoked => "revoked",
        }
    }
    /// Whether queued frames (an error text among them) still go out before the socket closes.
    pub(super) fn drains(self) -> bool {
        matches!(
            self,
            Self::UpstreamClosed
                | Self::UpstreamFailed
                | Self::RedialFailed
                | Self::KeyframeStalled
        )
    }
    fn is_expected(self) -> bool {
        matches!(self, Self::ClientClosed | Self::Revoked)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct StreamReport {
    pub(super) end: StreamEnd,
    /// The last error code the daemon sent, or the refusal's code.
    pub(super) code: Option<&'static str>,
    pub(super) redials: u32,
    pub(super) frames: u64,
}

impl StreamReport {
    pub(super) fn new(end: StreamEnd) -> Self {
        Self {
            end,
            code: None,
            redials: 0,
            frames: 0,
        }
    }
    pub(super) fn refused(code: &'static str) -> Self {
        Self {
            code: Some(code),
            ..Self::new(StreamEnd::Refused)
        }
    }
}

/// The code of a daemon error frame (`{"ok": false, "code": ...}`) as a fixed word, "other" for a
/// code not listed here, `None` for any other text.
pub(super) fn upstream_error_code(text: &str) -> Option<&'static str> {
    const KNOWN: &[&str] = &[
        "video_stream_stopped",
        "video_stream_unavailable",
        "sensor_conflict_9022",
        "privacy_curtain_active",
        "lock_state_unknown",
        "device_locked",
        "device_not_found",
        "sidecar_unavailable",
        "stream_stalled",
        "upstream_error",
        "timeout",
    ];
    let frame: Value = serde_json::from_str(text).ok()?;
    if frame.get("ok").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let code = frame.get("code").and_then(Value::as_str)?;
    Some(
        KNOWN
            .iter()
            .find(|known| **known == code)
            .copied()
            .unwrap_or("other"),
    )
}

/// Same value for one device within this process, useless outside it.
fn device_tag(udid: &str) -> String {
    static SALT: OnceLock<RandomState> = OnceLock::new();
    let hash = SALT.get_or_init(RandomState::new).hash_one(udid);
    format!("{:08x}", hash & 0xffff_ffff)
}

type LimitKey = (String, StreamEnd, Option<&'static str>);

#[derive(Default)]
struct LogLimiter {
    last: HashMap<LimitKey, (Instant, u64)>,
}

impl LogLimiter {
    /// `Some(skipped)` when this event should be logged now.
    fn admit(&mut self, key: LimitKey, now: Instant) -> Option<u64> {
        if let Some((at, skipped)) = self.last.get_mut(&key)
            && now.saturating_duration_since(*at) < LOG_INTERVAL
        {
            *skipped += 1;
            return None;
        }
        if self.last.len() >= MAX_TRACKED {
            self.last
                .retain(|_, (at, _)| now.saturating_duration_since(*at) < LOG_INTERVAL);
        }
        Some(self.last.insert(key, (now, 0)).map_or(0, |(_, n)| n))
    }
}

pub(super) fn log_stream_end(udid: &str, report: StreamReport, elapsed: Duration) {
    static LIMITER: OnceLock<Mutex<LogLimiter>> = OnceLock::new();
    let device = device_tag(udid);
    let reason = report.end.as_str();
    let code = report.code.unwrap_or("none");
    let duration_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
    if report.end.is_expected() {
        tracing::debug!(
            device,
            reason,
            code,
            redials = report.redials,
            frames = report.frames,
            duration_ms,
            "physical iOS video stream ended"
        );
        return;
    }
    let admitted = LIMITER
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .admit((device.clone(), report.end, report.code), Instant::now());
    if let Some(repeats) = admitted {
        tracing::warn!(
            device,
            reason,
            code,
            redials = report.redials,
            frames = report.frames,
            duration_ms,
            repeats,
            "physical iOS video stream ended"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_codes_are_fixed_words() {
        let frame = |code: &str| format!(r#"{{"ok":false,"code":"{code}","message":"private"}}"#);
        assert_eq!(
            upstream_error_code(&frame("video_stream_stopped")),
            Some("video_stream_stopped")
        );
        assert_eq!(upstream_error_code(&frame("secret-value")), Some("other"));
        assert_eq!(upstream_error_code(r#"{"ok":true,"code":"timeout"}"#), None);
        assert_eq!(upstream_error_code("not json"), None);
    }

    #[test]
    fn repeats_are_counted_and_logged_once_per_interval() {
        let mut limiter = LogLimiter::default();
        let start = Instant::now();
        let key = |device: &str| (device.to_owned(), StreamEnd::UpstreamClosed, None);
        assert_eq!(limiter.admit(key("a"), start), Some(0));
        assert_eq!(limiter.admit(key("a"), start + LOG_INTERVAL / 2), None);
        assert_eq!(limiter.admit(key("b"), start + LOG_INTERVAL / 2), Some(0));
        assert_eq!(limiter.admit(key("a"), start + LOG_INTERVAL), Some(1));
    }

    #[test]
    fn a_failed_stream_logs_one_line_without_the_udid_and_a_closed_view_logs_none() {
        let udid = "00008140-00C0FFEE00000001";
        let log = crate::device::log_capture::LogCapture::start();
        let failed = StreamReport {
            code: Some("video_stream_stopped"),
            redials: 2,
            frames: 7,
            ..StreamReport::new(StreamEnd::UpstreamClosed)
        };
        log_stream_end(udid, failed, Duration::from_secs(3));
        log_stream_end(udid, failed, Duration::from_secs(3));
        log_stream_end(
            udid,
            StreamReport::new(StreamEnd::ClientClosed),
            Duration::ZERO,
        );
        let warnings = log.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        for part in [
            "upstream_closed",
            "video_stream_stopped",
            "redials=2",
            "frames=7",
        ] {
            assert!(warnings[0].contains(part), "{part}: {warnings:?}");
        }
        assert!(!warnings[0].contains(udid), "{warnings:?}");
    }

    #[test]
    fn device_tag_hides_the_udid() {
        let udid = "00008140-001A2B3C4D5E6F7A";
        let tag = device_tag(udid);
        assert_eq!(tag, device_tag(udid));
        assert_eq!(tag.len(), 8);
        assert!(!udid.to_ascii_lowercase().contains(&tag));
    }
}
