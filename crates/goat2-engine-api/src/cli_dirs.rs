//! The folders provider CLIs, node and npm are installed in, beyond the PATH a process was given.
//!
//! A process started outside a terminal (the desktop app, launchd, systemd, a scheduled task) lacks what a
//! person's shell profile adds, and a tool installed after the process started is on no PATH it has. The host
//! adds these folders to its own PATH at start, an installer runs with them, and "goat2 doctor" looks in them.
//! They always come after the PATH that is there ([appended]), so they never reorder or shadow what a person's
//! shell chose. apps/desktop/src/shell/cliPath.ts has the fixed POSIX part of the same list.
//!
//! Pure over the home folder and a variable lookup, so every platform's list is tested on every OS.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Where the OmO app for macOS keeps the CLI it ships, one folder per CPU.
const OMO_APP_RUNTIME: &str = "/Applications/OmO.app/Contents/Resources/omo-runtime";

/// Reads one environment variable.
pub type Var<'a> = &'a dyn Fn(&str) -> Option<OsString>;

/// This machine's folders, for home.
pub fn on_this_machine(home: Option<&Path>) -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name);
    if cfg!(windows) {
        windows_dirs(home, &var)
    } else {
        posix_dirs(home, cfg!(target_os = "macos"), &var)
    }
}

/// path with every folder of dirs it lacks after it. None when there is no PATH: naming only these folders
/// would hide the system's own. What is there is never rewritten.
pub fn appended(path: Option<&OsStr>, dirs: &[PathBuf]) -> Option<OsString> {
    let separator = if cfg!(windows) { ";" } else { ":" };
    let mut out = path.filter(|p| !p.is_empty())?.to_owned();
    let mut present: Vec<String> = crate::path_env::split_paths(&out)
        .map(|dir| comparable(&dir))
        .collect();
    for dir in dirs {
        let key = comparable(dir);
        // A folder whose name holds the separator cannot be written in a PATH.
        if present.contains(&key) || dir.to_string_lossy().contains(separator) {
            continue;
        }
        out.push(separator);
        out.push(dir);
        present.push(key);
    }
    Some(out)
}

/// Whether dir is one of path's folders.
pub fn is_on_path(dir: &Path, path: Option<&OsStr>) -> bool {
    let key = comparable(dir);
    path.is_some_and(|path| crate::path_env::split_paths(path).any(|d| comparable(&d) == key))
}

/// A folder as two spellings of it compare: no trailing separator, and on Windows no case.
fn comparable(dir: &Path) -> String {
    let text = dir.to_string_lossy();
    if cfg!(windows) {
        text.trim()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase()
    } else {
        text.trim_end_matches('/').to_owned()
    }
}

/// What this process added to its own environment: PATH folders and whole variables.
#[derive(Default)]
struct Added {
    folders: Vec<PathBuf>,
    names: Vec<String>,
    dropped: Vec<(String, String)>,
}

static ADDED: Mutex<Added> = Mutex::new(Added {
    folders: Vec::new(),
    names: Vec::new(),
    dropped: Vec::new(),
});

/// Remember folders this process put on its own PATH.
pub fn note_added_folders(folders: impl IntoIterator<Item = PathBuf>) {
    let mut added = ADDED.lock().unwrap_or_else(|p| p.into_inner());
    added.folders.extend(folders);
}

/// Remember variables this process set for itself that it was not started with.
pub fn note_added_names(names: impl IntoIterator<Item = String>) {
    let mut added = ADDED.lock().unwrap_or_else(|p| p.into_inner());
    added.names.extend(names);
}

/// Remember a variable this process dropped for itself, with the value its record had.
pub fn note_dropped(name: &str, value: &str) {
    let mut added = ADDED.lock().unwrap_or_else(|p| p.into_inner());
    added.dropped.push((name.to_owned(), value.to_owned()));
}

