//! Appearance, theme sanitization, client appearance persistence, and keybindings contracts.
//!
//! Persisted under `<dataDir>/settings/client.json` ([ClientAppearanceSettingsFile]) and
//! `<dataDir>/keybindings.json` ([KeybindingsFile]). Appearance is served to agents via
//! `appearance.theme_read`, `appearance.theme_set`, and `machine.color_set`, and to the local UI
//! (`read_appearance` / `update_appearance`, Settings > Appearance); keybindings to the local UI
//! only (`keybindings_get` / `keybindings_save`, Settings > Shortcuts).

use std::collections::BTreeMap;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// File schema version written to `<dataDir>/settings/client.json`.
pub const APPEARANCE_CLIENT_SETTINGS_VERSION: u32 = 1;

/// File schema version written to `<dataDir>/keybindings.json`.
pub const APPEARANCE_KEYBINDINGS_VERSION: u32 = 1;

/// Most custom keybinding rules one machine keeps (GOAT 1 `MAX_KEYBINDINGS_COUNT`,
/// `packages/contracts/src/keybindings.ts:8` @ 916b5ccc1b2).
pub const MAX_KEYBINDINGS: usize = 256;
/// Longest `key` or `command` of a keybinding rule, in UTF-16 code units as GOAT 1's schema counts
/// (`MAX_KEYBINDING_VALUE_LENGTH`, `keybindings.ts:4` @ 916b5ccc1b2).
pub const MAX_KEYBINDING_VALUE_LENGTH: usize = 64;
/// Longest `when` condition of a keybinding rule (`MAX_KEYBINDING_WHEN_LENGTH`, `keybindings.ts:5`).
pub const MAX_KEYBINDING_WHEN_LENGTH: usize = 256;

/// Maximum byte length allowed for custom theme CSS.
pub const THEME_CSS_MAX_BYTES: usize = 20_000;

/// Most imported custom themes one machine keeps (`update_appearance` `customThemes`).
pub const MAX_CUSTOM_THEMES: usize = 256;
/// Most color roles in one color map of a custom theme (its `colors` or one of its `variants`).
pub const MAX_THEME_COLOR_ROLES: usize = 256;

/// The person's appearance change from Settings > Appearance (`update_appearance`), as decoded from
/// the frame. Only these three fields belong to the person; the environment theme and machine color
/// stay agent-owned. `None` leaves a field as saved; `theme_id: Some(None)` clears the palette.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientAppearancePatch {
    pub theme_mode: Option<String>,
    pub theme_id: Option<Option<String>>,
    pub custom_themes: Option<Vec<EnvironmentThemeRecord>>,
    /// The person's answer to an agent theme review, or a history restore or reset
    /// ([AppearanceThemeAction]); sent only to a host advertising `host_status.appearanceReview`.
    pub theme_action: Option<AppearanceThemeAction>,
}

/// Most entries kept in [ClientAppearanceSettings::theme_history].
pub const MAX_THEME_HISTORY: usize = 10;
/// How long an agent theme stays on screen unconfirmed before the host reverts it.
pub const THEME_REVIEW_SECONDS: i64 = 15;

/// `layout.composerStyle`: how the composer card sits under the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ComposerStyle {
    Floating,
    Docked,
    Minimal,
}

/// `layout.toolbarDensity`: spacing of the composer toolbar and other control rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolbarDensity {
    Compact,
    Default,
    Comfortable,
}

/// `layout.cornerRadius`: the shared corner radius scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CornerRadius {
    Sharp,
    Default,
    Soft,
}

/// `layout.sidebarStyle`: sidebar row spacing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SidebarStyle {
    Default,
    Compact,
}

/// `layout.chatWidth`: the reading width of the timeline and composer. The person's own Chat width
/// setting wins over it when that setting is not its default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LayoutChatWidth {
    Narrow,
    Standard,
    Wide,
}

/// `layout.sidebarRowLayout`: thread rows in the sidebar. `slim` one line, `compact` two lines for active and
/// pinned threads and one for settled ones, `card` two-line cards for every thread. The person's own sidebar row
/// setting wins over it when that setting is not its default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SidebarRowLayout {
    Slim,
    Compact,
    Card,
}

