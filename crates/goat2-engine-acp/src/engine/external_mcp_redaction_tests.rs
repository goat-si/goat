use super::*;

#[test]
fn handshake_error_scrubs_opaque_external_stdio_secrets_without_poisoning_benign_values() {
    let server = goat2_engine_api::ResolvedExternalMcpServer {
        name: "fs".into(),
        provider_name: "fs_goat".into(),
        transport: goat2_engine_api::ExternalMcpTransport::Stdio {
            command: "npx".into(),
            args: vec![],
            env: [
                ("DEBUG".to_owned(), "1".to_owned()),
                ("NODE_ENV".to_owned(), "production".to_owned()),
                (
                    "DB_SECRET".to_owned(),
                    "opaque-acp-rpc-secret-999".to_owned(),
                ),
            ]
            .into(),
        },
    };
    let extra: Vec<String> = server
        .redactable_secret_values()
        .map(str::to_owned)
        .collect();
    let rpc_err = agent_client_protocol::Error::internal_error()
        .data("step 1 in production failed: opaque-acp-rpc-secret-999");
    let err = handshake_error(
        "session setup",
        rpc_err,
        "stderr line 1 in production: opaque-acp-rpc-secret-999",
        &extra,
    );
    let msg = err.to_string();
    assert!(!msg.contains("opaque-acp-rpc-secret-999"), "{msg}");
    assert!(msg.contains("step 1 in production"), "{msg}");
    assert!(msg.contains("[redacted]"), "{msg}");
}

#[test]
fn launch_for_propagates_safe_skill_env_and_drops_secrets() {
    struct SkillEnvFlavor;
    impl AcpFlavor for SkillEnvFlavor {
        fn driver(&self) -> &str {
            "antigravity"
        }
        fn engine_driver(&self) -> goat2_contracts::EngineDriver {
            goat2_contracts::EngineDriver::Antigravity
        }
        fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
            crate::capabilities::acp_base_capabilities()
        }
        fn launch(&self, _spec: &SessionSpec) -> Result<crate::flavor::LaunchCommand, EngineError> {
            Ok(crate::flavor::LaunchCommand::new(
                "mock-acp",
                Vec::<String>::new(),
            ))
        }
    }
    let flavor = SkillEnvFlavor;
    let mut spec = SessionSpec::new(
        ThreadId::new("th-acp-skills"),
        goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: goat2_contracts::ProviderInstanceId::new("antigravity"),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: goat2_contracts::ProviderInstanceId::new("antigravity"),
                model: "gemini-4-neon".into(),
                options: None,
            },
            runtime_mode: goat2_contracts::RuntimeMode::ApprovalRequired,
            cwd: "/tmp".into(),
        },
        goat2_engine_api::McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "tok".into(),
        },
    );
    spec.skills.set_safe_env("GOAT_SCREEN_CODE_SKILL", "on");
    spec.skills.set_safe_env("GOAT_BROWSER_TOOLS", "on");
    spec.skills
        .runtime_env
        .insert("GOAT_CUA_LEASE_AUTHORIZATION".into(), "secret".into());

    let launch = launch_for(&flavor, &spec).unwrap();
    let env: std::collections::BTreeMap<String, String> = launch
        .env_set
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    assert_eq!(
        env.get("GOAT_SCREEN_CODE_SKILL").map(String::as_str),
        Some("on")
    );
    assert_eq!(
        env.get("GOAT_BROWSER_TOOLS").map(String::as_str),
        Some("on")
    );
    assert!(!env.contains_key("GOAT_CUA_LEASE_AUTHORIZATION"));
}

