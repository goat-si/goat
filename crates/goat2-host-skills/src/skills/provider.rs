//! The skills a provider row lists (phone composer report 2026-12-03).
//!
//! GOAT 2 engines do not list skills (codex probe.rs: "Not carried: skills"), so the host adds
//! the ones its send path resolves a `$name` from for a thread on that provider: GOAT 1 asked
//! codex for `skills/list` and merged GOAT's global skills into every row
//! (apps/server/src/skills/GlobalSkillsRegistry.ts mergeGlobalSkills). A row lists every root the
//! send path searches (actor.rs apply_turn_skills_and_sender): workspace, GOAT, its own harness
//! (with that harness's plugins), `.agents`, then the other harnesses, each skill's scope naming
//! its root so clients can group the other harnesses apart. Built-in skills stay out: clients
//! add them by driver.

use std::collections::HashSet;
use std::path::Path;

use goat2_contracts::{GlobalSkillEntry, ServerProviderSkill, SkillSource};

use super::{GlobalSkills, SkillListOptions, skill_source_for_driver};

/// The skills a thread on a provider instance of `driver` can name with `$` in `cwd`
/// (machine-wide ones when `cwd` is `None` or not absolute). Disabled skills stay listed with
/// `enabled: false`, as GOAT 1's rows did; clients leave them out of the menu.
pub fn list_for_provider(
    skills: &GlobalSkills,
    disabled_global_skills: &[String],
    disabled_built_in_skills: &[String],
    home_dir: Option<&Path>,
    cwd: Option<&Path>,
    driver: &str,
) -> Vec<ServerProviderSkill> {
    let active = skill_source_for_driver(driver);
    let opts = SkillListOptions {
        disabled_global_skills,
        disabled_built_in_skills,
        cwd: cwd.filter(|cwd| cwd.is_absolute()),
        home_dir,
        include_built_in: false,
    };
    provider_skills(skills.list_unified_for(&opts, active).skills)
}

/// Each entry's `$` token, in send-path order: the first entry with a name owns it. A later one
/// from a plugin is offered as `$<plugin>:<slug>` (which the send path resolves to that plugin);
/// any other later one is left out, since `$name` would reach the earlier skill. So is a second one of
/// that name from a plugin called the same: both names would reach the first.
fn provider_skills(entries: Vec<GlobalSkillEntry>) -> Vec<ServerProviderSkill> {
    let mut taken = HashSet::new();
    let mut of_plugin = HashSet::new();
    let mut out = Vec::new();
    for entry in entries {
        if entry.source == Some(SkillSource::Builtin) {
            continue;
        }
        let slug = entry.slug.clone().unwrap_or_else(|| entry.name.clone());
        let qualified = entry.plugin_name.as_ref().map(|p| format!("{p}:{slug}"));
        let is_first = qualified
            .as_ref()
            .is_none_or(|name| of_plugin.insert(name.to_lowercase()));
        let name = if !taken.contains(&slug.to_lowercase()) {
            slug
        } else if let Some(qualified) = qualified.filter(|_| is_first) {
            qualified
        } else {
            continue;
        };
        if taken.insert(name.to_lowercase()) {
            out.push(provider_skill(name, entry));
        }
    }
    out
}

/// The host's skills first (they win a name, as on the send path), then any the driver listed
/// itself under another name. `None` stays `None` when neither side has any.
pub fn merge_provider_skills(
    host: Vec<ServerProviderSkill>,
    own: Option<Vec<ServerProviderSkill>>,
) -> Option<Vec<ServerProviderSkill>> {
    if host.is_empty() {
        return own;
    }
    let mut seen: HashSet<String> = host.iter().map(|s| s.name.to_lowercase()).collect();
    let mut merged = host;
    merged.extend(
        own.unwrap_or_default()
            .into_iter()
            .filter(|skill| seen.insert(skill.name.to_lowercase())),
    );
    Some(merged)
}

