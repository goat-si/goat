//! Whether the Cursor program is the unified Grok Build binary that `grok` on this machine runs.
//!
//! The unified Grok Build installer links `grok`, `cursor-agent` and `agent` to one `agent-host`
//! binary. [crate::probe] asks here only after the program's `--version` already said Grok, so a
//! standalone Cursor CLI never reaches this module. The answer comes from goat2-engine-acp's
//! deduplication (`grok_probe_diag`): canonical path plus SHA-256 of the Cursor program and of every
//! `grok` on the child's PATH, `~/.grok/bin` and `~/.local/bin`. Nothing found here is executed.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_engine_acp::agents::grok_probe_diag::{
    GrokBinaryCandidate, deduplicate_grok_candidates, discover_grok_candidates,
};
use goat2_engine_sdk::process::{Launch, resolve_program};

/// Hashing reads whole binaries (the unified one is large); past this the probe keeps its plain
/// Grok message.
const HASH_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether `program` (a bare name is looked up on `path_env`, as the child would; on Windows it is
/// left as it is and so never matches) is one binary with a `grok` found on `path_env` or under
/// `home`, by canonical path or SHA-256.
pub fn shares_grok_build_binary(
    program: &Path,
    path_env: Option<&OsStr>,
    home: Option<&Path>,
) -> bool {
    let Ok(program) = resolve_program(program, path_env, None) else {
        return false;
    };
    let mut candidates = vec![GrokBinaryCandidate {
        alias: "cursor-agent".to_owned(),
        path: program,
        search_rank: 0,
        version_output: None,
    }];
    candidates.extend(
        discover_grok_candidates(path_env.and_then(OsStr::to_str), home)
            .into_iter()
            .filter(|candidate| candidate.alias == "grok")
            .map(|candidate| GrokBinaryCandidate {
                search_rank: candidate.search_rank + 1,
                ..candidate
            }),
    );
    if candidates.len() < 2 {
        return false;
    }
    deduplicate_grok_candidates(candidates)
        .runtimes
        .iter()
        .any(|runtime| {
            runtime.aliases.iter().any(|alias| alias == "cursor-agent")
                && runtime.aliases.iter().any(|alias| alias == "grok")
        })
}

/// [shares_grok_build_binary] for a probe command: its program, and the `PATH` and `HOME` (else
/// `USERPROFILE`) the child sees. False when hashing runs past [HASH_TIMEOUT].
pub(crate) async fn launch_shares_grok_build_binary(launch: &Launch) -> bool {
    let program = launch.program.clone();
    let path_env = child_var(launch, "PATH");
    let home = child_var(launch, "HOME")
        .or_else(|| child_var(launch, "USERPROFILE"))
        .map(PathBuf::from);
    let check = tokio::task::spawn_blocking(move || {
        shares_grok_build_binary(&program, path_env.as_deref(), home.as_deref())
    });
    matches!(
        tokio::time::timeout(HASH_TIMEOUT, check).await,
        Ok(Ok(true))
    )
}

/// The value of `name` the child sees: the launch's own (last) value, else the host's unless the
/// launch removes it. Names match whatever their case on Windows.
pub(crate) fn child_var(launch: &Launch, name: &str) -> Option<OsString> {
    let same = |other: &OsStr| {
        if cfg!(windows) {
            other.to_str().is_some_and(|o| o.eq_ignore_ascii_case(name))
        } else {
            other == name
        }
    };
    if let Some((_, value)) = launch.env_set.iter().rev().find(|(set, _)| same(set)) {
        return Some(value.clone());
    }
    let removed = launch.env_remove.iter().any(|removed| same(removed))
        || launch
            .env_remove_prefixes
            .iter()
            .any(|prefix| name.starts_with(prefix.as_str()));
    if removed {
        None
    } else {
        std::env::var_os(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_byte_identical_grok_is_the_same_binary_and_another_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let other = dir.path().join("other");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let cursor = dir.path().join("cursor-agent");
        std::fs::write(&cursor, b"unified agent-host").unwrap();
        std::fs::write(bin.join("grok"), b"unified agent-host").unwrap();
        std::fs::write(other.join("grok"), b"a different grok").unwrap();
        let home = dir.path().join("home");

        assert!(shares_grok_build_binary(
            &cursor,
            Some(bin.as_os_str()),
            Some(&home)
        ));
        assert!(!shares_grok_build_binary(
            &cursor,
            Some(other.as_os_str()),
            Some(&home)
        ));
        // No grok anywhere, or a program that does not exist.
        assert!(!shares_grok_build_binary(&cursor, None, Some(&home)));
        assert!(!shares_grok_build_binary(
            &dir.path().join("missing"),
            Some(bin.as_os_str()),
            Some(&home)
        ));
    }

    #[test]
    fn grok_under_home_counts_like_grok_on_path() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let grok_bin = home.join(".grok").join("bin");
        std::fs::create_dir_all(&grok_bin).unwrap();
        let cursor = dir.path().join("cursor-agent");
        std::fs::write(&cursor, b"unified agent-host").unwrap();
        std::fs::write(grok_bin.join("grok"), b"unified agent-host").unwrap();
        assert!(shares_grok_build_binary(&cursor, None, Some(&home)));
    }

    #[test]
    fn the_child_environment_decides_path_and_home() {
        let mut set = Launch::new("cursor-agent");
        set.env_set.push(("PATH".into(), "/first".into()));
        set.env_set.push(("PATH".into(), "/last".into()));
        assert_eq!(child_var(&set, "PATH"), Some(OsString::from("/last")));
        set.env_remove.push("GOAT2_TEST_UNSET_VAR".into());
        assert_eq!(child_var(&set, "GOAT2_TEST_UNSET_VAR"), None);
        set.env_remove_prefixes.push("GOAT2_TEST_".into());
        assert_eq!(child_var(&set, "GOAT2_TEST_OTHER"), None);
    }
}
