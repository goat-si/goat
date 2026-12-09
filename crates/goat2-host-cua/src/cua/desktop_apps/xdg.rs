//! Linux side of the zero-prompt `@` picker listing: installed apps from XDG desktop entries and
//! running apps from this user's `/proc` entries.
//!
//! An entry's id is the absolute path of the program its `Exec=` runs
//! (`/usr/bin/gnome-text-editor`), resolved through `PATH`: the pinned driver authorizes a
//! Linux launch only for an absolute path granted as an `executable` (`cua-driver-core`
//! `session_manifest.rs` `authorize_launch`; its Linux `launch_app` ignores `bundle_id`), and
//! the engine sends such an id as `launch_path`, so an entry picked here is one `screen.app()`
//! can start. The freedesktop desktop file id (`org.gnome.TextEditor`) is kept as an alias.
//! Entries whose program cannot be resolved, or that start through a launcher
//! (`flatpak run ...`), are left out: no id would both pass the grant and start them.
//!
//! Nothing here talks to the display server: no window titles, no frontmost app. Linux has no
//! permission prompt to avoid, so the scan only reads files.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use super::{InstalledAppInfo, MAX_DIR_ENTRIES, RunningAppInfo};

/// Most desktop entries kept from one scan (all XDG roots together).
const MAX_DESKTOP_ENTRIES: usize = 2_000;
/// Deepest sub-folder below an `applications/` root that is scanned (`kde4/foo.desktop` is 1).
const MAX_SCAN_DEPTH: usize = 2;
/// Largest desktop entry file read.
const MAX_DESKTOP_FILE_BYTES: u64 = 64 * 1024;
/// Most `/proc` entries inspected for running apps.
const MAX_PROC_ENTRIES: usize = 8_192;
/// Linux truncates `/proc/<pid>/comm` to 15 bytes.
const COMM_LEN: usize = 15;

/// Programs that start other programs: a running `sh` or `flatpak` says nothing about which
/// app is open, so entries launched through them are never marked running by program name.
const LAUNCHER_PROGRAMS: &[&str] = &[
    "bash",
    "bwrap",
    "dash",
    "dbus-launch",
    "env",
    "firejail",
    "flatpak",
    "gio",
    "gtk-launch",
    "java",
    "kioclient",
    "kioclient5",
    "node",
    "perl",
    "pkexec",
    "python",
    "python2",
    "python3",
    "ruby",
    "sh",
    "snap",
    "sudo",
    "systemd-run",
    "xdg-open",
    "zsh",
];

/// One parsed desktop entry: the listing row plus what ties a running process to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct XdgApp {
    pub info: InstalledAppInfo,
    /// Basename of the program `Exec=` runs (`gnome-text-editor`), when it is not a launcher.
    pub program: Option<String>,
}

/// Inputs of one scan, read from the environment by the caller (tests pass their own).
#[derive(Debug, Clone, Default)]
pub(super) struct XdgEnv {
    pub home: Option<PathBuf>,
    pub data_home: Option<OsString>,
    pub data_dirs: Option<OsString>,
    /// `LC_ALL`, else `LC_MESSAGES`, else `LANG` (`ko_KR.UTF-8`).
    pub locale: Option<String>,
    /// `XDG_CURRENT_DESKTOP` (`GNOME`, `ubuntu:GNOME`, `KDE`).
    pub current_desktop: Option<String>,
    /// `PATH`, for `TryExec=`.
    pub path: Option<OsString>,
}

impl XdgEnv {
    /// Reads the scan inputs from this process's environment; `home_dir` wins over `HOME`.
    #[cfg(target_os = "linux")]
    pub fn from_process(home_dir: Option<&Path>) -> Self {
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
        let text = |k: &str| var(k).and_then(|v| v.into_string().ok());
        Self {
            home: home_dir
                .map(Path::to_path_buf)
                .or_else(|| var("HOME").map(PathBuf::from)),
            data_home: var("XDG_DATA_HOME"),
            data_dirs: var("XDG_DATA_DIRS"),
            locale: text("LC_ALL")
                .or_else(|| text("LC_MESSAGES"))
                .or_else(|| text("LANG")),
            current_desktop: text("XDG_CURRENT_DESKTOP"),
            path: var("PATH"),
        }
    }
}

