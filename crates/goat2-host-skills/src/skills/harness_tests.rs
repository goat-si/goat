//! Skill discovery across harnesses through the public listing and turn paths: whose folders are
//! read, which file wins, and what an untrusted or hostile folder cannot do.

use std::fs;
use std::path::{Path, PathBuf};

use goat2_contracts::{ServerProviderSkill, SkillSource};

use super::provider::list_for_provider;
use super::*;

pub(super) struct Machine {
    dir: tempfile::TempDir,
    pub(super) skills: GlobalSkills,
}

impl Machine {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["home", "ws", "data"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        let skills = GlobalSkills::for_data_dir(&dir.path().join("data"));
        Self { dir, skills }
    }

    pub(super) fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    pub(super) fn write(&self, rel: &str, text: &str) {
        let path = self.path(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// A skill folder at rel, whose body says where it is.
    pub(super) fn skill(&self, rel: &str) {
        let name = rel.rsplit('/').next().unwrap();
        self.write(
            &format!("{rel}/SKILL.md"),
            &format!("---\ndescription: about {name}\n---\nBODY {rel}\n"),
        );
    }

    pub(super) fn list_in(&self, driver: &str, cwd: Option<&Path>) -> Vec<ServerProviderSkill> {
        list_for_provider(
            &self.skills,
            &[],
            &[],
            Some(&self.path("home")),
            cwd,
            driver,
        )
    }

    pub(super) fn list(&self, driver: &str) -> Vec<ServerProviderSkill> {
        self.list_in(driver, Some(&self.path("ws")))
    }

    pub(super) fn names(&self, driver: &str) -> Vec<String> {
        self.list(driver).into_iter().map(|s| s.name).collect()
    }

    pub(super) fn turn(&self, driver: &str, text: &str, disabled: &[String]) -> String {
        self.scoped_turn(driver, text, disabled, None)
    }

    fn scoped_turn(
        &self,
        driver: &str,
        text: &str,
        disabled: &[String],
        skill_scope: Option<&goat2_engine_api::SkillScope>,
    ) -> String {
        let (ws, home) = (self.path("ws"), self.path("home"));
        let roots = discover_skill_roots_for_driver(
            &self.path("data"),
            Some(&ws),
            Some(&home),
            skill_source_for_driver(driver),
            true,
        );
        let ctx = TurnSkillContext {
            disabled_global_skills: disabled,
            discovered_roots: &roots,
            workspace_boundary: Some(&ws),
            skill_scope,
            ..TurnSkillContext::default()
        };
        self.skills.prepare_turn_text(text, &ctx, |_| false)
    }

    /// Marks rel as an untrusted project for as long as the result lives.
    fn distrust(&self, rel: &str) -> goat2_host_kit::workspace_policy::WorkspacePolicies {
        self.write(
            "data/workspace-policy.json",
            &serde_json::json!([{ "root": self.path(rel), "untrusted_project": true }]).to_string(),
        );
        goat2_host_kit::workspace_policy::WorkspacePolicies::load(&self.path("data")).unwrap()
    }
}

/// Driver, the harness id it reports, its folder in the home and its folder in a workspace.
const HARNESSES: &[(&str, &str, &str, &str)] = &[
    (
        "antigravity",
        "antigravity",
        ".gemini/config/skills",
        ".agent/skills",
    ),
    (
        "antigravity",
        "antigravity",
        ".gemini/antigravity-cli/skills",
        "_agents/skills",
    ),
    ("codex", "codex", ".codex/skills", ".codex/skills"),
    ("codex", "codex", ".codex/skills/.system", ".codex/skills"),
    ("claudeAgent", "claude", ".claude/skills", ".claude/skills"),
    ("grok", "grok", ".grok/skills", ".grok/skills"),
    (
        "opencode",
        "opencode",
        ".config/opencode/skills",
        ".opencode/skills",
    ),
    (
        "opencode2",
        "opencode",
        ".opencode/skill",
        ".opencode/skill",
    ),
    ("pi", "pi", ".pi/agent/skills", ".pi/skills"),
    ("omo", "omo", ".omo/agent/skills", ".omo/skills"),
    ("fx", "fx", ".fx/skills", ".fx/skills"),
    (
        "acpRegistry:devin",
        "devin",
        ".config/devin/skills",
        ".devin/skills",
    ),
    (
        "acpRegistry:devin",
        "devin",
        ".config/cognition/skills",
        ".cognition/skills",
    ),
    (
        "acpRegistry:github-copilot-cli",
        "copilot",
        ".copilot/skills",
        ".github/skills",
    ),
    ("acpRegistry:omp", "omp", ".omp/agent/skills", ".omp/skills"),
    (
        "acpRegistry:kimi",
        "kimi",
        ".kimi-code/skills",
        ".kimi-code/skills",
    ),
];

#[test]
fn each_harness_lists_its_own_home_folder_before_the_shared_one_and_names_itself() {
    for (driver, harness, home, _) in HARNESSES {
        let m = Machine::new();
        m.skill(&format!("home/{home}/mine"));
        m.skill("home/.agents/skills/shared");
        let listed = m.list(driver);
        let names: Vec<_> = listed.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["mine", "shared"], "{driver} {home}");
        assert_eq!(listed[0].harness_id.as_deref(), Some(*harness), "{home}");
        let own = matches!(*harness, "antigravity" | "codex" | "claude");
        let source = listed[0].source.expect("a source");
        assert_eq!(source == SkillSource::Agents, !own, "{home}: {source:?}");
        assert_eq!(listed[1].harness_id, None);
        assert!(
            m.turn(driver, "$mine", &[]).contains("BODY home/"),
            "{home}"
        );
    }
}

#[test]
fn a_workspace_folder_of_any_harness_is_listed_as_the_workspace() {
    for (driver, harness, _, workspace) in HARNESSES {
        let m = Machine::new();
        m.skill(&format!("ws/{workspace}/mine"));
        for listed in [m.list(driver), m.list("claudeAgent")] {
            assert_eq!(listed.len(), 1, "{workspace}");
            assert_eq!(listed[0].source, Some(SkillSource::Workspace));
            assert_eq!(listed[0].harness_id.as_deref(), Some(*harness));
        }
    }
}

#[test]
fn cursor_skills_are_read_but_not_the_ones_cursor_ships() {
    let m = Machine::new();
    m.skill("home/.cursor/skills/own");
    m.skill("home/.cursor/skills-cursor/shipped");
    m.skill("ws/.cursor/skills/repo");
    let listed = m.list("codex");
    let names: Vec<_> = listed.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["repo", "own"]);
    assert_eq!(listed[1].harness_id.as_deref(), Some("cursor"));
}

