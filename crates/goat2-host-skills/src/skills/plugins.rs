//! The skill folders of plugins that harnesses have installed and switched on.
//!
//! Only declarative files are read (JSON, TOML): no plugin code or hook runs, nothing outside a
//! plugin's own real folder is listed, and a missing or malformed file means no plugin.

use std::cmp::Ordering;
use std::fs;
use std::path::{Path, PathBuf};

use goat2_contracts::SkillSource;
use serde_json::Value;

use super::harness::{Places, source_of};
use super::safe_fs::real_within;
use super::{DiscoveredSkillRoot, read_entries_lenient};

mod claude;
mod codex;
mod folders;
pub(super) mod manifest;
#[cfg(test)]
mod tests;
mod worktree;

/// Whose plugin it is.
#[derive(Clone, Copy)]
struct Owner {
    source: SkillSource,
    harness_id: &'static str,
}

impl Owner {
    fn home(harness_id: &'static str) -> Self {
        Self {
            source: source_of(harness_id),
            harness_id,
        }
    }

    fn workspace(harness_id: &'static str) -> Self {
        Self {
            source: SkillSource::Workspace,
            harness_id,
        }
    }
}

/// The skill folders of the plugins one harness has for the person. cwd picks Claude Code's installs
/// for one project, levels are the workspace folders that may hold a marketplace of their own.
pub(super) fn plugin_roots(
    harness_id: &str,
    places: &Places,
    cwd: Option<&Path>,
    levels: &[PathBuf],
) -> Vec<DiscoveredSkillRoot> {
    match harness_id {
        "antigravity" => {
            let base = places.gemini().join("config").join("plugins");
            folders::antigravity(&base, Owner::home("antigravity"))
        }
        "codex" => codex::roots(places, levels),
        "claude" => claude::roots(places, cwd),
        "grok" => {
            let grok = places.grok();
            let bases = [grok.join("plugins"), grok.join("installed-plugins")];
            let on = folders::GrokSwitches::read(places);
            folders::grok(&bases, &on, Owner::home("grok"))
        }
        "copilot" => folders::copilot(places),
        "kimi" => folders::kimi(places),
        _ => Vec::new(),
    }
}

/// The skill folders of the plugins a workspace carries itself. The caller leaves out untrusted
/// workspaces.
pub(super) fn workspace_plugin_roots(
    levels: &[PathBuf],
    home: Option<&Path>,
) -> Vec<DiscoveredSkillRoot> {
    let mut roots = Vec::new();
    for level in levels {
        let inside = |folder: &str| {
            let base = level.join(folder);
            real_within(&base, level).map(|_| base)
        };
        if let Some(base) = inside(".agents/plugins") {
            roots.extend(folders::antigravity(&base, Owner::workspace("antigravity")));
        }
        if let (Some(base), Some(home)) = (inside(".grok/plugins"), home) {
            let on = folders::GrokSwitches::read(&Places::of(home));
            roots.extend(folders::grok(&[base], &on, Owner::workspace("grok")));
        }
    }
    roots
}

/// The skill folders of the plugin at dir, each confined to the plugin's real folder. None when the
/// plugin switches itself off, has a manifest that cannot be read, or lies in an untrusted workspace.
fn roots_of(dir: &Path, name: Option<&str>, owner: Owner) -> Vec<DiscoveredSkillRoot> {
    let untrusted = |p: &Path| goat2_host_kit::workspace_policy::for_path(p).untrusted_project;
    let Ok(real) = fs::canonicalize(dir) else {
        return Vec::new();
    };
    if !real.is_dir() || untrusted(dir) || untrusted(&real) {
        return Vec::new();
    }
    let Ok(manifest) = manifest::read(dir) else {
        return Vec::new();
    };
    let manifest = manifest.as_ref();
    let disabled = manifest.and_then(|m| m.get("disabled"));
    if disabled.is_some_and(|off| *off != Value::Bool(false)) {
        return Vec::new();
    }
    let name = name
        .filter(|name| is_valid_plugin_component(name))
        .map(str::to_owned);
    let Some(name) = name.or_else(|| manifest::plugin_name(dir, manifest)) else {
        return Vec::new();
    };
    let folders = manifest::skill_folders(dir, manifest).into_iter();
    folders
        .filter_map(|folder| {
            // The usual folder counts while it is empty too, one the manifest names does not.
            let usual = || {
                let usual = folder == dir.join("skills");
                usual.then(|| DiscoveredSkillRoot::new(folder.clone(), owner.source))
            };
            let mut root = DiscoveredSkillRoot::at(folder.clone(), owner.source).or_else(usual)?;
            root.harness_id = Some(owner.harness_id);
            root.plugin_name = Some(name.clone());
            root.confinement_root = Some(real.clone());
            Some(root)
        })
        .collect()
}

