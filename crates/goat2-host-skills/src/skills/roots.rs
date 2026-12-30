//! Discover skill roots in the driver's search order.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use goat2_contracts::{BuiltInSkillName, SkillSource};

use super::harness::{ActiveHarness, HARNESS_ORDER, Places, home_roots};
use super::plugins;
use super::safe_fs::real_within;
use super::scan::{SkillLayout, SkillRules};
use super::{read_entries_lenient, workspace};

#[path = "roots_cache.rs"]
mod roots_cache;

/// Named (on-demand) built-in skills surfaced in unified listings when `include_built_in` is true.
pub(super) const NAMED_BUILT_IN_SKILL_META: &[(BuiltInSkillName, &str, &str)] = &[
    (
        BuiltInSkillName::GoatDiscipline,
        "Development discipline",
        "Built in. On a turn whose message names $goat-discipline, agents get GOAT's longer guidance for code changes. Off keeps it out of the $ menu and out of turns.",
    ),
    (
        BuiltInSkillName::GoatDocs,
        "GOAT Docs",
        "Built in. On a turn whose message names $goat-docs, agents answer questions about GOAT from its user guides and cite them. Off keeps it out of the $ menu and out of turns.",
    ),
    (
        BuiltInSkillName::PhoneUse,
        "Phone Use",
        "Built in. On a turn whose message names $phone-use, agents get GOAT's screen.phone() mobile automation, safety, and recovery guidance. Off keeps it out of the $ menu and out of turns.",
    ),
];

#[derive(Debug, Clone, Copy, Default)]
pub struct SkillListOptions<'a> {
    pub disabled_global_skills: &'a [String],
    pub disabled_built_in_skills: &'a [String],
    pub cwd: Option<&'a Path>,
    pub home_dir: Option<&'a Path>,
    pub include_built_in: bool,
}

/// Workspace and plugin roots carry a canonical confinement boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSkillRoot {
    pub path: PathBuf,
    pub source: SkillSource,
    /// The harness the folder belongs to. None for GOAT's own and the shared ones.
    pub harness_id: Option<&'static str>,
    pub plugin_name: Option<String>,
    pub confinement_root: Option<PathBuf>,
    pub layout: SkillLayout,
    pub rules: SkillRules,
    /// Listed, and watched for, although it is not there yet.
    pub(super) watch_missing: bool,
}

impl DiscoveredSkillRoot {
    pub fn new(path: PathBuf, source: SkillSource) -> Self {
        Self {
            path,
            source,
            harness_id: None,
            plugin_name: None,
            confinement_root: None,
            layout: SkillLayout::FLAT,
            rules: SkillRules::default(),
            watch_missing: false,
        }
    }

    /// Reject empty manifest roots because sessions may read the entire folder.
    pub(super) fn at(path: PathBuf, source: SkillSource) -> Option<Self> {
        let is_skill = |dir: &Path| dir.join("SKILL.md").symlink_metadata().is_ok();
        let mut root = Self::new(path, source);
        if is_skill(&root.path) {
            root.layout = SkillLayout::SINGLE;
            return Some(root);
        }
        let mut entries = read_entries_lenient(&root.path).into_iter();
        let holds_skills = entries.any(|name| is_skill(&root.path.join(name)));
        holds_skills.then_some(root)
    }
}

/// Exclude empty paths and home itself so personal skills never gain workspace precedence.
pub fn effective_workspace_cwd<'a>(
    cwd: Option<&'a Path>,
    home_dir: Option<&Path>,
) -> Option<&'a Path> {
    let cwd = cwd.filter(|c| !c.as_os_str().is_empty())?;
    if goat2_host_kit::workspace_policy::for_path(cwd).untrusted_project {
        return None;
    }
    if let Some(home) = home_dir.filter(|h| !h.as_os_str().is_empty()) {
        if cwd == home {
            return None;
        }
        if let (Ok(c_real), Ok(h_real)) = (fs::canonicalize(cwd), fs::canonicalize(home))
            && c_real == h_real
        {
            return None;
        }
    }
    Some(cwd)
}

/// Search workspace, GOAT, active harness, shared agents, then remaining harnesses.
/// Each harness includes its plugins immediately after its home roots.
/// Without an active harness, Antigravity, Codex and Claude precede shared agents.
/// Unless `existing_only`, include missing roots worth watching.
pub fn discover_skill_roots_for_driver(
    data_dir: &Path,
    cwd: Option<&Path>,
    home_dir: Option<&Path>,
    active_source: Option<ActiveHarness>,
    existing_only: bool,
) -> Vec<DiscoveredSkillRoot> {
    discover_skill_roots_for_driver_with_host_root(
        &data_dir.join("skills"),
        cwd,
        home_dir,
        active_source,
        existing_only,
    )
}