/// `layout.composerLayout`: how the composer arranges its input and controls. `stacked` is today's input above the
/// control row; `inline` puts the input and the controls on one row; `compact-bar` keeps one control row with the
/// controls gathered at the right; the access and model labels stay. Combines with `composerStyle`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ComposerLayout {
    Stacked,
    Inline,
    #[serde(rename = "compact-bar")]
    CompactBar,
}

/// `layout.typography.uiFont`: an allowlisted interface font family installed on the device (no font files are
/// downloaded). `system` is the default stack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UiFont {
    System,
    Pretendard,
    Inter,
    Serif,
    Mono,
}

/// `layout.typography.monoFont`: an allowlisted code font family installed on the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MonoFont {
    System,
    Jetbrains,
    #[serde(rename = "sf-mono")]
    SfMono,
    #[serde(rename = "geist-mono")]
    GeistMono,
}

/// Smallest and largest `layout.typography.fontScale`; the host clamps a finite value into this range.
pub const MIN_FONT_SCALE: f64 = 0.9;
pub const MAX_FONT_SCALE: f64 = 1.15;

/// `layout.typography.fontScale`: multiplies the person's own text sizes. A finite number; the host clamps it to
/// [MIN_FONT_SCALE]..=[MAX_FONT_SCALE].
#[derive(Debug, Clone, Copy, Serialize, Deserialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "number")]
pub struct FontScale(pub f64);

impl FontScale {
    pub fn get(self) -> f64 {
        self.0
    }
}

impl PartialEq for FontScale {
    fn eq(&self, other: &Self) -> bool {
        self.0.to_bits() == other.0.to_bits()
    }
}

impl Eq for FontScale {}

/// `layout.typography`: allowlisted font families and a bounded size scale. Never a font URL or a free name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearanceTypography {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ui_font: Option<UiFont>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mono_font: Option<MonoFont>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub font_scale: Option<FontScale>,
    /// A font installed on the device, by family name (e.g. a Hangul or coding font). Wins over `uiFont`; rendered
    /// as `"<name>", <default stack>`, never downloaded. Letters, digits, spaces, `-`, `_`, `.`; at most
    /// [MAX_FONT_FAMILY_CHARS] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ui_font_family: Option<String>,
    /// A code font installed on the device, by family name. Wins over `monoFont`; same rules as `uiFontFamily`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mono_font_family: Option<String>,
    /// Persisted keys this build does not read (a newer build's fields), written back unchanged so a downgrade
    /// never erases them. Never taken from input.
    #[serde(default, flatten, skip_deserializing)]
    #[ts(skip)]
    #[schemars(skip)]
    pub preserved: BTreeMap<String, serde_json::Value>,
}

/// Longest local font family name `layout.typography` takes.
pub const MAX_FONT_FAMILY_CHARS: usize = 64;

/// A local font family name: 1..=[MAX_FONT_FAMILY_CHARS] characters (after trimming) of Unicode letters or digits,
/// spaces, `-`, `_` and `.`. Nothing else, so the name can never close the quoted CSS string it is rendered in,
/// start a comment, a URL or an at-rule. The host refuses other names; persisted settings drop them.
pub fn is_safe_font_family(name: &str) -> bool {
    let trimmed = name.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= MAX_FONT_FAMILY_CHARS
        && trimmed
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
}

/// Composer accessories `layout.toolbarVisibility` may hide. Everything else in the composer and
/// the app chrome is either protected ([PROTECTED_TOOLBAR_CONTROLS]) or not a slot.
pub const HIDEABLE_TOOLBAR_ACCESSORIES: &[&str] = &["attach", "voice", "contextStrip"];
/// Controls `layout.toolbarVisibility` can never hide (`PROTECTED_UI_HIDDEN` when set to false).
pub const PROTECTED_TOOLBAR_CONTROLS: &[&str] = &[
    "send",
    "stop",
    "approval",
    "auth",
    "settings",
    "modelPicker",
    "runtimeMode",
    "usage",
];

