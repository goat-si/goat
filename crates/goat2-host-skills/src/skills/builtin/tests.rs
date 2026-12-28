use std::fs;

use super::*;

#[test]
fn every_built_in_skill_is_registered_once_in_the_registry() {
    for slug in [
        "computer-use",
        "browser",
        "screen-code",
        "goat-discipline",
        "goat-docs",
        "code-mode",
        "phone-use",
        "artifacts",
    ] {
        assert!(
            is_registered_built_in_skill_name(slug),
            "{slug} is a built-in skill"
        );
        assert_eq!(canonical_built_in_skill_name(slug), Some(slug));
        assert_eq!(
            canonical_built_in_skill_name(&format!("  {slug} ")),
            Some(slug),
            "names are trimmed"
        );
    }
    assert_eq!(BUILT_IN_SKILL_REGISTRY.len(), 8);
    let unique: HashSet<&str> = BUILT_IN_SKILL_REGISTRY.iter().map(|e| e.slug).collect();
    assert_eq!(unique.len(), BUILT_IN_SKILL_REGISTRY.len());
    // Every enum variant is in the registry under its canonical slug.
    for skill in [
        BuiltInSkillName::ComputerUse,
        BuiltInSkillName::Browser,
        BuiltInSkillName::ScreenCode,
        BuiltInSkillName::GoatDiscipline,
        BuiltInSkillName::GoatDocs,
        BuiltInSkillName::CodeMode,
        BuiltInSkillName::PhoneUse,
        BuiltInSkillName::Artifacts,
    ] {
        assert!(unique.contains(built_in_skill_str(skill)));
    }
    for entry in BUILT_IN_SKILL_REGISTRY {
        assert_eq!(built_in_skill_str(entry.skill), entry.slug);
        assert_eq!(serde_json::to_value(entry.skill).unwrap(), entry.slug);
        assert_eq!(parse_built_in_skill(entry.slug), Some(entry.skill));
    }
    assert_eq!(parse_built_in_skill(" browser"), None, "exact match");
    assert!(!is_registered_built_in_skill_name("goat:browser"));
    assert!(!is_registered_built_in_skill_name("Browser"));
    assert_eq!(canonical_built_in_skill_name("unknown"), None);
}

#[test]
fn effective_code_mode_is_off_only_while_the_code_mode_skill_is_disabled() {
    let off = |names: &[&str]| names.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    let auto = ProviderCodeMode::Auto;
    assert_eq!(effective_code_mode(auto, &off(&[])), auto);
    assert_eq!(effective_code_mode(auto, &off(&["browser"])), auto);
    assert_eq!(
        effective_code_mode(auto, &off(&["browser", "code-mode"])),
        ProviderCodeMode::Off
    );
    assert_eq!(
        effective_code_mode(ProviderCodeMode::Off, &off(&[])),
        ProviderCodeMode::Off
    );
}

#[test]
fn capability_resolution_respects_flags_and_disabled_list() {
    let all_on = BuiltInSkillCapabilities {
        screen_capable: true,
        browser_available: true,
        computer_use_available: true,
        code_mode_available: true,
        artifacts_available: false,
    };
    assert_eq!(
        resolve_capability_skills(&all_on, &[]),
        vec![
            BuiltInSkillName::ComputerUse,
            BuiltInSkillName::Browser,
            BuiltInSkillName::ScreenCode,
        ]
    );
    assert_eq!(
        resolve_capability_skills(&all_on, &["browser".into(), "computer-use".into()]),
        vec![BuiltInSkillName::ScreenCode]
    );
    let none_on = BuiltInSkillCapabilities::default();
    assert!(resolve_capability_skills(&none_on, &[]).is_empty());
}

#[test]
fn named_resolution_never_activates_capability_skills_or_disabled() {
    let mentioned = vec![
        "goat-discipline".into(),
        "goat-docs".into(),
        "computer-use".into(),
        "browser".into(),
        "screen-code".into(),
        "goat-discipline".into(),
    ];
    assert_eq!(
        resolve_named_built_in_skills(&mentioned, &[]),
        vec![BuiltInSkillName::GoatDiscipline, BuiltInSkillName::GoatDocs]
    );
    assert_eq!(
        resolve_named_built_in_skills(&mentioned, &["goat-docs".into()]),
        vec![BuiltInSkillName::GoatDiscipline]
    );
}