/// Use default search order without an active harness.
pub fn discover_skill_roots_tagged(
    data_dir: &Path,
    cwd: Option<&Path>,
    home_dir: Option<&Path>,
    existing_only: bool,
) -> Vec<DiscoveredSkillRoot> {
    discover_skill_roots_for_driver_with_host_root(
        &data_dir.join("skills"),
        cwd,
        home_dir,
        None,
        existing_only,
    )
}

pub(super) fn discover_skill_roots_for_driver_with_host_root(
    host_skills_dir: &Path,
    cwd: Option<&Path>,
    home_dir: Option<&Path>,
    active_source: Option<ActiveHarness>,
    existing_only: bool,
) -> Vec<DiscoveredSkillRoot> {
    let home_dir = home_dir.filter(|home| !home.as_os_str().is_empty());
    let key = roots_cache::RootsCacheKey::new(
        host_skills_dir,
        cwd,
        home_dir,
        active_source,
        existing_only,
    );
    if let Some(cached) = roots_cache::lookup(&key) {
        return cached;
    }

    #[cfg(test)]
    ROOT_DISCOVERY_SCANS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let levels = effective_workspace_cwd(cwd, home_dir)
        .map(|ws| workspace::levels(ws, home_dir))
        .unwrap_or_default();
    let mut roots = workspace::roots(&levels, active_source);
    roots.extend(plugins::workspace_plugin_roots(&levels, home_dir));
    let mut goat = DiscoveredSkillRoot::new(host_skills_dir.to_path_buf(), SkillSource::Goat);
    goat.watch_missing = true;
    roots.push(goat);
    if let Some(home) = home_dir {
        let mut places = Places::of(home);
        match super::aside::configured_account(host_skills_dir.parent()) {
            super::aside::ConfiguredAccount::Unset => {}
            configured => places.set_aside_account(configured),
        }
        let mut shared = DiscoveredSkillRoot::new(home.join(".agents/skills"), SkillSource::Agents);
        shared.layout = SkillLayout::NESTED;
        shared.watch_missing = true;
        let active = active_source.and_then(|active| active.harness_id);
        let of = |harness_id: &'static str| {
            let mut found = home_roots(harness_id, &places);
            for root in &mut found {
                root.watch_missing = active == Some(harness_id);
            }
            found.extend(plugins::plugin_roots(harness_id, &places, cwd, &levels));
            found
        };
        let first = if active_source.is_some() { 0 } else { 3 };
        roots.extend(active.map(of).into_iter().flatten());
        let others = HARNESS_ORDER.iter().filter(|id| active != Some(**id));
        let (before, after): (Vec<_>, Vec<_>) = others.enumerate().partition(|(at, _)| *at < first);
        roots.extend(before.into_iter().flat_map(|(_, id)| of(id)));
        roots.push(shared);
        roots.extend(after.into_iter().flat_map(|(_, id)| of(id)));
    }
    let homes = workspace::homes(home_dir);
    let mut seen = HashSet::new();
    let discovered: Vec<DiscoveredSkillRoot> = roots
        .into_iter()
        .filter(|r| !goat2_host_kit::workspace_policy::for_path(&r.path).untrusted_project)
        .filter(|r| {
            if !r.path.is_dir() {
                return !existing_only && r.watch_missing;
            }
            // Sessions read whole directories. Exclude any that escape confinement.
            let Ok(real) = fs::canonicalize(&r.path) else {
                return false;
            };
            // Nor may the home folder or one above it, whatever skill a manifest names there.
            let real = goat2_engine_api::verbatim::plain_path(&real);
            if homes.iter().any(|home| home.starts_with(&real)) {
                return false;
            }
            let inside = |boundary| real_within(&r.path, boundary).is_some();
            r.confinement_root.as_deref().is_none_or(inside)
        })
        .filter(|r| seen.insert((r.path.clone(), r.rules.clone())))
        .collect();

    roots_cache::store(key, host_skills_dir, cwd, home_dir, &levels, &discovered);

    discovered
}

/// Use the same root precedence for listings and turn resolution.
pub fn discover_skill_roots(
    data_dir: &Path,
    cwd: Option<&Path>,
    home_dir: Option<&Path>,
    existing_only: bool,
) -> Vec<PathBuf> {
    discover_skill_roots_tagged(data_dir, cwd, home_dir, existing_only)
        .into_iter()
        .map(|r| r.path)
        .collect()
}

