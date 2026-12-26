use std::collections::BTreeMap;
use std::ffi::OsString;
use std::os::unix::fs::symlink;

use goat2_engine_api::{EngineFactory, LaunchSpec};

use super::*;
use crate::engine::CodexEngineFactory;

/// A home folder of a person in a scratch folder, with a shared Codex home in it.
struct Person {
    _dir: tempfile::TempDir,
    root: PathBuf,
    shared: PathBuf,
}

impl Person {
    fn new(settings: &str) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let shared = root.join("home/.codex");
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(shared.join("config.toml"), settings).unwrap();
        Self {
            _dir: dir,
            root,
            shared,
        }
    }

    /// Never the home of whoever runs the test.
    fn options(&self) -> CodexEngineOptions {
        let home = self.root.join("home").into_os_string();
        CodexEngineOptions {
            env_set: vec![
                ("HOME".into(), home),
                ("CODEX_HOME".into(), OsString::from(&self.shared)),
            ],
            ..CodexEngineOptions::default()
        }
    }

    fn ask(&self, target: &ProviderTarget) -> Result<AccountFiles, String> {
        account_files(&self.options(), target, &self.root.join("etc"))
    }
}

fn target(private: Option<&Path>, args: &[&str]) -> ProviderTarget {
    ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("codex-work"),
        launch: Some(LaunchSpec {
            binary: None,
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            env: BTreeMap::new(),
        }),
        home: private.map(Path::to_path_buf),
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

const KEYRING: &str = "cli_auth_credentials_store = \"keyring\"\n";

#[test]
fn a_second_account_reads_its_own_home_the_shared_one_and_what_links_there_lead_to() {
    let person = Person::new("");
    let dotfiles = person.root.join("dotfiles");
    std::fs::create_dir(&dotfiles).unwrap();
    let (settings, hooks) = (dotfiles.join("codex.toml"), dotfiles.join("hooks.json"));
    std::fs::write(&settings, KEYRING).unwrap();
    std::fs::write(&hooks, "{}").unwrap();
    std::fs::remove_file(person.shared.join("config.toml")).unwrap();
    symlink(&settings, person.shared.join("config.toml")).unwrap();
    symlink(&hooks, person.shared.join("hooks.json")).unwrap();
    // As GOAT lays it out for a second account.
    let private = person.root.join("data/provider-homes/codex-work");
    let layout = crate::home_layout::resolve(Some(&person.shared), Some(&private), Path::new("/"));
    layout.materialize().unwrap();
    assert!(private.join("hooks.json").is_symlink());
    let system = person.root.join("etc");
    std::fs::create_dir(&system).unwrap();

    let files = person.ask(&target(Some(&private), &[])).unwrap();
    assert!(!files.runs_fenced);
    let expected = [private, person.shared.clone(), system, settings, hooks];
    assert_eq!(files.paths, expected);
}

#[test]
fn the_default_account_reads_the_home_its_process_gets() {
    let person = Person::new("");
    let files = person.ask(&target(None, &[])).unwrap();
    assert_eq!(files.paths, std::slice::from_ref(&person.shared));
    // An account can set HOME. CODEX_HOME would win over it.
    let options = CodexEngineOptions {
        env_set: Vec::new(),
        ..CodexEngineOptions::default()
    };
    let mut other = target(None, &[]);
    let home = person.root.join("other");
    let variables = [
        ("HOME".to_owned(), home.to_str().unwrap().to_owned()),
        ("CODEX_HOME".to_owned(), String::new()),
    ];
    other.launch.as_mut().unwrap().env.extend(variables);
    let files = account_files(&options, &other, &person.root.join("etc")).unwrap();
    assert_eq!(files.paths, [home.join(".codex")]);
    let relative = Some(PathBuf::from("codex"));
    let refused = person.ask(&ProviderTarget {
        shared_home: relative,
        ..target(None, &[])
    });
    // The driver makes it absolute with this process's folder, as it does for a start.
    assert!(refused.unwrap().paths[0].is_absolute());
}

#[test]
fn the_place_of_the_sign_in_decides_whether_it_can_run_fenced() {
    let auto = "cli_auth_credentials_store = 'auto'";
    let with_argument = ["-c", "cli_auth_credentials_store=\"keyring\""];
    for (settings, args, is_signed_in, fenced) in [
        ("model = 'x'", &[][..], false, true),
        (KEYRING, &[], true, false),
        (auto, &[], true, true),
        (auto, &[], false, false),
        ("", &with_argument, true, false),
        (
            "",
            &["--config=cli_auth_credentials_store=keyring"],
            true,
            false,
        ),
        (KEYRING, &["-ccli_auth_credentials_store=file"], true, true),
        (
            KEYRING,
            &["-c", "model='x'", "--enable", "hooks"],
            true,
            false,
        ),
        (
            "[profiles.x]\ncli_auth_credentials_store = 'keyring'",
            &[],
            true,
            true,
        ),
    ] {
        let person = Person::new(settings);
        if is_signed_in {
            std::fs::write(person.shared.join("auth.json"), "{}").unwrap();
        }
        let files = person.ask(&target(None, args)).unwrap();
        assert_eq!(files.runs_fenced, fenced, "{settings:?} {args:?}");
    }
    let person = Person::new("");
    let system = person.root.join("etc");
    std::fs::create_dir(&system).unwrap();
    std::fs::write(system.join("managed_config.toml"), KEYRING).unwrap();
    let file = target(None, &["-c", "cli_auth_credentials_store=file"]);
    assert!(!person.ask(&file).unwrap().runs_fenced);
}

#[test]
fn settings_that_cannot_be_read_are_a_reason_without_their_content() {
    for settings in [
        "key = \"sk-canary\" \"",
        "cli_auth_credentials_store = 'sk-canary'",
    ] {
        let refused = Person::new(settings).ask(&target(None, &[])).unwrap_err();
        assert!(!refused.contains("canary"), "{refused}");
        assert!(refused.contains("Codex settings"), "{refused}");
    }
}

#[test]
fn scripts_that_the_settings_run_count_for_both_kinds_of_accounts() {
    let person = Person::new("");
    let script = |name: &str| {
        let path = person.root.join("home").join(name);
        std::fs::write(&path, "").unwrap();
        path
    };
    let (notify, server, hook, chosen) = (
        script("notify.py"),
        script("server.js"),
        script("hook.sh"),
        script("own.sh"),
    );
    // Its sessions behind the fence write to this home.
    let in_home = person.shared.join("in-home.sh");
    let settings = "notify = [\"python3\", \"~/notify.py\"]\n[mcp_servers.a]\ncommand = \"node\"\n\
         args = [\"$HOME/server.js\"]\n[projects.\"/work\"]\ntrust_level = \"trusted\"\n";
    let hooks = serde_json::json!({"hooks": {"Stop": [{"command": hook}, {"command": in_home}]}});
    std::fs::write(person.shared.join("hooks.json"), hooks.to_string()).unwrap();
    let argument = format!("notify=[\"{}\"]", chosen.display());
    let args = ["-c", argument.as_str()];
    for (store, runs_fenced) in [("", true), (KEYRING, false)] {
        std::fs::write(
            person.shared.join("config.toml"),
            format!("{store}{settings}"),
        )
        .unwrap();
        let files = person.ask(&target(None, &args)).unwrap();
        assert_eq!(files.runs_fenced, runs_fenced);
        for script in [&notify, &server, &hook, &chosen] {
            assert!(files.settings.contains(script), "{script:?} {runs_fenced}");
        }
        assert_eq!(files.settings.contains(&in_home), runs_fenced);
    }
}

#[test]
fn the_factory_answers_with_the_same() {
    let person = Person::new("");
    let factory = CodexEngineFactory::new(person.options());
    let files = factory.account_files(&target(None, &[])).unwrap();
    assert_eq!(files.paths, std::slice::from_ref(&person.shared));
}
