//! Which plugins are on, which version counts, and where their skills are.

use std::fs;

use super::*;

fn discover_codex_plugin_roots(home: &Path) -> Vec<DiscoveredSkillRoot> {
    plugin_roots("codex", &Places::of(home), None, &[])
}

fn discover_claude_plugin_roots(home: &Path, cwd: Option<&Path>) -> Vec<DiscoveredSkillRoot> {
    plugin_roots("claude", &Places::of(home), cwd, &[])
}

fn write_file(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, body).unwrap();
}

#[test]
fn validates_plugin_components_and_compares_versions_deterministically() {
    assert!(is_valid_plugin_component("codexclaw"));
    assert!(is_valid_plugin_component("my.plugin_1-beta"));
    for bad in [
        "",
        ".",
        "..",
        "a..b",
        "a/b",
        "a\\b",
        "bad\0null",
        "bad\nline",
        "has space",
    ] {
        assert!(
            !is_valid_plugin_component(bad),
            "expected invalid component for {bad:?}"
        );
    }

    let mut versions = vec![
        "0.9.0",
        "1.2.0",
        "1.10.0",
        "1.2.0-rc1",
        "1.2.0-beta",
        "1.2.1",
        "2.0.0+build1",
        "2.0.0+build2",
    ];
    versions.sort_by(|a, b| compare_versions(b, a));
    assert_eq!(
        versions,
        vec![
            "2.0.0+build2",
            "2.0.0+build1",
            "1.10.0",
            "1.2.1",
            "1.2.0",
            "1.2.0-rc1",
            "1.2.0-beta",
            "0.9.0",
        ]
    );
}

#[test]
fn codex_plugin_discovery_picks_latest_version_supports_fallback_and_ignores_disabled_or_bad_toml()
{
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();

    // Malformed TOML degrades cleanly.
    write_file(&home.join(".codex/config.toml"), "not = [valid toml");
    assert!(discover_codex_plugin_roots(home).is_empty());

    // Set up cached plugin with multiple versions + disabled plugin + local marketplace fallback.
    let local_mp = tmp.path().join("local-marketplace");
    write_file(
        &local_mp.join("plugins/local-tool/skills/helper/SKILL.md"),
        "---\nname: local-helper\n---\nLOCAL_BODY",
    );

    write_file(
        &home.join(".codex/plugins/cache/codexclaw/codexclaw/0.9.0/skills/loop/SKILL.md"),
        "OLD",
    );
    write_file(
        &home.join(".codex/plugins/cache/codexclaw/codexclaw/1.10.0/skills/loop/SKILL.md"),
        "LATEST",
    );
    write_file(
        &home.join(".codex/plugins/cache/codexclaw/codexclaw/1.2.0/skills/loop/SKILL.md"),
        "MIDDLE",
    );
    write_file(
        &home.join(".codex/plugins/cache/other/disabled-plug/1.0.0/skills/nope/SKILL.md"),
        "DISABLED",
    );

    let config = format!(
        r#"
[plugins."codexclaw@codexclaw"]
enabled = true

[plugins."disabled-plug@other"]
enabled = false

[plugins."local-tool@local-mp"]
enabled = true

[plugins."../escape@bad"]
enabled = true

[marketplaces.local-mp]
source = "{}"
"#,
        local_mp.to_string_lossy().replace('\\', "\\\\")
    );
    write_file(&home.join(".codex/config.toml"), &config);

    let roots = discover_codex_plugin_roots(home);
    assert_eq!(roots.len(), 2, "roots: {roots:?}");
    assert_eq!(roots[0].plugin_name.as_deref(), Some("codexclaw"));
    assert_eq!(roots[0].source, SkillSource::Codex);
    assert!(
        roots[0].path.ends_with("1.10.0/skills"),
        "expected latest version 1.10.0, got {:?}",
        roots[0].path
    );
    assert_eq!(roots[1].plugin_name.as_deref(), Some("local-tool"));
    assert_eq!(roots[1].source, SkillSource::Codex);
    assert!(roots[1].path.ends_with("plugins/local-tool/skills"));
}

