// Root discovery, plugin and path-compression cases of `skills::tests`, `include!`d by
// `tests.rs` so every test keeps its `skills::tests::*` path.

#[test]
fn cwd_equal_to_home_dir_preserves_user_global_sources_and_precedence() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let fake_home = tmp.path().join("home");

    write_skill(
        &fake_home.join(".gemini/config/skills"),
        "cxc-loop",
        "---\nname: cxc-loop\n---\nFROM_ANTIGRAVITY",
    );
    write_skill(
        &fake_home.join(".codex/skills"),
        "cxc-loop",
        "---\nname: cxc-loop\n---\nFROM_CODEX",
    );
    write_skill(
        &fake_home.join(".agents/skills"),
        "agents-skill",
        "---\nname: agents-skill\n---\nFROM_AGENTS",
    );

    let skills = GlobalSkills::for_data_dir(&data_dir);
    let inv = skills.list_unified(&SkillListOptions {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        cwd: Some(&fake_home),
        home_dir: Some(&fake_home),
        include_built_in: false,
    });
    let cxc_sources: Vec<Option<SkillSource>> = inv
        .skills
        .iter()
        .filter(|s| s.name == "cxc-loop")
        .map(|s| s.source)
        .collect();
    assert_eq!(
        cxc_sources,
        vec![Some(SkillSource::Antigravity), Some(SkillSource::Codex)]
    );
    let agents = inv
        .skills
        .iter()
        .find(|s| s.name == "agents-skill")
        .unwrap();
    assert_eq!(agents.source, Some(SkillSource::Agents));
}

#[test]
fn workspace_skill_overrides_builtin_in_both_list_and_send_path() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let ws = tmp.path().join("ws");
    write_skill(
        &ws.join(".agents/skills"),
        "goat-discipline",
        "---\nname: Custom Discipline\n---\nCUSTOM_WS_DISCIPLINE",
    );
    let skills = GlobalSkills::for_data_dir(&data_dir);
    let inv = skills.list_unified(&SkillListOptions {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        cwd: Some(&ws),
        home_dir: None,
        include_built_in: true,
    });
    let disc: Vec<_> = inv
        .skills
        .iter()
        .filter(|s| s.slug.as_deref() == Some("goat-discipline"))
        .collect();
    assert_eq!(disc.len(), 1);
    assert_eq!(disc[0].source, Some(SkillSource::Workspace));

    let search_roots = discover_skill_roots(&data_dir, Some(&ws), None, true);
    let ctx = TurnSkillContext {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        search_roots: &search_roots,
        discovered_roots: &[],
        workspace_boundary: Some(&ws),
        skill_scope: None,
    };
    let rendered = skills.prepare_turn_text("$goat-discipline", &ctx, |_| false);
    assert!(rendered.contains("CUSTOM_WS_DISCIPLINE"), "{rendered}");
}

#[test]
fn cross_harness_same_name_different_content_returns_both_distinct_rows() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let fake_home = tmp.path().join("home");

    write_skill(
        &fake_home.join(".gemini/config/skills"),
        "aside-jun",
        "---\nname: aside-jun\ndescription: Antigravity aside\n---\nANTIGRAVITY_ASIDE_BODY",
    );
    write_skill(
        &fake_home.join(".codex/skills"),
        "aside-jun",
        "---\nname: aside-jun\ndescription: Codex aside\n---\nCODEX_ASIDE_BODY",
    );

    let skills = GlobalSkills::for_data_dir(&data_dir);
    let inv = skills.list_unified(&SkillListOptions {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        cwd: None,
        home_dir: Some(&fake_home),
        include_built_in: false,
    });

    let matches: Vec<&GlobalSkillEntry> = inv
        .skills
        .iter()
        .filter(|s| s.slug.as_deref() == Some("aside-jun"))
        .collect();
    assert_eq!(matches.len(), 2, "expected both harness rows: {matches:?}");
    assert_eq!(matches[0].source, Some(SkillSource::Antigravity));
    assert_eq!(matches[1].source, Some(SkillSource::Codex));
    assert!(
        matches[0]
            .content_hash
            .as_ref()
            .is_some_and(|h| h.len() == 16)
    );
    assert!(
        matches[1]
            .content_hash
            .as_ref()
            .is_some_and(|h| h.len() == 16)
    );
    assert_ne!(matches[0].content_hash, matches[1].content_hash);
    assert_ne!(matches[0].realpath, matches[1].realpath);
    assert_eq!(matches[0].also_in, None);
    assert_eq!(matches[1].also_in, None);
}