#[test]
fn code_mode_skill_explains_the_two_recall_layers_and_history_scopes() {
    let recall = CODE_MODE_SKILL_MD
        .split("## Recall: Memory, Then Chat History")
        .nth(1)
        .and_then(|rest| rest.split("\n## ").next())
        .expect("the recall section");
    for needle in [
        "`memory.search`",
        "`thread.search`",
        "\"thread\"",
        "\"subtree\"",
        "\"project\"",
        "\"all\"",
        "`since`",
        "`role`",
        "`context`",
        "localOnly: true",
    ] {
        assert!(recall.contains(needle), "recall section lacks {needle}");
    }
}

#[test]
fn sections_fit_codex_entry_budget_and_have_no_currency_mentions_in_named_skills() {
    assert!(SCREEN_CODE_SKILL_CORE.len() < 4000);
    assert!(CODE_MODE_SKILL_CORE.len() < 400);
    assert!(
        code_mode_skill_pointer(Some(Path::new("/data/builtin-skills/code-mode/SKILL.md"))).len()
            < 4000
    );
    assert!(!CODE_MODE_SKILL_MD.contains('$'));
    assert!(!CODE_MODE_SKILL_CORE.contains('$'));
    assert!(CODE_MODE_SKILL_CORE.contains("Default to `goat_run` for >=2 calls"));
    assert!(CODE_MODE_SKILL_CORE.contains("goat.parallel"));
    assert!(CODE_MODE_SKILL_MD.contains("## Default to `goat_run` First"));
    assert!(CODE_MODE_SKILL_MD.contains("read -> filter -> act"));
    assert!(browser_skill_core(|_| false).len() < 4000);
    assert!(browser_skill_core(|_| true).len() < 4000);
    assert!(COMPUTER_USE_SKILL_CORE.len() < 4000);
    assert!(!GOAT_DISCIPLINE_SKILL.contains('$'));
    assert!(!goat_docs_skill(|_| false).contains('$'));
    assert!(!goat_docs_skill(|_| true).contains('$'));
}

