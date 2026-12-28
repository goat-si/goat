use super::*;

/// #4441 (Bongrak): GOAT's sign-in first; GOAT's `claude-home` under the person's home also gets
/// the platform command with a home-relative path; no absolute path or user name ever.
#[test]
fn signed_out_message_points_at_goat_claude_home() {
    assert_eq!(
        signed_out_probe_message(None, Some("/Users/fixture"), false),
        SIGNED_OUT_MESSAGE
    );
    assert_eq!(
        signed_out_probe_message(Some("  "), Some(r"C:\Users\Fixture"), true),
        SIGNED_OUT_MESSAGE
    );
    let windows = signed_out_probe_message(
        Some(r"C:\Users\Fixture\.goat2\claude-home"),
        Some(r"c:\users\fixture"),
        true,
    );
    assert!(windows.starts_with(SIGNED_OUT_MESSAGE), "{windows}");
    assert!(
        windows.contains(
            r#"`$env:CLAUDE_CONFIG_DIR = "$env:USERPROFILE\.goat2\claude-home"; claude auth login`"#
        ),
        "{windows}"
    );
    assert!(!windows.contains("Fixture"), "user name leaked: {windows}");
    let unix = signed_out_probe_message(
        Some("/Users/fixture/.goat2/claude-home/"),
        Some("/Users/fixture"),
        false,
    );
    assert!(unix.starts_with(SIGNED_OUT_MESSAGE), "{unix}");
    assert!(
        unix.contains(r#"`CLAUDE_CONFIG_DIR="$HOME/.goat2/claude-home" claude auth login`"#),
        "{unix}"
    );
    assert!(!unix.contains("/Users/fixture"), "home leaked: {unix}");
    // An instance's own home (or a folder outside home) is never printed.
    for (dir, home) in [
        ("/tmp/goat2-claude-probe/signed-out", "/Users/fixture"),
        ("/Users/fixture/work/signed-out", "/Users/fixture"),
        ("/Users/fixture/a b/claude-home", "/Users/fixture"),
        ("/Users/fixturex/.goat2/claude-home", "/Users/fixture"),
    ] {
        let message = signed_out_probe_message(Some(dir), Some(home), false);
        assert!(message.starts_with(SIGNED_OUT_MESSAGE), "{message}");
        assert!(message.contains("this instance's Claude home"), "{message}");
        assert!(!message.contains("/Users"), "path leaked: {message}");
    }
}

#[test]
fn selected_home_accepts_windows_profile_without_home() {
    assert_eq!(
        selected_home(None, Some("C:/Users/fixture".into())),
        Some("C:/Users/fixture".into())
    );
    assert_eq!(
        selected_home(Some(String::new()), Some("C:/Users/fixture".into())),
        Some("C:/Users/fixture".into())
    );
    assert_eq!(selected_home(None, None), None);
}

#[tokio::test]
async fn discovery_uses_userprofile_when_home_is_empty() {
    let root = std::path::PathBuf::from(
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .unwrap(),
    )
    .join(".cache/goat2/scratch/pc-claude")
    .join(util::uuid());
    let skill = root.join(".claude/skills/profile-skill");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: profile-skill\n---\nFixture\n",
    )
    .unwrap();
    let options = LaunchOptions {
        env: vec![
            ("HOME".into(), String::new()),
            ("USERPROFILE".into(), root.display().to_string()),
            ("CLAUDE_CONFIG_DIR".into(), String::new()),
        ],
        ..LaunchOptions::default()
    };
    let skills = discover_skills(&options, Some(&root)).await.unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert!(skills.iter().any(|skill| skill.name == "profile-skill"));
}

