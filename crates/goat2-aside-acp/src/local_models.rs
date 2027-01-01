//! Read-only discovery of the models Aside Desktop has connected on this machine.
//!
//! Aside keeps provider credentials beside this metadata. The types here name only the fields the
//! catalog needs, unexpected JSON shapes are drained via `IgnoredAny` without buffering, and parse
//! errors are never reported (serde can quote a value in them).

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::marker::PhantomData;
use std::path::Path;

use serde::Deserialize;
use serde::de::{DeserializeOwned, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::catalog::{
    ALL_EFFORT_LEVELS, ASIDE_INSTANT_MODEL_ID, ASIDE_NORMAL_MODEL_ID, AsideModelEntry,
    EFFORT_ULTRABROWSE, SPEED_FAST, SPEED_STANDARD, SPEED_ULTRAFAST, human_provider_label,
    short_model_label,
};
use crate::cli_discovery::sanitize_non_secret_label;
use crate::config::AsideAcpConfig;
use crate::jsonc::blank_comments_and_trailing_commas;

const MAX_FILE_BYTES: u64 = 1024 * 1024;
const MAX_LABEL_LEN: usize = 128;
/// GOAT shows 256 models at most. The lists Aside fetched stop here, as Aside's own models come after them.
const MAX_LOCAL_MODELS: usize = 250;
const ASIDE_PROVIDER: &str = "aside";
const CUSTOM_PROVIDER: &str = "custom";

/// What this machine's Aside account adds to the CLI catalog.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalAsideModels {
    pub models: Vec<AsideModelEntry>,
    pub default_model: Option<PreferredModel>,
    /// Ids of managed models the person removed from Aside's own list.
    pub removed: Vec<String>,
}

/// The model a new session starts with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PreferredModel {
    pub id: String,
    pub effort: Option<String>,
    pub speed: Option<String>,
}

macro_rules! ignore_json {
    (unit => $out:expr) => {
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok($out)
        }
        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok($out)
        }
    };
    (bool => $out:expr) => {
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok($out)
        }
    };
    (num => $out:expr) => {
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok($out)
        }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok($out)
        }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok($out)
        }
    };
    (str => $out:expr) => {
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
            Ok($out)
        }
    };
    (seq => $out:expr) => {
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            while seq.next_element::<IgnoredAny>()?.is_some() {}
            Ok($out)
        }
    };
    (map => $out:expr) => {
        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok($out)
        }
    };
    ($($kind:ident),+ => $out:expr) => {
        $(ignore_json!($kind => $out);)+
    };
}

macro_rules! lossy_map_deserialize {
    ($ty:ty, $expecting:literal, |$out:ident, $key:ident, $map:ident| $body:block) => {
        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct V;
                impl<'de> Visitor<'de> for V {
                    type Value = $ty;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str($expecting)
                    }
                    fn visit_map<M: MapAccess<'de>>(
                        self,
                        mut $map: M,
                    ) -> Result<Self::Value, M::Error> {
                        let mut $out = <$ty>::default();
                        while let Some($key) = $map.next_key::<String>()? {
                            $body
                        }
                        Ok($out)
                    }
                    ignore_json!(unit, bool, num, str, seq => <$ty>::default());
                }
                deserializer.deserialize_any(V)
            }
        }
    };
}

struct LossyString(Option<String>);

impl<'de> Deserialize<'de> for LossyString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LossyString;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string or ignored JSON value")
            }
            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(LossyString(Some(value.to_owned())))
            }
            ignore_json!(unit, bool, num, seq, map => LossyString(None));
        }
        deserializer.deserialize_any(V)
    }
}

#[derive(Default)]
enum LossyProvider {
    #[default]
    Missing,
    Valid(String),
    Invalid,
}