#[test]
fn collect_skill_read_roots_dedups_and_covers_skill_paths() {
    let root = std::env::temp_dir().join(format!("acp-skill-roots-{}", launch_nonce()));
    let builtin_dir = root.join("builtin-skills");
    let sc_dir = builtin_dir.join("screen-code");
    let refs_dir = sc_dir.join("references");
    let custom_dir = root.join("custom-browser");
    let extra_dir = root.join("user-skills");
    let missing_dir = root.join("does-not-exist");
    std::fs::create_dir_all(&refs_dir).unwrap();
    std::fs::create_dir_all(&custom_dir).unwrap();
    std::fs::create_dir_all(&extra_dir).unwrap();
    let sc_path = sc_dir.join("SKILL.md");
    let browser_path = custom_dir.join("SKILL.md");
    std::fs::write(&sc_path, "# screen-code").unwrap();
    std::fs::write(&browser_path, "# browser").unwrap();

    let skills = goat2_engine_api::SessionSkills {
        skill_dirs: vec![
            builtin_dir.clone(),
            missing_dir,
            builtin_dir.clone(),
            extra_dir.clone(),
        ],
        screen_code_skill_path: Some(sc_path),
        browser_skill_path: Some(browser_path),
        ..Default::default()
    };

    let roots = collect_skill_read_roots(&skills);
    // `sc_dir` is already covered by `builtin_dir`, while `custom_dir` is added because it
    // was outside `skill_dirs`.
    assert_eq!(roots, vec![builtin_dir, extra_dir, custom_dir]);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn acp_skill_read_roots_allow_builtin_reference_reads_and_keep_writes_confined() {
    let root = std::env::temp_dir().join(format!("acp-skill-read-{}", launch_nonce()));
    let ws = root.join("workspace");
    let builtin_dir = root.join("data/builtin-skills");
    let sc_dir = builtin_dir.join("screen-code");
    let refs_dir = sc_dir.join("references");
    let outside_dir = root.join("outside");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&refs_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let skill_md = sc_dir.join("SKILL.md");
    let errors_md = refs_dir.join("errors.md");
    let secret_txt = outside_dir.join("secret.txt");
    std::fs::write(&skill_md, "# screen-code\n").unwrap();
    std::fs::write(&errors_md, "# errors\nrecoverable\n").unwrap();
    std::fs::write(&secret_txt, "top-secret").unwrap();

    let skills = goat2_engine_api::SessionSkills {
        skill_dirs: vec![builtin_dir.clone()],
        screen_code_skill_path: Some(skill_md.clone()),
        ..Default::default()
    };
    let skill_read_roots = collect_skill_read_roots(&skills);
    let readable_roots = readable_roots_for_client_read(&[], &skill_read_roots);

    let flavor = crate::agents::antigravity::Antigravity::default();
    let cwd_str = ws.to_string_lossy().into_owned();

    // Reading `<dataDir>/builtin-skills/screen-code/references/errors.md` succeeds.
    let read_ref = flavor
        .read_text_file(
            &json!({ "sessionId": "s1", "path": errors_md.to_string_lossy() }),
            Some(&cwd_str),
            &[],
            &readable_roots,
        )
        .expect("antigravity serves fs/read_text_file");
    assert_eq!(
        read_ref.response.expect("reference file readable")["content"],
        "# errors\nrecoverable\n"
    );

    // Reading outside `cwd` and `skill_read_roots` (including `../` traversal) is rejected.
    let read_outside = flavor
        .read_text_file(
            &json!({ "sessionId": "s1", "path": secret_txt.to_string_lossy() }),
            Some(&cwd_str),
            &[],
            &readable_roots,
        )
        .expect("antigravity serves fs/read_text_file");
    assert!(read_outside.response.is_err(), "outside path must fail");

    let traversal = builtin_dir.join("../../outside/secret.txt");
    let read_traversal = flavor
        .read_text_file(
            &json!({ "sessionId": "s1", "path": traversal.to_string_lossy() }),
            Some(&cwd_str),
            &[],
            &readable_roots,
        )
        .expect("antigravity serves fs/read_text_file");
    assert!(
        read_traversal.response.is_err(),
        "path traversal out of skill root must fail"
    );

    // Write confinement stays intact: `AutoAcceptEdits` with empty `extra_roots` must NOT
    // auto-allow edits to `<dataDir>/builtin-skills/screen-code/SKILL.md`.
    let policy = RuntimePolicy {
        runtime_mode: goat2_contracts::RuntimeMode::AutoAcceptEdits,
        cwd: Some(cwd_str),
        extra_roots: Vec::new(),
    };
    let edit_skill = json!({
        "kind": "edit",
        "rawInput": { "path": skill_md.to_string_lossy() }
    });
    assert_eq!(
        crate::policy::permission_disposition(&policy, &edit_skill),
        Disposition::Ask
    );

    let _ = std::fs::remove_dir_all(&root);
}

/// T3Code #48738: added workspace folders (`policy.extra_roots`) are readable by Antigravity
/// through `fs/read_text_file`, while paths outside `cwd` + `extra_roots` and `..` traversals
/// remain rejected.
#[test]
fn acp_extra_roots_allow_added_workspace_folder_reads_and_keep_outside_rejected() {
    let root = std::env::temp_dir().join(format!("acp-extra-roots-{}", launch_nonce()));
    let ws = root.join("workspace");
    let extra = root.join("added-repo");
    let outside = root.join("outside");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&extra).unwrap();
    std::fs::create_dir_all(&outside).unwrap();

    let extra_file = extra.join("lib.rs");
    let secret_file = outside.join("secret.txt");
    std::fs::write(&extra_file, "pub fn ok() {}\n").unwrap();
    std::fs::write(&secret_file, "nope").unwrap();

    let flavor = crate::agents::antigravity::Antigravity::default();
    let cwd_str = ws.to_string_lossy().into_owned();

    // Without extra_roots, the added folder is rejected.
    let denied = flavor
        .read_text_file(
            &json!({ "sessionId": "s1", "path": extra_file.to_string_lossy() }),
            Some(&cwd_str),
            &[],
            &[],
        )
        .expect("antigravity serves fs/read_text_file");
    assert!(denied.response.is_err(), "ungranted extra folder must fail");

    // With extra_roots, the added folder is readable.
    let allowed = flavor
        .read_text_file(
            &json!({ "sessionId": "s1", "path": extra_file.to_string_lossy() }),
            Some(&cwd_str),
            std::slice::from_ref(&extra),
            &[],
        )
        .expect("antigravity serves fs/read_text_file");
    assert_eq!(
        allowed.response.expect("extra root file readable")["content"],
        "pub fn ok() {}\n"
    );

    // Traversal out of extra_roots is still rejected.
    let escaped = extra.join("../outside/secret.txt");
    let rejected = flavor
        .read_text_file(
            &json!({ "sessionId": "s1", "path": escaped.to_string_lossy() }),
            Some(&cwd_str),
            std::slice::from_ref(&extra),
            &[],
        )
        .expect("antigravity serves fs/read_text_file");
    assert!(
        rejected.response.is_err(),
        "traversal outside extra root must fail"
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn handshake_error_with_exit_surfaces_pre_init_exit_status() {
    let err = handshake_error_with_exit(
        "initialize",
        agent_client_protocol::Error::internal_error(),
        "fatal: config broken",
        Some("exit status: 42"),
        &[],
    );
    let msg = err.to_string();
    assert!(
        msg.contains("agent exited before initialize completed (exit status: 42)"),
        "{msg}"
    );
    assert!(msg.contains("fatal: config broken"), "{msg}");
}

/// A cut answer names a file in the thread's own tool output folder: the client file reader serves it,
/// and nothing of another thread or beside that folder.
#[test]
fn acp_client_reads_serve_the_threads_saved_tool_output_only() {
    use goat2_engine_api::output_cap::{spill_dir, write_spill};
    let threads = std::env::temp_dir().join(format!("acp-spill-read-{}", launch_nonce()));
    let (own, other) = (threads.join("thr_own"), threads.join("thr_other"));
    std::fs::create_dir_all(&own).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    // As the session starts: the folder is not there yet.
    let roots = readable_roots_for_client_read(&[], &[spill_dir(&own)]);
    let saved = write_spill(&own, "mcp-1.json", b"line 1\nline 2\n").unwrap();
    let foreign = write_spill(&other, "mcp-1.json", b"other").unwrap();
    std::fs::write(own.join("card.json"), "{}").unwrap();
    let flavor = crate::agents::antigravity::Antigravity::default();
    let read = |path: &std::path::Path| {
        flavor
            .read_text_file(
                &json!({"sessionId": "s1", "path": path.to_string_lossy()}),
                None,
                &[],
                &roots,
            )
            .expect("antigravity serves fs/read_text_file")
            .response
    };
    assert_eq!(
        read(&saved).expect("readable")["content"],
        "line 1\nline 2\n"
    );
    assert!(read(&foreign).is_err());
    assert!(read(&own.join("card.json")).is_err());
    std::fs::remove_dir_all(&threads).unwrap();
}

/// The agent can write in its thread folder: a link in place of the tool output folder opens nothing.
#[cfg(unix)]
#[test]
fn acp_client_reads_refuse_a_linked_tool_output_folder() {
    use goat2_engine_api::output_cap::spill_dir;
    let base = std::env::temp_dir().join(format!("acp-spill-link-{}", launch_nonce()));
    let outside = base.join("outside");
    std::fs::create_dir_all(outside.join("tool-output")).unwrap();
    for (thread, link, target) in [
        ("thr_a", "scratch/tool-output", outside.clone()),
        ("thr_b", "scratch", outside.clone()),
    ] {
        let own = base.join(thread);
        let roots = [spill_dir(&own)];
        std::fs::create_dir_all(own.join(link).parent().unwrap()).unwrap();
        assert_eq!(readable_roots_for_client_read(&[], &roots).len(), 1);
        std::os::unix::fs::symlink(target, own.join(link)).unwrap();
        assert!(
            readable_roots_for_client_read(&[], &roots).is_empty(),
            "{link}"
        );
    }
    std::fs::remove_dir_all(&base).unwrap();
}