#[test]
fn cross_harness_same_name_identical_content_collapses_with_also_in() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let fake_home = tmp.path().join("home");

    let shared_body = "---\nname: shared-tool\ndescription: Identical\n---\nSAME_BYTES";
    write_skill(
        &fake_home.join(".gemini/config/skills"),
        "shared-tool",
        shared_body,
    );
    write_skill(&fake_home.join(".codex/skills"), "shared-tool", shared_body);
    write_skill(
        &fake_home.join(".claude/skills"),
        "shared-tool",
        shared_body,
    );

    let skills = GlobalSkills::for_data_dir(&data_dir);
    let inv = skills.list_unified(&SkillListOptions {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        cwd: None,
        home_dir: Some(&fake_home),
        include_built_in: false,
    });

    assert_eq!(inv.skills.len(), 1, "expected collapse: {:?}", inv.skills);
    let entry = &inv.skills[0];
    assert_eq!(entry.source, Some(SkillSource::Antigravity));
    assert_eq!(
        entry.also_in.as_deref(),
        Some(&[SkillSource::Codex, SkillSource::Claude][..])
    );
}

#[cfg(unix)]
#[test]
fn symlinked_physical_duplicate_across_roots_collapses_with_also_in() {
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let fake_home = tmp.path().join("home");

    let canonical_target = tmp.path().join("shared-store/my-skill");
    fs::create_dir_all(&canonical_target).unwrap();
    fs::write(
        canonical_target.join("SKILL.md"),
        "---\nname: my-skill\n---\nSHARED_SYMLINK_BODY",
    )
    .unwrap();

    let ag_root = fake_home.join(".gemini/config/skills");
    let codex_root = fake_home.join(".codex/skills");
    fs::create_dir_all(&ag_root).unwrap();
    fs::create_dir_all(&codex_root).unwrap();
    symlink(&canonical_target, ag_root.join("my-skill")).unwrap();
    symlink(&canonical_target, codex_root.join("my-skill")).unwrap();

    let skills = GlobalSkills::for_data_dir(&data_dir);
    let inv = skills.list_unified(&SkillListOptions {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        cwd: None,
        home_dir: Some(&fake_home),
        include_built_in: false,
    });

    assert_eq!(
        inv.skills.len(),
        1,
        "expected single collapsed entry: {:?}",
        inv.skills
    );
    let entry = &inv.skills[0];
    assert_eq!(entry.source, Some(SkillSource::Antigravity));
    assert_eq!(entry.also_in.as_deref(), Some(&[SkillSource::Codex][..]));
    assert_eq!(
        entry.realpath.as_deref(),
        Some(
            fs::canonicalize(canonical_target.join("SKILL.md"))
                .unwrap()
                .to_string_lossy()
                .as_ref()
        )
    );
}

