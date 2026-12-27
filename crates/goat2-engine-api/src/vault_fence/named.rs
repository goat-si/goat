//! The files that a person's own commands name: scripts of hooks and servers in a provider's settings, and what the startup files of
//! a shell load.
//!
//! The settings themselves stay as they are behind the fence. What they name lies elsewhere, for example in `~/bin`, and a program
//! without the fence runs it. So agents may only read it, and they may not make one that is missing. This reads commands as a
//! shell splits them and knows no more of the language. What a script loads by itself, by a name that it works out or as a whole
//! folder is not found.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Component, Path, PathBuf};

use goat2_secret_redaction::is_secret_name;
use serde_json::Value;

/// Most files that one set of settings can add to a policy, which has a limit of its own.
const MOST_FILES: usize = 48;
/// For a person, when an account's settings name more, or when [NamedFiles::is_cut] for another reason.
pub const TOO_MANY_SCRIPTS: &str = "its settings name more scripts than GOAT can keep from being changed by agents, or something that can be a script as well as a key";
/// Larger ones are data or a program.
const MOST_BYTES: u64 = 512 * 1024;
/// How deep files of a shell that load each other are followed.
const MOST_DEPTH: usize = 4;
/// How deep commands in quotes are followed, as in `sh -c "…"`.
const MOST_QUOTES: usize = 3;
/// Files with these endings are what a command writes, unless they can be executed.
const DATA: &[&str] = &[
    "csv", "db", "jsonl", "lock", "log", "pid", "sock", "sqlite", "sqlite3",
];
/// With these a name that is not there yet still counts as a script in the folder of a command.
const SCRIPTS: &[&str] = &[
    "bash", "cjs", "fish", "jar", "js", "mjs", "php", "pl", "ps1", "py", "rb", "sh", "ts", "zsh",
];
/// Variables that make a program load a file.
const LOADING: &[&str] = &[
    "BASH_ENV",
    "DYLD_INSERT_LIBRARIES",
    "ENV",
    "JAVA_TOOL_OPTIONS",
    "LD_PRELOAD",
    "NODE_OPTIONS",
    "PERL5OPT",
    "PYTHONSTARTUP",
    "RUBYOPT",
];
/// Where settings keep variables. All others hold values, and often the place of data.
const VARIABLES: &[&str] = &["env", "set"];
/// What comes between the name of a header and its key.
const SCHEMES: &[&str] = &["basic", "bearer", "digest", "token"];
/// Names that shells read in a folder of a framework, beside the one file that the startup file loads.
const FRAMEWORKS: &[(&str, &[&str])] = &[
    (
        "oh-my-zsh.sh",
        &["lib", "plugins", "themes", "custom", "tools"],
    ),
    (
        "oh-my-bash.sh",
        &[
            "lib",
            "plugins",
            "themes",
            "custom",
            "tools",
            "aliases",
            "completions",
        ],
    ),
    (
        "bash_it.sh",
        &[
            "lib",
            "plugins",
            "themes",
            "custom",
            "aliases",
            "completion",
            "enabled",
            "vendor",
        ],
    ),
];

type Variables = BTreeMap<String, String>;

fn variables(home: &Path) -> Variables {
    let home = home.to_string_lossy().into_owned();
    BTreeMap::from([("HOME".to_owned(), home)])
}

fn ends_a_word(letter: char) -> bool {
    letter.is_whitespace() || ";|&()<>`".contains(letter)
}

/// The words of a command, without quotes. Everything that ends a command or a word does so here too. Where output goes is
/// left out.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut is_output = false;
    let mut letters = text.chars();
    let mut end = |word: &mut String, is_output: &mut bool| {
        let word = std::mem::take(word);
        if !word.is_empty() && !std::mem::take(is_output) {
            out.push(word);
        }
    };
    while let Some(letter) = letters.next() {
        match (quote, letter) {
            (Some(open), _) if letter == open => quote = None,
            (None, '\'' | '"') => quote = Some(letter),
            (None | Some('"'), '\\') => word.extend(letters.next()),
            (None, _) if ends_a_word(letter) => {
                end(&mut word, &mut is_output);
                // Between the sign and the name can only be spaces and the `&` or `|` of the sign.
                is_output = match letter {
                    '>' => true,
                    ' ' | '\t' | '&' | '|' => is_output,
                    _ => false,
                };
            }
            _ => word.push(letter),
        }
    }
    end(&mut word, &mut is_output);
    out
}

