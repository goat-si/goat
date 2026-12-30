//! How a child is started: its program, arguments and environment, and what a failed start says.

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use tokio::process::Command;

use super::resolve::{resolve_launch, resolve_program, spawn_errno};

/// In a launch command's `env_remove` (see [Launch::remove_env]): a name ending in `*` removes
/// every inherited variable with that prefix, so `*` alone removes the whole inherited
/// environment and the child gets exactly the variables set for it. Registry agents use it to
/// run with the complete environment the registry resolved (v1 AcpRegistrySupport.ts:1739-1743,
/// 1840-1856; final review finding 3).
pub const REMOVE_INHERITED: &str = "*";

/// How to start a child.
#[derive(Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    /// Exact variable names removed from the inherited environment.
    pub env_remove: Vec<OsString>,
    /// Prefixes: inherited variables whose names start with one of these are removed. The empty
    /// prefix removes the whole inherited environment.
    pub env_remove_prefixes: Vec<String>,
    pub env_set: Vec<(OsString, OsString)>,
    /// Added to the host's own priority (higher = lower priority). 10 by default.
    pub nice: i32,
    /// How long `shutdown` and `terminate_group` wait between steps.
    pub kill_grace: Duration,
    /// Memory limit placement (PERF-P1-07): agent sessions ask for their own scope, processes of
    /// a session for its scope; everything else stays where the host is (the default).
    pub memory_limit: goat2_engine_api::agent_memory_limit::MemoryLimit,
}

impl Launch {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env_remove: Vec::new(),
            env_remove_prefixes: Vec::new(),
            env_set: Vec::new(),
            nice: 10,
            kill_grace: Duration::from_secs(2),
            memory_limit: Default::default(),
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Remove these names from the inherited environment: exact names, or prefixes written with a
    /// trailing `*` ([REMOVE_INHERITED] removes everything).
    pub fn remove_env(&mut self, names: impl IntoIterator<Item = String>) {
        for name in names {
            match name.strip_suffix('*') {
                Some(prefix) => self.env_remove_prefixes.push(prefix.to_owned()),
                None => self.env_remove.push(name.into()),
            }
        }
    }

    /// The host's own agent identity and runtime wiring must not leak into an agent child.
    pub fn without_host_identity(mut self) -> Self {
        self.env_remove_prefixes.extend([
            "GOAT_".to_string(),
            "T3CODE_".to_string(),
            "T3_ACP_MCP_".to_string(),
            "GOAT2_GATEWAY_".to_string(),
        ]);
        self.env_remove.extend(
            [
                "CODEX_THREAD_ID",
                "CODEX_SESSION_ID",
                "CODEX_TOOL_CALL_ID",
                "CODEX_INTERNAL_ORIGINATOR_OVERRIDE",
                "ELECTRON_RUN_AS_NODE",
            ]
            .into_iter()
            .chain(
                goat2_engine_api::process::HOST_RUNTIME_ENV_KEYS
                    .iter()
                    .copied(),
            )
            .map(OsString::from),
        );
        self
    }

    /// Removes inherited provider authentication variables except `allow_auth_keys` (Part 9 §3.1).
    pub fn without_unrelated_provider_credentials(mut self, allow_auth_keys: &[&str]) -> Self {
        self.env_remove.extend(
            goat2_engine_api::process::unrelated_provider_auth_env_keys(allow_auth_keys)
                .map(OsString::from),
        );
        self
    }

    /// What a failed spawn says after the program's name: a bare name that the PATH search
    /// finds nowhere names the PATH that was searched (the provider's own PATH, this GOAT
    /// server's PATH, or none). Any other error, including ENOENT from a program that was found
    /// but could not run (a missing interpreter or loader, a folder gone after the check), is
    /// said as is.
    pub fn spawn_error_detail(&self, error: &io::Error) -> String {
        let bare = self.program.components().count() == 1 && !self.program.is_absolute();
        let not_found_on_path = bare
            && error.kind() == io::ErrorKind::NotFound
            && error.raw_os_error().is_some()
            && self
                .resolve_own_program()
                .is_err_and(|lookup| lookup.kind() == io::ErrorKind::NotFound);
        if !not_found_on_path {
            return error.to_string();
        }
        let searched = if self
            .env_set
            .iter()
            .any(|(name, _)| same_env_name(name, "PATH", cfg!(windows)))
        {
            "the provider's PATH setting"
        } else if self.child_path().is_none() {
            "the default PATH /usr/bin:/bin"
        } else {
            "this GOAT server's PATH"
        };
        format!(
            "not found on {searched}; set the provider's binary path to the program's full path ({error})"
        )
    }