#[test]
fn list_unified_discovers_codex_plugin_frontmatter_slug_and_aliases() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let fake_home = tmp.path().join("home");

    // Codex config enabling codexclaw@codexclaw and disabling off@codexclaw.
    fs::create_dir_all(fake_home.join(".codex")).unwrap();
    fs::write(
        fake_home.join(".codex/config.toml"),
        r#"
[plugins."codexclaw@codexclaw"]
enabled = true

[plugins."off@codexclaw"]
enabled = false
"#,
    )
    .unwrap();

    // Older version vs latest version.
    write_skill(
        &fake_home.join(".codex/plugins/cache/codexclaw/codexclaw/0.9.0/skills"),
        "loop",
        "---\nname: cxc-loop\ndescription: Old loop\n---\nOLD_LOOP",
    );
    write_skill(
        &fake_home.join(".codex/plugins/cache/codexclaw/codexclaw/1.10.0/skills"),
        "loop",
        "---\nname: cxc-loop\ndescription: Latest loop\n---\nLATEST_LOOP",
    );
    write_skill(
        &fake_home.join(".codex/plugins/cache/codexclaw/off/1.0.0/skills"),
        "hidden",
        "---\nname: hidden\n---\nDISABLED_PLUGIN",
    );

    let skills = GlobalSkills::for_data_dir(&data_dir);
    let inv = skills.list_unified(&SkillListOptions {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        cwd: None,
        home_dir: Some(&fake_home),
        include_built_in: false,
    });

    assert_eq!(inv.skills.len(), 1, "skills: {:?}", inv.skills);
    let entry = &inv.skills[0];
    assert_eq!(entry.name, "cxc-loop");
    assert_eq!(entry.slug.as_deref(), Some("cxc-loop"));
    assert_eq!(entry.source, Some(SkillSource::Codex));
    assert_eq!(entry.plugin_name.as_deref(), Some("codexclaw"));
    assert_eq!(entry.description.as_deref(), Some("Latest loop"));
    let aliases = entry.aliases.as_deref().unwrap_or(&[]);
    assert!(aliases.contains(&"loop".to_owned()), "aliases: {aliases:?}");
    assert!(
        aliases.contains(&"codexclaw:cxc-loop".to_owned()),
        "aliases: {aliases:?}"
    );
    assert!(
        aliases.contains(&"codexclaw:loop".to_owned()),
        "aliases: {aliases:?}"
    );
}

#[test]
fn list_unified_discovers_claude_plugins_and_respects_project_scope() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let fake_home = tmp.path().join("home");
    let proj_a = tmp.path().join("proj-a");
    let proj_b = tmp.path().join("proj-b");
    fs::create_dir_all(&proj_a).unwrap();
    fs::create_dir_all(&proj_b).unwrap();

    let user_install = fake_home.join(".claude/plugins/cache/mp/superpowers/1.0.0");
    let proj_install = fake_home.join(".claude/plugins/cache/mp/proj-only/1.0.0");
    write_skill(
        &user_install.join("skills"),
        "plan",
        "---\nname: super-plan\n---\nSUPER_PLAN",
    );
    write_skill(
        &proj_install.join("skills"),
        "deploy",
        "---\nname: proj-deploy\n---\nPROJ_DEPLOY",
    );

    fs::create_dir_all(fake_home.join(".claude/plugins")).unwrap();
    fs::write(
        fake_home.join(".claude/settings.json"),
        r#"{"enabledPlugins": {"superpowers@mp": true, "proj-only@mp": true}}"#,
    )
    .unwrap();
    let installed = serde_json::json!({
        "version": 2,
        "plugins": {
            "superpowers@mp": [{
                "installPath": user_install.to_string_lossy(),
                "scope": "user",
                "version": "1.0.0"
            }],
            "proj-only@mp": [{
                "installPath": proj_install.to_string_lossy(),
                "scope": "project",
                "projectPath": proj_a.to_string_lossy(),
                "version": "1.0.0"
            }]
        }
    });
    fs::write(
        fake_home.join(".claude/plugins/installed_plugins.json"),
        installed.to_string(),
    )
    .unwrap();

    let skills = GlobalSkills::for_data_dir(&data_dir);
    let inv_a = skills.list_unified(&SkillListOptions {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        cwd: Some(&proj_a),
        home_dir: Some(&fake_home),
        include_built_in: false,
    });
    let slugs_a: Vec<&str> = inv_a
        .skills
        .iter()
        .filter_map(|s| s.slug.as_deref())
        .collect();
    assert!(slugs_a.contains(&"super-plan"), "{slugs_a:?}");
    assert!(slugs_a.contains(&"proj-deploy"), "{slugs_a:?}");

    let inv_b = skills.list_unified(&SkillListOptions {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        cwd: Some(&proj_b),
        home_dir: Some(&fake_home),
        include_built_in: false,
    });
    let slugs_b: Vec<&str> = inv_b
        .skills
        .iter()
        .filter_map(|s| s.slug.as_deref())
        .collect();
    assert_eq!(slugs_b, vec!["super-plan"]);
}