/// `word` with its variables, or None when one of them is not known.
fn expand(word: &str, variables: &Variables) -> Option<String> {
    let text = match word.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("$HOME{rest}"),
        _ => word.to_owned(),
    };
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let (name, left) = if let Some(inner) = after.strip_prefix('{') {
            let (name, left) = inner.split_once('}')?;
            if let Some((name, otherwise)) = name.split_once(":-") {
                match variables.get(name) {
                    Some(value) => out.push_str(value),
                    None => out.push_str(&expand(otherwise, variables)?),
                }
                rest = left;
                continue;
            }
            (name, left)
        } else {
            let is_name = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
            let end = after.find(|letter| !is_name(letter)).unwrap_or(after.len());
            after.split_at(end)
        };
        out.push_str(variables.get(name)?);
        rest = left;
    }
    out.push_str(rest);
    Some(out)
}

/// What a full path stands for.
enum At {
    File,
    Folder,
    /// Whoever makes it decides what runs.
    Nothing,
    Other,
}

fn look_at(path: &Path) -> At {
    match path.metadata() {
        Ok(meta) if meta.is_file() => At::File,
        Ok(meta) if meta.is_dir() => At::Folder,
        Err(error) if error.kind() == io::ErrorKind::NotFound => At::Nothing,
        _ => At::Other,
    }
}

fn has_ending(path: &Path, endings: &[&str]) -> bool {
    path.extension()
        .and_then(|ending| ending.to_str())
        .is_some_and(|ending| endings.contains(&ending.to_ascii_lowercase().as_str()))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// A name that nobody uses. Kept free in a folder, it keeps the folder and those above it where they are.
const KEEPS_ITS_FOLDER: &str = ".goat2-keeps-this-folder";

/// `path` without `..`, which a policy cannot name, and what keeps the folders before each `..` in place: a link there would lead
/// elsewhere. When such a folder is missing, that is the answer, because nothing can be reached before somebody makes it.
fn without_climbs(path: &Path) -> (PathBuf, Vec<PathBuf>) {
    let (mut out, mut kept) = (PathBuf::new(), Vec::new());
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => match out.canonicalize() {
                Ok(real) => {
                    kept.push(out.join(KEEPS_ITS_FOLDER));
                    out = real.parent().unwrap_or(&real).to_path_buf();
                }
                Err(_) => break,
            },
            part => out.push(part),
        }
    }
    (out, kept)
}

/// What settings name.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct NamedFiles {
    /// Also names at which nothing is yet.
    pub files: Vec<PathBuf>,
    /// Some are left out: there are more than a policy can hold, or something can be a script as well as a key.
    pub is_cut: bool,
}

/// How sure it is that a full path is one. A key can have a `/` too.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Where only paths and values without a `/` at the start are expected.
    Usual,
    /// After the name of a key.
    OfKey,
    /// The end of an option. Nobody knows where the name of the option ends, so it can be the rest of a key.
    EndOfOption,
}

/// Whether `path`, at which nothing is, has the ending of a script or lies in a folder that is there. No key does.
fn is_script_to_be(path: &Path) -> bool {
    has_ending(path, SCRIPTS) || is_in_a_folder(path)
}

fn is_in_a_folder(path: &Path) -> bool {
    let mut above = path.ancestors().skip(1);
    above.any(|folder| folder.parent().is_some() && folder.is_dir())
}

fn is_file_or_script(path: &Path) -> bool {
    path.is_absolute() && (path.exists() || is_script_to_be(path))
}

/// Whether `text` has what the names of files seldom have and keys in base64 often do.
fn looks_like_key(text: &str) -> bool {
    text.contains('+') || text.ends_with('=')
}

