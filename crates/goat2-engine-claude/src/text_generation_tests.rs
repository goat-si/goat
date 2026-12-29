use super::*;

fn sample_request() -> TextGenerationRequest {
    TextGenerationRequest {
        thread_id: None,
        model: "claude-sonnet".into(),
        reasoning_effort: None,
        prompt: "p".into(),
        output_schema: json!({}),
        cwd: PathBuf::new(),
        timeout: Duration::from_secs(1),
    }
}

#[test]
fn text_generation_launch_proves_it_is_tool_free_only_without_a_managed_mcp_config() {
    let args = attempt_args(Path::new("s.json"), "{}", &sample_request(), true, false);
    let arg_strs: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(
        arg_strs
            .windows(2)
            .any(|w| w[0] == "--mcp-config" && w[1] == crate::launch::EMPTY_MCP_CONFIG_JSON),
        "attempt_args must pass explicit empty --mcp-config alongside --strict-mcp-config: {arg_strs:?}"
    );
    assert!(arg_strs.iter().any(|a| a == "--strict-mcp-config"));
    let isolation = isolation_of_args(&args);
    assert!(isolation.is_tool_free(), "{isolation:?}");

    // A managed MCP configuration (no --strict-mcp-config) may load servers: not tool-free.
    let managed = attempt_args(Path::new("s.json"), "{}", &sample_request(), true, true);
    let managed_strs: Vec<String> = managed
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(!managed_strs.iter().any(|a| a == "--strict-mcp-config"));
    assert!(!managed_strs.iter().any(|a| a == "--mcp-config"));
    let isolation = isolation_of_args(&managed);
    assert!(isolation.mcp_servers);
    assert!(!isolation.is_tool_free());
}

#[test]
fn isolation_reads_tools_and_mcp_flags_off_the_arguments() {
    // The isolated path refuses at launch time when the launch it would make is not tool-free.
    let managed = attempt_args(Path::new("s.json"), "{}", &sample_request(), true, true);
    assert!(matches!(
        admit_launch(&managed, true),
        Err(EngineError::Unsupported(_))
    ));
    assert!(admit_launch(&managed, false).is_ok());
    let strict = attempt_args(Path::new("s.json"), "{}", &sample_request(), false, false);
    assert!(admit_launch(&strict, true).is_ok());
    let words = |w: &[&str]| w.iter().map(OsString::from).collect::<Vec<_>>();
    let with_tools = isolation_of_args(&words(&[
        "-p",
        "--tools",
        "Bash,Read",
        "--strict-mcp-config",
    ]));
    assert_eq!(with_tools.tools, vec!["Bash".to_owned(), "Read".to_owned()]);
    assert!(with_tools.shell && with_tools.file_access && !with_tools.is_tool_free());
    // No --tools flag at all is Claude's default tool set.
    assert!(!isolation_of_args(&words(&["-p", "--strict-mcp-config"])).is_tool_free());
    // Explicit empty --mcp-config (space or `=` form) is permitted, while non-empty,
    // file-path, malformed, extra-key, dangling, repeated, or variadic configs are rejected.
    for allowed in [
        vec![
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            "--mcp-config",
            r#"{"mcpServers":{}}"#,
        ],
        vec![
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            r#"--mcp-config={"mcpServers": {}}"#,
        ],
    ] {
        assert!(
            isolation_of_args(&words(&allowed)).is_tool_free(),
            "{allowed:?}"
        );
    }
    for rejected in [
        vec![
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            "--mcp-config",
            "x.json",
        ],
        vec![
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            "--mcp-config",
            r#"{"mcpServers":{"srv":{}}}"#,
        ],
        vec![
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            "--mcp-config",
            r#"{"mcpServers":{},"extra":1}"#,
        ],
        vec![
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            "--mcp-config",
            "{}",
        ],
        vec![
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            "--mcp-config",
            r#"{"mcpServers":{}}"#,
            "x.json",
        ],
        vec![
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            "--mcp-config",
            r#"{"mcpServers":{}}"#,
            "--mcp-config",
            r#"{"mcpServers":{"srv":{}}}"#,
        ],
        vec![
            "--tools",
            "",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            "--mcp-config",
            "--strict-mcp-config",
        ],
    ] {
        assert!(
            !isolation_of_args(&words(&rejected)).is_tool_free(),
            "{rejected:?}"
        );
    }
    assert!(
        !isolation_of_args(&words(&[
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task,mcp__*",
            "--add-dir",
            "/tmp"
        ]))
        .is_tool_free()
    );
}