/// Typed, additive layout slots an agent may set with `appearance.theme_set` `layout`. Every slot is
/// optional; an absent slot is today's look. Decoded strictly on input; persisted copies are read
/// leniently ([AppearanceLayoutSlots::from_lenient_value]) so a value from a newer build is dropped,
/// never a reason to refuse the settings file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearanceLayoutSlots {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub composer_style: Option<ComposerStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub toolbar_density: Option<ToolbarDensity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub corner_radius: Option<CornerRadius>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sidebar_style: Option<SidebarStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub chat_width: Option<LayoutChatWidth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sidebar_row_layout: Option<SidebarRowLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub composer_layout: Option<ComposerLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub typography: Option<AppearanceTypography>,
    /// Accessory name -> shown. Only [HIDEABLE_TOOLBAR_ACCESSORIES] may be false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub toolbar_visibility: Option<BTreeMap<String, bool>>,
    /// Persisted keys this build does not read, or values it cannot decode (a newer build's slots or slot
    /// values), written back unchanged so running an older build never erases a newer build's layout, history
    /// or review baseline. Never taken from input (strict input still refuses unknown keys).
    #[serde(default, flatten, skip_deserializing)]
    #[ts(skip)]
    #[schemars(skip)]
    pub preserved: BTreeMap<String, serde_json::Value>,
}

impl AppearanceLayoutSlots {
    /// True when no slot is set (today's look).
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Reads a persisted layout, keeping each slot that decodes. A key or value a newer build wrote goes to
    /// [Self::preserved] (applied by nobody here, written back as is). An unsafe local font name is dropped.
    /// None when the value is not an object.
    pub fn from_lenient_value(value: &serde_json::Value) -> Option<Self> {
        type Object = serde_json::Map<String, serde_json::Value>;
        type Kept = BTreeMap<String, serde_json::Value>;
        fn slot<T: serde::de::DeserializeOwned>(
            object: &Object,
            key: &str,
            kept: &mut Kept,
        ) -> Option<T> {
            let raw = object.get(key)?;
            let decoded = serde_json::from_value(raw.clone()).ok();
            if decoded.is_none() {
                kept.insert(key.to_owned(), raw.clone());
            }
            decoded
        }
        fn unknown(object: &Object, known: &[&str], kept: &mut Kept) {
            for (key, raw) in object {
                if !known.contains(&key.as_str()) {
                    kept.insert(key.clone(), raw.clone());
                }
            }
        }
        fn family(object: &Object, key: &str) -> Option<String> {
            object
                .get(key)
                .and_then(serde_json::Value::as_str)
                .filter(|name| is_safe_font_family(name))
                .map(str::to_owned)
        }
        let object = value.as_object()?;
        let mut kept = Kept::new();
        unknown(
            object,
            &[
                "composerStyle",
                "toolbarDensity",
                "cornerRadius",
                "sidebarStyle",
                "chatWidth",
                "sidebarRowLayout",
                "composerLayout",
                "typography",
                "toolbarVisibility",
            ],
            &mut kept,
        );
        let typography = match object.get("typography") {
            None => None,
            Some(serde_json::Value::Object(t)) => {
                let mut kept_t = Kept::new();
                unknown(
                    t,
                    &[
                        "uiFont",
                        "monoFont",
                        "fontScale",
                        "uiFontFamily",
                        "monoFontFamily",
                    ],
                    &mut kept_t,
                );
                let font_scale = match t.get("fontScale") {
                    None => None,
                    Some(raw) => match raw.as_f64().filter(|v| v.is_finite()) {
                        Some(v) => Some(FontScale(v)),
                        None => {
                            kept_t.insert("fontScale".to_owned(), raw.clone());
                            None
                        }
                    },
                };
                Some(AppearanceTypography {
                    ui_font: slot(t, "uiFont", &mut kept_t),
                    mono_font: slot(t, "monoFont", &mut kept_t),
                    font_scale,
                    ui_font_family: family(t, "uiFontFamily"),
                    mono_font_family: family(t, "monoFontFamily"),
                    preserved: kept_t,
                })
            }
            Some(raw) => {
                kept.insert("typography".to_owned(), raw.clone());
                None
            }
        };
        let toolbar_visibility = match object.get("toolbarVisibility") {
            None => None,
            Some(serde_json::Value::Object(map)) => Some(
                map.iter()
                    .filter_map(|(k, v)| v.as_bool().map(|shown| (k.clone(), shown)))
                    .collect(),
            ),
            Some(raw) => {
                kept.insert("toolbarVisibility".to_owned(), raw.clone());
                None
            }
        };
        Some(Self {
            composer_style: slot(object, "composerStyle", &mut kept),
            toolbar_density: slot(object, "toolbarDensity", &mut kept),
            corner_radius: slot(object, "cornerRadius", &mut kept),
            sidebar_style: slot(object, "sidebarStyle", &mut kept),
            chat_width: slot(object, "chatWidth", &mut kept),
            sidebar_row_layout: slot(object, "sidebarRowLayout", &mut kept),
            composer_layout: slot(object, "composerLayout", &mut kept),
            typography,
            toolbar_visibility,
            preserved: kept,
        })
    }
}

