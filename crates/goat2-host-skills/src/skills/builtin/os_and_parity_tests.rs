// OS-profile, playbook, browser, phone and parity cases of `skills::builtin::tests`,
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

    // Verify restored Windows guidance.
    let win_md = computer_use_skill_md_for_os(HostOsProfile::Windows);
    let win_apps = computer_use_apps_reference_for_os(HostOsProfile::Windows);
    for token in [
        "ctrl",
        "alt",
        "UIA",
        "stale_basis",
        "UAC",
        "UIPI",
        "Session 0",
    ] {
        assert!(
            win_md.contains(token) && win_apps.contains(token),
            "Windows profile missing `{token}`"
        );
    }

    // Verify restored Linux X11 & Wayland guidance.
    let x11_md = computer_use_skill_md_for_os(HostOsProfile::LinuxX11);
    for token in ["ctrl", "alt", "X11", "AT-SPI", "background_unavailable"] {
        assert!(
            x11_md.contains(token),
            "Linux X11 SKILL.md missing `{token}`"
        );
    }
    let wayland_md = computer_use_skill_md_for_os(HostOsProfile::LinuxWayland);
    for token in [
        "ctrl",
        "alt",
        "Wayland",
        "AT-SPI",
        "portal",
        "background_unavailable",
    ] {
        assert!(
            wayland_md.contains(token),
            "Linux Wayland SKILL.md missing `{token}`"
        );
    }
    let linux_apps = computer_use_apps_reference_for_os(HostOsProfile::LinuxWayland);
    for token in [
        "ctrl",
        "alt",
        "X11",
        "Wayland",
        "AT-SPI",
        "portal",
        "background_unavailable",
    ] {
        assert!(
            linux_apps.contains(token),
            "Linux apps.md missing `{token}`"
        );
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
fn browser_skill_guidance_fixes_all_six_verified_contradictions() {
    let browser_md = browser_skill_md(|_| true);

    // None of the 6 stale contradictions may appear anywhere in bundled skills/references.
    let stale_contradictions = [
        "may block until the call deadline",
        "may block until the call's deadline",
        "An exception inside the page returns `unknown_outcome`",
        "An exception thrown inside the page comes back as `unknown_outcome`",
        "do not pass a raw `listTabs()` entry object directly",
        "Do not pass a raw `screen.listTabs()` entry object directly",
        "never a raw `listTabs()` entry object",
        "A target does not take x",
        "may return empty on Chromium's closed Shadow DOM PDF viewer",
    ];
    for (label, text) in [
        ("SCREEN_CODE_SKILL_MD", SCREEN_CODE_SKILL_MD),
        ("browser_skill_md", browser_md.as_str()),
        ("references/sites.md", BROWSER_SITES_REFERENCE_MD),
        ("references/workflows.md", SCREEN_WORKFLOWS_REFERENCE_MD),
        ("references/errors.md", SCREEN_ERRORS_REFERENCE_MD),
    ] {
        for stale in stale_contradictions {
            assert!(
                !text.contains(stale),
                "{label} still contains stale browser contradiction `{stale}`"
            );
        }
    }

    // Verify all 6 synced browser capabilities + Korean web handoffs & UI recipes.
    for (label, text) in [
        ("SCREEN_CODE_SKILL_MD", SCREEN_CODE_SKILL_MD),
        ("browser_skill_md", browser_md.as_str()),
        ("references/sites.md", BROWSER_SITES_REFERENCE_MD),
    ] {
        for required in [
            "non-blockingly",
            "window.prompt()",
            "evaluation_failed",
            "document.cookie",
            "cookieStore",
            "redaction_refused",
            "__LIST_TAB_SUMMARY_KEYS",
            "target=\"_blank\"",
            "listTabs()",
            ":popup:<n>",
            "PDF",
            "tab.read()",
            "tab.fetch(url",
        ] {
            assert!(
                text.contains(required),
                "{label} missing required synced browser token `{required}`"
            );
        }
    }

    // Positional tab.drag({x, y}, {x, y}) documented in browser_skill_md and workflows.md.
    assert!(browser_md.contains("tab.drag({ x: 100, y: 200 }, { x: 300, y: 200 })"));
    assert!(
        SCREEN_WORKFLOWS_REFERENCE_MD.contains("tab.drag({ x: 100, y: 200 }, { x: 300, y: 200 })")
    );
    assert!(SCREEN_WORKFLOWS_REFERENCE_MD.contains("__LIST_TAB_SUMMARY_KEYS"));
    assert!(SCREEN_ERRORS_REFERENCE_MD.contains("`evaluation_failed`"));
    assert!(SCREEN_ERRORS_REFERENCE_MD.contains("`document.cookie`"));

    // Korean web handoff boundaries, UI recipes, and observe({ screenshot: true }) ahead of screenshot().
    for required in [
        "PASS / 카카오 / 토스",
        "공동·금융인증서",
        "가상 보안키패드",
        "PG 결제",
        "Akamai / Cloudflare / Turnstile / CAPTCHA",
        "Homepage-first anti-WAF",
        "alone in its turn",
        "multi-tier",
        "datepickers",
        "infinite scroll",
        "오늘 하루 보지 않기",
    ] {
        assert!(
            BROWSER_SITES_REFERENCE_MD.contains(required),
            "references/sites.md missing Korean web / UI recipe `{required}`"
        );
    }
    let obs_shot_pos = BROWSER_SITES_REFERENCE_MD
        .find("tab.observe({ screenshot: true })")
        .expect("sites.md mentions tab.observe({ screenshot: true })");
    let standalone_shot_pos = BROWSER_SITES_REFERENCE_MD
        .find("tab.screenshot()")
        .expect("sites.md mentions tab.screenshot()");
    assert!(
        obs_shot_pos < standalone_shot_pos,
        "sites.md should list tab.observe({{ screenshot: true }}) ahead of standalone tab.screenshot()"
    );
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
    assert!(PHONE_USE_SKILL_MD.contains("## Phone Use first"));
    assert!(PHONE_USE_SKILL_MD.contains("file or fix the Phone Use bug"));

    // Verify required PhoneUse safety boundaries, recipes, and recovery playbooks.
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
        "{ ref, snapshotId? }",
        "App Switcher",
        "Control Center",
        "Notification Center",
        "waitAuth",
        "INJECT_EVENTS",
        "semclipboard",
        "await phone.describe()",
        "portrait_upside_down",
        "screen.emitImage",
        "screenshotsDropped",
    ] {
        assert!(
            combined.contains(required),
            "phone-use skill/reference missing `{required}`"
        );
    }
    assert!(
        PHONE_USE_SKILL_MD.contains("screen.emitImage"),
        "phone-use SKILL.md must document screen.emitImage for multi-screenshot cells"
    );
    assert!(
        PHONE_USE_REFERENCE_MD.contains("screen.emitImage"),
        "references/phone.md must document screen.emitImage for multi-screenshot cells"
    );
    assert!(
        !combined.contains("agent-device"),
        "retired external agent-device CLI must not appear in phone-use skill/reference"
    );

    // Fast mobile dev loop: the on-demand SKILL.md and phone.md steer app UI iteration to Fast
    // Refresh, hot reload, incremental builds and headless snapshots, with a rebuild circuit
    // breaker; the resident core stays free of it (prompt budget).
    for required in [
        "## Fast mobile dev loop (avoid rebuild loops)",
        "Fast Refresh",
        "-derivedDataPath",
        "--build-cache",
        "Roborazzi",
        "fullRestart: false",
        "--pid-file",
        "Rebuild circuit breaker",
        "never a third identical run",
        "references/phone.md section 5",
    ] {
        assert!(
            PHONE_USE_SKILL_MD.contains(required),
            "PHONE_USE_SKILL_MD missing fast dev loop part `{required}`"
        );
    }
    for required in [
        "## 5. Fast mobile dev and visual iteration loop (avoid rebuild loops)",
        "fingerprint:generate",
        "test-without-building",
        "verifyRoborazziDebug",
        "verifyPaparazziDebug",
        "\"fullRestart\":false",
        "### Rebuild circuit breaker",
        "Never start a third identical run",
    ] {
        assert!(
            PHONE_USE_REFERENCE_MD.contains(required),
            "references/phone.md missing fast dev loop part `{required}`"
        );
    }
    assert!(!PHONE_USE_SKILL_CORE.contains("Fast Refresh"));

    // screen-code L0 & L2 document screen.phone() alongside screen.tab() and screen.app().
    assert!(SCREEN_CODE_SKILL_CORE.contains("screen.tab()"));
    assert!(SCREEN_CODE_SKILL_CORE.contains("screen.app()"));
    assert!(SCREEN_CODE_SKILL_CORE.contains("screen.phone()"));
    assert!(SCREEN_CODE_SKILL_MD.contains("references/phone.md"));
    assert!(SCREEN_CODE_SKILL_MD.contains("screen.phone()"));
}