#[test]
fn two_harnesses_that_travel_as_agents_keep_their_own_versions_and_share_equal_ones() {
    let m = Machine::new();
    m.skill("home/.grok/skills/lint");
    m.skill("home/.pi/agent/skills/lint");
    for root in [
        "home/.grok/skills",
        "home/.pi/agent/skills",
        "home/.codex/skills",
    ] {
        m.write(
            &format!("{root}/same/SKILL.md"),
            "---\nname: same\n---\nequal",
        );
    }
    let home = m.path("home");
    let all = m.skills.list_unified(&SkillListOptions {
        home_dir: Some(&home),
        ..SkillListOptions::default()
    });
    let lint: Vec<_> = all.skills.iter().filter(|s| s.name == "lint").collect();
    let ids: Vec<_> = lint.iter().map(|s| s.harness_id.as_deref()).collect();
    assert_eq!(ids, [Some("grok"), Some("pi")]);
    let same: Vec<_> = all.skills.iter().filter(|s| s.name == "same").collect();
    assert_eq!(same.len(), 1);
    assert_eq!(same[0].harness_id.as_deref(), Some("codex"));
    assert_eq!(same[0].also_in, Some(vec![SkillSource::Agents]));
    assert_eq!(
        same[0].also_in_harnesses,
        Some(vec!["grok".to_owned(), "pi".to_owned()])
    );
}

#[test]
fn a_provider_row_carries_the_plugin_and_the_other_names_of_a_skill() {
    let m = Machine::new();
    m.write(
        "home/.codex/plugins/cache/mp/tools/1.0.0/skills/loop/SKILL.md",
        "---\nname: my-loop\n---\nx",
    );
    m.write(
        "home/.codex/config.toml",
        "[plugins.\"tools@mp\"]\nenabled = true\n",
    );
    let listed = m.list("codex");
    assert_eq!(listed[0].plugin_name.as_deref(), Some("tools"));
    let aliases = listed[0].aliases.clone().unwrap();
    assert!(aliases.contains(&"loop".to_owned()), "{aliases:?}");
    assert!(aliases.contains(&"tools:my-loop".to_owned()), "{aliases:?}");
}

