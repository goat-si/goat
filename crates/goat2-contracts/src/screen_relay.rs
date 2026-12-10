//! Host <-> desktop tab relay (P3-S slice 2; design agreed with P3-B, contract owner P3-C).
//!
//! Electron main opens its own WebSocket to the host it is paired with and attaches as the
//! desktop screen relay ([crate::subscribe::ClientFrame::DesktopScreenAttach]). The host then
//! sends tab requests ([crate::subscribe::HostFrame::ScreenTabRequest]) on behalf of a screen
//! cell, and the desktop answers each through P3-B's automation port
//! (apps/desktop/src/preview/automation/AutomationPort.ts) with
//! [crate::subscribe::ClientFrame::ScreenTabReply], plus tab state events
//! ([crate::subscribe::ClientFrame::ScreenTabEvent]).
//!
//! Every frame here is LIVE ONLY: never logged, never in replay or resync, never in a
//! goat.jsonl line. Effects follow ScreenRunResult: a refused outcome means nothing was sent;
//! an unknown outcome (lost_channel, not_in_ledger, epoch_changed, or anything newer) means
//! the effect may have landed and the request is never replayed.
//!
//! Forward tolerance: op, outcome kind, refusal and unknown reasons, and event fields are open,
//! so an older desktop meeting a newer host keeps working; a desktop that receives an op it
//! does not know answers refused unsupported_op. The frames themselves are closed.

use crate::ThreadId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

mod inspect;
pub use inspect::*;

/// Maximum wire length of a side-channel PNG favicon data URL sent from the desktop screen relay.
pub const MAX_SURFACE_FAVICON_DATA_URL_LEN: usize = 12_288;

/// Bounded PNG `data:image/png;base64,...` favicon sent over the desktop screen relay side channel.
/// Custom `Debug` always redacts raw bytes so image payloads never enter trace/debug logs.
#[derive(Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "string")]
pub struct SurfaceFaviconDataUrl(#[schemars(length(min = 23, max = 12288))] String);

impl SurfaceFaviconDataUrl {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SurfaceFaviconDataUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "SurfaceFaviconDataUrl([redacted; {} bytes])",
            self.0.len()
        )
    }
}

impl<'de> Deserialize<'de> for SurfaceFaviconDataUrl {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        if raw.len() > MAX_SURFACE_FAVICON_DATA_URL_LEN
            || !raw.starts_with("data:image/png;base64,")
            || raw.len() <= "data:image/png;base64,".len()
        {
            return Err(serde::de::Error::custom("invalid surface favicon data url"));
        }
        Ok(Self(raw))
    }
}

/// The only relay protocol version. 2 since stage 3: requests carry budgetMs and deadlineAtMs
/// and ids name the host start; a version-1 peer is refused version_unsupported, never served.
pub const SCREEN_RELAY_VERSION: u8 = 2;
/// Longest request id ("<epoch>.host<attachSeq>:<seq>").
pub const SCREEN_RELAY_ID_MAX: usize = 128;
/// Longest url in a request.
pub const SCREEN_RELAY_URL_MAX_CHARS: usize = 8192;
/// Longest thread key ("<environmentId>:<threadId>").
pub const SCREEN_RELAY_THREAD_KEY_MAX_CHARS: usize = 513;
/// Longest tab id.
pub const SCREEN_RELAY_TAB_ID_MAX_CHARS: usize = 256;
/// Longest machine label in an attach.
pub const SCREEN_RELAY_MACHINE_MAX_CHARS: usize = 256;
/// Longest multiline text in a request (type_text / set_value / evaluate / etc.).
pub const SCREEN_RELAY_TEXT_MAX_CHARS: usize = 65_536;
/// Longest secret value sent over the live relay for host-mediated credential fills.
pub const SCREEN_RELAY_SECRET_MAX_CHARS: usize = 8_192;
/// Longest CSS / role selector in a request.
pub const SCREEN_RELAY_SELECTOR_MAX_CHARS: usize = 2_048;
/// Longest key name in a press_key request.
pub const SCREEN_RELAY_KEY_MAX_CHARS: usize = 64;
/// Longest short text label (frame id, keep reason, condition state).
pub const SCREEN_RELAY_SHORT_TEXT_MAX_CHARS: usize = 256;
/// Longest file path in an upload request.
pub const SCREEN_RELAY_FILE_PATH_MAX_CHARS: usize = 4_096;
/// Longest serialized reply value (observe / logs payloads); leaves room for the envelope
/// under [crate::limits::WS_MAX_CLIENT_MESSAGE_BYTES].
pub const SCREEN_RELAY_VALUE_MAX_BYTES: usize =
    crate::limits::WS_MAX_CLIENT_MESSAGE_BYTES - 64 * 1024;

const FAIL: &str = "invalid screen relay value";

/// An absent-only safe integer: absent reads as None, null is invalid.
pub(crate) fn present_safe_u64<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<u64>, D::Error> {
    crate::serde_util::safe_u64::deserialize(d).map(Some)
}