#[test]
fn computer_use_skill_documents_accurate_api_naming_query_and_bring_to_front() {
    for profile in HostOsProfile::ALL {
        let core = computer_use_skill_core(profile);
        let md = computer_use_skill_md_for_os(profile);
        assert!(
            !core.contains("foreground: true"),
            "L0 <computer_use> for {profile:?} must not suggest `foreground: true` as a click/adapt option:\n{core}"
        );
        for required in [
            "bundleId",
            "windowId",
            "observe({ query:",
            "app.bringToFront()",
        ] {
            assert!(
                core.contains(required),
                "L0 <computer_use> for {profile:?} missing `{required}`:\n{core}"
            );
            assert!(
                md.contains(required),
                "computer-use SKILL.md for {profile:?} missing `{required}`"
            );
        }
        assert!(md.contains("imageRef"));
        assert!(md.contains("visible image blocks"));
    }

    // macOS profile documents windowless apps opening via File -> New and Chromium AXWebArea stall.
    let mac_md = computer_use_skill_md_for_os(HostOsProfile::MacOs);
    assert!(mac_md.contains("TextEdit"));
    assert!(mac_md.contains("Preview"));
    assert!(mac_md.contains("Finder"));
    assert!(mac_md.contains("[\"File\", \"New\"]"));
    assert!(mac_md.contains("AXWebArea"));
}

