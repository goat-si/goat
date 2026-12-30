//! Serde defaults and bounded-field validators for [super::HostSettings].

use serde::Deserialize;

use super::{
    DEFAULT_AUTOMATIC_GIT_FETCH_INTERVAL_MS, MAX_AUTOMATIC_GIT_FETCH_INTERVAL_MS,
    MAX_MODEL_FAVORITE_MODEL_CHARS, MAX_MODEL_FAVORITES, MAX_PROVIDER_ORDER, ModelFavorite,
    ModelFavoriteChange, THREAD_TITLE_INSTRUCTIONS_MAX_UTF16,
};
use crate::attention::GoatBotAlerts;
use crate::model::{ModelSelection, ProviderOptionSelection, ProviderOptionSelectionValue};

pub(super) fn default_goat_bot_alerts() -> GoatBotAlerts {
    GoatBotAlerts::NeedsYou
}

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn is_true(v: &bool) -> bool {
    *v
}

pub(super) fn default_artifact_storage_limit_gib() -> u32 {
    crate::ARTIFACT_DEFAULT_STORAGE_LIMIT_GIB
}

pub(super) fn is_default_artifact_storage_limit(gib: &u32) -> bool {
    *gib == crate::ARTIFACT_DEFAULT_STORAGE_LIMIT_GIB
}

pub(super) fn artifact_storage_limit_gib<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<u32, D::Error> {
    let gib = u32::deserialize(d)?;
    if (1..=crate::ARTIFACT_MAX_STORAGE_LIMIT_GIB).contains(&gib) {
        Ok(gib)
    } else {
        Err(serde::de::Error::custom(
            "the artifact storage limit is 1 to 1024 GiB",
        ))
    }
}

/// [artifact_storage_limit_gib] for a present key of `update_settings`.
pub(crate) fn present_artifact_storage_limit_gib<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<u32>, D::Error> {
    artifact_storage_limit_gib(d).map(Some)
}

/// The limits of project servers ([crate::ProjectServer]), each a whole number in its range.
pub(crate) mod project_server_limits {
    use serde::{Deserialize, Deserializer, de::Error};

    macro_rules! limit {
        ($read:ident, $default:ident, $is_default:ident, $present:ident, $range:expr, $value:expr) => {
            pub fn $default() -> u32 {
                $value
            }
            pub fn $is_default(value: &u32) -> bool {
                *value == $value
            }
            pub fn $read<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
                let value = u32::deserialize(d)?;
                match $range.contains(&value) {
                    true => Ok(value),
                    false => Err(D::Error::custom("a project server limit is out of range")),
                }
            }
            /// For a present key of `update_settings`.
            pub fn $present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
                $read(d).map(Some)
            }
        };
    }
    limit!(
        idle_minutes,
        default_idle_minutes,
        is_default_idle_minutes,
        present_idle_minutes,
        1..=1440,
        crate::PROJECT_SERVER_DEFAULT_IDLE_MINUTES
    );
    limit!(
        max_per_project,
        default_max_per_project,
        is_default_max_per_project,
        present_max_per_project,
        1..=6,
        crate::PROJECT_SERVER_DEFAULT_MAX_PER_PROJECT
    );
    limit!(
        max_global,
        default_max_global,
        is_default_max_global,
        present_max_global,
        1..=16,
        crate::PROJECT_SERVER_DEFAULT_MAX_GLOBAL
    );
    limit!(
        memory_cap_mib,
        default_memory_cap_mib,
        is_default_memory_cap_mib,
        present_memory_cap_mib,
        256..=6144,
        crate::PROJECT_SERVER_DEFAULT_MEMORY_CAP_MIB
    );
}

pub(super) fn default_automatic_git_fetch_interval() -> u32 {
    DEFAULT_AUTOMATIC_GIT_FETCH_INTERVAL_MS
}

pub(crate) mod automatic_git_fetch_interval {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    pub(crate) fn clean(v: u32) -> Result<u32, &'static str> {
        if v > super::MAX_AUTOMATIC_GIT_FETCH_INTERVAL_MS {
            return Err("automatic git fetch interval exceeds 24 hours");
        }
        Ok(v)
    }

    pub fn serialize<S: Serializer>(v: &u32, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_u32(clean(*v).map_err(ser::Error::custom)?)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
        clean(u32::deserialize(d)?).map_err(de::Error::custom)
    }

    /// For an optional update field: absent stays absent, null is refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
        deserialize(d).map(Some)
    }
}

/// v1's default background model (settings.ts:1317-1330, model.ts:134,137 @916b5ccc1b2).
pub fn default_text_generation_model_selection() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-6-luna".into(),
        options: Some(vec![ProviderOptionSelection {
            id: "reasoningEffort".into(),
            value: ProviderOptionSelectionValue::Text("low".into()),
        }]),
    }
}

pub(crate) mod source_control_instructions {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(value.trim_matches(crate::serde_util::is_ecmascript_whitespace))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
        Ok(String::deserialize(deserializer)?
            .trim_matches(crate::serde_util::is_ecmascript_whitespace)
            .to_owned())
    }
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<String>, D::Error> {
        deserialize(deserializer).map(Some)
    }
}