fn is_hex_epoch(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_digits(text: &str, max: usize) -> bool {
    (1..=max).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

fn no_controls(text: &str) -> bool {
    !text.chars().any(char::is_control)
}

fn allow_multiline_controls(text: &str) -> bool {
    text.chars()
        .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
}

/// A validated text value: built only through new() or deserialization, so a serialized value
/// is always valid.
macro_rules! relay_text {
    ($(#[$meta:meta])* $name:ident, $check:expr, $($schema:tt)*) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
        #[serde(transparent)]
        #[ts(type = "string")]
        pub struct $name(#[schemars($($schema)*)] String);

        impl $name {
            pub fn new(text: impl Into<String>) -> Option<Self> {
                let text = text.into();
                let check: fn(&str) -> bool = $check;
                check(&text).then_some(Self(text))
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let text = String::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
                Self::new(text).ok_or_else(|| serde::de::Error::custom(FAIL))
            }
        }
    };
}

relay_text!(
    /// "<32 lowercase hex epoch>.host<16 hex start>-<attachSeq>:<seq>": the epoch is the desktop
    /// automation port's (a new desktop process starts a new namespace); the client names this
    /// host start (random per start, not secret) and attachment, so a restarted host never reuses
    /// an id the desktop's ledger still holds. seq has at most 15 digits (P3-B's port
    /// REQUEST_ID_PATTERN).
    #[derive(Debug)]
    ScreenRelayRequestId,
    |t| t.len() <= SCREEN_RELAY_ID_MAX
        && t.split_once('.').is_some_and(|(epoch, rest)| {
            is_hex_epoch(epoch)
                && rest.strip_prefix("host").and_then(|r| r.split_once(':')).is_some_and(
                    |(client, seq)| {
                        client.split_once('-').is_some_and(|(start, attach)| {
                            is_hex(start, 16) && is_digits(attach, 20)
                        }) && is_digits(seq, 15)
                    },
                )
        }),
    length(max = 128), regex(pattern = r"^[0-9a-f]{32}\.host[0-9a-f]{16}-[0-9]{1,20}:[0-9]{1,15}$")
);

relay_text!(
    /// "<environmentId>:<threadId>": the thread whose automation port serves the request. The
    /// host derives it from the cell's run, never from cell input.
    #[derive(Debug)]
    ScreenRelayThreadKey,
    |t| t.chars().count() <= SCREEN_RELAY_THREAD_KEY_MAX_CHARS
        && t.split_once(':').is_some_and(|(env, thread)| {
            !env.is_empty()
                && !thread.is_empty()
                && !t.chars().any(|c| c.is_whitespace() || c == '\u{feff}')
        })
        && no_controls(t),
    length(min = 3, max = 513), regex(pattern = r"^[^\s:]+:\S+$")
);

relay_text!(
    /// A url for open / navigate, at most 8192 characters, no control characters.
    #[derive(Debug)]
    ScreenRelayUrl,
    |t| (1..=SCREEN_RELAY_URL_MAX_CHARS).contains(&t.chars().count()) && no_controls(t),
    length(min = 1, max = 8192)
);

relay_text!(
    /// The desktop's tab id.
    #[derive(Debug)]
    ScreenRelayTabId,
    |t| (1..=SCREEN_RELAY_TAB_ID_MAX_CHARS).contains(&t.chars().count()) && no_controls(t),
    length(min = 1, max = 256)
);

relay_text!(
    /// The desktop automation port's epoch (32 lowercase hex, random per desktop process).
    #[derive(Debug)]
    ScreenRelayEpoch,
    is_hex_epoch,
    length(min = 32, max = 32), regex(pattern = r"^[0-9a-f]{32}$")
);

relay_text!(
    /// A label for the attaching machine (display only).
    #[derive(Debug)]
    ScreenRelayMachine,
    |t| (1..=SCREEN_RELAY_MACHINE_MAX_CHARS).contains(&t.chars().count()) && no_controls(t),
    length(min = 1, max = 256)
);

relay_text!(
    /// Text payload for tab interactions (0..=65536 chars; allows \n, \r, \t, forbids other control chars).
    /// Custom Debug prints only byte length so typed text and evaluate source stay out of logs.
    ScreenRelayText,
    |t| t.chars().count() <= SCREEN_RELAY_TEXT_MAX_CHARS && allow_multiline_controls(t),
    length(max = 65536)
);

impl std::fmt::Debug for ScreenRelayText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ScreenRelayText(<{} bytes>)", self.0.len())
    }
}

relay_text!(
    /// Secret value for host-mediated tab credential fills (1..=8192 chars, no control chars
    /// other than \n, \r, \t). Custom Debug is always redacted so values never reach logs.
    ScreenRelaySecretValue,
    |t| (1..=SCREEN_RELAY_SECRET_MAX_CHARS).contains(&t.chars().count())
        && allow_multiline_controls(t),
    length(min = 1, max = 8192)
);

impl std::fmt::Debug for ScreenRelaySecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ScreenRelaySecretValue(<redacted>)")
    }
}

relay_text!(
    /// A CSS or role selector for tab interactions (1..=2048 chars, no control chars).
    #[derive(Debug)]
    ScreenRelaySelector,
    |t| (1..=SCREEN_RELAY_SELECTOR_MAX_CHARS).contains(&t.chars().count()) && no_controls(t),
    length(min = 1, max = 2048)
);

relay_text!(
    /// A key name for press_key (1..=64 chars, no control chars).
    #[derive(Debug)]
    ScreenRelayKey,
    |t| (1..=SCREEN_RELAY_KEY_MAX_CHARS).contains(&t.chars().count()) && no_controls(t),
    length(min = 1, max = 64)
);

relay_text!(
    /// A short single-line text value (1..=256 chars, no control chars).
    #[derive(Debug)]
    ScreenRelayShortText,
    |t| (1..=SCREEN_RELAY_SHORT_TEXT_MAX_CHARS).contains(&t.chars().count()) && no_controls(t),
    length(min = 1, max = 256)
);

relay_text!(
    /// A local file path for tab uploads (1..=4096 chars, no control chars).
    #[derive(Debug)]
    ScreenRelayFilePath,
    |t| (1..=SCREEN_RELAY_FILE_PATH_MAX_CHARS).contains(&t.chars().count()) && no_controls(t),
    length(min = 1, max = 4096)
);

mod leapfrog;
pub use leapfrog::*;
mod ergonomics;
pub use ergonomics::*;

relay_text!(
    /// Absolute path to the computer-use helper application bundle.
    #[derive(Debug)]
    PermissionGuideBundlePath,
    |t| (1..=4096).contains(&t.encode_utf16().count()) && t.starts_with('/') && t.ends_with(".app"),
    length(min = 1, max = 4096), regex(pattern = r"^/[\s\S]*\.app$(?![\s\S])")
);

relay_text!(
    /// A trimmed, nonblank, single-line display name.
    #[derive(Debug)]
    PermissionGuideName,
    |t| (1..=128).contains(&t.encode_utf16().count()) && t.trim() == t && !t.is_empty() && no_controls(t) && !t.contains(['\u{2028}', '\u{2029}']),
    length(min = 1, max = 128), regex(pattern = r"^[^\s\x00-\x1f\x7f-\x9f\u2028\u2029](?:[^\x00-\x1f\x7f-\x9f\u2028\u2029]*[^\s\x00-\x1f\x7f-\x9f\u2028\u2029])?$")
);

/// The helper app the user can add in macOS System Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PermissionGuideTarget {
    pub bundle_path: PermissionGuideBundlePath,
    pub name: PermissionGuideName,
}

crate::open_enum! {
    /// One permission per guide; unknown permissions are refused as unsupported.
    pub enum PermissionGuidePermission {
        Accessibility => "accessibility",
        ScreenRecording => "screen_recording",
    }
}

crate::open_enum! {
    /// Why no guide was sent. Unknown reasons remain readable.
    pub enum PermissionGuideRefusalReason {
        Expired => "expired",
        Unsupported => "unsupported",
        NotAuthorized => "not_authorized",
        Unavailable => "unavailable",
    }
}

/// The literal true, required on a refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TS, JsonSchema)]
#[ts(type = "true")]
#[schemars(with = "bool", extend("const" = true))]
pub struct NothingSent;
impl Serialize for NothingSent {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bool(true)
    }
}
impl<'de> Deserialize<'de> for NothingSent {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        if bool::deserialize(d)? {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom(FAIL))
        }
    }
}