fn lenient_layout<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<AppearanceLayoutSlots>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(value.and_then(|v| AppearanceLayoutSlots::from_lenient_value(&v)))
}

fn lenient_vec<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(match value {
        Some(serde_json::Value::Array(items)) => items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .collect(),
        _ => Vec::new(),
    })
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

fn lenient_u32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(value
        .and_then(|v| v.as_u64())
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(0))
}

fn lenient_opt<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned>(
    d: D,
) -> Result<Option<T>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(value.and_then(|v| serde_json::from_value(v).ok()))
}

/// One confirmed appearance a person can go back to (Settings > Appearance > Recent themes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceThemeSnapshot {
    pub id: String,
    pub saved_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub theme_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub environment_theme: Option<EnvironmentThemeRecord>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_layout"
    )]
    #[ts(optional)]
    pub layout: Option<AppearanceLayoutSlots>,
}

/// What an agent write put on screen; a review restores its baseline only while this still holds.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceReviewApplied {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub theme_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub environment_theme_updated_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_layout"
    )]
    #[ts(optional)]
    pub layout: Option<AppearanceLayoutSlots>,
}

/// An agent appearance change waiting for the person's Keep. The host reverts to the baseline
/// snapshot at `expiresAt` (a hard deadline later agent writes never extend).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceThemeReview {
    pub generation: u32,
    pub snapshot_id: String,
    pub expires_at: String,
    #[serde(default)]
    pub applied: AppearanceReviewApplied,
}

/// Name for the copy `keep` saves into `customThemes` (Save preset).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearanceThemeSaveAs {
    pub id: String,
    pub label: String,
}

/// The person's appearance action on `update_appearance` `themeAction`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AppearanceThemeAction {
    /// Keep the theme under review `generation` (optionally saving it as a custom theme). A stale
    /// generation changes nothing.
    Keep {
        generation: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        save_as: Option<AppearanceThemeSaveAs>,
    },
    /// Undo the theme under review `generation`. A stale generation changes nothing.
    Revert { generation: u32 },
    /// Go back to a history entry; the current appearance goes into history first.
    Restore { snapshot_id: String },
    /// Default look: no environment theme, no palette, no layout; the current one goes into history.
    ResetToDefault,
}

/// Canonical rejection codes produced by the host appearance CSS and color sanitizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CssSanitizerErrorCode {
    AgentThemeDisabled,
    CssTooLarge,
    CssParseError,
    DisallowedResourceUrl,
    DisallowedSelector,
    ProtectedUiHidden,
    NeedsContrastLow,
}

impl CssSanitizerErrorCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AgentThemeDisabled => "AGENT_THEME_DISABLED",
            Self::CssTooLarge => "CSS_TOO_LARGE",
            Self::CssParseError => "CSS_PARSE_ERROR",
            Self::DisallowedResourceUrl => "DISALLOWED_RESOURCE_URL",
            Self::DisallowedSelector => "DISALLOWED_SELECTOR",
            Self::ProtectedUiHidden => "PROTECTED_UI_HIDDEN",
            Self::NeedsContrastLow => "NEEDS_CONTRAST_LOW",
        }
    }
}

impl fmt::Display for CssSanitizerErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Structured rejection returned when a theme write violates sanitization or policy gates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CssSanitizerRejection {
    pub code: CssSanitizerErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<String>,
}

impl CssSanitizerRejection {
    pub fn new(
        code: CssSanitizerErrorCode,
        message: impl Into<String>,
        detail: Option<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            detail,
        }
    }
}

impl fmt::Display for CssSanitizerRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.detail {
            Some(detail) => write!(f, "{}: {} ({})", self.code, self.message, detail),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}

impl std::error::Error for CssSanitizerRejection {}