#[cfg(unix)]
#[test]
fn codex_and_claude_plugin_discovery_reject_symlink_escapes() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let outside = tmp.path().join("outside");
    write_file(&outside.join("skills/leak/SKILL.md"), "SECRET");

    // Codex: version directory symlinked outside plugins/cache.
    let codex_plugin_dir = home.join(".codex/plugins/cache/mp/escaped");
    fs::create_dir_all(&codex_plugin_dir).unwrap();
    symlink(&outside, codex_plugin_dir.join("1.0.0")).unwrap();
    write_file(
        &home.join(".codex/config.toml"),
        "[plugins.\"escaped@mp\"]\nenabled = true\n",
    );
    assert!(discover_codex_plugin_roots(&home).is_empty());

    // Claude: installPath/skills symlinked outside installPath.
    let install_dir = home.join(".claude/plugins/cache/mp/escaped/1.0.0");
    fs::create_dir_all(&install_dir).unwrap();
    symlink(outside.join("skills"), install_dir.join("skills")).unwrap();
    write_file(
        &home.join(".claude/settings.json"),
        r#"{"enabledPlugins": {"escaped@mp": true}}"#,
    );
    let installed_json = serde_json::json!({
        "version": 2,
        "plugins": {
            "escaped@mp": [{
                "installPath": install_dir.to_string_lossy(),
                "scope": "user",
                "version": "1.0.0"
            }]
        }
    });
    write_file(
        &home.join(".claude/plugins/installed_plugins.json"),
        &installed_json.to_string(),
    );
    assert!(discover_claude_plugin_roots(&home, None).is_empty());
}

#[test]
fn claude_plugin_discovery_handles_v2_v1_enabled_project_scope_and_cache_fallback() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let project_a = tmp.path().join("proj-a");
    let project_b = tmp.path().join("proj-b");
    fs::create_dir_all(&project_a).unwrap();
    fs::create_dir_all(&project_b).unwrap();

    let user_install = home.join(".claude/plugins/cache/mp/user-plug/1.0.0");
    let proj_install = home.join(".claude/plugins/cache/mp/proj-plug/1.0.0");
    let disabled_install = home.join(".claude/plugins/cache/mp/off-plug/1.0.0");
    let fallback_install = home.join(".claude/plugins/cache/mp/cache-only/2.1.0");
    write_file(
        &user_install.join("skills/u-skill/SKILL.md"),
        "---\nname: u-skill\n---\nUSER",
    );
    write_file(
        &proj_install.join("skills/p-skill/SKILL.md"),
        "---\nname: p-skill\n---\nPROJ",
    );
    write_file(
        &disabled_install.join("skills/off/SKILL.md"),
        "---\nname: off\n---\nOFF",
    );
    write_file(
        &fallback_install.join("skills/fb/SKILL.md"),
        "---\nname: fb\n---\nFB",
    );

    write_file(
        &home.join(".claude/settings.json"),
        r#"{
            "enabledPlugins": {
                "user-plug@mp": true,
                "proj-plug@mp": true,
                "off-plug@mp": false,
                "cache-only@mp": true
            }
        }"#,
    );
    let installed_v2 = serde_json::json!({
        "version": 2,
        "plugins": {
            "user-plug@mp": [{
                "installPath": user_install.to_string_lossy(),
                "scope": "user",
                "version": "1.0.0"
            }],
            "proj-plug@mp": [{
                "installPath": proj_install.to_string_lossy(),
                "scope": "project",
                "projectPath": project_a.to_string_lossy(),
                "version": "1.0.0"
            }],
            "off-plug@mp": [{
                "installPath": disabled_install.to_string_lossy(),
                "scope": "user",
                "version": "1.0.0"
            }]
        }
    });
    write_file(
        &home.join(".claude/plugins/installed_plugins.json"),
        &installed_v2.to_string(),
    );

    // Matching cwd includes project-scoped plugin + user + cache fallback (excludes disabled).
    let roots_a = discover_claude_plugin_roots(&home, Some(&project_a));
    let names_a: Vec<Option<&str>> = roots_a.iter().map(|r| r.plugin_name.as_deref()).collect();
    assert_eq!(
        names_a,
        vec![Some("proj-plug"), Some("user-plug"), Some("cache-only")]
    );

    // Non-matching cwd excludes project-scoped plugin.
    let roots_b = discover_claude_plugin_roots(&home, Some(&project_b));
    let names_b: Vec<Option<&str>> = roots_b.iter().map(|r| r.plugin_name.as_deref()).collect();
    assert_eq!(names_b, vec![Some("user-plug"), Some("cache-only")]);

    // v1 format without enabledPlugins in settings.json includes installed entries.
    fs::remove_file(home.join(".claude/settings.json")).unwrap();
    let installed_v1 = serde_json::json!({
        "user-plug@mp": {
            "installPath": user_install.to_string_lossy()
        }
    });
    write_file(
        &home.join(".claude/plugins/installed_plugins.json"),
        &installed_v1.to_string(),
    );
    let roots_v1 = discover_claude_plugin_roots(&home, None);
    assert_eq!(roots_v1.len(), 1);
    assert_eq!(roots_v1[0].plugin_name.as_deref(), Some("user-plug"));
}

