//! The skill folders of a workspace: its own, and those of its parents up to the repository.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use goat2_contracts::SkillSource;
use serde_json::Value;

use super::harness::{ActiveHarness, source_of};
use super::plugins::manifest::parse_json;
use super::roots::DiscoveredSkillRoot;
use super::safe_fs::{
    Unusable, plain_relative, read_confined_config, read_user_config, real_within,
};
use super::scan::SkillLayout;
use super::{MAX_SCAN, default_home_dir};

/// Parents looked at above a workspace.
const MAX_PARENTS: usize = 8;

/// A folder below a workspace, the harness it belongs to and how that harness reads it.
type Folder = (&'static str, Option<&'static str>, SkillLayout);

const FLAT: SkillLayout = SkillLayout::FLAT;
const NESTED: SkillLayout = SkillLayout::NESTED;
const FILES: SkillLayout = SkillLayout::FILES;

/// In search order. The first [COMMON] are looked for in every workspace, whoever reads them.
const FOLDERS: &[Folder] = &[
    (".agents/skills", None, NESTED),
    (".claude/skills", Some("claude"), FLAT),
    (".codex/skills", Some("codex"), NESTED),
    (".gemini/skills", Some("antigravity"), FLAT),
    ("skills", None, FLAT),
    (".agent/skills", Some("antigravity"), FLAT),
    ("_agents/skills", Some("antigravity"), FLAT),
    ("_agent/skills", Some("antigravity"), FLAT),
    (".grok/skills", Some("grok"), FLAT),
    (".opencode/skill", Some("opencode"), NESTED),
    (".opencode/skills", Some("opencode"), NESTED),
    (".pi/skills", Some("pi"), FILES),
    (".omo/skills", Some("omo"), FILES),
    (".fx/skills", Some("fx"), FLAT),
    (".devin/skills", Some("devin"), FLAT),
    (".cognition/skills", Some("devin"), FLAT),
    (".github/skills", Some("copilot"), FLAT),
    (".omp/skills", Some("omp"), FLAT),
    (".kimi-code/skills", Some("kimi"), FLAT),
    (".cursor/skills", Some("cursor"), FLAT),
];
const COMMON: usize = 5;

/// The home folder that is asked about and the one of this process, as named and as they really are.
pub(super) fn homes(home: Option<&Path>) -> Vec<PathBuf> {
    [home.map(Path::to_path_buf), default_home_dir()]
        .into_iter()
        .flatten()
        .flat_map(|home| [fs::canonicalize(&home).ok(), Some(home)])
        .flatten()
        .map(|home| goat2_engine_api::verbatim::plain_path(&home).into_owned())
        .collect()
}

/// The workspace, then its parents up to the folder with .git, at most [MAX_PARENTS] above. Only the
/// workspace when no repository is found on the way, and nothing at or above the home folder. The
/// caller has checked the workspace itself (effective_workspace_cwd).
pub(crate) fn levels(cwd: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let mut found = levels_of_any_trust(cwd, home);
    if found.len() > 1 {
        found.retain(|dir| !goat2_host_kit::workspace_policy::for_path(dir).untrusted_project);
    }
    found
}

/// [levels] with the folders the person does not trust, whose files may not be read.
pub(crate) fn levels_of_any_trust(cwd: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let is_repository = |dir: &Path| dir.join(".git").symlink_metadata().is_ok();
    let only = vec![cwd.to_path_buf()];
    let Ok(real) = fs::canonicalize(cwd) else {
        return only;
    };
    if is_repository(cwd) {
        return only;
    }
    let real = goat2_engine_api::verbatim::plain_path(&real).into_owned();
    let homes = homes(home);
    let mut found = only.clone();
    for parent in real.ancestors().skip(1).take(MAX_PARENTS) {
        if homes.iter().any(|home| home.starts_with(parent)) {
            return only;
        }
        found.push(parent.to_path_buf());
        if is_repository(parent) {
            return found;
        }
    }
    only
}

/// The skill folders a harness looks for in a workspace, its own and the shared one.
pub(crate) fn folders_of(harness_id: Option<&str>) -> impl Iterator<Item = &'static str> {
    let read = move |(folder, of, _): &&Folder| {
        *folder == ".agents/skills" || of.is_some() && *of == harness_id
    };
    FOLDERS.iter().filter(read).map(|(folder, ..)| *folder)
}

/// The skill folders of the levels, nearest first. One that is missing is listed only when it is
/// worth watching for: in the workspace itself, a common one or the active harness' own.
pub(super) fn roots(levels: &[PathBuf], active: Option<ActiveHarness>) -> Vec<DiscoveredSkillRoot> {
    let active = active.and_then(|a| a.harness_id);
    let mut roots = Vec::new();
    for (above, level) in levels.iter().enumerate() {
        let boundary = fs::canonicalize(level).unwrap_or_else(|_| level.clone());
        for (at, (folder, harness_id, layout)) in FOLDERS.iter().enumerate() {
            let own = harness_id.is_some() && *harness_id == active;
            let mut root = DiscoveredSkillRoot::new(level.join(folder), SkillSource::Workspace);
            root.harness_id = *harness_id;
            root.layout = *layout;
            root.confinement_root = Some(boundary.clone());
            root.watch_missing = above == 0 && (at < COMMON || own);
            roots.push(root);
        }
        let file = level.join(".agents/skills.json");
        let listed = read_confined_config(&file, level, parse_json);
        for mut root in registered(listed, |raw| Some(level.join(plain_relative(raw)?))) {
            if real_within(&root.path, level).is_none() {
                continue;
            }
            root.source = SkillSource::Workspace;
            root.confinement_root = Some(boundary.clone());
            roots.push(root);
        }
    }
    roots
}

/// The folders the person registered for Antigravity in <gemini>/config/skills.json.
pub(super) fn registered_by_person(gemini: &Path, home: &Path) -> Vec<DiscoveredSkillRoot> {
    let config = gemini.join("config");
    let listed = read_user_config(&config.join("skills.json"), parse_json);
    registered(listed, |raw| {
        if let Some(rest) = raw.strip_prefix("~/") {
            return Some(home.join(plain_relative(rest)?));
        }
        let path = PathBuf::from(raw);
        if path.is_absolute() {
            let climbs = path
                .components()
                .any(|c| c == std::path::Component::ParentDir);
            return (!climbs && !raw.chars().any(char::is_control)).then_some(path);
        }
        Some(config.join(plain_relative(raw)?))
    })
}

/// The entries of an Antigravity skills.json: a folder of skills or one skill, with the names to keep
/// or leave out.
fn registered(
    listed: Result<Option<Value>, Unusable>,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> Vec<DiscoveredSkillRoot> {
    let file = listed.ok().flatten().unwrap_or_default();
    let entries = file.get("entries").and_then(Value::as_array);
    let entries = entries.into_iter().flatten().take(MAX_SCAN);
    entries
        .filter_map(|entry| {
            let raw = entry.as_str().or_else(|| entry.get("path")?.as_str())?;
            let mut root = DiscoveredSkillRoot::at(resolve(raw)?, source_of("antigravity"))?;
            root.harness_id = Some("antigravity");
            let names = |key: &str| -> Option<BTreeSet<String>> {
                let list = entry.get(key)?.as_array()?.iter();
                let names = list.filter_map(Value::as_str);
                Some(
                    names
                        .map(|n| n.trim_start_matches("./").to_lowercase())
                        .collect(),
                )
            };
            root.rules.only = names("include_only");
            root.rules.except = names("exclude").unwrap_or_default();
            Some(root)
        })
        .collect()
}
