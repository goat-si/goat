//! The config files git reads for HEAD and its upstream, hashed into the revision fingerprint
//! (revision_probe.rs): the repository's `config` and `config.worktree`, the global and system config,
//! and every file an `include` or `includeIf` names in any of them (conditions are not evaluated, so a
//! file is hashed whether or not its condition holds). A branch's upstream is usually set in the
//! repository's own config, but any of these may set it.

use std::path::{Path, PathBuf};

use super::Reader;

/// git's own include depth limit.
const MAX_INCLUDE_DEPTH: usize = 10;
/// More config files than this (includes followed) and the probe runs git.
const MAX_CONFIG_FILES: usize = 64;

/// Hashes every config source of the repository whose common folder is `common_dir`. None when one
/// cannot be followed.
pub(super) fn hash_sources(reader: &mut Reader, common_dir: &Path, git_dir: &Path) -> Option<()> {
    let mut files = 0;
    let repo = common_dir.join("config");
    let text = reader.config_file(b"config", &repo)?;
    if text.as_deref().is_some_and(|text| {
        String::from_utf8_lossy(text)
            .to_ascii_lowercase()
            .contains("refstorage")
    }) {
        return None;
    }
    follow(reader, &repo, text, 0, &mut files)?;
    let worktree = git_dir.join("config.worktree");
    let text = reader.config_file(b"config-worktree", &worktree)?;
    follow(reader, &worktree, text, 0, &mut files)?;
    for path in global_files() {
        let text = reader.config_file(b"config-global", &path)?;
        follow(reader, &path, text, 0, &mut files)?;
    }
    for path in system_files() {
        let text = reader.config_file(b"config-system", &path)?;
        follow(reader, &path, text, 0, &mut files)?;
    }
    Some(())
}

/// Hashes the files `config` (already hashed, `text` its contents when it exists) includes, recursively.
fn follow(
    reader: &mut Reader,
    config: &Path,
    text: Option<Vec<u8>>,
    depth: usize,
    files: &mut usize,
) -> Option<()> {
    let Some(text) = text else {
        return Some(());
    };
    for value in include_paths(&text)? {
        if depth >= MAX_INCLUDE_DEPTH {
            return None;
        }
        for target in include_targets(&value, config)? {
            *files += 1;
            if *files > MAX_CONFIG_FILES {
                return None;
            }
            let included = reader.config_file(b"config-include", &target)?;
            follow(reader, &target, included, depth + 1, files)?;
        }
    }
    Some(())
}

/// The `path` values of the `include` and `includeIf` sections of a config file, or None when the file
/// uses syntax this reader does not follow (a continued line, a key on a section line, an unknown
/// escape, text that is not UTF-8).
pub(crate) fn include_paths(text: &[u8]) -> Option<Vec<String>> {
    let text = std::str::from_utf8(text).ok()?;
    let mut in_include = false;
    let mut paths = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.ends_with('\\') {
            return None;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let end = rest.find(']')?;
            let after = rest[end + 1..].trim_start();
            if !(after.is_empty() || after.starts_with('#') || after.starts_with(';')) {
                return None;
            }
            let header = rest[..end].trim().to_ascii_lowercase();
            let section = header
                .split(|c: char| c.is_whitespace() || c == '"' || c == '.')
                .next()
                .unwrap_or_default();
            in_include = section == "include" || section == "includeif";
            continue;
        }
        if !in_include {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("path") {
            paths.push(config_value(value)?);
        }
    }
    Some(paths)
}

/// A config value with quotes and comments removed and escapes applied (git's rules), or None for an
/// escape git would refuse or an unclosed quote.
fn config_value(raw: &str) -> Option<String> {
    let mut out = String::new();
    let mut quoted = false;
    let mut chars = raw.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' => match chars.next()? {
                '\\' => out.push('\\'),
                '"' => out.push('"'),
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'b' => {
                    out.pop();
                }
                _ => return None,
            },
            '#' | ';' if !quoted => break,
            c => out.push(c),
        }
    }
    if quoted {
        return None;
    }
    Some(out.trim_end().to_owned())
}

/// The files an include `value` in `config` may name: relative to `config`'s folder, absolute, or under
/// a home folder for `~/`. None for forms not followed (`~user`, `%(prefix)`, a rooted path without a drive
/// on Windows).
fn include_targets(value: &str, config: &Path) -> Option<Vec<PathBuf>> {
    if value.is_empty() {
        return Some(Vec::new());
    }
    if value.starts_with("%(") {
        return None;
    }
    if let Some(rest) = value.strip_prefix("~/") {
        return Some(homes().into_iter().map(|home| home.join(rest)).collect());
    }
    if value.starts_with('~') {
        return None;
    }
    let path = Path::new(value);
    if path.is_absolute() {
        return Some(vec![path.to_path_buf()]);
    }
    if cfg!(windows) && (value.starts_with('/') || value.starts_with('\\')) {
        return None;
    }
    Some(vec![config.parent()?.join(path)])
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Every folder git may take for the home folder (HOME, and on Windows USERPROFILE and
/// HOMEDRIVE+HOMEPATH): all are hashed, so whichever git uses is covered.
fn homes() -> Vec<PathBuf> {
    let mut homes: Vec<PathBuf> = ["HOME", "USERPROFILE"]
        .into_iter()
        .filter_map(env_path)
        .collect();
    if let (Some(drive), Some(path)) = (std::env::var_os("HOMEDRIVE"), std::env::var_os("HOMEPATH"))
    {
        let mut joined = drive;
        joined.push(path);
        homes.push(PathBuf::from(joined));
    }
    homes.dedup();
    homes
}

/// The global config files: `GIT_CONFIG_GLOBAL` alone when set, else `~/.gitconfig` and the XDG one.
fn global_files() -> Vec<PathBuf> {
    if let Some(path) = env_path("GIT_CONFIG_GLOBAL") {
        return vec![path];
    }
    let homes = homes();
    let mut files: Vec<PathBuf> = homes.iter().map(|home| home.join(".gitconfig")).collect();
    match env_path("XDG_CONFIG_HOME") {
        Some(xdg) => files.push(xdg.join("git").join("config")),
        None => files.extend(
            homes
                .iter()
                .map(|home| home.join(".config").join("git").join("config")),
        ),
    }
    files
}

/// The system config files: none with `GIT_CONFIG_NOSYSTEM`, `GIT_CONFIG_SYSTEM` alone when set, else
/// `/etc/gitconfig`, Git for Windows' `%PROGRAMDATA%\Git\config`, and `etc/gitconfig` under the install
/// prefix of the git found on PATH (before and after resolving links).
fn system_files() -> Vec<PathBuf> {
    if std::env::var_os("GIT_CONFIG_NOSYSTEM").is_some() {
        return Vec::new();
    }
    if let Some(path) = env_path("GIT_CONFIG_SYSTEM") {
        return vec![path];
    }
    let mut files = vec![PathBuf::from("/etc/gitconfig")];
    if let Some(data) = env_path("PROGRAMDATA") {
        files.push(data.join("Git").join("config"));
    }
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    let found = std::env::var_os("PATH").and_then(|path| {
        goat2_engine_api::path_env::split_paths(&path)
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    });
    if let Some(git) = found {
        let resolved = std::fs::canonicalize(&git).ok();
        for program in std::iter::once(git).chain(resolved) {
            // bin/git and cmd/git.exe sit one folder below the prefix, mingw64/bin/git.exe two.
            for prefix in program.ancestors().skip(2).take(2) {
                files.push(prefix.join("etc").join("gitconfig"));
            }
        }
    }
    files.dedup();
    files
}
