//! Candidate selection for provider CLIs. The caller owns the startup boundary:
//! never advance after a sensitive write, an accepted request or an auth failure.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Use when the child inherits PATHEXT unchanged.
pub fn candidates(
    program: &Path,
    child_path: Option<&OsStr>,
) -> impl Iterator<Item = PathBuf> + use<> {
    candidates_with_pathext(program, child_path, std::env::var_os("PATHEXT").as_deref())
}

/// Keep the spelling used to invoke each CLI. Canonicalization is only for
/// deduplication (multi-call binaries can dispatch by argv[0]). An explicit
/// path is always a singleton. A miss must never re-enter execvp through a
/// relative or empty PATH component. Preserve Windows vendor lookup for
/// supported names only, when standard search directories are absolute.
pub fn candidates_with_pathext(
    program: &Path,
    child_path: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> impl Iterator<Item = PathBuf> + use<> {
    let mut found = paths(program, child_path, pathext);
    let first = found.next().or_else(|| {
        let explicit = program.file_name() != Some(program.as_os_str());
        let vendor = cfg!(windows)
            && program
                .to_str()
                .is_some_and(crate::windows_installs::has_install)
            && child_path
                .is_none_or(|path| crate::path_env::split_paths(path).all(|dir| dir.is_absolute()));
        (explicit || vendor).then(|| program.to_owned())
    });
    first.into_iter().chain(found)
}

#[cfg(not(windows))]
fn paths(
    program: &Path,
    path: Option<&OsStr>,
    _: Option<&OsStr>,
) -> impl Iterator<Item = PathBuf> + use<> {
    crate::path_env::candidate_iter(program, path)
}

#[cfg(windows)]
fn paths(
    program: &Path,
    path: Option<&OsStr>,
    pathext: Option<&OsStr>,
) -> impl Iterator<Item = PathBuf> + use<> {
    crate::windows_shim::candidates_on_host(program, path, pathext).into_iter()
}

/// Remove inherited and instance credentials from disposable version checks.
/// The selected process gets its original environment, never the trial copy.
pub fn scrub_probe_credentials(set: &mut Vec<(OsString, OsString)>, removed: &mut Vec<OsString>) {
    let sensitive = |key: &OsStr| {
        let name = key.to_string_lossy();
        crate::process::is_child_tool_scrubbed_env_key(&name)
            || goat2_secret_redaction::is_secret_name(&name)
            || name.eq_ignore_ascii_case("OPENCODE_CONFIG_CONTENT")
            || name.eq_ignore_ascii_case("GROK_AUTH")
    };
    set.retain(|(key, _)| !sensitive(key));
    removed.extend(
        std::env::vars_os()
            .map(|(key, _)| key)
            .filter(|key| sensitive(key)),
    );
}

/// Only recognized startup messages can cross the provider boundary. Never
/// include arbitrary package names, local paths, stack frames or pasted input.
pub fn node_startup_cause(stderr: &str) -> Option<String> {
    const CAUSES: &[&str] = &[
        "env: node: No such file or directory",
        "Error: Missing optional dependency",
        "Error: Cannot find module",
        "Error: Cannot find package",
        "Error [ERR_MODULE_NOT_FOUND]: Cannot find package",
        "Error [ERR_MODULE_NOT_FOUND]: Cannot find module",
        "Error [ERR_REQUIRE_ESM]: require() of ES Module",
        "Error: Cannot find native binding",
        "SyntaxError: Cannot use import statement outside a module",
    ];
    stderr.lines().rev().find_map(|line| {
        let line = line.trim();
        CAUSES
            .iter()
            .find(|cause| {
                line.strip_prefix(**cause)
                    .is_some_and(|tail| tail.is_empty() || tail.starts_with([' ', '.', ':']))
            })
            .map(|cause| (*cause).to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trial_environment_removes_instance_credentials() {
        let mut set = [
            "PATH",
            "PATHEXT",
            "OPENCODE_CONFIG_CONTENT",
            "ANTHROPIC_API_KEY",
            "MUSE_API_KEY",
            "GOAT2_HOST_TOKEN",
            "CUSTOM_SECRET",
        ]
        .map(|key| (OsString::from(key), OsString::new()))
        .to_vec();
        scrub_probe_credentials(&mut set, &mut Vec::new());
        assert_eq!(
            set.into_iter().map(|(k, _)| k).collect::<Vec<_>>(),
            ["PATH", "PATHEXT"]
        );
    }

    #[test]
    fn node_cause_is_fixed_even_with_private_suffixes() {
        for cause in [
            "Error: Missing optional dependency",
            "Error: Cannot find module",
            "Error [ERR_MODULE_NOT_FOUND]: Cannot find package",
        ] {
            let input =
                format!("prompt\n{cause} 'private-value' prompt\n    at main\nNode.js v26.1.0");
            assert_eq!(node_startup_cause(&input).as_deref(), Some(cause));
        }
        for input in [
            "Error: arbitrary input",
            "Error: auth.json",
            "Node.js v26.1.0",
        ] {
            assert_eq!(node_startup_cause(input), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn cli_path_keeps_invocation_name_and_explicit_pins() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for (name, target) in [
            ("a", "missing"),
            ("b", "/bin/sh"),
            ("c", "/bin/sh"),
            ("d", "/bin/ls"),
        ] {
            std::fs::create_dir(root.join(name)).unwrap();
            symlink(target, root.join(name).join("pi")).unwrap();
        }
        let path = std::env::join_paths(["a", "b", "c", "d"].map(|d| root.join(d))).unwrap();
        let all = |program: &Path| candidates(program, Some(&path)).collect::<Vec<_>>();
        assert_eq!(all(Path::new("pi")), [root.join("b/pi"), root.join("d/pi")]);
        for pin in [root.join("a/pi"), root.join("b/pi"), PathBuf::from("./pi")] {
            assert_eq!(all(&pin), [pin]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn bare_miss_cannot_restart_an_unsafe_search() {
        let mut found = candidates(Path::new("goat-shadow"), Some(".::relative".as_ref()));
        assert_eq!(found.next(), None);
    }
}
