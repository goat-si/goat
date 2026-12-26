//! The program, arguments and environment of a `cursor-agent` process.
//!
//! [base_launch] is shared by every process this driver starts (a turn, `create-chat`, `status`,
//! `--list-models`, `login`, `logout`): the instance's binary (default [DEFAULT_PROGRAM], looked up on
//! the child's PATH), its launch arguments first, its environment, never the host's own identity
//! (`GOAT_*`, host runtime variables), and `NO_COLOR=1` so text output parses without ANSI codes.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use goat2_contracts::RuntimeMode;
use goat2_engine_api::{LaunchSpec, ProviderTarget, SessionSpec};
use goat2_engine_sdk::process::Launch;

/// The CLI's own name. The installer links both `cursor-agent` and `agent` to one program; GOAT uses
/// `cursor-agent`, which no other tool on PATH is likely to claim (Cursor's worker reference).
pub const DEFAULT_PROGRAM: &str = "cursor-agent";

/// The program an instance runs: its configured binary, else [DEFAULT_PROGRAM].
pub fn program(launch: Option<&LaunchSpec>) -> PathBuf {
    launch
        .and_then(|launch| launch.binary.clone())
        .unwrap_or_else(|| PathBuf::from(DEFAULT_PROGRAM))
}

/// A launch of the instance's program with its launch arguments and environment, in `cwd` when set.
/// Callers append their own arguments with [Launch::arg].
pub fn base_launch(launch: Option<&LaunchSpec>, cwd: Option<&Path>) -> Launch {
    let mut base = Launch::new(program(launch))
        .without_host_identity()
        .without_unrelated_provider_credentials(&["CURSOR_API_KEY", "CURSOR_AUTH_TOKEN"]);
    if let Some(launch) = launch {
        base.args.extend(launch.args.iter().map(OsString::from));
        base.env_set.extend(
            launch
                .env
                .iter()
                .map(|(key, value)| (OsString::from(key), OsString::from(value))),
        );
    }
    base.env_remove
        .extend(windows_shell_env(launch).into_iter().map(OsString::from));
    base.env_set.push(("NO_COLOR".into(), "1".into()));
    base.cwd = cwd.map(Path::to_path_buf);
    base
}

/// Git Bash's own variables, which a host started from it hands on: with them cursor-agent takes the
/// machine for a POSIX shell and runs its commands through Git's bash. `shell` is the inherited
/// `SHELL`, removed only when it names Git's bash (another `SHELL` is the person's choice).
pub fn git_bash_env(shell: Option<&str>) -> Vec<&'static str> {
    let mut names = vec!["MSYSTEM", "EXEPATH"];
    let git_bash = shell.is_some_and(|shell| {
        let shell = shell.trim().to_ascii_lowercase();
        shell
            .strip_suffix("bash.exe")
            .is_some_and(|folder| folder.contains("git"))
    });
    if git_bash {
        names.push("SHELL");
    }
    names
}

/// [git_bash_env] of this process on Windows, nothing elsewhere. What the instance sets itself stays.
pub fn windows_shell_env(launch: Option<&LaunchSpec>) -> Vec<&'static str> {
    if !cfg!(windows) {
        return Vec::new();
    }
    git_bash_env(std::env::var("SHELL").ok().as_deref())
        .into_iter()
        .filter(|name| {
            !launch.is_some_and(|launch| {
                launch
                    .env
                    .keys()
                    .any(|set| goat2_engine_api::process::env_name_matches(set, name))
            })
        })
        .collect()
}

/// The subcommand that serves ACP.
const ACP: &str = "acp";
const NO_UPDATE_FLAG: &str = "--disable-auto-update";
const TRUST_FLAG: &str = "--trust";
/// Flags that trust the workspace already (`--yolo` and `-f` also approve commands).
const TRUSTING_FLAGS: [&str; 4] = [TRUST_FLAG, "--yolo", "--force", "-f"];
/// Global flags that take the next argument as their value (`cursor-agent --help`, 2026.12.23).
const VALUE_FLAGS: [&str; 16] = [
    "--api-key",
    "--api-key-file",
    "-H",
    "--header",
    "-e",
    "--endpoint",
    "--output-format",
    "--mode",
    "--resume",
    "--model",
    "--sandbox",
    "--workspace",
    "--add-dir",
    "--plugin-dir",
    "--worktree",
    "--worktree-base",
];

