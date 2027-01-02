//! Remote Phone Use over Pen 2 (`screen.phone({ host })`, S6 / Track 6C-3): the request one machine's
//! screen cell sends on `/mesh/rpc` to the machine that owns the phone, and the owner's answer.
//!
//! **INV-4, zero plaintext secrets across machines.** [RemotePhoneMethod] is closed and has no
//! fill-secret (nor wait-auth) variant, [RemotePhoneRequest] refuses unknown fields, and every
//! method's `args` are checked against a fixed key list ([RemotePhoneMethod::arg_keys]) that names no
//! secret handle. A host secret is resolved from the calling cell's own vault reservation, so there is
//! no wire shape that could carry its value to another machine:
//!
//! ```compile_fail
//! // There is no way to name a remote fill: this does not compile.
//! let _ = goat2_contracts::remote_phone::RemotePhoneMethod::FillSecret;
//! ```
//!
//! ```compile_fail
//! // Nor a field that could hold one.
//! let _ = goat2_contracts::remote_phone::RemotePhoneRequest {
//!     method: goat2_contracts::remote_phone::RemotePhoneMethod::Type,
//!     device_id: None,
//!     control_epoch: None,
//!     args: Default::default(),
//!     image_bytes: 0,
//!     return_bytes: 0,
//!     tree_bytes: 0,
//!     timeout_ms: 0,
//!     secret: String::new(),
//! };
//! ```
//!
//! ```
//! // The same request without the secret compiles: the case above fails only on that field.
//! let _ = goat2_contracts::remote_phone::RemotePhoneRequest {
//!     method: goat2_contracts::remote_phone::RemotePhoneMethod::Type,
//!     device_id: None,
//!     control_epoch: None,
//!     args: Default::default(),
//!     image_bytes: 0,
//!     return_bytes: 0,
//!     tree_bytes: 0,
//!     timeout_ms: 0,
//! };
//! ```

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::live_access::LiveAccessMode;

/// Mesh hello capability: this host serves [RemotePhoneRequest] on `/mesh/rpc` (`PhoneCall`) under
/// its remote live access policy. Advertised only beside [crate::LIVE_ACCESS_CAPABILITY].
pub const REMOTE_PHONE_CAPABILITY: &str = "remote_dispatch.phone/1";

/// Most bytes a request's `args` may take as JSON.
pub const REMOTE_PHONE_ARGS_MAX_BYTES: usize = 16 * 1024;
/// Longest a remote phone call may run on the owner (waits included).
pub const REMOTE_PHONE_TIMEOUT_MAX_MS: u32 = 60_000;
/// Longest device id a request may name.
pub const REMOTE_PHONE_DEVICE_ID_MAX: usize = 256;
/// Maximum number of steps permitted in a single `phone_batch` request.
pub const REMOTE_PHONE_BATCH_MAX_STEPS: usize = 16;
/// Longest one `sleep` step of a batch.
pub const REMOTE_PHONE_BATCH_SLEEP_MAX_MS: u64 = 5_000;

/// The observe keys that ask for no picture while the screen looks the same: the wish, and the one
/// picture the asking cell has. An owner from before them refuses the call as an unknown argument.
pub const SKIP_UNCHANGED_KEYS: [&str; 2] = ["skipUnchanged", "unchangedFromImageRef"];

/// The `screen.phone()` methods that may run on another machine's phone. Closed: no fill-secret
/// (INV-4) and no wait-auth (its person prompt and resume token stay on the phone's own machine).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemotePhoneMethod {
    Bind,
    Describe,
    Observe,
    Tap,
    Type,
    Swipe,
    Press,
    PressKey,
    OpenApp,
    WaitFor,
    WaitGone,
    WaitStable,
    ClaimControl,
    ReleaseControl,
    ReleaseHid,
    EmergencyStop,
    Batch,
    ListApps,
    Assert,
    /// The log of one app. It tells more than the screen does, so it needs `control`.
    Syslog,
    Dnd,
    Voiceover,
}

impl RemotePhoneMethod {
    pub const ALL: [RemotePhoneMethod; 22] = [
        Self::Bind,
        Self::Describe,
        Self::Observe,
        Self::Tap,
        Self::Type,
        Self::Swipe,
        Self::Press,
        Self::PressKey,
        Self::OpenApp,
        Self::WaitFor,
        Self::WaitGone,
        Self::WaitStable,
        Self::ClaimControl,
        Self::ReleaseControl,
        Self::ReleaseHid,
        Self::EmergencyStop,
        Self::Batch,
        Self::ListApps,
        Self::Assert,
        Self::Syslog,
        Self::Dnd,
        Self::Voiceover,
    ];

