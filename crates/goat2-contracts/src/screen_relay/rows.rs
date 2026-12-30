//! The paste, extract, collect and Send to GOAT inbox ops. Each bound is checked when a value is read, so a request
//! outside it is refused as a whole and never relayed.

use std::collections::BTreeMap;

use super::{
    ScreenRelaySelector, ScreenRelayShortText, ScreenRelayText, ScreenTabRef, ScreenTabTarget,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

const FAIL: &str = "invalid screen relay value";

/// Most fields one row has.
pub const SCREEN_TAB_ROW_FIELDS_MAX: usize = 32;
/// Most items the inbox holds.
pub const SCREEN_INBOX_ITEMS_MAX: usize = 50;

bounded_number!(
    /// Most rows extract answers with.
    ScreenTabExtractLimit, u32, 1, 500
);
bounded_number!(
    /// Most rows collect answers with.
    ScreenTabCollectLimit, u32, 1, 2_000
);
bounded_number!(
    /// Most times collect scrolls for more rows.
    ScreenTabCollectScrolls, u32, 1, 100
);
bounded_number!(
    /// Most inbox items one read answers with.
    ScreenInboxLimit, u32, 1, 50
);

/// What to read from each row, by the name it gets in the answer. A selector may end in @attribute, as in a@href.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "Record<string, string>")]
#[schemars(extend("minProperties" = 1, "maxProperties" = 32))]
pub struct ScreenTabRowFields(BTreeMap<String, ScreenRelaySelector>);

impl ScreenTabRowFields {
    pub fn new(fields: BTreeMap<String, ScreenRelaySelector>) -> Option<Self> {
        let named = fields
            .keys()
            .all(|name| ScreenRelayShortText::new(name.as_str()).is_some());
        (named && (1..=SCREEN_TAB_ROW_FIELDS_MAX).contains(&fields.len())).then_some(Self(fields))
    }
    pub fn fields(&self) -> &BTreeMap<String, ScreenRelaySelector> {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ScreenTabRowFields {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let fields = BTreeMap::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
        Self::new(fields).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// The inbox items to remove. An empty list is refused, because leaving the list out removes every item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct ScreenInboxItemIds(#[schemars(length(min = 1, max = 50))] Vec<ScreenRelayShortText>);

impl ScreenInboxItemIds {
    pub fn new(ids: Vec<ScreenRelayShortText>) -> Option<Self> {
        (1..=SCREEN_INBOX_ITEMS_MAX)
            .contains(&ids.len())
            .then_some(Self(ids))
    }
    pub fn ids(&self) -> &[ScreenRelayShortText] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ScreenInboxItemIds {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let ids = Vec::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
        Self::new(ids).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// Paste text into the focused element or a target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabPaste {
    pub tab_ref: ScreenTabRef,
    pub text: ScreenRelayText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabTarget")]
    pub target: Option<ScreenTabTarget>,
    /// The text is HTML and is pasted as rich text. Absent means plain text.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub html: Option<bool>,
}

/// Read one row for each element that items matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabExtract {
    pub tab_ref: ScreenTabRef,
    pub items: ScreenRelaySelector,
    pub fields: ScreenTabRowFields,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabExtractLimit")]
    pub limit: Option<ScreenTabExtractLimit>,
}

/// Read rows as extract does while scrolling for more, each different row once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabCollect {
    pub tab_ref: ScreenTabRef,
    pub items: ScreenRelaySelector,
    pub fields: ScreenTabRowFields,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabCollectLimit")]
    pub limit: Option<ScreenTabCollectLimit>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenTabCollectScrolls")]
    pub scrolls: Option<ScreenTabCollectScrolls>,
}

/// Read what the person sent with Send to GOAT in this browser profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenInboxRead {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenInboxLimit")]
    pub limit: Option<ScreenInboxLimit>,
    /// Also remove the items that were read.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub clear: Option<bool>,
}

/// Remove items from the inbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenInboxClear {
    /// Absent means every item.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenInboxItemIds")]
    pub ids: Option<ScreenInboxItemIds>,
}
