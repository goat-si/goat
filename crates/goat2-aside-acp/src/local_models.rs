//! Read-only discovery of the models Aside Desktop has connected on this machine.
//!
//! Aside keeps provider credentials beside this metadata. The types here name only the fields the
//! catalog needs, and parse errors are never reported (serde can quote a value in them).

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use serde::Deserialize;
use serde::de::{DeserializeOwned, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

use crate::catalog::{
    ALL_EFFORT_LEVELS, AsideModelEntry, EFFORT_ULTRABROWSE, SPEED_FAST, SPEED_STANDARD,
    SPEED_ULTRAFAST, human_provider_label, short_model_label, split_provider_model, wire_model_id,
};
use crate::config::AsideAcpConfig;
use crate::jsonc::blank_comments_and_trailing_commas;

const MAX_FILE_BYTES: u64 = 1024 * 1024;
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountsFile {
    current_account_id: Option<u32>,
}

#[derive(Deserialize)]
struct ModelsFile {
    #[serde(default)]
    providers: BTreeMap<String, ProviderMetadata>,
}

#[derive(Deserialize)]
struct ProviderMetadata {
    name: Option<String>,
    #[serde(default)]
    models: Option<Vec<ModelMetadata>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelMetadata {
    id: String,
    name: Option<String>,
    reasoning: Option<bool>,
    /// Level to provider value. Null marks a level the model lacks. The values are not kept.
    thinking_level_map: Option<BTreeMap<String, Option<IgnoredAny>>>,
    available_thinking_levels: Option<Vec<String>>,
    context_window: Option<f64>,
    supports_fast_mode: Option<bool>,
    supports_ultrafast_mode: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsFile {
    default_model: Option<DefaultModel>,
    #[serde(default)]
    custom_models: Option<Vec<SettingsModelItem>>,
    aside_model_catalog: Option<ManagedCatalog>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DefaultModel {
    provider: Option<String>,
    model_id: Option<String>,
    thinking_level: Option<String>,
    speed: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManagedCatalog {
    #[serde(default)]
    added: Option<Vec<SettingsModelItem>>,
    #[serde(default)]
    removed: Option<Vec<String>>,
}

#[derive(Default)]
struct SettingsModelMetadata {
    id: Option<String>,
    model_id: Option<String>,
    provider: Option<String>,
    provider_name: Option<String>,
    name: Option<String>,
    reasoning: Option<bool>,
    thinking_level_map: Option<BTreeMap<String, Option<IgnoredAny>>>,
    available_thinking_levels: Option<Vec<String>>,
    context_window: Option<f64>,
    supports_fast_mode: Option<bool>,
    supports_ultrafast_mode: Option<bool>,
}

enum SettingsModelItem {
    Id(String),
    Object(Box<SettingsModelMetadata>),
    Ignored,
}

impl<'de> Deserialize<'de> for SettingsModelItem {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct SettingsModelVisitor;

        impl<'de> Visitor<'de> for SettingsModelVisitor {
            type Value = SettingsModelItem;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a model id string or metadata object")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
                Ok(SettingsModelItem::Id(value.to_owned()))
            }

            fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
                Ok(SettingsModelItem::Id(value))
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut meta = SettingsModelMetadata::default();
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "id" => meta.id = map.next_value()?,
                        "modelId" => meta.model_id = map.next_value()?,
                        "provider" => meta.provider = map.next_value()?,
                        "providerName" => meta.provider_name = map.next_value()?,
                        "name" => meta.name = map.next_value()?,
                        "reasoning" => meta.reasoning = map.next_value()?,
                        "thinkingLevelMap" => meta.thinking_level_map = map.next_value()?,
                        "availableThinkingLevels" => {
                            meta.available_thinking_levels = map.next_value()?;
                        }
                        "contextWindow" => meta.context_window = map.next_value()?,
                        "supportsFastMode" => meta.supports_fast_mode = map.next_value()?,
                        "supportsUltrafastMode" => {
                            meta.supports_ultrafast_mode = map.next_value()?;
                        }
                        _ => {
                            let _ = map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(SettingsModelItem::Object(Box::new(meta)))
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(SettingsModelItem::Ignored)
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(SettingsModelItem::Ignored)
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(SettingsModelItem::Ignored)
            }

            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(SettingsModelItem::Ignored)
            }

            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(SettingsModelItem::Ignored)
            }

            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(SettingsModelItem::Ignored)
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: SeqAccess<'de>,
            {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(SettingsModelItem::Ignored)
            }
        }

        deserializer.deserialize_any(SettingsModelVisitor)
    }
}

/// The local models of the account the CLI uses. Empty when the CLI drives another machine, or when
/// Aside has no readable files here.
pub fn load_local_models(config: &AsideAcpConfig) -> LocalAsideModels {
    let Some((home, account)) = config
        .aside_home
        .as_deref()
        .filter(|_| config.on_this_machine())
        .and_then(|home| Some((home, account_folder(home, config.account.as_deref())?)))
    else {
        return LocalAsideModels::default();
    };

    let settings = read_metadata::<SettingsFile>(home, &["u", &account, "settings.json"]);
    let (default_model, custom_models, managed) = settings
        .map(|file| {
            (
                file.default_model,
                file.custom_models.unwrap_or_default(),
                file.aside_model_catalog,
            )
        })
        .unwrap_or_default();
    let (added, removed): (Vec<SettingsModelItem>, Vec<String>) = managed
        .map(|catalog| {
            let removed = catalog
                .removed
                .unwrap_or_default()
                .into_iter()
                .filter(|id| is_plain_text(id))
                .collect();
            (catalog.added.unwrap_or_default(), removed)
        })
        .unwrap_or_default();

    let mut models = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut provider_labels = BTreeMap::new();

    let providers = read_metadata::<ModelsFile>(home, &["u", &account, "models.json"])
        .map(|file| file.providers)
        .unwrap_or_default();
    for (slug, provider) in providers {
        if !is_valid_provider_slug(&slug) {
            continue;
        }
        let provider_label = clean_label(provider.name.as_deref());
        if let Some(label) = &provider_label {
            provider_labels.insert(slug.clone(), label.clone());
        }
        for model in provider.models.unwrap_or_default() {
            if let Some(entry) = model_entry(&slug, provider_label.as_deref(), model)
                && !is_aside_removed(&entry.id, &removed)
                && seen_ids.insert(entry.id.clone())
            {
                models.push(entry);
            }
        }
    }

    for item in custom_models {
        if let Some(entry) = custom_model_entry(item, &provider_labels)
            && !is_aside_removed(&entry.id, &removed)
            && seen_ids.insert(entry.id.clone())
        {
            models.push(entry);
        }
    }

    for item in added {
        if let Some(entry) = aside_added_model_entry(item)
            && !is_aside_removed(&entry.id, &removed)
            && seen_ids.insert(entry.id.clone())
        {
            models.push(entry);
        }
    }

    LocalAsideModels {
        models,
        default_model: default_model.and_then(preferred_model),
        removed,
    }
}

/// The name of the account's folder below <home>/u.
pub(crate) fn account_folder(home: &Path, selector: Option<&str>) -> Option<String> {
    let selected = selector
        .map(str::trim)
        .filter(|account| !account.is_empty() && *account != "default");
    let id = match selected {
        Some(account) => selected_account_id(account)?,
        None => read_metadata::<AccountsFile>(home, &["accounts.json"])
            .and_then(|file| file.current_account_id)
            .unwrap_or(0),
    };
    Some(id.to_string())
}

/// The number in "u1" or "u1:<profile>".
fn selected_account_id(selector: &str) -> Option<u32> {
    let account = selector.split_once(':').map_or(selector, |(id, _)| id);
    let digits = account.strip_prefix('u').unwrap_or(account);
    digits
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
}

fn read_metadata<T: DeserializeOwned>(home: &Path, below: &[&str]) -> Option<T> {
    let file = open_below(home, below)?;
    if !file
        .metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_FILE_BYTES)
    {
        return None;
    }
    let mut content = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut content)
        .ok()?;
    if content.len() as u64 > MAX_FILE_BYTES {
        return None;
    }
    blank_comments_and_trailing_commas(&mut content);
    serde_json::from_slice(&content).ok()
}

