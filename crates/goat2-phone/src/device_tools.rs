//! What a host can do with a phone beside its screen: an app's log, a recording, two system
//! settings and files. The phone driver knows none of it, so the host brings it through
//! [PhoneDeviceTools]. The caller keeps the guards of the screen: curtain, lock, lease and apps.

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;

use crate::protocol::ActionEffect;

/// Most log lines one call may ask for.
pub const MAX_LOG_LINES: usize = 500;
/// Longest recording, and the length without a wish.
pub const MAX_RECORD_MS: u64 = 120_000;
pub const DEFAULT_RECORD_MS: u64 = 30_000;
/// Largest file that goes to or comes from a phone.
pub const MAX_PHONE_FILE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneSetting {
    DoNotDisturb,
    /// VoiceOver on iOS, TalkBack on Android.
    ScreenReader,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PhoneToolRequest {
    /// The last lines one app wrote. The caller has checked that the app is not protected.
    Syslog {
        bundle_id: String,
        lines: usize,
        since_ms: Option<u64>,
    },
    RecordStart {
        max_ms: u64,
    },
    RecordStop,
    ReadSetting(PhoneSetting),
    WriteSetting(PhoneSetting, bool),
    FileList,
    FilePull {
        id: String,
    },
    FileRemove {
        id: String,
    },
    /// `path` is a verified private copy that nobody else can change.
    FilePush {
        path: PathBuf,
        name: String,
    },
}

/// What a look at the screen says about keeping a picture of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenCheck {
    Clear,
    /// The phone gave no answer this time, for one while its screen changes.
    Unreadable,
    /// The screen must not be kept, by this code.
    Refused(&'static str),
}

/// Whether the person and the lease still allow what runs beyond the call that started it.
#[async_trait]
pub trait ToolFence: Send + Sync {
    async fn holds(&self) -> bool;

    /// Judges the screen the way a screenshot is judged: password fields, lock and protected apps.
    async fn screen(&self) -> ScreenCheck;
}

pub struct PhoneToolCall {
    pub device_id: String,
    /// The lease a change needs. None for a read.
    pub control_epoch: Option<u64>,
    /// Who may end a recording: the owner of the lease that started it.
    pub owner: String,
    pub fence: Arc<dyn ToolFence>,
}

/// A refusal by code. It never carries text of the phone, which could repeat what is on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhoneToolError {
    pub code: &'static str,
    pub effect: ActionEffect,
}

impl PhoneToolError {
    pub const fn refused(code: &'static str) -> Self {
        Self {
            code,
            effect: ActionEffect::NotSent,
        }
    }

    /// The phone may have changed, and nothing says whether it did.
    pub const fn unknown(code: &'static str) -> Self {
        Self {
            code,
            effect: ActionEffect::Unknown,
        }
    }

    pub const UNSUPPORTED: Self = Self::refused("phone_tool_unsupported");
}

#[async_trait]
pub trait PhoneDeviceTools: Send + Sync {
    async fn run(
        &self,
        call: PhoneToolCall,
        request: PhoneToolRequest,
    ) -> Result<Value, PhoneToolError>;

    /// Every app on the phone that could get `link`, a custom scheme link. None when nobody can tell, or
    /// when an app may be missing from the list. It sends no input and shows nothing of the screen.
    async fn link_apps(&self, _device_id: &str, _link: &str) -> Option<Vec<String>> {
        None
    }
}
