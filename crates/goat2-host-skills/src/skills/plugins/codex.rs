//! The plugins that are on in Codex's config.toml.

use std::path::{Path, PathBuf};

use super::super::harness::Places;
use super::super::safe_fs::{read_user_config, real_within};
use super::super::{DiscoveredSkillRoot, MAX_SCAN};
use super::{Owner, cached_plugin, manifest, parse_plugin_key, roots_of};

pub(super) fn roots(places: &Places, levels: &[PathBuf]) -> Vec<DiscoveredSkillRoot> {
    let codex = places.codex();
    let config = read_user_config(&codex.join("config.toml"), |raw| {
        toml::from_str::<toml::Value>(raw).ok()
    });
    let Ok(Some(config)) = config else {
        return Vec::new();
    };
    let Some(plugins) = config.get("plugins").and_then(toml::Value::as_table) else {
        return Vec::new();
    };
    let mut enabled: Vec<(&str, &str)> = plugins
        .iter()
        .filter(|(_, plugin)| plugin.get("enabled").and_then(toml::Value::as_bool) == Some(true))
        .filter_map(|(key, _)| parse_plugin_key(key))
        .take(MAX_SCAN)
        .collect();
    enabled.sort_unstable();

    let cache = codex.join("plugins").join("cache");
    let owner = Owner::home("codex");
    let mut roots = Vec::new();
    for (plugin, marketplace) in enabled {
        let configured = || configured_marketplace(&config, &places.home, marketplace);
        let candidates: [&dyn Fn() -> Vec<PathBuf>; 3] = [
            &|| {
                cached_plugin(&cache, marketplace, plugin)
                    .into_iter()
                    .collect()
            },
            &|| {
                let base = configured();
                base.map(|base| in_marketplace(&base, marketplace, plugin))
                    .unwrap_or_default()
            },
            // The marketplaces Codex finds by itself: the person's, then the repository's.
            &|| {
                let bases = std::iter::once(&places.home).chain(levels);
                bases
                    .filter_map(|b| manifest::marketplace_plugin(b, Some(marketplace), plugin))
                    .collect()
            },
        ];
        let found = candidates.iter().find_map(|candidate| {
            let found = candidate().into_iter();
            let mut found = found.map(|dir| roots_of(&dir, Some(plugin), owner));
            found.find(|roots| !roots.is_empty())
        });
        roots.extend(found.unwrap_or_default());
    }
    roots
}

/// The folder of a marketplace that config.toml adds by path.
fn configured_marketplace(config: &toml::Value, home: &Path, name: &str) -> Option<PathBuf> {
    let source = config.get("marketplaces")?.get(name)?.get("source")?;
    let source = Path::new(source.as_str()?.trim());
    let source = match source.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => source.to_path_buf(),
    };
    (source.is_absolute() && source.is_dir()).then_some(source)
}

/// Where a plugin may be in a marketplace folder: where its list says, else by its name.
fn in_marketplace(base: &Path, marketplace: &str, plugin: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = manifest::marketplace_plugin(base, None, plugin)
        .into_iter()
        .collect();
    dirs.push(base.join(plugin));
    dirs.push(base.join("plugins").join(plugin));
    if plugin == marketplace {
        dirs.push(base.to_path_buf());
    }
    dirs.retain(|dir| real_within(dir, base).is_some());
    dirs
}
