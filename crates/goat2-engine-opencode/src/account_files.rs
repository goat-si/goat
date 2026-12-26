//! Which files OpenCode reads its settings from, and which folder holds an account's sign-in.
//!
//! Everything here only looks: no folder is made and nothing is started.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use goat2_engine_api::ProviderTarget;
use goat2_engine_api::vault_fence::{
    AccountFiles, NamedFiles, TOO_MANY_SCRIPTS, files_in_settings, leads_to,
};
use serde_json::Value;

/// Folders in OpenCode's data folder in which it keeps what it did, and names nothing that it runs.
const DATA: &[&str] = &["log", "repos", "snapshot", "storage", "tool-output"];
/// The files with settings in each of its folders for them.
const SETTINGS: &[&str] = &[
    "opencode.json",
    "opencode.jsonc",
    "config.json",
    "tui.json",
    "tui.jsonc",
];
/// What names commands in those files.
const COMMANDS: &[&str] = &["mcp", "lsp", "formatter", "plugin", "shell", "hook"];

const EXTERNAL: &str = "its OpenCode server is started by somebody else, so GOAT does not know which files that server reads";
const NO_HOME: &str = "there is no home folder to look for its settings in";
const NOT_FULL: &str = "one of its settings folders or files is not a full path";
const UNREADABLE: &str =
    "GOAT cannot read all of its OpenCode settings to see which scripts they run";

/// The value that OpenCode sees: that of the account, or else the one GOAT was started with. Empty is the same as none.
fn variable(target: &ProviderTarget, name: &str) -> Option<OsString> {
    use goat2_engine_api::process::env_name_matches;
    let own = target.launch.as_ref().and_then(|launch| {
        let mut set = launch.env.iter();
        set.find(|(key, _)| env_name_matches(key, name))
            .map(|(_, value)| OsString::from(value))
    });
    own.or_else(|| std::env::var_os(name))
        .filter(|value| !value.is_empty())
}

fn home(target: &ProviderTarget) -> Option<PathBuf> {
    let of = |name| variable(target, name);
    goat2_engine_api::home::select_home(
        cfg!(windows),
        of("HOME").as_deref(),
        of("USERPROFILE").as_deref(),
        of("HOMEDRIVE").as_deref(),
        of("HOMEPATH").as_deref(),
    )
}

/// OpenCode's own folder below the one that `name` gives, or below `otherwise` in the home folder.
fn folder(target: &ProviderTarget, home: &Path, name: &str, otherwise: &str) -> PathBuf {
    variable(target, name)
        .map_or_else(|| home.join(otherwise), PathBuf::from)
        .join("opencode")
}

fn data_folder(target: &ProviderTarget, home: &Path) -> PathBuf {
    folder(target, home, "XDG_DATA_HOME", ".local/share")
}

/// Settings of the administrator, who alone makes them when they are missing.
fn managed(target: &ProviderTarget) -> PathBuf {
    if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/opencode")
    } else if cfg!(windows) {
        let data = variable(target, "ProgramData").map(PathBuf::from);
        data.unwrap_or_else(|| "C:\\ProgramData".into())
            .join("opencode")
    } else {
        PathBuf::from("/etc/opencode")
    }
}

/// The folders are those that `opencode debug paths` of 1.19.6, 2.0.28 and 2.6.7 prints. Both generations also read
/// `~/.opencode`, and the cache folder holds the plugins and programs that they install.
///
/// Its sessions never run behind the fence, because the driver does not start OpenCode there.
///
/// Limits: the settings in the work folder, scripts that settings name by a relative path or with `{env:…}` and `{file:…}`, what
/// a script loads itself, and the skills and instructions of other programs that the model reads.
pub(crate) fn account_files(target: &ProviderTarget) -> Result<AccountFiles, String> {
    if crate::factory::external(target).is_some() {
        return Err(EXTERNAL.into());
    }
    let home = home(target).ok_or(NO_HOME)?;
    let config = folder(target, &home, "XDG_CONFIG_HOME", ".config");
    let data = data_folder(target, &home);
    let of_person = home.join(".opencode");
    let named = |name| variable(target, name).map(PathBuf::from);
    let (file, more) = (named("OPENCODE_CONFIG"), named("OPENCODE_CONFIG_DIR"));
    let tui = named("OPENCODE_TUI_CONFIG");
    let managed = Some(managed(target)).filter(|folder| folder.exists());

    let folders = [
        Some(&config),
        Some(&of_person),
        more.as_ref(),
        managed.as_ref(),
    ];
    let folders = folders.into_iter().flatten();
    let mut read: Vec<PathBuf> = folders
        .flat_map(|folder| SETTINGS.iter().map(|name| folder.join(name)))
        .collect();
    read.extend(file.iter().chain(&tui).cloned());

    let mut paths = vec![
        config,
        data.clone(),
        folder(target, &home, "XDG_CACHE_HOME", ".cache"),
        folder(target, &home, "XDG_STATE_HOME", ".local/state"),
        of_person,
    ];
    paths.extend([file, more, tui, managed].into_iter().flatten());
    if paths.iter().any(|path| !path.is_absolute()) {
        return Err(NOT_FULL.into());
    }
    let links = leads_to(&paths, DATA)?;
    paths.extend(links);

    let (settings, is_complete) = settings_in(&read, variable(target, "OPENCODE_CONFIG_CONTENT"));
    // What lies in one of the folders stays as it is with the folder.
    let NamedFiles { files, is_cut } = files_in_settings(&settings, COMMANDS, Some(&home), &paths);
    let settings_unknown = match (is_complete, is_cut) {
        (false, _) => Some(UNREADABLE.to_owned()),
        (true, true) => Some(TOO_MANY_SCRIPTS.to_owned()),
        (true, false) => None,
    };
    Ok(AccountFiles {
        paths,
        settings: files,
        settings_unknown,
        runs_fenced: false,
    })
}

