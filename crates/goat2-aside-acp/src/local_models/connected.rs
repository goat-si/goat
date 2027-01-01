//! Models of the providers that Aside connects by a subscription or a key. `models.json` lists none for them.
//!
//! Aside keeps the list its own picker shows in the account's `cache/models.json`, one entry per provider, and
//! fetches an entry only while that provider is connected. The entry stays after a disconnect, so the marks in
//! `models.json` count too. No file with credentials is opened.

use super::*;

const MAX_CATALOG_BYTES: u64 = 16 * 1024 * 1024;
/// How far an entry may lag behind the newest one. A turn refreshes only its own provider, and Aside's model
/// list refreshes every connected one, so a shorter time would hide a provider that is merely idle.
const MAX_LAG_MS: f64 = 7.0 * 24.0 * 3600.0 * 1000.0;

const CLAUDE_CODE: &str = "claude-code";
const ANTHROPIC: &str = "anthropic";
const OPENAI_CODEX: &str = "openai-codex";

/// Which models the connected account may use, as Aside recorded it.
#[derive(Default)]
pub(super) struct ModelAccess {
    ids: Option<Vec<String>>,
    scopes: BTreeMap<String, ModelAccess>,
    fast: Option<Vec<String>>,
    ultrafast: Vec<String>,
}

lossy_map_deserialize!(ModelAccess, "a model access object", |access, key, map| {
    let mut strings = || {
        let items = map.next_value::<LossyVec<LossyString>>()?;
        Ok::<_, M::Error>(collect_lossy_strings(items.0))
    };
    match key.as_str() {
        "modelIds" => access.ids = Some(strings()?),
        "fastModelIds" => access.fast = Some(strings()?),
        "ultrafastModelIds" => access.ultrafast = strings()?,
        "scopes" => access.scopes = map.next_value::<LossyMap<ModelAccess>>()?.0,
        _ => {
            let _ = map.next_value::<IgnoredAny>()?;
        }
    }
});

impl ModelAccess {
    fn has(&self, id: &str) -> bool {
        let own = self.ids.iter().flatten().any(|known| known == id);
        own || self.scopes.values().any(|scope| scope.has(id))
    }
}

#[derive(Default)]
struct CodexFile {
    catalog: ModelAccess,
}

lossy_map_deserialize!(CodexFile, "a model access file", |file, key, map| {
    if key == "catalog" {
        file.catalog = map.next_value::<ModelAccess>()?;
    } else {
        let _ = map.next_value::<IgnoredAny>()?;
    }
});

#[derive(Default)]
struct Catalog {
    models: Vec<ModelMetadata>,
    visible: Vec<String>,
}

lossy_map_deserialize!(Catalog, "a provider catalog", |catalog, key, map| {
    match key.as_str() {
        "models" => catalog.models = map.next_value::<LossyVec<ModelMetadata>>()?.0,
        "visibleModelIds" => {
            catalog.visible = collect_lossy_strings(map.next_value::<LossyVec<LossyString>>()?.0);
        }
        _ => {
            let _ = map.next_value::<IgnoredAny>()?;
        }
    }
});

#[derive(Default)]
struct CacheEntry {
    catalog: Catalog,
    updated_at: f64,
}

lossy_map_deserialize!(CacheEntry, "a cache entry", |entry, key, map| {
    match key.as_str() {
        "value" => entry.catalog = map.next_value::<Catalog>()?,
        "updatedAt" => entry.updated_at = map.next_value::<LossyF64>()?.0.unwrap_or_default(),
        _ => {
            let _ = map.next_value::<IgnoredAny>()?;
        }
    }
});

/// The provider in a cache key such as `["models","provider-catalog","anthropic"]`.
fn catalog_provider(key: &str) -> Option<String> {
    match serde_json::from_str::<[String; 3]>(key).ok()? {
        [space, kind, provider] if space == "models" && kind == "provider-catalog" => {
            Some(provider)
        }
        _ => None,
    }
}