#[test]
fn active_harness_turn_resolution_prefers_active_harness_workspace_overrides_and_resolves_plugins()
{
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let ws = tmp.path().join("ws");
    let fake_home = tmp.path().join("home");
    fs::create_dir_all(&ws).unwrap();

    // Cross-harness same-name skill with different content.
    write_skill(
        &fake_home.join(".gemini/config/skills"),
        "aside-jun",
        "---\nname: aside-jun\n---\nANTIGRAVITY_ASIDE_JUN",
    );
    write_skill(
        &fake_home.join(".codex/skills"),
        "aside-jun",
        "---\nname: aside-jun\n---\nCODEX_ASIDE_JUN",
    );

    // Codex plugin `codexclaw` with `skills/loop/SKILL.md` declaring `name: cxc-loop`.
    fs::create_dir_all(fake_home.join(".codex")).unwrap();
    fs::write(
        fake_home.join(".codex/config.toml"),
        "[plugins.\"codexclaw@codexclaw\"]\nenabled = true\n",
    )
    .unwrap();
    write_skill(
        &fake_home.join(".codex/plugins/cache/codexclaw/codexclaw/1.2.0/skills"),
        "loop",
        "---\nname: cxc-loop\n---\nCODEXCLAW_PLUGIN_LOOP",
    );

    let skills = GlobalSkills::for_data_dir(&data_dir);

    // 1. Codex thread resolves Codex's aside-jun and Codex plugin's $cxc-loop / $codexclaw:cxc-loop.
    let codex_roots = discover_skill_roots_for_driver(
        &data_dir,
        Some(&ws),
        Some(&fake_home),
        skill_source_for_driver("codex"),
        true,
    );
    let codex_ctx = TurnSkillContext {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        search_roots: &[],
        discovered_roots: &codex_roots,
        workspace_boundary: Some(&ws),
        skill_scope: None,
    };
    let codex_aside = skills.prepare_turn_text("Use $aside-jun", &codex_ctx, |_| false);
    assert!(codex_aside.contains("CODEX_ASIDE_JUN"), "{codex_aside}");
    assert!(
        !codex_aside.contains("ANTIGRAVITY_ASIDE_JUN"),
        "{codex_aside}"
    );

    let codex_loop_plain = skills.prepare_turn_text("Run $cxc-loop", &codex_ctx, |_| false);
    assert!(
        codex_loop_plain.contains("CODEXCLAW_PLUGIN_LOOP"),
        "{codex_loop_plain}"
    );

    let codex_loop_qualified =
        skills.prepare_turn_text("Run $codexclaw:cxc-loop", &codex_ctx, |_| false);
    assert!(
        codex_loop_qualified.contains("CODEXCLAW_PLUGIN_LOOP"),
        "{codex_loop_qualified}"
    );

    let codex_loop_folder_qualified =
        skills.prepare_turn_text("Run $codexclaw:loop", &codex_ctx, |_| false);
    assert!(
        codex_loop_folder_qualified.contains("CODEXCLAW_PLUGIN_LOOP"),
        "{codex_loop_folder_qualified}"
    );

    // 2. Antigravity thread resolves Antigravity's aside-jun.
    let ag_roots = discover_skill_roots_for_driver(
        &data_dir,
        Some(&ws),
        Some(&fake_home),
        skill_source_for_driver("antigravity"),
        true,
    );
    let ag_ctx = TurnSkillContext {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        search_roots: &[],
        discovered_roots: &ag_roots,
        workspace_boundary: Some(&ws),
        skill_scope: None,
    };
    let ag_aside = skills.prepare_turn_text("Use $aside-jun", &ag_ctx, |_| false);
    assert!(ag_aside.contains("ANTIGRAVITY_ASIDE_JUN"), "{ag_aside}");
    assert!(!ag_aside.contains("CODEX_ASIDE_JUN"), "{ag_aside}");

    // 3. Workspace skill still overrides both Codex and Antigravity.
    write_skill(
        &ws.join(".agents/skills"),
        "aside-jun",
        "---\nname: aside-jun\n---\nWORKSPACE_ASIDE_JUN",
    );
    let codex_roots_ws = discover_skill_roots_for_driver(
        &data_dir,
        Some(&ws),
        Some(&fake_home),
        skill_source_for_driver("codex"),
        true,
    );
    let codex_ws_ctx = TurnSkillContext {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        search_roots: &[],
        discovered_roots: &codex_roots_ws,
        workspace_boundary: Some(&ws),
        skill_scope: None,
    };
    let ws_codex = skills.prepare_turn_text("Use $aside-jun", &codex_ws_ctx, |_| false);
    assert!(ws_codex.contains("WORKSPACE_ASIDE_JUN"), "{ws_codex}");
    assert!(!ws_codex.contains("CODEX_ASIDE_JUN"), "{ws_codex}");

    let ag_roots_ws = discover_skill_roots_for_driver(
        &data_dir,
        Some(&ws),
        Some(&fake_home),
        skill_source_for_driver("antigravity"),
        true,
    );
    let ag_ws_ctx = TurnSkillContext {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        search_roots: &[],
        discovered_roots: &ag_roots_ws,
        workspace_boundary: Some(&ws),
        skill_scope: None,
    };
    let ws_ag = skills.prepare_turn_text("Use $aside-jun", &ag_ws_ctx, |_| false);
    assert!(ws_ag.contains("WORKSPACE_ASIDE_JUN"), "{ws_ag}");
    assert!(!ws_ag.contains("ANTIGRAVITY_ASIDE_JUN"), "{ws_ag}");
}