/// XDG application folders, user scope first (Base Directory spec defaults when unset).
pub(super) fn application_dirs(env: &XdgEnv) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let data_home = env
        .data_home
        .as_ref()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env.home.as_ref().map(|h| h.join(".local").join("share")));
    if let Some(dir) = data_home {
        out.push(dir.join("applications"));
    }
    let data_dirs = env
        .data_dirs
        .clone()
        .unwrap_or_else(|| OsString::from("/usr/local/share:/usr/share"));
    for dir in goat2_engine_api::path_env::split_paths(&data_dirs) {
        if dir.is_absolute() {
            let apps = dir.join("applications");
            if !out.contains(&apps) {
                out.push(apps);
            }
        }
    }
    out
}

/// Every visible application entry under `dirs`. A desktop file id seen in an earlier (user)
/// folder hides the same id in later ones, including when the earlier entry is `Hidden=true`:
/// that is how a person removes a system app from their menu.
pub(super) fn scan_applications(dirs: &[PathBuf], env: &XdgEnv) -> Vec<XdgApp> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for root in dirs {
        scan_dir(root, root, 0, env, &mut seen, &mut out);
        if out.len() >= MAX_DESKTOP_ENTRIES {
            break;
        }
    }
    out
}

fn scan_dir(
    root: &Path,
    dir: &Path,
    depth: usize,
    env: &XdgEnv,
    seen: &mut HashSet<String>,
    out: &mut Vec<XdgApp>,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .take(MAX_DIR_ENTRIES)
        .map(|e| e.path())
        .collect();
    paths.sort();
    for path in paths {
        if out.len() >= MAX_DESKTOP_ENTRIES {
            return;
        }
        // Symlinks into other folders are common (`/usr/share/applications/*.desktop` ->
        // `/snap/...`); metadata follows them.
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            if depth < MAX_SCAN_DEPTH {
                scan_dir(root, &path, depth + 1, env, seen, out);
            }
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some("desktop")
            || meta.len() > MAX_DESKTOP_FILE_BYTES
        {
            continue;
        }
        let Some(id) = desktop_file_id(root, &path) else {
            continue;
        };
        if seen.contains(&id) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Some(entry) = DesktopEntry::parse(&text) else {
            continue;
        };
        seen.insert(id.clone());
        if let Some(app) = entry.into_app(&id, &path, env) {
            out.push(app);
        }
    }
}

/// The freedesktop desktop file id: the path below the `applications/` root without
/// `.desktop`, folders joined with `-` (`kde4/konqbrowser.desktop` -> `kde4-konqbrowser`).
pub(super) fn desktop_file_id(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Vec<&str> = rel
        .components()
        .map(|c| c.as_os_str().to_str())
        .collect::<Option<_>>()?;
    let joined = parts.join("-");
    let id = joined.strip_suffix(".desktop")?;
    (!id.is_empty()).then(|| id.to_owned())
}

/// The `[Desktop Entry]` group of one file: first value of each key, escapes undone.
#[derive(Debug, Default)]
struct DesktopEntry {
    keys: HashMap<String, String>,
}

impl DesktopEntry {
    fn parse(text: &str) -> Option<Self> {
        let mut in_group = false;
        let mut found = false;
        let mut keys = HashMap::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if line.starts_with('[') {
                in_group = line == "[Desktop Entry]";
                found |= in_group;
                continue;
            }
            if !in_group {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            keys.entry(key.trim().to_owned())
                .or_insert_with(|| unescape_value(value.trim()));
        }
        found.then_some(Self { keys })
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.keys
            .get(key)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }

    fn is_true(&self, key: &str) -> bool {
        self.get(key) == Some("true")
    }