/// env, a copy of this process's environment, without what this process added to itself. For a value that was
/// recorded from the environment before GOAT added anything and is compared with it now.
pub fn without_added(env: &mut BTreeMap<String, String>) {
    let added = ADDED.lock().unwrap_or_else(|p| p.into_inner());
    remove_added(env, &added);
}

fn remove_added(env: &mut BTreeMap<String, String>, added: &Added) {
    env.retain(|name, _| !added.names.contains(name));
    for (name, value) in &added.dropped {
        env.entry(name.clone()).or_insert_with(|| value.clone());
    }
    let own: Vec<String> = added.folders.iter().map(|dir| comparable(dir)).collect();
    if own.is_empty() {
        return;
    }
    let separator = if cfg!(windows) { ';' } else { ':' };
    for (name, value) in env.iter_mut() {
        if crate::process::env_name_matches(name, "PATH") {
            let kept: Vec<&str> = value
                .split(separator)
                .filter(|dir| !own.contains(&comparable(Path::new(dir))))
                .collect();
            *value = kept.join(&separator.to_string());
        }
    }
}

/// The list being built: absolute folders, each once.
#[derive(Default)]
struct Dirs(Vec<PathBuf>);

impl Dirs {
    fn push(&mut self, dir: PathBuf) {
        if dir.is_absolute() && !self.0.contains(&dir) {
            self.0.push(dir);
        }
    }

    fn push_existing(&mut self, dir: PathBuf) {
        if dir.is_dir() {
            self.push(dir);
        }
    }
}