#[test]
fn list_unified_preserves_distinct_same_harness_plugins_sharing_slug() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let home = tmp.path().join("home");
    fs::create_dir_all(home.join(".codex")).unwrap();
    fs::write(
        home.join(".codex/config.toml"),
        r#"
[plugins."alpha@mp"]
enabled = true

[plugins."beta@mp"]
enabled = true
"#,
    )
    .unwrap();
    write_skill(
        &home.join(".codex/plugins/cache/mp/alpha/1.0.0/skills"),
        "plan",
        "---\nname: plan\ndescription: Alpha plan\n---\nALPHA_PLAN_BODY",
    );
    write_skill(
        &home.join(".codex/plugins/cache/mp/beta/1.0.0/skills"),
        "plan",
        "---\nname: plan\ndescription: Beta plan\n---\nBETA_PLAN_BODY",
    );

    let skills = GlobalSkills::for_data_dir(&data_dir);
    let inv = skills.list_unified(&SkillListOptions {
        disabled_global_skills: &[],
        disabled_built_in_skills: &[],
        cwd: None,
        home_dir: Some(&home),
        include_built_in: false,
    });
    let plan_entries: Vec<&GlobalSkillEntry> = inv
        .skills
        .iter()
        .filter(|s| s.slug.as_deref() == Some("plan"))
        .collect();
    assert_eq!(plan_entries.len(), 2);
    let plugins: Vec<Option<&str>> = plan_entries
        .iter()
        .map(|e| e.plugin_name.as_deref())
        .collect();
    assert_eq!(plugins, vec![Some("alpha"), Some("beta")]);
    assert!(
        plan_entries[0]
            .aliases
            .as_deref()
            .is_some_and(|a| a.contains(&"alpha:plan".to_owned()))
    );
    assert!(
        plan_entries[1]
            .aliases
            .as_deref()
            .is_some_and(|a| a.contains(&"beta:plan".to_owned()))
    );
}