/// The path that an option brings with it without a `=` between them, as in `-r/x.js` or `-javaagent:/x.jar`.
fn end_of_option(text: &str) -> Option<(&str, Place)> {
    let (name, _) = text.strip_prefix('-')?.split_once(['/', '$'])?;
    let path = &text[name.len() + 1..];
    let is_whole_name = name.ends_with(':') || name.chars().count() == 1;
    let place = if is_secret_name(name) {
        Place::OfKey
    } else if is_whole_name && !looks_like_key(path) {
        Place::Usual
    } else {
        Place::EndOfOption
    };
    // The end of a value is no path.
    (!name.contains('=') || name.ends_with(':')).then_some((path, place))
}

/// Whether the word after `text` is a key: `text` is an option or the start of a header with the name of one.
fn announces_key(text: &str) -> bool {
    let is_name = (text.starts_with('-') && !text.contains('=')) || text.ends_with(':');
    is_name && is_secret_name(text.trim_start_matches('-').trim_end_matches(':'))
}

/// One command with everything that belongs to it.
///
/// What is found is written down and compared later, so no key may be in it. What can be a key as well as a script that is not
/// there yet is left out, and [NamedFiles::is_cut] says so. Limit: a key that nothing names, as a whole argument that starts
/// with a `/`, is taken for a path.
struct Command<'a> {
    variables: Variables,
    /// The next word is a key.
    before_key: bool,
    files: &'a mut BTreeSet<PathBuf>,
    is_unclear: &'a mut bool,
    folders: Vec<PathBuf>,
    relative: Vec<String>,
}

/// Whether a shell reads `text` as it is.
fn is_plain(text: &str) -> bool {
    !text.contains(|letter| ends_a_word(letter) || matches!(letter, '\'' | '"' | '\\'))
}

impl Command<'_> {
    fn add(&mut self, path: PathBuf, kept: Vec<PathBuf>) {
        if !has_ending(&path, DATA) || is_executable(&path) {
            self.files.insert(path);
            self.files.extend(kept);
        }
    }

    /// `is_word`: no shell splits `text` any more, such as an argument in a list. It can still hold a command for another shell.
    ///
    /// `is_key`: it stands after the name of a key.
    fn read(&mut self, text: &str, is_word: bool, is_key: bool, depth: usize) {
        let is_plain = is_plain(text);
        let is_scheme = is_key && SCHEMES.contains(&text.to_ascii_lowercase().as_str());
        self.before_key = (is_word || is_plain) && (is_scheme || announces_key(text));
        if let Some((name, value)) = text.split_once('=').filter(|_| is_word || is_plain) {
            set_variable(name, value, &mut self.variables);
        }
        if is_word || is_plain {
            let place = if is_key { Place::OfKey } else { Place::Usual };
            // An option or a variable can bring its value with it.
            let value = text.split_once('=').map(|(name, value)| {
                let is_key = is_key || is_secret_name(name.trim_matches('-'));
                (value, if is_key { Place::OfKey } else { Place::Usual })
            });
            let all = [Some((text, place)), value, end_of_option(text)];
            for (named, place) in all.into_iter().flatten() {
                if self.is_done(named, is_plain, place) {
                    return;
                }
            }
        }
        if is_plain {
            if !text.starts_with('-') && !text.is_empty() {
                self.relative.push(text.to_owned());
            }
        } else if depth < MOST_QUOTES {
            if is_word {
                // It can be a name with a space.
                self.relative.push(text.to_owned());
            }
            for word in words(text) {
                let is_key = is_key || self.before_key;
                self.read(&word, true, is_key, depth + 1);
            }
        }
    }

    /// Whether `text` is a full path and nothing else.
    fn is_done(&mut self, text: &str, is_plain: bool, place: Place) -> bool {
        let text = text.strip_prefix("file://").unwrap_or(text);
        let Some(given) = expand(text, &self.variables).map(PathBuf::from) else {
            return false;
        };
        if !given.is_absolute() {
            return false;
        }
        let (path, kept) = without_climbs(&given);
        // Nobody writes a key with a variable or the home folder.
        let can_be_key =
            place != Place::Usual && !text.starts_with(['~', '$']) && !has_ending(&path, SCRIPTS);
        let is_key = place == Place::OfKey && looks_like_key(text);
        match look_at(&path) {
            At::File => self.add(path, kept),
            At::Folder => self.folders.push(given),
            At::Nothing if can_be_key && is_key == is_in_a_folder(&path) => {
                *self.is_unclear = true;
                return is_plain;
            }
            At::Nothing if can_be_key && is_key => return is_plain,
            At::Nothing if is_plain => self.add(path, kept),
            At::Nothing => {
                // It can be a path with a space as well as a whole command.
                if path.parent().is_some_and(Path::is_dir) {
                    self.add(path, kept);
                }
                return false;
            }
            At::Other => {}
        }
        true
    }

    /// Names without a folder are looked for in those that the command names, as in `uv --directory /tools run it.py`.
    fn finish(mut self) {
        let relative = std::mem::take(&mut self.relative);
        for folder in std::mem::take(&mut self.folders) {
            for name in &relative {
                let (path, kept) = without_climbs(&folder.join(name));
                match look_at(&path) {
                    At::File => self.add(path, kept),
                    At::Nothing if has_ending(Path::new(name), SCRIPTS) => self.add(path, kept),
                    _ => {}
                }
            }
        }
    }
}

