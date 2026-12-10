//! Permission guide and browser tab relay types.

use super::*;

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
