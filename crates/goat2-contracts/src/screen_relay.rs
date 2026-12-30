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

#[macro_use]
mod leapfrog;
pub use leapfrog::*;
mod ergonomics;
pub use ergonomics::*;

mod rows;
pub use rows::*;
mod types;
pub use types::*;
mod request;
pub use request::*;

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
    "human_navigate",
    "emulate",
    "network",
    "ws_frames",
    "analyze",
    "open_with_profile",
    "open_in_engine",
    "list_engine_tabs",
    "wait_for_function",
    "wait_for_download",
    "pdf",
    "export_har",
    "route",
    "unroute",
    "clear_storage",
    "claim_external_tab",
    "release_claimed_tabs",
    "dom_settle",
    "paste",
    "extract",
    "collect",
    "read_inbox",
    "clear_inbox",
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
        /// Chrome MV3 extension is not connected to the local host bridge.
        ExtensionNotConnected => "extension_not_connected",
        /// Multiple Chrome profiles are connected; caller must specify `profile`.
        ProfileSelectionRequired => "profile_selection_required",
        /// Chrome MV3 extension and host bridge protocol major versions do not match.
        VersionMismatch => "version_mismatch",
        /// URL scheme, browser-internal page, extension store, or incognito tab is restricted.
        RestrictedUrl => "restricted_url",
        /// Target Chrome tab is discarded/unloaded and cannot receive mutations.
        TabDiscarded => "tab_discarded",
        /// Closing a user-owned claimed tab is refused without explicit authorization.
        UserOwnedTab => "user_owned_tab",
        /// The person opened this tab and the agent has not claimed it.
        UnclaimedTab => "unclaimed_tab",
        /// Claimed user tab navigated away from expected origin or URL since listing.
        StaleTabMention => "stale_tab_mention",
        /// Chrome extension lacks "Allow access to file URLs" for file upload.
        FileAccessNotEnabled => "file_access_not_enabled",
        /// File upload inside an out-of-process iframe is not supported.
        UnsupportedOopifUpload => "unsupported_oopif_upload",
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

/// Declares a closed word list for a refusal's diagnostic: any other word is refused, so page text can never
/// pass through here. A new word needs a new host_status flag, as an older host refuses the whole reply.
macro_rules! diagnostic_words {
    ($(#[$meta:meta])* $name:ident { $($(#[$word_meta:meta])* $word:ident,)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($(#[$word_meta])* $word,)*
        }
    };
}

diagnostic_words! {
    /// The check that refused a screenshot.
    ScreenTabDiagnosticRule {
        /// Something hidden moved further than its mask can follow.
        MaskMoved,
        /// The page changed while it was captured, in a way that may have shown something secret.
        PageChanged,
        /// The page changed while another part of it hides something.
        ChangeBesideHidden,
        FrameNavigated,
        /// Something hidden is in a frame that is turned, skewed or in 3D: it cannot be placed on the picture.
        FrameTransform,
        /// The page could not be read or checked in time.
        PageUnreadable,
        NoControlSession,
        /// A secret was filled on this page.
        SecretFillFence,
        /// The picture could not be masked.
        ImageMasking,
    }
}
diagnostic_words! {
    /// What had to stay hidden. None: nothing was found, or the page could not be read.
    ScreenTabDiagnosticCategory { SensitiveField, SecretText, HiddenFrame, None, }
}
diagnostic_words! {
    /// The step of the capture that refused.
    ScreenTabDiagnosticPhase { Prepare, Verify, Mask, }
}
diagnostic_words! {
    /// The kind of element that had to stay hidden.
    ScreenTabDiagnosticElement { Field, Text, Iframe, None, }
}
diagnostic_words! {
    /// The kind of frame the check was about.
    ScreenTabDiagnosticFrame { Top, SameProcess, CrossProcess, None, }
}

/// Why a screenshot was refused, in fixed words only: never text, a name, an address or a value of the
/// page. The desktop sends it only to a host whose host_status says screenRelayRefusalDiagnostic, since
/// an older host refuses a reply with a field it does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabRefusalDiagnostic {
    pub rule: ScreenTabDiagnosticRule,
    pub category: ScreenTabDiagnosticCategory,
    pub phase: ScreenTabDiagnosticPhase,
    pub element_role: ScreenTabDiagnosticElement,
    pub frame_kind: ScreenTabDiagnosticFrame,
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
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ScreenTabRefusalDiagnostic")]
        diagnostic: Option<ScreenTabRefusalDiagnostic>,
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
mod tests;

/// The person's agent browser policy (Track 6A-2), as the host sends it to the desktop relay and the headless
/// Rust DirectCDP backend: on every tab request and on its own whenever it changes. Both browsers enforce it in their agent
/// egress guards on every request an agent page makes (navigation, redirect, subresource, WebSocket, popup).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenBrowserPolicy {
    /// Grows by one with each change within one host start; a browser ignores a policy older than the one it holds
    /// (the floor resets when the desktop attaches or the headless backend starts).
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64", range(max = 9007199254740991u64))]
    pub generation: u64,
    /// Agents may use browser tabs (HostSettings::enable_agent_browser_access and the browser skill). False: every
    /// agent request is refused and agent tabs are closed.
    pub agent_access: bool,
    /// Normalized hosts ([crate::blocked_browser_hosts]); each blocks itself and its subdomains. An entry ":<port>" blocks that
    /// port on every host.
    #[schemars(length(max = 272))]
    pub blocked_browser_hosts: Vec<String>,
    /// Where this browser screens its captures. Absent screens every site: the host leaves it out for a desktop that
    /// did not list "browser_capture_redaction", which would refuse the whole policy over a key it does not know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub capture_redaction: Option<crate::browser_capture_redaction::BrowserCaptureRedaction>,
}

impl ScreenBrowserPolicy {
    /// Whether the policy restricts agents at all (an older browser that cannot enforce it must not keep agent tabs).
    pub fn is_restrictive(&self) -> bool {
        !self.agent_access || !self.blocked_browser_hosts.is_empty()
    }
}