pub(crate) mod title_instructions {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    /// Trims like v1 TrimmedString and applies the GOAT 2 bound.
    pub(crate) fn clean(v: &str) -> Result<String, &'static str> {
        let t = v.trim_matches(crate::serde_util::is_ecmascript_whitespace);
        if t.encode_utf16().count() > super::THREAD_TITLE_INSTRUCTIONS_MAX_UTF16 {
            return Err("thread title instructions are too long");
        }
        Ok(t.to_owned())
    }
    pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&clean(v).map_err(ser::Error::custom)?)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        clean(&String::deserialize(d)?).map_err(de::Error::custom)
    }
    /// For an optional update field: absent stays absent, null is refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<String>, D::Error> {
        deserialize(d).map(Some)
    }
}

/// [HostSettings::provider_order] as `update_settings` takes it (goat-si/goat#4257).
pub mod provider_order {
    use serde::{Deserialize, Deserializer, de};

    /// v1 `ProviderInstanceId` (contracts providerInstance.ts slug): a letter, then letters,
    /// digits, `_` or `-`, at most 64 characters.
    pub(crate) fn is_instance_id(id: &str) -> bool {
        let mut chars = id.chars();
        id.len() <= 64
            && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    }

    /// At most [super::MAX_PROVIDER_ORDER] provider instance ids, each listed once. The error
    /// names no id.
    pub fn clean(ids: Vec<String>) -> Result<Vec<String>, &'static str> {
        if ids.len() > super::MAX_PROVIDER_ORDER {
            return Err("provider order lists more than 128 providers");
        }
        let mut seen = std::collections::HashSet::new();
        for id in &ids {
            if !is_instance_id(id) {
                return Err("provider order holds an invalid provider instance id");
            }
            if !seen.insert(id.as_str()) {
                return Err("provider order lists a provider twice");
            }
        }
        Ok(ids)
    }

    /// For the `update_settings` field: absent stays absent, null is refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<String>>, D::Error> {
        clean(Vec::<String>::deserialize(d)?)
            .map(Some)
            .map_err(de::Error::custom)
    }

    /// The stored list as `clean` would take it: an invalid id or a repeat is dropped and the list is cut to
    /// [super::MAX_PROVIDER_ORDER], so a hand-edited settings.json still reads and never broadcasts a bad list.
    pub fn keep_valid(ids: Vec<String>) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out: Vec<String> = Vec::new();
        for id in ids {
            if out.len() == super::MAX_PROVIDER_ORDER {
                break;
            }
            if is_instance_id(&id) && seen.insert(id.clone()) {
                out.push(id);
            }
        }
        out
    }

    /// For `settings.json`: see [keep_valid].
    pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<String>, D::Error> {
        Vec::<String>::deserialize(d).map(keep_valid)
    }
}

/// [HostSettings::hub_standby_machines]: at most 64 distinct machine node ids.
pub mod hub_standby_machines {
    use serde::{Deserialize, Deserializer, de};

    const MAX: usize = 64;

    fn valid(id: &str) -> bool {
        !id.is_empty()
            && id.trim() == id
            && id.chars().count() <= 256
            && !id.chars().any(char::is_control)
    }

    /// For `update_settings`: absent stays absent, null and invalid ids are refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<String>>, D::Error> {
        let mut ids = Vec::<String>::deserialize(d)?;
        if ids.len() > MAX || !ids.iter().all(|id| valid(id)) {
            return Err(de::Error::custom("invalid hubStandbyMachines"));
        }
        ids.sort();
        ids.dedup();
        Ok(Some(ids))
    }

    /// For `settings.json`: drops invalid and repeated ids so a hand-edited file still reads.
    pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<String>, D::Error> {
        let mut ids = Vec::<String>::deserialize(d)?;
        ids.retain(|id| valid(id));
        ids.sort();
        ids.dedup();
        ids.truncate(MAX);
        Ok(ids)
    }
}

/// [HostSettings::model_favorites] and the `update_settings.setModelFavorites` changes that edit it
/// (goat-si/goat#6330).
pub mod model_favorites {
    use serde::{Deserialize, Deserializer, de};

    use super::{
        MAX_MODEL_FAVORITE_MODEL_CHARS, MAX_MODEL_FAVORITES, ModelFavorite, ModelFavoriteChange,
    };

    /// A provider instance id and a model id a favorite may name. The model id is what v1's
    /// `TrimmedNonEmptyString` takes, bounded, without control characters.
    fn is_valid(provider: &str, model: &str) -> bool {
        super::provider_order::is_instance_id(provider)
            && !model.is_empty()
            && model.trim() == model
            && model.chars().count() <= MAX_MODEL_FAVORITE_MODEL_CHARS
            && !model.chars().any(char::is_control)
    }