#[test]
fn goat_docs_and_browser_never_claim_unlisted_or_stale_tools() {
    let docs_no_surface = goat_docs_skill(|_| false);
    assert!(!docs_no_surface.contains("Call `docs.search`"));
    assert!(docs_no_surface.contains("goat_describe"));
    assert!(!docs_no_surface.contains("host.status"));
    assert!(!docs_no_surface.contains("provider.diagnose"));
    assert!(docs_no_surface.contains("Cite what you read"));
    assert!(docs_no_surface.contains("Do not cite guides or sections you did not read"));

    let docs_with_surface = goat_docs_skill(|p| p == "docs.search" || p == "docs.read");
    assert!(docs_with_surface.contains("Call `docs.search`"));
    assert!(!docs_with_surface.contains("environment.settings_read"));
    assert!(!docs_with_surface.contains("host.status"));
    assert!(!docs_with_surface.contains("provider.diagnose"));
    assert!(docs_with_surface.contains("Cite what you read"));
    assert!(docs_with_surface.contains("cite the guide title, page, and section"));

    let docs_with_live_routing = goat_docs_skill(|p| {
        matches!(
            p,
            "docs.search"
                | "docs.read"
                | "environment.settings_read"
                | "environment.settings_update"
                | "host.status"
                | "provider.diagnose"
        )
    });
    assert!(docs_with_live_routing.contains("`environment.settings_read`"));
    assert!(docs_with_live_routing.contains("`host.status`"));
    assert!(docs_with_live_routing.contains("`provider.diagnose`"));
    assert!(!docs_with_live_routing.contains('$'));

    let docs_host_only_no_docs = goat_docs_skill(|p| p == "host.status");
    assert!(docs_host_only_no_docs.contains("`host.status`"));
    assert!(!docs_host_only_no_docs.contains("provider.diagnose"));
    assert!(!docs_host_only_no_docs.contains('$'));

    let docs_diag_only_no_docs = goat_docs_skill(|p| p == "provider.diagnose");
    assert!(docs_diag_only_no_docs.contains("`provider.diagnose`"));
    assert!(!docs_diag_only_no_docs.contains("host.status"));
    assert!(!docs_diag_only_no_docs.contains('$'));

    // Stale GOAT 1 direct preview tool names must NEVER be emitted in any skill or reference,
    // even when a caller lists preview.*.
    let browser_no_preview = browser_skill_core(|_| false);
    let browser_all_listed = browser_skill_core(|_| true);
    let browser_md_all = browser_skill_md(|_| true);
    let cua_md = computer_use_skill_md();
    for (label, text) in [
        ("browser_skill_core(false)", browser_no_preview.as_str()),
        ("browser_skill_core(true)", browser_all_listed.as_str()),
        ("browser_skill_md(true)", browser_md_all.as_str()),
        ("SCREEN_CODE_SKILL_MD", SCREEN_CODE_SKILL_MD),
        ("computer_use_skill_md", cua_md.as_str()),
        ("references/errors.md", SCREEN_ERRORS_REFERENCE_MD),
        ("references/workflows.md", SCREEN_WORKFLOWS_REFERENCE_MD),
        ("references/sites.md", BROWSER_SITES_REFERENCE_MD),
        ("references/apps.md", COMPUTER_USE_APPS_REFERENCE_MD),
    ] {
        for stale in [
            "goat_preview_read",
            "goat_preview_snapshot",
            "goat_preview_fill_secret",
        ] {
            assert!(
                !text.contains(stale),
                "{label} must never emit stale GOAT 1 tool name `{stale}`"
            );
        }
    }
    assert!(browser_all_listed.contains("goat_screen_run"));
    assert!(browser_all_listed.contains("tab.read()"));
    assert!(browser_all_listed.contains("tab.observe()"));
    assert!(browser_all_listed.contains("tab.fillSecret"));
}