#[cfg(unix)]
#[tokio::test]
async fn machine_and_workspace_probes_return_selected_instance_skills() {
    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
        .join(".cache/goat2/scratch/pc-claude")
        .join(util::uuid());
    let config = root.join("private-config");
    let cwd = root.join("worktree");
    let main = root.join("main");
    for (directory, description) in [
        (config.join("skills/user"), "private user"),
        (cwd.join(".claude/skills/worktree"), "worktree"),
        (main.join(".claude/skills/main"), "main"),
    ] {
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(
            directory.join("SKILL.md"),
            format!("---\ndescription: {description}\n---\n"),
        )
        .unwrap();
    }
    let options = LaunchOptions {
        binary: "/usr/bin/true".into(),
        env: vec![
            ("HOME".into(), root.to_string_lossy().into_owned()),
            (
                "CLAUDE_CONFIG_DIR".into(),
                config.to_string_lossy().into_owned(),
            ),
        ],
        ..LaunchOptions::default()
    };
    let machine = probe(&options).await.skills.unwrap();
    assert_eq!(
        machine.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["user"]
    );
    assert!(machine[0].path.starts_with("claude://skill/"));
    let workspace = probe_workspace(&options, cwd.to_str().unwrap())
        .await
        .skills
        .unwrap();
    assert_eq!(
        workspace
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["user", "worktree"]
    );
    assert!(machine.iter().chain(&workspace).all(|skill| {
        skill.source == Some(goat2_contracts::SkillSource::Claude)
            && skill.harness_id.as_deref() == Some("claude")
    }));
    assert!(
        !serde_json::to_string(&workspace)
            .unwrap()
            .contains(&config.to_string_lossy().to_string())
    );
    assert!(
        probe_workspace(&options, root.join("missing").to_str().unwrap())
            .await
            .skills
            .is_none()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn initialization_commands_keep_order_and_fill_duplicate_metadata() {
    let input = json!({"commands": [
        {"name": " Review "},
        {"name": "review", "description": " Examine changes ", "argumentHint": " branch "},
        {"name": "compact", "description": "duplicate"},
        {"name": " "}
    ]});
    let commands = parse_initialization_commands(&input);
    assert_eq!(commands.len(), 2);
    assert_eq!(commands[0].name, "compact");
    assert_eq!(commands[1].name, "Review");
    assert_eq!(commands[1].description.as_deref(), Some("Examine changes"));
    assert_eq!(
        commands[1].input.as_ref().map(|v| v.hint.as_str()),
        Some("branch")
    );
}

#[tokio::test]
async fn workspace_initialization_failure_is_pending_but_deleted_cwd_settles() {
    let cwd = std::env::current_dir().unwrap();
    let missing = cwd.join(format!("goat2-missing-{}", util::uuid()));
    assert!(!missing.exists());
    let options = LaunchOptions {
        binary: missing.clone(),
        ..LaunchOptions::default()
    };
    let existing = probe_workspace(&options, cwd.to_str().unwrap()).await;
    assert!(existing.slash_commands_pending);
    assert_eq!(existing.slash_commands.unwrap()[0].name, "compact");
    let deleted = probe_workspace(&options, missing.to_str().unwrap()).await;
    assert!(!deleted.slash_commands_pending);
    assert_eq!(deleted.slash_commands.unwrap()[0].name, "compact");
}

#[cfg(unix)]
#[tokio::test]
async fn workspace_probe_uses_requested_cwd_and_only_initializes() {
    use std::os::unix::fs::PermissionsExt;

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root =
        std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(".cache/goat2/scratch/pc");
    std::fs::create_dir_all(&root).unwrap();
    // The child reports getcwd(), which resolves symlinks (~/.cache/goat2 may link to another volume).
    let root = std::fs::canonicalize(root).unwrap();
    let scratch = Scratch(root.join(format!("claude-workspace-{}", util::uuid())));
    std::fs::create_dir(&scratch.0).unwrap();
    let fake = scratch.0.join("fake-claude");
    let ready = scratch.0.join("ready");
    let release = scratch.0.join("release");
    let request = scratch.0.join("request");
    std::fs::write(&fake, r#"#!/usr/bin/env python3
import json, os, sys, time
with open(os.environ['PC_TEST_READY'], 'w') as f:
    f.write(os.getcwd())
while not os.path.exists(os.environ['PC_TEST_RELEASE']):
    time.sleep(0.005)
line = sys.stdin.readline()
with open(os.environ['PC_TEST_REQUEST'], 'w') as f:
    f.write(line)
frame = json.loads(line)
response = {'type':'control_response','response':{'subtype':'success','request_id':frame['request_id'],'response':{'commands':[{'name':'review'}]}}}
print(json.dumps(response), flush=True)
"#).unwrap();
    let mut permissions = std::fs::metadata(&fake).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&fake, permissions).unwrap();
    let options = LaunchOptions {
        binary: fake,
        env: vec![
            ("PC_TEST_READY".into(), ready.display().to_string()),
            ("PC_TEST_RELEASE".into(), release.display().to_string()),
            ("PC_TEST_REQUEST".into(), request.display().to_string()),
        ],
        ..LaunchOptions::default()
    };
    tokio::time::pause();
    let probe = probe_workspace(&options, scratch.0.to_str().unwrap());
    tokio::pin!(probe);
    let ready_by = Instant::now() + Duration::from_secs(10);
    loop {
        tokio::select! {
            _ = &mut probe => panic!("workspace probe ended before the child was ready"),
            _ = tokio::task::yield_now() => {}
        }
        if ready.exists() {
            break;
        }
        assert!(Instant::now() < ready_by, "fake child did not start");
    }
    std::fs::write(release, b"continue").unwrap();
    tokio::time::resume();
    let result = probe.await;
    assert!(!result.slash_commands_pending);
    assert_eq!(
        result
            .slash_commands
            .unwrap()
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["compact", "review"]
    );
    assert_eq!(
        std::fs::read_to_string(ready).unwrap(),
        scratch.0.to_string_lossy()
    );
    let sent: Value = serde_json::from_str(&std::fs::read_to_string(request).unwrap()).unwrap();
    assert_eq!(
        sent,
        protocol::control_request("probe_init", json!({"subtype": "initialize"}))
    );
}

/// Write an executable fake CLI script and wait (bounded, 10 s) until it runs. On Linux a file
/// that another test thread's forked child still holds open for writing cannot be executed
/// (ETXTBSY), so a probe started right after the write could see "not installed" (E2's lidge
/// gate: Error where Ready was expected). The fake proves it starts before any probe deadline
/// is armed (AGENTS.md: fake child, short deadline).
#[cfg(unix)]
fn install_fake_cli(path: &std::path::Path, script: &str) {
    install_fake_cli_in(path, script, path.parent().unwrap());
}

/// [install_fake_cli] for a script that reads its Claude home on every run.
#[cfg(unix)]
fn install_fake_cli_in(path: &std::path::Path, script: &str, home: &std::path::Path) {
    crate::test_script::write_script(path, script);
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let run = std::process::Command::new(path)
            .arg("--version")
            .env("CLAUDE_CONFIG_DIR", home)
            .output();
        if run.as_ref().is_ok_and(|out| out.status.success()) {
            return;
        }
        assert!(
            Instant::now() < until,
            "the fake CLI never ran within 10 s: {run:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn parse_auth_status_populates_can_logout() {
    let oauth = parse_auth_status(
        r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"a@b.com","subscriptionType":"max"}"#,
    );
    assert_eq!(oauth.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(oauth.can_logout, Some(true));

    let oauth_generic = parse_auth_status(r#"{"loggedIn":true,"authMethod":"oauth"}"#);
    assert_eq!(oauth_generic.can_logout, Some(true));

    for non_logoutable in [
        r#"{"loggedIn":true,"authMethod":"api_key","apiKeySource":"ANTHROPIC_API_KEY"}"#,
        r#"{"loggedIn":true,"authMethod":"oauth_token"}"#,
        r#"{"loggedIn":true,"authMethod":"third_party","apiProvider":"bedrock"}"#,
        r#"{"loggedIn":true,"authMethod":"bedrock"}"#,
        r#"{"loggedIn":true,"authMethod":"vertex"}"#,
        r#"{"loggedIn":true,"authMethod":"foundry"}"#,
        r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"vertex"}"#,
        r#"{"loggedIn":true,"authMethod":"claude.ai","apiKeySource":"apiKeyHelper"}"#,
        r#"{"loggedIn":true,"authMethod":"apiKeyHelper"}"#,
    ] {
        let parsed = parse_auth_status(non_logoutable);
        assert_eq!(
            parsed.status,
            ServerProviderAuthStatus::Authenticated,
            "{non_logoutable}"
        );
        assert_eq!(parsed.can_logout, Some(false), "{non_logoutable}");
    }

    let signed_out = parse_auth_status(r#"{"loggedIn":false,"authMethod":"none"}"#);
    assert_eq!(signed_out.status, ServerProviderAuthStatus::Unauthenticated);
    assert_eq!(signed_out.can_logout, Some(false));

    let unknown = parse_auth_status(r#"{"authMethod":"claude.ai"}"#);
    assert_eq!(unknown.status, ServerProviderAuthStatus::Unknown);
    assert_eq!(unknown.can_logout, None);
}

#[cfg(unix)]
#[tokio::test]
async fn probe_with_usage_fetches_get_usage_and_clears_when_signed_out_or_unsupported() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-probe-usage-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
mode = os.environ.get("FAKE_MODE", "ok")
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    if mode == "signed_out":
        print(json.dumps({"loggedIn": False, "authMethod": "none"}))
    elif mode == "bedrock":
        print(json.dumps({"loggedIn": True, "authMethod": "third_party", "apiProvider": "bedrock"}))
    else:
        print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty", "subscriptionType": "max"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}
    elif sub == "get_usage":
        assert frame["request"].get("skip_behaviors") is True
        if mode == "unsupported":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"rate_limits_available": False}}}
        elif mode == "error":
            resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "boom"}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "rate_limits_available": True,
                "rate_limits": {
                    "five_hour": {"utilization": 33, "resets_at": "2026-11-30T15:00:00Z"},
                    "seven_day": {"utilization": 12.5, "resets_at": "2026-12-06T00:00:00Z"},
                    "model_scoped": [{"display_name": "Opus", "utilization": 40, "resets_at": None}],
                    "extra_usage": {"is_enabled": True, "used_credits": 25, "monthly_limit": 100}
                }
            }}}
    else:
        resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "unexpected"}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
    install_fake_cli(&fake_cli, script);

    let make_opts = |mode: &str, extra_env: &[(&str, &str)]| {
        let mut opts = LaunchOptions {
            binary: fake_cli.clone(),
            ..LaunchOptions::default()
        };
        opts.env.push(("FAKE_MODE".into(), mode.into()));
        // Ensure host process credentials / cloud flags cannot leak into test.
        opts.env.push(("ANTHROPIC_API_KEY".into(), String::new()));
        opts.env
            .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
        opts.env
            .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
        opts.env
            .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
        opts.env
            .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
        for (k, v) in extra_env {
            opts.env.push(((*k).into(), (*v).into()));
        }
        opts
    };
    let instance_id = ProviderInstanceId::new("claudeAgent");

    // 1. Authenticated first-party -> Snapshot with 4 windows + scoped name.
    let full = probe_with_usage(&make_opts("ok", &[]), &instance_id).await;
    assert_eq!(full.probe.status, ServerProviderState::Ready);
    assert_eq!(
        full.scoped_limit_names
            .and_then(|n| n.overage_included)
            .as_deref(),
        Some("Opus")
    );
    match full.usage {
        ProbeUsageUpdate::Snapshot(snap) => {
            assert_eq!(snap.status, None);
            assert_eq!(snap.windows.len(), 4);
            assert_eq!(snap.windows[0].id, "five_hour");
            assert_eq!(snap.windows[0].used_percent, 33.0);
            assert_eq!(snap.windows[1].id, "seven_day");
            assert_eq!(snap.windows[1].used_percent, 12.5);
            assert_eq!(snap.windows[2].id, "seven_day_opus");
            assert_eq!(snap.windows[3].id, "monthly_spend");
            assert_eq!(snap.windows[3].used_percent, 25.0);
        }
        other => panic!("expected snapshot, got {other:?}"),
    }

    // 2. Signed out -> Clear.
    let full = probe_with_usage(&make_opts("signed_out", &[]), &instance_id).await;
    assert_eq!(full.usage, ProbeUsageUpdate::Clear);

    // 3. Third-party Bedrock -> Clear without get_usage + canonical auth metadata.
    let full = probe_with_usage(&make_opts("bedrock", &[]), &instance_id).await;
    assert_eq!(full.usage, ProbeUsageUpdate::Clear);
    assert_eq!(full.probe.auth.auth_type.as_deref(), Some("bedrock"));
    assert_eq!(full.probe.auth.label.as_deref(), Some("Amazon Bedrock"));
    assert_eq!(full.probe.auth.can_logout, Some(false));

    // 4. Direct env API key -> Clear without get_usage.
    let full = probe_with_usage(
        &make_opts("ok", &[("ANTHROPIC_API_KEY", "sk-ant-test")]),
        &instance_id,
    )
    .await;
    assert_eq!(full.usage, ProbeUsageUpdate::Clear);

    // 5. rate_limits_available: false -> Clear.
    let full = probe_with_usage(&make_opts("unsupported", &[]), &instance_id).await;
    assert_eq!(full.usage, ProbeUsageUpdate::Clear);

    // 6. Transient get_usage failure -> Unavailable snapshot.
    let full = probe_with_usage(&make_opts("error", &[]), &instance_id).await;
    match full.usage {
        ProbeUsageUpdate::Snapshot(snap) => {
            assert_eq!(
                snap.status,
                Some(goat2_contracts::ProviderUsageStatus::Unavailable)
            );
            assert_eq!(
                snap.status_detail.as_deref(),
                Some("Claude rate-limits check failed")
            );
            assert!(snap.windows.is_empty());
        }
        other => panic!("expected unavailable snapshot, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn probe_args_isolate_mcp_and_tools() {
    let normal = probe_args(false);
    assert!(normal.contains(&"--strict-mcp-config"));
    let mcp_pos = normal
        .iter()
        .position(|arg| *arg == "--mcp-config")
        .expect("--mcp-config present");
    assert_eq!(normal[mcp_pos + 1], "{\"mcpServers\":{}}");
    let tools_pos = normal
        .iter()
        .position(|arg| *arg == "--allowed-tools")
        .expect("--allowed-tools present");
    assert_eq!(normal[tools_pos + 1], "");

    let managed = probe_args(true);
    assert!(
        !managed.contains(&"--strict-mcp-config"),
        "managed-mcp.json forbids --strict-mcp-config"
    );
    assert!(managed.contains(&"--mcp-config"));
    assert!(managed.contains(&"--allowed-tools"));
}

#[tokio::test]
async fn read_capped_line_rejects_oversized_stdout_without_oom() {
    let oversized = vec![b'x'; MAX_PROBE_LINE_BYTES + 64];
    let mut cursor = std::io::Cursor::new(oversized);
    let mut total = 0usize;
    let err = read_capped_line(
        &mut cursor,
        &mut total,
        MAX_PROBE_LINE_BYTES,
        MAX_PROBE_TOTAL_BYTES,
    )
    .await
    .expect_err("oversized line must hit byte cap");
    assert!(err.contains("maximum size"), "{err}");
}

#[cfg(unix)]
#[tokio::test]
async fn slow_get_usage_times_out_within_budget_and_keeps_ready_probe() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-slow-usage-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import json, sys, time
args = sys.argv[1:]
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    frame = json.loads(line)
    if frame.get("type") == "control_request":
        rid = frame["request_id"]
        sub = frame["request"].get("subtype")
        if sub == "initialize":
            sys.stdout.write(json.dumps({"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {}}}) + "\n")
            sys.stdout.flush()
        elif sub == "get_usage":
            time.sleep(120)
"#;
    install_fake_cli(&fake_cli, script);

    let mut opts = LaunchOptions {
        binary: fake_cli,
        ..LaunchOptions::default()
    };
    opts.env.push(("ANTHROPIC_API_KEY".into(), String::new()));
    opts.env
        .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
    opts.env
        .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
    opts.env
        .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
    opts.env
        .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
    let instance_id = ProviderInstanceId::new("claudeAgent");

    // No tight wall clock (AGENTS.md: fake child, short deadline): the envelope is wide so the
    // CLI starts (--version, auth status, the control child) never use it up on a loaded
    // machine; the property is that the control budget, not the fake's 120 s hang, ends the
    // exchange, which only a run far under that hang shows.
    let started = Instant::now();
    let full = probe_with_usage_budget(
        &opts,
        &instance_id,
        Duration::from_secs(60),
        Duration::from_secs(5),
    )
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "the control budget must end a hanging get_usage, took {:?}",
        started.elapsed()
    );
    assert_eq!(full.probe.status, ServerProviderState::Ready);
    match full.usage {
        ProbeUsageUpdate::Snapshot(snap) => {
            assert_eq!(
                snap.status,
                Some(goat2_contracts::ProviderUsageStatus::Unavailable)
            );
            assert_eq!(
                snap.status_detail.as_deref(),
                Some("Claude rate-limits check timed out")
            );
        }
        other => panic!("expected unavailable snapshot on timeout, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parse_auth_status_maps_cloud_api_providers() {
    for (provider, expected_type, expected_label) in [
        ("bedrock", "bedrock", "Amazon Bedrock"),
        ("vertex", "vertex", "Google Vertex AI"),
        ("foundry", "foundry", "Microsoft Foundry"),
    ] {
        let parsed = parse_auth_status(&format!(
            r#"{{"loggedIn":false,"authMethod":"none","apiProvider":"{provider}"}}"#
        ));
        assert_eq!(parsed.status, ServerProviderAuthStatus::Authenticated);
        assert_eq!(parsed.auth_type.as_deref(), Some(expected_type));
        assert_eq!(parsed.label.as_deref(), Some(expected_label));
        assert_eq!(parsed.can_logout, Some(false));
    }
}

#[cfg(unix)]
#[tokio::test]
async fn probe_merges_live_models_extracts_routes_handles_cloud_env_and_falls_back_on_error() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-live-models-{}", util::uuid()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake_cli = dir.join("fake-claude");
    let script = r#"#!/usr/bin/env python3
import json, os, sys
args = sys.argv[1:]
mode = os.environ.get("FAKE_MODE", "gateway")
if args == ["--version"]:
    print("2.1.332 (Claude Code)")
    sys.exit(0)
if args == ["auth", "status"]:
    if mode == "vertex_env":
        print(json.dumps({"loggedIn": False, "authMethod": "none"}))
    elif mode == "foundry_init":
        print(json.dumps({"loggedIn": True, "authMethod": "third_party"}))
    elif mode == "bedrock":
        print(json.dumps({"loggedIn": True, "authMethod": "third_party", "apiProvider": "bedrock"}))
    else:
        print(json.dumps({"loggedIn": True, "authMethod": "claude.ai", "apiProvider": "firstParty"}))
    sys.exit(0)
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("type") != "control_request":
        continue
    rid = frame["request_id"]
    sub = frame["request"].get("subtype")
    if sub == "initialize":
        if mode == "init_fail":
            resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "init boom"}}
        elif mode == "bedrock":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "account": {"apiProvider": "bedrock"},
                "models": [
                    {"value": "default", "displayName": "Default", "resolvedModel": "us.anthropic.claude-opus-4-6-v1"},
                    {"value": "us.anthropic.claude-opus-4-6-v1", "displayName": "Opus 4.6", "resolvedModel": "us.anthropic.claude-opus-4-6-v1"},
                    {"value": "gateway/bedrock-custom", "displayName": "Bedrock Custom", "supportsEffort": True, "supportedEffortLevels": ["low", "high"]}
                ]
            }}}
        elif mode == "vertex_env":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "models": [
                    {"value": "claude-opus-4-6@20250514", "displayName": "Opus 4.6"}
                ]
            }}}
        elif mode == "foundry_init":
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "account": {"apiProvider": "foundry"},
                "models": []
            }}}
        else:
            resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {
                "models": [
                    {"value": "gateway/internal-1", "displayName": "Internal 1", "supportsThinkingOff": False, "supportsEffort": True, "supportedEffortLevels": ["medium", "max"]}
                ]
            }}}
    elif sub == "get_usage":
        resp = {"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": {"rate_limits_available": False}}}
    else:
        resp = {"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": "unexpected"}}
    sys.stdout.write(json.dumps(resp) + "\n")
    sys.stdout.flush()
