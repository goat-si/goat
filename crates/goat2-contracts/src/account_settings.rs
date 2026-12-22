//! Settings a person makes about several accounts of one provider (docs/design/devlog/
//! 2026-12-22-multi-account-detection-core.md): which account a driver uses, in which order the others
//! follow, and which are paused. Keys are driver kinds, values provider instance ids.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

use crate::settings::provider_order;

/// Most drivers one of the account maps may name.
pub const MAX_ACCOUNT_DRIVERS: usize = 64;

/// What happens to running sessions of a driver when a person switches its account.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RunningSessionSwitchPolicy {
    /// Ask each time.
    Ask,
    /// Restart running sessions on the new account.
    Restart,
    /// Keep running sessions on the account they started with.
    Keep,
}

/// One instance id per driver.
pub type AccountDefaults = BTreeMap<String, String>;

/// Instance ids per driver.
pub type AccountLists = BTreeMap<String, Vec<String>>;

/// One instance id per driver.
pub fn clean_defaults(
    map: BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, &'static str> {
    if map.len() > MAX_ACCOUNT_DRIVERS {
        return Err("account settings name more than 64 providers");
    }
    if map.iter().any(|(driver, id)| {
        !provider_order::is_instance_id(driver) || !provider_order::is_instance_id(id)
    }) {
        return Err("account settings hold an invalid provider or instance id");
    }
    Ok(map)
}

/// A list of instance ids per driver, each listed once. An empty list is dropped.
pub fn clean_lists(
    map: BTreeMap<String, Vec<String>>,
) -> Result<BTreeMap<String, Vec<String>>, &'static str> {
    if map.len() > MAX_ACCOUNT_DRIVERS {
        return Err("account settings name more than 64 providers");
    }
    let mut out = BTreeMap::new();
    for (driver, ids) in map {
        if !provider_order::is_instance_id(&driver) {
            return Err("account settings hold an invalid provider or instance id");
        }
        let ids = provider_order::clean(ids)?;
        if !ids.is_empty() {
            out.insert(driver, ids);
        }
    }
    Ok(out)
}

/// For `update_settings`: absent stays absent, null and invalid ids are refused. Boxed, so the frame and
/// the futures that carry it stay small.
pub(crate) fn defaults_present<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Box<AccountDefaults>>, D::Error> {
    clean_defaults(BTreeMap::deserialize(d)?)
        .map(|map| Some(Box::new(map)))
        .map_err(de::Error::custom)
}

/// For `update_settings`: see [defaults_present].
pub(crate) fn lists_present<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Box<AccountLists>>, D::Error> {
    clean_lists(BTreeMap::deserialize(d)?)
        .map(|map| Some(Box::new(map)))
        .map_err(de::Error::custom)
}

/// For `settings.json`: invalid entries are dropped, so a hand-edited file still reads.
pub(crate) fn defaults_file<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, String>, D::Error> {
    let mut map = BTreeMap::<String, String>::deserialize(d)?;
    map.retain(|driver, id| {
        provider_order::is_instance_id(driver) && provider_order::is_instance_id(id)
    });
    Ok(map.into_iter().take(MAX_ACCOUNT_DRIVERS).collect())
}

/// For `settings.json`: see [defaults_file].
pub(crate) fn lists_file<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, Vec<String>>, D::Error> {
    Ok(BTreeMap::<String, Vec<String>>::deserialize(d)?
        .into_iter()
        .filter(|(driver, _)| provider_order::is_instance_id(driver))
        .map(|(driver, ids)| (driver, provider_order::keep_valid(ids)))
        .filter(|(_, ids)| !ids.is_empty())
        .take(MAX_ACCOUNT_DRIVERS)
        .collect())
}

/// For `settings.json`: a policy written by a newer build reads as not chosen.
pub(crate) fn policy_file<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<RunningSessionSwitchPolicy>, D::Error> {
    let raw = Option::<serde_json::Value>::deserialize(d)?;
    Ok(raw.and_then(|value| serde_json::from_value(value).ok()))
}
