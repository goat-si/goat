use super::*;

#[test]
fn dual_slots_persist_independently_with_zero_touch_on_user_grok_and_opencodex() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("goat2-data");
    let fake_home = root.path().join("user-home");
    let user_grok = fake_home.join(".grok");
    let user_ocx = fake_home.join(".opencodex");
    std::fs::create_dir_all(&user_grok).unwrap();
    std::fs::create_dir_all(&user_ocx).unwrap();

    let original_grok_auth =
        r#"{"https://auth.x.ai::user":{"key":"terminal-tok","refresh_token":"terminal-rt"}}"#;
    let original_grok_config = "# >>> opencodex managed block — do not edit >>>\n[model_providers.opencodex]\nbase_url = \"http://127.0.0.1:10100/v1\"\n# <<< opencodex managed block <<<\n";
    let original_ocx_auth = r#"{"xai":{"refresh_token":"ocx-rt"}}"#;
    std::fs::write(user_grok.join("auth.json"), original_grok_auth).unwrap();
    std::fs::write(user_grok.join("config.toml"), original_grok_config).unwrap();
    std::fs::write(user_ocx.join("auth.json"), original_ocx_auth).unwrap();

    let store = GrokSlotStore::under_data_dir(&data_dir);
    assert_eq!(
        store.slot_home(GrokAuthSlot::Unified, "grok"),
        data_dir.join("auth").join("grok-unified")
    );
    assert_eq!(
        store.slot_home(GrokAuthSlot::LegacySub, "grok"),
        data_dir.join("auth").join("grok-legacy-sub")
    );
    assert_eq!(
        GrokAuthSlot::Unified.keychain_namespace(),
        "goat2.provider.grok.unified.v1"
    );
    assert_eq!(
        GrokAuthSlot::LegacySub.keychain_namespace(),
        "goat2.provider.grok.legacy-sub.v1"
    );

    // Persist credentials in BOTH slots simultaneously.
    store
        .save_slot_record(
            GrokAuthSlot::Unified,
            "grok",
            Some("Unified Plan".into()),
            Some("unified@example.com".into()),
        )
        .unwrap();
    std::fs::write(
        store.slot_auth_path(GrokAuthSlot::Unified, "grok"),
        r#"{"access_token":"slot-a-tok","email":"unified@example.com"}"#,
    )
    .unwrap();

    store
        .save_slot_record(
            GrokAuthSlot::LegacySub,
            "grok",
            Some("Legacy Grok Sub".into()),
            Some("legacy@example.com".into()),
        )
        .unwrap();
    std::fs::write(
        store.slot_auth_path(GrokAuthSlot::LegacySub, "grok"),
        r#"{"https://auth.x.ai::legacy":{"key":"slot-b-tok","email":"legacy@example.com"}}"#,
    )
    .unwrap();

    let both = store.dual_status("grok");
    assert!(both.unified.signed_in && both.unified.has_auth_file);
    assert!(both.legacy_sub.signed_in && both.legacy_sub.has_auth_file);
    assert_eq!(
        both.unified.account_email.as_deref(),
        Some("unified@example.com")
    );
    assert_eq!(
        both.legacy_sub.account_email.as_deref(),
        Some("legacy@example.com")
    );
    assert_ne!(both.unified.grok_home, both.legacy_sub.grok_home);
    assert_ne!(both.unified.namespace, both.legacy_sub.namespace);

    // Clearing Slot B leaves Slot A completely intact.
    store.clear_slot(GrokAuthSlot::LegacySub, "grok").unwrap();
    let after_clear = store.dual_status("grok");
    assert!(after_clear.unified.signed_in);
    assert!(!after_clear.legacy_sub.signed_in);

    // User's ~/.grok and ~/.opencodex remain byte-for-byte untouched.
    assert_eq!(
        std::fs::read_to_string(user_grok.join("auth.json")).unwrap(),
        original_grok_auth
    );
    assert_eq!(
        std::fs::read_to_string(user_grok.join("config.toml")).unwrap(),
        original_grok_config
    );
    assert_eq!(
        std::fs::read_to_string(user_ocx.join("auth.json")).unwrap(),
        original_ocx_auth
    );
}