impl<'de> Deserialize<'de> for LossyProvider {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LossyProvider;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an optional provider string")
            }
            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                if value.trim().is_empty() {
                    Ok(LossyProvider::Missing)
                } else {
                    Ok(LossyProvider::Valid(value.to_owned()))
                }
            }
            ignore_json!(unit => LossyProvider::Missing);
            ignore_json!(bool, num, seq, map => LossyProvider::Invalid);
        }
        deserializer.deserialize_any(V)
    }
}

struct LossyBool(Option<bool>);

impl<'de> Deserialize<'de> for LossyBool {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LossyBool;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a boolean or ignored JSON value")
            }
            fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
                Ok(LossyBool(Some(value)))
            }
            ignore_json!(unit, num, str, seq, map => LossyBool(None));
        }
        deserializer.deserialize_any(V)
    }
}

struct LossyF64(Option<f64>);

impl<'de> Deserialize<'de> for LossyF64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LossyF64;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a number or ignored JSON value")
            }
            fn visit_f64<E>(self, value: f64) -> Result<Self::Value, E> {
                Ok(LossyF64(Some(value)))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(LossyF64(Some(value as f64)))
            }
            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(LossyF64(Some(value as f64)))
            }
            ignore_json!(unit, bool, str, seq, map => LossyF64(None));
        }
        deserializer.deserialize_any(V)
    }
}

struct LossyU32(Option<u32>);

impl<'de> Deserialize<'de> for LossyU32 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LossyU32;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an unsigned 32-bit integer or ignored JSON value")
            }
            fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
                Ok(LossyU32(u32::try_from(value).ok()))
            }
            fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
                Ok(LossyU32(u32::try_from(value).ok()))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(LossyU32(None))
            }
            ignore_json!(unit, bool, str, seq, map => LossyU32(None));
        }
        deserializer.deserialize_any(V)
    }
}

struct NonNullValue(bool);

impl<'de> Deserialize<'de> for NonNullValue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = NonNullValue;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("any JSON value")
            }
            ignore_json!(unit => NonNullValue(false));
            ignore_json!(bool, num, str, seq, map => NonNullValue(true));
        }
        deserializer.deserialize_any(V)
    }
}

#[derive(Clone, Default)]
struct ThinkingMap {
    non_empty: bool,
    enabled: Vec<&'static str>,
    /// Levels the map names as null.
    absent: Vec<&'static str>,
}

struct LossyThinkingMap(Option<ThinkingMap>);

impl<'de> Deserialize<'de> for LossyThinkingMap {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LossyThinkingMap;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a thinking level map or ignored JSON value")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut non_empty = false;
                let mut enabled = Vec::new();
                let mut absent = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    let present = map.next_value::<NonNullValue>()?.0;
                    non_empty = true;
                    if let Some(&level) = ALL_EFFORT_LEVELS.iter().find(|&&level| {
                        level != EFFORT_ULTRABROWSE && key.trim().eq_ignore_ascii_case(level)
                    }) {
                        if present {
                            if !enabled.contains(&level) {
                                enabled.push(level);
                            }
                            absent.retain(|&existing| existing != level);
                        } else {
                            enabled.retain(|&existing| existing != level);
                            absent.push(level);
                        }
                    }
                }
                Ok(LossyThinkingMap(Some(ThinkingMap {
                    non_empty,
                    enabled,
                    absent,
                })))
            }
            ignore_json!(unit, bool, num, str, seq => LossyThinkingMap(None));
        }
        deserializer.deserialize_any(V)
    }
}

struct LossyVec<T>(Vec<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for LossyVec<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
            type Value = LossyVec<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array or ignored JSON value")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = seq.next_element::<T>()? {
                    items.push(item);
                }
                Ok(LossyVec(items))
            }
            ignore_json!(unit, bool, num, str, map => LossyVec(Vec::new()));
        }
        deserializer.deserialize_any(V(PhantomData))
    }
}

struct LossyMap<V>(BTreeMap<String, V>);