    /// The screen cell's wire name of the same method (`phone_<name>`).
    pub fn cell_wire_name(self) -> &'static str {
        match self {
            Self::Bind => "phone_bind",
            Self::Describe => "phone_describe",
            Self::Observe => "phone_observe",
            Self::Tap => "phone_tap",
            Self::Type => "phone_type",
            Self::Swipe => "phone_swipe",
            Self::Press => "phone_press",
            Self::PressKey => "phone_press_key",
            Self::OpenApp => "phone_open_app",
            Self::WaitFor => "phone_wait_for",
            Self::WaitGone => "phone_wait_gone",
            Self::WaitStable => "phone_wait_stable",
            Self::ClaimControl => "phone_claim_control",
            Self::ReleaseControl => "phone_release_control",
            Self::ReleaseHid => "phone_release_hid",
            Self::EmergencyStop => "phone_emergency_stop",
            Self::Batch => "phone_batch",
            Self::ListApps => "phone_list_apps",
            Self::Assert => "phone_assert",
            Self::Syslog => "phone_syslog",
            Self::Dnd => "phone_dnd",
            Self::Voiceover => "phone_voiceover",
        }
    }

    /// The owner's `remoteLiveAccess.devices` level this method needs: `view` to read the phone,
    /// `control` to send input or take control. `None` for the calls that only stop or give back
    /// (release, releaseHid, emergencyStop): they are allowed at every level, `off` included.
    pub fn need(self) -> Option<LiveAccessMode> {
        match self {
            Self::Bind
            | Self::Describe
            | Self::Observe
            | Self::WaitFor
            | Self::WaitGone
            | Self::WaitStable
            | Self::ListApps
            | Self::Assert => Some(LiveAccessMode::View),
            Self::Tap
            | Self::Type
            | Self::Swipe
            | Self::Press
            | Self::PressKey
            | Self::OpenApp
            | Self::ClaimControl
            | Self::Batch
            | Self::Syslog
            | Self::Dnd
            | Self::Voiceover => Some(LiveAccessMode::Control),
            Self::ReleaseControl | Self::ReleaseHid | Self::EmergencyStop => None,
        }
    }

    /// Input or control: changes the phone or its control lease. Such a request is an agent write
    /// on the owner (brain fence) and runs to its end even when the asking stream closes.
    pub fn is_input(self) -> bool {
        !matches!(
            self,
            Self::Bind
                | Self::Describe
                | Self::Observe
                | Self::WaitFor
                | Self::WaitGone
                | Self::WaitStable
                | Self::ListApps
                | Self::Assert
        )
    }

    /// The only `args` keys this method may carry: exactly what the guest's `screen.phone()` sends.
    pub fn arg_keys(self) -> &'static [&'static str] {
        match self {
            Self::Bind => &["deviceId"],
            Self::Observe => &[
                "includeMedia",
                "screenshot",
                "maxElements",
                "annotate",
                "ifChangedSince",
                "skipUnchanged",
                "unchangedFromImageRef",
            ],
            Self::ListApps => &["query", "filter"],
            Self::Syslog => &["bundleId", "lines", "sinceMs"],
            Self::Dnd | Self::Voiceover => &["enabled"],
            Self::Assert => &[
                "text",
                "gone",
                "label",
                "role",
                "value",
                "enabled",
                "foregroundBundle",
            ],
            Self::Tap => &["ref", "snapshotId", "x", "y"],
            Self::Type => &["ref", "snapshotId", "text"],
            Self::Swipe => &[
                "startX",
                "startY",
                "endX",
                "endY",
                "durationMs",
                "motion",
                "edge",
            ],
            Self::Press => &["button"],
            Self::PressKey => &["key"],
            Self::OpenApp => &["bundleId"],
            Self::WaitFor | Self::WaitGone => &["text", "timeoutMs"],
            Self::WaitStable => &["stableMs", "timeoutMs", "ignore"],
            Self::Batch => &[
                "steps",
                "expectedForegroundBundle",
                "stopOnFailure",
                "finalObserve",
            ],
            Self::Describe
            | Self::ClaimControl
            | Self::ReleaseControl
            | Self::ReleaseHid
            | Self::EmergencyStop => &[],
        }
    }
}

/// One kind of step inside [RemotePhoneMethod::Batch]. Closed: no secrets, auth handoffs, bind,
/// control or stop calls, and no nested batch. `sleep` is a step only, so it is no method and cannot
/// be sent as a call of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePhoneBatchStep {
    Method(RemotePhoneMethod),
    Sleep,
}

