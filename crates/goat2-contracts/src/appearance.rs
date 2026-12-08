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
