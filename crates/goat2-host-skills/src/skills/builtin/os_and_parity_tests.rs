// OS-profile, playbook, phone and artifact cases of `skills::builtin::tests`,
// `include!`d by `tests.rs` so every test keeps its `skills::builtin::tests::*` path.

#[test]
fn computer_use_l0_core_fits_1200_byte_budget_and_enforces_2_tier_refusal_policy() {
    assert!(
        COMPUTER_USE_SKILL_CORE.len() <= 1_200,
        "COMPUTER_USE_SKILL_CORE exceeded 1,200 B cap: {} B",
        COMPUTER_USE_SKILL_CORE.len()
    );
    for profile in HostOsProfile::ALL {
        let core = computer_use_skill_core(profile);
        assert!(
            core.len() <= 1_200,
            "L0 <computer_use> for {:?} exceeded 1,200 B cap: {} B\n{core}",
            profile,
            core.len()
        );
        assert!(core.starts_with("<computer_use>\n"));
        assert!(core.ends_with("\n</computer_use>"));
        assert!(
            core.contains(&format!("[{}]", profile.tag())),
            "L0 core missing OS tag [{}] for {profile:?}",
            profile.tag()
        );
        for required in [
            "screen.tab()",
            "screen.app()",
            "OS/guard stops (ask person)",
            "permission denied",
            "user_in_control",
            "excluded/private/secret surface",
            "lock screen",
            "Tier 2",
            "driver_refused",
            "not_editable",
            "window_not_key",
            "input_busy",
            "control_unsupported",
            "DO NOT STOP",
            "RefusedResult",
            "confirm/plan guard",
            "verdict: \"unverifiable\"",
            "NEVER confirmation",
        ] {
            assert!(
                core.contains(required),
                "L0 core for {profile:?} missing required token `{required}`:\n{core}"
            );
        }
        assert!(!core.contains("Tier 1 Hard-Block"));
    }
}

#[test]
fn computer_use_windows_and_linux_profiles_never_leak_macos_clutter() {
    assert_eq!(
        HostOsProfile::detect_linux(None, Some("x11")),
        HostOsProfile::LinuxX11
    );
    // Explicit XDG_SESSION_TYPE=x11 overrides a stale WAYLAND_DISPLAY (matching desktop & permissions).
    assert_eq!(
        HostOsProfile::detect_linux(Some("wayland-0"), Some("x11")),
        HostOsProfile::LinuxX11
    );
    assert_eq!(
        HostOsProfile::detect_linux(Some("wayland-0"), None),
        HostOsProfile::LinuxWayland
    );
    assert_eq!(
        HostOsProfile::detect_linux(Some("wayland-0"), Some("tty")),
        HostOsProfile::LinuxWayland
    );
    assert_eq!(
        HostOsProfile::detect_linux(None, Some("wayland")),
        HostOsProfile::LinuxWayland
    );

    let macos_only_tokens = [
        "Finder",
        "TextEdit",
        "Preview",
        "AXTextArea",
        "AXStaticText",
        "AXOpen",
        "AXWebArea",
        "AppleScript",
        "DontSaveButton",
        "com.apple.",
        "cmd+",
    ];

    for profile in [
        HostOsProfile::Windows,
        HostOsProfile::LinuxX11,
        HostOsProfile::LinuxWayland,
    ] {
        let core = computer_use_skill_core(profile);
        let skill_md = computer_use_skill_md_for_os(profile);
        let apps_md = computer_use_apps_reference_for_os(profile);
        for (surface, text) in [
            ("core", core.as_str()),
            ("SKILL.md", skill_md.as_str()),
            ("apps.md", apps_md.as_str()),
        ] {
            for leak in macos_only_tokens {
                assert!(
                    !text.contains(leak),
                    "{profile:?} {surface} leaked macOS-only token `{leak}`"
                );
            }
        }
    }
}