impl RemotePhoneBatchStep {
    pub fn from_wire(name: &str) -> Option<Self> {
        Some(Self::Method(match name {
            "tap" => RemotePhoneMethod::Tap,
            "type" => RemotePhoneMethod::Type,
            "swipe" => RemotePhoneMethod::Swipe,
            "press" => RemotePhoneMethod::Press,
            "press_key" => RemotePhoneMethod::PressKey,
            "open_app" => RemotePhoneMethod::OpenApp,
            "wait_for" => RemotePhoneMethod::WaitFor,
            "wait_gone" => RemotePhoneMethod::WaitGone,
            "wait_stable" => RemotePhoneMethod::WaitStable,
            "observe" => RemotePhoneMethod::Observe,
            "assert" => RemotePhoneMethod::Assert,
            "sleep" => return Some(Self::Sleep),
            _ => return None,
        }))
    }

    /// The only `args` keys this step may carry.
    pub fn arg_keys(self) -> &'static [&'static str] {
        match self {
            Self::Method(method) => method.arg_keys(),
            Self::Sleep => &["ms"],
        }
    }
}

/// Whether a batch's `finalObserve` is a flag, or an object of nothing but observe options.
pub fn is_valid_final_observe(value: &Value) -> bool {
    match value {
        Value::Bool(_) => true,
        Value::Object(options) => {
            let allowed = RemotePhoneMethod::Observe.arg_keys();
            options.keys().all(|key| allowed.contains(&key.as_str()))
        }
        _ => false,
    }
}

/// One `screen.phone()` call for a phone on the receiving machine. The binding (`deviceId`,
/// `controlEpoch`) is the one the owner returned to an earlier `bind`; the limits are what is left of
/// the calling cell's budgets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemotePhoneRequest {
    pub method: RemotePhoneMethod,
    /// The bound device: required for every method but `bind` (which picks it from `args`). A
    /// remote `emergencyStop` stops this one phone, never all of the owner's phones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub control_epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub args: Map<String, Value>,
    pub image_bytes: u32,
    pub return_bytes: u32,
    pub tree_bytes: u32,
    pub timeout_ms: u32,
}

/// Why a [RemotePhoneRequest] is refused before anything runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemotePhoneInvalid {
    /// An `args` key this method does not take (a secret handle included).
    UnknownArg,
    ArgsTooLarge,
    /// `deviceId` missing, empty, too long, or set on a `bind`.
    DeviceId,
    /// A budget above the screen cell's own maximum.
    Limits,
}

impl RemotePhoneInvalid {
    pub fn reason(self) -> &'static str {
        match self {
            Self::UnknownArg => "remote_phone_unknown_arg",
            Self::ArgsTooLarge => "remote_phone_args_too_large",
            Self::DeviceId => "remote_phone_bad_device",
            Self::Limits => "remote_phone_bad_limits",
        }
    }
}

impl RemotePhoneRequest {
    /// Checks the request's shape against its method. The owner runs it before anything else; the
    /// sender runs it before it dials, so a refused request is never sent.
    pub fn validate(&self) -> Result<(), RemotePhoneInvalid> {
        let allowed = self.method.arg_keys();
        if self.args.keys().any(|k| !allowed.contains(&k.as_str())) {
            return Err(RemotePhoneInvalid::UnknownArg);
        }
        let size = serde_json::to_vec(&self.args).map_or(usize::MAX, |b| b.len());
        if size > REMOTE_PHONE_ARGS_MAX_BYTES {
            return Err(RemotePhoneInvalid::ArgsTooLarge);
        }
        let device_ok =
            |id: &String| !id.trim().is_empty() && id.len() <= REMOTE_PHONE_DEVICE_ID_MAX;
        let device_valid = match (self.method, &self.device_id) {
            (RemotePhoneMethod::Bind, Some(_)) => false,
            (RemotePhoneMethod::Bind, None) => true,
            (_, Some(id)) => device_ok(id),
            (_, None) => false,
        };
        if !device_valid {
            return Err(RemotePhoneInvalid::DeviceId);
        }
        if self.image_bytes > crate::screen_run::SCREEN_IMAGE_BYTES
            || self.return_bytes > crate::screen_run::SCREEN_RETURN_BYTES
            || self.tree_bytes > crate::screen_run::SCREEN_TREE_BYTES
            || self.timeout_ms > REMOTE_PHONE_TIMEOUT_MAX_MS
        {
            return Err(RemotePhoneInvalid::Limits);
        }
        if self.method == RemotePhoneMethod::Batch {
            validate_remote_batch_args(&self.args)?;
        }
        Ok(())
    }
}

