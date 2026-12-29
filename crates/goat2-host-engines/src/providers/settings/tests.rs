use super::*;

#[test]
fn launch_args_split_like_v1() {
    assert_eq!(
        tokenize_launch_args(r#"--enable foo -c 'a b' "x\"y" z\ w """#),
        vec!["--enable", "foo", "-c", "a b", "x\"y", "z w", ""]
    );
    assert!(tokenize_launch_args("   ").is_empty());
    // JS whitespace, not Rust's: U+FEFF splits, U+0085 does not.
    assert_eq!(tokenize_launch_args("a\u{feff}b"), vec!["a", "b"]);
    assert_eq!(tokenize_launch_args("a\u{85}b"), vec!["a\u{85}b"]);
}

#[test]
fn path_settings_are_stored_in_normal_form() {
    assert_eq!(normalized_path("/a/link/").unwrap(), "/a/link");
    assert_eq!(normalized_path("/a/link/.").unwrap(), "/a/link");
    assert_eq!(normalized_path("~/x/").unwrap(), "~/x");
    assert!(normalized_path("/a/../b").is_err());
    assert!(normalized_path("relative/x").is_err());
}

#[test]
fn antigravity_auth_settings_validate_four_modes_without_echoing_keys() {
    let patch = |pairs: &[(&str, &str)]| {
        ProviderConfigPatch(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
                .collect(),
        )
    };
    for mode in [
        "oauth-personal",
        "oauth-business",
        "gemini-api-key",
        "agent-platform",
    ] {
        let applied = apply_config(
            "antigravity",
            true,
            &BTreeMap::new(),
            &patch(&[
                (AUTH_METHOD, mode),
                (API_KEY, "AIza-secret-value"),
                (GCP_PROJECT, "my-proj"),
                (GCP_LOCATION, "us-central1"),
            ]),
        )
        .unwrap();
        assert_eq!(applied.get(AUTH_METHOD).map(String::as_str), Some(mode));
        assert_eq!(
            applied.get(API_KEY).map(String::as_str),
            Some("AIza-secret-value")
        );
        assert_eq!(
            applied.get(GCP_PROJECT).map(String::as_str),
            Some("my-proj")
        );
        assert_eq!(
            applied.get(GCP_LOCATION).map(String::as_str),
            Some("us-central1")
        );
    }
    let err = apply_config(
        "antigravity",
        true,
        &BTreeMap::new(),
        &patch(&[(AUTH_METHOD, "invalid-mode")]),
    )
    .unwrap_err();
    assert!(err.contains(AUTH_METHOD), "{err}");
    assert!(!err.contains("invalid-mode"), "{err}");

    let multiline = apply_config(
        "antigravity",
        true,
        &BTreeMap::new(),
        &patch(&[(API_KEY, "secret-line1\nsecret-line2")]),
    )
    .unwrap_err();
    assert!(multiline.contains(API_KEY), "{multiline}");
    assert!(!multiline.contains("secret-line"), "{multiline}");
}

#[test]
fn acp_registry_settings_accept_local_presets_and_validate_fields() {
    let patch = |pairs: &[(&str, &str)]| {
        ProviderConfigPatch(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
                .collect(),
        )
    };
    let applied = apply_config(
        "acpRegistry",
        false,
        &BTreeMap::new(),
        &patch(&[
            (SOURCE, "local"),
            (COMMAND_PATH, "mcode"),
            (COMMAND_ARGS, r#"["acp"]"#),
            (AUTH_METHOD_ID, "oauth"),
            (DISTRIBUTION, "npx"),
            (READ_MINIMAX_CODE_QUOTA, "TRUE"),
        ]),
    )
    .unwrap();
    assert_eq!(applied.get(SOURCE).map(String::as_str), Some("local"));
    assert_eq!(applied.get(COMMAND_PATH).map(String::as_str), Some("mcode"));
    assert_eq!(
        applied.get(READ_MINIMAX_CODE_QUOTA).map(String::as_str),
        Some("true")
    );
    assert_eq!(
        parse_command_args(r#"["acp", "--flag"]"#),
        ["acp", "--flag"]
    );
    assert_eq!(
        parse_command_args("acp --approval-mode always-ask"),
        ["acp", "--approval-mode", "always-ask"]
    );

    assert!(
        apply_config(
            "acpRegistry",
            false,
            &BTreeMap::new(),
            &patch(&[(SOURCE, "cloud")])
        )
        .is_err()
    );
    assert!(
        apply_config(
            "acpRegistry",
            false,
            &BTreeMap::new(),
            &patch(&[(DISTRIBUTION, "pip")])
        )
        .is_err()
    );
    assert!(
        apply_config(
            "acpRegistry",
            false,
            &BTreeMap::new(),
            &patch(&[(READ_MINIMAX_CODE_QUOTA, "yes")])
        )
        .is_err()
    );
    assert!(
        apply_config(
            "acpRegistry",
            false,
            &BTreeMap::new(),
            &patch(&[(COMMAND_PATH, "/usr/../bin/mcode")])
        )
        .is_err()
    );
    assert!(
        apply_config(
            "acpRegistry",
            false,
            &BTreeMap::new(),
            &patch(&[(COMMAND_ARGS, "[1, 2]")])
        )
        .is_err()
    );
}

#[test]
fn acp_registry_settings_carry_fallback_models_and_the_desktop_choice() {
    let apply = |key: &str, value: &str| {
        let patch = BTreeMap::from([(key.to_owned(), Some(value.to_owned()))]);
        apply_config(
            "acpRegistry",
            false,
            &BTreeMap::new(),
            &ProviderConfigPatch(patch),
        )
    };
    let mut config = apply(REFUSAL_FALLBACK_MODELS, " model-a , vendor/model-b,").unwrap();
    assert_eq!(config[REFUSAL_FALLBACK_MODELS], "model-a,vendor/model-b");
    assert!(apply(REFUSAL_FALLBACK_MODELS, "a,b,c,d,e,f").is_err());
    assert!(apply(REFUSAL_FALLBACK_MODELS, "model a").is_err());
    assert!(apply(COMPUTER_USE_ARBITRATION, "sometimes").is_err());
    config.extend(apply(COMPUTER_USE_ARBITRATION, "deny").unwrap());

    let settings = crate::engine::acp::registry_agent_settings_from_config(Some("devin"), &config);
    assert_eq!(
        settings.refusal_fallback_models,
        ["model-a", "vendor/model-b"]
    );
    assert_eq!(
        settings.computer_use_arbitration,
        goat2_engine_acp::computer_use::ComputerUseArbitration::Deny
    );
}

#[test]
fn claude_auto_compact_window_validates_range_and_format() {
    let patch = |value: Option<&str>| {
        ProviderConfigPatch(BTreeMap::from([(
            AUTO_COMPACT_WINDOW.to_owned(),
            value.map(str::to_owned),
        )]))
    };

    for valid in ["100000", "300000", "1000000", " 250000 "] {
        let applied =
            apply_config("claudeAgent", true, &BTreeMap::new(), &patch(Some(valid))).unwrap();
        assert_eq!(
            applied.get(AUTO_COMPACT_WINDOW).map(String::as_str),
            Some(valid.trim()),
            "{valid}"
        );
    }

    // Clearing via null or whitespace-only removes the key.
    let seeded = BTreeMap::from([(AUTO_COMPACT_WINDOW.to_owned(), "300000".to_owned())]);
    assert!(
        apply_config("claudeAgent", true, &seeded, &patch(None))
            .unwrap()
            .is_empty()
    );
    assert!(
        apply_config("claudeAgent", true, &seeded, &patch(Some("   ")))
            .unwrap()
            .is_empty()
    );

    for invalid in [
        "99999", "1000001", "0100000", "-200000", "+200000", "200000.5", "300k", "abc",
    ] {
        let err =
            apply_config("claudeAgent", true, &BTreeMap::new(), &patch(Some(invalid))).unwrap_err();
        assert!(err.contains(AUTO_COMPACT_WINDOW), "{invalid}: {err}");
        assert!(!err.contains(invalid), "error must not echo value: {err}");
    }

    // Non-Claude drivers reject autoCompactWindow.
    let err = apply_config("codex", true, &BTreeMap::new(), &patch(Some("300000"))).unwrap_err();
    assert!(err.contains(AUTO_COMPACT_WINDOW), "{err}");
}

#[test]
fn saved_auto_compact_window_is_read_for_claude_only() {
    let saved = |value: &str| BTreeMap::from([(AUTO_COMPACT_WINDOW.to_owned(), value.into())]);
    assert_eq!(
        auto_compact_window_of("claudeAgent", &saved("300000")),
        Some(300_000)
    );
    assert_eq!(
        auto_compact_window_of("claudeAgent", &BTreeMap::new()),
        None
    );
    // A value edited into the settings file by hand that the launch would ignore is not shown as set.
    assert_eq!(auto_compact_window_of("claudeAgent", &saved("300k")), None);
    assert_eq!(auto_compact_window_of("codex", &saved("300000")), None);
}

#[test]
fn grok_dual_slot_and_private_inference_settings_validate_and_reserve_grok_home() {
    let patch = |pairs: &[(&str, Option<&str>)]| {
        ProviderConfigPatch(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
                .collect(),
        )
    };
    let applied = apply_config(
        "grok",
        true,
        &BTreeMap::new(),
        &patch(&[
            (GROK_LEGACY_SUB, Some("TRUE")),
            (GROK_LEGACY_BINARY_PATH, Some("/opt/grok-legacy/grok")),
            (GROK_PRIVATE_INFERENCE, Some("true")),
            (
                GROK_PRIVATE_ENDPOINT,
                Some("https://bedrock-proxy.internal/v1"),
            ),
            (GROK_OCX_PASSTHROUGH, Some("false")),
        ]),
    )
    .unwrap();
    assert_eq!(
        applied.get(GROK_LEGACY_SUB).map(String::as_str),
        Some("true")
    );
    assert_eq!(
        applied.get(GROK_LEGACY_BINARY_PATH).map(String::as_str),
        Some("/opt/grok-legacy/grok")
    );
    assert_eq!(
        applied.get(GROK_PRIVATE_INFERENCE).map(String::as_str),
        Some("true")
    );
    assert_eq!(
        applied.get(GROK_PRIVATE_ENDPOINT).map(String::as_str),
        Some("https://bedrock-proxy.internal/v1")
    );
    assert_eq!(
        applied.get(GROK_OCX_PASSTHROUGH).map(String::as_str),
        Some("false")
    );

    // Path traversal in grokLegacyBinaryPath and embedded credentials in endpoint are refused.
    assert!(
        apply_config(
            "grok",
            true,
            &BTreeMap::new(),
            &patch(&[(GROK_LEGACY_BINARY_PATH, Some("/opt/../bin/grok"))])
        )
        .is_err()
    );
    assert!(
        apply_config(
            "grok",
            true,
            &BTreeMap::new(),
            &patch(&[(
                GROK_PRIVATE_ENDPOINT,
                Some("https://user:pass@bedrock.internal/v1")
            )])
        )
        .is_err()
    );

    // Reserved host/driver auth-isolation env vars (Grok + Antigravity) cannot be overridden.
    for name in [
        "GEMINI_HOME",
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
        "AGY_ACP_FORCE_FILE_STORAGE",
        "GROK_HOME",
        "GROK_AUTH_PATH",
    ] {
        let err = apply_environment(
            &ProviderInstance::default_slot("grok"),
            &BTreeMap::new(),
            &[ProviderEnvironmentPatch {
                name: name.to_owned(),
                value: Some("/tmp/hijack".to_owned()),
                sensitive: None,
            }],
        )
        .unwrap_err();
        assert!(err.contains(name), "{err}");
    }
}

#[test]
fn opencode_server_settings_validate_without_echoing_values() {
    let patch = |pairs: &[(&str, Option<&str>)]| {
        ProviderConfigPatch(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
                .collect(),
        )
    };

    assert!(is_secret_config_key("opencode", SERVER_PASSWORD));
    assert!(is_secret_config_key("antigravity", API_KEY));
    assert!(is_secret_config_key("aside", ASIDE_API_TOKEN));
    assert!(!is_secret_config_key("aside", ASIDE_API_URL));
    assert!(!is_secret_config_key("opencode", SERVER_URL));
    assert!(!is_secret_config_key("codex", SERVER_PASSWORD));

    let aside_applied = apply_config(
        "aside",
        true,
        &BTreeMap::new(),
        &patch(&[
            (ASIDE_API_TOKEN, Some("aside_tok_12345678")),
            (ASIDE_API_URL, Some("https://api.aside.com")),
            (ASIDE_ACCOUNT, Some("u0")),
            (ASIDE_PROFILE, Some("work")),
            (ASIDE_HOST, Some("local")),
        ]),
    )
    .unwrap();
    assert_eq!(
        aside_applied.get(ASIDE_API_TOKEN).map(String::as_str),
        Some("aside_tok_12345678")
    );
    assert_eq!(
        aside_applied.get(ASIDE_API_URL).map(String::as_str),
        Some("https://api.aside.com")
    );
    assert!(
        apply_config(
            "aside",
            true,
            &BTreeMap::new(),
            &patch(&[(ASIDE_API_URL, Some("https://user:pass@api.aside.com"))]),
        )
        .is_err()
    );

    // planned_target keeps ASIDE_API_TOKEN out of LaunchSpec.env and passes it via server_password.
    let instance = crate::providers::ProviderInstance {
        instance_id: "aside".into(),
        driver: "aside".into(),
        display_name: None,
        enabled: true,
        auto_enabled: Some(true),
        acp_agent_id: None,
        own_data_home: false,
        config: BTreeMap::from([
            (ASIDE_API_URL.into(), "https://api.aside.com".into()),
            (ASIDE_ACCOUNT.into(), "u0".into()),
            (ASIDE_PROFILE.into(), "work".into()),
            (ASIDE_HOST.into(), "local".into()),
        ]),
        secret_config: vec![ASIDE_API_TOKEN.into()],
        environment: Vec::new(),
        sign_in_environment: Vec::new(),
    };
    let secrets = BTreeMap::from([(
        format!("{SECRET_CONFIG_PREFIX}{ASIDE_API_TOKEN}"),
        "aside_tok_secret_123456".into(),
    )]);
    let target = crate::providers::launch::planned_target(
        Path::new("/tmp/homes"),
        &instance,
        Some(&secrets),
    )
    .unwrap();
    assert_eq!(
        target.server_password.as_deref(),
        Some("aside_tok_secret_123456")
    );
    assert_eq!(target.server_url.as_deref(), Some("https://api.aside.com"));
    let env = &target.launch.as_ref().unwrap().env;
    assert!(!env.contains_key("ASIDE_API_TOKEN"));
    assert_eq!(env.get("ASIDE_ACCOUNT").map(String::as_str), Some("u0"));
    assert_eq!(env.get("ASIDE_PROFILE").map(String::as_str), Some("work"));
    assert_eq!(env.get("ASIDE_HOST").map(String::as_str), Some("local"));

    for valid_url in [
        "http://127.0.0.1:4096",
        "https://opencode.internal:8443/prefix",
        "  http://[::1]:4096/  ",
    ] {
        let applied = apply_config(
            "opencode",
            true,
            &BTreeMap::new(),
            &patch(&[
                (SERVER_URL, Some(valid_url)),
                (SERVER_PASSWORD, Some("s3cr3t-pw-value")),
            ]),
        )
        .unwrap();
        assert_eq!(
            applied.get(SERVER_URL).map(String::as_str),
            Some(valid_url.trim())
        );
        assert_eq!(
            applied.get(SERVER_PASSWORD).map(String::as_str),
            Some("s3cr3t-pw-value")
        );
    }

    // Clearing via null or whitespace removes the keys.
    let seeded = BTreeMap::from([
        (SERVER_URL.to_owned(), "http://127.0.0.1:4096".to_owned()),
        (SERVER_PASSWORD.to_owned(), "pw-12345678".to_owned()),
    ]);
    assert!(
        apply_config(
            "opencode",
            true,
            &seeded,
            &patch(&[(SERVER_URL, None), (SERVER_PASSWORD, Some("   "))]),
        )
        .unwrap()
        .is_empty()
    );

    for invalid_url in [
        "ftp://127.0.0.1:4096",
        "ws://127.0.0.1:4096",
        "not-a-url",
        "http://127.0.0.1:4096/a b",
        "http://127.0.0.1:4096\nInjected: 1",
        "http://user:embedded-pw@127.0.0.1:4096",
        "https://token-only@opencode.example",
        "http://127.0.0.1:4096\0x",
    ] {
        let err = apply_config(
            "opencode",
            true,
            &BTreeMap::new(),
            &patch(&[(SERVER_URL, Some(invalid_url))]),
        )
        .unwrap_err();
        assert!(err.contains(SERVER_URL), "{invalid_url}: {err}");
        assert!(!err.contains("embedded-pw"), "{err}");
        assert!(!err.contains("token-only"), "{err}");
        assert!(!err.contains("Injected"), "{err}");
        assert!(!err.contains("127.0.0.1"), "{err}");
    }

    for invalid_pw in ["line1\nline2-secret", "line1\rline2-secret", "nul\0secret"] {
        let err = apply_config(
            "opencode",
            true,
            &BTreeMap::new(),
            &patch(&[(SERVER_PASSWORD, Some(invalid_pw))]),
        )
        .unwrap_err();
        assert!(err.contains(SERVER_PASSWORD), "{err}");
        assert!(!err.contains("line1"), "{err}");
        assert!(!err.contains("line2-secret"), "{err}");
        assert!(!err.contains("nul"), "{err}");
    }

    // Non-opencode drivers reject serverUrl and serverPassword.
    assert!(
        apply_config(
            "codex",
            true,
            &BTreeMap::new(),
            &patch(&[(SERVER_URL, Some("http://127.0.0.1:4096"))]),
        )
        .is_err()
    );
    assert!(
        apply_config(
            "codex",
            true,
            &BTreeMap::new(),
            &patch(&[(SERVER_PASSWORD, Some("pw-12345678"))]),
        )
        .is_err()
    );

    // Reserved prefix prevents user env vars from colliding with secret config storage.
    assert!(
        apply_environment(
            &ProviderInstance::default_slot("opencode"),
            &BTreeMap::new(),
            &[ProviderEnvironmentPatch {
                name: format!("{SECRET_CONFIG_PREFIX}{SERVER_PASSWORD}"),
                value: Some("spoofed".to_owned()),
                sensitive: Some(true),
            }],
        )
        .is_err()
    );
}

#[test]
fn code_mode_setting_validates_on_all_drivers_without_echoing_invalid_values() {
    let patch = |val: Option<&str>| {
        ProviderConfigPatch(BTreeMap::from([(
            CODE_MODE.to_owned(),
            val.map(str::to_owned),
        )]))
    };
    for driver in [
        "codex",
        "claudeAgent",
        "opencode",
        "antigravity",
        "acpRegistry",
        "grok",
    ] {
        let off = apply_config(driver, true, &BTreeMap::new(), &patch(Some("OFF"))).unwrap();
        assert_eq!(off.get(CODE_MODE).map(String::as_str), Some("off"));
        assert_eq!(code_mode_of(&off), goat2_contracts::ProviderCodeMode::Off);

        let auto = apply_config(driver, true, &off, &patch(Some("Auto"))).unwrap();
        assert_eq!(auto.get(CODE_MODE).map(String::as_str), Some("auto"));
        assert_eq!(code_mode_of(&auto), goat2_contracts::ProviderCodeMode::Auto);

        let err = apply_config(
            driver,
            true,
            &BTreeMap::new(),
            &patch(Some("secret-bad-mode")),
        )
        .unwrap_err();
        assert!(err.contains(CODE_MODE), "{err}");
        assert!(!err.contains("secret-bad-mode"), "{err}");
    }
}

#[test]
fn antigravity_use_system_login_validates_and_rejects_added_instances() {
    let patch = |val: Option<&str>| {
        ProviderConfigPatch(BTreeMap::from([(
            USE_SYSTEM_LOGIN.to_owned(),
            val.map(str::to_owned),
        )]))
    };
    let on = apply_config("antigravity", true, &BTreeMap::new(), &patch(Some("TRUE"))).unwrap();
    assert_eq!(on.get(USE_SYSTEM_LOGIN).map(String::as_str), Some("true"));

    let off = apply_config("antigravity", true, &on, &patch(Some("False"))).unwrap();
    assert_eq!(off.get(USE_SYSTEM_LOGIN).map(String::as_str), Some("false"));

    let cleared = apply_config("antigravity", true, &off, &patch(None)).unwrap();
    assert!(!cleared.contains_key(USE_SYSTEM_LOGIN));

    let bad = apply_config(
        "antigravity",
        true,
        &BTreeMap::new(),
        &patch(Some("secret-bad-bool")),
    )
    .unwrap_err();
    assert!(bad.contains(USE_SYSTEM_LOGIN), "{bad}");
    assert!(!bad.contains("secret-bad-bool"), "{bad}");

    let added_err =
        apply_config("antigravity", false, &BTreeMap::new(), &patch(Some("true"))).unwrap_err();
    assert!(added_err.contains(USE_SYSTEM_LOGIN), "{added_err}");
}

#[test]
fn aside_shares_active_thread_by_default_and_fails_closed_on_false_or_invalid() {
    let patch = |value: Option<&str>| {
        ProviderConfigPatch(BTreeMap::from([(
            ASIDE_SHARE_ACTIVE_THREAD_MCP.to_owned(),
            value.map(str::to_owned),
        )]))
    };
    let none = BTreeMap::new();
    assert!(
        shares_active_thread_mcp("aside", &none),
        "on by default when unset"
    );
    let on = apply_config("aside", true, &none, &patch(Some("TRUE"))).unwrap();
    assert!(shares_active_thread_mcp("aside", &on));
    let off = apply_config("aside", true, &on, &patch(Some("false"))).unwrap();
    assert_eq!(
        off.get(ASIDE_SHARE_ACTIVE_THREAD_MCP).map(String::as_str),
        Some("false")
    );
    assert!(!shares_active_thread_mcp("aside", &off));
    let cleared = apply_config("aside", true, &on, &patch(None)).unwrap();
    assert_eq!(
        cleared
            .get(ASIDE_SHARE_ACTIVE_THREAD_MCP)
            .map(String::as_str),
        Some("false"),
        "legacy null toggle-off must persist false"
    );
    assert!(
        !shares_active_thread_mcp("aside", &cleared),
        "legacy null turns it off"
    );
    let emptied = apply_config("aside", true, &on, &patch(Some("   "))).unwrap();
    assert_eq!(
        emptied
            .get(ASIDE_SHARE_ACTIVE_THREAD_MCP)
            .map(String::as_str),
        Some("false"),
        "empty/whitespace toggle-off must persist false"
    );
    assert!(
        !shares_active_thread_mcp("aside", &emptied),
        "empty/whitespace turns it off"
    );
    // Non-aside drivers keep normal removal behavior on null without inserting an unsupported key.
    let codex_cleared = apply_config("codex", true, &none, &patch(None)).unwrap();
    assert!(!codex_cleared.contains_key(ASIDE_SHARE_ACTIVE_THREAD_MCP));

    // Case-insensitive trimmed "true" is on; malformed stored strings fail closed.
    let padded_true = BTreeMap::from([(
        ASIDE_SHARE_ACTIVE_THREAD_MCP.to_owned(),
        "  TrUe ".to_owned(),
    )]);
    assert!(shares_active_thread_mcp("aside", &padded_true));
    for malformed in [
        "false", "FALSE", " false ", "", "   ", "yes", "1", "invalid",
    ] {
        let raw = BTreeMap::from([(
            ASIDE_SHARE_ACTIVE_THREAD_MCP.to_owned(),
            malformed.to_owned(),
        )]);
        assert!(
            !shares_active_thread_mcp("aside", &raw),
            "must fail closed for {malformed:?}"
        );
    }

    assert!(apply_config("aside", true, &none, &patch(Some("yes"))).is_err());
    assert!(apply_config("codex", true, &none, &patch(Some("true"))).is_err());
    assert!(apply_config("codex", true, &none, &patch(Some("false"))).is_err());
    assert!(!shares_active_thread_mcp("codex", &none));
    assert!(!shares_active_thread_mcp("codex", &on));
}
