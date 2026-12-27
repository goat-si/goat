use super::*;

#[test]
fn version_from_streams_prefers_stdout_falls_back_to_stderr_and_drops_blank() {
    assert_eq!(
        version_from_streams(b" 0.73.1 \n", b"0.72.0\n").as_deref(),
        Some("0.73.1")
    );
    assert_eq!(
        version_from_streams(b"", b"  0.73.1\n").as_deref(),
        Some("0.73.1")
    );
    assert_eq!(
        version_from_streams(b"  \t\n", b"pi v0.73.1-beta.2+build.1\n").as_deref(),
        Some("0.73.1-beta.2+build.1")
    );
    // Diagnostics, ANSI colors, timestamps, and secrets on stderr must never be relayed raw.
    assert_eq!(
        version_from_streams(
            b"",
            b"2026-12-04T12:00:00Z WARN token=sk-secret-123\n\x1b[32m0.73.1\x1b[0m\n"
        )
        .as_deref(),
        Some("0.73.1")
    );
    assert_eq!(
        version_from_streams(b"", b"Error: Bearer sk-secret-12345\n"),
        None
    );
    assert_eq!(version_from_streams(b"", b"1.2.3.4"), None);
    assert_eq!(version_from_streams(b"", b"node_1.2.3"), None);
    let overlong = format!("0.73.1-{}", "a".repeat(70));
    assert_eq!(version_from_streams(b"", overlong.as_bytes()), None);
    assert_eq!(version_from_streams(b"", b""), None);
    assert_eq!(version_from_streams(b" \n\t ", b"  "), None);
}

#[test]
fn empty_inventory_explains_how_to_sign_in_for_each_profile() {
    for (profile, command) in [(PiProfile::Pi, "pi"), (PiProfile::Omo, "omo")] {
        let probe = inventory_probe(Path::new(command), profile, None, String::new(), vec![]);
        assert_eq!(probe.auth.status, ServerProviderAuthStatus::Unauthenticated);
        assert_eq!(probe.status, ServerProviderState::Warning);
        let message = probe
            .message
            .expect("empty inventory needs sign-in guidance");
        assert!(message.contains(&format!("Run {command} in a terminal")));
        assert!(message.contains("/login"));
        assert!(message.contains("API key"));
    }
}

#[test]
fn mhc_offers_no_service_tier_it_could_not_apply() {
    let inventory = json!({"models":[{"provider":"p","id":"a","supportedThinkingLevels":["low"],"serviceTiers":[{"id":"fast"}]}]});
    for (profile, offered) in [
        (PiProfile::Pi, true),
        (PiProfile::Omo, true),
        (PiProfile::Mhc, false),
    ] {
        let models = parse_models(&inventory, &json!({})).unwrap();
        let probe = inventory_probe(Path::new("x"), profile, None, String::new(), models);
        let shown = serde_json::to_string(&probe.models).unwrap();
        assert_eq!(
            shown.contains("serviceTier"),
            offered,
            "{profile:?}: {shown}"
        );
        assert_eq!(shown.contains("supportsFastMode"), offered, "{profile:?}");
        assert!(shown.contains("thinking"), "{profile:?}");
    }
}

#[test]
fn default_model_is_present_for_both_profiles() {
    for (profile, name) in [
        (PiProfile::Pi, "Pi default"),
        (PiProfile::Omo, "OmO default"),
    ] {
        let model = default_model(profile);
        assert_eq!(model.slug, "default");
        assert_eq!(model.name, name);
        assert_eq!(
            serde_json::to_value(model.capabilities).unwrap(),
            json!({"optionDescriptors":[]})
        );
    }
}

#[test]
fn a_gemini_api_is_found_by_type_and_url_and_an_unlisted_type_is_unknown() {
    let one = |model: Value| uses_gemini_api(&json!({"models": [model]}));
    assert_eq!(
        one(json!({"provider":"work","id":"m","api":"google-generative-ai"})),
        Some(true)
    );
    assert_eq!(
        one(
            json!({"provider":"anthropic","id":"m","api":"anthropic-messages","baseUrl":"https://api.anthropic.com"})
        ),
        Some(false)
    );
    assert_eq!(one(json!({"provider":"p","id":"m"})), None);
    assert_eq!(uses_gemini_api(&json!({"models": []})), None);

    let stored = |provider: &str| {
        uses_stored_gemini_key(&json!({"models": [
            {"provider":provider,"id":"m","api":"google-generative-ai",
             "baseUrl":"https://generativelanguage.googleapis.com/v1beta"}
        ]}))
    };
    assert!(stored("google") && !stored("work"));
}