#[test]
fn claude_plugin_discovery_scopes_local_resolves_relative_against_cwd_and_picks_first_version() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let project_a = tmp.path().join("proj-a");
    let project_b = tmp.path().join("proj-b");
    fs::create_dir_all(&project_a).unwrap();
    fs::create_dir_all(&project_b).unwrap();

    // Local-scoped relative install inside project_a.
    write_file(
        &project_a.join(".claude/local-plug/skills/local-skill/SKILL.md"),
        "---\nname: local-skill\n---\nLOCAL",
    );

    // Two versions of a user plugin: only the highest valid version should be returned.
    let v1_install = tmp.path().join("multi-v1");
    let v2_install = tmp.path().join("multi-v2");
    write_file(
        &v1_install.join("skills/s/SKILL.md"),
        "---\nname: s\n---\nOLD",
    );
    write_file(
        &v2_install.join("skills/s/SKILL.md"),
        "---\nname: s\n---\nNEW",
    );

    write_file(
        &home.join(".claude/settings.json"),
        r#"{"enabledPlugins": {"local-plug@mp": true, "multi@mp": true}}"#,
    );
    let installed = serde_json::json!({
        "version": 2,
        "plugins": {
            "local-plug@mp": [{
                "installPath": ".claude/local-plug",
                "scope": "local",
                "projectPath": project_a.to_string_lossy(),
                "version": "1.0.0"
            }],
            "multi@mp": [
                {
                    "installPath": v1_install.to_string_lossy(),
                    "scope": "user",
                    "version": "1.0.0"
                },
                {
                    "installPath": v2_install.to_string_lossy(),
                    "scope": "user",
                    "version": "2.0.0"
                }
            ]
        }
    });
    write_file(
        &home.join(".claude/plugins/installed_plugins.json"),
        &installed.to_string(),
    );

    let roots_a = discover_claude_plugin_roots(&home, Some(&project_a));
    assert_eq!(roots_a.len(), 2);
    assert_eq!(roots_a[0].plugin_name.as_deref(), Some("local-plug"));
    assert_eq!(roots_a[1].plugin_name.as_deref(), Some("multi"));
    assert_eq!(roots_a[1].path, v2_install.join("skills"));

    // Non-matching project_b excludes local-scoped plugin, keeps only v2 of multi.
    let roots_b = discover_claude_plugin_roots(&home, Some(&project_b));
    assert_eq!(roots_b.len(), 1);
    assert_eq!(roots_b[0].plugin_name.as_deref(), Some("multi"));
    assert_eq!(roots_b[0].path, v2_install.join("skills"));
}

use super::super::discover_skill_roots;
use super::super::harness_tests::Machine;

fn plugin_names(m: &Machine, driver: &str) -> Vec<String> {
    let listed = m.list(driver).into_iter();
    listed
        .map(|s| format!("{}:{}", s.plugin_name.unwrap_or_default(), s.name))
        .collect()
}

#[test]
fn a_manifest_adds_skill_folders_and_single_skills_and_can_switch_the_plugin_off() {
    let m = Machine::new();
    let base = "home/.gemini/config/plugins";
    m.write(
        &format!("{base}/tools/plugin.json"),
        r#"{ // the plugin's own name wins over its folder's
            "name": "kit", "skills": ["./more", "solo/one", "../off/skills", "/etc", "gone"], }"#,
    );
    m.skill(&format!("{base}/tools/skills/first"));
    m.skill(&format!("{base}/tools/more/second"));
    m.skill(&format!("{base}/tools/solo/one"));
    m.skill(&format!("{base}/tools/solo/unlisted"));
    m.write(&format!("{base}/off/plugin.json"), r#"{"disabled": true}"#);
    m.skill(&format!("{base}/off/skills/never"));
    m.write(
        &format!("{base}/one/plugin.json"),
        r#"{"skills": "./only"}"#,
    );
    m.skill(&format!("{base}/one/only/third"));
    // Without a manifest it is no Antigravity plugin.
    m.skill(&format!("{base}/loose/skills/never"));
    assert_eq!(
        plugin_names(&m, "antigravity"),
        ["one:third", "kit:first", "kit:second", "kit:one"]
    );
}