/// The settings in those of `files` that are there and in `content`, and whether all of them could be read.
fn settings_in(files: &[PathBuf], content: Option<OsString>) -> (Vec<Value>, bool) {
    let texts = files.iter().filter_map(|path| match std::fs::read(path) {
        Ok(text) => Some(String::from_utf8(text).ok()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(None),
    });
    let content = content.map(|content| content.into_string().ok());
    let (mut settings, mut is_complete) = (Vec::new(), true);
    for text in texts.chain(content) {
        let text = text.map(|text| without_comments(text.trim_start_matches('\u{feff}')));
        match text {
            Some(text) if text.trim().is_empty() => {}
            // The error of the parser can quote the file, which can hold keys.
            Some(text) => match serde_json::from_str(&text) {
                Ok(value) => settings.push(value),
                Err(_) => is_complete = false,
            },
            None => is_complete = false,
        }
    }
    (settings, is_complete)
}

/// `text` as plain JSON: OpenCode also takes comments and a comma after the last entry.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut letters = text.chars().peekable();
    let mut in_text = false;
    while let Some(letter) = letters.next() {
        match (in_text, letter) {
            (true, '\\') => {
                out.push(letter);
                out.extend(letters.next());
            }
            (_, '"') => {
                in_text = !in_text;
                out.push(letter);
            }
            (false, '/') if letters.peek() == Some(&'/') => {
                while letters.next_if(|letter| *letter != '\n').is_some() {}
            }
            (false, '/') if letters.peek() == Some(&'*') => {
                letters.next();
                let mut last = ' ';
                for letter in letters.by_ref() {
                    if last == '*' && letter == '/' {
                        break;
                    }
                    last = letter;
                }
                out.push(' ');
            }
            (false, '}' | ']') => {
                let kept = out.trim_end();
                if let Some(kept) = kept.strip_suffix(',') {
                    out.truncate(kept.len());
                }
                out.push(letter);
            }
            _ => out.push(letter),
        }
    }
    out
}