#[test]
fn screen_skills_and_references_cover_live_apis_and_all_error_codes() {
    let combined = format!(
        "{SCREEN_CODE_SKILL_MD}\n{SCREEN_ERRORS_REFERENCE_MD}\n{SCREEN_WORKFLOWS_REFERENCE_MD}\n{BROWSER_SITES_REFERENCE_MD}\n{COMPUTER_USE_APPS_REFERENCE_MD}"
    );
    // Live prelude.js APIs
    for api in [
        "screen.discover",
        "screen.tab",
        "screen.openTab",
        "screen.app",
        "screen.launch",
        "screen.cursor.state",
        "screen.cursor.setEnabled",
        "screen.state",
        "screen.values",
        "screen.debug",
        "obs.ref(",
        "Promise.all",
        "send: true",
        "tab.read()",
        "tab.observe(",
        "tab.fillSecret",
        "tab.upload",
        "tab.dialog",
        "tab.evaluate",
        "tab.logs",
        "app.waitFor",
        "app.menu",
        "BrowserGuide",
        "ComputerUseGuide",
    ] {
        assert!(
            combined.contains(api),
            "skills/references missing live API `{api}`"
        );
    }

    // Every ScreenRunErrorCode from crates/goat2-contracts/src/screen.rs
    let all_error_codes = [
        "invalid_argument",
        "unsupported",
        "unavailable",
        "target_missing",
        "target_ambiguous",
        "stale_reference",
        "permission_denied",
        "user_interacting",
        "screen_locked",
        "blocked_url",
        "browser_surface_required",
        "stopped_by_person",
        "user_intervened",
        "stopped",
        "deadline",
        "resource_exhausted",
        "runtime_unavailable",
        "downstream_failure",
        "unknown_outcome",
        "source_limit",
        "wall_limit",
        "call_limit",
        "screen_busy",
        "pending_limit",
        "output_limit",
        "text_limit",
        "tree_limit",
        "image_limit",
        "live_children_limit",
        "stale_run",
        "stale_target",
        "paused",
        "private",
        "cleanup_failed",
        "context_reset",
        "not_run",
    ];
    for code in all_error_codes {
        assert!(
            SCREEN_ERRORS_REFERENCE_MD.contains(&format!("`{code}`")),
            "references/errors.md missing ScreenRunErrorCode `{code}`"
        );
    }

    // Receipt categories & read evidence
    for token in [
        "effectStarted",
        "possibleCommit",
        "`confirmed`",
        "`unverifiable`",
        "`suspected_noop`",
        "`refused`",
        "`unknown_outcome`",
        "`partial`",
        "`read:completed`",
        "`read:cut`",
        "`read:filtered`",
        "`read:incomplete_search`",
        "`read:degraded`",
        "`read:image_omitted`",
    ] {
        assert!(
            SCREEN_ERRORS_REFERENCE_MD.contains(token),
            "references/errors.md missing `{token}`"
        );
    }

    // Browser & ComputerUse guide pointers in SKILL.md bodies
    let browser_md = browser_skill_md(|_| true);
    assert!(browser_md.contains("references/sites.md"));
    assert!(browser_md.contains("BrowserGuide"));
    let cua_md = computer_use_skill_md();
    assert!(cua_md.contains("references/apps.md"));
    assert!(cua_md.contains("ComputerUseGuide"));
    assert!(SCREEN_CODE_SKILL_MD.contains("references/errors.md"));
    assert!(SCREEN_CODE_SKILL_MD.contains("references/workflows.md"));
    assert!(SCREEN_CODE_SKILL_MD.contains("references/sites.md"));
    assert!(SCREEN_CODE_SKILL_MD.contains("references/apps.md"));

    // Never document unimplemented v1-only browser refusal details as live GOAT 2 APIs.
    // Note: tab diff mode (`mode: "diff"`, `baseObservationId`) IS live in GOAT 2 (`prelude.js`).
    for unimplemented in ["occluded_refused", "special_element_refused"] {
        assert!(
            !SCREEN_CODE_SKILL_MD.contains(unimplemented),
            "SCREEN_CODE_SKILL_MD mentions unimplemented v1 detail `{unimplemented}`"
        );
        assert!(
            !browser_md.contains(unimplemented),
            "browser_skill_md mentions unimplemented v1 detail `{unimplemented}`"
        );
        assert!(
            !BROWSER_SITES_REFERENCE_MD.contains(unimplemented),
            "sites.md mentions unimplemented v1 detail `{unimplemented}`"
        );
        assert!(
            !SCREEN_ERRORS_REFERENCE_MD.contains(unimplemented),
            "errors.md mentions unimplemented v1 detail `{unimplemented}`"
        );
    }
}

#[test]
fn build_session_skills_materializes_all_references_and_resolves_every_link() {
    let tmp = tempfile::tempdir().unwrap();
    let caps = BuiltInSkillCapabilities {
        screen_capable: true,
        browser_available: true,
        computer_use_available: true,
        code_mode_available: false,
        artifacts_available: false,
    };
    let skills = build_session_skills(tmp.path(), &caps, &[], Vec::new(), |_| true);
    // B-14: drivers learn where GOAT's own skills live, to check them by their GOAT name.
    assert_eq!(
        skills.goat_skills_dir.as_deref(),
        Some(tmp.path().join("skills").as_path())
    );

    let skill_paths = [
        skills.screen_code_skill_path.as_ref().expect("screen-code"),
        skills.browser_skill_path.as_ref().expect("browser"),
        skills.computer_use_skill_path.as_ref().expect("cua"),
    ];

    // Verify all 4 reference files exist with non-empty content under screen-code,
    // sites.md under browser, and apps.md under computer-use.
    let sc_dir = skill_paths[0].parent().unwrap();
    for name in ["errors.md", "workflows.md", "sites.md", "apps.md"] {
        let p = sc_dir.join("references").join(name);
        assert!(p.is_file(), "missing materialized {}", p.display());
        assert!(
            !fs::read_to_string(&p).unwrap().trim().is_empty(),
            "empty reference {}",
            p.display()
        );
    }
    assert!(
        skill_paths[1]
            .parent()
            .unwrap()
            .join("references/sites.md")
            .is_file()
    );
    assert!(
        skill_paths[2]
            .parent()
            .unwrap()
            .join("references/apps.md")
            .is_file()
    );

    // Parse every `references/<name>.md` link in every materialized SKILL.md and assert
    // it resolves to an existing non-empty file beside that SKILL.md.
    for skill_md_path in skill_paths {
        let body = fs::read_to_string(skill_md_path).unwrap();
        let base = skill_md_path.parent().unwrap();
        let mut rest = body.as_str();
        let mut found_links = 0usize;
        while let Some(idx) = rest.find("references/") {
            let after = &rest[idx..];
            let end = after
                .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_')))
                .unwrap_or(after.len());
            let rel = &after[..end];
            if rel.ends_with(".md") {
                let resolved = base.join(rel);
                assert!(
                    resolved.is_file(),
                    "broken relative link `{rel}` in {} (expected {})",
                    skill_md_path.display(),
                    resolved.display()
                );
                assert!(!fs::read_to_string(&resolved).unwrap().trim().is_empty());
                found_links += 1;
            }
            rest = &after[end..];
        }
        assert!(
            found_links > 0,
            "expected references/*.md links in {}",
            skill_md_path.display()
        );
    }
}