#[test]
fn excluded_apps_are_never_recommended_as_cua_targets_and_playbooks_materialize() {
    // Excluded apps must never appear as recommended target tutorials or examples.
    let forbidden_target_patterns = [
        "### System Settings",
        "System Settings (lazy panes",
        "System Settings, TextEdit",
        "com.apple.systempreferences",
    ];
    let surfaces: Vec<(String, String)> = [
        (
            "COMPUTER_USE_SKILL_CORE".to_owned(),
            COMPUTER_USE_SKILL_CORE.to_owned(),
        ),
        (
            "SCREEN_CODE_SKILL_MD".to_owned(),
            SCREEN_CODE_SKILL_MD.to_owned(),
        ),
        (
            "COMPUTER_USE_APPS_REFERENCE_MD".to_owned(),
            COMPUTER_USE_APPS_REFERENCE_MD.to_owned(),
        ),
    ]
    .into_iter()
    .chain(HostOsProfile::ALL.into_iter().flat_map(|p| {
        [
            (format!("core({p:?})"), computer_use_skill_core(p)),
            (format!("skill_md({p:?})"), computer_use_skill_md_for_os(p)),
            (
                format!("apps_md({p:?})"),
                computer_use_apps_reference_for_os(p),
            ),
        ]
    }))
    .chain(
        CUA_PLAYBOOK_FILES
            .iter()
            .map(|&(name, body)| (name.to_owned(), body.to_owned())),
    )
    .collect();

    for (label, text) in &surfaces {
        for pat in forbidden_target_patterns {
            assert!(
                !text.contains(pat),
                "DF-603 regression: `{label}` must not recommend excluded app pattern `{pat}`"
            );
        }
    }

    // All 5 L3 playbooks materialize cleanly under computer-use/ and screen-code/.
    let tmp = tempfile::tempdir().unwrap();
    let caps = BuiltInSkillCapabilities {
        screen_capable: true,
        browser_available: true,
        computer_use_available: true,
        code_mode_available: false,
        artifacts_available: false,
    };
    let skills = build_session_skills(tmp.path(), &caps, &[], Vec::new(), |_| true);
    let cua_dir = skills
        .computer_use_skill_path
        .as_ref()
        .unwrap()
        .parent()
        .unwrap();
    let sc_dir = skills
        .screen_code_skill_path
        .as_ref()
        .unwrap()
        .parent()
        .unwrap();
    assert_eq!(CUA_PLAYBOOK_FILES.len(), 5);
    for &(rel, _) in CUA_PLAYBOOK_FILES {
        for dir in [cua_dir, sc_dir] {
            let p = dir.join(rel);
            assert!(p.is_file(), "missing materialized playbook {}", p.display());
            assert!(
                !fs::read_to_string(&p).unwrap().trim().is_empty(),
                "empty playbook {}",
                p.display()
            );
        }
    }
}

#[test]
fn phone_use_skill_is_registered_loadable_and_covers_safety_and_recipes() {
    assert!(is_registered_built_in_skill_name("phone-use"));
    assert!(PHONE_USE_SKILL_CORE.len() < 1_000);
    assert!(!PHONE_USE_SKILL_CORE.contains('$'));
    assert!(!PHONE_USE_SKILL_MD.contains('$'));
    assert!(!PHONE_USE_REFERENCE_MD.contains('$'));

    // Loadable on demand via named_built_in_skill_body_by_name and GlobalSkills turn resolution.
    let body = named_built_in_skill_body_by_name("phone-use", |_| true)
        .expect("phone-use built-in skill must be loadable");
    assert!(body.starts_with("---\nname: phone-use\n"));

    let tmp = tempfile::tempdir().unwrap();
    let skills = crate::skills::GlobalSkills::for_data_dir(tmp.path());
    let inv = skills.list_unified(&crate::skills::SkillListOptions {
        include_built_in: true,
        ..Default::default()
    });
    assert!(
        inv.skills
            .iter()
            .any(|s| s.slug.as_deref() == Some("phone-use") && s.enabled),
        "list_unified(include_built_in: true) must register phone-use"
    );
    let ctx = crate::skills::TurnSkillContext::default();
    let injected = skills.read_for_turn_with_roots(&["phone-use".into()], &ctx, |_| true);
    assert!(injected.contains("<goat_skill name=\"phone-use\">"));
    assert!(injected.contains("screen.phone()"));

    // Disabled phone-use is withheld both in turn resolution and session materialization.
    let disabled_ctx = crate::skills::TurnSkillContext {
        disabled_built_in_skills: &["phone-use".to_owned()],
        ..Default::default()
    };
    assert!(skills
        .read_for_turn_with_roots(&["phone-use".into()], &disabled_ctx, |_| true)
        .is_empty());

    let caps = BuiltInSkillCapabilities {
        screen_capable: true,
        browser_available: false,
        computer_use_available: false,
        code_mode_available: false,
        artifacts_available: false,
    };
    let session = build_session_skills(tmp.path(), &caps, &[], Vec::new(), |_| true);
    assert!(session.built_in_skills.iter().any(|s| s == "phone-use"));
    let phone_dir = tmp.path().join(BUILTIN_SKILLS_DIR_NAME).join("phone-use");
    assert!(phone_dir.join("SKILL.md").is_file());
    assert!(phone_dir.join("references/phone.md").is_file());
    assert!(session.skill_dirs.contains(&phone_dir));
    assert_eq!(
        session.phone_use_skill_path.as_deref(),
        Some(phone_dir.join("SKILL.md").as_path()),
        "phone-use SKILL.md path must reach SessionSkills for the <phone_use> guide pointer"
    );

    let disabled_session =
        build_session_skills(tmp.path(), &caps, &["phone-use".into()], Vec::new(), |_| {
            true
        });
    assert!(!disabled_session
        .built_in_skills
        .iter()
        .any(|s| s == "phone-use"));
    assert!(!disabled_session.skill_dirs.contains(&phone_dir));
    assert!(disabled_session.phone_use_skill_path.is_none());

    // Phone-Use-first rule: the resident core is repeated verbatim in SKILL.md and routes
    // iPhone / iOS Simulator / Android emulator UI through screen.phone(), never raw adb/simctl.
    assert!(PHONE_USE_SKILL_MD.contains(PHONE_USE_SKILL_CORE));
    for required in [
        "iOS Simulator",
        "Android emulator",
        "`device.open`",
        "`screen.phone()`",
        "never raw `adb shell input/screencap/uiautomator` or `xcrun simctl io/ui`",
        "`adb reverse`",
        "reported fallback",
    ] {
        assert!(
            PHONE_USE_SKILL_CORE.contains(required),
            "PHONE_USE_SKILL_CORE missing Phone-Use-first rule part `{required}`"
        );
    }
    let combined = format!("{PHONE_USE_SKILL_MD}\n{PHONE_USE_REFERENCE_MD}");
    for required in [
        "screen.phone()",
        "agent-iphone",
        "phone.claimControl()",
        "preempt",
        "owner",
        "privacy curtain",
        "AXSecureTextField",
        "FLAG_SECURE",
        "taint_abort",
        "phone.fillSecret",
        "waitAuth",
        "INJECT_EVENTS",
        "semclipboard",
    ] {
        assert!(
            combined.contains(required),
            "phone-use skill/reference missing `{required}`"
        );
    }
}