#[test]
fn strict_mcp_config_alone_is_not_tool_free_without_disallowed_mcp_wildcard() {
    let words = |w: &[&str]| w.iter().map(OsString::from).collect::<Vec<_>>();
    // Newer Claude CLI excludes built-in MCP tools from --strict-mcp-config; without
    // --disallowedTools blocking mcp__*, isolation must fail closed.
    let without_disallow = isolation_of_args(&words(&["-p", "--tools", "", "--strict-mcp-config"]));
    assert!(without_disallow.mcp_servers);
    assert!(!without_disallow.is_tool_free());
    assert!(matches!(
        admit_launch(&words(&["-p", "--tools", "", "--strict-mcp-config"]), true),
        Err(EngineError::Unsupported(_))
    ));

    // Disallowing only Agent,Task does not block built-in MCP tools.
    assert!(
        !isolation_of_args(&words(&[
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "Agent,Task"
        ]))
        .is_tool_free()
    );

    // Missing value before next flag must fail closed.
    assert!(
        !isolation_of_args(&words(&[
            "--tools",
            "",
            "--disallowedTools",
            "--strict-mcp-config"
        ]))
        .is_tool_free()
    );

    // Equals form, kebab-case alias, and repeated flags are all recognized.
    assert!(
        isolation_of_args(&words(&[
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools=Agent,Task,mcp__*"
        ]))
        .is_tool_free()
    );
    assert!(
        isolation_of_args(&words(&[
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowed-tools",
            "Agent",
            "--disallowed-tools",
            "mcp__*"
        ]))
        .is_tool_free()
    );

    // attempt_args itself must carry --disallowedTools containing mcp__*.
    let args = attempt_args(Path::new("s.json"), "{}", &sample_request(), true, false);
    let arg_strs: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let idx = arg_strs
        .iter()
        .position(|a| a == "--disallowedTools")
        .expect("attempt_args includes --disallowedTools");
    assert!(
        arg_strs[idx + 1].split(',').any(|t| t == "mcp__*"),
        "attempt_args must disallow mcp__*: {:?}",
        arg_strs[idx + 1]
    );
}

#[test]
fn parses_single_envelope_and_message_array() {
    let single =
        r#"{"type":"result","structured_output":{"title":"Fix Bug","needsRefinement":false}}"#;
    assert_eq!(
        parse_claude_output(single).unwrap(),
        json!({"title": "Fix Bug", "needsRefinement": false})
    );
    let array = r#"[
        {"type":"assistant","message":{"content":[{"type":"tool_use","id":"call_1","name":"StructuredOutput","input":{"title":"Fix Bug"}}]}},
        {"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"call_1","is_error":false}]}},
        {"type":"result","structured_output":{"title":"Fix Bug","needsRefinement":false}}
    ]"#;
    assert_eq!(
        parse_claude_output(array).unwrap(),
        json!({"title": "Fix Bug", "needsRefinement": false})
    );
}

#[test]
fn rejects_non_structured_output_tool_attempts_and_permission_denials() {
    let bash_tool = r#"[
        {"type":"assistant","message":{"content":[{"type":"tool_use","id":"call_1","name":"Bash","input":{"command":"ls"}}]}},
        {"type":"result","structured_output":{"title":"X"}}
    ]"#;
    assert!(parse_claude_output(bash_tool).is_err());

    let denial = r#"{"type":"result","permission_denials":[{"tool":"Bash"}],"structured_output":{"title":"X"}}"#;
    assert!(parse_claude_output(denial).is_err());

    let is_error = r#"{"type":"result","is_error":true,"result":"secret prompt leak"}"#;
    let err = parse_claude_output(is_error).unwrap_err();
    assert!(!err.to_string().contains("secret prompt leak"));
}

#[test]
fn enforce_text_generation_settings_hardens_malformed_and_existing_user_settings() {
    // Non-object permissions/env from user --settings are replaced cleanly without panicking.
    let mut malformed: Map<String, Value> = serde_json::from_value(json!({
        "permissions": "invalid",
        "env": ["invalid"]
    }))
    .unwrap();
    enforce_text_generation_settings(&mut malformed);
    assert_eq!(malformed["disableAllHooks"], json!(true));
    assert_eq!(malformed["permissions"]["deny"], json!(["mcp__*"]));
    assert_eq!(
        malformed["env"]["ENABLE_CLAUDEAI_MCP_SERVERS"],
        json!("false")
    );
    assert_eq!(malformed["env"]["CLAUDE_CODE_AUTO_CONNECT_IDE"], json!("0"));
    assert_eq!(
        malformed["env"]["CLAUDE_CODE_IDE_SKIP_AUTO_INSTALL"],
        json!("1")
    );

    // Existing deny rules are preserved and mcp__* is deduplicated.
    let mut existing: Map<String, Value> = serde_json::from_value(json!({
        "permissions": { "deny": ["Bash", "mcp__*"] },
        "env": { "ENABLE_CLAUDEAI_MCP_SERVERS": "true", "CUSTOM": "keep" }
    }))
    .unwrap();
    enforce_text_generation_settings(&mut existing);
    assert_eq!(existing["permissions"]["deny"], json!(["Bash", "mcp__*"]));
    assert_eq!(
        existing["env"]["ENABLE_CLAUDEAI_MCP_SERVERS"],
        json!("false")
    );
    assert_eq!(existing["env"]["CUSTOM"], json!("keep"));
}

#[cfg(unix)]
#[test]
fn launch_arg_settings_rejects_fifo_without_blocking() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("settings.fifo");
    let c_path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
    let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    assert_eq!(rc, 0, "mkfifo failed: {}", std::io::Error::last_os_error());

    let cwd = dir.path().to_path_buf();
    let args = vec!["--settings".to_owned(), "settings.fifo".to_owned()];
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(launch_arg_settings(&args, &cwd).is_err());
    });
    let failed = rx
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("FIFO in text_generation --settings must never block");
    assert!(failed, "FIFO --settings must fail closed");
}

#[test]
fn a_refused_generation_is_refused_for_good() {
    let output = json!({"type": "result", "subtype": "success", "is_error": false,
        "result": "I can't", "stop_reason": "refusal"});
    assert!(matches!(
        parse_claude_output(&output.to_string()),
        Err(EngineError::Refused {
            reason: goat2_engine_api::RefusalReason::Policy,
            ..
        })
    ));
}