#[test]
fn build_session_skills_materializes_files_and_sets_safe_env() {
    let tmp = tempfile::tempdir().unwrap();
    let caps = BuiltInSkillCapabilities {
        screen_capable: true,
        browser_available: true,
        computer_use_available: false,
        code_mode_available: false,
        artifacts_available: false,
    };
    let skills = build_session_skills(tmp.path(), &caps, &[], Vec::new(), |_| false);
    assert_eq!(skills.built_in_skills, vec!["browser", "screen-code"]);
    let sc_path = skills
        .screen_code_skill_path
        .as_ref()
        .expect("screen-code materialized");
    assert!(sc_path.is_file());
    assert!(
        fs::read_to_string(sc_path)
            .unwrap()
            .contains("goat_screen_run")
    );
    assert!(skills.browser_skill_path.as_ref().unwrap().is_file());
    assert!(skills.computer_use_skill_path.is_none());
    assert!(skills.code_mode_skill_path.is_none());

    // Never touches `<dataDir>/skills/` (belongs to user GlobalSkills).
    assert!(!tmp.path().join("skills").exists());

    let env: std::collections::BTreeMap<_, _> = skills.safe_env().into_iter().collect();
    assert_eq!(
        env.get("GOAT_SCREEN_CODE_SKILL").map(String::as_str),
        Some("on")
    );
    assert_eq!(
        env.get("GOAT_BROWSER_TOOLS").map(String::as_str),
        Some("on")
    );
    assert_eq!(env.get("GOAT_CUA_ENABLED").map(String::as_str), Some("off"));
    assert_eq!(
        env.get("GOAT_CODE_MODE_SKILL").map(String::as_str),
        Some("off")
    );
    assert_eq!(
        env.get("GOAT_SCREEN_CODE_SKILL_PATH").map(String::as_str),
        Some(sc_path.to_string_lossy().as_ref())
    );
    assert!(!env.contains_key("GOAT_CUA_SKILL_PATH"));
    assert!(!env.contains_key("GOAT_CODE_MODE_SKILL_PATH"));
}