/// The arguments of an ACP session: the instance's launch arguments first, then the flags GOAT adds,
/// then `acp`. Launch arguments that name the subcommand themselves keep it, with what follows it.
pub fn acp_args(instance: &[String], trust: bool) -> Vec<String> {
    let subcommand = (0..instance.len()).find(|&at| {
        instance[at] == ACP && (at == 0 || !VALUE_FLAGS.contains(&instance[at - 1].as_str()))
    });
    let (before, after) = instance.split_at(subcommand.unwrap_or(instance.len()));
    let has = |flags: &[&str]| before.iter().any(|arg| flags.contains(&arg.as_str()));
    let mut args = before.to_vec();
    if !has(&[NO_UPDATE_FLAG]) {
        args.push(NO_UPDATE_FLAG.into());
    }
    if trust && !has(&TRUSTING_FLAGS) {
        args.push(TRUST_FLAG.into());
    }
    if after.is_empty() {
        args.push(ACP.into());
    }
    args.extend_from_slice(after);
    args
}

/// The name of the empty folder the shared driver makes for one text generation answer
/// (`goat2-acp-text-<token>` in the temp folder), when `cwd` is one.
pub(crate) fn one_answer_token(cwd: &Path) -> Option<uuid::Uuid> {
    let token = cwd.file_name()?.to_str()?.strip_prefix("goat2-acp-text-")?;
    (cwd.parent() == Some(std::env::temp_dir().as_path()))
        .then(|| token.parse().ok())
        .flatten()
}

/// Whether GOAT may tell Cursor to trust the session's folder (`--trust`). cursor-agent refuses
/// `session/new` in a folder nobody trusted, and trusting it loads the project's own `.cursor` settings
/// and hooks (its MCP servers keep their own approval). Full access is the person's word that the
/// agent may run anything there; the other modes leave the question to Cursor and the person, who can
/// also put `--trust` in the instance's launch arguments. GOAT's own empty one-answer folder holds
/// nothing to distrust.
pub fn trusts_workspace(spec: &SessionSpec) -> bool {
    let cwd = Path::new(&spec.engine.cwd);
    spec.engine.runtime_mode == RuntimeMode::FullAccess
        || (spec.mcp.url.is_empty()
            && one_answer_token(cwd).is_some()
            && std::fs::symlink_metadata(cwd).is_ok_and(|meta| meta.is_dir())
            && std::fs::read_dir(cwd).is_ok_and(|mut entries| entries.next().is_none()))
}

/// Whether the installed CLI takes `--trust`. An older one ends at once with `unknown option
/// '--trust'`; the session is then started again without it.
#[derive(Debug, Default)]
pub struct TrustSupport {
    /// Programs that refused the flag, shared by every session of the factory. Only a start that
    /// cannot be repeated (a one-answer session) relies on it: the CLI may have been updated since.
    refused: Arc<Mutex<HashSet<PathBuf>>>,
    /// The program this session launched with the flag.
    launched: Mutex<Option<PathBuf>>,
    /// The launch before this one was refused for the flag.
    retry: AtomicBool,
    /// An agent was launched and no session of it has opened yet.
    starting: AtomicBool,
}

impl TrustSupport {
    /// The same record of programs for another session.
    pub(crate) fn for_session(&self) -> Self {
        Self {
            refused: Arc::clone(&self.refused),
            ..Self::default()
        }
    }

    fn refused(&self) -> std::sync::MutexGuard<'_, HashSet<PathBuf>> {
        self.refused.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Take `--trust` out of `args` where the CLI is known not to have it. `one_try`: this start is not
    /// repeated when it fails.
    pub(crate) fn settle(&self, program: &Path, args: &mut Vec<String>, one_try: bool) {
        self.starting.store(true, Ordering::SeqCst);
        let retry = self.retry.swap(false, Ordering::SeqCst);
        let known = one_try && self.refused().contains(program);
        if retry || known {
            args.retain(|arg| arg != TRUST_FLAG);
        }
        *self.launched.lock().unwrap_or_else(PoisonError::into_inner) = args
            .iter()
            .any(|arg| arg == TRUST_FLAG)
            .then(|| program.to_owned());
    }