/// Desktop's answer; shown means the guide is open, never that a grant exists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PermissionGuideOutcome {
    Shown {},
    AlreadyGranted {},
    Refused {
        reason: PermissionGuideRefusalReason,
        nothing_sent: NothingSent,
    },
    #[serde(untagged)]
    Other(PermissionGuideOutcomeOther),
}

const GUIDE_OUTCOMES: [&str; 3] = ["shown", "already_granted", "refused"];
/// An unrecognised outcome, preserved without claiming nothing was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = unknown_guide_outcome_schema)]
pub struct PermissionGuideOutcomeOther {
    #[ts(type = "string & { readonly __unknownPermissionGuideOutcome: unique symbol }")]
    pub kind: String,
    #[serde(flatten)]
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
}
fn unknown_guide_outcome_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert("kind".into(), serde_json::json!({"type":"string", "minLength":1, "maxLength":64, "not":{"enum": GUIDE_OUTCOMES}}));
    }
    if let Some(object) = schema.as_object_mut() {
        object.insert(
            "not".into(),
            serde_json::json!({"required":["nothingSent"]}),
        );
    }
}
impl<'de> Deserialize<'de> for PermissionGuideOutcomeOther {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)
            .map_err(|_| serde::de::Error::custom(FAIL))?;
        if value.contains_key("nothingSent") {
            return Err(serde::de::Error::custom(FAIL));
        }
        let kind = value
            .remove("kind")
            .and_then(|v| v.as_str().map(str::to_owned))
            .filter(|k| {
                (1..=64).contains(&k.chars().count()) && !GUIDE_OUTCOMES.contains(&k.as_str())
            })
            .ok_or_else(|| serde::de::Error::custom(FAIL))?;
        Ok(Self {
            kind,
            fields: value.into_iter().collect(),
        })
    }
}

/// Open set of relay capabilities, with unique printable ASCII tokens without spaces.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "Array<string>")]
pub struct ScreenRelayCapabilities(
    #[schemars(extend("maxItems" = 16, "uniqueItems" = true, "items" = {"type":"string", "minLength":1, "maxLength":64, "pattern":"^[!-~]+$"}))]
     Vec<String>,
);
impl ScreenRelayCapabilities {
    pub fn new(values: Vec<String>) -> Option<Self> {
        let mut seen = std::collections::HashSet::new();
        (values.len() <= 16
            && values.iter().all(|s| {
                (1..=64).contains(&s.len())
                    && s.bytes().all(|b| (b'!'..=b'~').contains(&b))
                    && seen.insert(s.clone())
            }))
        .then_some(Self(values))
    }
    pub fn as_slice(&self) -> &[String] {
        &self.0
    }
}
impl<'de> Deserialize<'de> for ScreenRelayCapabilities {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::new(Vec::<String>::deserialize(d)?).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

fn is_credential(text: &str) -> bool {
    text.len() == 43
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The relay credential the host minted and wrote only to host.json (base64url of 32 random
/// bytes, no padding). Secret: Debug prints a redaction; never log or persist it. It has no Hash
/// and no ordering, and its equality (needed by the frame's derived PartialEq) compares in
/// constant time; the host checks it with [ScreenRelayCredential::verify].
#[derive(Clone, Serialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "string")]
pub struct ScreenRelayCredential(
    #[schemars(length(min = 43, max = 43), regex(pattern = r"^[A-Za-z0-9_-]{43}$"))] String,
);

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl ScreenRelayCredential {
    pub fn new(text: impl Into<String>) -> Option<Self> {
        let text = text.into();
        is_credential(&text).then_some(Self(text))
    }
    /// Whether this credential is the expected one, compared in constant time.
    pub fn verify(&self, expected: &str) -> bool {
        constant_time_eq(self.0.as_bytes(), expected.as_bytes())
    }
    /// The secret text, for the one place that writes it (host.json) or sends it (the attach).
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl PartialEq for ScreenRelayCredential {
    fn eq(&self, other: &Self) -> bool {
        constant_time_eq(self.0.as_bytes(), other.0.as_bytes())
    }
}
impl Eq for ScreenRelayCredential {}

impl<'de> Deserialize<'de> for ScreenRelayCredential {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
        Self::new(text).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

impl std::fmt::Debug for ScreenRelayCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ScreenRelayCredential(<redacted>)")
    }
}

/// A tab on the desktop, as P3-B's port names it: the thread, the tab and its generation (a
/// replaced page gets the next generation; an older generation is stale).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabRef {
    pub thread_id: ThreadId,
    pub tab_id: ScreenRelayTabId,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub generation: u64,
}

/// Back or forward in a tab's history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabHistoryDirection {
    Back,
    Forward,
}

/// Lowering-only caps for an observation (P3-B's observe() limits).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabObserveLimits {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32")]
    pub elements: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "u32")]
    pub total_chars: Option<u32>,
}

/// Mouse button for tab click operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabMouseButton {
    Left,
    Right,
}

/// Keyboard modifier for click and press_key operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabModifier {
    Alt,
    #[serde(rename = "ctrl")]
    Control,
    Meta,
    Shift,
}

/// Selection placement for select_text operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabTextSelection {
    Text,
    CursorBefore,
    CursorAfter,
}

/// Output format for read_page and fetch operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabReadFormat {
    Markdown,
    Text,
}

/// Encoded image format for tab screenshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabImageFormat {
    Png,
    Jpeg,
}

/// Cropped viewport region for a tab screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabScreenshotRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Kind of single-value secret fill dispatched over the live relay.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabSecretFillKind {
    Secret,
    OneTimeCode,
}

crate::open_enum! {
    /// Page load state accepted by verify_state and wait_for (nav phase or Playwright load state).
    pub enum ScreenTabLoadState {
        Idle => "idle",
        Loading => "loading",
        Loaded => "loaded",
        Failed => "failed",
        Load => "load",
        DomContentLoaded => "domContentLoaded",
        NetworkIdle => "networkIdle",
    }
}

/// An observed DOM element reference inside a tab.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabElementRef {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayShortText")]
    pub frame_id: Option<ScreenRelayShortText>,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub backend_node_id: u64,
}

/// Coordinate space of a tab point (`css` viewport pixels vs `screenshot` image pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabCoordinateSpace {
    Css,
    Screenshot,
}

/// Viewport point coordinates inside a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabPoint {
    pub x: i32,
    pub y: i32,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    pub coordinate_space: Option<ScreenTabCoordinateSpace>,
}

/// How an action identifies an element or location inside a tab.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScreenTabTarget {
    Ref { element_ref: ScreenTabElementRef },
    Selector { selector: ScreenRelaySelector },
    Point { point: ScreenTabPoint },
}

