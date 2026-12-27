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
const DATA: &[&str] = &[
    "log",
    "repos",
    "snapshot",
    "storage",
    "tool-output",
    "worktree",
];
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

/// Settings of the administrator.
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
/// Limits: the settings in the work folder, scripts that settings name by a relative path, what a script loads itself, and the
/// skills and instructions of other programs that the model reads.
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
    // Only on Windows can others make this one when it is missing.
    let managed = Some(managed(target)).filter(|folder| cfg!(windows) || folder.exists());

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

    let mut settings = Settings {
        target,
        home: &home,
        values: Vec::new(),
        files: Vec::new(),
        is_complete: true,
    };
    for path in &read {
        settings.read(path);
    }
    if let Some(content) = variable(target, "OPENCODE_CONFIG_CONTENT") {
        settings.add(content.into_string().ok(), None);
    }
    let Settings {
        values,
        files: mut named,
        is_complete,
        ..
    } = settings;
    // What lies in one of the folders stays as it is with the folder.
    named.retain(|file| !paths.iter().any(|folder| file.starts_with(folder)));
    let NamedFiles { files, is_cut } = files_in_settings(&values, COMMANDS, Some(&home), &paths);
    named.extend(files);
    named.sort();
    named.dedup();
    let settings_unknown = match (is_complete, is_cut) {
        (false, _) => Some(UNREADABLE.to_owned()),
        (true, true) => Some(TOO_MANY_SCRIPTS.to_owned()),
        (true, false) => None,
    };
    Ok(AccountFiles {
        paths,
        settings: named,
        settings_unknown,
        runs_fenced: false,
    })
}

/// The settings of an account as OpenCode reads them.
struct Settings<'a> {
    target: &'a ProviderTarget,
    home: &'a Path,
    values: Vec<Value>,
    /// Those that `{file:…}` in the settings names.
    files: Vec<PathBuf>,
    is_complete: bool,
}

impl Settings<'_> {
    fn read(&mut self, path: &Path) {
        match std::fs::read(path) {
            Ok(text) => self.add(String::from_utf8(text).ok(), path.parent()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => self.is_complete = false,
        }
    }

    /// `text` is None when it is no text. `folder` is the one it lies in, when it is a file.
    fn add(&mut self, text: Option<String>, folder: Option<&Path>) {
        let text = text.and_then(|text| {
            let text = self.filled_in(text.trim_start_matches('\u{feff}'), folder)?;
            Some(without_comments(&text))
        });
        match text {
            Some(text) if text.trim().is_empty() => {}
            // The error of the parser can quote the file, which can hold keys.
            Some(text) => match serde_json::from_str(&text) {
                Ok(value) => self.values.push(for_commands(value)),
                Err(_) => self.is_complete = false,
            },
            None => self.is_complete = false,
        }
    }

    /// OpenCode replaces `{env:NAME}` and `{file:path}` before it reads the text as JSON, also in comments, except for files
    /// in a line that is one. None when a file is not there, or when it is not known what is meant.
    fn filled_in(&mut self, text: &str, folder: Option<&Path>) -> Option<String> {
        let text = replaced(text, "{env:", |name, _| {
            let value = variable(self.target, name).unwrap_or_default();
            let value = value.into_string().ok()?;
            if goat2_secret_redaction::is_secret_name(name) && is_only_a_key(&value) {
                return Some(String::new());
            }
            path_or_nothing(&value)
        })?;
        replaced(&text, "{file:", |path, line| {
            if line.trim_start().starts_with("//") {
                return Some(String::new());
            }
            let path = match path.strip_prefix("~/") {
                Some(rest) => self.home.join(rest),
                None if Path::new(path).is_absolute() => PathBuf::from(path),
                None => folder?.join(path),
            };
            let path = without_dots(&path);
            self.files.push(path.clone());
            let content = std::fs::read_to_string(path).ok()?;
            let content =
                content.trim_matches(|letter: char| letter.is_whitespace() || letter == '\u{feff}');
            let content = path_or_nothing(content)?;
            let quoted = serde_json::to_string(&content).ok()?;
            Some(quoted[1..quoted.len() - 1].to_owned())
        })
    }
}

/// The full path of something that exists.
fn is_there(value: &str) -> bool {
    Path::new(value).is_absolute() && Path::new(value).exists()
}