/// `name` is the `$` token (`goat:<folder>` for GOAT's own); the scope names the root kind.
fn provider_skill(name: String, entry: GlobalSkillEntry) -> ServerProviderSkill {
    let aliases = entry.aliases.map(|mut aliases| {
        aliases.retain(|alias| *alias != name);
        aliases
    });
    ServerProviderSkill {
        name,
        description: entry.description,
        path: entry.path,
        scope: Some(entry.scope),
        enabled: entry.enabled,
        display_name: entry.display_name,
        short_description: None,
        user_invocation_only: entry.user_invocation_only,
        user_invocable: entry.user_invocable,
        source: entry.source,
        harness_id: entry.harness_id,
        also_in: entry.also_in,
        also_in_harnesses: entry.also_in_harnesses,
        plugin_name: entry.plugin_name,
        aliases: aliases.filter(|aliases| !aliases.is_empty()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_skill(root: &Path, folder: &str, frontmatter_name: &str) {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {frontmatter_name}\ndescription: about {folder}\n---\nbody\n"),
        )
        .unwrap();
    }

    fn skill(name: &str) -> ServerProviderSkill {
        ServerProviderSkill {
            name: name.into(),
            description: None,
            path: format!("/{name}"),
            scope: None,
            enabled: true,
            display_name: None,
            short_description: None,
            user_invocation_only: None,
            user_invocable: None,
            ..Default::default()
        }
    }

    #[test]
    fn each_driver_lists_its_own_harness_first_then_the_shared_and_other_roots() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let data = dir.path().join("data");
        let ws = dir.path().join("ws");
        write_skill(&home.join(".codex/skills"), "loop", "cxc-loop");
        write_skill(&home.join(".claude/skills"), "claude-only", "claude-only");
        write_skill(
            &home.join(".gemini/config/skills"),
            "gemini-only",
            "gemini-only",
        );
        write_skill(&home.join(".agents/skills"), "common", "common");
        write_skill(&data.join("skills"), "notes", "Notes");
        write_skill(&ws.join(".agents/skills"), "repo", "repo");
        let skills = GlobalSkills::for_data_dir(&data);
        let disabled = vec!["common".to_owned()];
        let list = |driver: &str, cwd: Option<&Path>| {
            list_for_provider(&skills, &disabled, &[], Some(&home), cwd, driver)
        };
        let names = |list: Vec<ServerProviderSkill>| {
            list.into_iter()
                .map(|s| format!("{}{}", s.name, if s.enabled { "" } else { " (off)" }))
                .collect::<Vec<_>>()
        };
        // Send-path order: GOAT, own harness, .agents, then the others (Antigravity, Codex, Claude).
        let order = |driver: &str| names(list(driver, None)).join(", ");
        let (notes, common) = ("goat:notes", "common (off)");
        let (codex, claude, gemini) = ("cxc-loop", "claude-only", "gemini-only");
        assert_eq!(
            order("codex"),
            [notes, codex, common, gemini, claude].join(", ")
        );
        assert_eq!(
            order("claudeAgent"),
            [notes, claude, common, gemini, codex].join(", ")
        );
        assert_eq!(
            order("antigravity"),
            [notes, gemini, common, codex, claude].join(", ")
        );
        assert_eq!(
            order("opencode"),
            [notes, common, gemini, codex, claude].join(", ")
        );
        assert_eq!(
            order("unknown"),
            [notes, gemini, codex, claude, common].join(", ")
        );
        assert_eq!(
            names(list("codex", Some(&ws))).join(", "),
            ["repo", notes, codex, common, gemini, claude].join(", ")
        );
        // A relative cwd never resolves against the host's own working directory.
        assert_eq!(list("codex", Some(Path::new("ws"))).len(), 5);
        let codex = list("codex", None);
        assert_eq!(codex[1].scope.as_deref(), Some("codex"));
        assert_eq!(codex[1].display_name.as_deref(), Some("cxc-loop"));
        assert_eq!(codex[1].description.as_deref(), Some("about loop"));
        assert_eq!(codex[4].scope.as_deref(), Some("claude"));
    }

    fn entry(slug: &str, source: SkillSource, plugin: Option<&str>) -> GlobalSkillEntry {
        GlobalSkillEntry {
            name: slug.into(),
            path: format!("/{}/{slug}", source.as_str()),
            scope: source.as_str().into(),
            enabled: true,
            display_name: None,
            description: None,
            user_invocation_only: None,
            user_invocable: None,
            source: Some(source),
            slug: Some(slug.into()),
            realpath: None,
            content_hash: None,
            aliases: None,
            plugin_name: plugin.map(str::to_owned),
            also_in: None,
            ..Default::default()
        }
    }

    #[test]
    fn a_later_same_name_skill_is_offered_qualified_or_left_out() {
        let listed = provider_skills(vec![
            entry("review", SkillSource::Workspace, None),
            entry("review", SkillSource::Codex, None),
            entry("loop", SkillSource::Codex, Some("first")),
            entry("loop", SkillSource::Codex, Some("second")),
            entry("Review", SkillSource::Claude, Some("tools")),
            entry("browser", SkillSource::Builtin, None),
        ]);
        let names: Vec<_> = listed
            .iter()
            .map(|s| (s.name.as_str(), s.path.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("review", "/workspace/review"),
                ("loop", "/codex/loop"),
                ("second:loop", "/codex/loop"),
                ("tools:Review", "/claude/Review"),
            ]
        );
    }

    #[test]
    fn host_skills_win_a_name_and_none_stays_none() {
        assert_eq!(merge_provider_skills(vec![], None), None);
        assert_eq!(merge_provider_skills(vec![], Some(vec![])), Some(vec![]));
        let mut own = skill("Loop");
        own.path = "/engine/loop".into();
        let merged =
            merge_provider_skills(vec![skill("loop")], Some(vec![own, skill("extra")])).unwrap();
        assert_eq!(
            merged.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(),
            ["/loop", "/extra"]
        );
    }
}