impl<'de, V: Deserialize<'de>> Deserialize<'de> for LossyMap<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor<V>(PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for MapVisitor<V> {
            type Value = LossyMap<V>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object or ignored JSON value")
            }
            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut entries = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, V>()? {
                    entries.insert(key, value);
                }
                Ok(LossyMap(entries))
            }
            ignore_json!(unit, bool, num, str, seq => LossyMap(BTreeMap::new()));
        }
        deserializer.deserialize_any(MapVisitor(PhantomData))
    }
}

fn collect_lossy_strings(items: Vec<LossyString>) -> Vec<String> {
    items.into_iter().filter_map(|item| item.0).collect()
}

mod connected;

#[derive(Default)]
struct AccountsFile {
    current_account_id: Option<u32>,
}

lossy_map_deserialize!(AccountsFile, "an accounts object", |file, key, map| {
    if key == "currentAccountId" {
        file.current_account_id = map.next_value::<LossyU32>()?.0;
    } else {
        let _ = map.next_value::<IgnoredAny>()?;
    }
});

#[derive(Default)]
struct ModelsFile {
    providers: BTreeMap<String, ProviderMetadata>,
}

lossy_map_deserialize!(ModelsFile, "a models file object", |file, key, map| {
    if key == "providers" {
        file.providers = map.next_value::<LossyMap<ProviderMetadata>>()?.0;
    } else {
        let _ = map.next_value::<IgnoredAny>()?;
    }
});

#[derive(Default)]
struct ProviderMetadata {
    name: Option<String>,
    models: Vec<ModelMetadata>,
    /// The person disconnected it. Aside keeps its settings.
    disconnected: bool,
    access: Option<connected::ModelAccess>,
}

lossy_map_deserialize!(
    ProviderMetadata,
    "a provider metadata object",
    |meta, key, map| {
        match key.as_str() {
            "name" => {
                meta.name = clean_label(map.next_value::<LossyString>()?.0.as_deref());
            }
            "models" => meta.models = map.next_value::<LossyVec<ModelMetadata>>()?.0,
            "asideDisconnected" => {
                meta.disconnected = map.next_value::<LossyBool>()?.0 == Some(true);
            }
            "accountModelCatalog" => meta.access = map.next_value()?,
            _ => {
                let _ = map.next_value::<IgnoredAny>()?;
            }
        }
    }
);

#[derive(Clone, Default)]
struct ModelMetadata {
    id: Option<String>,
    name: Option<String>,
    reasoning: Option<bool>,
    /// Level to presence map. Null marks a level the model lacks. Values are drained via `IgnoredAny`.
    thinking_level_map: Option<ThinkingMap>,
    available_thinking_levels: Vec<String>,
    context_window: Option<f64>,
    supports_fast_mode: Option<bool>,
    supports_ultrafast_mode: Option<bool>,
}

fn parse_model_field<'de, M: MapAccess<'de>>(
    meta: &mut ModelMetadata,
    key: &str,
    map: &mut M,
) -> Result<bool, M::Error> {
    match key {
        "id" => meta.id = map.next_value::<LossyString>()?.0,
        "name" => meta.name = map.next_value::<LossyString>()?.0,
        "reasoning" => meta.reasoning = map.next_value::<LossyBool>()?.0,
        "thinkingLevelMap" => meta.thinking_level_map = map.next_value::<LossyThinkingMap>()?.0,
        "availableThinkingLevels" => {
            meta.available_thinking_levels =
                collect_lossy_strings(map.next_value::<LossyVec<LossyString>>()?.0);
        }
        "contextWindow" => meta.context_window = map.next_value::<LossyF64>()?.0,
        "supportsFastMode" => meta.supports_fast_mode = map.next_value::<LossyBool>()?.0,
        "supportsUltrafastMode" => meta.supports_ultrafast_mode = map.next_value::<LossyBool>()?.0,
        _ => return Ok(false),
    }
    Ok(true)
}

lossy_map_deserialize!(
    ModelMetadata,
    "a model metadata object",
    |meta, key, map| {
        if !parse_model_field(&mut meta, &key, &mut map)? {
            let _ = map.next_value::<IgnoredAny>()?;
        }
    }
);