#[test]
fn build_session_skills_materializes_code_mode_skill_and_respects_gates() {
    let tmp = tempfile::tempdir().unwrap();
    let caps = BuiltInSkillCapabilities {
        code_mode_available: true,
        artifacts_available: false,
        ..Default::default()
    };

    // Unlisted `code.run` suppresses materialization.
    let unlisted = build_session_skills(tmp.path(), &caps, &[], Vec::new(), |_| false);
    assert!(unlisted.built_in_skills.is_empty());
    assert!(unlisted.code_mode_skill_path.is_none());
    let unlisted_env: std::collections::BTreeMap<_, _> = unlisted.safe_env().into_iter().collect();
    assert_eq!(
        unlisted_env.get("GOAT_CODE_MODE_SKILL").map(String::as_str),
        Some("off")
    );
    assert!(!unlisted_env.contains_key("GOAT_CODE_MODE_SKILL_PATH"));

    // Disabled `"code-mode"` suppresses materialization.
    let disabled = build_session_skills(
        tmp.path(),
        &caps,
        &["code-mode".to_owned()],
        Vec::new(),
        |p| p == "code.run",
    );
    assert!(disabled.built_in_skills.is_empty());
    assert!(disabled.code_mode_skill_path.is_none());

    // Enabled + listed `code.run` materializes `code-mode/SKILL.md` and lists its folder
    // (W2-B: skill_dirs names only the active built-in skill folders).
    let active = build_session_skills(tmp.path(), &caps, &[], Vec::new(), |p| p == "code.run");
    assert_eq!(active.built_in_skills, vec!["code-mode"]);
    let cm_path = active
        .code_mode_skill_path
        .as_ref()
        .expect("code-mode materialized");
    assert!(cm_path.is_file());
    assert_eq!(
        active.skill_dirs,
        vec![tmp.path().join(BUILTIN_SKILLS_DIR_NAME).join("code-mode")]
    );
    let content = fs::read_to_string(cm_path).unwrap();
    assert!(content.starts_with("---\nname: code-mode\n"));
    assert!(content.contains("goat.call"));
    assert!(content.contains("goat.parallel"));
    assert!(content.contains("parallel_read_only"));
    assert!(content.contains("goat.describe"));
    assert!(content.contains("goat.task"));
    assert!(content.contains("effectStarted"));
    assert!(content.contains("needs_human"));
    assert!(content.contains("lineageId"));
    assert!(!content.contains('$'));

    let env: std::collections::BTreeMap<_, _> = active.safe_env().into_iter().collect();
    assert_eq!(
        env.get("GOAT_CODE_MODE_SKILL").map(String::as_str),
        Some("on")
    );
    assert_eq!(
        env.get("GOAT_CODE_MODE_SKILL_PATH").map(String::as_str),
        Some(cm_path.to_string_lossy().as_ref())
    );

    let ptr = code_mode_skill_pointer(Some(cm_path));
    assert!(ptr.starts_with(CODE_MODE_SKILL_CORE));
    let expected_cm_path = crate::skills::compress_path_for_prompt(cm_path);
    assert!(ptr.contains(&format!(
        "Guide: {expected_cm_path} (read when needed or on error)."
    )));
    assert_eq!(code_mode_skill_pointer(None), CODE_MODE_SKILL_CORE);
}

