//! Read-only discovery of the models Aside Desktop has connected on this machine.
//!
//! Aside keeps provider credentials beside this metadata. The types here name only the fields the
//! catalog needs, and parse errors are never reported (serde can quote a value in them).

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde::de::{DeserializeOwned, IgnoredAny};

use crate::catalog::{
    ALL_EFFORT_LEVELS, AsideModelEntry, EFFORT_ULTRABROWSE, SPEED_STANDARD, human_provider_label,
    short_model_label, wire_model_id,
};
use crate::config::AsideAcpConfig;
use crate::jsonc::blank_comments_and_trailing_commas;

const MAX_FILE_BYTES: u64 = 1024 * 1024;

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
    #[serde(default)]
    models: Vec<ModelMetadata>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelMetadata {
    id: String,
    name: Option<String>,
    reasoning: Option<bool>,
    /// Level to provider value. Null marks a level the model lacks. The values are not kept.
    thinking_level_map: Option<BTreeMap<String, Option<IgnoredAny>>>,
    context_window: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsFile {
    default_model: Option<DefaultModel>,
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
struct ManagedCatalog {
    #[serde(default)]
    removed: Vec<String>,
}

/// The local models of the account the CLI uses. Empty when the CLI drives another machine, or when
/// Aside has no readable files here.
pub fn load_local_models(config: &AsideAcpConfig) -> LocalAsideModels {
    let on_this_machine = config
        .host
        .as_deref()
        .is_none_or(|host| host.trim().eq_ignore_ascii_case("local"));
    let Some(account_dir) = config
        .aside_home
        .as_deref()
        .filter(|_| on_this_machine)
        .and_then(|home| account_dir(home, config.account.as_deref()))
    else {
        return LocalAsideModels::default();
    };
    let models = read_metadata::<ModelsFile>(&account_dir.join("models.json"))
        .map(|file| file.providers)
        .unwrap_or_default()
        .into_iter()
        .filter(|(slug, _)| is_plain_text(slug) && !slug.contains('/') && !slug.starts_with('-'))
        .flat_map(|(slug, provider)| {
            provider
                .models
                .into_iter()
                .filter(|model| is_plain_text(&model.id))
                .filter_map(move |model| model_entry(&slug, model))
        })
        .collect();
    let settings = read_metadata::<SettingsFile>(&account_dir.join("settings.json"));
    let (default_model, managed) = settings
        .map(|file| (file.default_model, file.aside_model_catalog))
        .unwrap_or_default();
    LocalAsideModels {
        models,
        default_model: default_model.and_then(preferred_model),
        removed: managed.map(|catalog| catalog.removed).unwrap_or_default(),
    }
}

/// <home>/u/<id>, with no symbolic link below the home folder.
fn account_dir(home: &Path, selector: Option<&str>) -> Option<PathBuf> {
    let selected = selector
        .map(str::trim)
        .filter(|account| !account.is_empty() && *account != "default");
    let id = match selected {
        Some(account) => selected_account_id(account)?,
        None => read_metadata::<AccountsFile>(&home.join("accounts.json"))
            .and_then(|file| file.current_account_id)
            .unwrap_or(0),
    };
    let accounts = home.join("u");
    let dir = accounts.join(id.to_string());
    let is_real_folder = |path: &Path| path.symlink_metadata().is_ok_and(|meta| meta.is_dir());
    (is_real_folder(&accounts) && is_real_folder(&dir)).then_some(dir)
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

fn read_metadata<T: DeserializeOwned>(path: &Path) -> Option<T> {
    let usable = |meta: std::fs::Metadata| meta.is_file() && meta.len() <= MAX_FILE_BYTES;
    if !usable(path.symlink_metadata().ok()?) {
        return None;
    }
    let mut options = OpenOptions::new();
    options.read(true);
    // The file can be swapped for a link or a pipe after the check above.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let file = options.open(path).ok()?;
    if !usable(file.metadata().ok()?) {
        return None;
    }
    let mut content = Vec::new();
    file.take(MAX_FILE_BYTES).read_to_end(&mut content).ok()?;
    blank_comments_and_trailing_commas(&mut content);
    serde_json::from_slice(&content).ok()
}

fn is_plain_text(id: &str) -> bool {
    !id.is_empty() && id.trim() == id && !id.chars().any(char::is_control)
}

fn model_entry(provider: &str, model: ModelMetadata) -> Option<AsideModelEntry> {
    let id = wire_model_id(provider, &model.id)?;
    let name = model
        .name
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| model.id.clone());
    let efforts = efforts(model.reasoning, model.thinking_level_map.as_ref());
    Some(AsideModelEntry {
        id,
        short_name: Some(short_model_label(provider, &model.id, &name)),
        name,
        provider: provider.to_owned(),
        source_label: human_provider_label(provider, None),
        context_window_tokens: model
            .context_window
            .filter(|tokens| *tokens >= 1.0)
            .map(|tokens| tokens as u64),
        supports_ultrabrowse: efforts.iter().any(|level| level == EFFORT_ULTRABROWSE),
        efforts,
        speeds: vec![SPEED_STANDARD.to_owned()],
    })
}

fn efforts(
    reasoning: Option<bool>,
    levels: Option<&BTreeMap<String, Option<IgnoredAny>>>,
) -> Vec<String> {
    let levels = levels.filter(|map| !map.is_empty());
    if !reasoning.unwrap_or(levels.is_some()) {
        return vec!["off".to_owned()];
    }
    let mut efforts: Vec<String> = match levels {
        Some(map) => ALL_EFFORT_LEVELS
            .iter()
            .filter(|level| **level != EFFORT_ULTRABROWSE)
            .filter(|level| map.get(**level).is_some_and(Option::is_some))
            .map(|level| (*level).to_owned())
            .collect(),
        None => ["low", "medium", "high"].map(str::to_owned).to_vec(),
    };
    // Ultrabrowse runs at the model's highest thinking level, so it needs one.
    if efforts.iter().any(|level| level != "off") {
        efforts.push(EFFORT_ULTRABROWSE.to_owned());
    } else if efforts.is_empty() {
        efforts.push("off".to_owned());
    }
    efforts
}

fn preferred_model(default: DefaultModel) -> Option<PreferredModel> {
    Some(PreferredModel {
        id: wire_model_id(&default.provider?, &default.model_id?)?,
        effort: default.thinking_level,
        speed: default.speed,
    })
}