/// The newest version a harness keeps of a plugin, <cache>/<marketplace>/<plugin>/<version>.
fn cached_plugin(cache: &Path, marketplace: &str, plugin: &str) -> Option<PathBuf> {
    let versions = cache.join(marketplace).join(plugin);
    real_within(&versions, cache)?;
    let mut names = read_entries_lenient(&versions);
    names.retain(|name| {
        let dir = versions.join(name);
        dir.is_dir() && real_within(&dir, cache).is_some()
    });
    names.sort_by(|a, b| compare_versions(b, a));
    Some(versions.join(names.first()?))
}

/// Strictly validates a plugin or marketplace identifier component (`[A-Za-z0-9._-]`, rejecting
/// empty strings, `.`, `..`, embedded `..`, path separators, NUL, or control characters).
pub fn is_valid_plugin_component(component: &str) -> bool {
    !component.is_empty()
        && component != "."
        && component != ".."
        && !component.contains("..")
        && component
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Splits a `"<plugin>@<marketplace>"` key and validates both components strictly.
fn parse_plugin_key(key: &str) -> Option<(&str, &str)> {
    let (plugin, marketplace) = key.split_once('@')?;
    if is_valid_plugin_component(plugin) && is_valid_plugin_component(marketplace) {
        Some((plugin, marketplace))
    } else {
        None
    }
}

/// Deterministic natural version comparator (ascending; callers reverse for latest-first).
///
/// Splits versions on `.`, `+`, and `-`, comparing numeric segments numerically and string
/// segments lexicographically. Treats missing trailing segments (`End`) as strictly between
/// string pre-release segments and numeric segments (`Str(_) < End < Num(_)`), yielding a
/// mathematically transitive total order with raw-string tie-breaking.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    #[derive(Eq, PartialEq)]
    enum Seg<'a> {
        Str(&'a str),
        End,
        Num(u128),
    }

    impl Ord for Seg<'_> {
        fn cmp(&self, other: &Self) -> Ordering {
            match (self, other) {
                (Self::Str(x), Self::Str(y)) => x.cmp(y),
                (Self::Num(x), Self::Num(y)) => x.cmp(y),
                (Self::End, Self::End) => Ordering::Equal,
                (Self::Str(_), Self::End | Self::Num(_)) => Ordering::Less,
                (Self::End, Self::Str(_)) => Ordering::Greater,
                (Self::End, Self::Num(_)) => Ordering::Less,
                (Self::Num(_), Self::Str(_) | Self::End) => Ordering::Greater,
            }
        }
    }

    impl PartialOrd for Seg<'_> {
        fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
            Some(self.cmp(other))
        }
    }

    fn parse_seg(part: &str) -> Seg<'_> {
        if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) {
            part.parse::<u128>().map_or(Seg::Str(part), Seg::Num)
        } else {
            Seg::Str(part)
        }
    }

    let a_parts: Vec<Seg<'_>> = a.split(['.', '+', '-']).map(parse_seg).collect();
    let b_parts: Vec<Seg<'_>> = b.split(['.', '+', '-']).map(parse_seg).collect();
    let max_len = a_parts.len().max(b_parts.len());

    for i in 0..max_len {
        let sa = a_parts.get(i).unwrap_or(&Seg::End);
        let sb = b_parts.get(i).unwrap_or(&Seg::End);
        let ord = sa.cmp(sb);
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.cmp(b)
}