/// OpenCode's data folder, with `auth.json` of 1.x and the database in which 2.x keeps its sign-ins. None as soon as something
/// besides that folder can decide the sign-in.
pub(crate) fn credential_home(target: &ProviderTarget) -> Option<PathBuf> {
    /// Another folder, or settings in which a provider's key can be.
    const ELSEWHERE: [&str; 10] = [
        "HOME",
        "USERPROFILE",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "OPENCODE_API_KEY",
        "OPENCODE_AUTH_CONTENT",
        "OPENCODE_CONFIG",
        "OPENCODE_CONFIG_CONTENT",
        "OPENCODE_CONFIG_DIR",
        "OPENCODE_DB",
    ];
    let has_key = target.launch.as_ref().is_some_and(|launch| {
        let mut names = launch.env.keys();
        names.any(|name| goat2_secret_redaction::is_secret_name(name))
    });
    let is_inherited = ["OPENCODE_AUTH_CONTENT", "OPENCODE_DB"]
        .iter()
        .any(|name| variable(target, name).is_some());
    if crate::factory::external(target).is_some()
        || target.launch_sets(&ELSEWHERE)
        || has_key
        || is_inherited
    {
        return None;
    }
    let data = data_folder(target, &home(target)?);
    let is_own = ["auth.json", "opencode.db"]
        .iter()
        .all(|name| goat2_engine_api::private_fs::is_unshared_file(&data.join(name)));
    (data.is_absolute() && is_own).then_some(data)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use goat2_engine_api::vault_fence::AccountFiles;
    use goat2_engine_api::{EngineFactory, LaunchSpec, ProviderTarget};

    use std::path::PathBuf;

    use crate::OpencodeFactory;

    /// Set to nothing for each account, so that what this test runs with does not count.
    const HIDDEN: &[&str] = &[
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
        "OPENCODE_CONFIG",
        "OPENCODE_CONFIG_DIR",
        "OPENCODE_TUI_CONFIG",
        "OPENCODE_CONFIG_CONTENT",
    ];

    struct Person {
        _dir: tempfile::TempDir,
        root: PathBuf,
    }

    impl Person {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let root = std::fs::canonicalize(dir.path()).unwrap();
            Self { _dir: dir, root }
        }

        fn write(&self, name: &str, text: &str) -> PathBuf {
            let path = self.root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        }

        fn text(&self, name: &str) -> String {
            self.root.join(name).to_str().unwrap().to_owned()
        }

        fn target(&self, env: &[(&str, &str)]) -> ProviderTarget {
            let hidden = HIDDEN
                .iter()
                .map(|name| ((*name).to_owned(), String::new()));
            let mut launch = LaunchSpec {
                env: hidden.collect(),
                ..LaunchSpec::default()
            };
            launch.env.insert("HOME".into(), self.text("home"));
            for (name, value) in env {
                launch.env.insert((*name).into(), (*value).into());
            }
            ProviderTarget {
                instance_id: goat2_contracts::ProviderInstanceId::new("opencode"),
                launch: Some(launch),
                home: None,
                shared_home: None,
                server_url: None,
                server_password: None,
            }
        }

        /// Without the folder of an administrator, which this machine may have.
        fn ask(&self, env: &[(&str, &str)]) -> Result<AccountFiles, String> {
            let mut files = OpencodeFactory::new().account_files(&self.target(env))?;
            assert!(!files.runs_fenced);
            files.paths.retain(|path| path.starts_with(&self.root));
            Ok(files)
        }

        fn paths(&self, names: &[&str]) -> Vec<PathBuf> {
            names.iter().map(|name| self.root.join(name)).collect()
        }
    }

    const DEFAULT: [&str; 5] = [
        "home/.config/opencode",
        "home/.local/share/opencode",
        "home/.cache/opencode",
        "home/.local/state/opencode",
        "home/.opencode",
    ];

    #[test]
    fn the_folders_of_a_home_are_listed_and_not_made() {
        let person = Person::new();
        let files = person.ask(&[]).unwrap();
        assert_eq!(files.paths, person.paths(&DEFAULT));
        assert_eq!((files.settings, files.settings_unknown), (vec![], None));
        assert_eq!(std::fs::read_dir(&person.root).unwrap().count(), 0);
    }

    #[test]
    fn variables_move_the_folders_and_add_more() {
        let person = Person::new();
        let at = |name: &str| person.text(name);
        let files = person
            .ask(&[
                ("XDG_CONFIG_HOME", &at("c")),
                ("XDG_DATA_HOME", &at("d")),
                ("XDG_CACHE_HOME", &at("k")),
                ("XDG_STATE_HOME", &at("s")),
                ("OPENCODE_CONFIG", &at("own.json")),
                ("OPENCODE_CONFIG_DIR", &at("dir")),
                ("OPENCODE_TUI_CONFIG", &at("tui.json")),
            ])
            .unwrap();
        let names = [
            "c/opencode",
            "d/opencode",
            "k/opencode",
            "s/opencode",
            "home/.opencode",
        ];
        let more = ["own.json", "dir", "tui.json"];
        assert_eq!(files.paths, person.paths(&[&names[..], &more].concat()));
    }

    #[test]
    fn a_place_that_is_not_known_is_a_reason_without_a_path() {
        let person = Person::new();
        let nowhere = person.ask(&[("HOME", "")]).unwrap_err();
        assert!(nowhere.contains("home folder"), "{nowhere}");
        for name in [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "OPENCODE_CONFIG",
            "OPENCODE_CONFIG_DIR",
        ] {
            let reason = person.ask(&[(name, "some/where")]).unwrap_err();
            assert!(
                reason.contains("full path") && !reason.contains("some/where"),
                "{reason}"
            );
        }
    }

    #[test]
    fn what_links_in_the_folders_lead_to_counts() {
        let person = Person::new();
        let dotfiles = person.write("dotfiles/opencode.json", "{}");
        let sessions = person.write("elsewhere/one", "");
        std::fs::create_dir_all(person.root.join(DEFAULT[0])).unwrap();
        std::fs::create_dir_all(person.root.join(DEFAULT[1]).join("storage")).unwrap();
        symlink(
            &dotfiles,
            person.root.join(DEFAULT[0]).join("opencode.json"),
        )
        .unwrap();
        symlink(&sessions, person.root.join(DEFAULT[1]).join("storage/one")).unwrap();
        let mut expected = person.paths(&DEFAULT);
        expected.push(dotfiles);
        assert_eq!(person.ask(&[]).unwrap().paths, expected);
    }

    #[test]
    fn scripts_that_the_settings_run_count_also_with_comments() {
        let person = Person::new();
        let [server, format, plugin, inline] =
            ["mcp.js", "fmt.sh", "plug in.ts", "inline.sh"].map(|name| person.write(name, ""));
        let own = person.write(
            "own.jsonc",
            &format!(
                r#"{{
                    // "mcp": {{"x": {{"command": ["/commented/out.sh"]}}}},
                    "$schema": "https://opencode.ai/config.json", /* a // b */
                    "mcp": {{"tools": {{"type": "local", "command": ["node", {server:?}],}},}},
                    "plugin": ["file://{}", "some-package"],
                }}"#,
                plugin.display()
            ),
        );
        let global = format!(r#"{{"formatter": {{"own": {{"command": [{format:?}]}}}}}}"#);
        person.write("home/.config/opencode/opencode.json", &global);
        let content = format!(r#"{{"lsp": {{"own": {{"command": [{inline:?}]}}}}}}"#);
        let env = [
            ("OPENCODE_CONFIG", own.to_str().unwrap()),
            ("OPENCODE_CONFIG_CONTENT", &content),
        ];
        let files = person.ask(&env).unwrap();
        let mut expected = vec![server, format, plugin, inline];
        expected.sort();
        assert_eq!(files.settings, expected);
        assert_eq!(files.settings_unknown, None);
    }

    #[test]
    fn settings_that_cannot_be_read_are_not_complete() {
        let person = Person::new();
        person.write(
            "home/.config/opencode/opencode.jsonc",
            r#"{"key": "sk-private" oops"#,
        );
        let files = person.ask(&[]).unwrap();
        assert_eq!(files.paths, person.paths(&DEFAULT));
        let reason = files.settings_unknown.unwrap();
        assert!(!reason.contains("sk-private") && !reason.contains(person.root.to_str().unwrap()));
        let person = Person::new();
        let inline = person.ask(&[("OPENCODE_CONFIG_CONTENT", "{oops")]).unwrap();
        assert!(inline.settings_unknown.is_some());
    }

    #[test]
    fn only_a_folder_that_alone_holds_the_sign_in_is_its_home() {
        // This process may have one of them, and then no folder decides.
        let is_plain = ["OPENCODE_AUTH_CONTENT", "OPENCODE_DB"]
            .iter()
            .all(|name| std::env::var_os(name).is_none_or(|value| value.is_empty()));
        let factory = OpencodeFactory::new();
        let person = Person::new();
        let mut plain = person.target(&[]);
        plain.launch = None;
        let share = std::env::var_os("XDG_DATA_HOME").filter(|share| !share.is_empty());
        let home = goat2_engine_api::home::home_dir();
        let own = (share.map(PathBuf::from))
            .or_else(|| home.map(|home| home.join(".local/share")))
            .map(|share| share.join("opencode"));
        let is_unshared = |own: &PathBuf| {
            ["auth.json", "opencode.db"]
                .iter()
                .all(|name| goat2_engine_api::private_fs::is_unshared_file(&own.join(name)))
        };
        let expected = own.filter(|own| is_plain && is_unshared(own));
        assert_eq!(factory.credential_home(&plain), expected);
        for name in [
            "HOME",
            "XDG_DATA_HOME",
            "OPENCODE_CONFIG",
            "ANTHROPIC_API_KEY",
        ] {
            let mut elsewhere = plain.clone();
            let env = [(name.to_owned(), person.text("x"))];
            elsewhere.launch = Some(LaunchSpec {
                env: env.into(),
                ..LaunchSpec::default()
            });
            assert_eq!(factory.credential_home(&elsewhere), None, "{name}");
        }
        let mut external = plain;
        external.server_url = Some("http://127.0.0.1:4096".into());
        assert_eq!(factory.credential_home(&external), None);
    }
}