#[test]
fn materialize_capability_delta_handles_cua_browser_code_mode_and_noop_shrink() {
    let tmp = tempfile::tempdir().unwrap();
    let initial = SessionCapabilityMask {
        screen_capable: true,
        browser_capable: false,
        computer_use_enabled: false,
        code_mode_listed: false,
        phone_use_enabled: false,
    };

    // Steady state -> None.
    assert!(materialize_capability_delta(tmp.path(), initial, initial, |_| false).is_none());

    // Device access turned on mid-session -> <phone_use> with its lazy SKILL.md pointer only.
    let phone_on = SessionCapabilityMask {
        phone_use_enabled: true,
        ..initial
    };
    assert!(phone_on.has_expansion_from(initial));
    let phone_delta = materialize_capability_delta(tmp.path(), initial, phone_on, |_| false)
        .expect("phone-use delta");
    assert!(phone_delta.contains("Newly enabled capabilities for this session: phone-use."));
    assert!(phone_delta.contains(PHONE_USE_SKILL_CORE));
    assert!(!phone_delta.contains("<screen_code>"));
    let phone_path = tmp
        .path()
        .join(BUILTIN_SKILLS_DIR_NAME)
        .join("phone-use/SKILL.md");
    assert!(phone_path.is_file());
    let expected_phone = crate::skills::compress_path_for_prompt(&phone_path);
    assert!(phone_delta.contains(&format!(
        "Guide: {expected_phone} (read when needed or on error)."
    )));
    assert!(materialize_capability_delta(tmp.path(), phone_on, initial, |_| false).is_none());

    // Shrink -> None.
    let shrunk = SessionCapabilityMask::default();
    assert!(materialize_capability_delta(tmp.path(), initial, shrunk, |_| false).is_none());

    // CUA OFF -> ON: materializes both computer-use/SKILL.md and screen-code/SKILL.md.
    let cua_on = SessionCapabilityMask {
        computer_use_enabled: true,
        ..initial
    };
    let cua_delta =
        materialize_capability_delta(tmp.path(), initial, cua_on, |_| false).expect("cua delta");
    assert!(
        cua_delta.len() < 4000,
        "delta too long: {}",
        cua_delta.len()
    );
    assert!(cua_delta.starts_with("<goat_capability_update>\n"));
    assert!(cua_delta.ends_with("\n</goat_capability_update>"));
    assert!(cua_delta.contains("<computer_use>"));
    assert!(cua_delta.contains("<screen_code>"));
    assert!(!cua_delta.contains("<browser>"));
    assert!(!cua_delta.contains("<code_mode>"));
    let sc_path = tmp
        .path()
        .join(BUILTIN_SKILLS_DIR_NAME)
        .join("screen-code/SKILL.md");
    let cua_path = tmp
        .path()
        .join(BUILTIN_SKILLS_DIR_NAME)
        .join("computer-use/SKILL.md");
    assert!(sc_path.is_file());
    assert!(cua_path.is_file());
    let expected_sc = crate::skills::compress_path_for_prompt(&sc_path);
    let expected_cua = crate::skills::compress_path_for_prompt(&cua_path);
    assert!(cua_delta.contains(&format!(
        "Guide: {expected_sc} (read when needed or on error)."
    )));
    assert!(cua_delta.contains(&expected_cua));

    // Browser attach -> materializes browser/SKILL.md and includes screen-code pointer.
    let browser_on = SessionCapabilityMask {
        browser_capable: true,
        ..cua_on
    };
    let browser_delta = materialize_capability_delta(tmp.path(), cua_on, browser_on, |_| false)
        .expect("browser delta");
    assert!(browser_delta.len() < 4000);
    assert!(browser_delta.contains("<browser>"));
    assert!(browser_delta.contains("<screen_code>"));
    assert!(!browser_delta.contains("<computer_use>"));
    assert!(
        tmp.path()
            .join(BUILTIN_SKILLS_DIR_NAME)
            .join("browser/SKILL.md")
            .is_file()
    );

    // Code-mode enable -> materializes code-mode/SKILL.md only.
    let cm_on = SessionCapabilityMask {
        code_mode_listed: true,
        ..browser_on
    };
    let cm_delta = materialize_capability_delta(tmp.path(), browser_on, cm_on, |_| false)
        .expect("code-mode delta");
    assert!(cm_delta.len() < 4000);
    assert!(cm_delta.contains("<code_mode>"));
    assert!(!cm_delta.contains("<screen_code>"));
    let cm_path = tmp
        .path()
        .join(BUILTIN_SKILLS_DIR_NAME)
        .join("code-mode/SKILL.md");
    assert!(cm_path.is_file());
    let expected_cm = crate::skills::compress_path_for_prompt(&cm_path);
    assert!(cm_delta.contains(&format!(
        "Guide: {expected_cm} (read when needed or on error)."
    )));

    // All four expanding at once still stays well under Codex's 4,000-byte entry cap.
    let all_delta =
        materialize_capability_delta(tmp.path(), SessionCapabilityMask::default(), cm_on, |_| {
            false
        })
        .expect("all delta");
    assert!(
        all_delta.len() < 4000,
        "all-4 delta must fit 4000B cap, got {} bytes",
        all_delta.len()
    );
}