    /// At most [MAX_MODEL_FAVORITES] changes, each naming a valid provider and model. The error
    /// names no model.
    pub fn clean_changes(
        changes: Vec<ModelFavoriteChange>,
    ) -> Result<Vec<ModelFavoriteChange>, &'static str> {
        if changes.len() > MAX_MODEL_FAVORITES {
            return Err("setModelFavorites lists more than 256 changes");
        }
        if changes.iter().any(|c| !is_valid(&c.provider, &c.model)) {
            return Err("setModelFavorites holds an invalid provider instance id or model id");
        }
        Ok(changes)
    }

    /// For the `update_settings` field: absent stays absent, null and invalid changes are refused.
    pub fn deserialize_present<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Vec<ModelFavoriteChange>>, D::Error> {
        clean_changes(Vec::<ModelFavoriteChange>::deserialize(d)?)
            .map(Some)
            .map_err(de::Error::custom)
    }

    /// The list after `changes`, in order, as v1 applies them: a star adds a model not yet listed at
    /// the end, an unstar removes it. Refuses a result over [MAX_MODEL_FAVORITES] and leaves
    /// `favorites` unchanged then.
    pub fn apply(
        favorites: &mut Vec<ModelFavorite>,
        changes: &[ModelFavoriteChange],
    ) -> Result<(), &'static str> {
        let mut next = favorites.clone();
        for change in changes {
            let listed = next
                .iter()
                .position(|f| f.provider == change.provider && f.model == change.model);
            match (change.favorite, listed) {
                (true, None) => next.push(ModelFavorite {
                    provider: change.provider.clone(),
                    model: change.model.clone(),
                }),
                (false, Some(at)) => {
                    next.remove(at);
                }
                (true, Some(_)) | (false, None) => {}
            }
        }
        if next.len() > MAX_MODEL_FAVORITES {
            return Err("A computer keeps at most 256 favorite models. Unstar one first.");
        }
        *favorites = next;
        Ok(())
    }

    /// The stored list with invalid entries and repeats dropped and cut to [MAX_MODEL_FAVORITES], so a
    /// hand-edited settings.json still reads and never broadcasts a bad list.
    pub fn keep_valid(favorites: Vec<ModelFavorite>) -> Vec<ModelFavorite> {
        let mut out: Vec<ModelFavorite> = Vec::new();
        for favorite in favorites {
            if out.len() == MAX_MODEL_FAVORITES {
                break;
            }
            if is_valid(&favorite.provider, &favorite.model)
                && !out
                    .iter()
                    .any(|f| f.provider == favorite.provider && f.model == favorite.model)
            {
                out.push(favorite);
            }
        }
        out
    }

    /// For `settings.json`: see [keep_valid]. An entry that is not a favorite object is dropped too.
    pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<ModelFavorite>, D::Error> {
        let entries = Vec::<serde_json::Value>::deserialize(d)?;
        Ok(keep_valid(
            entries
                .into_iter()
                .filter_map(|entry| serde_json::from_value(entry).ok())
                .collect(),
        ))
    }
}

/// [HostSettings::memory_dream_authorized_providers]: positive provider instance ids (`codex`),
/// per-provider opt-outs (`!codex`), or the wildcard opt-out-all marker (`!*`).
pub mod dream_authorized_providers {
    use serde::{Deserialize, Deserializer, de};

    pub fn is_valid_entry(entry: &str) -> bool {
        if entry == "!*" {
            return true;
        }
        if let Some(rest) = entry.strip_prefix('!') {
            return super::provider_order::is_instance_id(rest);
        }
        super::provider_order::is_instance_id(entry)
    }

    /// Validates and deduplicates at most [super::MAX_PROVIDER_ORDER] entries (`<id>`, `!<id>`, `!*`).
    pub fn clean(ids: Vec<String>) -> Result<Vec<String>, &'static str> {
        if ids.len() > super::MAX_PROVIDER_ORDER {
            return Err("dream authorized providers lists more than 128 entries");
        }
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(ids.len());
        for raw in ids {
            let trimmed = raw.trim();
            if !is_valid_entry(trimmed) {
                return Err("dream authorized providers holds an invalid provider entry");
            }
            if seen.insert(trimmed.to_owned()) {
                out.push(trimmed.to_owned());
            }
        }
        Ok(out)
    }

    /// For `ClientFrame::UpdateSettings`: absent stays absent, null is refused.
    pub fn deserialize_present_boxed<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<Box<Vec<String>>>, D::Error> {
        clean(Vec::<String>::deserialize(d)?)
            .map(|v| Some(Box::new(v)))
            .map_err(de::Error::custom)
    }

    /// For `settings.json`: drops invalid/duplicate entries and caps length so hand-edited files load.
    pub fn keep_valid(ids: Vec<String>) -> Vec<String> {
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for raw in ids {
            if out.len() == super::MAX_PROVIDER_ORDER {
                break;
            }
            let trimmed = raw.trim();
            if is_valid_entry(trimmed) && seen.insert(trimmed.to_owned()) {
                out.push(trimmed.to_owned());
            }
        }
        out
    }

    pub(crate) fn deserialize_file<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<String>, D::Error> {
        Vec::<String>::deserialize(d).map(keep_valid)
    }
}