    /// The engine's spawn error, `<program>: <detail>`, with a leading home folder of the program
    /// and of the working folder written as `~` (final review 7-1 finding 2; the D2 rule for probe
    /// errors).
    pub fn spawn_error_message(&self, error: &io::Error, homes: &[String]) -> String {
        use crate::probe::support::redact_home;
        let mut detail = self.spawn_error_detail(error);
        if let Some(cwd) = self.cwd.as_ref().map(|cwd| cwd.display().to_string()) {
            detail = detail.replace(&cwd, &redact_home(&cwd, homes));
        }
        let program = redact_home(&self.program.display().to_string(), homes);
        format!("{program}: {detail}")
    }

    /// The `PATH` the child will see: `env_set`'s, else the inherited one unless it is removed
    /// (None: no `PATH`, which `execvp` searches as `/usr/bin:/bin`).
    fn child_path(&self) -> Option<OsString> {
        self.child_var("PATH")
    }

    /// Keep the invocation spelling (including npm shims) until resolve_launch builds argv.
    pub(crate) fn program_candidates(&self) -> impl Iterator<Item = PathBuf> + use<> {
        goat2_engine_api::cli::candidates_with_pathext(
            &self.program,
            self.child_path().as_deref(),
            self.child_var("PATHEXT").as_deref(),
        )
    }

    /// Where this launch's program is, looked up as the child would ([resolve_program]).
    fn resolve_own_program(&self) -> io::Result<PathBuf> {
        resolve_program(
            &self.program,
            self.child_path().as_deref(),
            self.cwd.as_deref(),
        )
    }

    /// Preserve empty PATH and permission diagnostics, without falling back
    /// to executing a file found only in the workspace or a relative folder.
    pub(crate) fn missing_program_message(&self) -> String {
        let error = self
            .resolve_own_program()
            .err()
            .unwrap_or_else(|| io::Error::from_raw_os_error(spawn_errno(false)));
        self.spawn_error_message(&error, &crate::stderr::home_directories())
    }

    /// The value of `name` the child will see (see [Self::child_var_with]).
    fn child_var(&self, name: &str) -> Option<OsString> {
        self.child_var_with(name, cfg!(windows), |name| std::env::var_os(name))
    }

    /// The value of `name` the child will see: `env_set`'s last, else the inherited one unless it
    /// is removed. On Windows names match whatever their case, as in the child's environment block
    /// (fuck-powershell XenvXpathXvs`PATH`casingX).
    pub(super) fn child_var_with(
        &self,
        name: &str,
        windows: bool,
        inherited: impl Fn(&str) -> Option<OsString>,
    ) -> Option<OsString> {
        if let Some((_, value)) = self
            .env_set
            .iter()
            .rev()
            .find(|(set, _)| same_env_name(set, name, windows))
        {
            return Some(value.clone());
        }
        let removed = self
            .env_remove
            .iter()
            .any(|removed| same_env_name(removed, name, windows))
            || self
                .env_remove_prefixes
                .iter()
                .any(|prefix| name.starts_with(prefix.as_str()));
        if removed { None } else { inherited(name) }
    }

    /// The program std is handed and the arguments that go before `args` ([resolve_launch]).
    pub(super) fn program_and_lead_args(&self) -> io::Result<(PathBuf, Vec<OsString>)> {
        resolve_launch(
            &self.program,
            &|name| self.child_var(name),
            self.cwd.as_deref(),
        )
    }

    /// Whether the child gets none of the host's variables: exactly `env_set`, whatever the host
    /// process holds at spawn time ([REMOVE_INHERITED]).
    pub(super) fn inherits_nothing(&self) -> bool {
        self.env_remove_prefixes.iter().any(String::is_empty)
    }