#[test]
fn single_source_of_truth_runtime_parity_across_skills_and_references() {
    let browser_md = browser_skill_md(|_| true);
    let mac_cua_md = computer_use_skill_md_for_os(HostOsProfile::MacOs);

    let all_surfaces: Vec<(&str, String)> = vec![
        ("SCREEN_CODE_SKILL_CORE", SCREEN_CODE_SKILL_CORE.to_owned()),
        ("SCREEN_CODE_SKILL_MD", SCREEN_CODE_SKILL_MD.to_owned()),
        ("CODE_MODE_SKILL_CORE", CODE_MODE_SKILL_CORE.to_owned()),
        ("CODE_MODE_SKILL_MD", CODE_MODE_SKILL_MD.to_owned()),
        ("browser_skill_md", browser_md.clone()),
        ("computer_use_skill_md(macOS)", mac_cua_md.clone()),
        ("PHONE_USE_SKILL_CORE", PHONE_USE_SKILL_CORE.to_owned()),
        ("PHONE_USE_SKILL_MD", PHONE_USE_SKILL_MD.to_owned()),
        ("references/sites.md", BROWSER_SITES_REFERENCE_MD.to_owned()),
        (
            "references/workflows.md",
            SCREEN_WORKFLOWS_REFERENCE_MD.to_owned(),
        ),
        (
            "references/errors.md",
            SCREEN_ERRORS_REFERENCE_MD.to_owned(),
        ),
        (
            "references/apps.md",
            COMPUTER_USE_APPS_REFERENCE_MD.to_owned(),
        ),
        ("references/phone.md", PHONE_USE_REFERENCE_MD.to_owned()),
        (
            "playbooks/electron-webview.md",
            PLAYBOOK_ELECTRON_WEBVIEW_MD.to_owned(),
        ),
        (
            "playbooks/multi-window-appkit.md",
            PLAYBOOK_MULTI_WINDOW_APPKIT_MD.to_owned(),
        ),
        (
            "playbooks/xpc-sheets-dialogs.md",
            PLAYBOOK_XPC_SHEETS_DIALOGS_MD.to_owned(),
        ),
    ];

    // Zero stale goat_preview_*, zero nonexistent windows.opened, zero false select/observe claims.
    for (label, text) in &all_surfaces {
        for forbidden in [
            "goat_preview_",
            "windows.opened",
            "Multi-select is not supported",
            "Tab observations always return a full snapshot",
            "Tab observations return a full snapshot",
            "default 64 total calls per cell",
            "Runs up to 8 **read-only**",
        ] {
            assert!(
                !text.contains(forbidden),
                "{label} still contains drifted text `{forbidden}`"
            );
        }
    }

    // Exact RefusedResult fields from prelude.js in errors.md.
    for field in [
        "recoverable",
        "effectStarted",
        "nothingSent",
        "code",
        "refusalCode",
        "recoveryAction",
        "reason",
        "nextStep",
        "nextCall",
        "playbook",
        "retryAfterMs",
        "warnings",
        "result",
    ] {
        assert!(
            SCREEN_ERRORS_REFERENCE_MD.contains(field),
            "references/errors.md missing exact prelude.js RefusedResult field `{field}`"
        );
    }

    // Main phone refusal codes + uncatchable taint_abort; phone_contract_tests.rs checks every code.
    for (label, text) in [
        ("references/errors.md", SCREEN_ERRORS_REFERENCE_MD),
        ("references/phone.md", PHONE_USE_REFERENCE_MD),
    ] {
        for code in [
            "taint_abort",
            "privacy_curtain_active",
            "stale_control_epoch",
            "control_locked",
            "control_paused",
            "emergency_stopped",
            "tainted_session",
            "stale_reference",
            "wait_auth_pending",
            "incoming_call_active",
            "no_secure_target_detected",
            "device_not_found",
            "invalid_argument",
            "policy_denied",
        ] {
            assert!(
                text.contains(code),
                "{label} missing phone refusal/abort code `{code}`"
            );
        }
    }

    // P0 #2 arg-order trap documented across all phone-facing surfaces.
    for (label, text) in [
        ("PHONE_USE_SKILL_CORE", PHONE_USE_SKILL_CORE),
        ("PHONE_USE_SKILL_MD", PHONE_USE_SKILL_MD),
        ("SCREEN_CODE_SKILL_MD", SCREEN_CODE_SKILL_MD),
        ("references/phone.md", PHONE_USE_REFERENCE_MD),
        ("references/workflows.md", SCREEN_WORKFLOWS_REFERENCE_MD),
    ] {
        assert!(
            text.contains("phone.type("),
            "{label} must document phone.type(target, text) arg order"
        );
    }

    // P0 #6 tab diff mode & P0 #7 multi-select documented.
    for (label, text) in [
        ("browser_skill_md", browser_md.as_str()),
        ("references/sites.md", BROWSER_SITES_REFERENCE_MD),
    ] {
        assert!(
            text.contains("diff: true"),
            "{label} missing tab diff: true"
        );
        assert!(
            text.contains("diff: false"),
            "{label} missing tab diff: false"
        );
        assert!(
            text.contains("fullPage"),
            "{label} missing tab fullPage option"
        );
        assert!(
            text.contains("string[]"),
            "{label} missing multi-select string[]"
        );
    }

    // P0 #8 code-mode exact limits (128 calls, 32 parallel/pending, 16/tool) & full goat.* API.
    for required in [
        "128",
        "32",
        "16 calls per distinct canonical tool",
        "goat.call",
        "goat.parallel",
        "goat.describe",
        "goat.task",
        "goat.store",
        "goat.load",
        "goat.delete",
        "goat.notify",
        "goat.withBudget",
        "goat.BudgetExceeded",
        "16 KiB",
    ] {
        assert!(
            CODE_MODE_SKILL_MD.contains(required),
            "CODE_MODE_SKILL_MD missing `{required}`"
        );
    }

    // Canonical Turn-1 Cheat Sheet in all 4 screen/domain skills.
    for (label, text) in [
        ("SCREEN_CODE_SKILL_MD", SCREEN_CODE_SKILL_MD),
        ("browser_skill_md", browser_md.as_str()),
        ("computer_use_skill_md(macOS)", mac_cua_md.as_str()),
        ("PHONE_USE_SKILL_MD", PHONE_USE_SKILL_MD),
    ] {
        assert!(
            text.contains("Canonical Turn-1 Cheat Sheet"),
            "{label} missing Canonical Turn-1 Cheat Sheet"
        );
    }

    // Unified 4-surface routing ladder in <screen_code> L0.
    assert!(SCREEN_CODE_SKILL_CORE.contains("shell/API (data, plumbing) > `screen.tab()`"));
    assert!(SCREEN_CODE_SKILL_CORE
        .contains("UI via `screen.phone()`; `adb`/`simctl` input only as a reported fallback"));
    assert!(SCREEN_CODE_SKILL_CORE.contains("`screen.app()`"));
    assert!(SCREEN_CODE_SKILL_CORE.contains("`screen.phone()`"));

    // Every public prelude.js / goat_prelude.js method documented across combined skill corpus.
    let corpus: String = all_surfaces
        .iter()
        .map(|(_, s)| s.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for method in [
        "screen.discover(",
        "screen.tab(",
        "screen.openTab(",
        "screen.listTabs(",
        "screen.app(",
        "screen.phone(",
        "screen.launch(",
        "screen.menuBarExtras(",
        "screen.cursor.state(",
        "screen.cursor.setEnabled(",
        "tab.observe(",
        "tab.read(",
        "tab.fetch(",
        "tab.status(",
        "tab.claim(",
        "tab.keep(",
        "tab.type(",
        "tab.select(",
        "tab.upload(",
        "tab.drag(",
        "tab.dialog(",
        "tab.evaluate(",
        "tab.logs(",
        "tab.waitFor(",
        "tab.fillSecret(",
        "tab.fillLogin(",
        "tab.fillOneTimeCode(",
        "tab.fillCard(",
        "app.observe(",
        "app.click(",
        "app.type(",
        "app.press(",
        "app.setValue(",
        "app.menu(",
        "app.bringToFront(",
        "app.endForeground(",
        "app.waitFor(",
        "selectText(",
        "phone.describe(",
        "phone.observe(",
        "phone.tap(",
        "phone.type(",
        "phone.swipe(",
        "phone.press(",
        "phone.openApp(",
        "phone.fillSecret(",
        "phone.claimControl(",
        "phone.releaseControl(",
        "phone.emergencyStop(",
        "goat.call(",
        "goat.parallel(",
        "goat.describe(",
        "goat.task(",
        "goat.store(",
        "goat.load(",
        "goat.delete(",
        "goat.notify(",
        "goat.withBudget(",
    ] {
        assert!(
            corpus.contains(method),
            "combined built-in skills & references missing public method `{method}`"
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
fn b7_browser_and_screen_code_skills_match_live_b5_b7_capabilities() {
    let browser_md = browser_skill_md(|_| true);
    for stale in [
        "takes strings only, never a RegExp",
        "Cells have no `setTimeout`",
    ] {
        assert!(
            !browser_md.contains(stale),
            "browser SKILL.md still contains stale claim: {stale}"
        );
        assert!(
            !SCREEN_CODE_SKILL_MD.contains(stale),
            "screen-code SKILL.md still contains stale claim: {stale}"
        );
    }
    for required in ["RegExp", "Page.fileChooserOpened", "recentAlerts"] {
        assert!(
            browser_md.contains(required),
            "browser SKILL.md missing B5-B7 capability: {required}"
        );
    }
    assert!(
        SCREEN_CODE_SKILL_MD.contains("setTimeout"),
        "screen-code SKILL.md missing bounded setTimeout documentation"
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
    for profile in [
        HostOsProfile::Windows,
        HostOsProfile::LinuxX11,
        HostOsProfile::LinuxWayland,
    ] {
        let apps_md = computer_use_apps_reference_for_os(profile);
        assert!(
            !apps_md.contains("AXWebArea"),
            "{profile:?} apps.md leaked macOS `AXWebArea`"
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
            "Samsung One UI",
            "bare-hex",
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

    for required in [
        "input_injector_busy",
        "input_injector_unavailable",
        "driver_not_sent",
        "driverDiagnostics",
        "operator_only",
        "ax_timeout",
        "secure_screen_active",
        "active_call_in_progress",
        "target_obscured_by_ime",
        "unsupported_key_chord",
        "unknown_action_effect",
    ] {
        assert!(
            SCREEN_ERRORS_REFERENCE_MD.contains(required),
            "references/errors.md missing phone refusal/diagnostics token `{required}`"
        );
    }
}

#[test]
fn menu_and_state_mark_guidance_is_in_the_skill_and_its_references() {
    let mac = computer_use_skill_md_for_os(HostOsProfile::MacOs);
    assert!(mac.contains("menus stay closed"));
    assert!(mac.contains("`menu_item_disabled`"));
    for profile in HostOsProfile::ALL {
        let md = computer_use_skill_md_for_os(profile);
        for mark in ["`[on]`", "`[off]`", "`[selected]`"] {
            assert!(md.contains(mark), "{profile:?} lacks {mark}");
        }
    }
    let workflows = include_str!("../references/workflows.md");
    let errors = include_str!("../references/errors.md");
    let apps = include_str!("../references/apps.md");
    let playbook = include_str!("../references/playbooks/multi-window-appkit.md");
    assert!(workflows.contains("`[on]`") && workflows.contains("`[off]`"));
    // Each place that names the refusal's own rule also keeps the agent out of the foreground.
    for (name, text, rule) in [
        ("skill", mac.as_str(), "do not take the foreground"),
        ("workflows", workflows, "Do not call `app.bringToFront()`"),
        ("errors", errors, "Do not call `app.bringToFront()`"),
        ("apps", apps, "Do not call `app.bringToFront()`"),
        ("playbook", playbook, "keep the app in the background"),
    ] {
        assert!(
            text.lines()
                .any(|line| line.contains("menu_item_disabled") && line.contains(rule)),
            "{name} lacks the menu_item_disabled rule"
        );
    }
}
