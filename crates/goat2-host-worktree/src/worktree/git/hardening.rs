//! The hardening profile and baseline process environment for [`super::Git`].

/// v1 `REPOSITORY_SELECTORS` (`VcsProcess.ts:159-167`): inherited selectors such as a hook's
/// `GIT_DIR` are unset so git finds the repository from the working directory.
pub(super) const REPOSITORY_SELECTORS: [&str; 7] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_QUARANTINE_PATH",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// v1 `SERVER_GIT_CONFIG` (`VcsProcess.ts:145-149`) plus transport defense-in-depth (matching
/// `projects/clone.rs`): no auto maintenance from GOAT's own git calls, bare repositories only
/// when named explicitly, and `ext::`/`fd::` transport helpers disabled even if enabled globally.
pub(super) const SERVER_GIT_CONFIG: [(&str, &str); 5] = [
    ("safe.bareRepository", "explicit"),
    ("maintenance.auto", "false"),
    ("gc.auto", "0"),
    ("protocol.ext.allow", "never"),
    ("protocol.fd.allow", "never"),
];

/// Inherited Git config and proxy variables stripped when `GitOptions::isolate_git_config` is set.
pub(super) const ISOLATE_GIT_CONFIG_REMOVE_ENV: [&str; 11] = [
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "no_proxy",
];

/// v1 `STATUS_UPSTREAM_REFRESH_ENV` (`statusRefreshEnvironment.ts:1-7`): a fetch or git command
/// never waits for a credential prompt or interactive editor nobody can answer.
pub const NON_INTERACTIVE_ENV: [(&str, &str); 6] = [
    ("GCM_INTERACTIVE", "never"),
    ("GIT_ASKPASS", ""),
    ("GIT_EDITOR", "true"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("SSH_ASKPASS", ""),
    ("SSH_ASKPASS_REQUIRE", "never"),
];

/// A fixed profile for a runner that must not run anything a repository configures: `-c`
/// settings put before every command's own arguments, variables removed from git's environment,
/// and variables set after the caller's own (`GitOptions::env`), so a call site cannot undo them.
#[derive(Default)]
pub struct GitHardening {
    pub config_args: Vec<String>,
    pub env_remove: Vec<&'static str>,
    pub env: Vec<(String, String)>,
    /// Kept for as long as a runner with this profile exists (an empty hooks folder on Windows).
    pub keep: Option<Box<dyn std::any::Any + Send + Sync>>,
}

impl std::fmt::Debug for GitHardening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitHardening")
            .field("config_args", &self.config_args)
            .field("env_remove", &self.env_remove)
            .field(
                "env_keys",
                &self.env.iter().map(|(k, _)| k).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

/// Returns the explicit `GIT_DIR` value when `cwd` matches a runner's scoped `bare_root`.
/// Commands targeting any other folder (such as a linked worktree checkout) never inherit it.
pub(super) fn bare_git_dir_for(
    bare_root: Option<&std::path::Path>,
    cwd: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let bare = bare_root?;
    let matches = bare == cwd
        || match (std::fs::canonicalize(bare), std::fs::canonicalize(cwd)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
    matches.then(|| goat2_engine_api::verbatim::plain_path(bare).into_owned())
}

/// Predicate shared by `apply_host_env_scrub` across all platforms (R5 P2-2).
pub(super) fn should_scrub_host_env_key(name: &str) -> bool {
    goat2_engine_api::process::is_child_tool_scrubbed_env_key(name)
}

/// Predicate shared by `apply_isolated_env_scrub` across all platforms (R5 P2-2).
pub(super) fn should_scrub_isolated_env_key(name: &str) -> bool {
    ISOLATE_GIT_CONFIG_REMOVE_ENV
        .iter()
        .any(|bad| bad.eq_ignore_ascii_case(name))
        || should_scrub_host_env_key(name)
        || name.starts_with("GIT_CONFIG_KEY_")
        || name.starts_with("GIT_CONFIG_VALUE_")
}

/// Removes GOAT host-runtime identity, internal secret, provider/MCP/VCS credential, and Electron
/// runtime-selector environment variables across all platforms (R4 P1-4).
pub(super) fn apply_host_env_scrub(cmd: &mut std::process::Command) {
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if should_scrub_host_env_key(&text) {
            cmd.env_remove(&name);
        }
    }
}

/// Removes Git config override vars, proxy vars, and GOAT host-runtime identity/secret vars on
/// isolated Git runs across all platforms (including non-Unix managed bootstrap fallback, R4 P1-4).
pub(super) fn apply_isolated_env_scrub(cmd: &mut std::process::Command) {
    for name in ISOLATE_GIT_CONFIG_REMOVE_ENV {
        cmd.env_remove(name);
    }
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if should_scrub_isolated_env_key(&text) {
            cmd.env_remove(&name);
        }
    }
}

#[cfg(test)]
mod portable_tests {
    use super::*;

    #[test]
    fn non_unix_and_isolated_git_scrub_predicates_strip_host_identity_and_git_overrides() {
        assert!(!should_scrub_host_env_key("PATH"));
        assert!(!should_scrub_isolated_env_key("PATH"));
        for host_key in [
            "GOAT2_HOST_TOKEN",
            "GOAT2_DATA_DIR",
            "GOAT2_HOME",
            "GOAT_MCP_TOKEN",
            "ELECTRON_RUN_AS_NODE",
            "ANTHROPIC_API_KEY",
            "GH_TOKEN",
        ] {
            assert!(
                should_scrub_host_env_key(host_key),
                "{host_key} must be scrubbed by non-Unix host scrub"
            );
            assert!(
                should_scrub_isolated_env_key(host_key),
                "{host_key} must be scrubbed by isolated Git scrub"
            );
        }
        for git_key in [
            "GIT_CONFIG",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "HTTPS_PROXY",
            "HTTP_PROXY",
        ] {
            assert!(
                should_scrub_isolated_env_key(git_key),
                "{git_key} must be scrubbed by isolated Git scrub"
            );
        }
    }
}
