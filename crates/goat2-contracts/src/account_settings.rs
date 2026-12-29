//! Settings a person makes about several accounts of one provider (docs/design/devlog/
//! 2026-12-22-multi-account-detection-core.md): which account a driver uses, in which order the others
//! follow, and which are paused. Keys are driver kinds, values provider instance ids.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

use crate::ProviderInstanceId;
use crate::settings::provider_order;

/// Most drivers one of the account maps may name.
pub const MAX_ACCOUNT_DRIVERS: usize = 64;

/// What happens to a driver's running and limit-stopped threads when a person switches its default account.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum RunningSessionSwitchPolicy {
    /// Ask each time.
    Ask,
    /// Move them to the new account, where they go on. What an unset policy means.
    #[default]
    Restart,
    /// Keep them on the account they started with.
    Keep,
}

/// Longest account name set_display_name takes, in characters.
pub const MAX_ACCOUNT_NAME_CHARS: usize = 128;

/// Most threads one move_threads edit names.
pub const MAX_MOVE_THREADS: usize = 256;

/// A full address, trimmed and lowercased. A masked one (`b•••@example.com`) fits several accounts, so it names nobody.
pub fn full_address(text: &str) -> Option<String> {
    let address = text.trim().to_lowercase();
    let (local, domain) = address.rsplit_once('@')?;
    let cut = |c: char| c.is_whitespace() || c.is_control() || matches!(c, '•' | '…' | '*');
    (!local.is_empty() && !domain.is_empty() && !address.contains(cut)).then_some(address)
}

/// The account a switch is meant for. The machine that owns the accounts compares it before it writes, and answers
/// without naming an address.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedAccount {
    /// The full address of the account. A masked one is refused.
    #[schemars(length(max = 320))]
    pub email: String,
    /// The provider's id of the account or workspace, when one address has several.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 256))]
    pub account_id: Option<String>,
}

impl ExpectedAccount {
    /// The address and the id are whole and short enough to compare.
    pub fn is_valid(&self) -> bool {
        let id_ok = |id: &String| {
            !id.trim().is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
        };
        self.email.len() <= 320
            && full_address(&self.email).is_some()
            && self.account_id.as_ref().is_none_or(id_ok)
    }

    /// The address with most of its name hidden, for people and agents.
    pub fn masked(&self) -> String {
        let address = self.email.trim();
        match (address.chars().next(), address.rsplit_once('@')) {
            (Some(first), Some((_, domain))) => format!("{first}•••@{domain}"),
            _ => "•••".to_owned(),
        }
    }
}

/// Names nobody, so an address never reaches a log this way.
impl std::fmt::Debug for ExpectedAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExpectedAccount").finish_non_exhaustive()
    }
}

/// One change to the accounts of one driver (patch_provider_accounts). It changes only the entry it names, so
/// edits of different accounts sent at the same time all stay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ProviderAccountEdit {
    /// The account new work of the driver uses when it names none. A paused or disabled account is refused.
    SetDefault {
        instance_id: ProviderInstanceId,
        /// Store it only while the account is confirmed as this one. Hosts that do not know the field refuse the edit.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        expected: Option<ExpectedAccount>,
    },
    /// Pause or resume one account.
    SetPaused {
        instance_id: ProviderInstanceId,
        paused: bool,
    },
    /// The order the driver's other accounts are tried in, whole. An empty list clears it.
    SetOrder {
        #[schemars(length(max = 128))]
        instance_ids: Vec<ProviderInstanceId>,
    },
    /// Name one account. An empty name clears it.
    SetDisplayName {
        instance_id: ProviderInstanceId,
        #[schemars(length(max = 128))]
        display_name: String,
    },
    /// Move the driver's running and limit-stopped threads to one account, where they go on: the answer to
    /// [ProviderAccounts::affected_threads] when the person is asked each time.
    MoveThreads {
        instance_id: ProviderInstanceId,
        /// Only these threads. Absent moves every affected one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        #[schemars(length(max = 256))]
        thread_ids: Option<Vec<crate::ThreadId>>,
    },
}

/// The account settings of one driver right after a patch_provider_accounts edit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderAccounts {
    pub driver: String,
    /// The account new work uses when it names none: the person's choice, else the driver's first account.
    /// Absent when there is neither.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub default_instance_id: Option<ProviderInstanceId>,
    pub order: Vec<ProviderInstanceId>,
    pub paused: Vec<ProviderInstanceId>,
    /// The new name after set_display_name. Absent when it was cleared and for the other edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    /// How many running or limit-stopped threads use another account of the driver, after a set_default that
    /// changed the default and after move_threads. With the policy restart they are moving, with ask they wait for
    /// the person's answer. Absent when there are none, with keep, and for the other edits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub affected_threads: Option<u32>,
}

/// One instance id per driver.
pub type AccountDefaults = BTreeMap<String, String>;

/// How many ids somebody else took first an add goes past before it gives up.
pub const MAX_TAKEN_ACCOUNT_IDS: usize = 16;

/// The id of the next account of a driver: codex-2, codex-3 and so on, the first that is not taken. Ids name
/// folders, so letter case does not tell two apart.
pub fn next_account_id<'a>(driver: &str, taken: impl IntoIterator<Item = &'a str>) -> String {
    let taken: std::collections::HashSet<String> =
        taken.into_iter().map(str::to_lowercase).collect();
    let mut slot = 2_usize;
    loop {
        let id = format!("{driver}-{slot}");
        if !taken.contains(&id.to_lowercase()) {
            return id;
        }
        slot += 1;
    }
}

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
