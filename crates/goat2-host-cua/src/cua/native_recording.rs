//! Host-side coordinator and policy validation for macOS `SCRecordingOutput` native recording.
//!
//! Security invariants:
//! - Never forwards caller-supplied file paths: the TCC-granted macOS helper allocates its own
//!   private `0700` directory + CSPRNG subdirectory (`NativeRecording.swift`).
//! - Refuses recording in `--read-only` mode, for host/excluded windows, or when `pid`/`window_id`
//!   are invalid.
//! - Tracks active recordings so `emergency_stop_all`, `on_session_lock`, `stop_for_disabled`,
//!   and `shutdown` immediately stop and unlink any active recording.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cua::manifest::{is_script_runner_bundle, is_sensitive_application};
use crate::cua::pid_ownership::is_host_owned_pid;

pub const HARD_MAX_DURATION_SEC: u32 = 300;
/// Default and hard maximum native recording bytes.
pub const DEFAULT_MAX_BYTES: u64 = 50 * 1024 * 1024;
pub const HARD_MAX_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeRecordingFormat {
    Mp4,
    Mov,
}

impl NativeRecordingFormat {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mov => "mov",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeRecordingRequest {
    pub pid: u32,
    pub window_id: u64,
    pub bundle_id: Option<String>,
    pub approved_apps: Option<Vec<String>>,
    pub max_duration_sec: u32,
    pub max_bytes: u64,
    pub format: NativeRecordingFormat,
    pub private_mode: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeRecordingPolicyError {
    pub code: &'static str,
    pub message: &'static str,
}

/// Validates and clamps a native recording request before sending `startRecording` to the helper.
pub fn validate_start_request(
    req: &NativeRecordingRequest,
    read_only_mode: bool,
) -> Result<Value, NativeRecordingPolicyError> {
    if read_only_mode {
        return Err(NativeRecordingPolicyError {
            code: "read_only_mode",
            message: "Native recording is refused while --read-only mode is active.",
        });
    }
    if req.pid <= 1 || req.window_id == 0 {
        return Err(NativeRecordingPolicyError {
            code: "invalid_argument",
            message: "Native recording requires a positive pid and window_id.",
        });
    }
    if is_host_owned_pid(req.pid) {
        return Err(NativeRecordingPolicyError {
            code: "app_excluded",
            message: "GOAT's own processes are excluded from native recording.",
        });
    }
    if req
        .bundle_id
        .as_deref()
        .is_some_and(is_sensitive_application)
    {
        return Err(NativeRecordingPolicyError {
            code: "app_excluded",
            message: if req
                .bundle_id
                .as_deref()
                .is_some_and(is_script_runner_bundle)
            {
                "macOS script-execution and automation apps (Script Editor, Automator, Shortcuts) are excluded from native recording. Use sandboxed shell tools or ask the person to run the script directly."
            } else {
                "This application is excluded from native recording by safety policy."
            },
        });
    }
    let duration = req.max_duration_sec.clamp(1, HARD_MAX_DURATION_SEC);
    let max_bytes = req.max_bytes.clamp(1024 * 1024, HARD_MAX_BYTES);

    let mut params = serde_json::Map::new();
    params.insert("pid".into(), json!(req.pid));
    params.insert("windowId".into(), json!(req.window_id));
    params.insert("maxDurationSec".into(), json!(duration));
    params.insert("maxBytes".into(), json!(max_bytes));
    params.insert("format".into(), json!(req.format.as_str()));
    if let Some(apps) = &req.approved_apps {
        params.insert("apps".into(), json!(apps));
    }
    if let Some(pm) = req.private_mode {
        params.insert("privateMode".into(), json!(pm));
    }
    Ok(Value::Object(params))
}

/// Tracks the currently active native recording ID (max 1 concurrent) for lifecycle abort hooks.
#[derive(Debug, Default)]
pub struct ActiveNativeRecordingTracker {
    active_recording_id: std::sync::Mutex<Option<String>>,
}

impl ActiveNativeRecordingTracker {
    pub fn set_active(&self, recording_id: String) {
        *self
            .active_recording_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(recording_id);
    }

    pub fn take_active(&self) -> Option<String> {
        self.active_recording_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub fn current(&self) -> Option<String> {
        self.active_recording_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> NativeRecordingRequest {
        NativeRecordingRequest {
            pid: 99_999,
            window_id: 7,
            bundle_id: Some("com.apple.TextEdit".into()),
            approved_apps: Some(vec!["com.apple.TextEdit".into()]),
            max_duration_sec: 999,
            max_bytes: u64::MAX,
            format: NativeRecordingFormat::Mp4,
            private_mode: Some(true),
        }
    }

    #[test]
    fn refuses_read_only_excluded_and_self_pid_and_clamps_limits() {
        let r = req();
        let ro_err = validate_start_request(&r, true).unwrap_err();
        assert_eq!(ro_err.code, "read_only_mode");

        let mut excluded = req();
        excluded.bundle_id = Some("com.1password.1password".into());
        assert_eq!(
            validate_start_request(&excluded, false).unwrap_err().code,
            "app_excluded"
        );

        let mut self_req = req();
        self_req.pid = std::process::id();
        #[cfg(target_os = "macos")]
        assert_eq!(
            validate_start_request(&self_req, false).unwrap_err().code,
            "app_excluded"
        );

        let ok = validate_start_request(&r, false).unwrap();
        assert_eq!(ok["maxDurationSec"], HARD_MAX_DURATION_SEC);
        assert_eq!(ok["maxBytes"], HARD_MAX_BYTES);
        assert!(ok.get("outputPath").is_none());
    }
}
