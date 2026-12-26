use std::os::unix::fs::symlink;

use goat2_engine_api::{EngineFactory, LaunchSpec};

use super::*;
use crate::engine::{ClaudeEngineFactory, ClaudeEngineOptions};

struct Person {
    _dir: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
}

fn person() -> Person {
    let dir = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    Person {
        _dir: dir,
        root,
        home,
    }
}

/// As the host makes them: the default home is GOAT's own.
fn options(person: &Person) -> LaunchOptions {
    let own = person.root.join("data/claude-home");
    LaunchOptions {
        env: vec![
            ("HOME".into(), person.home.to_str().unwrap().into()),
            ("CLAUDE_CONFIG_DIR".into(), own.to_str().unwrap().into()),
        ],
        ..ClaudeEngineOptions::default().launch
    }
}

fn target(shared_home: Option<&Path>, args: &[&str]) -> ProviderTarget {
    ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("claudeAgent"),
        launch: Some(LaunchSpec {
            binary: None,
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: Default::default(),
        }),
        home: None,
        shared_home: shared_home.map(Path::to_path_buf),
        server_url: None,
        server_password: None,
    }
}

/// Without the folder of an administrator, which this machine may have.
fn ask(person: &Person, target: &ProviderTarget) -> Result<Vec<PathBuf>, String> {
    let files = account_files(&options(person), target)?;
    assert!(!files.runs_fenced);
    let mut paths = files.paths;
    paths.retain(|path| path.starts_with(&person.root));
    Ok(paths)
}

#[test]
fn the_home_of_the_person_counts_only_for_an_account_that_uses_it() {
    let person = person();
    let own = person.root.join("data/claude-home");
    assert_eq!(ask(&person, &target(None, &[])).unwrap(), [own]);
    let theirs = person.home.join(".claude");
    let uses_it = target(Some(&theirs), &[]);
    let paths = ask(&person, &uses_it).unwrap();
    assert_eq!(paths, std::slice::from_ref(&theirs));
    // Without any home from GOAT, Claude keeps a file beside its folder.
    let mut cleared = target(None, &[]);
    let launch = cleared.launch.as_mut().unwrap();
    launch.env.insert("CLAUDE_CONFIG_DIR".into(), String::new());
    let state = person.home.join(".claude.json");
    assert_eq!(ask(&person, &cleared).unwrap(), [theirs, state]);
}

#[test]
fn settings_behind_a_link_count() {
    let person = person();
    let (home, settings) = (
        person.home.join(".claude"),
        person.root.join("dotfiles.json"),
    );
    std::fs::write(&settings, "{}").unwrap();
    symlink(&settings, home.join("settings.json")).unwrap();
    let paths = ask(&person, &target(Some(&home), &[])).unwrap();
    assert_eq!(paths, [home, settings]);
}

#[test]
fn settings_that_launch_arguments_name_count_and_need_a_full_path() {
    let person = person();
    let own = person.root.join("data/claude-home");
    let at = |name: &str| person.root.join(name);
    let (servers, more, plugin) = (at("a.json"), at("b.json"), at("plugin"));
    let equal = format!("--plugin-dir={}", plugin.display());
    let args = [
        "--settings",
        "~/work.json",
        "--mcp-config",
        servers.to_str().unwrap(),
        more.to_str().unwrap(),
        &equal,
        "--settings={\"env\":{}}",
        "--model",
        "some/model",
    ];
    let expected = [
        own,
        person.home.join("work.json"),
        servers.clone(),
        more.clone(),
        plugin.clone(),
    ];
    assert_eq!(ask(&person, &target(None, &args)).unwrap(), expected);
    for args in [
        &["--settings", "work.json"][..],
        &["--settings=./work.json"],
        &["--mcp-config", "{}", "servers.json"],
        &["--plugin-dir", "~/plugin"],
    ] {
        let refused = ask(&person, &target(None, args)).unwrap_err();
        assert!(refused.contains("launchArgs"), "{refused}");
    }
}

#[test]
fn scripts_that_hooks_and_servers_run_count() {
    let person = person();
    let home = person.home.join(".claude");
    let script = |name: &str| {
        let path = person.home.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        path
    };
    let (hook, server, own, notes) = (
        script("bin/hook.sh"),
        script("tools/server.js"),
        script(".claude/hooks/own.sh"),
        script("notes.txt"),
    );
    let settings = serde_json::json!({
        "permissions": {"allow": [format!("Read({})", notes.display())]},
        "hooks": {"Stop": [{"hooks": [
            {"type": "command", "command": "~/bin/hook.sh --quiet"},
            {"type": "command", "command": own},
        ]}]},
    });
    std::fs::write(home.join("settings.json"), settings.to_string()).unwrap();
    let state = serde_json::json!({"mcpServers": {"a": {"command": "node", "args": [server]}}});
    std::fs::write(home.join(".claude.json"), state.to_string()).unwrap();
    let files = account_files(&options(&person), &target(Some(&home), &[])).unwrap();
    assert_eq!(files.paths, std::slice::from_ref(&home));
    assert_eq!(files.settings, [hook, server]);
    // Without the last ones nobody can say that the session runs nothing of an agent.
    let many: Vec<_> = (0..60).map(|at| format!("~/many/{at}")).collect();
    let state = serde_json::json!({"mcpServers": {"a": {"command": "node", "args": many}}});
    std::fs::write(home.join(".claude.json"), state.to_string()).unwrap();
    let files = account_files(&options(&person), &target(Some(&home), &[])).unwrap();
    assert!(files.settings_unknown.is_some());
    std::fs::write(home.join("settings.json"), "{ damaged").unwrap();
    assert!(ask(&person, &target(Some(&home), &[])).is_ok());
}

#[test]
fn the_factory_answers_with_the_same() {
    let person = person();
    let factory = ClaudeEngineFactory::new(ClaudeEngineOptions {
        launch: options(&person),
        ..ClaudeEngineOptions::default()
    });
    let files = factory.account_files(&target(None, &[])).unwrap();
    assert_eq!(files.paths[0], person.root.join("data/claude-home"));
}