pub(super) fn connected_models(
    home: &Path,
    account: &str,
    providers: &BTreeMap<String, ProviderMetadata>,
) -> Vec<AsideModelEntry> {
    let below = |file| ["u", account, "cache", file];
    let cache = read_json::<LossyMap<CacheEntry>>(home, &below("models.json"), MAX_CATALOG_BYTES);
    let mut catalogs: BTreeMap<String, CacheEntry> = cache
        .map(|file| file.0)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(key, entry)| Some((catalog_provider(&key)?, entry)))
        .collect();
    let newest = catalogs.values().map(|c| c.updated_at).fold(0.0, f64::max);
    catalogs.retain(|_, entry| newest - entry.updated_at <= MAX_LAG_MS);

    let connected = |id: &str| providers.get(id).is_some_and(|meta| !meta.disconnected);
    let mut models = Vec::new();
    for (id, entry) in &catalogs {
        // Aside fetches these three for another connection as well.
        let shared_with = match id.as_str() {
            "openai" => catalogs.contains_key(OPENAI_CODEX),
            "xai" => connected("xai-grok-oauth"),
            "kimi-coding" => connected("kimi-code"),
            _ => false,
        };
        // One catalog serves a Claude subscription and an Anthropic key. Aside records the access of each.
        let connections: &[&str] = match id.as_str() {
            ANTHROPIC => &[CLAUDE_CODE, ANTHROPIC],
            other => &[other],
        };
        for &provider in connections {
            let known = providers.get(provider);
            let recorded = known.and_then(|meta| meta.access.as_ref());
            if shared_with
                || known.is_some_and(|meta| meta.disconnected)
                || id == ANTHROPIC && recorded.is_none()
            {
                continue;
            }
            let codex = (provider == OPENAI_CODEX)
                .then(|| read_metadata::<CodexFile>(home, &below("openai-codex-models.json")))
                .flatten()
                .map(|file| file.catalog)
                .filter(|access| access.ids.is_some());
            let access = codex.as_ref().or(recorded);
            let label = known.and_then(|meta| meta.name.as_deref());
            let usable = entry.catalog.visible.iter().filter(|model| {
                let has = access.is_some_and(|access| access.has(model));
                match provider {
                    CLAUDE_CODE => has || !model.starts_with("claude-mythos-"),
                    ANTHROPIC => has,
                    OPENAI_CODEX => has || access.is_none_or(|access| access.ids.is_none()),
                    _ => true,
                }
            });
            models.extend(usable.filter_map(|model| {
                let models = &entry.catalog.models;
                let listed = models.iter().find(|m| m.id.as_deref() == Some(model));
                let mut meta = listed.cloned().unwrap_or_default();
                meta.id = Some(model.clone());
                if meta.reasoning == Some(true) {
                    meta.thinking_level_map = Some(catalog_levels(meta.thinking_level_map));
                }
                if let Some(codex) = &codex {
                    if let Some(fast) = &codex.fast {
                        meta.supports_fast_mode = Some(fast.contains(model));
                    }
                    meta.supports_ultrafast_mode = Some(codex.ultrafast.contains(model));
                }
                model_entry(provider, label, meta, true)
            }));
        }
    }
    models
}

/// In a catalog a level is there unless the map says null, and the two above high only when it names them.
fn catalog_levels(map: Option<ThinkingMap>) -> ThinkingMap {
    let map = map.unwrap_or_default();
    let offered = ALL_EFFORT_LEVELS.into_iter().filter(|level| match *level {
        EFFORT_ULTRABROWSE => false,
        "xhigh" | "max" => map.enabled.contains(level),
        _ => !map.absent.contains(level),
    });
    ThinkingMap {
        non_empty: true,
        enabled: offered.collect(),
        absent: Vec::new(),
    }
}

#[cfg(test)]
#[path = "connected_tests.rs"]
mod tests;