#[test]
fn env_scrubbing_removes_ocx_opencodex_and_pins_isolated_slot_home() {
    let dir = tempfile::tempdir().unwrap();
    let store = GrokSlotStore::under_data_dir(dir.path());
    let cfg = GrokSlotConfig {
        active_slot: GrokAuthSlot::LegacySub,
        private_inference: false,
        ..Default::default()
    };
    let slot_home = store.slot_home(cfg.active_slot, "grok");

    let mut cmd = LaunchCommand::new("grok", ["agent", "stdio"])
        .env("OCX_CFG", "/home/user/.opencodex/config.json")
        .env("OCX_API_TOKEN_FILE", "/secret")
        .env("OPENCODEX_HOME", "/home/user/.opencodex")
        .env("OPENCODEX_API_AUTH_TOKEN", "ocx-secret")
        .env("GROK_HOME", "/home/user/.grok")
        .env("GROK_AUTH_PATH", "/home/user/.grok/auth.json")
        .env("GROK_CLI_CHAT_PROXY_BASE_URL", "http://127.0.0.1:10100/v1")
        .env("CURSOR_API_BASE_URL", "https://hijack.example")
        .env("KEEP_ME", "ok");

    scrub_and_pin_launch_command(&mut cmd, &slot_home, &cfg);

    assert!(cmd.env_remove.contains(&"OCX_*".to_owned()));
    assert!(cmd.env_remove.contains(&"OPENCODEX_*".to_owned()));
    assert!(cmd.env_remove.contains(&"GROK_HOME".to_owned()));
    assert!(cmd.env_remove.contains(&"GROK_AUTH_PATH".to_owned()));
    assert!(!cmd.env.iter().any(|(k, _)| k.starts_with("OCX_")));
    assert!(!cmd.env.iter().any(|(k, _)| k.starts_with("OPENCODEX_")));
    assert!(!cmd.env.iter().any(|(k, _)| k == "GROK_AUTH_PATH"));
    assert!(!cmd.env.iter().any(|(k, _)| k == "CURSOR_API_BASE_URL"));
    assert!(
        !cmd.env
            .iter()
            .any(|(k, _)| k == "GROK_CLI_CHAT_PROXY_BASE_URL")
    );
    assert!(cmd.env.contains(&("KEEP_ME".to_owned(), "ok".to_owned())));
    assert!(cmd.env.contains(&(
        "GROK_HOME".to_owned(),
        slot_home.to_string_lossy().into_owned()
    )));
    assert!(cmd.env.contains(&(
        GROK_SLOT_NAMESPACE_ENV.to_owned(),
        GROK_LEGACY_SUB_KEYCHAIN_NAMESPACE.to_owned()
    )));

    // Map variant for probes / `grok login` matches identical invariants.
    let mut map = BTreeMap::from([
        ("OCX_SERVICE".to_owned(), "1".to_owned()),
        ("OPENCODEX_ADMIN_AUTH_TOKEN".to_owned(), "secret".to_owned()),
        ("GROK_HOME".to_owned(), "/home/user/.grok".to_owned()),
        (
            "GROK_AUTH_PATH".to_owned(),
            "/home/user/.grok/auth.json".to_owned(),
        ),
        ("PATH".to_owned(), "/usr/bin".to_owned()),
    ]);
    scrub_and_pin_env_map(&mut map, &slot_home, &cfg);
    assert!(!map.contains_key("OCX_SERVICE"));
    assert!(!map.contains_key("OPENCODEX_ADMIN_AUTH_TOKEN"));
    assert!(!map.contains_key("GROK_AUTH_PATH"));
    assert_eq!(
        map.get("GROK_HOME").map(String::as_str),
        Some(slot_home.to_string_lossy().as_ref())
    );
    assert_eq!(map.get("PATH").map(String::as_str), Some("/usr/bin"));
}

#[test]
fn read_only_ocx_probe_detects_loopback_port_and_refuses_non_loopback() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(probe_running_ocx(Some(dir.path())), None);

    std::fs::write(
        dir.path().join("runtime-port.json"),
        r#"{"port":10100,"host":"127.0.0.1"}"#,
    )
    .unwrap();
    let detected = probe_running_ocx(Some(dir.path())).expect("loopback ocx");
    assert_eq!(detected.port, 10100);
    assert_eq!(detected.base_url, "http://127.0.0.1:10100/v1");
    assert!(detected.read_only);

    // Non-loopback host is ignored for safety.
    std::fs::write(
        dir.path().join("runtime-port.json"),
        r#"{"port":10100,"host":"0.0.0.0"}"#,
    )
    .unwrap();
    assert_eq!(probe_running_ocx(Some(dir.path())), None);
}