/// Opens a file below the home folder, following no symbolic link there. Every step starts from the
/// folder already open, so a folder swapped for a link meanwhile is refused too.
#[cfg(unix)]
pub(crate) fn open_below(home: &Path, below: &[&str]) -> Option<File> {
    use std::os::fd::{AsRawFd, FromRawFd};
    let mut open = File::open(home).ok()?;
    for (index, name) in below.iter().enumerate() {
        let folder = if index + 1 < below.len() {
            libc::O_DIRECTORY
        } else {
            0
        };
        let name = std::ffi::CString::new(*name).ok()?;
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC | folder;
        // SAFETY: the folder and the name outlive the call, and a returned descriptor is ours alone.
        open = unsafe {
            let descriptor = libc::openat(open.as_raw_fd(), name.as_ptr(), flags);
            if descriptor < 0 {
                return None;
            }
            File::from_raw_fd(descriptor)
        };
    }
    Some(open)
}

#[cfg(not(unix))]
pub(crate) fn open_below(home: &Path, below: &[&str]) -> Option<File> {
    let mut path = home.to_path_buf();
    for name in below {
        path.push(name);
        if path.symlink_metadata().ok()?.is_symlink() {
            return None;
        }
    }
    File::open(path).ok()
}

fn is_plain_text(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control)
}

fn is_valid_provider_slug(slug: &str) -> bool {
    is_plain_text(slug) && !slug.contains('/') && !slug.starts_with('-')
}

fn is_valid_model_segment(model: &str) -> bool {
    is_plain_text(model) && model.split('/').all(|segment| !segment.trim().is_empty())
}

fn clean_label(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
        .map(str::to_owned)
}

fn strip_provider_prefix<'a>(provider: &str, model_id: &'a str) -> &'a str {
    model_id
        .strip_prefix(provider)
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(model_id)
}