    /// Read one stderr line of the agent.
    pub(crate) fn stderr_line(&self, line: &str) {
        if !line.contains("unknown option '--trust'") {
            return;
        }
        let launched = self.launched.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(program) = launched.as_ref() {
            self.refused().insert(program.clone());
            self.retry.store(true, Ordering::SeqCst);
        }
    }

    /// Whether a start that fails may be repeated, asked by the driver before the first launch. While
    /// an agent runs the answer is no: the driver would otherwise also take it as leave to open an
    /// empty session in place of one the agent has lost.
    pub(crate) fn may_start_again(&self) -> bool {
        !self.starting.load(Ordering::SeqCst)
    }

    /// A session opened: a CLI that took the flag has it.
    pub(crate) fn opened(&self) {
        self.starting.store(false, Ordering::SeqCst);
        let launched = self.launched.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(program) = launched.as_ref() {
            self.refused().remove(program);
        }
    }
}

/// Where the CLI of one instance keeps its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorDirs {
    /// Its config folder, with the ACP sessions (`acp-sessions/<id>`).
    pub config: PathBuf,
    /// Its data folder, with each project's transcripts (`projects/<slug>/agent-transcripts`).
    pub data: PathBuf,
}

/// The folders cursor-agent resolves for `target` (checked on 2026.12.23): `CURSOR_CONFIG_DIR`, else
/// `cursor` in `XDG_CONFIG_HOME`, else `~/.cursor`; and `CURSOR_DATA_DIR`, else `~/.cursor`. An instance
/// with its own home has its config folder there. None when they cannot be told. Creates nothing.
pub fn cursor_dirs(target: Option<&ProviderTarget>) -> Option<CursorDirs> {
    let env = target
        .and_then(|target| target.launch.as_ref())
        .map(|launch| &launch.env);
    let var = |name: &str| {
        env.and_then(|env| {
            env.iter()
                .find(|(set, _)| goat2_engine_api::process::env_name_matches(set, name))
                .map(|(_, value)| value.clone())
        })
        .or_else(|| std::env::var(name).ok())
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from)
    };
    let home = || var(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let config = match target.and_then(|target| target.home.as_ref()) {
        Some(home) => home.join("cursor"),
        None => var("CURSOR_CONFIG_DIR")
            .or_else(|| var("XDG_CONFIG_HOME").map(|dir| dir.join("cursor")))
            .or_else(|| home().map(|dir| dir.join(".cursor")))?,
    };
    let data = var("CURSOR_DATA_DIR").or_else(|| home().map(|dir| dir.join(".cursor")))?;
    (config.is_absolute() && data.is_absolute()).then_some(CursorDirs { config, data })
}

/// The folder name of a project's files in `<data>/projects` (`workspace-paths.js`): every run of
/// characters other than ASCII letters and digits is one `-`, none at either end.
pub(crate) fn project_slug(workspace: &Path) -> Option<String> {
    let slug = workspace
        .to_str()?
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    (!slug.is_empty()).then_some(slug)
}

/// The private Cursor config folder of an instance with its own home (`<home>/cursor`, created mode
/// 0700; a symlink is refused), or None for an instance without one, which keeps the person's own
/// Cursor config and sign-in. Sessions, probes, sign-in and sign-out all resolve it here, so they see
/// the same account.
pub fn config_dir(target: Option<&ProviderTarget>) -> Result<Option<PathBuf>, String> {
    let Some(home) = target.and_then(|target| target.home.as_ref()) else {
        return Ok(None);
    };
    let dir = home.join("cursor");
    if std::fs::symlink_metadata(&dir).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err("Cursor's private config folder is a symbolic link.".into());
    }
    goat2_engine_api::private_fs::create_private_dir_all(&dir)
        .map_err(|_| "Cursor's private config folder could not be created.".to_owned())?;
    Ok(Some(dir))
}

