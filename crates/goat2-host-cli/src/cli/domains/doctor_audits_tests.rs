use goat2_host_diagnostics::doctor::hook_footprint::When;
use serde_json::json;

use super::*;
use crate::cli::args::{CliCommand, DoctorCommand};
use crate::cli::output::format_outcome;

/// A home, a data folder and a project with a `sub` folder in it.
struct Machine {
    dir: tempfile::TempDir,
}

impl Machine {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["home", "data", "work/.git", "work/sub"] {
            std::fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        Self { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) -> PathBuf {
        let path = self.path(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        path
    }

    fn places(&self, cwd: &str) -> Places {
        let (data, cwd) = (self.path("data"), self.path(cwd));
        Places::new(&data, Some(&cwd), self.path("home"), &|_| None).unwrap()
    }

    fn sources(&self, cwd: &str) -> Vec<Source> {
        hook_sources(&self.places(cwd), &[])
    }
}

fn start_hook(command: &str) -> Value {
    json!({"SessionStart": [{"hooks": [{"type": "command", "command": command}]}]})
}

fn hooks_file(command: &str) -> String {
    json!({"hooks": start_hook(command)}).to_string()
}

/// JSON and text as `goat2` prints them.
fn printed(audit: DoctorAudit, result: &Audit) -> (Value, String) {
    let command = CliCommand::Doctor(DoctorCommand::Audit { audit, cwd: None });
    let outcome = outcome_of(result.report.health, result);
    let json = format_outcome(&outcome, Some(&command), true).stdout;
    let text = format_outcome(&outcome, Some(&command), false).stdout;
    for shown in [&json, &text] {
        assert!(
            !shown.contains("[REDACTED]"),
            "a name reads as a credential: {shown}"
        );
    }
    (serde_json::from_str(&json).unwrap(), text)
}

#[test]
fn instruction_files_follow_each_provider_from_home_to_the_folder() {
    let machine = Machine::new();
    machine.write("home/.codex/AGENTS.md", "x");
    machine.write("home/.codex/AGENTS.override.md", "xx");
    machine.write("home/.claude/CLAUDE.md", "xxx");
    machine.write("home/.gemini/GEMINI.md", "xxxx");
    machine.write("work/AGENTS.md", "x".repeat(40_000));
    machine.write("work/.claude/CLAUDE.md", "xxxxx");
    machine.write("work/sub/AGENTS.md", "xxxxxx");
    machine.write("AGENTS.md", "above the project");
    machine.write("CLAUDE.md", "above  ");
    std::fs::create_dir(machine.path("work/sub/CLAUDE.md")).unwrap();
    let files: Vec<_> = instruction_files(&machine.places("work/sub"))
        .into_iter()
        .map(|file| (file.provider, file.workspace, file.bytes))
        .collect();
    assert_eq!(
        files,
        [
            (Provider::Codex, false, 2),
            (Provider::Codex, true, 40_000),
            (Provider::Codex, true, 6),
            (Provider::Claude, false, 3),
            (Provider::Claude, true, 7),
            (Provider::Claude, true, 5),
            (Provider::Antigravity, false, 4),
            (Provider::Antigravity, true, 40_000),
            (Provider::Antigravity, true, 6),
        ]
    );
}

/// The home folder as the project: its files are read once.
#[test]
fn a_file_is_counted_once_per_provider() {
    let machine = Machine::new();
    machine.write("home/.git/HEAD", "x");
    machine.write("home/.claude/CLAUDE.md", "xxx");
    machine.write("home/notes/a", "x");
    for cwd in ["home", "home/notes"] {
        let files = instruction_files(&machine.places(cwd));
        assert_eq!((files.len(), files[0].bytes), (1, 3), "{cwd}: {files:?}");
    }
}

#[test]
fn moved_config_folders_are_followed_and_a_bad_folder_is_refused() {
    let machine = Machine::new();
    machine.write("elsewhere/AGENTS.md", "xxx");
    let moved = machine.path("elsewhere").into_os_string();
    let var = |name: &str| (name == "CODEX_HOME").then(|| moved.clone());
    let new = |cwd: &str| {
        let (data, cwd) = (machine.path("data"), machine.path(cwd));
        Places::new(&data, Some(&cwd), machine.path("home"), &var)
    };
    let files = instruction_files(&new("work").unwrap());
    assert_eq!((files.len(), files[0].bytes), (1, 3));
    assert!(new("gone").is_err());
}

#[test]
fn prompt_audit_adds_up_and_never_shows_content() {
    let machine = Machine::new();
    let skill = |name: &str, extra: &str| {
        format!("---\nname: {name}\ndescription: Does {name}.\n{extra}---\nhunter2 body\n")
    };
    machine.write("home/.codex/skills/alpha/SKILL.md", skill("alpha", ""));
    machine.write("home/.claude/skills/beta/SKILL.md", skill("beta", ""));
    let person_only = skill("gamma", "disable-model-invocation: true\n");
    machine.write("home/.claude/skills/gamma/SKILL.md", person_only);
    machine.write("work/AGENTS.md", "hunter2 ".repeat(5_000));
    let audit = prompt(&machine.places("work")).unwrap();
    let (json, text) = printed(DoctorAudit::Prompt, &audit);

    assert_eq!(json["status"], "ok");
    assert_eq!(json["health"], "warn");
    let starts = json["prompt"]["starts"].as_array().unwrap();
    assert_eq!(starts[0]["provider"], "codex");
    assert_eq!(starts[0]["fileBytes"], 40_000);
    assert_eq!(starts[0]["skillBytes"], "alphaDoes alpha.".len());
    assert_eq!(starts[1]["skillBytes"], "betaDoes beta.".len());
    let sum = |start: &Value| {
        ["goatBytes", "toolBytes", "fileBytes", "skillBytes"]
            .map(|key| start[key].as_u64().unwrap())
            .iter()
            .sum::<u64>()
    };
    for start in starts {
        assert_eq!(start["totalBytes"], sum(start));
        // The compiled-in budget has every profile and tool this names.
        assert!(start["goatBytes"].as_u64().unwrap() > 1_000, "{start}");
        assert!(start["toolBytes"].as_u64().unwrap() > 1_000, "{start}");
    }
    assert!(starts[1]["toolBytes"].as_u64() > starts[0]["toolBytes"].as_u64());
    assert_eq!(json["prompt"]["skillsOff"], 1);
    assert!(text.contains("What a session starts with"), "{text}");
    assert!(
        text.contains("is 40.0 KB, and every Codex and Antigravity session"),
        "{text}"
    );
    assert!(text.contains("Instruction files in "), "{text}");
    assert!(!text.contains("hunter2") && !json.to_string().contains("hunter2"));
}

#[test]
fn hook_configs_are_found_in_every_place() {
    let machine = Machine::new();
    let managed = machine.write("etc/managed.json", hooks_file("sh managed"));
    machine.write("home/.claude/settings.json", hooks_file("sh a"));
    machine.write("work/.claude/settings.local.json", hooks_file("sh b"));
    let plugin = machine.path("plugin");
    machine.write("plugin/hooks/hooks.json", hooks_file("sh e"));
    let installed = json!({"version": 2, "plugins": {
        "on@m": [{"scope": "user", "installPath": plugin}],
        "elsewhere@m": [{"scope": "project", "projectPath": machine.path("home"), "installPath": plugin}],
    }});
    machine.write(
        "home/.claude/plugins/installed_plugins.json",
        installed.to_string(),
    );
    let sources = hook_sources(&machine.places("work"), &[(Tool::Claude, managed)]);
    let found: Vec<_> = sources
        .iter()
        .map(|s| (s.tool, s.scope, s.hooks.len()))
        .collect();
    assert_eq!(
        found,
        [
            (Tool::Claude, Scope::Managed, 1),
            (Tool::Claude, Scope::User, 1),
            (Tool::Claude, Scope::Workspace, 1),
            (Tool::Claude, Scope::Plugin, 1),
        ]
    );
    assert!(sources.iter().all(|s| s.hooks[0].when == When::Start));
    // In the home folder the workspace's files are the person's own, once.
    assert_eq!(machine.sources("home").len(), 2);
}

#[test]
fn codex_hooks_run_only_once_trusted() {
    let machine = Machine::new();
    let hooks = machine.write(
        "home/.codex/hooks.json",
        json!({"hooks": {"Stop": [{"hooks": [
            {"type": "command", "command": "sh a"},
            {"type": "command", "command": "sh b"},
            {"type": "command", "command": "sh c"},
        ]}]}})
        .to_string(),
    );
    let key = |at: usize| hooks::codex_key(&hooks.to_string_lossy(), "Stop", 0, at);
    let plugin_file = Path::new("hooks").join("hooks.json");
    let plugin_key = format!("tool@market:{}:session_start:0:0", plugin_file.display());
    let config = format!(
        "[plugins.\"tool@market\"]\nenabled = true\n[plugins.\"new@market\"]\nenabled = true\n[hooks.state.'{}']\ntrusted_hash = \"x\"\n[hooks.state.'{plugin_key}']\ntrusted_hash = \"x\"\n[hooks.state.'{}']\nenabled = false\n[[hooks.SessionStart]]\nhooks = [{{ type = \"command\", command = \"sh d\" }}]\n",
        key(0),
        key(1),
    );
    machine.write("home/.codex/config.toml", config);
    for (version, command) in [("1.9.0", "sh old"), ("1.10.0", "bash new")] {
        let file = format!("home/.codex/plugins/cache/market/tool/{version}/hooks/hooks.json");
        machine.write(&file, hooks_file(command));
    }
    machine.write(
        "home/.codex/plugins/cache/market/new/1.0.0/hooks/hooks.json",
        hooks_file("sh e"),
    );
    let sources = machine.sources("work");
    let states = |at: usize| {
        sources[at]
            .hooks
            .iter()
            .map(|h| h.state)
            .collect::<Vec<_>>()
    };
    assert_eq!(states(0), [State::On, State::Off, State::Untrusted]);
    assert_eq!(states(1), [State::Untrusted], "config.toml");
    let programs: Vec<_> = sources[2..]
        .iter()
        .map(|s| s.hooks[0].program.as_deref())
        .collect();
    assert!(
        programs.contains(&Some("bash")),
        "the newest version: {programs:?}"
    );
    let mut plugins = [states(2), states(3)].concat();
    plugins.sort_by_key(|state| *state == State::Untrusted);
    assert_eq!(
        plugins,
        [State::On, State::Untrusted],
        "one plugin is trusted"
    );
}

#[test]
fn switches_turn_all_hooks_off_except_the_administrators() {
    let machine = Machine::new();
    let managed = machine.write("etc/managed.json", hooks_file("sh managed"));
    machine.write("home/.claude/settings.json", hooks_file("sh a"));
    machine.write("work/.claude/settings.json", r#"{"disableAllHooks": true}"#);
    let sources = hook_sources(&machine.places("work"), &[(Tool::Claude, managed)]);
    let states: Vec<_> = sources
        .iter()
        .map(|s| (s.scope, s.hooks[0].state))
        .collect();
    assert_eq!(
        states,
        [(Scope::Managed, State::On), (Scope::User, State::Off),]
    );
}

/// The workspace's own program has an interpreter's name and is called by its path: PATH's interpreter is timed.
#[cfg(unix)]
#[test]
fn hook_footprint_times_interpreters_and_runs_no_hook() {
    use std::os::unix::fs::PermissionsExt as _;

    let machine = Machine::new();
    let marker = machine.path("ran");
    let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
    let bash = machine.write("work/bash", &script);
    let setup = machine.write("work/setup.sh", &script);
    for program in [&bash, &setup] {
        std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let commands = [
        format!("{} --key hunter2", bash.display()),
        "./setup.sh".to_owned(),
        setup.display().to_string(),
        "API_KEY=hunter2 sh -c 'echo hunter2'".to_owned(),
        "~/gone/hook".to_owned(),
    ];
    let handlers: Vec<Value> = commands
        .iter()
        .map(|command| json!({"type": "command", "command": command}))
        .collect();
    let config = json!({"hooks": {"SessionStart": [{"hooks": handlers}]}});
    machine.write("work/.claude/settings.json", config.to_string());
    machine.write("home/.claude/settings.json", "{ hunter2");

    let audit = hook(&machine.places("work"), &[]);
    let footprint = audit.hooks.as_ref().unwrap();
    let timed: Vec<&str> = footprint
        .interpreters
        .iter()
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(timed, ["bash", "sh"]);
    assert_eq!(footprint.missing, ["~/gone/hook"]);
    assert!(!marker.exists(), "a hook ran");
    let sent = serde_json::to_string(&audit.hooks).unwrap();
    assert!(
        !sent.contains("gone"),
        "a missing program's folder stays here: {sent}"
    );

    let (json, text) = printed(DoctorAudit::Hooks, &audit);
    assert_eq!(json["status"], "ok", "warnings do not fail the command");
    assert_eq!(json["health"], "warn");
    assert_eq!(json["hooks"]["sources"].as_array().unwrap().len(), 2);
    for says in [
        "Claude Code runs 5 hooks: 5 at the start",
        "runs hook, which is not there",
        "it is not valid JSON (line 1",
        "No hooks: Codex.",
        "    SessionStart: setup.sh (2 times)",
    ] {
        assert!(text.contains(says), "{says}: {text}");
    }
    assert!(
        !text.contains("hunter2") && !json.to_string().contains("hunter2"),
        "{text}"
    );
}

#[cfg(unix)]
#[test]
fn an_interpreter_inside_the_project_is_not_started() {
    let sh = machine::on_path("sh").unwrap();
    assert!(time_interpreter("sh", None).is_some());
    assert!(time_interpreter("sh", Some(Path::new("/nowhere"))).is_some());
    // Its folder on PATH, and the folder a link there leads to.
    for file in [sh.parent().unwrap().canonicalize(), sh.canonicalize()] {
        let project = file.unwrap();
        assert!(
            time_interpreter("sh", Some(&project)).is_none(),
            "{project:?}"
        );
    }

    let machine = Machine::new();
    let untrusted = |cwd: &str| machine.places(cwd).untrusted().map(Path::to_path_buf);
    assert_eq!(
        untrusted("work/sub"),
        Some(machine.path("work")),
        "the whole project"
    );
    assert_eq!(untrusted("home"), None);
    machine.write("home/.git/HEAD", "x");
    machine.write("home/a/b/c", "x");
    assert_eq!(untrusted("home/a/b"), Some(machine.path("home/a")));
    machine.write("work/module/.git", "gitdir: x");
    machine.write("work/module/a/b", "x");
    assert_eq!(
        untrusted("work/module/a"),
        Some(machine.path("work")),
        "a submodule belongs to the repository it is in"
    );
}

/// A shim outside the project looks for its own interpreter on PATH.
#[cfg(unix)]
#[test]
fn a_started_program_finds_nothing_of_the_project() {
    let machine = Machine::new();
    machine.write("work/bin/bash", "x");
    machine.write("shims/node", "x");
    std::os::unix::fs::symlink(machine.path("work/bin"), machine.path("link")).unwrap();
    let path = std::env::join_paths([
        machine.path("work/bin"),
        machine.path("link"),
        machine.path("shims"),
        PathBuf::from("work/bin"),
    ])
    .unwrap();
    let left = |untrusted: Option<&Path>| {
        let away = machine::Away {
            dir: Path::new("/"),
            untrusted,
        };
        std::env::split_paths(&away.path(&path).unwrap()).collect::<Vec<_>>()
    };
    assert_eq!(left(Some(&machine.path("work"))), [machine.path("shims")]);
    assert_eq!(left(None).len(), 3, "a relative folder never counts");
}

#[test]
fn a_project_switches_claude_plugins() {
    let machine = Machine::new();
    let plugin = |name: &str| {
        machine.write(&format!("{name}/hooks/hooks.json"), hooks_file("sh a"));
        json!([{"scope": "user", "installPath": machine.path(name)}])
    };
    let installed = json!({"plugins": {"off@m": plugin("off"), "on@m": plugin("on"), "unset@m": plugin("unset")}});
    machine.write(
        "home/.claude/plugins/installed_plugins.json",
        installed.to_string(),
    );
    let switch = |file: &str, off: bool, on: bool| {
        machine.write(
            file,
            json!({"enabledPlugins": {"off@m": off, "on@m": on}}).to_string(),
        );
    };
    let found = |cwd: &str| {
        let sources = machine.sources(cwd);
        sources.iter().map(|s| s.path.clone()).collect::<Vec<_>>()
    };
    assert_eq!(
        found("work").len(),
        3,
        "without a switch every plugin is on"
    );
    switch("home/.claude/settings.json", true, false);
    switch("work/.claude/settings.local.json", false, true);
    let path = |name: &str| shown(&machine.path(name).join("hooks/hooks.json"));
    assert_eq!(found("work"), [path("on")]);
    assert_eq!(found("home"), [path("off")]);
}

#[test]
fn the_command_line_takes_a_folder() {
    let parse = |args: &[&str]| crate::cli::args::parse(args.iter().copied());
    for (args, audit, cwd) in [
        (&["doctor", "prompt-audit"][..], DoctorAudit::Prompt, None),
        (
            &["doctor", "hook-footprint", "--json"],
            DoctorAudit::Hooks,
            None,
        ),
        (
            &["doctor", "prompt-audit", "--cwd", "/x y"],
            DoctorAudit::Prompt,
            Some("/x y"),
        ),
        (
            &["--json", "doctor", "hook-footprint", "--cwd=/x"],
            DoctorAudit::Hooks,
            Some("/x"),
        ),
    ] {
        let parsed = parse(args).unwrap();
        let cwd = cwd.map(PathBuf::from);
        assert_eq!(
            parsed.command,
            CliCommand::Doctor(DoctorCommand::Audit { audit, cwd })
        );
        assert_eq!(parsed.json, args.contains(&"--json"));
    }
    for args in [
        &["doctor", "prompt-audit", "--cwd"][..],
        &["doctor", "prompt-audit", "--cwd="],
        &["doctor", "prompt-audit", "--cwd", ""],
        &["doctor", "hook-footprint", "/x"],
        &["doctor", "hook-footprint", "--cwd", "/x", "y"],
        &["doctor", "audit"],
    ] {
        assert_eq!(
            parse(args).unwrap_err().code,
            "invalid_arguments",
            "{args:?}"
        );
    }
    let help = crate::cli::args::HELP_TEXT;
    assert!(help.contains("doctor prompt-audit [--cwd <path>]"));
    assert!(help.contains("doctor hook-footprint [--cwd <path>]"));
}

#[test]
fn doctor_hook_footprint_reports_malformed_and_non_executable_hooks_deterministically() {
    let machine = Machine::new();
    let non_exec = machine.write("work/scripts/guard.sh", "#!/bin/sh\nexit 0\n");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let config = json!({"hooks": {"PreTolUse": [{"matcher": "[broken", "hooks": [
        {"type": "command", "command": format!("{} --api-key hunter2", machine.path("work/missing-hook").display()), "timeout": 0},
        {"type": "command", "command": non_exec.display().to_string(), "timeout": 900}
    ]}]}});
    machine.write("work/.claude/settings.json", config.to_string());
    let audit = hook(&machine.places("work"), &[]);
    let (json, text) = printed(DoctorAudit::Hooks, &audit);
    assert_eq!(json["health"], "warn");
    let ids: Vec<&str> = json["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    for expected in [
        "hooks.claude.unknownEvent",
        "hooks.claude.invalidMatcher",
        "hooks.claude.missingBinary",
        "hooks.claude.invalidTimeout",
    ] {
        assert!(ids.contains(&expected), "{expected}: {ids:?}");
    }
    #[cfg(unix)]
    assert!(ids.contains(&"hooks.claude.nonExecutableBinary"), "{ids:?}");
    assert!(
        text.contains("PreToolUse")
            && !text.contains("hunter2")
            && !json.to_string().contains("hunter2")
    );
}

#[cfg(unix)]
#[test]
fn doctor_hook_footprint_rejects_fifo_config_without_blocking() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt as _;
    let machine = Machine::new();
    let claude_dir = machine.path("work/.claude");
    std::fs::create_dir_all(&claude_dir).unwrap();
    let c_fifo = CString::new(claude_dir.join("settings.json").as_os_str().as_bytes()).unwrap();
    // SAFETY: `c_fifo` is a valid NUL-terminated path for `mkfifo`.
    assert_eq!(unsafe { libc::mkfifo(c_fifo.as_ptr(), 0o600) }, 0);
    let places = machine.places("work");
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(hook(&places, &[]));
    });
    let audit = rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("FIFO must fail fast");
    assert!(
        audit
            .hooks
            .as_ref()
            .unwrap()
            .sources
            .iter()
            .any(|s| s.problem.is_some())
    );
}