#[test]
fn build_session_skills_exposes_only_active_builtin_dirs_never_disabled_siblings() {
    let tmp = tempfile::tempdir().unwrap();
    let all_on = BuiltInSkillCapabilities {
        screen_capable: true,
        browser_available: true,
        computer_use_available: true,
        code_mode_available: true,
        artifacts_available: false,
    };
    // Earlier session materializes all three under `<dataDir>/builtin-skills/`.
    let first = build_session_skills(tmp.path(), &all_on, &[], Vec::new(), |_| true);
    let cua_dir = first
        .computer_use_skill_path
        .as_ref()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    assert!(cua_dir.join("SKILL.md").is_file());

    // Later session has computer-use disabled (or unavailable): skill_dirs must include only
    // active skill subdirectories, never the parent `builtin-skills` root or `computer-use`.
    let second = build_session_skills(
        tmp.path(),
        &all_on,
        &["computer-use".into()],
        Vec::new(),
        |_| true,
    );
    let builtin_root = tmp.path().join(BUILTIN_SKILLS_DIR_NAME);
    assert!(
        !second.skill_dirs.contains(&builtin_root),
        "parent builtin-skills root must not be exposed: {:?}",
        second.skill_dirs
    );
    assert!(
        !second.skill_dirs.contains(&cua_dir),
        "disabled computer-use dir must not be exposed: {:?}",
        second.skill_dirs
    );
    assert_eq!(
        second.skill_dirs,
        vec![
            builtin_root.join("code-mode"),
            builtin_root.join("browser"),
            builtin_root.join("screen-code"),
            builtin_root.join("phone-use"),
        ]
    );
}

/// B-14 review round 4: a bot's skill limits hold for live capability changes. A denied built-in
/// is never announced or materialized mid-session, and browser or computer use no longer brings
/// the shared `screen-code` section along when that one is denied.
#[test]
fn a_capability_update_keeps_to_the_sessions_skill_limits() {
    use goat2_engine_api::SkillScope;
    let tmp = tempfile::tempdir().unwrap();
    let none = SessionCapabilityMask::default();
    let screen = SessionCapabilityMask {
        screen_capable: true,
        ..none
    };
    let cua = SessionCapabilityMask {
        computer_use_enabled: true,
        ..screen
    };
    let only = |names: &[&str]| SkillScope::Only(names.iter().map(|n| (*n).to_owned()).collect());
    let delta = |prev, next, scope: &SkillScope| {
        materialize_capability_delta_in_scope(tmp.path(), prev, next, |_| false, scope)
    };
    assert_eq!(screen.keep_to_scope(&only(&[])), none);
    assert!(
        delta(none, screen, &only(&[])).is_none(),
        "screen-code denied"
    );
    assert!(delta(none, cua, &only(&[])).is_none(), "both denied");
    let cua_only = delta(none, cua, &only(&["computer-use"])).expect("computer-use allowed");
    assert!(cua_only.contains("<computer_use>"), "{cua_only}");
    assert!(!cua_only.contains("<screen_code>"), "{cua_only}");
    // Positive controls: allowed, and the unscoped path as before.
    let both = delta(none, cua, &only(&["computer-use", "screen-code"])).expect("both");
    assert!(both.contains("<computer_use>") && both.contains("<screen_code>"));
    let all = materialize_capability_delta(tmp.path(), none, cua, |_| false).expect("all");
    assert!(all.contains("<screen_code>"));
    assert_eq!(cua.keep_to_scope(&SkillScope::All), cua);
}

include!("os_and_parity_tests.rs");

#[test]
fn both_guides_route_local_capture_to_goat() {
    let browser = browser_skill_md(|_| true);
    for guide in [browser.as_str(), SCREEN_CODE_SKILL_MD] {
        for phrase in [
            "local HTML",
            "Playwright or Puppeteer",
            "delegated briefs",
            "temporary `HOME`",
            "task.create",
            "width: 1440, height: 900",
            "width: 390, height: 844, deviceScaleFactor: 2, isMobile: true",
            "includeImage: false",
        ] {
            assert!(guide.contains(phrase), "{phrase}");
        }
        assert!(!guide.contains("fails twice"));
    }
    let core = browser_skill_core(|_| true);
    assert!(core.contains("all page renders") && core.contains("child briefs"));
    assert!(!core.contains("failed twice"));
}
