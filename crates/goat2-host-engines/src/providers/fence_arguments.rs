//! Which files the arguments of an account's command name, and the options for Node in its environment.
//!
//! Nothing here is expanded or searched for, because the start does not do that either: it passes arguments on as they are.
//! So `~/` in one is a folder named `~` in the work folder, and only a full path says which file it is. An error is a clause
//! that continues the name of the setting. It never quotes an argument, which can be a key.

use std::path::{Path, PathBuf};

use super::settings;

const RELATIVE: &str =
    "name a file without its full path, and agents can change the folder it is then looked for in";
const MISSING: &str =
    "name a file that is not there or cannot be read, so an agent could put one there";
const RUNS_PACKAGES: &str = "are for a program that runs packages from a folder agents can change";
const NAMES_A_PROGRAM: &str = "give an interpreter something else than the full path of a script, and agents could change what it runs";
const UNCLEAR: &str = "are written in a way that GOAT does not understand";

/// They run what a registry or their own cache has under a name.
const PACKAGE_RUNNERS: &[&str] = &["bunx", "npm", "npx", "pnpm", "pnpx", "uv", "uvx", "yarn"];
/// They run a script that an argument names. A version can follow the name.
const INTERPRETERS: &[&str] = &[
    "bash", "bun", "dash", "deno", "env", "node", "perl", "php", "python", "ruby", "sh", "zsh",
];
const SCRIPTS: &[&str] = &[
    "cjs", "cts", "jar", "js", "mjs", "mts", "php", "pl", "pyz", "py", "rb", "sh", "ts",
];

/// What arguments name by full path.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Named {
    pub(super) files: Vec<PathBuf>,
    pub(super) folders: Vec<PathBuf>,
}

impl Named {
    fn add(&mut self, path: &Path) -> Result<(), &'static str> {
        let meta = std::fs::metadata(path).map_err(|_| MISSING)?;
        let list = if meta.is_dir() {
            &mut self.folders
        } else {
            &mut self.files
        };
        list.push(path.to_path_buf());
        Ok(())
    }
}

/// The arguments of the local command `command` (`commandArgs`).
pub(super) fn of_command(command: &str, args: &[String]) -> Result<Named, &'static str> {
    let program = Path::new(command)
        .file_name()
        .and_then(|name| name.to_str());
    let program = program.unwrap_or(command);
    if PACKAGE_RUNNERS.contains(&program) {
        return Err(RUNS_PACKAGES);
    }
    let version = |rest: &str| rest.chars().all(|c| c.is_ascii_digit() || c == '.');
    let is_interpreter =
        (INTERPRETERS.iter()).any(|name| program.strip_prefix(name).is_some_and(version));
    let mut named = Named::default();
    let mut needs_script = is_interpreter;
    for word in args {
        let is_option = word.starts_with('-');
        if needs_script && !is_option {
            if !Path::new(word).is_absolute() {
                return Err(NAMES_A_PROGRAM);
            }
            needs_script = false;
        }
        // An option can bring its value with it.
        let value = match word.split_once('=') {
            Some((_, value)) if is_option => value,
            _ => word,
        };
        let path = Path::new(value);
        if path.is_absolute() {
            named.add(path)?;
        } else if !is_url(value) && (looks_relative(value) || is_script(path)) {
            return Err(RELATIVE);
        }
    }
    // It could still read a program from its input or from an option such as -m.
    if needs_script {
        Err(NAMES_A_PROGRAM)
    } else {
        Ok(named)
    }
}

/// The value of `NODE_OPTIONS`. Every program written for Node loads what it names.
pub(super) fn of_node_options(value: &str) -> Result<Named, &'static str> {
    // Node reads these two differently from the function below.
    if value.contains(['\'', '\\']) {
        return Err(UNCLEAR);
    }
    let mut named = Named::default();
    let mut takes_module = false;
    for word in settings::tokenize_launch_args(value) {
        let (option, value) = match word.split_once('=') {
            Some((option, value)) if word.starts_with('-') => (Some(option), Some(value)),
            _ if word.starts_with('-') => (Some(word.as_str()), None),
            _ => (None, Some(word.as_str())),
        };
        if let Some(option) = option {
            // Node takes both spellings.
            let option = option.replace('_', "-");
            takes_module = matches!(
                &*option,
                "-r" | "--require" | "--import" | "--loader" | "--experimental-loader"
            );
        }
        let Some(value) = value else {
            continue;
        };
        let is_module = std::mem::take(&mut takes_module);
        if value.starts_with("node:") {
            continue;
        }
        let path = if value.starts_with("file:") {
            let url = url::Url::parse(value).map_err(|_| UNCLEAR)?;
            url.to_file_path().map_err(|()| UNCLEAR)?
        } else {
            PathBuf::from(value)
        };
        if path.is_absolute() {
            named.add(&path)?;
        } else if is_module || value.contains(['.', '/']) {
            // A module by name comes from folders above the work folder.
            return Err(RELATIVE);
        }
    }
    if takes_module {
        Err(UNCLEAR)
    } else {
        Ok(named)
    }
}

fn is_url(value: &str) -> bool {
    value.contains("://") && !value.starts_with("file:")
}

fn looks_relative(value: &str) -> bool {
    value == "~"
        || ["./", "../", "~/", "file:"]
            .iter()
            .any(|start| value.starts_with(start))
}

fn is_script(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| SCRIPTS.contains(&extension))
}

#[cfg(all(test, unix))]
#[path = "fence_arguments_tests.rs"]
mod tests;