#[derive(Default)]
struct SettingsFile {
    default_model: DefaultModel,
    custom_models: Vec<SettingsModelItem>,
    aside_model_catalog: ManagedCatalog,
}

lossy_map_deserialize!(SettingsFile, "a settings object", |file, key, map| {
    match key.as_str() {
        "defaultModel" => file.default_model = map.next_value::<DefaultModel>()?,
        "customModels" => {
            file.custom_models = map.next_value::<LossyVec<SettingsModelItem>>()?.0;
        }
        "asideModelCatalog" => file.aside_model_catalog = map.next_value::<ManagedCatalog>()?,
        _ => {
            let _ = map.next_value::<IgnoredAny>()?;
        }
    }
});

#[derive(Default)]
struct DefaultModel {
    provider: LossyProvider,
    model_id: Option<String>,
    thinking_level: Option<String>,
    speed: Option<String>,
}

lossy_map_deserialize!(DefaultModel, "a default model object", |model, key, map| {
    match key.as_str() {
        "provider" => model.provider = map.next_value::<LossyProvider>()?,
        "modelId" => model.model_id = map.next_value::<LossyString>()?.0,
        "thinkingLevel" => model.thinking_level = map.next_value::<LossyString>()?.0,
        "speed" => model.speed = map.next_value::<LossyString>()?.0,
        _ => {
            let _ = map.next_value::<IgnoredAny>()?;
        }
    }
});

#[derive(Default)]
struct ManagedCatalog {
    added: Vec<SettingsModelItem>,
    removed: Vec<String>,
}

lossy_map_deserialize!(
    ManagedCatalog,
    "a managed catalog object",
    |catalog, key, map| {
        match key.as_str() {
            "added" => catalog.added = map.next_value::<LossyVec<SettingsModelItem>>()?.0,
            "removed" => {
                catalog.removed =
                    collect_lossy_strings(map.next_value::<LossyVec<LossyString>>()?.0);
            }
            _ => {
                let _ = map.next_value::<IgnoredAny>()?;
            }
        }
    }
);

#[derive(Default)]
struct SettingsModelMetadata {
    model: ModelMetadata,
    model_id: Option<String>,
    provider: LossyProvider,
    provider_name: Option<String>,
}

enum SettingsModelItem {
    Id(String),
    Object(Box<SettingsModelMetadata>),
    Ignored,
}

impl<'de> Deserialize<'de> for SettingsModelItem {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SettingsModelVisitor;

        impl<'de> Visitor<'de> for SettingsModelVisitor {
            type Value = SettingsModelItem;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a model id string or metadata object")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(SettingsModelItem::Id(value.to_owned()))
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut meta = SettingsModelMetadata::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "modelId" => meta.model_id = map.next_value::<LossyString>()?.0,
                        "provider" => meta.provider = map.next_value::<LossyProvider>()?,
                        "providerName" => meta.provider_name = map.next_value::<LossyString>()?.0,
                        other => {
                            if !parse_model_field(&mut meta.model, other, &mut map)? {
                                let _ = map.next_value::<IgnoredAny>()?;
                            }
                        }
                    }
                }
                Ok(SettingsModelItem::Object(Box::new(meta)))
            }

            ignore_json!(unit, bool, num, seq => SettingsModelItem::Ignored);
        }

        deserializer.deserialize_any(SettingsModelVisitor)
    }
}

/// Aside's folder of this machine, while local turns use it. A token and another machine have their own
/// account, which cannot run what an account here offers.
fn home_in_use(config: &AsideAcpConfig) -> Option<&Path> {
    let home = config.aside_home.as_deref()?;
    (config.on_this_machine() && config.active_token().is_none()).then_some(home)
}

/// That folder, and the name of the folder of the account in it.
pub(crate) fn account_in_use(config: &AsideAcpConfig) -> Option<(&Path, String)> {
    let home = home_in_use(config)?;
    Some((home, account_folder(home, config.account_selector())?))
}