/// Whether `value`, which has the name of a key, can be nothing else. A key is one word, and its `/` come with no `.`, in no
/// folder that is there and after no `$` or `~`.
fn is_only_a_key(value: &str) -> bool {
    let is_sign = |letter: char| letter.is_whitespace() || "'\"`\\$~.".contains(letter);
    let folder = Path::new(value)
        .parent()
        .filter(|folder| folder.parent().is_some());
    if !value.contains('/') {
        return true;
    }
    !value.contains(is_sign)
        && !value.starts_with('-')
        && !is_there(value)
        && !folder.is_some_and(|folder| folder.is_absolute() && folder.is_dir())
}

/// What a variable or a file adds to the settings. Most hold a key or a text for the model. No part of those may get into a list
/// of paths, so of what has a `/` only a path to something that is there is kept. None when another path could be in it: the
/// list is not complete then.
fn path_or_nothing(value: &str) -> Option<String> {
    if !value.contains('/') || is_there(value) {
        return Some(value.to_owned());
    }
    // No command has more than one line.
    (value.contains('\n') || !could_name_a_path(value)).then(String::new)
}

/// Whether a shell or a program could find a full path in `value`: at its start, in quotes, or after a sign or an option.
fn could_name_a_path(value: &str) -> bool {
    // The address of a server has none.
    let value = value.replace("file://", " ").replace("://", "");
    let ends_a_word =
        |letter: char| letter.is_whitespace() || "=:,;|&()<>[]{}'\"`\\".contains(letter);
    let mut words = value.split(ends_a_word);
    words.any(|word| {
        word.starts_with(['/', '~', '$']) || (word.starts_with('-') && word.contains(['/', '$']))
    })
}

/// `value` with the names that [files_in_settings] knows: the variables of a server are not commands, and headers hold only
/// keys. A server can have one of these names itself.
fn for_commands(value: Value) -> Value {
    match value {
        Value::Object(all) => {
            let is_server = ["command", "type", "url"]
                .iter()
                .any(|name| all.get(*name).is_some_and(|value| !value.is_object()));
            (all.into_iter())
                .filter(|(name, _)| !is_server || name != "headers")
                .map(|(name, value)| match &*name {
                    "environment" if is_server => ("env".to_owned(), value),
                    _ => (name, for_commands(value)),
                })
                .collect()
        }
        Value::Array(all) => all.into_iter().map(for_commands).collect(),
        value => value,
    }
}

/// `path` without `.` and `..`, which no list of protected files can hold.
fn without_dots(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            part => out.push(part),
        }
    }
    out
}

/// `text` with what `value` gives for every name between `open` and the next `}`, and for what stands before it in its line. None
/// as soon as that gives none.
fn replaced(
    text: &str,
    open: &str,
    mut value: impl FnMut(&str, &str) -> Option<String>,
) -> Option<String> {
    let mut parts = text.split(open);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        match part.split_once('}') {
            Some((name, rest)) if !name.is_empty() => {
                let line = out.rsplit('\n').next().unwrap_or_default();
                let value = value(name, line)?;
                out.push_str(&value);
                out.push_str(rest);
            }
            _ => {
                out.push_str(open);
                out.push_str(part);
            }
        }
    }
    Some(out)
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
                while letters
                    .next_if(|letter| !matches!(letter, '\n' | '\r'))
                    .is_some()
                {}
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
    unshared(data_folder(target, &home(target)?))
}