/// Semantic color role map (`canvas`, `surface`, `text`, `accent`, etc.).
pub type AppearanceThemeColors = BTreeMap<String, String>;

/// Optional light/dark color role variants for an environment theme.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentThemeVariants {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub light: Option<AppearanceThemeColors>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dark: Option<AppearanceThemeColors>,
}

/// Stored environment theme definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentThemeRecord {
    pub id: String,
    pub label: String,
    pub appearance: String,
    #[serde(default)]
    pub colors: AppearanceThemeColors,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub variants: Option<EnvironmentThemeVariants>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub css: Option<String>,
    pub updated_at: String,
}

/// Persisted accent color identity for this host machine.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineColorRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub updated_at: Option<String>,
}

fn default_theme_mode() -> String {
    "system".to_owned()
}

/// Persisted client appearance settings under `<dataDir>/settings/client.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientAppearanceSettings {
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub theme_id: Option<String>,
    #[serde(default)]
    pub custom_themes: Vec<EnvironmentThemeRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub environment_theme: Option<EnvironmentThemeRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine_color: Option<MachineColorRecord>,
    /// Agent-owned layout slots (`appearance.theme_set` `layout`). Top level on purpose: an older
    /// build keeps unknown top-level keys in [Self::extra] and writes them back.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_layout"
    )]
    #[ts(optional)]
    pub layout: Option<AppearanceLayoutSlots>,
    /// Confirmed appearances, newest first, at most [MAX_THEME_HISTORY].
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_vec"
    )]
    #[ts(optional, as = "Option<Vec<AppearanceThemeSnapshot>>")]
    pub theme_history: Vec<AppearanceThemeSnapshot>,
    /// An agent change waiting for the person's Keep.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_opt"
    )]
    #[ts(optional)]
    pub theme_review: Option<AppearanceThemeReview>,
    /// Last review generation handed out, so an answer to an older review can never match a newer
    /// one. 0 (omitted) before the first agent change.
    #[serde(
        default,
        skip_serializing_if = "is_zero",
        deserialize_with = "lenient_u32"
    )]
    #[ts(optional, as = "Option<u32>")]
    pub theme_review_generation: u32,
    /// Preserves unknown fields written by newer builds or sibling settings surfaces.
    #[serde(default, flatten)]
    #[ts(skip)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for ClientAppearanceSettings {
    fn default() -> Self {
        Self {
            theme_mode: default_theme_mode(),
            theme_id: None,
            custom_themes: Vec::new(),
            environment_theme: None,
            machine_color: None,
            layout: None,
            theme_history: Vec::new(),
            theme_review: None,
            theme_review_generation: 0,
            extra: BTreeMap::new(),
        }
    }
}

/// Preferences owned by the local client settings commands.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientPreferences {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub onboarding_started_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub onboarding_completed_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ModelSelection")]
    pub default_model_selection: Option<crate::ModelSelection>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClientPreferencesPatch {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub onboarding_started_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub onboarding_completed_at: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::project_ops::present_client_selection"
    )]
    #[ts(optional = nullable, as = "Option<crate::project_ops::ClosedModelSelection>")]
    #[schemars(with = "Option<crate::project_ops::ClosedModelSelection>")]
    pub default_model_selection: Option<Option<crate::ModelSelection>>,
}

/// Versioned envelope for `<dataDir>/settings/client.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ClientAppearanceSettingsFile {
    #[serde(with = "client_settings_version")]
    #[ts(type = "1")]
    #[schemars(with = "u32", extend("const" = 1))]
    pub version: u32,
    #[serde(default)]
    pub settings: ClientAppearanceSettings,
}

impl Default for ClientAppearanceSettingsFile {
    fn default() -> Self {
        Self {
            version: APPEARANCE_CLIENT_SETTINGS_VERSION,
            settings: ClientAppearanceSettings::default(),
        }
    }
}

/// One custom keyboard shortcut entry in `<dataDir>/keybindings.json` (GOAT 1 `KeybindingRule`:
/// `key` like `mod+shift+k`, a command id, an optional `when` condition). The UI owns the grammar
/// of `key` and `when`; the host keeps rules in order and checks only the bounds
/// ([keybindings_bounds_error]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KeybindingEntry {
    pub command: String,
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub when: Option<String>,
}