/// The local models of the account the CLI uses. Empty when the CLI uses no account of this machine, or
/// when Aside has no readable files here.
pub fn load_local_models(config: &AsideAcpConfig) -> LocalAsideModels {
    let Some((home, account)) = account_in_use(config) else {
        return LocalAsideModels::default();
    };

    let settings =
        read_metadata::<SettingsFile>(home, &["u", &account, "settings.json"]).unwrap_or_default();
    let default_model = settings.default_model;
    let custom_models = settings.custom_models;
    let added = settings.aside_model_catalog.added;
    let removed: Vec<String> = settings
        .aside_model_catalog
        .removed
        .into_iter()
        .filter(|id| is_plain_text(id))
        .collect();

    let mut models = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut provider_labels = BTreeMap::new();

    let providers = read_metadata::<ModelsFile>(home, &["u", &account, "models.json"])
        .map(|file| file.providers)
        .unwrap_or_default();
    let mut connected = connected::connected_models(home, &account, &providers);
    let mut disconnected = HashSet::new();
    for (slug, provider) in providers {
        if provider.disconnected {
            disconnected.insert(slug);
            continue;
        }
        if !is_valid_provider_slug(&slug) {
            continue;
        }
        let provider_label = provider.name;
        if let Some(label) = &provider_label {
            provider_labels.insert(slug.clone(), label.clone());
        }
        for model in provider.models {
            if let Some(entry) = model_entry(&slug, provider_label.as_deref(), model, true)
                && !is_aside_removed(&entry.id, &removed)
                && seen_ids.insert(entry.id.clone())
            {
                models.push(entry);
            }
        }
    }

    for item in custom_models {
        if let Some(entry) = custom_model_entry(item, &provider_labels)
            && !disconnected.contains(&entry.provider)
            && !is_builtin_aside_model(&entry.id)
            && !is_aside_removed(&entry.id, &removed)
            && seen_ids.insert(entry.id.clone())
        {
            models.push(entry);
        }
    }

    for item in added {
        if let Some(entry) = aside_added_model_entry(item)
            && !is_builtin_aside_model(&entry.id)
            && !is_aside_removed(&entry.id, &removed)
            && seen_ids.insert(entry.id.clone())
        {
            models.push(entry);
        }
    }

    // What the person entered goes first, then the default model, then the rest of the fetched lists.
    let default_model = preferred_model(default_model);
    connected.sort_by_key(|entry| default_model.as_ref().is_none_or(|d| d.id != entry.id));
    for entry in connected {
        if models.len() < MAX_LOCAL_MODELS && seen_ids.insert(entry.id.clone()) {
            models.push(entry);
        }
    }

    LocalAsideModels {
        models,
        default_model,
        removed,
    }
}

/// Whether Aside has kept no account here yet, as on a machine where nobody has opened it.
pub(crate) fn never_opened(config: &AsideAcpConfig) -> bool {
    let home = config.aside_home.as_deref();
    home.is_some_and(|home| !home.join("accounts.json").exists() && !home.join("u").exists())
}

/// The account the Aside app of this machine shows, when the settings name none.
pub(crate) fn app_account(config: &AsideAcpConfig) -> Option<String> {
    let home = home_in_use(config).filter(|_| config.account.is_none())?;
    account_folder(home, None)
}

/// The name of the account's folder below <home>/u.
pub(crate) fn account_folder(home: &Path, selector: Option<&str>) -> Option<String> {
    let selected = selector
        .map(str::trim)
        .filter(|account| !account.is_empty() && *account != "default");
    let id = match selected {
        Some(account) => goat2_engine_api::aside_skills::selected_account_id(account)?,
        None => read_metadata::<AccountsFile>(home, &["accounts.json"])
            .and_then(|file| file.current_account_id)
            .map(u64::from)
            .unwrap_or(0),
    };
    Some(id.to_string())
}