#[cfg(unix)]
#[test]
fn symlinked_slot_dir_or_auth_file_is_refused() {
    use std::os::unix::fs::symlink;

    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path().join("goat2-data");
    let external_grok = root.path().join("user-grok");
    std::fs::create_dir_all(&external_grok).unwrap();
    std::fs::write(
        external_grok.join("auth.json"),
        r#"{"access_token":"external-tok","email":"ext@example.com"}"#,
    )
    .unwrap();

    let store = GrokSlotStore::under_data_dir(&data_dir);
    std::fs::create_dir_all(store.auth_root()).unwrap();
    symlink(
        &external_grok,
        store.slot_home(GrokAuthSlot::Unified, "grok"),
    )
    .unwrap();

    assert!(
        store
            .ensure_slot_home(GrokAuthSlot::Unified, "grok")
            .is_err(),
        "symlinked slot directory must be refused"
    );
    assert!(
        !store.slot_status(GrokAuthSlot::Unified, "grok").signed_in,
        "symlinked slot directory must never read external ~/.grok/auth.json"
    );

    // A real slot dir with a symlinked auth.json must also ignore the symlink.
    store
        .ensure_slot_home(GrokAuthSlot::LegacySub, "grok")
        .unwrap();
    symlink(
        external_grok.join("auth.json"),
        store.slot_auth_path(GrokAuthSlot::LegacySub, "grok"),
    )
    .unwrap();
    assert!(
        !store.slot_status(GrokAuthSlot::LegacySub, "grok").signed_in,
        "symlinked auth.json must be ignored"
    );

    // Parent-symlink traversal check for non-default instance (`"grok-2"`):
    // `<data_dir>/auth/grok-unified` is a symlink to `external_grok`, so a nested
    // `<sha256("grok-2")>/auth.json` inside `external_grok` must NEVER be read or deleted!
    let hash_of_grok_2: String = Sha256::digest(b"grok-2")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let nested_external = external_grok.join(&hash_of_grok_2);
    std::fs::create_dir_all(&nested_external).unwrap();
    let sentinel = nested_external.join("auth.json");
    std::fs::write(&sentinel, r#"{"access_token":"outside-tok"}"#).unwrap();

    assert!(
        !store.slot_status(GrokAuthSlot::Unified, "grok-2").signed_in,
        "symlinked slot_root must block slot_status on non-default instance"
    );
    assert!(
        store.clear_slot(GrokAuthSlot::Unified, "grok-2").is_err(),
        "symlinked slot_root must fail closed in clear_slot"
    );
    assert!(
        sentinel.exists(),
        "clear_slot must never delete files through a symlinked ancestor"
    );

    // Symlinked $OPENCODEX_HOME dir must be ignored by probe_running_ocx.
    let real_ocx = root.path().join("real-ocx");
    std::fs::create_dir_all(&real_ocx).unwrap();
    std::fs::write(
        real_ocx.join("runtime-port.json"),
        r#"{"port":10100,"host":"127.0.0.1"}"#,
    )
    .unwrap();
    let link_ocx = root.path().join("link-ocx");
    symlink(&real_ocx, &link_ocx).unwrap();
    assert_eq!(
        probe_running_ocx(Some(&link_ocx)),
        None,
        "symlinked OPENCODEX_HOME must be ignored"
    );
}

#[test]
fn persisted_slot_config_reads_only_the_named_grok_instance() {
    let root = tempfile::tempdir().unwrap();
    let data_dir = root.path();
    assert_eq!(persisted_slot_config(data_dir, "grok"), None, "no file");
    std::fs::write(
        data_dir.join("provider-instances.json"),
        serde_json::to_vec(&serde_json::json!([
            {"instanceId": "grok", "driver": "codex", "config": {"grokLegacySub": "true"}},
            {"instanceId": "grok", "driver": "grok", "enabled": true, "config": {
                "grokLegacySub": " TRUE ",
                "grokLegacyBinaryPath": "/opt/grok-legacy/grok",
                "grokPrivateInference": "false",
                "grokPrivateEndpoint": "  ",
                "grokOcxPassthrough": "true",
                "other": 3
            }},
            {"instanceId": "grok-2", "driver": "grok", "enabled": true}
        ]))
        .unwrap(),
    )
    .unwrap();
    let cfg = persisted_slot_config(data_dir, "grok").unwrap();
    assert_eq!(cfg.active_slot, GrokAuthSlot::LegacySub);
    assert_eq!(
        cfg.legacy_binary_path.as_deref(),
        Some(Path::new("/opt/grok-legacy/grok"))
    );
    assert!(!cfg.private_inference);
    assert_eq!(cfg.private_inference_endpoint, None);
    assert!(cfg.ocx_passthrough);
    assert_eq!(
        persisted_slot_config(data_dir, "grok-2"),
        Some(GrokSlotConfig::default())
    );
    assert_eq!(persisted_slot_config(data_dir, "grok-3"), None);
}
