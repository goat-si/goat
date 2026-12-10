//! Option types for the 2026-12-10 tab ergonomics ops: observe query filtering, bounded drag
//! steps and paths, and clear_storage.
//!
//! Each bounded value checks its bounds when it is read, so an out-of-range value is refused as a
//! whole and the host never relays it; the desktop and the headless helper re-check as defense in
//! depth.

use super::{ScreenRelayShortText, ScreenRelayText, ScreenTabPoint};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

const FAIL: &str = "invalid screen relay value";

/// Most points a drag path carries, and the most intermediate moves a drag takes.
pub const SCREEN_TAB_DRAG_POINTS_MAX: usize = 64;

/// Which elements an observation keeps: every given field must match (case-insensitive
/// substring of the element's text, role or accessible name). At least one field is required.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenTabObserveQuery {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayText")]
    pub text: Option<ScreenRelayText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayShortText")]
    pub role: Option<ScreenRelayShortText>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(with = "ScreenRelayText")]
    pub name: Option<ScreenRelayText>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ObserveQueryFields {
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    text: Option<ScreenRelayText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    role: Option<ScreenRelayShortText>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    name: Option<ScreenRelayText>,
}

impl ScreenTabObserveQuery {
    /// The query when it names at least one field and no field is empty.
    pub fn new(value: Self) -> Option<Self> {
        let text = value.text.as_ref().map(|t| t.as_str());
        let name = value.name.as_ref().map(|t| t.as_str());
        let role = value.role.as_ref().map(|t| t.as_str());
        let fields = [text, role, name];
        let named = fields.iter().any(Option::is_some);
        let nonempty = fields
            .iter()
            .flatten()
            .all(|field| !field.trim().is_empty());
        (named && nonempty).then_some(value)
    }
}

impl<'de> Deserialize<'de> for ScreenTabObserveQuery {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = ObserveQueryFields::deserialize(d)?;
        Self::new(Self {
            text: f.text,
            role: f.role,
            name: f.name,
        })
        .ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// How many intermediate pointer moves a drag takes (1..=64).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
#[serde(transparent)]
#[ts(type = "number")]
pub struct ScreenTabDragSteps(#[schemars(range(min = 1, max = 64))] u32);

impl ScreenTabDragSteps {
    pub fn new(value: u32) -> Option<Self> {
        (1..=SCREEN_TAB_DRAG_POINTS_MAX as u32)
            .contains(&value)
            .then_some(Self(value))
    }
    pub fn get(self) -> u32 {
        self.0
    }
}

impl<'de> Deserialize<'de> for ScreenTabDragSteps {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = u32::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
        Self::new(value).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// The points a drag passes through in order, pressed at the first and released at the last
/// (2..=64 points).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct ScreenTabDragPath(#[schemars(length(min = 2, max = 64))] Vec<ScreenTabPoint>);

impl ScreenTabDragPath {
    pub fn new(points: Vec<ScreenTabPoint>) -> Option<Self> {
        (2..=SCREEN_TAB_DRAG_POINTS_MAX)
            .contains(&points.len())
            .then_some(Self(points))
    }
    pub fn points(&self) -> &[ScreenTabPoint] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ScreenTabDragPath {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let points =
            Vec::<ScreenTabPoint>::deserialize(d).map_err(|_| serde::de::Error::custom(FAIL))?;
        Self::new(points).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

/// One kind of site storage clear_storage removes for the tab's current origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScreenTabStorageKind {
    Cookies,
    LocalStorage,
    SessionStorage,
    IndexedDb,
    CacheStorage,
    ServiceWorkers,
}

/// The storages clear_storage removes; absent means every kind. When present it names 1..=6
/// distinct kinds.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, TS, JsonSchema)]
#[serde(transparent)]
pub struct ScreenTabStorageKinds(#[schemars(length(min = 1, max = 6))] Vec<ScreenTabStorageKind>);

impl ScreenTabStorageKinds {
    pub fn new(kinds: Vec<ScreenTabStorageKind>) -> Option<Self> {
        let distinct = kinds
            .iter()
            .enumerate()
            .all(|(i, kind)| !kinds[..i].contains(kind));
        (!kinds.is_empty() && kinds.len() <= 6 && distinct).then_some(Self(kinds))
    }
    pub fn kinds(&self) -> &[ScreenTabStorageKind] {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ScreenTabStorageKinds {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let kinds = Vec::<ScreenTabStorageKind>::deserialize(d)
            .map_err(|_| serde::de::Error::custom(FAIL))?;
        Self::new(kinds).ok_or_else(|| serde::de::Error::custom(FAIL))
    }
}

#[cfg(test)]
#[path = "ergonomics_tests.rs"]
mod tests;