#[test]
fn pi_model_capabilities_follow_inventory_and_active_state() {
    let models = parse_models(&json!({"models": [
            {"provider":"p", "id":"a", "reasoning":true, "thinkingLevelMap":{"low":null,"xhigh":"extra"}, "serviceTiers":[{"id":"fast","name":"Fast"}]},
            {"provider":"p", "id":"b", "supportedThinkingLevels":["high","low"]}
        ]}), &json!({"model":{"provider":"p","id":"a"},"thinkingLevel":"low"})).unwrap();
    assert_eq!(
        serde_json::to_value(&models[0].capabilities).unwrap(),
        json!({
            "optionDescriptors":[
                {"id":"thinking","label":"Thinking","type":"select","role":"reasoning","options":[{"id":"off","label":"Off"},{"id":"minimal","label":"Minimal"},{"id":"medium","label":"Medium","isDefault":true},{"id":"high","label":"High"},{"id":"xhigh","label":"Extra High"}]},
                {"id":"serviceTier","label":"Service Tier","type":"select","options":[{"id":"default","label":"Standard","isDefault":true},{"id":"fast","label":"Fast"}],"currentValue":"default"}
            ],
            "supportsReasoning": true,
            "supportsFastMode": true
        })
    );
    assert_eq!(
        serde_json::to_value(&models[1].capabilities).unwrap(),
        json!({
            "optionDescriptors":[{"id":"thinking","label":"Thinking","type":"select","role":"reasoning","options":[{"id":"low","label":"Low"},{"id":"high","label":"High"}]}],
            "supportsReasoning": true
        })
    );
}

#[test]
fn pi_capabilities_handle_empty_explicit_levels_and_tier_validation() {
    let tiers: Vec<_> = (0..70).map(|i| json!({"id":format!("tier-{i}")})).collect();
    let model = json!({"reasoning":true, "supportedThinkingLevels":[],
            "serviceTiers":[null, {"id":""}, {"id":"default"}, {"id":"fast", "name":" ", "description":"desc"}, {"id":"fast", "name":"duplicate"}]});
    assert_eq!(
        serde_json::to_value(model_capabilities(&model, Some("high"))).unwrap(),
        json!({
            "optionDescriptors":[
                {"id":"serviceTier","label":"Service Tier","type":"select","currentValue":"default", "options":[{"id":"default","label":"Standard","isDefault":true},{"id":"fast","label":"fast","description":"desc"}]}
            ],
            "supportsReasoning": true,
            "supportsFastMode": true
        })
    );
    assert_eq!(
        serde_json::to_value(model_capabilities(&json!({}), None)).unwrap(),
        json!({"optionDescriptors":[]})
    );
    let caps = model_capabilities(&json!({"serviceTiers":tiers}), None);
    let ProviderOptionDescriptor::Select { options, .. } = &caps.option_descriptors.unwrap()[0]
    else {
        panic!("expected select")
    };
    assert_eq!(options.len(), 65);
    assert_eq!(options.last().unwrap().id, "tier-63");
}

