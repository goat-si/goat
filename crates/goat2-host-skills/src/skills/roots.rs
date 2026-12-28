//! Skill root discovery: the workspace, harness, host and user roots a driver searches, in
//! precedence order (split out of `skills/mod.rs`, no behavior change).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use goat2_contracts::{BuiltInSkillName, SkillSource};

use super::plugins;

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

/// Options for [GlobalSkills::list_unified](super::GlobalSkills::list_unified).
#[derive(Debug, Clone, Copy, Default)]
pub struct SkillListOptions<'a> {
    pub disabled_global_skills: &'a [String],
    pub disabled_built_in_skills: &'a [String],
    pub cwd: Option<&'a Path>,
    pub home_dir: Option<&'a Path>,
    pub include_built_in: bool,
}

/// One candidate skill root paired with its [SkillSource] category, optional plugin origin, and
/// optional canonical confinement boundary (enforced for workspace and plugin roots).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSkillRoot {
    pub path: PathBuf,
    pub source: SkillSource,
    pub plugin_name: Option<String>,
    pub confinement_root: Option<PathBuf>,
}

/// Maps an engine driver name to its native harness [SkillSource], when applicable.
pub fn skill_source_for_driver(driver: &str) -> Option<SkillSource> {
    match driver {
        "antigravity" | "gemini" => Some(SkillSource::Antigravity),
        "codex" => Some(SkillSource::Codex),
        "claude" | "claudeAgent" | "claude-code" | "claude_code" => Some(SkillSource::Claude),
        "pi" | "omo" | "mhc" | "opencode" | "opencode2" | "muse" | "fx" | "grok"
        | "acpRegistry" | "acp-registry" | "acp_registry" | "acp" => Some(SkillSource::Agents),
        _ => None,
    }
}

/// Workspace-relative skill directories checked under `cwd` in precedence order.
const WORKSPACE_SKILL_REL_DIRS: &[&str] = &[
    ".agents/skills",
    ".claude/skills",
    ".codex/skills",
    ".gemini/skills",
    "skills",
];

/// Returns `cwd` when it is a non-empty workspace path distinct from `home_dir`.
///
/// When a thread's `cwd` defaults to `$HOME`, treating `$HOME` as a workspace root would
/// misclassify `~/.agents/skills`, `~/.claude/skills`, and `~/.codex/skills` as workspace skills
/// and invert precedence against `<dataDir>/skills` and `~/.gemini/config/skills`.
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

/// Builds the ordered list of workspace/project, host-managed, user-global, and enabled-plugin
/// skill search roots tailored to `active_source`:
///
/// - When `active_source` is `Some(active)`:
///   `Workspace -> Goat -> Active Harness (+ plugins) -> Agents -> Other Harnesses (+ plugins)`
/// - When `active_source` is `None`:
///   `Workspace -> Goat -> Antigravity -> Codex (+ plugins) -> Claude (+ plugins) -> Agents`
pub fn discover_skill_roots_for_driver(
    data_dir: &Path,
    cwd: Option<&Path>,
    home_dir: Option<&Path>,
    active_source: Option<SkillSource>,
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

/// Builds the ordered list of workspace/project, host-managed, user-global, and enabled-plugin
/// skill search roots in canonical default order (`active_source = None`).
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

fn push_harness_roots(
    roots: &mut Vec<DiscoveredSkillRoot>,
    home: &Path,
    raw_cwd: Option<&Path>,
    source: SkillSource,
) {
    match source {
        SkillSource::Antigravity => {
            roots.push(DiscoveredSkillRoot {
                path: home.join(".gemini/config/skills"),
                source: SkillSource::Antigravity,
                plugin_name: None,
                confinement_root: None,
            });
        }
        SkillSource::Codex => {
            roots.push(DiscoveredSkillRoot {
                path: home.join(".codex/skills"),
                source: SkillSource::Codex,
                plugin_name: None,
                confinement_root: None,
            });
            roots.extend(plugins::discover_codex_plugin_roots(home));
        }
        SkillSource::Claude => {
            roots.push(DiscoveredSkillRoot {
                path: home.join(".claude/skills"),
                source: SkillSource::Claude,
                plugin_name: None,
                confinement_root: None,
            });
            roots.extend(plugins::discover_claude_plugin_roots(home, raw_cwd));
        }
        SkillSource::Agents => {
            roots.push(DiscoveredSkillRoot {
                path: home.join(".agents/skills"),
                source: SkillSource::Agents,
                plugin_name: None,
                confinement_root: None,
            });
        }
        SkillSource::Workspace | SkillSource::Goat | SkillSource::Builtin => {}
    }
}

pub(super) fn discover_skill_roots_for_driver_with_host_root(
    host_skills_dir: &Path,
    cwd: Option<&Path>,
    home_dir: Option<&Path>,
    active_source: Option<SkillSource>,
    existing_only: bool,
) -> Vec<DiscoveredSkillRoot> {
    let mut roots: Vec<DiscoveredSkillRoot> = Vec::new();
    if let Some(ws_cwd) = effective_workspace_cwd(cwd, home_dir) {
        let confinement = fs::canonicalize(ws_cwd).unwrap_or_else(|_| ws_cwd.to_path_buf());
        for rel in WORKSPACE_SKILL_REL_DIRS {
            roots.push(DiscoveredSkillRoot {
                path: ws_cwd.join(rel),
                source: SkillSource::Workspace,
                plugin_name: None,
                confinement_root: Some(confinement.clone()),
            });
        }
    }
    roots.push(DiscoveredSkillRoot {
        path: host_skills_dir.to_path_buf(),
        source: SkillSource::Goat,
        plugin_name: None,
        confinement_root: None,
    });
    if let Some(home) = home_dir
        && !home.as_os_str().is_empty()
    {
        const HARNESS_ORDER: [SkillSource; 3] = [
            SkillSource::Antigravity,
            SkillSource::Codex,
            SkillSource::Claude,
        ];
        if let Some(active) = active_source {
            if HARNESS_ORDER.contains(&active) {
                push_harness_roots(&mut roots, home, cwd, active);
            }
            push_harness_roots(&mut roots, home, cwd, SkillSource::Agents);
            for other in HARNESS_ORDER {
                if other != active {
                    push_harness_roots(&mut roots, home, cwd, other);
                }
            }
        } else {
            for source in HARNESS_ORDER {
                push_harness_roots(&mut roots, home, cwd, source);
            }
            push_harness_roots(&mut roots, home, cwd, SkillSource::Agents);
        }
    }
    let mut seen = HashSet::new();
    roots
        .into_iter()
        .filter(|r| !goat2_host_kit::workspace_policy::for_path(&r.path).untrusted_project)
        .filter(|r| (!existing_only || r.path.is_dir()) && seen.insert(r.path.clone()))
        .collect()
}

/// Builds the ordered list of workspace/project and user-global skill search roots.
///
/// Delegates to [discover_skill_roots_tagged] so the send path and listing path share one exact
/// precedence order.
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
    let found = plugins::discover_claude_plugin_roots(&home, Some(&root));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].plugin_name.as_deref(), Some("user"));
    assert_eq!(
        found[0].path,
        fs::canonicalize(config.join("plugin/skills")).unwrap()
    );
}
