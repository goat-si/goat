//! The files that a person's own commands name: scripts of hooks and servers in a provider's settings, and what the startup files of
//! a shell load.
//!
//! The settings themselves stay as they are behind the fence. What they name lies elsewhere, for example in `~/bin`, and a program
//! without the fence runs it. So agents may only read it. This reads commands as a shell splits them and knows no more of the
//! language. What a script loads by itself, or by a name that it works out, is not found.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Most files that one set of settings can add to a policy, which has a limit of its own.
const MOST_FILES: usize = 48;
/// Larger ones are data or a program.
const MOST_BYTES: u64 = 512 * 1024;
/// How deep files of a shell that load each other are followed.
const MOST_DEPTH: usize = 4;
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

/// The words of a command, without quotes. Everything that ends a command or a word does so here too.
fn words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut letters = text.chars();
    while let Some(letter) = letters.next() {
        match (quote, letter) {
            (Some(open), _) if letter == open => quote = None,
            (None, '\'' | '"') => quote = Some(letter),
            (None | Some('"'), '\\') => word.extend(letters.next()),
            (None, _) if letter.is_whitespace() || ";|&()<>`".contains(letter) => {
                out.push(std::mem::take(&mut word));
            }
            _ => word.push(letter),
        }
    }
    out.push(word);
    out.retain(|word| !word.is_empty());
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
            inner.split_once('}')?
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

fn file_at(text: &str) -> Option<PathBuf> {
    let path = Path::new(text);
    (path.is_absolute() && path.is_file()).then(|| path.to_path_buf())
}

/// The files that the words of `commands` name by a full path or below the home folder. Only what is there now.
pub fn files_in_commands<'a>(
    commands: impl IntoIterator<Item = &'a str>,
    home: Option<&Path>,
) -> Vec<PathBuf> {
    let variables = home.map(variables).unwrap_or_default();
    let mut out = BTreeSet::new();
    for word in commands.into_iter().flat_map(words) {
        // An option or a variable can bring its value with it.
        let value = word.split_once('=').map(|(_, value)| value);
        let named = [Some(word.as_str()), value].into_iter().flatten();
        out.extend(named.filter_map(|text| file_at(&expand(text, &variables)?)));
    }
    out.into_iter().take(MOST_FILES).collect()
}

/// All texts below the keys `names`, wherever those are in `settings`.
pub fn texts_below<'a>(settings: &'a serde_json::Value, names: &[&str]) -> Vec<&'a str> {
    fn add<'a>(value: &'a serde_json::Value, names: &[&str], inside: bool, out: &mut Vec<&'a str>) {
        match value {
            serde_json::Value::String(text) if inside => out.push(text),
            serde_json::Value::Array(all) => {
                all.iter().for_each(|value| add(value, names, inside, out));
            }
            serde_json::Value::Object(all) => {
                for (key, value) in all {
                    add(value, names, inside || names.contains(&key.as_str()), out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    add(settings, names, false, &mut out);
    out
}

/// The files and folders that the startup files of a shell load with `source` or `.`, also through each other.
pub fn loaded_by_shells(startup: &[PathBuf], home: &Path) -> Vec<PathBuf> {
    let mut out = BTreeSet::new();
    let mut variables = variables(home);
    let mut next: Vec<PathBuf> = startup.to_vec();
    for _ in 0..MOST_DEPTH {
        let mut found = Vec::new();
        for file in &next {
            for loaded in loads(file, &mut variables) {
                if out.len() < MOST_FILES
                    && !startup.contains(&loaded)
                    && out.insert(loaded.clone())
                {
                    found.push(loaded);
                }
            }
        }
        next = found;
    }
    let folders: Vec<PathBuf> = (out.iter())
        .filter_map(|file| {
            let (_, parts) = FRAMEWORKS.iter().find(|(name, _)| file.ends_with(name))?;
            Some((file.parent()?, parts))
        })
        .flat_map(|(folder, parts)| parts.iter().map(|part| folder.join(part)))
        .filter(|folder| folder.is_dir())
        .collect();
    out.into_iter().chain(folders).collect()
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
                out.extend(named.and_then(|text| file_at(&text)));
            } else if let Some((name, value)) = word.split_once('=')
                && let Some(value) = expand(value, variables)
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                variables.insert(name.to_owned(), value);
            }
        }
    }
    out
}

#[cfg(all(test, unix))]
#[path = "named_tests.rs"]
mod tests;
