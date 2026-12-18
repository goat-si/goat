//! The config files hashed into the revision fingerprint (revision_probe.rs). They are hashed as
//! bytes and never parsed, so whatever git makes of them, a change to any of them changes the hash:
//!
//! - the repository's `config` and `config.worktree`, where a branch's upstream is set (`git branch -u`,
//!   `git push -u`, `git config`); one with an `include` or `includeIf` section makes the hash give up, so
//!   git runs for that repository every time, as before;
//! - the global and system config files git may read, every candidate whether or not git reads it
//!   (hashing a file git ignores only costs a read). Their includes are not followed: what an included
//!   global or system file sets is seen when the kept answer expires ([super::MAX_AGE]).

use std::path::{Path, PathBuf};

use super::Reader;

/// Hashes the config sources of the repository whose common folder is `common_dir`. None when the hash
/// must give up.
pub(super) fn hash_sources(reader: &mut Reader, common_dir: &Path, git_dir: &Path) -> Option<()> {
    for (label, path) in [
        (&b"config"[..], common_dir.join("config")),
        (&b"config-worktree"[..], git_dir.join("config.worktree")),
    ] {
        if let Some(text) = reader.config_file(label, &path)?
            && names_an_include_or_ref_storage(&text)
        {
            return None;
        }
    }
    for path in global_files()?.into_iter().chain(system_files()?) {
        reader.config_file(b"config-outside", &path)?;
    }
    Some(())
}

/// Whether a repository config has an `include`/`includeIf` section or names `refStorage`, read loosely
/// (case, blanks and a leading byte order mark do not matter), so anything that might be one counts.
fn names_an_include_or_ref_storage(text: &[u8]) -> bool {
    let squeezed: String = String::from_utf8_lossy(text)
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    squeezed.contains("[include") || squeezed.contains("refstorage")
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

/// An absolute file named by `name` (git reads only it), Some(None) when unset, None when it is relative
/// (git takes it from its own working folder; not followed).
fn override_file(name: &str) -> Option<Option<PathBuf>> {
    match env_path(name) {
        Some(path) if path.is_absolute() => Some(Some(path)),
        Some(_) => None,
        None => Some(None),
    }
}

/// `GIT_CONFIG_GLOBAL` when set, else `~/.gitconfig` and the XDG config for every home candidate.
fn global_files() -> Option<Vec<PathBuf>> {
    if let Some(path) = override_file("GIT_CONFIG_GLOBAL")? {
        return Some(vec![path]);
    }
    let homes = homes();
    let mut files: Vec<PathBuf> = homes.iter().map(|home| home.join(".gitconfig")).collect();
    if let Some(xdg) = env_path("XDG_CONFIG_HOME") {
        files.push(xdg.join("git").join("config"));
    }
    files.extend(
        homes
            .iter()
            .map(|home| home.join(".config").join("git").join("config")),
    );
    Some(files)
}

/// `GIT_CONFIG_SYSTEM` when set, `/etc/gitconfig`, Git for Windows' `%PROGRAMDATA%\Git\config`, and
/// `etc/gitconfig` under the install prefix of the git found on PATH (before and after resolving links).
/// None of them when `GIT_CONFIG_NOSYSTEM` is plainly true; any other value hashes them all (a file git
/// skips only costs a read).
fn system_files() -> Option<Vec<PathBuf>> {
    let no_system = std::env::var("GIT_CONFIG_NOSYSTEM").is_ok_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    });
    if no_system {
        return Some(Vec::new());
    }
    let mut files: Vec<PathBuf> = override_file("GIT_CONFIG_SYSTEM")?.into_iter().collect();
    files.push(PathBuf::from("/etc/gitconfig"));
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
    Some(files)
}

#[cfg(test)]
pub(crate) fn include_or_ref_storage(text: &[u8]) -> bool {
    names_an_include_or_ref_storage(text)
}