/// State condition checked by verify_state and wait_for.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabCondition {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayText")]
    pub text: Option<ScreenRelayText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayUrl")]
    pub url_includes: Option<ScreenRelayUrl>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayUrl")]
    pub url_glob: Option<ScreenRelayUrl>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabLoadState")]
    pub load_state: Option<ScreenTabLoadState>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayText")]
    pub value: Option<ScreenRelayText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabTarget")]
    pub target: Option<ScreenTabTarget>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub enabled: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub checked: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub selected: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayShortText")]
    pub state: Option<ScreenRelayShortText>,
}

/// What the host asks the desktop to do with a thread's tabs, tagged by op.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScreenTabRequest {
    /// Open an agent tab for the thread (port openAgentTab).
    Open { url: ScreenRelayUrl },
    /// Close an agent tab (closeAgentTab).
    Close { tab_ref: ScreenTabRef },
    /// Navigate a tab (navigate).
    Navigate {
        tab_ref: ScreenTabRef,
        url: ScreenRelayUrl,
    },
    /// Go back or forward (history).
    History {
        tab_ref: ScreenTabRef,
        direction: ScreenTabHistoryDirection,
    },
    /// Read the page (observe).
    Observe {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabObserveLimits")]
        limits: Option<ScreenTabObserveLimits>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        interactive_only: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        full_page: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelaySelector")]
        scope: Option<ScreenRelaySelector>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabObserveQuery")]
        query: Option<ScreenTabObserveQuery>,
    },
    /// Read console and network logs after a sequence number or timestamp (logs).
    Logs {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            serialize_with = "crate::serde_util::safe_u64_opt::serialize",
            deserialize_with = "present_safe_u64"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64")]
        since: Option<u64>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            serialize_with = "crate::serde_util::safe_u64_opt::serialize",
            deserialize_with = "present_safe_u64"
        )]
        #[ts(optional, as = "Option<u64>")]
        #[schemars(with = "u64")]
        since_timestamp_ms: Option<u64>,
    },
    /// Ask again for an earlier request's receipt after a lost reply (receipt).
    Receipt { request_id: ScreenRelayRequestId },
    /// Click an element, selector, or viewport point.
    Click {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabMouseButton")]
        button: Option<ScreenTabMouseButton>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u8")]
        count: Option<u8>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<ScreenTabModifier>")]
        modifiers: Option<Vec<ScreenTabModifier>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        checked: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        timeout_ms: Option<u32>,
    },
    /// Hover the pointer over an element, selector, or viewport point.
    Hover {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        timeout_ms: Option<u32>,
    },
    /// Type text into the focused element or an optional target.
    TypeText {
        tab_ref: ScreenTabRef,
        text: ScreenRelayText,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
    },
    /// Press a key with optional modifiers.
    PressKey {
        tab_ref: ScreenTabRef,
        key: ScreenRelayKey,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<ScreenTabModifier>")]
        modifiers: Option<Vec<ScreenTabModifier>>,
    },
    /// Scroll the viewport or an optional target.
    Scroll {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "i32")]
        delta_x: Option<i32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "i32")]
        delta_y: Option<i32>,
    },
    /// Replace an input field's value directly.
    SetValue {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        text: ScreenRelayText,
    },
    /// Drag from one target to another, optionally through a path of points and in a given
    /// number of intermediate pointer moves.
    Drag {
        tab_ref: ScreenTabRef,
        from: ScreenTabTarget,
        to: ScreenTabTarget,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabDragSteps")]
        steps: Option<ScreenTabDragSteps>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabDragPath")]
        path: Option<ScreenTabDragPath>,
    },
    /// Select text or place a caret inside a target.
    SelectText {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        text: ScreenRelayText,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        occurrence: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        prefix: Option<ScreenRelayText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        suffix: Option<ScreenRelayText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTextSelection")]
        selection: Option<ScreenTabTextSelection>,
    },
    /// Check a tab condition immediately without waiting.
    VerifyState {
        tab_ref: ScreenTabRef,
        condition: Box<ScreenTabCondition>,
    },
    /// Capture a PNG or JPEG screenshot of the tab.
    Screenshot {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabScreenshotRegion")]
        region: Option<ScreenTabScreenshotRegion>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabImageFormat")]
        format: Option<ScreenTabImageFormat>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u8")]
        quality: Option<u8>,
    },
    /// List open tabs for this thread.
    ListTabs {},
    /// Select an existing tab by id, url, mentionId, or identity.
    SelectTab {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayTabId")]
        tab_id: Option<ScreenRelayTabId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayUrl")]
        url: Option<ScreenRelayUrl>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayTabId")]
        mention_id: Option<ScreenRelayTabId>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayTabId")]
        identity: Option<ScreenRelayTabId>,
    },
    /// Claim agent control over a tab.
    Claim { tab_ref: ScreenTabRef },
    /// Mark a tab to keep open after the turn ends.
    Keep {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        reason: Option<ScreenRelayShortText>,
    },
    /// Reload the tab.
    Reload {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        ignore_cache: Option<bool>,
    },
    /// Read current tab status (url, title, nav phase, controller).
    Status { tab_ref: ScreenTabRef },
    /// Extract readable page text.
    ReadPage {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        max_chars: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabReadFormat")]
        format: Option<ScreenTabReadFormat>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        offset: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        revision: Option<ScreenRelayShortText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        max_bytes: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        settle_ms: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        timeout_ms: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelaySelector")]
        scope: Option<ScreenRelaySelector>,
    },
    /// Choose an option in a select control.
    Select {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        value: Option<ScreenRelayText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        label: Option<ScreenRelayText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<ScreenRelayText>")]
        values: Option<Vec<ScreenRelayText>>,
    },
    /// Wait for a tab condition to be met.
    WaitFor {
        tab_ref: ScreenTabRef,
        condition: Box<ScreenTabCondition>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        timeout_ms: Option<u32>,
    },
    /// Evaluate a JavaScript expression in the tab.
    Evaluate {
        tab_ref: ScreenTabRef,
        expression: ScreenRelayText,
    },
    /// Accept or dismiss an open JavaScript dialog.
    Dialog {
        tab_ref: ScreenTabRef,
        accept: bool,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayText")]
        prompt_text: Option<ScreenRelayText>,
    },
    /// Attach local files to a file input element.
    Upload {
        tab_ref: ScreenTabRef,
        target: ScreenTabTarget,
        files: Vec<ScreenRelayFilePath>,
    },
    /// Fetch a URL inside the tab's page context.
    Fetch {
        tab_ref: ScreenTabRef,
        url: ScreenRelayUrl,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabReadFormat")]
        format: Option<ScreenTabReadFormat>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32")]
        max_chars: Option<u32>,
    },
    /// Fill a single secret or one-time code directly into the page without exposing it to JS.
    FillSecret {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        origin: ScreenRelayUrl,
        kind: ScreenTabSecretFillKind,
        value: ScreenRelaySecretValue,
    },
    /// Fill a saved login credential directly into the page without exposing it to JS.
    FillLogin {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        origin: ScreenRelayUrl,
        username: ScreenRelaySecretValue,
        password: ScreenRelaySecretValue,
    },
    /// Fill a saved payment card directly into the page without exposing it to JS.
    FillCard {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabTarget")]
        target: Option<ScreenTabTarget>,
        origin: ScreenRelayUrl,
        number: ScreenRelaySecretValue,
        expiry_month: ScreenRelaySecretValue,
        expiry_year: ScreenRelaySecretValue,
        cvc: ScreenRelaySecretValue,
        name: ScreenRelaySecretValue,
    },
    /// Capture a redacted live-preview JPEG frame of a browser tab for operator/phone live view.
    /// Runs the same capture-time secret redaction as `Screenshot` and fails closed on any
    /// unverified frame, active secret fence, or open DevTools. Never returns page title or URL.
    LiveFrame {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u32", range(min = 16, max = 960))]
        max_width: Option<u32>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "u8", range(min = 1, max = 100))]
        quality: Option<u8>,
        /// When true, permits capturing a redacted frame while `controller == "human"` because a
        /// paired operator holds an active live-view takeover lease on this tab.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "bool")]
        allow_human_owner: Option<bool>,
    },
    /// Host-only paired-person live-view takeover: transitions tab controller to `"human"`, ends
    /// active agent leases (`user_in_control`), and returns CSS viewport dimensions. Never exposed
    /// to MCP or `screen_run`.
    HumanTakeControl { tab_ref: ScreenTabRef },
    /// Host-only paired-person live-view release: releases all held keys/mouse buttons and clears
    /// the remote human takeover lease so the agent can resume. Never exposed to MCP or `screen_run`.
    HumanReleaseControl { tab_ref: ScreenTabRef },
    /// Host-only paired-person interactive browser input dispatched while a live-view takeover
    /// lease is held. Never exposed to MCP or `screen_run`.
    HumanInput {
        tab_ref: ScreenTabRef,
        event: crate::LiveViewInputEvent,
    },
    /// Host-only paired-person browser navigation dispatched from an interactive live view
    /// without releasing human takeover to the agent or tripping agent collab guards. Never
    /// exposed to MCP or `screen_run`.
    HumanNavigate {
        tab_ref: ScreenTabRef,
        url: ScreenRelayUrl,
    },
    /// Emulate a viewport, color scheme, reduced motion or network conditions on the tab, or
    /// clear them (reset). The desktop also clears them when the agent's hold on the tab ends.
    Emulate {
        tab_ref: ScreenTabRef,
        emulation: ScreenTabEmulation,
    },
    /// Read the tab's recorded HTTP requests (redacted, bounded).
    Network {
        tab_ref: ScreenTabRef,
        query: ScreenTabNetworkQuery,
    },
    /// Read the tab's recorded WebSocket frames (redacted, bounded).
    WsFrames {
        tab_ref: ScreenTabRef,
        query: ScreenTabWsQuery,
    },
    /// One-call site analysis: timing, endpoints, failures, DOM counts, storage key names.
    Analyze { tab_ref: ScreenTabRef },
    /// Open an agent tab in a named or in-memory browser profile. A separate op so an older
    /// desktop answers unsupported_op instead of opening the page in the default profile.
    OpenWithProfile {
        url: ScreenRelayUrl,
        profile: ScreenTabProfile,
    },
    /// Poll a read-only expression (V8 refuses side effects) until it is truthy.
    WaitForFunction {
        tab_ref: ScreenTabRef,
        expression: ScreenRelayText,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabFunctionWaitMs")]
        timeout_ms: Option<ScreenTabFunctionWaitMs>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabPollingMs")]
        polling_ms: Option<ScreenTabPollingMs>,
    },
    /// Wait for a download the tab started (each download answers one wait).
    WaitForDownload {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        filename: Option<ScreenRelayShortText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayShortText")]
        url_includes: Option<ScreenRelayShortText>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabDownloadWaitMs")]
        timeout_ms: Option<ScreenTabDownloadWaitMs>,
    },
    /// Print the tab to a bounded PDF (fenced like a screenshot; refused on a page secret).
    Pdf {
        tab_ref: ScreenTabRef,
        pdf: ScreenTabPdfOptions,
    },
    /// The tab's recorded HTTP requests as HAR 1.2, built from the redacted network record.
    ExportHar {
        tab_ref: ScreenTabRef,
        query: ScreenTabHarQuery,
    },
    /// Intercept matching requests on the tab's own debugger session (fail-open; cleared when
    /// the cell ends or the agent's hold ends).
    Route {
        tab_ref: ScreenTabRef,
        route: ScreenTabRouteSpec,
    },
    /// Remove one route (by pattern) or every route of the tab, letting held requests go on.
    Unroute {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabRoutePattern")]
        pattern: Option<ScreenTabRoutePattern>,
    },
    /// Clear site storage of the tab's current origin only (absent storages means every kind).
    /// Refused while a person controls the tab or when the origin is blocked.
    ClearStorage {
        tab_ref: ScreenTabRef,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabStorageKinds")]
        storages: Option<ScreenTabStorageKinds>,
    },
    /// An op from a newer host, preserved unchanged. The desktop answers refused
    /// unsupported_op without doing anything.
    #[serde(untagged)]
    Unknown(ScreenTabRequestUnknown),
}