#[test]
fn inherited_distrust_blocks_local_skills_and_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("global");
    let root = dir.path().join("repo");
    let child = root.join("child");
    fs::create_dir_all(child.join("skills")).unwrap();
    fs::create_dir_all(&config).unwrap();
    fs::write(child.join("AGENTS.md"), "local").unwrap();
    fs::write(
        config.join("workspace-policy.json"),
        serde_json::json!([{"root":root,"untrusted_project":true}]).to_string(),
    )
    .unwrap();
    let _policy = goat2_host_kit::workspace_policy::WorkspacePolicies::load(&config).unwrap();
    assert!(
        !discover_skill_roots_tagged(&config, Some(&child), None, true)
            .iter()
            .any(|r| r.source == SkillSource::Workspace)
    );
    assert!(super::discover_workspace_instruction_files(&child, &["AGENTS.md"], 1024).is_empty());
    assert!(super::read_workspace_instruction_file(&child, Path::new("AGENTS.md"), 1024).is_err());
    assert!(super::read_workspace_instruction_head(&child, Path::new("AGENTS.md"), 1024).is_err());
}

#[test]
fn untrusted_relative_installs_use_global_config_only() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("global");
    let root = dir.path().join("repo");
    let home = dir.path().join("home");
    for base in [&root, &config] {
        fs::create_dir_all(base.join("plugin/skills")).unwrap();
    }
    let plugins_dir = home.join(".claude/plugins");
    fs::create_dir_all(&plugins_dir).unwrap();
    fs::write(
        plugins_dir.join("installed_plugins.json"),
        serde_json::json!({"plugins":{
            "local@registry":[{"scope":"local","projectPath":root,"installPath":"plugin"}],
            "user@registry":[{"scope":"user","installPath":"plugin"}]
        }})
        .to_string(),
    )
    .unwrap();
    fs::write(
        config.join("workspace-policy.json"),
        serde_json::json!([{"root":root,"untrusted_project":true}]).to_string(),
    )
    .unwrap();
    let _policy = goat2_host_kit::workspace_policy::WorkspacePolicies::load(&config).unwrap();
    let found = plugins::plugin_roots("claude", &Places::of(&home), Some(&root), &[]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].plugin_name.as_deref(), Some("user"));
    assert_eq!(
        found[0].path,
        fs::canonicalize(config.join("plugin/skills")).unwrap()
    );
}

#[cfg(test)]
static ROOT_DISCOVERY_SCANS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(all(test, unix))]
fn root_discovery_scans_for_test() -> u64 {
    ROOT_DISCOVERY_SCANS.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(unix)]
#[test]
fn discover_skill_roots_caches_unchanged_roots_and_invalidates_on_change() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let ws = dir.path().join("ws");
    let home = dir.path().join("home");
    fs::create_dir_all(data.join("skills/host-skill")).unwrap();
    fs::create_dir_all(ws.join(".claude/skills/ws-skill")).unwrap();
    fs::create_dir_all(home.join(".agents/skills/shared-skill")).unwrap();
    fs::write(
        data.join("skills/host-skill/SKILL.md"),
        "---\nname: host-skill\n---\n",
    )
    .unwrap();
    fs::write(
        ws.join(".claude/skills/ws-skill/SKILL.md"),
        "---\nname: ws-skill\n---\n",
    )
    .unwrap();
    fs::write(
        home.join(".agents/skills/shared-skill/SKILL.md"),
        "---\nname: shared-skill\n---\n",
    )
    .unwrap();

    // Wait for kernel ctimes to settle so the root cache may serve subsequent hits.
    // discipline-allow: test-fixed-sleep kernel ctime cannot be backdated in userspace
    std::thread::sleep(std::time::Duration::from_millis(2100));

    let first = discover_skill_roots_for_driver(&data, Some(&ws), Some(&home), None, true);
    let before = root_discovery_scans_for_test();
    for _ in 0..5 {
        let again = discover_skill_roots_for_driver(&data, Some(&ws), Some(&home), None, true);
        assert_eq!(again, first);
    }
    assert_eq!(
        root_discovery_scans_for_test() - before,
        0,
        "unchanged roots must be served from cache without full filesystem re-walks"
    );

    // Adding a brand-new skill root directory must immediately invalidate and appear.
    fs::create_dir_all(ws.join(".codex/skills")).unwrap();
    let updated = discover_skill_roots_for_driver(&data, Some(&ws), Some(&home), None, true);
    assert!(
        updated.iter().any(|r| r.path == ws.join(".codex/skills")),
        "newly added workspace skill root must invalidate root cache immediately: {updated:?}"
    );
}

