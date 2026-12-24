//! The stored form of a theme: its colors, their light and dark variants, its CSS and its inline marks.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::InlineMarksThemeConfig;
use crate::theme_customization::ThemeBackgroundImage;

/// Semantic color role map (`canvas`, `surface`, `text`, `accent`, etc.).
pub type AppearanceThemeColors = BTreeMap<String, String>;

/// The colors of one appearance of a theme, and how it paints inline marks there. Reads as its color map.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct EnvironmentThemeVariant {
    /// Overrides the theme's own `marks`, field by field.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::inline_marks::readable_marks"
    )]
    #[ts(optional)]
    pub marks: Option<InlineMarksThemeConfig>,
    #[serde(flatten)]
    pub colors: AppearanceThemeColors,
}

impl std::ops::Deref for EnvironmentThemeVariant {
    type Target = AppearanceThemeColors;

    fn deref(&self) -> &Self::Target {
        &self.colors
    }
}

impl std::ops::DerefMut for EnvironmentThemeVariant {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.colors
    }
}

impl FromIterator<(String, String)> for EnvironmentThemeVariant {
    fn from_iter<I: IntoIterator<Item = (String, String)>>(colors: I) -> Self {
        Self {
            marks: None,
            colors: colors.into_iter().collect(),
        }
    }
}

/// Optional light/dark color role variants for an environment theme.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct EnvironmentThemeVariants {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub light: Option<EnvironmentThemeVariant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub dark: Option<EnvironmentThemeVariant>,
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
    /// How the theme paints inline marks. Without it a mark is plain text.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::inline_marks::readable_marks"
    )]
    #[ts(optional)]
    pub marks: Option<InlineMarksThemeConfig>,
    /// The theme's picture on this host. The host owns it; clients may set only its opacity.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "super::lenient_opt"
    )]
    #[ts(optional)]
    pub background_image: Option<ThemeBackgroundImage>,
    pub updated_at: String,
}

/// Reads the variants an agent publishes. Its `marks` have to be right: only a stored theme drops what it cannot read.
pub(super) fn checked_variants<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<EnvironmentThemeVariants>, D::Error> {
    use serde::de::Error;
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    for appearance in ["light", "dark"] {
        let marks = value
            .as_ref()
            .and_then(|value| value.get(appearance)?.get("marks"));
        if let Some(marks) = marks {
            Option::<InlineMarksThemeConfig>::deserialize(marks)
                .map_err(|error| D::Error::custom(format!("{appearance}.marks: {error}")))?;
        }
    }
    value
        .map(serde_json::from_value)
        .transpose()
        .map_err(D::Error::custom)
}