#[test]
fn parents_are_searched_up_to_the_repository_and_never_at_or_above_home() {
    let m = Machine::new();
    m.skill("ws/.agents/skills/top");
    m.skill("ws/a/.claude/skills/middle");
    m.skill("ws/a/b/.codex/skills/near");
    let deep = m.path("ws/a/b");
    let names = |cwd: &Path| {
        let mut names: Vec<_> = m
            .list_in("codex", Some(cwd))
            .into_iter()
            .map(|s| s.name)
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&deep), ["near"], "no repository, no parents");
    fs::create_dir_all(m.path("ws/.git")).unwrap();
    assert_eq!(names(&deep), ["middle", "near", "top"]);
    assert_eq!(m.list_in("codex", Some(&deep))[0].name, "near");

    // Nine folders below the repository is too far.
    let far = m.path("ws/1/2/3/4/5/6/7/8/9");
    fs::create_dir_all(&far).unwrap();
    assert!(names(&far).is_empty());

    // A home that is a repository (dotfiles) is not a project's parent.
    fs::create_dir_all(m.path("home/.git")).unwrap();
    m.skill("home/.fx/skills/personal");
    m.skill("home/code/app/.agents/skills/app");
    let listed = m.list_in("codex", Some(&m.path("home/code/app")));
    let personal = listed.iter().find(|s| s.name == "personal").unwrap();
    assert_eq!(personal.source, Some(SkillSource::Agents));
}

#[test]
fn an_untrusted_workspace_gives_no_skill_plugin_or_marketplace() {
    let m = Machine::new();
    fs::create_dir_all(m.path("ws/.git")).unwrap();
    for (_, _, _, workspace) in HARNESSES {
        m.skill(&format!(
            "ws/{workspace}/{}",
            workspace.replace(['/', '.', '_'], "x")
        ));
    }
    m.write("ws/.agents/plugins/repo-tools/plugin.json", "{}");
    m.skill("ws/.agents/plugins/repo-tools/skills/from-plugin");
    m.write("ws/.grok/plugins/grok-tools/plugin.json", "{}");
    m.skill("ws/.grok/plugins/grok-tools/skills/from-grok");
    m.skill("ws/shelf/registered");
    m.write(
        "ws/.agents/skills.json",
        r#"{"entries":[{"path":"shelf"}]}"#,
    );
    m.write(
        "ws/.agents/plugins/marketplace.json",
        r#"{"name":"repo","plugins":[{"name":"shop","source":{"source":"local","path":"./shop"}}]}"#,
    );
    m.skill("ws/shop/skills/from-shop");
    m.write(
        "home/.codex/config.toml",
        "[plugins.\"shop@repo\"]\nenabled = true\n",
    );
    m.skill("home/.codex/skills/personal");
    let trusted = m.names("codex");
    for name in [
        "from-plugin",
        "from-grok",
        "registered",
        "from-shop",
        "personal",
    ] {
        assert!(trusted.contains(&name.to_owned()), "{name}: {trusted:?}");
    }
    let _policy = m.distrust("ws");
    fs::create_dir_all(m.path("ws/sub")).unwrap();
    assert_eq!(m.names("codex"), ["personal"]);
    let below = m.list_in("codex", Some(&m.path("ws/sub")));
    assert_eq!(below.len(), 1);
}

#[test]
fn external_folder_names_are_relaxed_and_matched_without_case_but_goat_ones_are_not() {
    let m = Machine::new();
    m.skill("home/.claude/skills/My_Skill.v2");
    for bad in ["-lead", ".hidden", "sp ace", &"x".repeat(65)] {
        m.skill(&format!("home/.claude/skills/{bad}"));
    }
    m.skill("data/skills/Not_Goat");
    m.skill("data/skills/goat-one");
    assert_eq!(m.names("claudeAgent"), ["goat:goat-one", "My_Skill.v2"]);
    assert!(
        m.turn("claudeAgent", "$my_skill.V2", &[])
            .contains("BODY home/")
    );
    assert!(
        m.turn("claudeAgent", "Use $My_Skill.v2.", &[])
            .contains("BODY home/")
    );
    // Turning it off holds however the mention is spelled.
    let off = ["My_Skill.v2".to_owned()];
    assert!(!m.turn("claudeAgent", "$my_skill.v2", &off).contains("BODY"));
    assert!(mentioned_skill_names("for $1.5k or $2.50").is_empty());
    assert!(m.skills.remove("goat:Not_Goat").is_err());
    assert!(directory_name("goat:My_Skill").is_none());
}

#[test]
fn a_bots_skill_limits_hold_in_any_spelling() {
    use goat2_engine_api::SkillScope;
    let m = Machine::new();
    m.skill("home/.claude/skills/Foo");
    let loads = |scope: SkillScope| {
        let turn = m.scoped_turn("claudeAgent", "$foo", &[], Some(&scope));
        turn.contains("BODY")
    };
    for name in ["Foo", "foo", "FOO"] {
        assert!(
            !loads(SkillScope::Except([name.to_owned()].into())),
            "{name}"
        );
        assert!(loads(SkillScope::Only([name.to_owned()].into())), "{name}");
    }
    assert!(!loads(SkillScope::Only(["bar".to_owned()].into())));
}