fn read_metadata<T: DeserializeOwned>(home: &Path, below: &[&str]) -> Option<T> {
    read_json(home, below, MAX_FILE_BYTES)
}

fn read_json<T: DeserializeOwned>(home: &Path, below: &[&str], max_bytes: u64) -> Option<T> {
    let file = open_below(home, below)?;
    if !file
        .metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() <= max_bytes)
    {
        return None;
    }
    let mut content = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut content).ok()?;
    if content.len() as u64 > max_bytes {
        return None;
    }
    blank_comments_and_trailing_commas(&mut content);
    serde_json::from_slice(&content).ok()
}

/// Opens a file below `home` without following symlinks below `home`. Canonicalizing `home`
/// preserves macOS `/var` -> `/private/var` tolerance and opening it directly keeps search-only
/// (`0711`) parent directories working, while `tool_media::anchored` walks every step below.
#[cfg(unix)]
pub(crate) fn open_below(home: &Path, below: &[&str]) -> Option<File> {
    use goat2_engine_api::tool_media::anchored;
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::OpenOptionsExt;
    let (file_name, dirs) = below.split_last()?;
    let real_home = std::fs::canonicalize(home).ok()?;
    let home_dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&real_home)
        .ok()?;
    let mut dir = OwnedFd::from(home_dir);
    for segment in dirs {
        dir = anchored::open_dir_at(&dir, segment).ok()?;
    }
    anchored::open_file_at(&dir, file_name).ok()
}

#[cfg(not(unix))]
pub(crate) fn open_below(home: &Path, below: &[&str]) -> Option<File> {
    if below.is_empty() {
        return None;
    }
    let mut path = home.to_path_buf();
    for name in below {
        if matches!(*name, "" | "." | "..") || name.contains(['/', '\\', '\0']) {
            return None;
        }
        path.push(name);
        let meta = path.symlink_metadata().ok()?;
        if goat2_engine_api::private_fs::is_link_or_reparse_point(&meta) {
            return None;
        }
    }
    File::open(path).ok()
}

fn is_plain_text(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control)
}

fn is_valid_provider_slug(slug: &str) -> bool {
    is_plain_text(slug)
        && !slug.contains('/')
        && !slug.starts_with('-')
        && clean_label(Some(slug)).is_some()
}

fn is_valid_model_segment(model: &str) -> bool {
    is_plain_text(model) && model.split('/').all(|segment| !segment.trim().is_empty())
}

fn clean_label(value: Option<&str>) -> Option<String> {
    value.and_then(|text| sanitize_non_secret_label(text, MAX_LABEL_LEN))
}

fn strip_provider_prefix<'a>(provider: &str, model_id: &'a str) -> &'a str {
    model_id
        .strip_prefix(provider)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(model_id)
}

fn is_builtin_aside_model(id: &str) -> bool {
    id == ASIDE_NORMAL_MODEL_ID || id == ASIDE_INSTANT_MODEL_ID
}

fn is_aside_removed(id: &str, removed: &[String]) -> bool {
    id.strip_prefix("aside/")
        .is_some_and(|name| removed.iter().any(|r| r == id || r == name))
}

fn split_untrimmed_provider_model(raw_id: &str) -> Option<(&str, &str)> {
    let (provider, rest) = raw_id.split_once('/')?;
    if provider.is_empty() || rest.is_empty() {
        return None;
    }
    Some((provider, rest))
}

