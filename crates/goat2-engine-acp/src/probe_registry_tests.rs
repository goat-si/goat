use super::*;

#[test]
fn readiness_messages_match_v1() {
    assert_eq!(
        snapshot_readiness(&Inspection::MissingRunner {
            local: false,
            runner: "npx".into(),
            version: Some("1.0.0".into())
        }),
        Readiness {
            installed: false,
            version: Some("1.0.0".into()),
            status: ServerProviderState::Error,
            message: Some(
                "ACP executable 'npx' is not available on this environment's PATH.".into()
            )
        }
    );
    assert_eq!(
        snapshot_readiness(&Inspection::MissingRunner {
            local: true,
            runner: "x".into(),
            version: None
        })
        .message
        .as_deref(),
        Some("Local ACP executable is not available on this environment's PATH.")
    );
    assert_eq!(
        snapshot_readiness(&Inspection::Unconfigured).status,
        ServerProviderState::Warning
    );
    assert_eq!(
        snapshot_readiness(&Inspection::NotFound {
            agent_id: "x".into()
        })
        .message
        .as_deref(),
        Some("ACP Registry does not contain agent 'x'.")
    );
}

#[test]
fn auth_methods_keep_env_vars_links_and_terminal_commands() {
    let init = json!({"authMethods": [
        {"id": "key", "name": "API key", "type": "env_var", "vars": [{"name": "MOCK_KEY"}], "link": "https://example.com/keys"},
        {"id": "term", "name": "Terminal login", "type": "terminal", "args": ["login", "--device"], "env": {"MODE": "a b"}},
        {"id": " bad", "name": "bad"},
        {"id": "agent"}
    ]});
    let args = vec!["acp".to_owned()];
    let methods = normalize_auth_methods(Some(&init), Some(("/bin/agent", &args)));
    assert_eq!(methods.len(), 3);
    assert_eq!(methods[0].env_var_names, ["MOCK_KEY"]);
    assert_eq!(methods[0].link.as_deref(), Some("https://example.com/keys"));
    assert_eq!(
        methods[1].command.as_deref(),
        Some("MODE='a b' /bin/agent acp login --device")
    );
    assert_eq!(methods[1].terminal_args, ["login", "--device"]);
    assert_eq!(
        methods[1].terminal_env,
        BTreeMap::from([("MODE".to_owned(), "a b".to_owned())])
    );
    assert_eq!(methods[2].name, "agent");
    assert_eq!(methods[2].kind, "agent");
}