fn validate_remote_batch_args(args: &Map<String, Value>) -> Result<(), RemotePhoneInvalid> {
    if let Some(stop_flag) = args.get("stopOnFailure")
        && stop_flag != &Value::Bool(true)
    {
        return Err(RemotePhoneInvalid::UnknownArg);
    }
    if let Some(fg) = args.get("expectedForegroundBundle") {
        let ok = fg
            .as_str()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty() && s.len() <= 256);
        if !ok {
            return Err(RemotePhoneInvalid::UnknownArg);
        }
    }
    if args
        .get("finalObserve")
        .is_some_and(|v| !is_valid_final_observe(v))
    {
        return Err(RemotePhoneInvalid::UnknownArg);
    }
    let Some(steps) = args.get("steps").and_then(Value::as_array) else {
        return Err(RemotePhoneInvalid::UnknownArg);
    };
    if steps.is_empty() || steps.len() > REMOTE_PHONE_BATCH_MAX_STEPS {
        return Err(RemotePhoneInvalid::Limits);
    }
    let mut total_wait_ms: u64 = 0;
    for step in steps {
        let Some(obj) = step.as_object() else {
            return Err(RemotePhoneInvalid::UnknownArg);
        };
        if obj.keys().any(|k| k != "method" && k != "args") {
            return Err(RemotePhoneInvalid::UnknownArg);
        }
        let Some(step_kind) = obj
            .get("method")
            .and_then(Value::as_str)
            .and_then(RemotePhoneBatchStep::from_wire)
        else {
            return Err(RemotePhoneInvalid::UnknownArg);
        };
        let step_args = match obj.get("args") {
            None | Some(Value::Null) => None,
            Some(Value::Object(map)) => Some(map),
            Some(_) => return Err(RemotePhoneInvalid::UnknownArg),
        };
        let allowed = step_kind.arg_keys();
        if step_args.is_some_and(|map| map.keys().any(|k| !allowed.contains(&k.as_str()))) {
            return Err(RemotePhoneInvalid::UnknownArg);
        }
        let (key, max) = match step_kind {
            RemotePhoneBatchStep::Sleep => ("ms", REMOTE_PHONE_BATCH_SLEEP_MAX_MS),
            RemotePhoneBatchStep::Method(
                RemotePhoneMethod::WaitFor
                | RemotePhoneMethod::WaitGone
                | RemotePhoneMethod::WaitStable,
            ) => ("timeoutMs", u64::from(REMOTE_PHONE_TIMEOUT_MAX_MS)),
            RemotePhoneBatchStep::Method(_) => continue,
        };
        match step_args.and_then(|map| map.get(key)) {
            Some(value) => match value.as_u64() {
                Some(ms) if (1..=max).contains(&ms) => {
                    total_wait_ms = total_wait_ms.saturating_add(ms);
                }
                _ => return Err(RemotePhoneInvalid::Limits),
            },
            None if step_kind == RemotePhoneBatchStep::Sleep => {
                return Err(RemotePhoneInvalid::Limits);
            }
            None => {}
        }
    }
    if total_wait_ms > u64::from(REMOTE_PHONE_TIMEOUT_MAX_MS) {
        return Err(RemotePhoneInvalid::Limits);
    }
    Ok(())
}

/// Whether input could have reached the phone (the screen port's `Effect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RemotePhoneEffect {
    NotSent,
    Started,
    Unknown,
}

/// A screenshot taken by the call, outside `value`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemotePhoneImage {
    pub image_ref: String,
    pub mime_type: String,
    /// Base64 (standard alphabet, padded).
    pub data: String,
}

impl std::fmt::Debug for RemotePhoneImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemotePhoneImage")
            .field("image_ref", &self.image_ref)
            .field("mime_type", &self.mime_type)
            .field("data", &format_args!("<{} base64 bytes>", self.data.len()))
            .finish()
    }
}

/// The owner's answer to a [RemotePhoneRequest]. `refused` carries the owner's refusal token and its
/// own fixed texts; the sender keeps only tokens and bounded texts (see the screen port).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RemotePhoneOutcome {
    Ok {
        value: Value,
        effect: RemotePhoneEffect,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        image: Option<RemotePhoneImage>,
    },
    Refused {
        code: String,
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_step: Option<String>,
        effect: RemotePhoneEffect,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_code: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_action: Option<String>,
        /// How long to wait before retrying (a person on the owning machine is using the phone).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        retry_after_ms: Option<u64>,
    },
}

/// How the owner classifies the phone a remote call names (its device service's own row).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteDeviceClass {
    /// An iOS Simulator or Android emulator.
    Virtual,
    /// A physical phone; `remote_allowed` is the owner's `remoteAgentPhysicalDevices` switch.
    Physical { remote_allowed: bool },
    /// Not a device the owner's device service lists.
    Unknown,
}

#[cfg(test)]
#[path = "remote_phone_tests.rs"]
mod tests;