/// A CLI command (`status`, `--list-models`, `login`, ...) of one instance: [base_launch] with its
/// private `CURSOR_CONFIG_DIR` set last, so an instance environment cannot point it elsewhere.
pub fn instance_command(target: &ProviderTarget, command: &str) -> Result<Launch, String> {
    let mut launch = base_launch(target.launch.as_ref(), None).arg(command);
    if let Some(dir) = config_dir(Some(target))? {
        launch
            .env_set
            .push(("CURSOR_CONFIG_DIR".into(), dir.into_os_string()));
    }
    Ok(launch)
}

#[cfg(test)]
mod base_tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn the_instance_binary_arguments_and_environment_come_first() {
        let spec = LaunchSpec {
            binary: Some("/opt/cursor/agent".into()),
            args: vec!["--endpoint".into(), "https://example.test".into()],
            env: BTreeMap::from([("CURSOR_API_KEY".to_owned(), "k".to_owned())]),
        };
        let launch = base_launch(Some(&spec), Some(Path::new("/w"))).arg("status");
        assert_eq!(launch.program, PathBuf::from("/opt/cursor/agent"));
        assert_eq!(
            launch.args,
            ["--endpoint", "https://example.test", "status"]
        );
        assert!(
            launch
                .env_set
                .contains(&("CURSOR_API_KEY".into(), "k".into()))
        );
        assert!(launch.env_set.contains(&("NO_COLOR".into(), "1".into())));
        assert_eq!(launch.cwd.as_deref(), Some(Path::new("/w")));
        assert!(
            launch
                .env_remove_prefixes
                .iter()
                .any(|prefix| prefix == "GOAT_")
        );
        assert_eq!(
            base_launch(None, None).program,
            PathBuf::from(DEFAULT_PROGRAM)
        );
    }

    #[test]
    fn only_git_bashs_own_variables_are_removed() {
        for shell in [
            r"C:\Program Files\Git\bin\bash.exe",
            r"c:\tools\PortableGit\usr\bin\BASH.EXE",
            "/c/program files/git/usr/bin/bash.exe",
        ] {
            assert_eq!(git_bash_env(Some(shell)), ["MSYSTEM", "EXEPATH", "SHELL"]);
        }
        for shell in [
            None,
            Some(r"C:\msys64\usr\bin\bash.exe"),
            Some(r"C:\Program Files\Git\bin\sh.exe"),
            Some("/bin/bash"),
        ] {
            assert_eq!(git_bash_env(shell), ["MSYSTEM", "EXEPATH"], "{shell:?}");
        }
        assert_eq!(windows_shell_env(None).is_empty(), !cfg!(windows));
    }

    #[test]
    fn acp_arguments_keep_the_instances_and_end_in_acp() {
        let args = |instance: &[&str], trust| {
            let instance: Vec<String> = instance.iter().map(|a| (*a).to_owned()).collect();
            acp_args(&instance, trust).join(" ")
        };
        assert_eq!(args(&[], false), "--disable-auto-update acp");
        assert_eq!(args(&[], true), "--disable-auto-update --trust acp");
        assert_eq!(
            args(&["-e", "https://x"], true),
            "-e https://x --disable-auto-update --trust acp"
        );
        assert_eq!(
            args(&["--disable-auto-update", "--yolo", "acp", "--x"], true),
            "--disable-auto-update --yolo acp --x"
        );
        // A folder that is called acp is no subcommand.
        assert_eq!(
            args(&["--workspace", "acp"], false),
            "--workspace acp --disable-auto-update acp"
        );
    }

    #[test]
    fn trust_is_dropped_for_one_retry_and_for_starts_that_have_none() {
        let shared = TrustSupport::default();
        let program = Path::new("/bin/cursor-agent");
        let launch = |support: &TrustSupport, one_try| {
            let mut args = acp_args(&[], true);
            support.settle(program, &mut args, one_try);
            args.iter().any(|arg| arg == "--trust")
        };
        let session = shared.for_session();
        assert!(launch(&session, false));
        session.stderr_line("error: unknown option '--trust'");
        assert!(!launch(&session, false), "the retry");
        // Another session asks again, since the CLI may be newer now; a one-answer session cannot.
        assert!(launch(&shared.for_session(), false));
        assert!(!launch(&shared.for_session(), true));
        let updated = shared.for_session();
        assert!(launch(&updated, false));
        updated.opened();
        assert!(launch(&shared.for_session(), true));
        // The line means nothing from a program that was started without the flag.
        let plain = shared.for_session();
        plain.settle(program, &mut acp_args(&[], false), false);
        plain.stderr_line("error: unknown option '--trust'");
        assert!(launch(&plain, false));
    }

    #[test]
    fn the_cli_folders_follow_the_instance() {
        #[cfg(unix)]
        {
            let with = |env: &[(&str, &str)], home: Option<&str>| {
                let mut target = target(home.map(PathBuf::from));
                target.launch.as_mut().unwrap().env = env
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                    .collect();
                cursor_dirs(Some(&target))
            };
            let dirs = |config: &str, data: &str| {
                Some(CursorDirs {
                    config: config.into(),
                    data: data.into(),
                })
            };
            let home = ("HOME", "/h");
            assert_eq!(
                with(
                    &[home, ("XDG_CONFIG_HOME", "/x"), ("CURSOR_CONFIG_DIR", " ")],
                    None
                ),
                dirs("/x/cursor", "/h/.cursor")
            );
            assert_eq!(
                with(
                    &[home, ("CURSOR_CONFIG_DIR", "/c"), ("CURSOR_DATA_DIR", "/d")],
                    None
                ),
                dirs("/c", "/d")
            );
            assert_eq!(
                with(&[home, ("CURSOR_CONFIG_DIR", "/c")], Some("/private")),
                dirs("/private/cursor", "/h/.cursor")
            );
            assert_eq!(with(&[home, ("CURSOR_CONFIG_DIR", "c")], None), None);
        }
        assert_eq!(
            project_slug(Path::new("/home/a b/.x_y/")).as_deref(),
            Some("home-a-b-x-y")
        );
        assert_eq!(project_slug(Path::new("/")), None);
    }

    fn target(home: Option<PathBuf>) -> ProviderTarget {
        ProviderTarget {
            instance_id: "cursor-2".into(),
            launch: Some(LaunchSpec {
                binary: None,
                args: Vec::new(),
                env: BTreeMap::from([("CURSOR_CONFIG_DIR".to_owned(), "/elsewhere".to_owned())]),
            }),
            home,
            shared_home: None,
            server_url: None,
            server_password: None,
        }
    }

    fn config_of(launch: &Launch) -> Option<std::ffi::OsString> {
        launch
            .env_set
            .iter()
            .rev()
            .find(|(name, _)| name == "CURSOR_CONFIG_DIR")
            .map(|(_, value)| value.clone())
    }

    #[test]
    fn each_private_home_gets_its_own_config_dir_on_every_command() {
        let dir = tempfile::tempdir().unwrap();
        let a = target(Some(dir.path().join("a")));
        let b = target(Some(dir.path().join("b")));
        let a_dir = config_dir(Some(&a)).unwrap().unwrap();
        assert_eq!(a_dir, dir.path().join("a/cursor"));
        assert!(a_dir.is_dir());
        assert_ne!(config_dir(Some(&b)).unwrap(), Some(a_dir.clone()));
        for command in ["status", "login", "logout", "--list-models"] {
            let launch = instance_command(&a, command).unwrap();
            assert_eq!(
                config_of(&launch),
                Some(a_dir.clone().into_os_string()),
                "{command}"
            );
        }
        // The default instance keeps whatever its environment says (the person's own config).
        assert_eq!(config_dir(Some(&target(None))).unwrap(), None);
        assert_eq!(
            config_of(&instance_command(&target(None), "status").unwrap()),
            Some("/elsewhere".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_config_dir_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("home")).unwrap();
        std::fs::create_dir_all(dir.path().join("other")).unwrap();
        std::os::unix::fs::symlink(dir.path().join("other"), dir.path().join("home/cursor"))
            .unwrap();
        assert!(config_dir(Some(&target(Some(dir.path().join("home"))))).is_err());
    }
}