/// Why `rules` cannot be saved (GOAT 1's bounds: at most [MAX_KEYBINDINGS] rules, a non-blank
/// `key` and `command` of at most [MAX_KEYBINDING_VALUE_LENGTH], a non-blank `when` of at most
/// [MAX_KEYBINDING_WHEN_LENGTH] when present), or None when it can. The message names no value.
pub fn keybindings_bounds_error(rules: &[KeybindingEntry]) -> Option<String> {
    if rules.len() > MAX_KEYBINDINGS {
        return Some(format!("at most {MAX_KEYBINDINGS} keybindings"));
    }
    let units = |s: &str| s.encode_utf16().count();
    for (index, rule) in rules.iter().enumerate() {
        for (name, value) in [("key", &rule.key), ("command", &rule.command)] {
            if value.trim().is_empty() || units(value) > MAX_KEYBINDING_VALUE_LENGTH {
                return Some(format!(
                    "keybinding {index}: {name} must be 1 to {MAX_KEYBINDING_VALUE_LENGTH} characters"
                ));
            }
        }
        if let Some(when) = &rule.when
            && (when.trim().is_empty() || units(when) > MAX_KEYBINDING_WHEN_LENGTH)
        {
            return Some(format!(
                "keybinding {index}: when must be 1 to {MAX_KEYBINDING_WHEN_LENGTH} characters"
            ));
        }
    }
    None
}

/// Versioned envelope for `<dataDir>/keybindings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KeybindingsFile {
    #[serde(with = "keybindings_version")]
    #[ts(type = "1")]
    #[schemars(with = "u32", extend("const" = 1))]
    pub version: u32,
    #[serde(default)]
    pub bindings: Vec<KeybindingEntry>,
}

impl Default for KeybindingsFile {
    fn default() -> Self {
        Self {
            version: APPEARANCE_KEYBINDINGS_VERSION,
            bindings: Vec::new(),
        }
    }
}

/// Result payload for `appearance.theme_read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceThemeReadResult {
    pub enable_agent_theme_writes: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub active_theme_id: Option<String>,
    pub theme_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub environment_theme: Option<EnvironmentThemeRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine_color: Option<MachineColorRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub layout: Option<AppearanceLayoutSlots>,
    /// Present while an agent change waits for the person's Keep.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub theme_review: Option<AppearanceThemeReview>,
}

/// Input payload for `appearance.theme_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppearanceThemeSetInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub theme_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub appearance: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub colors: Option<AppearanceThemeColors>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub variants: Option<EnvironmentThemeVariants>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub css: Option<String>,
    /// Layout slots; replaces the current layout (`{}` = defaults). Absent leaves it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub layout: Option<AppearanceLayoutSlots>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub clear: Option<bool>,
    pub client_request_id: String,
}

/// Result payload for `appearance.theme_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AppearanceThemeSetResult {
    pub applied: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub theme: Option<EnvironmentThemeRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub sanitized_css: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub layout: Option<AppearanceLayoutSlots>,
    /// The review the person answers (Keep within [THEME_REVIEW_SECONDS] or it reverts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub review: Option<AppearanceThemeReview>,
}

/// Input payload for `machine.color_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MachineColorSetInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub clear: Option<bool>,
    pub client_request_id: String,
}

/// Result payload for `machine.color_set`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineColorSetResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub machine_color: Option<MachineColorRecord>,
}

mod client_settings_version {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        if *v != super::APPEARANCE_CLIENT_SETTINGS_VERSION {
            return Err(ser::Error::custom("unsupported client.json version"));
        }
        s.serialize_u32(*v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let v = u32::deserialize(d)?;
        if v != super::APPEARANCE_CLIENT_SETTINGS_VERSION {
            return Err(de::Error::custom(format!(
                "unsupported client.json version {v}"
            )));
        }
        Ok(v)
    }
}

mod keybindings_version {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        if *v != super::APPEARANCE_KEYBINDINGS_VERSION {
            return Err(ser::Error::custom("unsupported keybindings.json version"));
        }
        s.serialize_u32(*v)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        let v = u32::deserialize(d)?;
        if v != super::APPEARANCE_KEYBINDINGS_VERSION {
            return Err(de::Error::custom(format!(
                "unsupported keybindings.json version {v}"
            )));
        }
        Ok(v)
    }
}