#[test]
fn skill_source_for_driver_maps_all_known_drivers_and_ignores_unknown() {
    for driver in ["antigravity", "gemini"] {
        assert_eq!(
            skill_source_for_driver(driver).map(|active| active.source),
            Some(SkillSource::Antigravity),
            "driver={driver}"
        );
    }
    assert_eq!(
        skill_source_for_driver("codex").map(|active| active.source),
        Some(SkillSource::Codex)
    );
    for driver in ["claude", "claudeAgent", "claude-code", "claude_code"] {
        assert_eq!(
            skill_source_for_driver(driver).map(|active| active.source),
            Some(SkillSource::Claude),
            "driver={driver}"
        );
    }
    for driver in [
        "pi",
        "omo",
        "opencode",
        "opencode2",
        "muse",
        "fx",
        "grok",
        "acpRegistry",
        "acp-registry",
        "acp_registry",
        "acp",
    ] {
        assert_eq!(
            skill_source_for_driver(driver).map(|active| active.source),
            Some(SkillSource::Agents),
            "driver={driver}"
        );
    }
    for unknown in ["", "unknown", "cursor", "futureDriver", "PI", "Codex"] {
        assert_eq!(skill_source_for_driver(unknown), None, "driver={unknown}");
    }
}

#[test]
fn discover_skill_roots_for_driver_prioritizes_agents_for_agents_drivers() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let fake_home = tmp.path().join("home");
    let ws = tmp.path().join("workspace");
    fs::create_dir_all(&ws).unwrap();

    // Populate competing skills across Agents and all three native harnesses.
    write_skill(
        &fake_home.join(".agents/skills"),
        "shared-skill",
        "---\nname: shared-skill\n---\nAGENTS_BODY",
    );
    write_skill(
        &fake_home.join(".gemini/config/skills"),
        "shared-skill",
        "---\nname: shared-skill\n---\nANTIGRAVITY_BODY",
    );
    write_skill(
        &fake_home.join(".codex/skills"),
        "shared-skill",
        "---\nname: shared-skill\n---\nCODEX_BODY",
    );
    write_skill(
        &fake_home.join(".claude/skills"),
        "shared-skill",
        "---\nname: shared-skill\n---\nCLAUDE_BODY",
    );

    let skills = GlobalSkills::for_data_dir(&data_dir);

    // Drivers mapped to SkillSource::Agents rank Agents ahead of Antigravity/Codex/Claude.
    for driver in [
        "pi",
        "omo",
        "opencode",
        "opencode2",
        "muse",
        "fx",
        "grok",
        "acpRegistry",
        "acp-registry",
        "acp_registry",
        "acp",
    ] {
        let roots = discover_skill_roots_for_driver(
            &data_dir,
            Some(&ws),
            Some(&fake_home),
            skill_source_for_driver(driver),
            false,
        );
        let sources: Vec<SkillSource> = roots
            .iter()
            // The driver's own folder comes first, though this home has none.
            .filter(|r| r.path.is_dir())
            .map(|r| r.source)
            .filter(|s| {
                matches!(
                    s,
                    SkillSource::Agents
                        | SkillSource::Antigravity
                        | SkillSource::Codex
                        | SkillSource::Claude
                )
            })
            .collect();
        assert_eq!(
            sources,
            vec![
                SkillSource::Agents,
                SkillSource::Antigravity,
                SkillSource::Codex,
                SkillSource::Claude,
            ],
            "driver={driver}"
        );

        let existing_roots = discover_skill_roots_for_driver(
            &data_dir,
            Some(&ws),
            Some(&fake_home),
            skill_source_for_driver(driver),
            true,
        );
        let ctx = TurnSkillContext {
            disabled_global_skills: &[],
            disabled_built_in_skills: &[],
            search_roots: &[],
            discovered_roots: &existing_roots,
            workspace_boundary: Some(&ws),
            skill_scope: None,
        };
        let resolved = skills.prepare_turn_text("Use $shared-skill", &ctx, |_| false);
        assert!(
            resolved.contains("AGENTS_BODY"),
            "driver={driver}: {resolved}"
        );
        assert!(
            !resolved.contains("ANTIGRAVITY_BODY"),
            "driver={driver}: {resolved}"
        );
    }

    // Unknown driver falls back to default order (Agents after Antigravity/Codex/Claude).
    let unknown_roots = discover_skill_roots_for_driver(
        &data_dir,
        Some(&ws),
        Some(&fake_home),
        skill_source_for_driver("unknown-driver"),
        false,
    );
    let unknown_sources: Vec<SkillSource> = unknown_roots
        .iter()
        .map(|r| r.source)
        .filter(|s| {
            matches!(
                s,
                SkillSource::Agents
                    | SkillSource::Antigravity
                    | SkillSource::Codex
                    | SkillSource::Claude
            )
        })
        .collect();
    assert_eq!(
        unknown_sources,
        vec![
            SkillSource::Antigravity,
            SkillSource::Codex,
            SkillSource::Claude,
            SkillSource::Agents,
        ]
    );
}