fn set_variable(name: &str, value: &str, variables: &mut Variables) {
    // A shell works out a command with the old home folder, also when the command gets another one.
    if name == "HOME" {
        return;
    }
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    if let Some(value) = expand(value, variables)
        && name.bytes().all(is_name)
        && (!is_secret_name(name) || is_file_or_script(Path::new(&value)))
    {
        variables.insert(name.to_owned(), value);
    }
}

/// Whether `value` holds what a server needs for its sign-in, and no command. A server can have that name itself.
fn is_sign_in(key: &str, value: &Value) -> bool {
    key == "oauth" && (value.as_object()).is_some_and(|all| !all.contains_key("command"))
}

struct Reader<'a> {
    names: &'a [&'a str],
    variables: Variables,
    files: BTreeSet<PathBuf>,
    is_unclear: bool,
}

impl Reader<'_> {
    fn command<'t>(
        &mut self,
        text: impl IntoIterator<Item = (&'t str, bool)>,
        folder: Option<&str>,
        is_key: bool,
    ) {
        let mut command = Command {
            variables: self.variables.clone(),
            before_key: false,
            files: &mut self.files,
            is_unclear: &mut self.is_unclear,
            folders: Vec::new(),
            relative: Vec::new(),
        };
        let folder = folder.and_then(|folder| expand(folder, &command.variables));
        command.folders.extend(
            folder
                .map(PathBuf::from)
                .filter(|folder| folder.is_absolute()),
        );
        for (text, is_word) in text {
            let is_key = is_key || command.before_key;
            command.read(text, is_word, is_key, 0);
        }
        command.finish();
    }

    /// `inside` is below one of the names.
    fn read(&mut self, value: &Value, inside: bool) {
        match value {
            Value::String(text) if inside => self.command([(text.as_str(), false)], None, false),
            Value::Array(all) => {
                let words: Vec<_> = all.iter().filter_map(Value::as_str).collect();
                if inside && !words.is_empty() {
                    self.command(words.into_iter().map(|word| (word, true)), None, false);
                }
                for value in all.iter().filter(|value| !value.is_string()) {
                    self.read(value, inside);
                }
            }
            Value::Object(all) => self.table(all, inside),
            _ => {}
        }
    }

    fn table(&mut self, all: &serde_json::Map<String, Value>, inside: bool) {
        // With a list of arguments the program is a whole word too. Without one a shell reads the text.
        let list = all.get("args").and_then(Value::as_array).filter(|_| inside);
        if let Some(list) = list {
            let program = all.get("command").and_then(Value::as_str);
            let words = program
                .into_iter()
                .chain(list.iter().filter_map(Value::as_str));
            let folder = all.get("cwd").and_then(Value::as_str);
            self.command(words.map(|word| (word, true)), folder, false);
        }
        for (key, value) in all {
            if let Some(text) = value.as_str().filter(|_| LOADING.contains(&key.as_str())) {
                self.command([(text, false)], None, false);
            } else if VARIABLES.contains(&key.as_str()) || is_sign_in(key, value) {
                self.read(value, false);
            } else if let Some(text) = value.as_str().filter(|_| inside && is_secret_name(key)) {
                self.command([(text, false)], None, true);
            } else if list.is_none() || !matches!(key.as_str(), "command" | "args" | "cwd") {
                self.read(value, inside || self.names.contains(&key.as_str()));
            }
        }
    }
}