fn root(var: Var<'_>, name: &str) -> Option<PathBuf> {
    var(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// The macOS and Linux folders. A folder with a fixed place is listed whether or not it exists: an installer run
/// later creates it. A tool moved by its own variable is listed at both places.
pub fn posix_dirs(home: Option<&Path>, macos: bool, var: Var<'_>) -> Vec<PathBuf> {
    let home = home.filter(|h| h.is_absolute() && h.parent().is_some());
    let mut dirs = Dirs::default();
    // A tool's folder: the variable that moves it, its default under the home folder, and what it puts CLIs in.
    let mut tool = |name: &str, default: &str, bin: &str| {
        let default = (!default.is_empty()).then(|| home.map(|h| h.join(default)));
        for base in [root(var, name), default.flatten()].into_iter().flatten() {
            dirs.push(if bin.is_empty() { base } else { base.join(bin) });
        }
    };
    tool("", ".local/bin", "");
    tool("BUN_INSTALL", ".bun", "bin");
    tool("", ".npm-global/bin", "");
    tool("VOLTA_HOME", ".volta", "bin");
    tool("CARGO_HOME", ".cargo", "bin");
    tool("NODENV_ROOT", ".nodenv", "shims");
    tool("ASDF_DATA_DIR", ".asdf", "shims");
    tool("MISE_DATA_DIR", ".local/share/mise", "shims");
    let pnpm = if macos {
        "Library/pnpm"
    } else {
        ".local/share/pnpm"
    };
    tool("PNPM_HOME", pnpm, "");
    let fnm = if macos {
        "Library/Application Support/fnm"
    } else {
        ".local/share/fnm"
    };
    tool("FNM_DIR", fnm, "aliases/default/bin");
    tool("N_PREFIX", "", "bin");
    for nvm in [root(var, "NVM_DIR"), home.map(|h| h.join(".nvm"))]
        .into_iter()
        .flatten()
    {
        dirs.push_existing(nvm.join("current/bin"));
        if let Some(bin) = nvm_default_bin(&nvm) {
            dirs.push(bin);
        }
    }
    if let Some(home) = home {
        if macos {
            // Where pnpm goes when XDG_DATA_HOME is set.
            dirs.push(home.join(".local/share/pnpm"));
        }
        // fnm's other places: its Linux folder used on macOS, and the one before XDG folders.
        for other in [".local/share/fnm", ".fnm"] {
            dirs.push_existing(home.join(other).join("aliases/default/bin"));
        }
    }
    dirs.push(PathBuf::from(if macos {
        "/opt/homebrew/bin"
    } else {
        "/home/linuxbrew/.linuxbrew/bin"
    }));
    dirs.push(PathBuf::from("/usr/local/bin"));
    if macos {
        // The build this CPU runs first: the other one does not start on an Intel Mac.
        let builds = if cfg!(target_arch = "x86_64") {
            ["darwin-x64", "darwin-arm64"]
        } else {
            ["darwin-arm64", "darwin-x64"]
        };
        for build in builds {
            dirs.push(Path::new(OMO_APP_RUNTIME).join(build));
        }
    }
    dirs.0
}

/// The Windows folders: npm's and GOAT's own npm prefix, the version managers', Scoop, Chocolatey and the Node.js
/// installer's.
pub fn windows_dirs(home: Option<&Path>, var: Var<'_>) -> Vec<PathBuf> {
    let mut dirs = Dirs::default();
    let mut below = |base: Option<PathBuf>, parts: &[&str]| {
        if let Some(base) = base {
            dirs.push(parts.iter().fold(base, |path, part| path.join(part)));
        }
    };
    let home = || home.map(Path::to_path_buf);
    let local = || root(var, "LOCALAPPDATA");
    below(root(var, "APPDATA"), &["npm"]);
    below(local(), &["goat2-npm"]);
    below(home(), &[".local", "bin"]);
    below(root(var, "VOLTA_HOME"), &["bin"]);
    below(local(), &["Volta", "bin"]);
    below(home(), &[".volta", "bin"]);
    below(root(var, "BUN_INSTALL"), &["bin"]);
    below(home(), &[".bun", "bin"]);
    below(root(var, "CARGO_HOME"), &["bin"]);
    below(home(), &[".cargo", "bin"]);
    below(root(var, "PNPM_HOME"), &[]);
    below(local(), &["pnpm"]);
    // nvm-windows points this link at the version in use.
    below(root(var, "NVM_SYMLINK"), &[]);
    below(root(var, "FNM_DIR"), &["aliases", "default"]);
    below(root(var, "APPDATA"), &["fnm", "aliases", "default"]);
    below(root(var, "SCOOP"), &["shims"]);
    below(home(), &["scoop", "shims"]);
    below(root(var, "ChocolateyInstall"), &["bin"]);
    below(root(var, "ProgramFiles"), &["nodejs"]);
    dirs.0
}

/// The bin folder of the Node version nvm at root starts by default. nvm keeps no stable link to it: the default
/// is a chain of alias files ("default" -> "lts/*" -> "lts/jod" -> "v22.11.0") ending in a version or the first
/// numbers of one. The newest version stands in for a default that names none here.
pub fn nvm_default_bin(root: &Path) -> Option<PathBuf> {
    let alias = |name: &str| {
        let safe =
            !name.is_empty() && !name.starts_with('/') && !name.split('/').any(|p| p == "..");
        let text = safe.then(|| std::fs::read_to_string(root.join("alias").join(name)))?;
        text.ok()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
    };
    let mut wanted = alias("default").unwrap_or_default();
    for _ in 0..8 {
        match alias(&wanted) {
            Some(next) if next != wanted => wanted = next,
            _ => break,
        }
    }
    let numbers = |text: &str| -> Option<Vec<u64>> {
        text.strip_prefix('v')
            .unwrap_or(text)
            .split('.')
            .map(|part| part.parse().ok())
            .collect()
    };
    let versions = root.join("versions").join("node");
    let mut installed: Vec<(Vec<u64>, PathBuf)> = std::fs::read_dir(&versions)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let version = numbers(entry.file_name().to_str()?)?;
            let bin = entry.path().join("bin");
            bin.join("node").is_file().then_some((version, bin))
        })
        .collect();
    installed.sort();
    let chosen = numbers(&wanted)
        .and_then(|prefix| installed.iter().rfind(|(v, _)| v.starts_with(&prefix)))
        .or(installed.last());
    chosen.map(|(_, bin)| bin.clone())
}

#[cfg(test)]
#[path = "cli_dirs_tests.rs"]
mod tests;