    /// `Name[ll_CC]`, then `Name[ll]` for the person's message locale.
    fn localized(&self, key: &str, locale: Option<&str>) -> Option<&str> {
        let locale = locale?;
        let base = locale.split(['.', '@']).next().unwrap_or(locale);
        let lang = base.split('_').next().unwrap_or(base);
        [base, lang]
            .into_iter()
            .filter(|tag| !tag.is_empty() && *tag != "C" && *tag != "POSIX")
            .find_map(|tag| self.get(&format!("{key}[{tag}]")))
    }

    fn shown_in(&self, current_desktop: Option<&str>) -> bool {
        let current: Vec<String> = current_desktop
            .unwrap_or("")
            .split(':')
            .filter(|s| !s.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        let listed = |key: &str| -> Option<Vec<String>> {
            self.get(key).map(|v| {
                v.split(';')
                    .filter(|s| !s.is_empty())
                    .map(str::to_ascii_lowercase)
                    .collect()
            })
        };
        if let Some(only) = listed("OnlyShowIn")
            && !only.iter().any(|d| current.contains(d))
        {
            return false;
        }
        if let Some(not) = listed("NotShowIn")
            && not.iter().any(|d| current.contains(d))
        {
            return false;
        }
        true
    }

    fn into_app(self, id: &str, path: &Path, env: &XdgEnv) -> Option<XdgApp> {
        if self.get("Type") != Some("Application")
            || self.is_true("NoDisplay")
            || self.is_true("Hidden")
            || !self.shown_in(env.current_desktop.as_deref())
        {
            return None;
        }
        let name = self.get("Name")?.to_owned();
        let exec = self.get("Exec")?;
        let argv = exec_argv(exec);
        if argv.is_empty() {
            return None;
        }
        if let Some(try_exec) = self.get("TryExec")
            && !program_exists(try_exec, env.path.as_ref())
        {
            return None;
        }
        let exec_path = launched_word(&argv).and_then(|w| resolve_program(w, env.path.as_ref()))?;
        let program = launched_program(&argv);
        let display = self
            .localized("Name", env.locale.as_deref())
            .map(str::to_owned)
            .unwrap_or_else(|| name.clone());
        let mut aliases = vec![display.clone()];
        for alias in [
            Some(name.as_str()),
            self.get("GenericName"),
            program.as_deref(),
            Some(id),
        ]
        .into_iter()
        .flatten()
        {
            if !aliases.iter().any(|a| a.eq_ignore_ascii_case(alias)) {
                aliases.push(alias.to_owned());
            }
        }
        Some(XdgApp {
            info: InstalledAppInfo {
                name: display,
                bundle_id: Some(exec_path),
                path: path.to_string_lossy().into_owned(),
                aliases,
                last_used_at: None,
                use_count: None,
            },
            program,
        })
    }
}

/// Undoes the desktop entry string escapes (`\s`, `\n`, `\t`, `\r`, `\\`).
fn unescape_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('s') => out.push(' '),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Splits `Exec=` into arguments (double quotes group, `\` escapes inside them) and drops the
/// field codes (`%f`, `%U`, ...); `%%` stays a literal `%`.
pub(super) fn exec_argv(exec: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut in_arg = false;
    let mut quoted = false;
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                in_arg = true;
            }
            '\\' if quoted => {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            }
            c if c.is_whitespace() && !quoted => {
                if in_arg {
                    args.push(std::mem::take(&mut cur));
                    in_arg = false;
                }
            }
            '%' if !quoted => {
                if chars.next() == Some('%') {
                    cur.push('%');
                    in_arg = true;
                }
            }
            c => {
                cur.push(c);
                in_arg = true;
            }
        }
    }
    if in_arg {
        args.push(cur);
    }
    args.retain(|a| !a.is_empty());
    args
}

/// The program word an `Exec=` argv starts, skipping `env` and its `VAR=value` / option words
/// (`-u NAME` and `-C DIR` take a value); `None` when that program only launches others
/// ([LAUNCHER_PROGRAMS]).
fn launched_word(argv: &[String]) -> Option<&str> {
    let mut words = argv.iter().map(String::as_str);
    let mut first = words.next()?;
    if basename(first) == "env" {
        first = loop {
            let word = words.next()?;
            if matches!(word, "-u" | "--unset" | "-C" | "--chdir") {
                words.next()?;
            } else if !word.starts_with('-') && !word.contains('=') {
                break word;
            }
        };
    }
    let base = basename(first);
    (!base.is_empty() && !LAUNCHER_PROGRAMS.contains(&base)).then_some(first)
}

/// Basename of the program an `Exec=` argv starts ([launched_word]).
pub(super) fn launched_program(argv: &[String]) -> Option<String> {
    launched_word(argv).map(|w| basename(w).to_owned())
}

/// The absolute path of an executable file: `word` itself when absolute, else the first
/// absolute `PATH` folder holding it. A relative word with a `/` never resolves.
pub(super) fn resolve_program(word: &str, path_var: Option<&OsString>) -> Option<String> {
    if word.starts_with('/') {
        return is_executable(Path::new(word)).then(|| word.to_owned());
    }
    if word.contains('/') {
        return None;
    }
    goat2_engine_api::path_env::split_paths(path_var?)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(word))
        .find(|candidate| is_executable(candidate))
        .and_then(|found| found.to_str().map(str::to_owned))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        meta.is_file()
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn program_exists(program: &str, path_var: Option<&OsString>) -> bool {
    if program.starts_with('/') {
        return Path::new(program).is_file();
    }
    path_var.is_some_and(|p| {
        goat2_engine_api::path_env::split_paths(p).any(|dir| dir.join(program).is_file())
    })
}

/// The desktop entries that are running now: processes under `proc_root` owned by `uid` whose
/// executable (or, when unreadable, `comm`) is an entry's program. One row per entry, with its
/// lowest pid.
#[cfg(unix)]
pub(super) fn running_apps(proc_root: &Path, uid: u32, apps: &[XdgApp]) -> Vec<RunningAppInfo> {
    use std::os::unix::fs::MetadataExt;

    let mut by_program: HashMap<&str, usize> = HashMap::new();
    for (idx, app) in apps.iter().enumerate() {
        if let Some(program) = app.program.as_deref() {
            by_program.entry(program).or_insert(idx);
        }
    }
    if by_program.is_empty() {
        return Vec::new();
    }
    let Ok(entries) = fs::read_dir(proc_root) else {
        return Vec::new();
    };
    let mut pids: Vec<u32> = entries
        .flatten()
        .take(MAX_PROC_ENTRIES)
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect();
    pids.sort_unstable();
    let mut found: Vec<(usize, u32)> = Vec::new();
    let mut taken = HashSet::new();
    for pid in pids {
        let dir = proc_root.join(pid.to_string());
        if fs::metadata(&dir).map(|m| m.uid()).ok() != Some(uid) {
            continue;
        }
        let exe_name = fs::read_link(dir.join("exe")).ok().and_then(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.trim_end_matches(" (deleted)").to_owned())
        });
        let idx = match exe_name {
            Some(name) => by_program.get(name.as_str()).copied(),
            None => fs::read_to_string(dir.join("comm")).ok().and_then(|comm| {
                let comm = comm.trim_end_matches('\n');
                apps.iter().position(|app| {
                    app.program
                        .as_deref()
                        .is_some_and(|program| comm_matches(program, comm))
                })
            }),
        };
        if let Some(idx) = idx
            && taken.insert(idx)
        {
            found.push((idx, pid));
        }
    }
    found
        .into_iter()
        .map(|(idx, pid)| {
            let info = &apps[idx].info;
            RunningAppInfo {
                name: info.name.clone(),
                bundle_id: info.bundle_id.clone(),
                path: Some(info.path.clone()),
                pid: Some(pid),
                frontmost: false,
            }
        })
        .collect()
}

/// `comm` holds at most the first 15 bytes of the program name.
fn comm_matches(program: &str, comm: &str) -> bool {
    if comm.is_empty() {
        return false;
    }
    if program.len() <= COMM_LEN {
        return program == comm;
    }
    program.is_char_boundary(COMM_LEN) && &program[..COMM_LEN] == comm
}

#[cfg(test)]
#[path = "xdg_tests.rs"]
mod tests;