const KNOWN_OPS: &[&str] = &[
    "open",
    "close",
    "navigate",
    "history",
    "observe",
    "logs",
    "receipt",
    "click",
    "hover",
    "type_text",
    "press_key",
    "scroll",
    "set_value",
    "drag",
    "select_text",
    "verify_state",
    "screenshot",
    "list_tabs",
    "select_tab",
    "claim",
    "keep",
    "reload",
    "status",
    "read_page",
    "select",
    "wait_for",
    "evaluate",
    "dialog",
    "upload",
    "fetch",
    "fill_secret",
    "fill_login",
    "fill_card",
    "live_frame",
    "human_take_control",
    "human_release_control",
    "human_input",
    "emulate",
    "network",
    "ws_frames",
    "analyze",
    "open_with_profile",
    "wait_for_function",
    "wait_for_download",
    "pdf",
    "export_har",
    "route",
    "unroute",
    "clear_storage",
];

/// An unrecognised op and its uninterpreted fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = unknown_op_schema)]
pub struct ScreenTabRequestUnknown {
    #[ts(type = "string & { readonly __unknownScreenTabOp: unique symbol }")]
    pub op: String,
    #[serde(flatten)]
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
}

fn unknown_op_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert(
            "op".into(),
            serde_json::json!({"type":"string", "minLength":1, "maxLength":64, "not":{"enum": KNOWN_OPS}}),
        );
    }
}