#[test]
fn groks_disabled_list_beats_its_enabled_list() {
    let m = Machine::new();
    for (folder, skill) in [
        ("home/.grok/plugins/own", "a"),
        ("home/.grok/installed-plugins/market/shop", "b"),
        ("home/.grok/installed-plugins/direct", "c"),
        ("ws/.grok/plugins/repo", "d"),
    ] {
        m.write(&format!("{folder}/plugin.json"), "{}");
        m.skill(&format!("{folder}/skills/{skill}"));
    }
    let names = |config: &str| {
        m.write("home/.grok/config.toml", config);
        plugin_names(&m, "grok")
    };
    assert_eq!(names(""), ["repo:d", "own:a", "direct:c", "shop:b"]);
    assert_eq!(
        names(
            "[plugins]\nenabled = [\"own\", \"shop@market\", \"repo\"]\ndisabled = [\"own\", \"repo\"]"
        ),
        ["shop:b"]
    );
    assert_eq!(
        names("[plugins]\ndisabled = [\"shop\"]"),
        ["repo:d", "own:a", "direct:c"]
    );
}

#[test]
fn copilot_and_kimi_plugins_are_listed_unless_switched_off() {
    let m = Machine::new();
    for name in ["on", "off"] {
        m.skill(&format!(
            "home/.copilot/installed-plugins/market/{name}/skills/{name}-skill"
        ));
        m.skill(&format!("elsewhere/{name}/skills/{name}-skill"));
    }
    m.write(
        "home/.copilot/settings.json",
        r#"{"enabledPlugins": {"off@market": false}}"#,
    );
    assert_eq!(plugin_names(&m, "acpRegistry:copilot"), ["on:on-skill"]);

    let m2 = Machine::new();
    m2.skill("home/.kimi-code/plugins/kept/skills/inside");
    m2.skill("elsewhere/skills/outside");
    let list = |plugins: serde_json::Value| {
        let file = serde_json::json!({ "plugins": plugins }).to_string();
        m2.write("home/.kimi-code/plugins/installed.json", &file);
        plugin_names(&m2, "acpRegistry:kimi")
    };
    let root = m2.path("elsewhere");
    assert_eq!(
        list(serde_json::json!([
            { "id": "far", "root": root, "enabled": true },
            { "id": "near", "root": "kept" },
            { "id": "up", "root": "../../../elsewhere" },
        ])),
        ["far:outside", "near:inside"]
    );
    assert_eq!(
        list(
            serde_json::json!({ "far": { "root": root, "enabled": false }, "near": { "path": "kept" } })
        ),
        ["near:inside"]
    );
}