#[test]
fn pi_thinking_default_clamps_up_then_down_and_rejects_unknown() {
    let model = json!({"supportedThinkingLevels":["high","low", "invalid", "low"]});
    for (input, expected) in [
        ("medium", Some("high")),
        ("max", Some("high")),
        ("unknown", None),
    ] {
        let caps = model_capabilities(&model, Some(input));
        let ProviderOptionDescriptor::Select { options, .. } = &caps.option_descriptors.unwrap()[0]
        else {
            panic!("expected select")
        };
        assert_eq!(
            options
                .iter()
                .filter(|o| o.is_default == Some(true))
                .map(|o| o.id.as_str())
                .next(),
            expected
        );
        assert_eq!(options.len(), 2);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn version_probe_runs_in_its_own_process_group() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("goat2-pi-probe-pgid-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let out = dir.join("pgid.txt");
    let script = dir.join("fake-pi");
    std::fs::write(
            &script,
            format!(
                "#!/bin/sh\npgid=$(ps -o pgid= -p $$ | tr -d ' ')\nprintf '%s:%s' \"$$\" \"$pgid\" > '{}'\nexit 3\n",
                out.display()
            ),
        )
        .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = probe(&script, PiProfile::Pi, &std::collections::BTreeMap::new()).await;
    let recorded = std::fs::read_to_string(&out).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&dir);
    let (pid, pgid) = recorded
        .split_once(':')
        .expect("script should record pid:pgid");
    assert_eq!(
        pid, pgid,
        "pi --version probe must run in its own process group (pid={pid}, pgid={pgid})"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn version_probe_bounds_stdout_stderr_and_kills_process_group_on_timeout() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("goat2-pi-probe-bounded-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // 1. Oversized stdout (> 64 KiB) and stderr (> 64 KiB) stay capped at 64 KiB without SIGPIPE.
    let flood = dir.join("flood-pi");
    std::fs::write(
            &flood,
            "#!/bin/sh\nprintf '0.73.1\\n'\ndd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'x'\ndd if=/dev/zero bs=1024 count=200 2>/dev/null | tr '\\0' 'y' >&2\nexit 0\n",
        )
        .unwrap();
    std::fs::set_permissions(&flood, std::fs::Permissions::from_mode(0o755)).unwrap();
    match run_version_probe(&flood, &Default::default(), Duration::from_secs(5))
        .await
        .unwrap()
    {
        VersionProbeOutput::Completed {
            status,
            stdout,
            stderr,
        } => {
            assert!(status.success());
            assert_eq!(stdout.len(), MAX_VERSION_SCAN_BYTES);
            assert!(stderr.len() <= MAX_VERSION_SCAN_BYTES);
            assert_eq!(
                version_from_streams(&stdout, &stderr).as_deref(),
                Some("0.73.1")
            );
        }
        VersionProbeOutput::Missing => panic!("expected Completed"),
    }

    // 2. Hanging probe with a background descendant kills the whole process group on timeout.
    let child_pid_tmp = dir.join("child.pid.tmp");
    let child_pid_file = dir.join("child.pid");
    let hang = dir.join("hang-pi");
    std::fs::write(
        &hang,
        format!(
            "#!/bin/sh\nsleep 30 &\nprintf '%s' \"$!\" > '{}' && mv '{}' '{}'\nwait\n",
            child_pid_tmp.display(),
            child_pid_tmp.display(),
            child_pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hang, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Long enough for the script to start and record its child on a loaded machine.
    let err = run_version_probe(&hang, &Default::default(), Duration::from_secs(5))
        .await
        .err()
        .expect("expected timeout");
    assert!(err.to_string().contains("timed out"), "{err}");
    let pid_str = std::fs::read_to_string(&child_pid_file)
        .expect("hanging probe script must record descendant pid before timeout");
    let desc_pid = pid_str
        .trim()
        .parse::<libc::pid_t>()
        .expect("recorded descendant pid must be a valid integer");
    // SAFETY: signal 0 existence probe only.
    let alive = unsafe { libc::kill(desc_pid, 0) } == 0;
    assert!(
        !alive,
        "descendant pid {desc_pid} must be killed on probe timeout"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn pi_model_capabilities_sets_reasoning_role_and_metadata() {
    let model = json!({
        "provider": "anthropic",
        "id": "claude-opus-5-5",
        "reasoning": true,
        "supportedThinkingLevels": ["off", "low", "medium", "high"],
        "contextWindow": 1_000_000,
        "maxTokens": 64_000,
        "input": ["text", "image", "pdf"],
        "serviceTiers": [{ "id": "fast", "name": "Fast" }]
    });
    let caps = model_capabilities(&model, Some("medium"));
    assert_eq!(caps.context_window_tokens, Some(1_000_000));
    assert_eq!(caps.max_output_tokens, Some(64_000));
    assert_eq!(caps.supports_reasoning, Some(true));
    assert_eq!(caps.supports_fast_mode, Some(true));
    let inputs = caps.input_modalities.as_ref().expect("input_modalities");
    assert_eq!(inputs.image, Some(true));
    assert_eq!(inputs.pdf, Some(true));
    let thinking = caps
        .option_descriptors
        .as_deref()
        .unwrap_or_default()
        .iter()
        .find(|d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "thinking"))
        .expect("thinking descriptor");
    assert!(matches!(
        thinking,
        ProviderOptionDescriptor::Select {
            role: Some(ProviderOptionRole::Reasoning),
            ..
        }
    ));
}