#[test]
fn a_listed_name_loads_the_file_it_is_listed_with() {
    let m = Machine::new();
    let named = |rel: &str, name: &str| {
        let text = format!("---\nname: {name}\ndescription: x\n---\nBODY {rel}\n");
        m.write(&format!("{rel}/SKILL.md"), &text);
    };
    // A folder called like another skill's declared name, in one root and across two.
    named("home/.codex/skills/aaa", "target");
    named("home/.codex/skills/target", "other");
    named("home/.codex/skills/shared", "renamed");
    m.skill("home/.claude/skills/shared");
    named(
        "home/.codex/plugins/cache/mp/kit/1.0.0/skills/loop",
        "first",
    );
    named("home/.codex/plugins/cache/mp/kit/1.0.0/skills/zzz", "loop");
    m.write(
        "home/.codex/config.toml",
        "[plugins.\"kit@mp\"]\nenabled = true\n",
    );
    let listed = m.list("codex");
    assert_eq!(listed.len(), 6, "{listed:?}");
    for skill in listed {
        let turn = m.turn("codex", &format!("${}", skill.name), &[]);
        let path = format!("path=\"{}\"", skill.path);
        assert!(turn.contains(&path), "{} is not {path}: {turn}", skill.name);
    }
    // The folder's name still works where no skill goes by it.
    assert!(m.turn("codex", "$aaa", &[]).contains("skills/aaa"));
}

#[test]
fn settings_that_cannot_be_read_switch_nothing_on() {
    let m = Machine::new();
    m.skill("installs/kit/skills/claude-one");
    let installed = serde_json::json!({ "plugins": { "kit@mp": [
        { "installPath": m.path("installs/kit"), "scope": "user" },
    ]}});
    m.write(
        "home/.claude/plugins/installed_plugins.json",
        &installed.to_string(),
    );
    m.skill("home/.grok/plugins/g/skills/grok-one");
    m.skill("home/.copilot/installed-plugins/c/skills/copilot-one");
    m.write("home/.gemini/config/plugins/a/plugin.json", "{}");
    m.skill("home/.gemini/config/plugins/a/skills/gemini-one");
    let every = ["gemini-one", "claude-one", "grok-one", "copilot-one"];
    assert_eq!(m.names("codex"), every, "no settings, nothing switched off");
    let large = " ".repeat(1024 * 1024 + 1);
    let settings = [
        ("home/.gemini/config/plugins/a/plugin.json", "{}"),
        ("home/.claude/settings.json", "{}"),
        ("home/.grok/config.toml", ""),
        ("home/.copilot/settings.json", "{}"),
    ];
    for (at, (file, empty)) in settings.into_iter().enumerate() {
        for broken in [format!("{empty}{large}"), "{ not: [valid".to_owned()] {
            m.write(file, &broken);
            let left: Vec<_> = every.iter().filter(|name| **name != every[at]).collect();
            assert_eq!(m.names("codex").iter().collect::<Vec<_>>(), left, "{file}");
        }
        m.write(file, empty);
        assert_eq!(m.names("codex"), every, "{file}");
    }
}

#[test]
fn a_registered_folder_opens_only_when_it_is_one_of_skills() {
    let m = Machine::new();
    m.write("home/notes/private.txt", "x");
    m.write("ws/data/private.txt", "x");
    m.skill("home/stray");
    m.write(
        "home/.gemini/config/plugins/p/plugin.json",
        r#"{"skills": ["./data", "./good"]}"#,
    );
    m.write("home/.gemini/config/plugins/p/data/private.txt", "x");
    m.skill("home/.gemini/config/plugins/p/good/fine");
    let entries = |paths: &[PathBuf]| {
        let entries: Vec<_> = paths
            .iter()
            .map(|p| serde_json::json!({ "path": p }))
            .collect();
        serde_json::json!({ "entries": entries }).to_string()
    };
    let wide = [m.path("home/notes"), m.path("home"), m.path("")];
    m.write("home/.gemini/config/skills.json", &entries(&wide));
    m.write("ws/.agents/skills.json", &entries(&["data".into()]));
    let (ws, home) = (m.path("ws"), m.path("home"));
    let roots = discover_skill_roots(&m.path("data"), Some(&ws), Some(&home), true);
    assert_eq!(roots, [m.path("home/.gemini/config/plugins/p/good")]);
}