#[test]
fn the_artifacts_skill_materializes_only_with_the_store_listed_and_enabled() {
    let tmp = tempfile::tempdir().unwrap();
    let caps = BuiltInSkillCapabilities {
        artifacts_available: true,
        ..Default::default()
    };
    let on = build_session_skills(tmp.path(), &caps, &[], Vec::new(), |p| {
        p == "artifact.create"
    });
    assert!(on.built_in_skills.iter().any(|s| s == "artifacts"));
    let path = on.artifacts_skill_path.clone().expect("materialized");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), ARTIFACTS_SKILL_MD);
    assert!(on
        .skill_dirs
        .contains(&path.parent().unwrap().to_path_buf()));
    assert!(on
        .safe_env()
        .iter()
        .any(|(k, _)| k == "GOAT_ARTIFACTS_SKILL_PATH"));
    for (caps, listed, disabled) in [
        (BuiltInSkillCapabilities::default(), true, false),
        (caps, false, false),
        (caps, true, true),
    ] {
        let disabled: Vec<String> = if disabled {
            vec!["artifacts".into()]
        } else {
            Vec::new()
        };
        let off = build_session_skills(tmp.path(), &caps, &disabled, Vec::new(), |_| listed);
        assert!(!off.built_in_skills.iter().any(|s| s == "artifacts"));
        assert!(off.artifacts_skill_path.is_none());
    }
    assert!(ARTIFACTS_SKILL_MD.starts_with("---\nname: artifacts\n"));
    assert!(ARTIFACTS_SKILL_MD.contains("GOAT_UNTRUSTED_ARTIFACT_BEGIN"));
}

#[test]
fn artifacts_skill_documents_path_and_gates_code_mode_guidance_without_race() {
    let tmp = tempfile::tempdir().unwrap();
    let off_caps = BuiltInSkillCapabilities {
        artifacts_available: true,
        code_mode_available: false,
        ..Default::default()
    };
    let on_caps = BuiltInSkillCapabilities {
        artifacts_available: true,
        code_mode_available: true,
        ..Default::default()
    };

    let off = build_session_skills(tmp.path(), &off_caps, &[], Vec::new(), |p| {
        p == "artifact.create" || p == "code.run"
    });
    let on = build_session_skills(tmp.path(), &on_caps, &[], Vec::new(), |p| {
        p == "artifact.create" || p == "code.run"
    });

    let off_path = off.artifacts_skill_path.expect("artifacts off materialized");
    let on_path = on.artifacts_skill_path.expect("artifacts on materialized");
    assert_ne!(
        off_path, on_path,
        "concurrent Code-Mode-on and Code-Mode-off sessions must not clobber the same SKILL.md"
    );

    let off_body = std::fs::read_to_string(&off_path).unwrap();
    let on_body = std::fs::read_to_string(&on_path).unwrap();

    for body in [&off_body, &on_body] {
        assert!(body.contains("artifact.create"), "{body}");
        assert!(body.contains("artifact.update"), "{body}");
        assert!(body.contains("artifact.promote"), "{body}");
        assert!(body.contains("path"), "{body}");
        assert!(body.contains("capabilities"), "{body}");
        assert!(body.contains("window.goat.storage"), "{body}");
    }

    assert!(
        !off_body.contains("goat.call"),
        "Code-Mode-off artifacts guide must not recommend goat.call: {off_body}"
    );
    assert!(
        on_body.contains("goat.call") && on_body.contains("goat_run") && on_body.contains("goat_screen_run"),
        "Code-Mode-on artifacts guide should mention goat.call in goat_run and warn against goat_screen_run: {on_body}"
    );
}