fn custom_model_entry(
    item: SettingsModelItem,
    provider_labels: &BTreeMap<String, String>,
) -> Option<AsideModelEntry> {
    match item {
        SettingsModelItem::Ignored => None,
        SettingsModelItem::Id(raw_id) => {
            if !is_plain_text(&raw_id) {
                return None;
            }
            let (provider, model_id) = match split_untrimmed_provider_model(&raw_id) {
                Some((provider, rest)) => (provider.to_owned(), rest.to_owned()),
                None => (CUSTOM_PROVIDER.to_owned(), raw_id),
            };
            let provider_label = provider_labels.get(&provider).map(String::as_str);
            model_entry(
                &provider,
                provider_label,
                ModelMetadata {
                    id: Some(model_id),
                    ..ModelMetadata::default()
                },
                false,
            )
        }
        SettingsModelItem::Object(mut meta) => {
            let raw_id = meta
                .model
                .id
                .take()
                .filter(|id| !id.trim().is_empty())
                .or(meta.model_id)?;
            if !is_plain_text(&raw_id) {
                return None;
            }
            let (provider, model_id, strip_prefix) = match meta.provider {
                LossyProvider::Invalid => return None,
                LossyProvider::Valid(provider) => (provider, raw_id, true),
                LossyProvider::Missing => match split_untrimmed_provider_model(&raw_id) {
                    Some((provider, rest)) => (provider.to_owned(), rest.to_owned(), false),
                    None => (CUSTOM_PROVIDER.to_owned(), raw_id, false),
                },
            };
            let explicit_label = clean_label(meta.provider_name.as_deref());
            let provider_label = explicit_label
                .as_deref()
                .or_else(|| provider_labels.get(&provider).map(String::as_str));
            meta.model.id = Some(model_id);
            model_entry(&provider, provider_label, meta.model, strip_prefix)
        }
    }
}

fn aside_added_model_entry(item: SettingsModelItem) -> Option<AsideModelEntry> {
    match item {
        SettingsModelItem::Ignored => None,
        SettingsModelItem::Id(raw_id) => model_entry(
            ASIDE_PROVIDER,
            None,
            ModelMetadata {
                id: Some(raw_id),
                ..ModelMetadata::default()
            },
            true,
        ),
        SettingsModelItem::Object(mut meta) => {
            match meta.provider {
                LossyProvider::Invalid => return None,
                LossyProvider::Valid(ref provider) if provider != ASIDE_PROVIDER => return None,
                LossyProvider::Valid(_) | LossyProvider::Missing => {}
            }
            let raw_id = meta
                .model
                .id
                .take()
                .filter(|id| !id.trim().is_empty())
                .or(meta.model_id)?;
            meta.model.id = Some(raw_id);
            model_entry(ASIDE_PROVIDER, None, meta.model, true)
        }
    }
}

fn model_entry(
    provider: &str,
    provider_label: Option<&str>,
    model: ModelMetadata,
    strip_prefix: bool,
) -> Option<AsideModelEntry> {
    let model_id = model.id?;
    if !is_valid_provider_slug(provider) || !is_plain_text(&model_id) {
        return None;
    }
    let raw_model = if strip_prefix {
        strip_provider_prefix(provider, &model_id)
    } else {
        model_id.as_str()
    };
    if !is_valid_model_segment(raw_model) {
        return None;
    }
    let id = format!("{provider}/{raw_model}");
    let name = clean_label(model.name.as_deref()).unwrap_or_else(|| raw_model.to_owned());
    let efforts = efforts(
        model.reasoning,
        model.thinking_level_map.as_ref(),
        &model.available_thinking_levels,
    );
    let source_label = provider_label
        .map(str::to_owned)
        .unwrap_or_else(|| human_provider_label(provider, None));
    Some(AsideModelEntry {
        id,
        short_name: Some(short_model_label(provider, raw_model, &name)),
        name,
        provider: provider.to_owned(),
        source_label,
        context_window_tokens: model
            .context_window
            .filter(|tokens| tokens.is_finite() && *tokens >= 1.0)
            .map(|tokens| tokens as u64),
        supports_ultrabrowse: efforts.iter().any(|level| level == EFFORT_ULTRABROWSE),
        efforts,
        speeds: speeds(model.supports_fast_mode, model.supports_ultrafast_mode),
    })
}

fn speeds(supports_fast: Option<bool>, supports_ultrafast: Option<bool>) -> Vec<String> {
    let mut out = vec![SPEED_STANDARD.to_owned()];
    if supports_fast.unwrap_or(false) {
        out.push(SPEED_FAST.to_owned());
    }
    if supports_ultrafast.unwrap_or(false) {
        out.push(SPEED_ULTRAFAST.to_owned());
    }
    out
}