/// The files that commands below the keys `names`, wherever those are in `settings`, name by a full path, below the home folder
/// or in a folder that the command names. Those in the folders `closed` are left out, because all of that stays as it is.
pub fn files_in_settings(
    settings: &[Value],
    names: &[&str],
    home: Option<&Path>,
    closed: &[PathBuf],
) -> NamedFiles {
    let mut reader = Reader {
        names,
        variables: home.map(variables).unwrap_or_default(),
        files: BTreeSet::new(),
        is_unclear: false,
    };
    for value in settings {
        reader.read(value, false);
    }
    let is_open = |file: &PathBuf| !closed.iter().any(|folder| file.starts_with(folder));
    reader.files.retain(is_open);
    NamedFiles {
        is_cut: reader.is_unclear || reader.files.len() > MOST_FILES,
        files: reader.files.into_iter().take(MOST_FILES).collect(),
    }
}

/// The files and folders that the startup files of a shell load with `source` or `.`, also through each other. One that is not
/// there counts, because they often look whether it is and then load it.
pub fn loaded_by_shells(startup: &[PathBuf], home: &Path) -> NamedFiles {
    let mut out = BTreeSet::new();
    let mut is_cut = false;
    let mut variables = variables(home);
    let mut next: Vec<PathBuf> = startup.to_vec();
    for _ in 0..MOST_DEPTH {
        let mut found = Vec::new();
        for file in &next {
            for loaded in loads(file, &mut variables) {
                if startup.contains(&loaded) || out.contains(&loaded) {
                    continue;
                }
                if out.len() == MOST_FILES {
                    is_cut = true;
                    continue;
                }
                out.insert(loaded.clone());
                found.push(loaded);
            }
        }
        next = found;
    }
    let folders: Vec<PathBuf> = (out.iter().filter(|file| file.is_file()))
        .filter_map(|file| {
            let (_, parts) = FRAMEWORKS.iter().find(|(name, _)| file.ends_with(name))?;
            Some((file.parent()?, parts))
        })
        .flat_map(|(folder, parts)| parts.iter().map(|part| folder.join(part)))
        .collect();
    NamedFiles {
        files: out.into_iter().chain(folders).collect(),
        is_cut,
    }
}

fn loads(file: &Path, variables: &mut Variables) -> Vec<PathBuf> {
    let is_small = file
        .metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() <= MOST_BYTES);
    let Some(text) = is_small.then(|| std::fs::read(file).ok()).flatten() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for line in String::from_utf8_lossy(&text).lines() {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let words = words(line);
        for (at, word) in words.iter().enumerate() {
            if word == "source" || word == "." {
                let named = words.get(at + 1).and_then(|next| expand(next, variables));
                let named = named.map(PathBuf::from).filter(|path| path.is_absolute());
                if let Some((path, kept)) = named.map(|path| without_climbs(&path))
                    && matches!(look_at(&path), At::File | At::Nothing)
                {
                    out.push(path);
                    out.extend(kept);
                }
            } else if let Some((name, value)) = word.split_once('=') {
                set_variable(name, value, variables);
            }
        }
    }
    out
}

#[cfg(all(test, unix))]
#[path = "named_tests.rs"]
mod tests;
