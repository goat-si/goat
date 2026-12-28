//! Harnesses that keep each plugin in a folder of its own: Antigravity, Grok, Copilot and Kimi.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::super::harness::Places;
use super::super::safe_fs::{
    Unusable, is_plain_component, plain_relative, read_user_config, real_within,
};
use super::super::{DiscoveredSkillRoot, MAX_SCAN, read_entries_lenient};
use super::manifest::{self, parse_json, plugin_name};
use super::{Owner, roots_of};

/// The plugins in a folder, by folder name. With grouped, folders in it that are no plugin (a
/// marketplace's) are looked into once more.
fn plugins_in(base: &Path, grouped: bool) -> Vec<PathBuf> {
    let children = |dir: &Path| {
        let mut names = read_entries_lenient(dir);
        names.retain(|name| is_plain_component(name));
        names.sort();
        let paths = names.into_iter().map(|name| dir.join(name));
        paths
            .filter(|p| p.is_dir() && real_within(p, base).is_some())
            .collect::<Vec<_>>()
    };
    let is_plugin = |dir: &PathBuf| manifest::read(dir) != Ok(None) || dir.join("skills").is_dir();
    let mut found = Vec::new();
    for dir in children(base) {
        if is_plugin(&dir) {
            found.push(dir);
        } else if grouped {
            found.extend(children(&dir).into_iter().filter(is_plugin));
        }
        if found.len() >= MAX_SCAN {
            break;
        }
    }
    found
}

pub(super) fn antigravity(base: &Path, owner: Owner) -> Vec<DiscoveredSkillRoot> {
    let plugins = plugins_in(base, false).into_iter();
    // Other harnesses put things in .agents/plugins too. Antigravity's have plugin.json at the top.
    let own = plugins.filter(|dir| dir.join("plugin.json").is_file());
    own.flat_map(|dir| roots_of(&dir, None, owner)).collect()
}

/// Which of Grok's plugins are on, by [plugins] in its config.toml: a plugin named in disabled is
/// off whatever else names it, and with an enabled list only its plugins are on.
pub(super) struct GrokSwitches {
    enabled: Option<Vec<String>>,
    disabled: Vec<String>,
}

impl GrokSwitches {
    pub(super) fn read(places: &Places) -> Self {
        Self::parse(places).unwrap_or(Self {
            enabled: Some(Vec::new()),
            disabled: Vec::new(),
        })
    }

    fn parse(places: &Places) -> Result<Self, Unusable> {
        let config = read_user_config(&places.grok().join("config.toml"), |raw| {
            toml::from_str::<toml::Value>(raw).ok()
        })?;
        let plugins = config.as_ref().and_then(|c| c.get("plugins"));
        let list = |key: &str| {
            let Some(list) = plugins.and_then(|p| p.get(key)) else {
                return Ok(None);
            };
            let names = list.as_array().ok_or(Unusable)?.iter();
            let names = names.map(|name| name.as_str().map(str::to_owned));
            names.collect::<Option<Vec<_>>>().map(Some).ok_or(Unusable)
        };
        Ok(Self {
            enabled: list("enabled")?,
            disabled: list("disabled")?.unwrap_or_default(),
        })
    }

    fn is_on(&self, dir: &Path) -> bool {
        let folder = dir.file_name().and_then(|n| n.to_str()).map(str::to_owned);
        let names: Vec<String> = [
            plugin_name(dir, manifest::read(dir).ok().flatten().as_ref()),
            folder,
        ]
        .into_iter()
        .flatten()
        .collect();
        // A name in the lists may carry its marketplace: tools@market.
        let named = |list: &Vec<String>| {
            list.iter().any(|entry| {
                names
                    .iter()
                    .any(|n| entry.split('@').next() == Some(n.as_str()))
            })
        };
        !named(&self.disabled) && self.enabled.as_ref().is_none_or(named)
    }
}

pub(super) fn grok(bases: &[PathBuf], on: &GrokSwitches, owner: Owner) -> Vec<DiscoveredSkillRoot> {
    let plugins = bases.iter().flat_map(|base| plugins_in(base, true));
    plugins
        .filter(|dir| on.is_on(dir))
        .flat_map(|dir| roots_of(&dir, None, owner))
        .collect()
}

/// Copilot's plugins. The switches come from settings.json; its config.json also holds sign-in data
/// and is not opened.
pub(super) fn copilot(places: &Places) -> Vec<DiscoveredSkillRoot> {
    let copilot = places.copilot();
    let Ok(settings) = read_user_config(&copilot.join("settings.json"), parse_json) else {
        return Vec::new();
    };
    let settings = settings.unwrap_or_default();
    let switches: BTreeMap<&str, &Value> = match settings.get("enabledPlugins") {
        None => BTreeMap::new(),
        Some(Value::Object(switches)) => switches
            .iter()
            .filter_map(|(key, on)| Some((key.split('@').next()?, on)))
            .collect(),
        Some(_) => return Vec::new(),
    };
    let is_on = |name: &str| {
        switches
            .get(name)
            .is_none_or(|on| **on == Value::Bool(true))
    };
    let mut roots = Vec::new();
    for dir in plugins_in(&copilot.join("installed-plugins"), true) {
        let name = plugin_name(&dir, manifest::read(&dir).ok().flatten().as_ref());
        if name.is_some_and(|name| is_on(&name)) {
            roots.extend(roots_of(&dir, None, Owner::home("copilot")));
        }
    }
    roots
}

/// Kimi's plugins, from plugins/installed.json: a list, or an object by name, under plugins or at
/// the top.
pub(super) fn kimi(places: &Places) -> Vec<DiscoveredSkillRoot> {
    let base = places.kimi().join("plugins");
    let file = read_user_config(&base.join("installed.json"), parse_json);
    let file = file.ok().flatten().unwrap_or_default();
    let listed = file.get("plugins").unwrap_or(&file);
    let entries: Vec<(Option<&str>, &Value)> = match listed {
        Value::Array(list) => list.iter().map(|entry| (None, entry)).collect(),
        Value::Object(map) => map
            .iter()
            .map(|(name, e)| (Some(name.as_str()), e))
            .collect(),
        _ => Vec::new(),
    };
    let mut roots = Vec::new();
    for (key, entry) in entries.into_iter().take(MAX_SCAN) {
        if (entry.get("enabled")).is_some_and(|on| *on != Value::Bool(true)) {
            continue;
        }
        let text = |names: &[&str]| names.iter().find_map(|name| entry.get(name)?.as_str());
        let Some(raw) = text(&["root", "path", "installPath"]) else {
            continue;
        };
        let dir = match PathBuf::from(raw) {
            path if path.is_absolute() => path,
            _ => match plain_relative(raw).map(|below| base.join(below)) {
                Some(dir) if real_within(&dir, &base).is_some() => dir,
                _ => continue,
            },
        };
        let name = text(&["name", "id"]).or(key);
        roots.extend(roots_of(&dir, name, Owner::home("kimi")));
    }
    roots
}