impl<'de> Deserialize<'de> for ScreenTabRequestUnknown {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)
            .map_err(|_| serde::de::Error::custom(FAIL))?;
        let op = value
            .remove("op")
            .and_then(|v| v.as_str().map(str::to_owned))
            .filter(|op| (1..=64).contains(&op.len()) && !KNOWN_OPS.contains(&op.as_str()))
            .ok_or_else(|| serde::de::Error::custom(FAIL))?;
        Ok(Self {
            op,
            fields: value.into_iter().collect(),
        })
    }
}

crate::open_enum! {
    /// Why the desktop refused a request; nothing was sent. Mirrors P3-B's refusal reasons.
    pub enum ScreenTabRefusalReason {
        StaleGeneration => "stale_generation",
        UserInControl => "user_in_control",
        TabClosed => "tab_closed",
        DevtoolsOpen => "devtools_open",
        LeaseLost => "lease_lost",
        NotOwner => "not_owner",
        NotInControl => "not_in_control",
        MethodNotAllowed => "method_not_allowed",
        ParamsNotAllowed => "params_not_allowed",
        RequestIdRequired => "request_id_required",
        RequestIdReused => "request_id_reused",
        TabLimit => "tab_limit",
        NoHistoryEntry => "no_history_entry",
        CaptureTimeout => "capture_timeout",
        CaptureSurfaceUnavailable => "capture_surface_unavailable",
        ImageTooLarge => "image_too_large",
        Unavailable => "unavailable",
        RedactionRefused => "redaction_refused",
        RedactionHistoryLost => "redaction_history_lost",
        TransientFrameNavigation => "transient_frame_navigation",
        Disconnected => "disconnected",
        UnsupportedOp => "unsupported_op",
        VersionUnsupported => "version_unsupported",
        NotAuthorized => "not_authorized",
        Expired => "expired",
        /// The URL, or the page the tab is on, is a blocked browser host (Track 6A-2).
        BlockedHost => "blocked_host",
        /// Blocked browser hosts are set but the attached browser cannot enforce them (Track 6A-2).
        BlockedHostsUnsupported => "blocked_hosts_unsupported",
    }
}

crate::open_enum! {
    /// Why the desktop cannot say whether a request took effect: it may have landed, and the
    /// host never replays it.
    pub enum ScreenTabUnknownReason {
        LostChannel => "lost_channel",
        NotInLedger => "not_in_ledger",
        EpochChanged => "epoch_changed",
    }
}

crate::open_enum! {
    /// The kind of a port receipt.
    pub enum ScreenTabReceiptKind {
        Refused => "refused",
        Dispatched => "dispatched",
        LostTrack => "unknown",
    }
}

/// A port receipt for an effecting request (P3-B's ledger).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabReceipt {
    pub kind: ScreenTabReceiptKind,
    pub request_id: ScreenRelayRequestId,
}

/// A bounded JSON payload (observe / logs results in P3-B's own schema). Its serialized size
/// stays under [SCREEN_RELAY_VALUE_MAX_BYTES] on read and write. Debug prints only its size
/// (page content and logs stay out of debug output).
#[derive(Clone, PartialEq, Eq, TS, JsonSchema)]
#[ts(type = "unknown")]
#[schemars(transparent)]
pub struct ScreenRelayValue(serde_json::Value);

impl std::fmt::Debug for ScreenRelayValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let size = serde_json::to_vec(&self.0).map_or(0, |b| b.len());
        write!(f, "ScreenRelayValue(<{size} bytes>)")
    }
}

impl ScreenRelayValue {
    pub fn new(value: serde_json::Value) -> Option<Self> {
        // Absent means no value; a JSON null payload is not a second spelling of it.
        if value.is_null() {
            return None;
        }
        let size = serde_json::to_vec(&value).map_or(usize::MAX, |b| b.len());
        (size <= SCREEN_RELAY_VALUE_MAX_BYTES).then_some(Self(value))
    }
    pub fn as_value(&self) -> &serde_json::Value {
        &self.0
    }
}

impl Serialize for ScreenRelayValue {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(s)
    }
}

impl<'de> Deserialize<'de> for ScreenRelayValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value =
            serde_json::Value::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
        Self::new(value).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// How a request ended, tagged by kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ScreenTabOutcome {
    /// Done. open answers the new tab's ref; observe and logs answer a value (truncated when
    /// the desktop cut it to fit); effecting ops carry the port receipt.
    Ok {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabRef")]
        tab_ref: Option<ScreenTabRef>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenRelayValue")]
        value: Option<ScreenRelayValue>,
        #[serde(default)]
        truncated: bool,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabReceipt")]
        receipt: Option<ScreenTabReceipt>,
    },
    /// Refused before anything was sent.
    Refused {
        reason: ScreenTabRefusalReason,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabReceipt")]
        receipt: Option<ScreenTabReceipt>,
    },
    /// The desktop cannot tell: possibly landed, never replayed.
    Unknown { reason: ScreenTabUnknownReason },
    /// An outcome kind from a newer desktop: treated as unknown (possibly landed).
    #[serde(untagged)]
    Other(ScreenTabOutcomeOther),
}

const KNOWN_OUTCOMES: [&str; 3] = ["ok", "refused", "unknown"];

/// An unrecognised outcome kind and its uninterpreted fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = unknown_outcome_schema)]
pub struct ScreenTabOutcomeOther {
    #[ts(type = "string & { readonly __unknownScreenTabOutcome: unique symbol }")]
    pub kind: String,
    #[serde(flatten)]
    pub fields: std::collections::BTreeMap<String, serde_json::Value>,
}

fn unknown_outcome_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert(
            "kind".into(),
            serde_json::json!({"type":"string", "minLength":1, "maxLength":64, "not":{"enum": KNOWN_OUTCOMES}}),
        );
    }
    // A newer outcome may have landed: it never carries nothingSent (serde rejects it too).
    if let Some(object) = schema.as_object_mut() {
        object.insert(
            "not".into(),
            serde_json::json!({"required": ["nothingSent"]}),
        );
    }
}

impl<'de> Deserialize<'de> for ScreenTabOutcomeOther {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)
            .map_err(|_| serde::de::Error::custom(FAIL))?;
        // A newer outcome may have landed: it can never say nothing was sent.
        if value.contains_key("nothingSent") {
            return Err(serde::de::Error::custom(FAIL));
        }
        let kind = value
            .remove("kind")
            .and_then(|v| v.as_str().map(str::to_owned))
            .filter(|k| {
                (1..=64).contains(&k.chars().count()) && !KNOWN_OUTCOMES.contains(&k.as_str())
            })
            .ok_or_else(|| serde::de::Error::custom(FAIL))?;
        Ok(Self {
            kind,
            fields: value.into_iter().collect(),
        })
    }
}