#[test]
fn nested_and_single_file_skills_are_read_where_the_harness_reads_them() {
    let m = Machine::new();
    m.skill("home/.pi/agent/skills/group/sub/deep");
    m.skill("home/.pi/agent/skills/1/2/3/four");
    m.skill("home/.pi/agent/skills/1/2/3/4/five");
    m.write(
        "home/.pi/agent/skills/single.md",
        "---\ndescription: one file\n---\nSINGLE",
    );
    m.write("home/.pi/agent/skills/README.md", "# no skill");
    m.skill("home/.claude/skills/group/hidden");
    m.write(
        "home/.claude/skills/loose.md",
        "---\ndescription: x\n---\nLOOSE",
    );
    let mut names = m.names("pi");
    names.sort();
    assert_eq!(names, ["deep", "four", "single"]);
    assert!(
        m.turn("pi", "$deep", &[])
            .contains("BODY home/.pi/agent/skills/group/sub/deep")
    );
    let single = m.turn("pi", "$single", &[]);
    assert!(
        single.contains("SINGLE") && single.contains("single.md\""),
        "{single}"
    );
}

#[test]
fn aside_reads_the_current_account_only_and_leaves_hidden_skills_out() {
    let m = Machine::new();
    m.write(
        "home/.aside/accounts.json",
        r#"{"currentAccountId":2,"accounts":[]}"#,
    );
    m.skill("home/.aside/u/2/skills/user/mine");
    m.skill("home/.aside/u/2/agents/writer/skills/agent-skill");
    m.skill("home/.aside/u/2/skills/builtin/shipped");
    m.skill("home/.aside/u/1/skills/user/other-account");
    for (name, field) in [
        ("off", "disabled: true"),
        ("site", "siteSpecific: true"),
        ("internal", "metadata:\n  internal: true"),
        ("inline", "metadata: { internal: true }"),
        ("cut", "disabled: true # never closed"),
    ] {
        let end = if name == "cut" { "" } else { "\n---" };
        let text = format!("---\ndescription: x\n{field}{end}\nHIDDEN");
        m.write(
            &format!("home/.aside/u/2/skills/user/{name}/SKILL.md"),
            &text,
        );
    }
    let listed = m.list("aside");
    let names: Vec<_> = listed.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["mine", "agent-skill"]);
    assert!(
        listed
            .iter()
            .all(|s| s.harness_id.as_deref() == Some("aside"))
    );
    assert!(
        !m.turn("aside", "$off $site $internal $shipped", &[])
            .contains("<goat_skill")
    );

    for bad in [r#""2""#, "-1", "2.5", r#""../u/2""#, "null"] {
        m.write(
            "home/.aside/accounts.json",
            &format!(r#"{{"currentAccountId":{bad}}}"#),
        );
        assert!(m.names("aside").is_empty(), "{bad}");
    }
}

