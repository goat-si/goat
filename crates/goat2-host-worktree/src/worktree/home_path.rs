//! `~` in a folder a caller wrote, read on this host.

use std::path::{Path, PathBuf};

/// v1 `expandHomePath` (provider-core pathExpansion.ts:4-11, os-jank.ts:159-168): `~`, `~/x` and
/// `~\x` start at THIS host's home (`HOME`, else `USERPROFILE`), because "spawned processes lack
/// shell expansion and would treat literal ~/ paths as relative". A remote launch is created, and so
/// expanded, on the host that runs it, never with the sender's home. Whitespace around a `~` value is
/// dropped (v1 trims); any other value, or any value when no home is known, is returned as written.
pub fn expand_home_path(raw: &str) -> PathBuf {
    expand_with_home(raw, host_home().as_deref())
}

/// THIS host's home (v1 `os.homedir()`): `HOME`, else `USERPROFILE` (Windows, where `HOME` is
/// usually unset), or `None` when neither is set.
pub fn host_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|h| !h.is_empty()))
        .map(PathBuf::from)
}

/// [expand_home_path] for the folder a new thread's engine runs in, set once as the thread is
/// created (a write at creation; reads go through `ThreadCard::resolved_cwd`). A home that is not
/// UTF-8 leaves the value as written.
pub fn expand_engine_folder(config: &mut goat2_contracts::EngineConfig) {
    if let Some(folder) = expand_home_path(&config.cwd).to_str() {
        config.cwd = folder.to_owned();
    }
}

fn expand_with_home(raw: &str, home: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim();
    let rest = if trimmed == "~" {
        Some("")
    } else {
        trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
    };
    match (rest, home) {
        (Some(rest), Some(home)) => match rest.trim_start_matches(['/', '\\']) {
            "" => home.to_path_buf(),
            rest => home.join(rest),
        },
        _ => PathBuf::from(raw),
    }
}

#[cfg(test)]
mod tests {
    use super::expand_with_home;
    use std::path::{Path, PathBuf};

    // goat2_engine_spawn_path: cc-09's task.create cwd "~/Developer/goat2_review" reached a Mac host's
    // engine spawn literally and failed as "spawn codex: No such file or directory".
    #[test]
    fn tilde_paths_start_at_this_hosts_home_and_others_stay_as_written() {
        let home = Path::new("/Users/jun");
        let at = |raw: &str| expand_with_home(raw, Some(home));
        assert_eq!(at("~"), home);
        assert_eq!(
            at(" ~/Developer/goat2_review "),
            home.join("Developer/goat2_review")
        );
        assert_eq!(at("~\\x"), home.join("x"));
        assert_eq!(at("~//x"), home.join("x"));
        for kept in ["/work", "relative/repo", "~other/x", "", "   "] {
            assert_eq!(at(kept), PathBuf::from(kept), "{kept:?}");
        }
        assert_eq!(expand_with_home("~/x", None), PathBuf::from("~/x"));
    }
}