    /// Whether the inherited variable `name` is kept from the child: by prefix, by exact name, as a
    /// host or MCP secret when the host identity is removed, or as host runtime wiring, whose names
    /// match whatever their case. The one rule for the spawn and [Self::child_environment].
    fn removes_inherited(&self, name: &str, windows: bool) -> bool {
        use goat2_engine_api::process::{
            is_host_runtime_env_key, is_host_secret_env_key, is_mcp_auth_env_key,
        };
        let by_prefix = self.env_remove_prefixes.iter().any(|prefix| {
            if windows {
                name.len() >= prefix.len()
                    && name.is_char_boundary(prefix.len())
                    && name[..prefix.len()].eq_ignore_ascii_case(prefix.as_str())
            } else {
                name.starts_with(prefix.as_str())
            }
        });
        let scrub_host_secrets = self
            .env_remove_prefixes
            .iter()
            .any(|prefix| prefix.eq_ignore_ascii_case("GOAT_"));
        let host_runtime =
            is_host_runtime_env_key(name) || name.eq_ignore_ascii_case("ELECTRON_RUN_AS_NODE");
        by_prefix
            || (scrub_host_secrets && (is_host_secret_env_key(name) || is_mcp_auth_env_key(name)))
            || self.env_remove.iter().any(|removed| {
                same_env_name(removed, name, windows)
                    || (host_runtime
                        && removed
                            .to_str()
                            .is_some_and(|key| key.eq_ignore_ascii_case(name)))
            })
    }

    /// Give `command` this launch's environment: the inherited variables that are not removed (none
    /// when nothing is inherited), then `env_set` over them.
    pub(super) fn apply_environment(&self, command: &mut Command) {
        if self.inherits_nothing() {
            command.env_clear();
        } else {
            for (name, _) in std::env::vars_os() {
                if self.removes_inherited(&name.to_string_lossy(), cfg!(windows)) {
                    command.env_remove(&name);
                }
            }
        }
        for name in &self.env_remove {
            command.env_remove(name);
        }
        for (name, value) in &self.env_set {
            command.env(name, value);
        }
    }

    /// The environment the child gets, as `spawn` builds it now: the inherited variables that
    /// are not removed (none when everything is), then `env_set` over them. Variables that are
    /// not UTF-8 are left out. On Windows a name is one variable whatever its case, so a set
    /// `PATH` replaces an inherited `Path` instead of sitting beside it (fuck-powershell
    /// XenvXpathXvs`PATH`casingX).
    pub fn child_environment(&self) -> Vec<(String, String)> {
        self.child_environment_from(std::env::vars_os(), cfg!(windows))
    }

    pub(super) fn child_environment_from(
        &self,
        inherited: impl Iterator<Item = (OsString, OsString)>,
        windows: bool,
    ) -> Vec<(String, String)> {
        let mut vars: Vec<(String, String)> = Vec::new();
        if !self.inherits_nothing() {
            for (name, value) in inherited {
                let (Ok(name), Ok(value)) = (name.into_string(), value.into_string()) else {
                    continue;
                };
                if !self.removes_inherited(&name, windows) {
                    vars.push((name, value));
                }
            }
        }
        for (name, value) in &self.env_set {
            if let (Some(name), Some(value)) = (name.to_str(), value.to_str()) {
                vars.retain(|(n, _)| !same_env_name(n.as_ref(), name, windows));
                vars.push((name.to_owned(), value.to_owned()));
            }
        }
        vars
    }
}

/// Names only: `env_set` carries credentials (`XAI_API_KEY`, Gemini keys), as round 7 part 5a.6
/// redacted `LaunchCommand` and `AgentEnv`.
impl std::fmt::Debug for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&OsString> = self.env_set.iter().map(|(name, _)| name).collect();
        f.debug_struct("Launch")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("cwd", &self.cwd)
            .field("env_remove", &self.env_remove)
            .field("env_remove_prefixes", &self.env_remove_prefixes)
            .field("env_set_names", &names)
            .field("nice", &self.nice)
            .field("kill_grace", &self.kill_grace)
            .finish()
    }
}

/// Whether two environment names are one variable: case-insensitively on Windows.
pub(crate) fn same_env_name(name: &std::ffi::OsStr, other: &str, windows: bool) -> bool {
    if windows {
        name.to_str().is_some_and(|n| n.eq_ignore_ascii_case(other))
    } else {
        name == other
    }
}