#[test]
fn aside_agent_scoped_skills_disambiguate_and_filter_hidden_frontmatter() {
    let m = Machine::new();
    m.write("home/.aside/accounts.json", r#"{"currentAccountId":0}"#);
    m.skill("home/.aside/u/0/skills/user/draft");
    m.skill("home/.aside/u/0/agents/editor/skills/draft");
    m.skill("home/.aside/u/0/agents/writer/skills/draft");
    m.skill("home/.aside/u/0/agents/writer/skills/polish");
    for (name, field) in [
        ("off", "disabled: true"),
        ("site", "siteSpecific: true"),
        ("hidden", "hidden: true"),
        ("internal", "metadata:\n  internal: true"),
        ("meta-hidden", "metadata: { hidden: true }"),
    ] {
        m.write(
            &format!("home/.aside/u/0/agents/writer/skills/{name}/SKILL.md"),
            &format!("---\ndescription: x\n{field}\n---\nHIDDEN"),
        );
    }

    let listed = m.list("aside");
    let summary: Vec<(&str, Option<&str>)> = listed
        .iter()
        .map(|s| (s.name.as_str(), s.plugin_name.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [
            ("draft", None),
            ("editor:draft", Some("editor")),
            ("writer:draft", Some("writer")),
            ("polish", Some("writer")),
        ]
    );
    let polish = listed.iter().find(|s| s.name == "polish").unwrap();
    assert!(
        polish
            .aliases
            .as_deref()
            .is_some_and(|a| a.iter().any(|alias| alias == "writer:polish")),
        "{:?}",
        polish.aliases
    );

    // Qualified mentions disambiguate cleanly to the matching agent root.
    assert!(
        m.turn("aside", "$draft", &[])
            .contains("BODY home/.aside/u/0/skills/user/draft")
    );
    assert!(
        m.turn("aside", "$editor:draft", &[])
            .contains("BODY home/.aside/u/0/agents/editor/skills/draft")
    );
    assert!(
        m.turn("aside", "$writer:draft", &[])
            .contains("BODY home/.aside/u/0/agents/writer/skills/draft")
    );
    assert!(
        m.turn("aside", "$writer:polish", &[])
            .contains("BODY home/.aside/u/0/agents/writer/skills/polish")
    );
    assert!(
        !m.turn(
            "aside",
            "$writer:off $writer:site $writer:hidden $writer:internal $writer:meta-hidden",
            &[]
        )
        .contains("<goat_skill")
    );
}

#[test]
fn aside_defaults_account_to_zero_when_omitted_and_honors_configured_aside_account() {
    let m = Machine::new();
    m.skill("home/.aside/u/0/skills/user/zero-skill");
    m.skill("home/.aside/u/2/skills/user/two-skill");
    m.skill("home/.aside/u/2/agents/researcher/skills/deep");

    // Absent accounts.json defaults to account 0.
    assert_eq!(m.names("aside"), ["zero-skill"]);

    // accounts.json that omits currentAccountId defaults to account 0.
    m.write("home/.aside/accounts.json", r#"{"accounts":[]}"#);
    assert_eq!(m.names("aside"), ["zero-skill"]);

    // Configured asideAccount in provider-instances.json overrides accounts.json.
    for selector in ["u2", "u2:work", "2"] {
        m.write(
            "data/provider-instances.json",
            &serde_json::json!([{
                "instanceId": "aside",
                "driver": "aside",
                "enabled": true,
                "config": { "asideAccount": selector }
            }])
            .to_string(),
        );
        let listed = m.list("aside");
        let names: Vec<_> = listed.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["two-skill", "deep"], "selector={selector}");
        assert_eq!(listed[1].plugin_name.as_deref(), Some("researcher"));
    }

    // Invalid configured asideAccount fails closed instead of falling back.
    for bad in ["../u/2", "u-1", "invalid"] {
        m.write(
            "data/provider-instances.json",
            &serde_json::json!([{
                "instanceId": "aside",
                "driver": "aside",
                "enabled": true,
                "config": { "asideAccount": bad }
            }])
            .to_string(),
        );
        assert!(m.names("aside").is_empty(), "bad selector={bad}");
    }

    // "default" falls back to accounts.json / 0.
    m.write(
        "data/provider-instances.json",
        &serde_json::json!([{
            "instanceId": "aside",
            "driver": "aside",
            "enabled": true,
            "config": { "asideAccount": "default" }
        }])
        .to_string(),
    );
    assert_eq!(m.names("aside"), ["zero-skill"]);

    // Secondary Aside instance does not hijack the default "aside" instance's account.
    m.write(
        "data/provider-instances.json",
        &serde_json::json!([
            { "instanceId": "aside", "driver": "aside", "enabled": true, "config": {} },
            { "instanceId": "aside-work", "driver": "aside", "enabled": true, "config": { "asideAccount": "u2" } }
        ])
        .to_string(),
    );
    assert_eq!(m.names("aside"), ["zero-skill"]);

    // When apiToken is configured on the Aside instance, asideAccount is ignored (matching aside-acp).
    m.write(
        "data/provider-instances.json",
        &serde_json::json!([{
            "instanceId": "aside",
            "driver": "aside",
            "enabled": true,
            "config": { "asideAccount": "u2" },
            "secretConfig": ["apiToken"]
        }])
        .to_string(),
    );
    assert_eq!(m.names("aside"), ["zero-skill"]);

    // Non-string asideAccount and malformed provider-instances.json fail closed.
    m.write(
        "data/provider-instances.json",
        &serde_json::json!([{
            "instanceId": "aside",
            "driver": "aside",
            "enabled": true,
            "config": { "asideAccount": 2 }
        }])
        .to_string(),
    );
    assert!(m.names("aside").is_empty());

    m.write("data/provider-instances.json", "{ not valid json");
    assert!(m.names("aside").is_empty());

    // Intra-aside_home symlink crossing account boundaries (u/3 -> u/2) is rejected.
    #[cfg(unix)]
    {
        m.write(
            "data/provider-instances.json",
            &serde_json::json!([{
                "instanceId": "aside",
                "driver": "aside",
                "enabled": true,
                "config": { "asideAccount": "u3" }
            }])
            .to_string(),
        );
        std::os::unix::fs::symlink(m.path("home/.aside/u/2"), m.path("home/.aside/u/3")).unwrap();
        assert!(m.names("aside").is_empty());
    }
}

#[test]
fn aside_native_exclusion_skips_double_injection_while_injecting_non_aside_skills() {
    let m = Machine::new();
    m.skill("home/.aside/u/0/skills/user/deep-research");
    m.skill("home/.aside/u/0/skills/builtin/shipped-only");
    m.skill("home/.aside/u/0/agents/writer/skills/draft");
    m.skill("ws/.agents/skills/ws-skill");
    m.skill("data/skills/notes");
    m.skill("home/.codex/skills/codex-only");
    m.skill("home/.claude/skills/claude-only");
    m.skill("home/.gemini/config/skills/gemini-only");

    // Non-Aside drivers never see Aside's shipped builtin folder.
    for other in ["codex", "claudeAgent", "antigravity"] {
        assert!(
            !m.names(other).iter().any(|n| n == "shipped-only"),
            "{other} leaked aside builtin"
        );
    }

    let (ws, home) = (m.path("ws"), m.path("home"));
    let roots = discover_skill_roots_for_driver(
        &m.path("data"),
        Some(&ws),
        Some(&home),
        skill_source_for_driver("aside"),
        true,
    );
    let ctx = TurnSkillContext {
        discovered_roots: &roots,
        workspace_boundary: Some(&ws),
        ..TurnSkillContext::default()
    };
    let text = "Use $deep-research $writer:draft $ws-skill $goat:notes $codex-only $claude-only $gemini-only";
    let excluded = vec!["deep-research".to_owned(), "writer:draft".to_owned()];
    let prefix = m
        .skills
        .turn_skill_prefix_excluding(text, &ctx, |_| false, &excluded);

    // Aside-native skills excluded -> zero double-injection.
    assert!(!prefix.contains("name=\"deep-research\""), "{prefix}");
    assert!(!prefix.contains("name=\"writer:draft\""), "{prefix}");
    // Non-Aside skills (Workspace/GOAT/Codex/Claude/Antigravity) still inject normally.
    for expected in [
        "BODY ws/.agents/skills/ws-skill",
        "BODY data/skills/notes",
        "BODY home/.codex/skills/codex-only",
        "BODY home/.claude/skills/claude-only",
        "BODY home/.gemini/config/skills/gemini-only",
    ] {
        assert!(prefix.contains(expected), "missing {expected}: {prefix}");
    }
}

#[test]
fn a_skills_json_registers_more_folders_with_its_filters() {
    let m = Machine::new();
    m.skill("shelf/one");
    m.skill("shelf/two");
    m.skill("lone");
    m.write(
        "home/.gemini/config/skills.json",
        &serde_json::json!({ "entries": [
            { "path": m.path("shelf"), "exclude": ["two"] },
            { "path": m.path("lone") },
        ]})
        .to_string(),
    );
    assert_eq!(m.names("antigravity"), ["one", "lone"]);
    assert!(!m.turn("antigravity", "$two", &[]).contains("BODY"));
    // Sessions may read the folders they are given: one skill never opens the folder it lies in.
    let home = m.path("home");
    let roots = discover_skill_roots(&m.path("data"), None, Some(&home), true);
    assert_eq!(roots, [m.path("shelf"), m.path("lone")]);
    // A workspace registers folders of its own only.
    m.write(
        "ws/.agents/skills.json",
        &serde_json::json!({ "entries": [
            { "path": m.path("shelf") }, { "path": "../shelf" }, { "path": "ok" },
        ]})
        .to_string(),
    );
    m.skill("ws/ok/inside");
    assert_eq!(m.names("antigravity"), ["inside", "one", "lone"]);
}

#[cfg(unix)]
mod hostile {
    use super::*;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::symlink;
    use std::time::Duration;

    fn pipe(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: a valid, NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    }

    #[test]
    fn a_pipe_in_place_of_any_file_does_not_stop_a_listing() {
        let m = Machine::new();
        m.skill("home/.codex/skills/fine");
        for file in [
            "home/.codex/config.toml",
            "home/.claude/settings.json",
            "home/.claude/plugins/installed_plugins.json",
            "home/.claude/plugins/known_marketplaces.json",
            "home/.gemini/config/skills.json",
            "home/.grok/config.toml",
            "home/.aside/accounts.json",
            "home/.kimi-code/plugins/installed.json",
            "home/.codex/skills/pipe/SKILL.md",
            "ws/.agents/plugins/marketplace.json",
            "ws/.agents/skills.json",
        ] {
            pipe(&m.path(file));
        }
        let (done, listed) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(m.names("codex")));
        let listed = listed.recv_timeout(Duration::from_secs(20));
        assert_eq!(listed.expect("the listing ends"), ["fine"]);
    }

    #[test]
    fn a_config_over_the_limit_is_ignored_whole() {
        let m = Machine::new();
        m.skill("home/.codex/plugins/cache/mp/tools/1.0.0/skills/loop");
        let config = "[plugins.\"tools@mp\"]\nenabled = true\n";
        m.write("home/.codex/config.toml", config);
        assert_eq!(m.names("codex"), ["loop"]);
        let padded = format!("{config}#{}\n", "x".repeat(1024 * 1024));
        m.write("home/.codex/config.toml", &padded);
        assert!(m.names("codex").is_empty());
    }

    #[test]
    fn links_out_of_a_confined_root_give_nothing() {
        let m = Machine::new();
        m.skill("outside/skills/leak");
        m.skill("home/.aside/u/0/skills/builtin/shipped");
        m.write("home/.aside/accounts.json", r#"{"currentAccountId":0}"#);
        fs::create_dir_all(m.path("home/.aside/u/0/skills/user")).unwrap();
        fs::create_dir_all(m.path("home/.aside/u/0/agents")).unwrap();
        fs::create_dir_all(m.path("ws/.agents/plugins/p")).unwrap();
        fs::create_dir_all(m.path("ws/.grok")).unwrap();
        m.write(
            "ws/.agents/plugins/p/plugin.json",
            r#"{"skills":["./linked","../../../../outside/skills"]}"#,
        );
        fs::create_dir_all(m.path("home/.cursor/skills-cursor")).unwrap();
        m.skill("home/.cursor/skills-cursor/vendor");
        for (target, link) in [
            ("outside", "home/.aside/u/0/agents/evil"),
            (
                "home/.aside/u/0/skills/builtin",
                "home/.aside/u/0/agents/sneaky/skills",
            ),
            (
                "outside/skills/leak",
                "home/.aside/u/0/agents/good/skills/escaped",
            ),
            (
                "outside/skills/leak/SKILL.md",
                "home/.aside/u/0/agents/good/skills/escaped-file/SKILL.md",
            ),
            (
                "home/.aside/u/0/skills/builtin/shipped",
                "home/.aside/u/0/skills/user/shipped",
            ),
            ("outside/skills", "ws/.agents/plugins/p/linked"),
            ("outside/skills", "ws/.grok/skills"),
            ("home/.cursor/skills-cursor", "home/.cursor/skills"),
        ] {
            if let Some(parent) = m.path(link).parent() {
                fs::create_dir_all(parent).unwrap();
            }
            symlink(m.path(target), m.path(link)).unwrap();
        }
        for driver in ["aside", "antigravity", "grok", "codex"] {
            assert!(
                m.names(driver).is_empty(),
                "{driver}: {:?}",
                m.names(driver)
            );
        }
        let roots = discover_skill_roots(&m.path("data"), Some(&m.path("ws")), None, true);
        assert!(roots.is_empty(), "sessions get no such folder: {roots:?}");
    }

    #[test]
    fn a_link_cycle_ends() {
        let m = Machine::new();
        m.skill("home/.pi/agent/skills/group/real");
        symlink(
            m.path("home/.pi/agent/skills"),
            m.path("home/.pi/agent/skills/group/loop"),
        )
        .unwrap();
        assert_eq!(m.names("pi"), ["real"]);
    }
}

#[test]
fn folders_of_harnesses_that_are_not_installed_are_neither_kept_nor_watched() {
    let m = Machine::new();
    fs::create_dir_all(m.path("ws/.git")).unwrap();
    for driver in ["codex", "claudeAgent", "pi", "grok", "antigravity"] {
        for n in 0..8 {
            let cwd = m.path(&format!("ws/{n}/deep"));
            fs::create_dir_all(&cwd).unwrap();
            m.list_in(driver, Some(&cwd));
        }
    }
    let keys = m.skills.catalog.kept.keys();
    let home = m.path("home");
    // Per workspace the shared folders and the active harness' own; the rest is looked for again.
    assert!(keys.len() <= 100, "{} roots", keys.len());
    let foreign = [
        ".omp",
        ".kimi-code",
        ".copilot",
        ".fx",
        ".omo",
        ".cursor",
        ".aside",
    ];
    for key in &keys {
        let Ok(rest) = key.path.strip_prefix(&home) else {
            continue;
        };
        assert!(!foreign.iter().any(|f| rest.starts_with(f)), "{rest:?}");
    }
}