#[test]
fn a_switched_on_plugin_is_found_through_the_marketplace_that_lists_it() {
    let m = Machine::new();
    m.write(
        "home/.codex/config.toml",
        "[plugins.\"kit@mine\"]\nenabled = true\n",
    );
    let market = |source: &str| {
        let list = format!(r#"{{"name":"mine","plugins":[{{"name":"kit","source":{source}}}]}}"#);
        m.write("home/.agents/plugins/marketplace.json", &list);
    };
    m.skill("home/tools/kit/skills/loop");
    market(r#"{"source":"local","path":"./tools/kit"}"#);
    assert_eq!(plugin_names(&m, "codex"), ["kit:loop"]);
    for elsewhere in [
        r#"{"source":"url","path":"./tools/kit"}"#,
        r#""../home/tools/kit""#,
    ] {
        market(elsewhere);
        assert!(plugin_names(&m, "codex").is_empty(), "{elsewhere}");
    }

    m.write(
        "home/.claude/settings.json",
        r#"{"enabledPlugins": {"shop@known": true}}"#,
    );
    let known = serde_json::json!({ "known": { "installLocation": m.path("market") } });
    m.write(
        "home/.claude/plugins/known_marketplaces.json",
        &known.to_string(),
    );
    m.write(
        "market/.claude-plugin/marketplace.json",
        r#"{"name":"known","metadata":{"pluginRoot":"./plugins"},"plugins":[{"name":"shop","source":"shop"}]}"#,
    );
    m.skill("market/plugins/shop/skills/buy");
    assert_eq!(plugin_names(&m, "claude"), ["shop:buy"]);
}

#[test]
fn an_install_for_a_project_counts_in_its_worktrees_and_not_in_a_folder_that_claims_to_be_one() {
    let m = Machine::new();
    m.write(
        "home/.claude/settings.json",
        r#"{"enabledPlugins": {"kit@mp": true}}"#,
    );
    m.skill("installs/kit/skills/loop");
    let installed = serde_json::json!({ "version": 2, "plugins": { "kit@mp": [{
        "installPath": m.path("installs/kit"), "scope": "project", "projectPath": m.path("main"),
    }]}});
    m.write(
        "home/.claude/plugins/installed_plugins.json",
        &installed.to_string(),
    );
    let record = m.path("main/.git/worktrees/tree");
    fs::create_dir_all(&record).unwrap();
    m.write("main/.git/worktrees/tree/commondir", "../..\n");
    let link = format!("gitdir: {}\n", record.display());
    m.write("tree/.git", &link);
    m.write(
        "main/.git/worktrees/tree/gitdir",
        &format!("{}\n", m.path("tree/.git").display()),
    );
    m.write("forged/.git", &link);
    let names = |folder: &str| -> Vec<String> {
        let listed = m.list_in("claude", Some(&m.path(folder))).into_iter();
        listed.map(|s| s.name).collect()
    };
    assert_eq!(names("main"), ["loop"]);
    assert_eq!(names("tree"), ["loop"]);
    assert!(names("forged").is_empty());
    assert!(names("ws").is_empty());
}

#[test]
fn a_plugin_name_two_plugins_share_lists_only_what_it_loads() {
    let m = Machine::new();
    for base in ["ws/.agents/plugins/p", "home/.gemini/config/plugins/p"] {
        m.write(&format!("{base}/plugin.json"), "{}");
        m.skill(&format!("{base}/skills/foo"));
    }
    m.skill("home/.gemini/config/plugins/p/skills/bar");
    let listed = m.list("antigravity");
    let names: Vec<_> = listed.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        ["foo", "bar"],
        "the second foo has no name of its own"
    );
    for skill in listed {
        for name in std::iter::once(&skill.name).chain(skill.aliases.iter().flatten()) {
            let turn = m.turn("antigravity", &format!("${name}"), &[]);
            let path = format!("path=\"{}\"", skill.path);
            assert!(turn.contains(&path), "{name} is not {path}: {turn}");
        }
    }
}

#[test]
fn a_switch_of_the_wrong_type_switches_nothing_on() {
    let m = Machine::new();
    m.skill("home/.grok/plugins/g/skills/grok-one");
    m.skill("home/.copilot/installed-plugins/c/skills/copilot-one");
    m.write(
        "home/.gemini/config/plugins/a/plugin.json",
        r#"{"disabled": "true"}"#,
    );
    m.skill("home/.gemini/config/plugins/a/skills/gemini-one");
    m.skill("home/.kimi-code/plugins/k/skills/kimi-one");
    m.write(
        "home/.kimi-code/plugins/installed.json",
        r#"{"plugins": [{"id": "k", "root": "k", "enabled": "false"}]}"#,
    );
    for config in ["disabled = \"g\"", "enabled = \"other\"", "disabled = [1]"] {
        m.write("home/.grok/config.toml", &format!("[plugins]\n{config}\n"));
        assert!(
            plugin_names(&m, "grok").iter().all(|n| n != "g:grok-one"),
            "{config}"
        );
    }
    for settings in [
        r#"{"enabledPlugins": {"c": "false"}}"#,
        r#"{"enabledPlugins": ["c"]}"#,
    ] {
        m.write("home/.copilot/settings.json", settings);
        assert!(plugin_names(&m, "codex").is_empty(), "{settings}");
    }
}

#[cfg(unix)]
#[test]
fn a_manifest_that_cannot_be_reached_switches_its_plugin_off() {
    use std::os::unix::fs::symlink;
    let m = Machine::new();
    let plugin = "home/.copilot/installed-plugins/market/p";
    m.skill(&format!("{plugin}/skills/one"));
    assert_eq!(plugin_names(&m, "codex"), ["p:one"]);
    // The system cannot say what is behind a link to itself, nor in a folder it may not enter.
    let folder = m.path(&format!("{plugin}/.claude-plugin"));
    symlink(&folder, &folder).unwrap();
    assert!(plugin_names(&m, "codex").is_empty());
}

#[test]
fn no_plugin_opens_the_home_folder_or_one_above_it() {
    let m = Machine::new();
    // A skill in the home folder itself, and the home folder in a plugin.
    m.skill("home/stray");
    m.write(
        "plugin.json",
        r#"{"name": "wide", "skills": ["./home", "."]}"#,
    );
    let installed = serde_json::json!({ "plugins": { "wide@mp": [
        { "installPath": m.path(""), "scope": "user" },
    ]}});
    m.write(
        "home/.claude/plugins/installed_plugins.json",
        &installed.to_string(),
    );
    let home = m.path("home");
    let roots = discover_skill_roots(&m.path("data"), None, Some(&home), true);
    assert!(roots.is_empty(), "{roots:?}");
    assert!(m.names("claude").is_empty());
}
