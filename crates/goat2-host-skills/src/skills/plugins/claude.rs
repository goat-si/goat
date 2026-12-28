//! The plugins Claude Code has installed and switched on.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::super::harness::Places;
use super::super::safe_fs::{Unusable, plain_relative, read_user_config, real_within};
use super::super::{DiscoveredSkillRoot, MAX_SCAN};
use super::manifest::{self, parse_json};
use super::{Owner, cached_plugin, compare_versions, parse_plugin_key, roots_of, worktree};

struct Install {
    path: PathBuf,
    scope: Option<String>,
    project: Option<PathBuf>,
    version: Option<String>,
}

impl Install {
    fn of(value: &Value) -> Option<Self> {
        let text = |key: &str| {
            let text = value.get(key)?.as_str()?.trim();
            (!text.is_empty()).then(|| text.to_owned())
        };
        Some(Self {
            path: text("installPath")?.into(),
            scope: text("scope"),
            project: text("projectPath").map(PathBuf::from),
            version: text("version"),
        })
    }

    fn for_every_project(&self) -> bool {
        matches!(self.scope.as_deref(), None | Some("user" | "managed"))
    }
}

/// The enabledPlugins switches of settings.json, None when it has none.
fn switches(claude: &Path) -> Result<Option<BTreeMap<String, bool>>, Unusable> {
    let settings = read_user_config(&claude.join("settings.json"), parse_json)?;
    match settings.as_ref().and_then(|s| s.get("enabledPlugins")) {
        None => Ok(None),
        Some(Value::Object(switches)) => {
            let known = switches
                .iter()
                .filter_map(|(key, on)| Some((key.clone(), on.as_bool()?)));
            Ok(Some(known.collect()))
        }
        Some(_) => Err(Unusable),
    }
}

/// installed_plugins.json: version 2 has a list of installs for each plugin under plugins, version 1
/// one install for each plugin, at the top or under plugins.
fn installed(claude: &Path) -> BTreeMap<String, Vec<Install>> {
    let file = claude.join("plugins").join("installed_plugins.json");
    let file = read_user_config(&file, parse_json).ok().flatten();
    let Some(file) = file.as_ref().and_then(Value::as_object) else {
        return BTreeMap::new();
    };
    let plugins = file
        .get("plugins")
        .and_then(Value::as_object)
        .unwrap_or(file);
    let entries = plugins.iter().map(|(key, value)| {
        let installs: Vec<Install> = match value {
            Value::Array(many) => many.iter().take(MAX_SCAN).filter_map(Install::of).collect(),
            one => Install::of(one).into_iter().collect(),
        };
        (key.clone(), installs)
    });
    entries
        .filter(|(_, installs)| !installs.is_empty())
        .take(MAX_SCAN)
        .collect()
}

/// The folder of an installed plugin. A relative one is the project's, and stays inside it. In an
/// untrusted project it is looked for in GOAT's own config folder instead.
fn install_dir(install: &Install, cwd: Option<&Path>) -> Option<PathBuf> {
    if install.path.is_absolute() {
        return Some(install.path.clone());
    }
    let below = plain_relative(&install.path.to_string_lossy())?;
    let policy = cwd
        .map(goat2_host_kit::workspace_policy::for_path)
        .unwrap_or_default();
    if policy.untrusted_project {
        let config = policy.config_dir?;
        return real_within(&config.join(below), &config);
    }
    let dir = cwd?.join(below);
    real_within(&dir, cwd?).is_some().then_some(dir)
}

pub(super) fn roots(places: &Places, cwd: Option<&Path>) -> Vec<DiscoveredSkillRoot> {
    let claude = places.claude();
    let untrusted = |p: &Path| goat2_host_kit::workspace_policy::for_path(p).untrusted_project;
    let project = cwd.filter(|cwd| !untrusted(cwd)).map(worktree::project_of);
    let Ok(switches) = switches(&claude) else {
        return Vec::new();
    };
    let is_on = |key: &str| switches.as_ref().is_none_or(|s| s.get(key) == Some(&true));
    let owner = Owner::home("claude");
    let mut installed = installed(&claude);
    let mut roots = Vec::new();

    for (key, installs) in &mut installed {
        let Some((plugin, _)) = parse_plugin_key(key).filter(|_| is_on(key)) else {
            continue;
        };
        // Newest first; the first that applies and is there wins.
        installs.sort_by(|a, b| match (&a.version, &b.version) {
            (Some(a), Some(b)) => compare_versions(b, a),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        });
        let found = installs.iter().find_map(|install| {
            let here = || {
                let theirs = install.project.as_deref()?;
                (!untrusted(theirs) && project.as_ref()? == &worktree::project_of(theirs))
                    .then_some(())
            };
            if !install.for_every_project() {
                here()?;
            }
            let found = roots_of(&install_dir(install, cwd)?, Some(plugin), owner);
            (!found.is_empty()).then_some(found)
        });
        roots.extend(found.unwrap_or_default());
    }

    // Switched on without an install record: from the cache, else from the marketplace's own folder.
    let on = switches.iter().flatten().filter(|(_, on)| **on);
    let known = marketplaces(&claude);
    for (key, _) in on.filter(|(key, _)| !installed.contains_key(*key)) {
        let Some((plugin, marketplace)) = parse_plugin_key(key) else {
            continue;
        };
        let cached = cached_plugin(&claude.join("plugins").join("cache"), marketplace, plugin);
        let mut found = cached.map(|dir| roots_of(&dir, Some(plugin), owner));
        if found.as_ref().is_none_or(Vec::is_empty) {
            found = known
                .get(marketplace)
                .and_then(|base| manifest::marketplace_plugin(base, None, plugin))
                .map(|dir| roots_of(&dir, Some(plugin), owner));
        }
        roots.extend(found.unwrap_or_default());
    }
    roots
}

/// The marketplaces Claude Code knows, by name, with the folder each is kept in.
fn marketplaces(claude: &Path) -> BTreeMap<String, PathBuf> {
    let file = claude.join("plugins").join("known_marketplaces.json");
    let file = read_user_config(&file, parse_json).ok().flatten();
    let known = file.as_ref().and_then(Value::as_object);
    known
        .into_iter()
        .flatten()
        .take(MAX_SCAN)
        .filter_map(|(name, market)| {
            let dir = PathBuf::from(market.get("installLocation")?.as_str()?.trim());
            let usable = dir.is_absolute() && fs::metadata(&dir).is_ok_and(|m| m.is_dir());
            usable.then(|| (name.clone(), dir))
        })
        .collect()
}
