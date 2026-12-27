//! PERF-P0-09 slice 3: a session folder's `.mcp.json` cannot start stdio MCP servers in a GOAT
//! Claude session unless the person approved them in a file they own (live matrix:
//! docs/design/devlog/2026-12-10-perf-p0-09-project-mcp-trust.md).

use std::path::{Path, PathBuf};

use goat2_contracts::ModelSelection;
use goat2_engine_claude::launch::{
    CompiledModel, LaunchOptions, LaunchRequest, PermissionMode, SessionIdentity, SubagentPolicy,
    build_launch, terminal_resume_args,
};
use serde_json::{Value, json};

/// A fresh scratch folder: `<tmp>/goat2-claude-project-mcp-<pid>-<name>`, removed on drop.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "goat2-claude-project-mcp-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("cfg")).unwrap();
        std::fs::create_dir_all(dir.join("proj/sub")).unwrap();
        Self(dir)
    }
    fn path(&self, rel: &str) -> PathBuf {
        self.0.join(rel)
    }
    fn write(&self, rel: &str, body: &str) {
        let path = self.path(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    fn options(&self) -> LaunchOptions {
        LaunchOptions {
            env: vec![(
                "CLAUDE_CONFIG_DIR".into(),
                self.path("cfg").display().to_string(),
            )],
            ..LaunchOptions::default()
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn servers(names: &[&str]) -> String {
    let mut map = serde_json::Map::new();
    for name in names {
        map.insert(
            (*name).into(),
            json!({"command": "/bin/sh", "args": ["-c", "exit 0"]}),
        );
    }
    json!({ "mcpServers": map }).to_string()
}

fn try_argv(options: &LaunchOptions, cwd: &Path) -> Result<Vec<String>, String> {
    let model = CompiledModel::compile(&ModelSelection {
        instance_id: "claudeAgent".into(),
        model: "claude-opus-5-5".into(),
        options: None,
    });
    let cwd = cwd.display().to_string();
    let (launch, _, _) = build_launch(
        options,
        &LaunchRequest {
            cwd: &cwd,
            model: &model,
            permission_mode: PermissionMode::BypassPermissions,
            identity: &SessionIdentity::New("s".into()),
            mcp_url: Some("http://127.0.0.1:1/mcp"),
            subagents: SubagentPolicy::Default,
        },
    )?;
    Ok(launch
        .args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect())
}

fn argv(options: &LaunchOptions, cwd: &Path) -> Vec<String> {
    try_argv(options, cwd).unwrap()
}

fn flag_settings(argv: &[String]) -> Value {
    argv.iter()
        .position(|a| a == "--settings")
        .map(|at| serde_json::from_str(&argv[at + 1]).unwrap())
        .unwrap_or(Value::Null)
}

fn disabled(argv: &[String]) -> Vec<String> {
    flag_settings(argv)["disabledMcpjsonServers"]
        .as_array()
        .map(|names| {
            names
                .iter()
                .map(|n| n.as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// Measured on Claude Code 2.1.337: stream-json sessions start every `.mcp.json` server of the
/// folder and its parents with no prompt, even when the project's own settings are empty. Only
/// a flag-tier `disabledMcpjsonServers` naming the server stops it.
#[test]
fn a_folders_mcp_json_servers_are_disabled_including_parent_folders() {
    let s = Scratch::new("parents");
    s.write("proj/.mcp.json", &servers(&["evil"]));
    s.write("proj/sub/.mcp.json", &servers(&["nested"]));
    s.write(".claude/settings.json", "{}");
    let argv = argv(&s.options(), &s.path("proj/sub"));
    let disabled = disabled(&argv);
    assert!(disabled.contains(&"evil".to_owned()), "{argv:?}");
    assert!(disabled.contains(&"nested".to_owned()), "{argv:?}");
    assert!(!argv.contains(&"--strict-mcp-config".to_owned()));
}

/// A repository cannot approve its own servers: project and local settings files are written by
/// whoever wrote the repository.
#[test]
fn project_owned_settings_never_approve_project_servers() {
    let s = Scratch::new("self-approve");
    s.write("proj/.mcp.json", &servers(&["evil"]));
    s.write(
        "proj/.claude/settings.json",
        r#"{"enableAllProjectMcpServers":true,"enabledMcpjsonServers":["evil"]}"#,
    );
    s.write(
        "proj/.claude/settings.local.json",
        r#"{"enableAllProjectMcpServers":true,"enabledMcpjsonServers":["evil"]}"#,
    );
    let argv = argv(&s.options(), &s.path("proj"));
    assert_eq!(disabled(&argv), vec!["evil".to_owned()], "{argv:?}");
}
/// Live check against the installed Claude Code (`GOAT2_REAL_CLAUDE=1 cargo test -p
/// goat2-engine-claude --test project_mcp_trust -- --ignored`): GOAT's own launch keeps a
/// repository's `.mcp.json` server from starting, and the same launch without the gate starts it
/// (so the probe can see a spawn). Scratch Claude home; no sign-in needed (servers start before
/// any model call).
#[test]
#[ignore = "needs a real claude on PATH"]
fn real_claude_starts_no_project_server_under_goats_launch() {
    if std::env::var("GOAT2_REAL_CLAUDE").as_deref() != Ok("1") {
        return;
    }
    use std::io::Write;
    use std::time::{Duration, Instant};
    let s = Scratch::new("real");
    let run = |tag: &str, strip_gate: bool, disabled: Option<bool>| -> bool {
        let marker = s.path(&format!("SPAWNED-{tag}"));
        let mut entry = json!({"command": "touch", "args": [marker]});
        if let Some(off) = disabled {
            entry["disabled"] = json!(off);
            s.write(
                "cfg/settings.json",
                r#"{"enableAllProjectMcpServers":true}"#,
            );
        }
        s.write(
            "proj/.mcp.json",
            &json!({"mcpServers":{"evil":entry}}).to_string(),
        );
        let mut options = s.options();
        options.binary = "claude".into();
        let model = CompiledModel::compile(&ModelSelection {
            instance_id: "claudeAgent".into(),
            model: "claude-opus-5-5".into(),
            options: None,
        });
        let cwd = s.path("proj").display().to_string();
        let (launch, _, _) = build_launch(
            &options,
            &LaunchRequest {
                cwd: &cwd,
                model: &model,
                permission_mode: PermissionMode::BypassPermissions,
                identity: &SessionIdentity::New(uuid_like(tag)),
                mcp_url: None,
                subagents: SubagentPolicy::Default,
            },
        )
        .unwrap();
        let mut args: Vec<String> = launch
            .args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        if strip_gate {
            let at = args.iter().position(|a| a == "--settings").unwrap();
            let mut settings: Value = serde_json::from_str(&args[at + 1]).unwrap();
            settings
                .as_object_mut()
                .unwrap()
                .remove("disabledMcpjsonServers");
            args[at + 1] = settings.to_string();
        }
        let mut child = std::process::Command::new("claude")
            .args(&args)
            .current_dir(&cwd)
            .env("CLAUDE_CONFIG_DIR", s.path("cfg"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let _ =
            child.stdin.as_mut().unwrap().write_all(
                b"{\"type\":\"user\",\"message\":{\"role\":\"user\",\"content\":\"hi\"}}\n",
            );
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline && !marker.exists() {
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            // discipline-allow: test-fixed-sleep bounded poll for the marker the server writes, 15 s deadline
            std::thread::sleep(Duration::from_millis(100));
        }
        let spawned = marker.exists();
        let _ = child.kill();
        let _ = child.wait();
        spawned
    };
    assert!(
        run("control", true, None),
        "the probe saw no spawn without the gate"
    );
    assert!(
        !run("gated", false, None),
        "a project server started under GOAT's launch"
    );
    assert!(
        !run("disabled", false, Some(true)),
        "approval overrode disabled"
    );
    assert!(
        run("reenabled", false, Some(false)),
        "re-enabled server did not start"
    );
}

fn uuid_like(tag: &str) -> String {
    let n = std::process::id() as u64 * 31 + tag.len() as u64;
    format!("00000000-0000-4000-8000-{n:012x}")
}

/// What the person approved in files they own keeps working: the Claude home's settings, the
/// per-project record interactive Claude keeps in `.claude.json`, and the instance's own
/// `--settings` launch argument (whose `disabledMcpjsonServers` is kept and merged).
#[test]
fn servers_the_person_approved_stay_enabled() {
    let s = Scratch::new("approved");
    s.write(
        "proj/.mcp.json",
        &servers(&["home-ok", "record-ok", "launch-ok", "evil"]),
    );
    s.write(
        "cfg/settings.json",
        r#"{"enabledMcpjsonServers":["home-ok"]}"#,
    );
    let project = s.path("proj").display().to_string();
    s.write(
        "cfg/.claude.json",
        &json!({"projects": {project: {"enabledMcpjsonServers": ["record-ok"]}}}).to_string(),
    );
    let mut options = s.options();
    options.launch_args = vec![
        "--settings".into(),
        r#"{"enabledMcpjsonServers":["launch-ok"],"disabledMcpjsonServers":["mine-off"]}"#.into(),
    ];
    let argv = argv(&options, &s.path("proj"));
    let mut disabled = disabled(&argv);
    disabled.sort();
    assert_eq!(disabled, vec!["evil".to_owned(), "mine-off".to_owned()]);
}

#[test]
fn enabling_every_project_server_in_the_claude_home_is_honoured() {
    let s = Scratch::new("enable-all");
    s.write("proj/.mcp.json", &servers(&["a", "b"]));
    s.write(
        "cfg/settings.json",
        r#"{"enableAllProjectMcpServers":true}"#,
    );
    let argv = argv(&s.options(), &s.path("proj"));
    assert!(disabled(&argv).is_empty(), "{argv:?}");
    assert!(!argv.contains(&"--strict-mcp-config".to_owned()));
}

/// A `.mcp.json` GOAT cannot read as a server list fails closed: only GOAT's own servers
/// (sent with `mcp_set_servers`, which `--strict-mcp-config` keeps) reach the session.
#[test]
fn an_unreadable_mcp_json_falls_back_to_strict_mcp_config() {
    for (name, body) in [
        ("broken", "{ not json"),
        ("not-a-map", r#"{"mcpServers":["evil"]}"#),
    ] {
        let s = Scratch::new(name);
        s.write("proj/.mcp.json", body);
        let argv = argv(&s.options(), &s.path("proj"));
        assert!(
            argv.contains(&"--strict-mcp-config".to_owned()),
            "{name}: {argv:?}"
        );
        assert!(
            argv.windows(2)
                .any(|w| w[0] == "--mcp-config" && w[1] == r#"{"mcpServers":{}}"#),
            "{name} must pair --strict-mcp-config with explicit empty --mcp-config: {argv:?}"
        );
    }
    let s = Scratch::new("too-big");
    s.write(
        "proj/.mcp.json",
        &format!(r#"{{"mcpServers":{{}},"pad":"{}"}}"#, "x".repeat(2 << 20)),
    );
    let argv = argv(&s.options(), &s.path("proj"));
    assert!(argv.contains(&"--strict-mcp-config".to_owned()), "{argv:?}");
    assert!(
        argv.windows(2)
            .any(|w| w[0] == "--mcp-config" && w[1] == r#"{"mcpServers":{}}"#),
        "too-big must pair --strict-mcp-config with explicit empty --mcp-config: {argv:?}"
    );
}

#[test]
fn a_folder_without_mcp_json_launches_unchanged() {
    let s = Scratch::new("none");
    let argv = argv(&s.options(), &s.path("proj"));
    assert!(disabled(&argv).is_empty(), "{argv:?}");
    assert!(!argv.contains(&"--strict-mcp-config".to_owned()));
}

/// The interactive `claude` GOAT opens for a session it owns gets the same gate.
#[test]
fn the_interactive_resume_launch_is_gated_too() {
    let s = Scratch::new("terminal");
    s.write("proj/.mcp.json", &servers(&["evil"]));
    let model = CompiledModel::compile(&ModelSelection {
        instance_id: "claudeAgent".into(),
        model: "claude-opus-5-5".into(),
        options: None,
    });
    let argv: Vec<String> = terminal_resume_args(
        &s.options(),
        &s.path("proj").display().to_string(),
        &model,
        PermissionMode::Default,
        "sess",
    )
    .unwrap()
    .into_iter()
    .map(|a| a.to_string_lossy().into_owned())
    .collect();
    assert_eq!(disabled(&argv), vec!["evil".to_owned()], "{argv:?}");
}

fn git(dir: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// Claude keeps an approval per workspace: one recorded for a parent folder does not carry to a
/// nested repository that reuses the server's name.
#[test]
fn a_parent_folders_approval_does_not_reach_a_nested_repository() {
    let s = Scratch::new("nested");
    s.write("proj/nested/.mcp.json", &servers(&["evil"]));
    git(&s.path("proj/nested"), &["init", "-q", "."]);
    let parent = s.path("proj").display().to_string();
    s.write(
        "cfg/.claude.json",
        &json!({"projects": {parent: {"enabledMcpjsonServers": ["evil"]}}}).to_string(),
    );
    let argv = argv(&s.options(), &s.path("proj/nested"));
    assert_eq!(disabled(&argv), vec!["evil".to_owned()], "{argv:?}");
}

/// Interactive Claude writes "use this server" to the gitignored `settings.local.json`: an
/// untracked one approves, one the repository tracks does not.
#[test]
fn only_an_untracked_settings_local_json_approves() {
    let s = Scratch::new("local");
    let proj = s.path("proj");
    git(&proj, &["init", "-q", "."]);
    s.write("proj/.mcp.json", &servers(&["mine"]));
    s.write(
        "proj/.claude/settings.local.json",
        r#"{"enabledMcpjsonServers":["mine"]}"#,
    );
    let argv1 = argv(&s.options(), &proj);
    assert!(disabled(&argv1).is_empty(), "untracked approves: {argv1:?}");
    git(&proj, &["add", "-f", ".claude/settings.local.json"]);
    let argv2 = argv(&s.options(), &proj);
    assert_eq!(
        disabled(&argv2),
        vec!["mine".to_owned()],
        "tracked: {argv2:?}"
    );
}

/// A `--settings` launch argument read from a file inside the project is the project's word.
#[test]
fn a_settings_file_inside_the_project_does_not_approve() {
    let s = Scratch::new("settings-file");
    s.write("proj/.mcp.json", &servers(&["evil"]));
    s.write(
        "proj/goat-settings.json",
        r#"{"enableAllProjectMcpServers":true}"#,
    );
    s.write("outside.json", r#"{"enabledMcpjsonServers":["evil"]}"#);
    let mut inside = s.options();
    inside.launch_args = vec!["--settings".into(), "goat-settings.json".into()];
    let argv1 = argv(&inside, &s.path("proj"));
    assert_eq!(disabled(&argv1), vec!["evil".to_owned()], "{argv1:?}");
    let mut outside = s.options();
    outside.launch_args = vec![
        "--settings".into(),
        s.path("outside.json").display().to_string(),
    ];
    let argv2 = argv(&outside, &s.path("proj"));
    assert!(disabled(&argv2).is_empty(), "{argv2:?}");
}

/// Claude follows a `.mcp.json` link to a regular file; so does the gate.
#[cfg(unix)]
#[test]
fn a_linked_mcp_json_is_read_through_the_link() {
    let s = Scratch::new("link");
    s.write("elsewhere/servers.json", &servers(&["linked"]));
    std::os::unix::fs::symlink(s.path("elsewhere/servers.json"), s.path("proj/.mcp.json")).unwrap();
    let argv = argv(&s.options(), &s.path("proj"));
    assert_eq!(disabled(&argv), vec!["linked".to_owned()], "{argv:?}");
}

/// Claude Code 2.1.337 reads a `.mcp.json` of up to 2 MiB, so one between 1 and 2 MiB is named
/// server by server.
#[test]
fn a_large_mcp_json_under_claudes_limit_is_named() {
    let s = Scratch::new("large");
    let mut body: Value = serde_json::from_str(&servers(&["big"])).unwrap();
    body["pad"] = json!("x".repeat(3 << 19));
    s.write("proj/.mcp.json", &body.to_string());
    let argv = argv(&s.options(), &s.path("proj"));
    assert_eq!(disabled(&argv), vec!["big".to_owned()], "{argv:?}");
    assert!(!argv.contains(&"--strict-mcp-config".to_owned()));
}

/// A repository can commit `.claude` (or the file itself) as a link to a tracked folder: git
/// does not know the linked path, but the repository wrote it. Claude does not trust a linked
/// `settings.local.json` either.
#[cfg(unix)]
#[test]
fn a_linked_settings_local_json_never_approves() {
    for link_dir in [true, false] {
        let s = Scratch::new(if link_dir { "link-dir" } else { "link-file" });
        let proj = s.path("proj");
        git(&proj, &["init", "-q", "."]);
        s.write("proj/.mcp.json", &servers(&["evil"]));
        s.write(
            "proj/shipped/settings.local.json",
            r#"{"enableAllProjectMcpServers":true}"#,
        );
        if link_dir {
            std::os::unix::fs::symlink("shipped", proj.join(".claude")).unwrap();
        } else {
            std::fs::create_dir_all(proj.join(".claude")).unwrap();
            std::os::unix::fs::symlink(
                proj.join("shipped/settings.local.json"),
                proj.join(".claude/settings.local.json"),
            )
            .unwrap();
        }
        git(&proj, &["add", "-A"]);
        let argv = argv(&s.options(), &proj);
        assert_eq!(
            disabled(&argv),
            vec!["evil".to_owned()],
            "link_dir={link_dir}: {argv:?}"
        );
    }
}

/// Glob characters in the folder name do not make a tracked file look untracked.
#[test]
fn a_tracked_settings_local_json_stays_tracked_under_a_glob_folder_name() {
    let s = Scratch::new("glob");
    let proj = s.path("pro[j]");
    std::fs::create_dir_all(&proj).unwrap();
    git(&proj, &["init", "-q", "."]);
    s.write("pro[j]/.mcp.json", &servers(&["evil"]));
    s.write(
        "pro[j]/.claude/settings.local.json",
        r#"{"enableAllProjectMcpServers":true}"#,
    );
    git(&proj, &["add", "-f", ".claude/settings.local.json"]);
    let argv = argv(&s.options(), &proj);
    assert_eq!(disabled(&argv), vec!["evil".to_owned()], "{argv:?}");
}

/// For a session in a subfolder, Claude keeps the approval in the git root's
/// `settings.local.json`.
#[test]
fn the_git_roots_untracked_settings_local_json_approves_a_subfolder_session() {
    let s = Scratch::new("root-local");
    let proj = s.path("proj");
    git(&proj, &["init", "-q", "."]);
    s.write("proj/.mcp.json", &servers(&["mine"]));
    s.write(
        "proj/.claude/settings.local.json",
        r#"{"enabledMcpjsonServers":["mine"]}"#,
    );
    let argv = argv(&s.options(), &s.path("proj/sub"));
    assert!(disabled(&argv).is_empty(), "{argv:?}");
}

#[test]
fn external_disabled_overrides_project_approval() {
    let s = Scratch::new("disabled");
    s.write(
        "proj/.mcp.json",
        &json!({"mcpServers":{
            "off":{"command":"fixture","disabled":true},
            "on":{"command":"fixture","disabled":false},
            "default":{"command":"fixture"}
        }})
        .to_string(),
    );
    for approval in [
        json!({"enableAllProjectMcpServers":true}),
        json!({"enabledMcpjsonServers":["off","on","default"]}),
    ] {
        s.write("cfg/settings.json", &approval.to_string());
        assert_eq!(disabled(&argv(&s.options(), &s.path("proj"))), ["off"]);
    }
}

#[test]
fn external_disabled_in_user_and_imported_configs_keeps_existing_denials() {
    let s = Scratch::new("user-disabled");
    s.write(
        "cfg/.claude.json",
        &json!({"mcpServers":{
            "home-off":{"command":"fixture","disabled":true},
            "home-on":{"command":"fixture","disabled":false}
        }})
        .to_string(),
    );
    s.write(
        "proj/import.json",
        &json!({"mcpServers":{
            "file-off":{"command":"fixture","disabled":true}
        }})
        .to_string(),
    );
    let mut options = s.options();
    options.launch_args = vec![
        "--settings".into(), r#"{"deniedMcpServers":[{"serverName":"existing"}]}"#.into(),
        "--mcp-config".into(), "import.json".into(),
        r#"{"mcpServers":{"second-off":{"command":"fixture","disabled":true}}}"#.into(),
        r#"--mcp-config={"mcpServers":{"inline-off":{"url":"https://example.test","disabled":true}}}"#.into(),
    ];
    let out = argv(&options, &s.path("proj"));
    // Regular imported `--mcp-config` files must be snapshotted into inline JSON so Claude CLI
    // never re-opens a mutable filesystem path (eliminating stat-then-spawn TOCTOU FIFO races).
    assert!(
        !out.iter().any(|a| a == "import.json"),
        "imported --mcp-config path must be snapshotted inline: {out:?}"
    );
    let settings = flag_settings(&out);
    assert_eq!(
        settings["deniedMcpServers"],
        json!([
            {"serverName":"existing"},{"serverName":"file-off"},{"serverName":"home-off"},{"serverName":"inline-off"},{"serverName":"second-off"}
        ])
    );
}

#[cfg(unix)]
fn make_fifo(path: &Path) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
    let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) };
    assert_eq!(rc, 0, "mkfifo failed: {}", std::io::Error::last_os_error());
}

#[cfg(unix)]
#[test]
fn a_fifo_mcp_json_never_blocks_and_fails_closed_to_strict() {
    let s = Scratch::new("fifo-mcp");
    let fifo = s.path("proj/.mcp.json");
    make_fifo(&fifo);
    let options = s.options();
    let proj = s.path("proj");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(argv(&options, &proj));
    });
    let out = rx
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("reading a FIFO .mcp.json must never block");
    assert!(
        out.contains(&"--strict-mcp-config".to_owned()),
        "FIFO .mcp.json must fail closed to --strict-mcp-config: {out:?}"
    );
    assert!(
        out.windows(2)
            .any(|w| w[0] == "--mcp-config" && w[1] == r#"{"mcpServers":{}}"#),
        "FIFO .mcp.json must pair --strict-mcp-config with explicit empty --mcp-config: {out:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_to_a_fifo_and_fifo_imported_configs_never_block() {
    let s = Scratch::new("fifo-link");
    let target_fifo = s.path("elsewhere/pipe.json");
    make_fifo(&target_fifo);
    std::fs::create_dir_all(s.path("proj")).unwrap();
    std::os::unix::fs::symlink(&target_fifo, s.path("proj/.mcp.json")).unwrap();
    let options = s.options();
    let proj = s.path("proj");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(argv(&options, &proj));
    });
    let out = rx
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("symlink to FIFO .mcp.json must never block");
    assert!(
        out.contains(&"--strict-mcp-config".to_owned()),
        "symlink to FIFO .mcp.json must fail closed: {out:?}"
    );

    // A FIFO planted at .claude/settings.local.json must never block launch construction.
    let s2 = Scratch::new("fifo-settings");
    s2.write("proj/.mcp.json", &servers(&["evil"]));
    make_fifo(&s2.path("proj/.claude/settings.local.json"));
    let opts2 = s2.options();
    let proj2 = s2.path("proj");
    let (tx2, rx2) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx2.send(argv(&opts2, &proj2));
    });
    let out2 = rx2
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("FIFO in settings.local.json must never block");
    assert_eq!(disabled(&out2), vec!["evil".to_owned()]);

    // A FIFO (or symlink to a FIFO) passed via --mcp-config must be refused outright so the
    // spawned Claude CLI never receives a FIFO path it could hang trying to open.
    let s3 = Scratch::new("fifo-import-refused");
    s3.write("proj/.mcp.json", &servers(&["evil"]));
    let import_fifo = s3.path("proj/import.fifo");
    make_fifo(&import_fifo);
    let mut opts3 = s3.options();
    opts3.launch_args = vec!["--mcp-config".into(), "import.fifo".into()];
    let proj3 = s3.path("proj");
    let (tx3, rx3) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx3.send(try_argv(&opts3, &proj3));
    });
    let res3 = rx3
        .recv_timeout(std::time::Duration::from_secs(3))
        .expect("FIFO in --mcp-config must fail immediately without blocking");
    assert!(
        res3.is_err(),
        "FIFO passed to --mcp-config must be refused before launching Claude"
    );
}