#[cfg(unix)]
#[test]
fn discover_skill_roots_invalidates_on_plugin_config_and_manifest_edits() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let ws = dir.path().join("ws");
    let home = dir.path().join("home");
    let plugin_dir = dir.path().join("ext-plugin");
    fs::create_dir_all(data.join("skills")).unwrap();
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(plugin_dir.join("skills/p-skill")).unwrap();
    fs::write(
        plugin_dir.join("skills/p-skill/SKILL.md"),
        "---\nname: p-skill\n---\n",
    )
    .unwrap();
    fs::write(
        plugin_dir.join("plugin.json"),
        r#"{"name":"ext-plugin","disabled":false}"#,
    )
    .unwrap();
    let claude_plugins = home.join(".claude/plugins");
    fs::create_dir_all(&claude_plugins).unwrap();
    fs::write(
        claude_plugins.join("installed_plugins.json"),
        serde_json::json!({
            "plugins": {
                "ext-plugin@market": [{"scope": "user", "installPath": plugin_dir}]
            }
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        home.join(".claude/settings.json"),
        r#"{"enabledPlugins":{"ext-plugin@market":true}}"#,
    )
    .unwrap();

    // Settle timestamps so root discovery caches the populated plugin root.
    // discipline-allow: test-fixed-sleep kernel ctime cannot be backdated in userspace
    std::thread::sleep(std::time::Duration::from_millis(2100));

    let initial = discover_skill_roots_for_driver(&data, Some(&ws), Some(&home), None, true);
    assert!(
        initial
            .iter()
            .any(|r| r.plugin_name.as_deref() == Some("ext-plugin")),
        "expected ext-plugin root initially: {initial:?}"
    );
    let scans_before = root_discovery_scans_for_test();
    let cached = discover_skill_roots_for_driver(&data, Some(&ws), Some(&home), None, true);
    assert_eq!(cached, initial);
    assert_eq!(root_discovery_scans_for_test(), scans_before);

    // 1. Editing the plugin's own plugin.json ("disabled": true) must invalidate immediately.
    fs::write(
        plugin_dir.join("plugin.json"),
        r#"{"name":"ext-plugin","disabled":true}"#,
    )
    .unwrap();
    let after_disable = discover_skill_roots_for_driver(&data, Some(&ws), Some(&home), None, true);
    assert!(
        !after_disable
            .iter()
            .any(|r| r.plugin_name.as_deref() == Some("ext-plugin")),
        "disabling plugin in plugin.json must invalidate root cache: {after_disable:?}"
    );

    // Re-enable in plugin.json, settle, verify cached hit, then disable via claude/settings.json.
    fs::write(
        plugin_dir.join("plugin.json"),
        r#"{"name":"ext-plugin","disabled":false}"#,
    )
    .unwrap();
    // discipline-allow: test-fixed-sleep kernel ctime cannot be backdated in userspace
    std::thread::sleep(std::time::Duration::from_millis(2100));
    let reenabled = discover_skill_roots_for_driver(&data, Some(&ws), Some(&home), None, true);
    assert!(
        reenabled
            .iter()
            .any(|r| r.plugin_name.as_deref() == Some("ext-plugin"))
    );
    fs::write(
        home.join(".claude/settings.json"),
        r#"{"enabledPlugins":{"ext-plugin@market":false}}"#,
    )
    .unwrap();
    let after_settings = discover_skill_roots_for_driver(&data, Some(&ws), Some(&home), None, true);
    assert!(
        !after_settings
            .iter()
            .any(|r| r.plugin_name.as_deref() == Some("ext-plugin")),
        "disabling plugin in claude/settings.json must invalidate root cache: {after_settings:?}"
    );

    // 2. Creating a previously absent .grok/config.toml & .grok/plugins tree must invalidate.
    let grok_plugin = home.join(".grok/plugins/gplug");
    fs::create_dir_all(grok_plugin.join("skills/g-skill")).unwrap();
    fs::write(
        grok_plugin.join("skills/g-skill/SKILL.md"),
        "---\nname: g-skill\n---\n",
    )
    .unwrap();
    fs::write(
        home.join(".grok/config.toml"),
        "[plugins]\nenabled = [\"gplug\"]\n",
    )
    .unwrap();
    let after_grok = discover_skill_roots_for_driver(&data, Some(&ws), Some(&home), None, true);
    assert!(
        after_grok
            .iter()
            .any(|r| r.plugin_name.as_deref() == Some("gplug")),
        "creating previously absent grok plugin & config.toml must invalidate cache: {after_grok:?}"
    );
}