#[test]
fn auth_failures_explain_the_sign_in_method() {
    let failure = AcpProbeFailure {
        message: "authentication required: Authentication required".into(),
        auth_required: true,
        auth_methods: Vec::new(),
        auth_url: None,
        timed_out: false,
        initialize_raw: None,
    };
    let env_method = ProbeAuthMethod {
        id: "key".into(),
        name: "API key".into(),
        description: None,
        kind: "env_var".into(),
        command: None,
        env_var_names: vec!["MOCK_KEY".into()],
        link: None,
        terminal_args: Vec::new(),
        terminal_env: BTreeMap::new(),
    };
    let error = classify_probe_failure(&failure, vec![env_method]);
    assert_eq!(error.reason, ProbeErrorReason::AuthenticationFailed);
    let snapshot = checked_registry_snapshot(
        true,
        &RegistrySettings::default(),
        "t".into(),
        &Inspection::Ready { version: None },
        None,
        Some(&error),
        Some("/bin/agent".into()),
    );
    assert_eq!(snapshot.status, ServerProviderState::Warning);
    assert_eq!(
        snapshot.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    assert_eq!(snapshot.auth.auth_type.as_deref(), Some("env_var"));
    assert_eq!(
        snapshot.message.as_deref(),
        Some(
            "Set MOCK_KEY under this instance's environment variables in provider settings. GOAT will detect it on the next provider refresh."
        )
    );
    // Login words in a failure count as authentication (v1 probeHelpers.ts:40-42).
    let worded = AcpProbeFailure {
        message: "session setup: Please log in first".into(),
        auth_required: false,
        ..failure.clone()
    };
    assert_eq!(
        classify_probe_failure(&worded, Vec::new()).reason,
        ProbeErrorReason::AuthenticationFailed
    );
    let missing = AcpProbeFailure {
        message: "initialize: connection closed\nnpm error code ENOTCACHED".into(),
        auth_required: false,
        ..failure.clone()
    };
    let error = classify_probe_failure(&missing, Vec::new());
    assert_eq!(error.reason, ProbeErrorReason::RunnerUnavailable);
    let snapshot = checked_registry_snapshot(
        true,
        &RegistrySettings::default(),
        "t".into(),
        &Inspection::Ready {
            version: Some("1.0.0".into()),
        },
        None,
        Some(&error),
        Some("/bin/agent".into()),
    );
    assert!(!snapshot.installed && snapshot.version.is_none() && snapshot.binary_path.is_none());
    assert_eq!(
        snapshot.message.as_deref(),
        Some("The ACP agent executable is not installed or not available.")
    );
}

#[test]
fn commands_split_skills_and_dedupe() {
    let commands = normalize_registry_commands(&[
        json!({"name": "review", "description": "Review", "input": {"hint": "path"}}),
        json!({"name": "Review", "description": "dup"}),
        json!({"name": "$my skill", "description": ""}),
    ]);
    assert_eq!(commands.slash_commands.len(), 1);
    assert_eq!(
        commands.slash_commands[0].input_hint.as_deref(),
        Some("path")
    );
    assert_eq!(commands.skills[0].path, "acp://skill/my%20skill");
    let (wire_commands, wire_skills) = commands.to_wire();
    assert_eq!(wire_commands[0].name, "review");
    assert_eq!(wire_commands[0].input.as_ref().unwrap().hint, "path");
    assert_eq!(wire_skills[0].name, "my skill");
    assert!(wire_skills[0].enabled);
    assert_eq!(wire_skills[0].path, "acp://skill/my%20skill");
    let probe = RegistryProbe {
        agent_version: None,
        auth_methods: vec![],
        session_management: SessionManagement::default(),
        live: LiveConfiguration {
            prompt_audio: true,
            ..Default::default()
        },
        commands,
        learned_model_options: BTreeMap::new(),
        full_access_note: None,
        supports_plan_mode: false,
    };
    let snapshot = base_snapshot(
        true,
        &RegistrySettings {
            custom_models: vec![crate::registry::settings::CustomModelSetting::Slug(
                "custom".into(),
            )],
            ..Default::default()
        },
        "t".into(),
        true,
        None,
        ServerProviderState::Ready,
        auth_status(ServerProviderAuthStatus::Unknown),
        None,
        Some(&probe),
        None,
    );
    assert!(snapshot.models.iter().any(|m| m.is_custom));
    assert!(snapshot.models.iter().any(|m| !m.is_custom));
    let expected_mimes: Vec<String> = [
        "audio/wav",
        "audio/mpeg",
        "audio/mp4",
        "audio/webm",
        "audio/ogg",
        "audio/flac",
        "audio/aac",
        "audio/aiff",
    ]
    .map(str::to_owned)
    .into();
    for model in &snapshot.models {
        let caps = model.capabilities.as_ref().unwrap();
        assert_eq!(caps.input_modalities.as_ref().unwrap().audio, Some(true));
        assert_eq!(
            caps.audio_input.as_ref().unwrap().mime_types,
            expected_mimes
        );
    }
    assert_eq!(snapshot.slash_commands, Some(wire_commands));
    assert_eq!(snapshot.skills, Some(wire_skills));
}

#[test]
fn deepseek_probe_history_goes_to_a_temporary_patch() {
    assert!(
        isolate_deepseek_probe_history("", "/bin/claude", &["acp".into()])
            .unwrap()
            .is_none()
    );
    assert!(
        isolate_deepseek_probe_history("", "/bin/dsh", &["chat".into()])
            .unwrap()
            .is_none()
    );
    let (args, dir) = isolate_deepseek_probe_history(
        "",
        "/opt/bin/DSH.exe",
        &["--profile".into(), "acp".into(), "--".into(), "x".into()],
    )
    .unwrap()
    .unwrap();
    assert_eq!(args[..3], ["--profile", "acp", "--patch"]);
    assert_eq!(args[4..], ["--", "x"]);
    let patch: Value = serde_json::from_str(&std::fs::read_to_string(&args[3]).unwrap()).unwrap();
    assert_eq!(
        patch[1],
        json!({"id": "session-projection-cache", "disabled": true})
    );
    assert!(
        patch[0]["config"]["root"]
            .as_str()
            .unwrap()
            .ends_with("sessions")
    );
    let path = dir.path().to_path_buf();
    drop(dir);
    assert!(!path.exists());
}

#[test]
fn agent_versions_are_bounded() {
    assert_eq!(
        bounded_agent_version(Some(" 1.2.3 ")).as_deref(),
        Some("1.2.3")
    );
    assert_eq!(bounded_agent_version(Some("1.2\u{7}")), None);
    assert_eq!(bounded_agent_version(Some("  ")), None);
    assert_eq!(shell_display_token("it's"), "'it'\\''s'");
    let settings = RegistrySettings::default();
    let blank_snapshot = checked_registry_snapshot(
        true,
        &settings,
        "2026-12-04T00:00:00Z".into(),
        &Inspection::Ready {
            version: Some("   ".into()),
        },
        None,
        None,
        None,
    );
    assert_eq!(blank_snapshot.version, None);
}

#[test]
fn grok_commands_with_a_skill_file_are_grok_skills() {
    let commands = normalize_registry_commands(&[
        json!({"name": "compact", "description": "Compact the chat", "_meta": {"scope": "builtin"}}),
        json!({"name": "deploy", "description": "Ship it", "_meta": {
            "scope": "project", "path": "/work/.grok/skills/deploy/SKILL.md",
            "bareName": "deploy", "qualifiedName": "project:deploy"}}),
        json!({"name": "/tools:review", "description": "Review (plugin skill)", "_meta": {
            "scope": "Plugin", "path": "/p/review/SKILL.md", "bareName": "review",
            "qualifiedName": "tools:review", "pluginName": "tools"}}),
    ]);
    let (slash, skills) = commands.to_wire();
    assert_eq!(
        slash.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["compact"]
    );
    let deploy = &skills[0];
    assert_eq!(deploy.name, "deploy");
    assert_eq!(deploy.path, "/work/.grok/skills/deploy/SKILL.md");
    assert_eq!(deploy.description.as_deref(), Some("Ship it"));
    assert_eq!(deploy.scope.as_deref(), Some("project"));
    assert_eq!(deploy.source, Some(goat2_contracts::SkillSource::Agents));
    assert_eq!(deploy.harness_id.as_deref(), Some("grok"));
    assert_eq!(deploy.plugin_name, None);
    assert_eq!(
        deploy.aliases.as_deref(),
        Some(&["project:deploy".to_owned()][..])
    );
    let review = &skills[1];
    assert_eq!(review.name, "tools:review");
    assert_eq!(review.description.as_deref(), Some("Review"));
    assert_eq!(review.scope.as_deref(), Some("plugin"));
    assert_eq!(review.plugin_name.as_deref(), Some("tools"));
    assert_eq!(review.aliases.as_deref(), Some(&["review".to_owned()][..]));
    assert_eq!(skills.len(), 2);
}

#[test]
fn skill_commands_lose_their_prefix_and_other_commands_their_slash() {
    let commands = normalize_registry_commands(&[
        json!({"name": "skill:docs", "description": "Write docs (user skill)"}),
        json!({"name": "/skill:Docs", "description": "again"}),
        json!({"name": "skill:", "description": "no name"}),
        json!({"name": "/help", "description": "Help"}),
        json!({"name": "help", "description": "again"}),
        json!({"name": "/", "description": "no name"}),
        json!({"name": "$slides", "description": "Make slides", "_meta": {"scope": "builtin"}}),
        json!({"name": "a", "description": "A (plugin skill)"}),
        json!({"name": "b", "description": "B (custom skill)"}),
    ]);
    let (slash, skills) = commands.to_wire();
    assert_eq!(
        slash.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["help"]
    );
    let listed: Vec<_> = skills
        .iter()
        .map(|s| {
            (
                s.name.as_str(),
                s.description.as_deref(),
                s.scope.as_deref(),
                s.harness_id.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("docs", Some("Write docs"), Some("user"), None),
            ("slides", Some("Make slides"), Some("builtin"), None),
            ("a", Some("A"), Some("plugin"), None),
            ("b", Some("B"), Some("custom"), None),
        ]
    );
}

/// A command an agent tags as a skill in its description is a skill, listed once.
#[test]
fn commands_tagged_as_skills_are_listed_as_skills() {
    let long = format!("{} (user skill)", "x".repeat(3_000));
    let commands = normalize_registry_commands(&[
        json!({"name": "deploy", "description": "Ship it (project skill)", "input": {"hint": "env"}}),
        json!({"name": "notes", "description": long}),
        json!({"name": "plain", "description": " (builtin skill) "}),
        json!({"name": "$review", "description": "Own spelling"}),
        json!({"name": "Review", "description": "Same skill again (project skill)"}),
        json!({"name": "$Deploy", "description": "Same skill again"}),
        json!({"name": "help", "description": "Explains the (project skill) tag"}),
        json!({"name": "glued", "description": "not a tag(user skill)"}),
        json!({"name": "other", "description": "Unknown tag (team skill)"}),
    ]);
    let skills: Vec<(&str, Option<&str>)> = commands
        .skills
        .iter()
        .map(|skill| (skill.name.as_str(), skill.description.as_deref()))
        .collect();
    assert_eq!(skills[0], ("deploy", Some("Ship it")));
    assert_eq!(skills[1].0, "notes");
    assert!(skills[1].1.is_some_and(|d| d.starts_with("xxx")));
    assert_eq!(skills[2], ("plain", None));
    assert_eq!(skills[3], ("review", Some("Own spelling")));
    assert_eq!(skills.len(), 4, "{skills:?}");
    assert_eq!(commands.skills[0].path, "acp://skill/deploy");
    let slash: Vec<&str> = commands
        .slash_commands
        .iter()
        .map(|command| command.name.as_str())
        .collect();
    assert_eq!(slash, ["help", "glued", "other"]);
}