fn efforts(
    reasoning: Option<bool>,
    levels: Option<&ThinkingMap>,
    available_levels: &[String],
) -> Vec<String> {
    if reasoning == Some(false) {
        return vec!["off".to_owned()];
    }
    let levels = levels.filter(|map| map.non_empty);
    let available = (!available_levels.is_empty()).then_some(available_levels);
    let mut efforts: Vec<String> = match (levels, available) {
        (Some(map), _) => ALL_EFFORT_LEVELS
            .iter()
            .filter(|level| **level != EFFORT_ULTRABROWSE)
            .filter(|level| map.enabled.contains(level))
            .map(|level| (*level).to_owned())
            .collect(),
        (None, Some(list)) => ALL_EFFORT_LEVELS
            .iter()
            .filter(|level| **level != EFFORT_ULTRABROWSE)
            .filter(|level| {
                list.iter()
                    .any(|item| item.trim().eq_ignore_ascii_case(level))
            })
            .map(|level| (*level).to_owned())
            .collect(),
        (None, None) => ["low", "medium", "high"].map(str::to_owned).to_vec(),
    };
    // Ultrabrowse runs at the model's highest thinking level, so it needs one.
    if efforts.iter().any(|level| level != "off") {
        efforts.push(EFFORT_ULTRABROWSE.to_owned());
    } else if efforts.is_empty() {
        efforts.push("off".to_owned());
    }
    efforts
}

fn normalize_effort(level: Option<&str>) -> Option<String> {
    let candidate = level?.trim().to_ascii_lowercase();
    ALL_EFFORT_LEVELS
        .iter()
        .find(|known| **known == candidate)
        .map(|known| (*known).to_owned())
}

fn normalize_speed(speed: Option<&str>) -> Option<String> {
    let candidate = speed?.trim().to_ascii_lowercase();
    match candidate.as_str() {
        "default" => Some("default".to_owned()),
        SPEED_STANDARD => Some(SPEED_STANDARD.to_owned()),
        SPEED_FAST => Some(SPEED_FAST.to_owned()),
        SPEED_ULTRAFAST => Some(SPEED_ULTRAFAST.to_owned()),
        _ => None,
    }
}

fn preferred_model(default: DefaultModel) -> Option<PreferredModel> {
    let raw_id = default.model_id?;
    if !is_plain_text(&raw_id) {
        return None;
    }
    let id = match default.provider {
        LossyProvider::Invalid => return None,
        LossyProvider::Valid(provider) => {
            if !is_valid_provider_slug(&provider) {
                return None;
            }
            let model = strip_provider_prefix(&provider, &raw_id);
            if !is_valid_model_segment(model) {
                return None;
            }
            format!("{provider}/{model}")
        }
        LossyProvider::Missing => {
            let (provider, model) = split_untrimmed_provider_model(&raw_id)?;
            if !is_valid_provider_slug(provider) || !is_valid_model_segment(model) {
                return None;
            }
            format!("{provider}/{model}")
        }
    };
    Some(PreferredModel {
        id,
        effort: normalize_effort(default.thinking_level.as_deref()),
        speed: normalize_speed(default.speed.as_deref()),
    })
}

#[cfg(all(test, unix))]
mod open_below_tests {
    use super::open_below;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn open_below_succeeds_under_search_only_parent_directory() {
        let root = tempfile::tempdir().unwrap();
        let parent = root.path().join("restricted");
        let home = parent.join("aside-home");
        std::fs::create_dir_all(home.join("u/0")).unwrap();
        std::fs::write(home.join("u/0/settings.json"), b"{}").unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o311)).unwrap();
        let opened = open_below(&home, &["u", "0", "settings.json"]);
        let _ = std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755));
        assert!(opened.is_some());
    }
}
