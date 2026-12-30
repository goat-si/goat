//! Inline semantic annotations in assistant text, and the optional theme tokens that paint them.
//!
//! An agent marks a span with `:mark[text]{rank=1 tone=good}`, the text directive of micromark-extension-directive.
//! `rank` says how much the span matters and `tone` what kind of news it is. Both are meaning, never a look: a theme
//! decides the look with [InlineMarksThemeConfig], and without one a mark reads as plain text.
//!
//! [parse_inline_marks] is for surfaces that draw marks. Everything else (messengers, push, memory) calls
//! [strip_inline_marks]. The grammar is in the module docs of `parse`, and
//! `crates/goat2-host-kit/tests/fixtures/inline_marks_vectors.json` holds the cases every client has to agree on.

use std::borrow::Cow;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

mod parse;
#[cfg(test)]
mod tests;

pub use parse::feed;
pub use parse::{
    InlineMarkSpan, InlineMarkedText, inline_mark_safe_prefix_len, parse_inline_marks,
    parse_inline_marks_streaming, strip_inline_marks, strip_inline_marks_streaming,
};

/// How much a marked span matters: 1 the conclusion, 2 a key point (the default), 3 a supporting detail.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS,
)]
#[serde(try_from = "u8", into = "u8")]
#[ts(type = "1 | 2 | 3")]
pub enum InlineMarkRank {
    Conclusion,
    #[default]
    KeyPoint,
    Detail,
}

impl InlineMarkRank {
    pub const ALL: [Self; 3] = [Self::Conclusion, Self::KeyPoint, Self::Detail];

    /// The number written in the directive.
    pub fn number(self) -> u8 {
        match self {
            Self::Conclusion => 1,
            Self::KeyPoint => 2,
            Self::Detail => 3,
        }
    }

    fn from_attribute(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|rank| value.parse() == Ok(rank.number()))
    }
}

impl TryFrom<u8> for InlineMarkRank {
    type Error = &'static str;

    fn try_from(number: u8) -> Result<Self, Self::Error> {
        Self::ALL
            .into_iter()
            .find(|rank| rank.number() == number)
            .ok_or("an inline mark rank is 1, 2 or 3")
    }
}

impl From<InlineMarkRank> for u8 {
    fn from(rank: InlineMarkRank) -> Self {
        rank.number()
    }
}

impl JsonSchema for InlineMarkRank {
    fn schema_name() -> Cow<'static, str> {
        "InlineMarkRank".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "How much a marked span matters: 1 the conclusion, 2 a key point, 3 a supporting detail.",
            "type": "integer",
            "enum": [1, 2, 3]
        })
    }
}

/// What kind of news a marked span is.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum InlineMarkTone {
    #[default]
    Neutral,
    Good,
    Warn,
    Danger,
}

impl InlineMarkTone {
    pub const ALL: [Self; 4] = [Self::Neutral, Self::Good, Self::Warn, Self::Danger];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Neutral => "neutral",
            Self::Good => "good",
            Self::Warn => "warn",
            Self::Danger => "danger",
        }
    }

    fn from_attribute(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|tone| value.eq_ignore_ascii_case(tone.as_str()))
    }
}

/// How a painted mark is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum InlineMarkShape {
    /// A fill behind the words, square at the ends.
    Highlighter,
    /// A fill with small rounded corners.
    Plate,
    /// A fill as high as the line. A client whose design allows it adds a bar in the margin.
    Band,
    /// A line under the words. The text keeps its color.
    Underline,
    /// A fill with round ends and an outline.
    Pill,
    /// Plain text, for every rank.
    None,
}

/// Which ranks are painted. The look of a rank never depends on it.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum InlineMarkIntensity {
    /// No rank.
    Off,
    /// Rank 1.
    #[default]
    Low,
    /// Ranks 1 and 2.
    Medium,
    /// Every rank.
    High,
}

impl InlineMarkIntensity {
    pub fn paints(self, rank: InlineMarkRank) -> bool {
        let ranks = match self {
            Self::Off => 0,
            Self::Low => 1,
            Self::Medium => 2,
            Self::High => 3,
        };
        rank.number() <= ranks
    }
}

/// A color of a mark: `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`, kept as lowercase `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(try_from = "String", into = "String")]
#[ts(type = "string")]
pub struct InlineMarkColor(String);

impl InlineMarkColor {
    pub fn parse(raw: &str) -> Option<Self> {
        let digits = raw.trim().strip_prefix('#')?;
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut hex = String::with_capacity(9);
        hex.push('#');
        match digits.len() {
            3 | 4 => digits.chars().for_each(|c| hex.extend([c, c])),
            6 | 8 => hex.push_str(digits),
            _ => return None,
        }
        hex.make_ascii_lowercase();
        Some(Self(hex))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for InlineMarkColor {
    type Error = &'static str;

    fn try_from(raw: String) -> Result<Self, Self::Error> {
        Self::parse(&raw).ok_or("a mark color is #rgb, #rgba, #rrggbb or #rrggbbaa")
    }
}

impl From<InlineMarkColor> for String {
    fn from(color: InlineMarkColor) -> Self {
        color.0
    }
}

impl JsonSchema for InlineMarkColor {
    fn schema_name() -> Cow<'static, str> {
        "InlineMarkColor".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": "A hex color.",
            "type": "string",
            "pattern": "^#([0-9A-Fa-f]{3,4}|[0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$"
        })
    }
}

/// How a theme paints inline marks (`marks` of a theme, or of one of its variants). Every field is optional: what a
/// theme leaves out comes from the built-in look.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InlineMarksThemeConfig {
    /// The shape of rank 1. Ranks 2 and 3 are always underlined, so nothing outshines the conclusion. Absent is
    /// `highlighter`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub shape: Option<InlineMarkShape>,
    /// Absent is `low`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub intensity: Option<InlineMarkIntensity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub ranks: Option<InlineMarkRankColors>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tones: Option<InlineMarkToneColors>,
}

/// The color of a rank whose tone is neutral, by its number.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct InlineMarkRankColors {
    #[serde(rename = "1", default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub conclusion: Option<InlineMarkColor>,
    #[serde(rename = "2", default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub key_point: Option<InlineMarkColor>,
    #[serde(rename = "3", default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub detail: Option<InlineMarkColor>,
}

impl InlineMarkRankColors {
    pub fn get(&self, rank: InlineMarkRank) -> Option<&InlineMarkColor> {
        match rank {
            InlineMarkRank::Conclusion => self.conclusion.as_ref(),
            InlineMarkRank::KeyPoint => self.key_point.as_ref(),
            InlineMarkRank::Detail => self.detail.as_ref(),
        }
    }
}

/// The color of each tone. `neutral` is the color of a rank that has none of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InlineMarkToneColors {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub neutral: Option<InlineMarkColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub good: Option<InlineMarkColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub warn: Option<InlineMarkColor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub danger: Option<InlineMarkColor>,
}

impl InlineMarkToneColors {
    pub fn get(&self, tone: InlineMarkTone) -> Option<&InlineMarkColor> {
        match tone {
            InlineMarkTone::Neutral => self.neutral.as_ref(),
            InlineMarkTone::Good => self.good.as_ref(),
            InlineMarkTone::Warn => self.warn.as_ref(),
            InlineMarkTone::Danger => self.danger.as_ref(),
        }
    }
}

/// Reads the `marks` of a stored or imported theme. A config this build cannot read (a shape from a newer one, a
/// color that is not hex) is left out, so one bad token never makes the settings file unreadable.
pub(crate) fn readable_marks<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<InlineMarksThemeConfig>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}