#[test]
fn computer_use_skills_and_references_cover_denylist_killswitch_umbriel_hyprland_and_inter_field() {
    // Hard denylist (`computer_denylist_refused`) across all OS computer-use SKILL.md, apps.md, and errors.md.
    for profile in HostOsProfile::ALL {
        let skill_md = computer_use_skill_md_for_os(profile);
        let apps_md = computer_use_apps_reference_for_os(profile);
        assert!(
            skill_md.contains("computer_denylist_refused"),
            "{profile:?} computer-use SKILL.md missing `computer_denylist_refused`"
        );
        assert!(
            apps_md.contains("computer_denylist_refused"),
            "{profile:?} references/apps.md missing `computer_denylist_refused`"
        );
    }
    assert!(
        SCREEN_ERRORS_REFERENCE_MD.contains("computer_denylist_refused"),
        "references/errors.md missing `computer_denylist_refused`"
    );

    // macOS Escape killswitch (`input_cancelled`) and Electron SIGUSR1 safety stay in macOS surfaces only.
    let mac_md = computer_use_skill_md_for_os(HostOsProfile::MacOs);
    let mac_apps = computer_use_apps_reference_for_os(HostOsProfile::MacOs);
    for token in ["input_cancelled", "SIGUSR1"] {
        assert!(
            mac_md.contains(token),
            "macOS computer-use SKILL.md missing `{token}`"
        );
        assert!(
            mac_apps.contains(token),
            "macOS references/apps.md missing `{token}`"
        );
    }
    // Linux Wayland Umbriel (`UMBRIEL_SOCKET`) and Hyprland >= 0.57 plugin ABI (`linux_hyprland_plugin_abi`).
    let wayland_md = computer_use_skill_md_for_os(HostOsProfile::LinuxWayland);
    let linux_apps = computer_use_apps_reference_for_os(HostOsProfile::LinuxWayland);
    for token in [
        "UMBRIEL_SOCKET",
        "linux_hyprland_plugin_abi",
        "window->backend().pid()",
    ] {
        assert!(
            wayland_md.contains(token),
            "Linux Wayland computer-use SKILL.md missing `{token}`"
        );
        assert!(
            linux_apps.contains(token),
            "Linux references/apps.md missing `{token}`"
        );
    }
    assert!(
        SCREEN_ERRORS_REFERENCE_MD.contains("linux_hyprland_plugin_abi"),
        "references/errors.md missing `linux_hyprland_plugin_abi`"
    );
    assert!(
        SCREEN_ERRORS_REFERENCE_MD.contains("inter_field_fresh_view_blocked"),
        "references/errors.md missing `inter_field_fresh_view_blocked`"
    );
}

#[test]
fn phone_use_skills_and_references_cover_alpha20_flag_secure_key_chords_and_driver_refusals() {
    assert!(!PHONE_USE_SKILL_CORE.contains('$'));
    assert!(!PHONE_USE_SKILL_MD.contains('$'));
    assert!(!PHONE_USE_REFERENCE_MD.contains('$'));

    for (label, text) in [
        ("PHONE_USE_SKILL_MD", PHONE_USE_SKILL_MD),
        ("references/phone.md", PHONE_USE_REFERENCE_MD),
    ] {
        for required in [
            "allow-flag-secure",
            "flagSecureAllowedByHost",
            "keyChords",
            "unsupported_key_chord",
            "input_injector_busy",
            "input_injector_unavailable",
            "driver_not_sent",
            "driverDiagnostics",
            "operator_only",
            "ax_timeout",
            "secure_screen_active",
            "active_call_in_progress",
            "target_obscured_by_ime",
            "unknown_action_effect",
        ] {
            assert!(
                text.contains(required),
                "{label} missing required phone guidance token `{required}`"
            );
        }
    }
}