"#;
    install_fake_cli(&fake_cli, script);

    let make_opts = |mode: &str, extra_env: &[(&str, &str)]| {
        let mut opts = LaunchOptions {
            binary: fake_cli.clone(),
            ..LaunchOptions::default()
        };
        opts.env.push(("FAKE_MODE".into(), mode.into()));
        opts.env.push(("ANTHROPIC_API_KEY".into(), String::new()));
        opts.env
            .push(("ANTHROPIC_AUTH_TOKEN".into(), String::new()));
        opts.env
            .push(("CLAUDE_CODE_USE_BEDROCK".into(), String::new()));
        opts.env
            .push(("CLAUDE_CODE_USE_VERTEX".into(), String::new()));
        opts.env
            .push(("CLAUDE_CODE_USE_FOUNDRY".into(), String::new()));
        for (k, v) in extra_env {
            opts.env.push(((*k).into(), (*v).into()));
        }
        opts
    };
    let instance_id = ProviderInstanceId::new("claudeAgent");
    let base_count = manifest_models(Some("2.1.332")).len();

    // 1. Bedrock: canonical catalog + custom model + wire route + Amazon Bedrock auth.
    let bedrock = probe_with_usage(&make_opts("bedrock", &[]), &instance_id).await;
    assert_eq!(bedrock.probe.status, ServerProviderState::Ready);
    assert_eq!(bedrock.probe.slash_commands.unwrap()[0].name, "compact");
    assert_eq!(bedrock.probe.auth.auth_type.as_deref(), Some("bedrock"));
    assert_eq!(bedrock.probe.auth.label.as_deref(), Some("Amazon Bedrock"));
    assert_eq!(bedrock.probe.auth.can_logout, Some(false));
    assert_eq!(bedrock.usage, ProbeUsageUpdate::Clear);
    assert_eq!(bedrock.probe.models.len(), base_count + 1);
    assert!(
        bedrock
            .probe
            .models
            .iter()
            .any(|m| m.slug == "gateway/bedrock-custom")
    );
    assert!(
        !bedrock
            .probe
            .models
            .iter()
            .any(|m| m.slug == "us.anthropic.claude-opus-4-6-v1"),
        "decorated Bedrock id must route canonical catalog slug instead of duplicating it"
    );
    assert_eq!(
        bedrock
            .model_routes
            .as_ref()
            .and_then(|r| r.get("claude-opus-4-6"))
            .map(String::as_str),
        Some("us.anthropic.claude-opus-4-6-v1")
    );

    // 2. Vertex via CLAUDE_CODE_USE_VERTEX=1 even when `auth status` says loggedIn: false.
    let vertex = probe_with_usage(
        &make_opts("vertex_env", &[("CLAUDE_CODE_USE_VERTEX", "1")]),
        &instance_id,
    )
    .await;
    assert_eq!(vertex.probe.status, ServerProviderState::Ready);
    assert_eq!(
        vertex.probe.auth.status,
        ServerProviderAuthStatus::Authenticated
    );
    assert_eq!(vertex.probe.auth.auth_type.as_deref(), Some("vertex"));
    assert_eq!(vertex.probe.auth.label.as_deref(), Some("Google Vertex AI"));
    assert_eq!(vertex.probe.auth.can_logout, Some(false));
    assert_eq!(
        vertex
            .model_routes
            .as_ref()
            .and_then(|r| r.get("claude-opus-4-6"))
            .map(String::as_str),
        Some("claude-opus-4-6@20250514")
    );

    // 3. Foundry discovered via `init.account.apiProvider`.
    let foundry = probe_with_usage(&make_opts("foundry_init", &[]), &instance_id).await;
    assert_eq!(foundry.probe.auth.auth_type.as_deref(), Some("foundry"));
    assert_eq!(
        foundry.probe.auth.label.as_deref(),
        Some("Microsoft Foundry")
    );
    assert_eq!(foundry.probe.auth.can_logout, Some(false));

    // 4. First-party with custom gateway model -> authoritative empty routes.
    let gateway = probe_with_usage(&make_opts("gateway", &[]), &instance_id).await;
    assert_eq!(gateway.probe.models.len(), base_count + 1);
    assert!(
        gateway
            .probe
            .models
            .iter()
            .any(|m| m.slug == "gateway/internal-1")
    );
    assert_eq!(gateway.model_routes, Some(BTreeMap::new()));
    assert!(gateway.mandatory_thinking.contains("gateway/internal-1"));
    assert!(bedrock.mandatory_thinking.is_empty());
    let live: Vec<_> = gateway
        .probe
        .models
        .iter()
        .filter(|m| m.supports_text_generation == Some(true))
        .map(|m| m.slug.as_str())
        .collect();
    assert_eq!(live, ["gateway/internal-1"]);
    assert_eq!(
        foundry.probe.catalog_freshness,
        Some(goat2_contracts::CatalogFreshness::CuratedFallback)
    );

    // 5. `initialize` failure falls back cleanly to manifest_models and returns `None` routes
    // so previously cached Bedrock/Vertex routes are preserved across transient probe failures.
    let fallback = probe_with_usage(&make_opts("init_fail", &[]), &instance_id).await;
    assert_eq!(fallback.probe.status, ServerProviderState::Ready);
    assert_eq!(fallback.probe.models.len(), base_count);
    assert_eq!(fallback.model_routes, None);
    assert_eq!(
        fallback.probe.catalog_freshness,
        Some(goat2_contracts::CatalogFreshness::CuratedFallback)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn skill_discovery_expands_instance_tilde_config_dir_without_joining_cwd() {
    let home = if cfg!(windows) {
        std::path::PathBuf::from(r"C:\virtual\home")
    } else {
        std::path::PathBuf::from("/virtual/home")
    };
    let cwd = if cfg!(windows) {
        std::path::PathBuf::from(r"C:\virtual\worktree")
    } else {
        std::path::PathBuf::from("/virtual/worktree")
    };
    for raw in ["~", "~/.claude-alt", r"~\.claude-alt"] {
        let options = LaunchOptions {
            env: vec![
                ("HOME".into(), home.display().to_string()),
                ("CLAUDE_CONFIG_DIR".into(), raw.into()),
            ],
            ..LaunchOptions::default()
        };
        let discovery = skill_discovery_options(&options, Some(&cwd)).unwrap();
        let expected = if raw == "~" {
            home.clone()
        } else {
            home.join(".claude-alt")
        };
        assert_eq!(discovery.config_dir, expected, "raw={raw}");
        assert!(discovery.private_config, "raw={raw}");
    }
}

mod run_output;

#[cfg(unix)]
mod parallel;

#[cfg(unix)]
mod closed_network;
#[cfg(unix)]
mod rotation;