/// Prompt paths read the same on every OS: Windows paths (native, verbatim or joined from a
/// relative `a/b` part) get `/` between components; elsewhere a backslash is kept.
#[test]
fn windows_prompt_paths_use_forward_slashes_on_every_os() {
    let home = Path::new(r"C:\Users\alice");
    assert_eq!(
        compress_path_with_home_on(
            r"C:\Users\alice\.goat2\skills\alpha\SKILL.md",
            Some(home),
            true
        ),
        "~/.goat2/skills/alpha/SKILL.md"
    );
    assert_eq!(
        compress_path_with_home_on(
            r"\\?\C:\Users\alice\.goat2\builtin-skills\screen-code\SKILL.md",
            Some(home),
            true
        ),
        "~/.goat2/builtin-skills/screen-code/SKILL.md"
    );
    assert_eq!(
        compress_path_with_home_on(r"C:\Temp\b\screen-code/SKILL.md", Some(home), true),
        compress_path_with_home_on(r"C:\Temp\b\screen-code\SKILL.md", Some(home), true),
    );
    assert_eq!(
        compress_path_with_home_on(r"D:\skills\x\SKILL.md", Some(home), true),
        "D:/skills/x/SKILL.md"
    );
    assert_eq!(
        compress_path_with_home_on("/srv/a\\b/SKILL.md", None, false),
        "/srv/a\\b/SKILL.md"
    );
}

#[test]
fn compress_skill_paths_applies_home_tilde_and_shared_root_table() {
    let home = Path::new("/Users/alice");
    assert_eq!(
        compress_path_with_home("/Users/alice/.goat2/skills/alpha/SKILL.md", Some(home)),
        "~/.goat2/skills/alpha/SKILL.md"
    );
    assert_eq!(
        compress_path_with_home("/opt/shared/alpha\nSKILL.md", Some(home)),
        "/opt/shared/alpha SKILL.md"
    );
    // Single skill: home compression only, no root table overhead.
    let single = vec![(
        "alpha".to_owned(),
        Some(PathBuf::from("/Users/alice/.goat2/skills/alpha")),
    )];
    assert_eq!(
        compress_skill_paths(&single, Some(home)),
        "Read these skills in full: alpha (~/.goat2/skills/alpha/SKILL.md)"
    );

    // Multiple skills under shared root: declares r0 once and compresses paths.
    let multi = vec![
        (
            "alpha".to_owned(),
            Some(PathBuf::from("/Users/alice/.goat2/skills/alpha")),
        ),
        (
            "beta".to_owned(),
            Some(PathBuf::from("/Users/alice/.goat2/skills/beta")),
        ),
        (
            "gamma".to_owned(),
            Some(PathBuf::from("/Users/alice/.goat2/skills/gamma")),
        ),
        ("builtin".to_owned(), None),
    ];
    let compressed = compress_skill_paths(&multi, Some(home));
    assert_eq!(
        compressed,
        "Read these skills in full [r0=~/.goat2/skills]: alpha ([r0]/alpha/SKILL.md), beta ([r0]/beta/SKILL.md), gamma ([r0]/gamma/SKILL.md), builtin"
    );
    let raw_len: usize = multi
        .iter()
        .filter_map(|(n, d)| {
            d.as_ref()
                .map(|p| format!("{n} ({}/SKILL.md)", p.display()).len())
        })
        .sum();
    assert!(
        compressed.len() < raw_len,
        "compressed ({}) should be shorter than raw ({raw_len})",
        compressed.len()
    );
}