impl ScreenTabOutcome {
    /// Only a refusal proves nothing was sent; every other outcome, including one from a newer
    /// desktop, may have landed.
    pub fn nothing_sent(&self) -> bool {
        matches!(self, Self::Refused { .. })
    }
}

crate::open_enum! {
    /// What a tab event reports.
    pub enum ScreenTabEventKind {
        State => "state",
        LeaseLost => "lease_lost",
        Overflow => "overflow",
    }
}

crate::open_enum! {
    /// Who controls a tab (P3-B's controller).
    pub enum ScreenTabController {
        Agent => "agent",
        Human => "human",
        Nobody => "none",
    }
}

crate::open_enum! {
    /// Why a tab's state changed (P3-B's reset).
    pub enum ScreenTabReset {
        Opened => "opened",
        Navigated => "navigated",
        GuestReplaced => "guest_replaced",
        TakenOver => "taken_over",
        Returned => "returned",
        Closed => "closed",
    }
}

crate::open_enum! {
    /// A tab's navigation phase (P3-B's AutomationNavState.phase).
    pub enum ScreenTabNavPhase {
        Idle => "idle",
        Loading => "loading",
        Loaded => "loaded",
        Failed => "failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tab() -> serde_json::Value {
        json!({"threadId":"t","tabId":"a","generation":1})
    }

    fn target_ref() -> serde_json::Value {
        json!({"kind":"ref","elementRef":{"frameId":"f1","backendNodeId":42}})
    }

    fn target_selector() -> serde_json::Value {
        json!({"kind":"selector","selector":"button.submit"})
    }

    fn target_point() -> serde_json::Value {
        json!({"kind":"point","point":{"x":10,"y":20}})
    }

    /// The hand-kept KNOWN_OPS / KNOWN_OUTCOMES lists match the variants' wire tags, and the
    /// Unknown / Other fallbacks refuse every one of them.
    #[test]
    fn known_lists_match_the_variants_and_fallbacks_refuse_them() {
        let ops = [
            json!({"op":"open","url":"u"}),
            json!({"op":"close","tabRef":tab()}),
            json!({"op":"navigate","tabRef":tab(),"url":"u"}),
            json!({"op":"history","tabRef":tab(),"direction":"forward"}),
            json!({"op":"observe","tabRef":tab(),"interactiveOnly":true,"fullPage":false,"scope":"#main"}),
            json!({"op":"logs","tabRef":tab(),"sinceTimestampMs":1700000000000u64}),
            json!({"op":"receipt","requestId":"0123456789abcdef0123456789abcdef.host0123456789abcdef-1:1"}),
            json!({"op":"click","tabRef":tab(),"target":target_ref(),"button":"left","count":2,"modifiers":["ctrl","shift"],"checked":true,"timeoutMs":5000}),
            json!({"op":"hover","tabRef":tab(),"target":target_selector(),"timeoutMs":3000}),
            json!({"op":"type_text","tabRef":tab(),"text":"hello\nworld","target":target_ref()}),
            json!({"op":"press_key","tabRef":tab(),"key":"Enter","modifiers":["meta","alt"]}),
            json!({"op":"scroll","tabRef":tab(),"target":target_point(),"deltaX":0,"deltaY":300}),
            json!({"op":"set_value","tabRef":tab(),"target":target_selector(),"text":""}),
            json!({"op":"drag","tabRef":tab(),"from":target_ref(),"to":target_point()}),
            json!({"op":"select_text","tabRef":tab(),"target":target_ref(),"text":"foo","occurrence":1,"prefix":"pre","suffix":"suf","selection":"cursor_after"}),
            json!({"op":"verify_state","tabRef":tab(),"condition":{"text":"ready","loadState":"networkIdle","value":"ok","enabled":true}}),
            json!({"op":"screenshot","tabRef":tab(),"region":{"x":1,"y":2,"width":100,"height":50},"format":"jpeg","quality":85}),
            json!({"op":"list_tabs"}),
            json!({"op":"select_tab","tabId":"tab-1","url":"https://example.com","mentionId":"m-1","identity":"target-1"}),
            json!({"op":"claim","tabRef":tab()}),
            json!({"op":"keep","tabRef":tab(),"reason":"deliverable"}),
            json!({"op":"reload","tabRef":tab(),"ignoreCache":true}),
            json!({"op":"status","tabRef":tab()}),
            json!({"op":"read_page","tabRef":tab(),"maxChars":4000,"format":"markdown","offset":10,"revision":"rev-1","maxBytes":8192,"settleMs":200,"timeoutMs":5000,"scope":"article"}),
            json!({"op":"select","tabRef":tab(),"target":target_selector(),"value":"v","label":"L","values":["v","w"]}),
            json!({"op":"wait_for","tabRef":tab(),"condition":{"urlIncludes":"example","loadState":"domContentLoaded","target":target_selector(),"checked":false,"selected":true,"state":"visible"},"timeoutMs":5000}),
            json!({"op":"evaluate","tabRef":tab(),"expression":"1 + 1"}),
            json!({"op":"dialog","tabRef":tab(),"accept":true,"promptText":"ok"}),
            json!({"op":"upload","tabRef":tab(),"target":target_selector(),"files":["/tmp/a.txt"]}),
            json!({"op":"fetch","tabRef":tab(),"url":"https://example.com/api","format":"text","maxChars":2048}),
            json!({"op":"fill_secret","tabRef":tab(),"target":target_selector(),"origin":"https://example.com","kind":"one_time_code","value":"123456"}),
            json!({"op":"fill_login","tabRef":tab(),"origin":"https://example.com","username":"alice","password":"secret-password"}),
            json!({"op":"fill_card","tabRef":tab(),"origin":"https://example.com","number":"4111111111111111","expiryMonth":"12","expiryYear":"2030","cvc":"123","name":"Alice"}),
            json!({"op":"live_frame","tabRef":tab(),"maxWidth":960,"quality":72,"allowHumanOwner":false}),
            json!({"op":"human_take_control","tabRef":tab()}),
            json!({"op":"human_release_control","tabRef":tab()}),
            json!({"op":"human_input","tabRef":tab(),"event":{"type":"probe","x":120,"y":240}}),
            json!({"op":"emulate","tabRef":tab(),"emulation":{"viewport":{"width":390,"height":844},"colorScheme":"dark"}}),
            json!({"op":"network","tabRef":tab(),"query":{"failedOnly":true}}),
            json!({"op":"ws_frames","tabRef":tab(),"query":{"direction":"sent"}}),
            json!({"op":"analyze","tabRef":tab()}),
            json!({"op":"open_with_profile","url":"u","profile":{"incognito":true}}),
            json!({"op":"wait_for_function","tabRef":tab(),"expression":"window.ready","timeoutMs":5000,"pollingMs":100}),
            json!({"op":"wait_for_download","tabRef":tab(),"filename":"report.csv"}),
            json!({"op":"pdf","tabRef":tab(),"pdf":{"paper":"letter"}}),
            json!({"op":"export_har","tabRef":tab(),"query":{"limit":50}}),
            json!({"op":"route","tabRef":tab(),"route":{"pattern":"*/api/*","action":{"kind":"abort","errorReason":"blocked_by_client"}}}),
            json!({"op":"unroute","tabRef":tab()}),
            json!({"op":"clear_storage","tabRef":tab()}),
        ];
        assert_eq!(ops.len(), KNOWN_OPS.len());
        for op in ops {
            let request: ScreenTabRequest = serde_json::from_value(op.clone()).unwrap();
            assert!(!matches!(request, ScreenTabRequest::Unknown(_)), "{op}");
            let serialized = serde_json::to_value(&request).unwrap();
            assert_eq!(serialized, op);
            let tag = serialized["op"].clone();
            assert!(KNOWN_OPS.contains(&tag.as_str().unwrap()), "{tag}");
            assert!(serde_json::from_value::<ScreenTabRequestUnknown>(json!({"op": tag})).is_err());
        }
        let outcomes = [
            json!({"kind":"ok"}),
            json!({"kind":"refused","reason":"tab_limit"}),
            json!({"kind":"unknown","reason":"lost_channel"}),
        ];
        assert_eq!(outcomes.len(), KNOWN_OUTCOMES.len());
        for outcome in outcomes {
            let parsed: ScreenTabOutcome = serde_json::from_value(outcome.clone()).unwrap();
            assert!(!matches!(parsed, ScreenTabOutcome::Other(_)), "{outcome}");
            let tag = serde_json::to_value(&parsed).unwrap()["kind"].clone();
            assert!(KNOWN_OUTCOMES.contains(&tag.as_str().unwrap()), "{tag}");
            assert!(serde_json::from_value::<ScreenTabOutcomeOther>(json!({"kind": tag})).is_err());
        }
    }

    #[test]
    fn relay_text_types_enforce_bounds_and_control_rules() {
        // ScreenRelayText allows empty and multiline (\n, \r, \t) up to 65536 chars, rejects other controls.
        assert!(ScreenRelayText::new("").is_some());
        assert!(ScreenRelayText::new("a\nb\rc\td").is_some());
        assert!(ScreenRelayText::new("a".repeat(65_536)).is_some());
        assert!(ScreenRelayText::new("a".repeat(65_537)).is_none());
        assert!(ScreenRelayText::new("bad\x00null").is_none());
        assert!(ScreenRelayText::new("bad\x1besc").is_none());

        // Single-line no-controls text types reject empty and controls including \n.
        assert!(ScreenRelaySelector::new("").is_none());
        assert!(ScreenRelaySelector::new("a\nb").is_none());
        assert!(ScreenRelaySelector::new("a".repeat(2048)).is_some());
        assert!(ScreenRelaySelector::new("a".repeat(2049)).is_none());

        assert!(ScreenRelayKey::new("").is_none());
        assert!(ScreenRelayKey::new("Enter").is_some());
        assert!(ScreenRelayKey::new("a".repeat(65)).is_none());

        assert!(ScreenRelayShortText::new("").is_none());
        assert!(ScreenRelayShortText::new("a".repeat(256)).is_some());
        assert!(ScreenRelayShortText::new("a".repeat(257)).is_none());

        assert!(ScreenRelayFilePath::new("").is_none());
        assert!(ScreenRelayFilePath::new("/tmp/a.png").is_some());
        assert!(ScreenRelayFilePath::new("a".repeat(4096)).is_some());
        assert!(ScreenRelayFilePath::new("a".repeat(4097)).is_none());
    }

    #[test]
    fn values_print_only_their_size_and_thread_keys_refuse_feff() {
        let value = ScreenRelayValue::new(json!({"secret page text": "hunter2"})).unwrap();
        let printed = format!("{value:?}");
        assert!(
            !printed.contains("hunter2") && printed.contains("bytes"),
            "{printed}"
        );
        let text = ScreenRelayText::new("typed-secret-hunter2").unwrap();
        let printed_text = format!("{text:?}");
        assert!(
            !printed_text.contains("hunter2") && printed_text.contains("bytes"),
            "{printed_text}"
        );
        let secret = ScreenRelaySecretValue::new("super-secret-hunter2").unwrap();
        let printed_secret = format!("{secret:?}");
        assert_eq!(printed_secret, "ScreenRelaySecretValue(<redacted>)");
        assert!(ScreenRelaySecretValue::new("").is_none());
        assert!(ScreenRelaySecretValue::new("a".repeat(8192)).is_some());
        assert!(ScreenRelaySecretValue::new("a".repeat(8193)).is_none());
        assert!(ScreenRelaySecretValue::new("bad\x00null").is_none());
        assert!(ScreenRelayThreadKey::new("a:\u{feff}b").is_none());
        assert!(ScreenRelayThreadKey::new("a:b").is_some());
        assert!(
            serde_json::from_value::<ScreenTabScreenshotRegion>(
                json!({"x": -1, "y": 0, "width": 10, "height": 10})
            )
            .is_err()
        );
        assert!(
            serde_json::from_value::<ScreenTabScreenshotRegion>(
                json!({"x": 0, "y": -1, "width": 10, "height": 10})
            )
            .is_err()
        );
    }
}

/// The person's agent browser policy (Track 6A-2), as the host sends it to the desktop relay and the headless
/// browser-helper: on every tab request and on its own whenever it changes. Both browsers enforce it in their agent
/// egress guards on every request an agent page makes (navigation, redirect, subresource, WebSocket, popup).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenBrowserPolicy {
    /// Grows by one with each change within one host start; a browser ignores a policy older than the one it holds
    /// (the floor resets when the desktop attaches or the helper starts).
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub generation: u64,
    /// Agents may use browser tabs (HostSettings::enable_agent_browser_access and the browser skill). False: every
    /// agent request is refused and agent tabs are closed.
    pub agent_access: bool,
    /// Normalized hosts ([crate::blocked_browser_hosts]); each blocks itself and its subdomains.
    #[schemars(length(max = 256))]
    pub blocked_browser_hosts: Vec<String>,
}

impl ScreenBrowserPolicy {
    /// Whether the policy restricts agents at all (an older browser that cannot enforce it must not keep agent tabs).
    pub fn is_restrictive(&self) -> bool {
        !self.agent_access || !self.blocked_browser_hosts.is_empty()
    }
}