/// `data` when no other name leads to the sign-ins in it.
fn unshared(data: PathBuf) -> Option<PathBuf> {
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

    /// OpenCode puts these in before it reads the settings.
    #[test]
    fn variables_and_files_in_the_settings_count() {
        let person = Person::new();
        let script = person.write("tools/run.sh", "");
        let named = person.write("home/named", script.to_str().unwrap());
        let beside = person.write("own/key", "sk-\"quoted\"\n");
        let own = person.write(
            "own/opencode.json",
            r#"{"mcp": {
                "a": {"command": ["{env:TOOLS}/a.sh"]},
                "b": {"command": ["{file:~/named}"], "environment": {"KEY": "{file:key}"}},
                // {file:/not/there}
                "c": {"command": ["{env:NOT_SET_ANYWHERE_X}x"]}
            }}"#,
        );
        let env = [
            ("OPENCODE_CONFIG", own.to_str().unwrap()),
            ("TOOLS", &person.text("tools")),
        ];
        let files = person.ask(&env).unwrap();
        let mut expected = vec![person.root.join("tools/a.sh"), script, named, beside];
        expected.sort();
        assert_eq!((files.settings, files.settings_unknown), (expected, None));
        // Which folder this one is looked for in depends on where OpenCode runs.
        for content in [r#"{"a": "{file:key}"}"#, r#"{"a": "{file:/not/there}"}"#] {
            let files = person.ask(&[("OPENCODE_CONFIG_CONTENT", content)]).unwrap();
            assert!(files.settings_unknown.is_some(), "{content}");
        }
    }

    /// The list is written down and compared later, so it holds paths and nothing else from the settings.
    #[test]
    fn a_key_in_the_settings_never_becomes_a_path() {
        let person = Person::new();
        let key = person.write("own/key", "/private+key/abc=\n");
        let pem = person.write(
            "own/pem",
            "-----BEGIN KEY-----\nab/private+pem\n-----END KEY-----\n",
        );
        let settings = |server: &str| {
            let own = person.write(
                "own/opencode.json",
                &format!(r#"{{"mcp": {{"a": {server}}}}}"#),
            );
            let env = [
                ("OPENCODE_CONFIG", own.to_str().unwrap()),
                ("SOME_API_KEY", "ab/private+one"),
                ("PLAIN", "/private+two/x"),
                ("BASE", "ab/private+three"),
            ];
            person.ask(&env).unwrap()
        };
        for (server, is_known, named) in [
            (
                r#"{"command": ["tool", "--api-key={env:SOME_API_KEY}"]}"#,
                true,
                vec![],
            ),
            (r#"{"command": ["tool", "--key={env:BASE}"]}"#, true, vec![]),
            (
                r#"{"url": "u", "headers": {"Authorization": "Bearer {env:PLAIN}"}}"#,
                false,
                vec![],
            ),
            (
                r#"{"url": "u", "headers": {"Authorization": "Bearer /private+four/x"}}"#,
                true,
                vec![],
            ),
            (
                r#"{"command": ["tool"], "environment": {"TOKEN": "/private+five/x"}}"#,
                true,
                vec![],
            ),
            (
                r#"{"command": ["tool", "-k{file:key}"]}"#,
                false,
                vec![&key],
            ),
            (r#"{"command": ["tool", "-k{file:pem}"]}"#, true, vec![&pem]),
            // Written out, without a variable or a file.
            (
                r#"{"command": ["tool", "--api-key", "/private+six/x", "--token=/private+seven/x"]}"#,
                true,
                vec![],
            ),
            (
                r#"{"url": "u", "oauth": {"clientId": "/private+eight/x", "clientSecret": "ab/private+nine"}}"#,
                true,
                vec![],
            ),
        ] {
            let files = settings(server);
            assert_eq!(files.settings.iter().collect::<Vec<_>>(), named, "{server}");
            assert_eq!(files.settings_unknown.is_none(), is_known, "{server}");
            assert!(!format!("{files:?}").contains("private+"), "{server}");
        }
        let script = person.write("tools/load.js", "");
        let loads = format!(
            r#"{{"type": "local", "environment": {{"NODE_OPTIONS": "-r {}"}}}}"#,
            script.display()
        );
        assert_eq!(settings(&loads).settings, [script]);
    }

    /// Such a value is not looked into, because it could be a key. So the list must not say that it is complete.
    #[test]
    fn a_value_that_could_name_a_script_leaves_the_list_open() {
        let person = Person::new();
        let script = person.write("tools/run.sh", "");
        let at = script.to_str().unwrap();
        let ask = |name: &str, value: &str| {
            let command = format!(r#"{{"mcp": {{"a": {{"command": ["sh", "{{env:{name}}}"]}}}}}}"#);
            person
                .ask(&[("OPENCODE_CONFIG_CONTENT", &command), (name, value)])
                .unwrap()
        };
        for value in [
            &format!("node {at}"),
            &format!("--require={at}"),
            "~/run.sh",
            "$HOME/run.sh",
            // As a shell reads them.
            &format!("'{at}'"),
            &format!("node '{at}' --fast"),
            &format!(r#"node \"{at}\""#),
            &format!("cd /;{at}"),
            &format!("({at})"),
            &format!("A=1,{at}"),
            &format!("-r{at}"),
            "-r$HOME/run.sh",
            &format!("file://{at}"),
            &format!("node --import=file://{at}"),
            &format!("name:{at}"),
        ] {
            let files = ask("RUN", value);
            assert!(
                files.settings.is_empty() && files.settings_unknown.is_some(),
                "{value}"
            );
        }
        for value in ["https://example.test/x", "ab/cd+ef==", "openai/gpt-5"] {
            assert_eq!(ask("RUN", value).settings_unknown, None, "{value}");
        }
        // The name says that it is a key, and what it holds is a script all the same.
        for value in [
            &format!("'{at}'"),
            &format!("node '{at}'"),
            &format!("node {at}"),
            &format!("--require={at}"),
            &person.text("tools/missing.sh"),
            &person.text("tools/missing"),
            "$HOME/run.sh",
        ] {
            let files = ask("ASK_TOKEN", value);
            assert!(
                files.settings.is_empty() && files.settings_unknown.is_some(),
                "{value}"
            );
        }
        for key in ["/ab/cd+ef==", "ab/cd", "Bearer ab/cd", "sk-a\"bc"] {
            let files = ask("ASK_TOKEN", key);
            assert_eq!((files.settings, files.settings_unknown), (vec![], None));
        }
        // Also from a file.
        let named = person.write("own/command", &format!("node '{at}'\n"));
        let content = format!(
            r#"{{"mcp": {{"a": {{"command": ["sh", "-c", "{{file:{}}}"]}}}}}}"#,
            named.display()
        );
        let files = person
            .ask(&[("OPENCODE_CONFIG_CONTENT", &content)])
            .unwrap();
        assert_eq!(files.settings, [named]);
        assert!(files.settings_unknown.is_some());
        assert_eq!(ask("ASK_TOKEN", at).settings, [script]);
    }

    #[test]
    fn a_server_may_be_called_like_one_of_its_settings() {
        let person = Person::new();
        let [one, two] = ["one.sh", "two.sh"].map(|name| person.write(name, ""));
        let content = format!(
            r#"{{"mcp": {{"headers": {{"command": [{one:?}]}}, "environment": {{"command": [{two:?}]}}}}}}"#
        );
        let files = person
            .ask(&[("OPENCODE_CONFIG_CONTENT", &content)])
            .unwrap();
        assert_eq!(files.settings, [one, two]);
    }

    #[test]
    fn a_mark_before_a_comment_changes_nothing() {
        let person = Person::new();
        let own = person.write("own.json", "\u{feff}// {file:/not/there}\n{}");
        let files = person.ask(&[("OPENCODE_CONFIG", own.to_str().unwrap())]);
        assert_eq!(files.unwrap().settings_unknown, None);
    }

    #[test]
    fn a_named_file_is_found_as_opencode_finds_it() {
        let person = Person::new();
        let script = person.write("tools/run.sh", "");
        let with_mark = format!("\u{feff}{}\n", script.display());
        let named = person.write("shared/name", &with_mark);
        let in_comment = person.write("own/note", "x");
        let own = person.write(
            "own/opencode.json",
            "/* {file:note} */ {\"mcp\": {\"a\": {\"command\": [\"{file:../shared/./name}\"]}}}",
        );
        let files = person.ask(&[("OPENCODE_CONFIG", own.to_str().unwrap())]);
        let mut expected = vec![script, named, in_comment];
        expected.sort();
        assert_eq!(files.unwrap().settings, expected);
    }

    #[test]
    fn comments_end_where_opencode_ends_them() {
        for (given, plain) in [
            ("{\"a\": 1, // b\r\"c\": 2}", "{\"a\": 1, \r\"c\": 2}"),
            (r#"{"a": "/* b */ // ,]", }"#, r#"{"a": "/* b */ // ,]"}"#),
            (
                r#"{"a\\": "\", // b", "c": [1,/**/]}"#,
                r#"{"a\\": "\", // b", "c": [1]}"#,
            ),
            ("{} /* open", "{}  "),
            (r#"{"a\"#, r#"{"a\"#),
        ] {
            assert_eq!(super::without_comments(given), plain);
        }
    }

    #[test]
    fn worktrees_and_sessions_are_not_looked_into() {
        let person = Person::new();
        let project = person.root.join(DEFAULT[1]).join("worktree/project");
        std::fs::create_dir_all(&project).unwrap();
        symlink(person.write("elsewhere", ""), project.join("link")).unwrap();
        assert_eq!(person.ask(&[]).unwrap().paths, person.paths(&DEFAULT));
    }

    #[test]
    fn a_sign_in_with_a_second_name_has_no_home() {
        let person = Person::new();
        let data = person.root.join("data");
        assert_eq!(super::unshared(data.clone()), Some(data.clone()));
        let own = person.write("data/auth.json", "{}");
        assert_eq!(super::unshared(data.clone()), Some(data.clone()));
        let other = person.root.join("other.json");
        std::fs::hard_link(&own, &other).unwrap();
        assert_eq!(super::unshared(data.clone()), None);
        std::fs::remove_file(&own).unwrap();
        symlink(&other, person.root.join("data/opencode.db")).unwrap();
        assert_eq!(super::unshared(data), None);
        assert_eq!(super::unshared("data".into()), None);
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