fn is_aside_removed(id: &str, removed: &[String]) -> bool {
    id.strip_prefix("aside/")
        .is_some_and(|name| removed.iter().any(|r| r == id || r == name))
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
            let (provider, model_id) = match split_provider_model(&raw_id) {
                Some((provider, rest)) => (provider.to_owned(), rest.to_owned()),
                None => (CUSTOM_PROVIDER.to_owned(), raw_id),
            };
            let provider_label = provider_labels.get(&provider).map(String::as_str);
            model_entry(
                &provider,
                provider_label,
                ModelMetadata {
                    id: model_id,
                    name: None,
                    reasoning: None,
                    thinking_level_map: None,
                    available_thinking_levels: None,
                    context_window: None,
                    supports_fast_mode: None,
                    supports_ultrafast_mode: None,
                },
            )
        }
        SettingsModelItem::Object(meta) => {
            let raw_id = meta
                .id
                .filter(|id| !id.trim().is_empty())
                .or(meta.model_id)?;
            if !is_plain_text(&raw_id) {
                return None;
            }
            let (provider, model_id) = match meta.provider.filter(|p| !p.trim().is_empty()) {
                Some(provider) => (provider, raw_id),
                None => match split_provider_model(&raw_id) {
                    Some((provider, rest)) => (provider.to_owned(), rest.to_owned()),
                    None => (CUSTOM_PROVIDER.to_owned(), raw_id),
                },
            };
            let explicit_label = clean_label(meta.provider_name.as_deref());
            let provider_label = explicit_label
                .as_deref()
                .or_else(|| provider_labels.get(&provider).map(String::as_str));
            model_entry(
                &provider,
                provider_label,
                ModelMetadata {
                    id: model_id,
                    name: meta.name,
                    reasoning: meta.reasoning,
                    thinking_level_map: meta.thinking_level_map,
                    available_thinking_levels: meta.available_thinking_levels,
                    context_window: meta.context_window,
                    supports_fast_mode: meta.supports_fast_mode,
                    supports_ultrafast_mode: meta.supports_ultrafast_mode,
                },
            )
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
                id: raw_id,
                name: None,
                reasoning: None,
                thinking_level_map: None,
                available_thinking_levels: None,
                context_window: None,
                supports_fast_mode: None,
                supports_ultrafast_mode: None,
            },
        ),
        SettingsModelItem::Object(meta) => {
            if let Some(provider) = meta.provider.as_deref().map(str::trim)
                && !provider.is_empty()
                && provider != ASIDE_PROVIDER
            {
                return None;
            }
            let raw_id = meta
                .id
                .filter(|id| !id.trim().is_empty())
                .or(meta.model_id)?;
            model_entry(
                ASIDE_PROVIDER,
                None,
                ModelMetadata {
                    id: raw_id,
                    name: meta.name,
                    reasoning: meta.reasoning,
                    thinking_level_map: meta.thinking_level_map,
                    available_thinking_levels: meta.available_thinking_levels,
                    context_window: meta.context_window,
                    supports_fast_mode: meta.supports_fast_mode,
                    supports_ultrafast_mode: meta.supports_ultrafast_mode,
                },
            )
        }
    }
}

fn model_entry(
    provider: &str,
    provider_label: Option<&str>,
    model: ModelMetadata,
) -> Option<AsideModelEntry> {
    if !is_valid_provider_slug(provider) || !is_plain_text(&model.id) {
        return None;
    }
    let raw_model = strip_provider_prefix(provider, &model.id);
    if !is_valid_model_segment(raw_model) {
        return None;
    }
    let id = wire_model_id(provider, raw_model)?;
    let name = clean_label(model.name.as_deref()).unwrap_or_else(|| raw_model.to_owned());
    let efforts = efforts(
        model.reasoning,
        model.thinking_level_map.as_ref(),
        model.available_thinking_levels.as_deref(),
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
    levels: Option<&BTreeMap<String, Option<IgnoredAny>>>,
    available_levels: Option<&[String]>,
) -> Vec<String> {
    let levels = levels.filter(|map| !map.is_empty());
    let available = available_levels.filter(|list| !list.is_empty());
    if !reasoning.unwrap_or(levels.is_some() || available.is_some()) {
        return vec!["off".to_owned()];
    }
    let mut efforts: Vec<String> = match (levels, available) {
        (Some(map), _) => ALL_EFFORT_LEVELS
            .iter()
            .filter(|level| **level != EFFORT_ULTRABROWSE)
            .filter(|level| map.get(**level).is_some_and(Option::is_some))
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
    let id = match default.provider.as_deref() {
        Some(provider) => {
            if !is_valid_provider_slug(provider) {
                return None;
            }
            let model = strip_provider_prefix(provider, &raw_id);
            if !is_valid_model_segment(model) {
                return None;
            }
            wire_model_id(provider, model)?
        }
        None => {
            let (provider, model) = split_provider_model(&raw_id)?;
            if !is_valid_provider_slug(provider) || !is_valid_model_segment(model) {
                return None;
            }
            wire_model_id(provider, model)?
        }
    };
    Some(PreferredModel {
        id,
        effort: normalize_effort(default.thinking_level.as_deref()),
        speed: normalize_speed(default.speed.as_deref()),
    })
}
