//! Running the provider programs that GOAT drives (codex, claude, and git and gh for the repository check): their
//! environment, the empty repository they start in, and a run with an end.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use goat2_engine_api::ProviderTarget;
use goat2_engine_api::home::home_dir;
use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_engine_api::process::{GroupGuard, scrub_inherited_env_for_provider};
use goat2_engine_api::spawn_guard::{NoConsoleWindow, ProcessTree, spawn_locked};
use goat2_engine_api::vault_fence::FenceStartError;
use goat2_engine_codex::home_layout;
use goat2_host_kit::fenced_start::{NEVER_RAN, fenced_like, find_for_work, log_refusal, never_ran};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;

use crate::cloud::repos::Repository;
use crate::drivers::DriverError;

/// The most that is kept of a program's output. The rest is read and dropped.
const MAX_OUTPUT: usize = 256 * 1024;
/// How often and how many times a folder that is still in use is tried again.
#[cfg(windows)]
const REMOVE_AGAIN: (Duration, usize) = (Duration::from_millis(100), 50);

pub(in crate::drivers) fn missing(program: &str) -> DriverError {
    DriverError::Refused(format!(
        "{program} was not found on this machine, so nothing was started. Install it, or set its path in the account's settings."
    ))
}

pub(in crate::drivers) fn not_prepared() -> DriverError {
    DriverError::Refused(
        "The folder for this start could not be prepared, so nothing was started.".into(),
    )
}

/// A private folder that is removed with this value.
pub(in crate::drivers) struct Scratch(PathBuf);

impl Scratch {
    pub(in crate::drivers) fn new() -> io::Result<Self> {
        Self::within(&std::env::temp_dir())
    }

    pub(in crate::drivers) fn within(base: &Path) -> io::Result<Self> {
        let name = format!("goat2-cloud-{}", uuid::Uuid::new_v4().simple());
        let path = base.join(name);
        create_private_dir_all(&path)?;
        Ok(Self(path))
    }

    pub(in crate::drivers) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let removed = std::fs::remove_dir_all(&self.0);
        // Windows keeps a file while a program has it open, and one that was just ended closes its files a moment later.
        #[cfg(windows)]
        if removed.is_err_and(|error| error.kind() != io::ErrorKind::NotFound) {
            let path = std::mem::take(&mut self.0);
            let again = move || {
                let (pause, times) = REMOVE_AGAIN;
                for _ in 0..times {
                    std::thread::sleep(pause);
                    if std::fs::remove_dir_all(&path).is_ok() || !path.exists() {
                        return;
                    }
                }
            };
            let _ = std::thread::Builder::new()
                .name("goat2-cloud-scratch".into())
                .spawn(again);
        }
        #[cfg(not(windows))]
        drop(removed);
    }
}

/// Makes dir an empty Git repository that knows only its GitHub address. Written by hand: no template, hook or setting of
/// this machine gets in, and there is no commit that a program could upload.
pub(in crate::drivers) fn write_repository(
    dir: &Path,
    repo: &Repository,
    branch: Option<&str>,
) -> io::Result<()> {
    let git = dir.join(".git");
    std::fs::create_dir_all(git.join("objects"))?;
    std::fs::create_dir_all(git.join("refs").join("heads"))?;
    let branch = branch.unwrap_or("main");
    std::fs::write(git.join("HEAD"), format!("ref: refs/heads/{branch}\n"))?;
    let config = format!(
        "[core]\n\trepositoryformatversion = 0\n\tbare = false\n[remote \"origin\"]\n\turl = {}\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n",
        address(repo)
    );
    std::fs::write(git.join("config"), config)
}

/// The repository's public address. Its parts hold only letters, digits, dots, dashes and underscores.
pub(in crate::drivers) fn address(repo: &Repository) -> String {
    format!("https://github.com/{}/{}.git", repo.owner(), repo.name())
}

/// A command for a provider's program, without what an enclosing GOAT or agent session left in the environment and without
/// provider keys of the environment.
pub(in crate::drivers) fn command(program: &Path, args: &[String], cwd: &Path) -> Command {
    let mut command = Command::new(program);
    command.args(args).current_dir(cwd).no_console_window();
    scrub_inherited_env_for_provider(&mut command, &[]);
    goat2_engine_api::node_inspector::remove_inspector_node_options(&mut command, true);
    command
}

/// The account's codex, with the home a thread of the account would get.
pub(super) fn codex(
    target: &ProviderTarget,
    args: &[String],
    cwd: &Path,
) -> Result<Command, DriverError> {
    let launch = target.launch.as_ref();
    let program = (launch.and_then(|l| l.binary.clone())).unwrap_or_else(|| "codex".into());
    let path = std::env::var_os("PATH");
    let program =
        goat2_engine_codex::process::resolve_program(&program, path.as_deref(), Some(cwd))
            .map_err(|_| missing("Codex"))?;
    let mut command = command(&program, args, cwd);
    if let Some(launch) = launch {
        command.envs(&launch.env);
    }
    if target.home.is_some() || target.shared_home.is_some() {
        let inherited =
            || (std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty())).map(PathBuf::from);
        let layout = home_layout::resolve(
            (target.shared_home.clone().or_else(inherited)).as_deref(),
            target.home.as_deref(),
            &home_dir().unwrap_or_default(),
        );
        layout.materialize().map_err(|error| {
            tracing::warn!(%error, "a Codex home could not be prepared");
            not_prepared()
        })?;
        let mut env = launch.map_or_else(Vec::new, |launch| {
            (launch.env.iter())
                .map(|(key, value)| (OsString::from(key), OsString::from(value)))
                .collect()
        });
        layout.push_env(&mut env);
        command.envs(env);
    }
    Ok(command)
}

/// A program and everything it started: its process group on Unix, its job on Windows. Dropping it ends them.
pub(in crate::drivers) struct Group {
    leader: GroupGuard,
    tree: ProcessTree,
}

impl Group {
    /// Lets the group go once its program was waited for. What it left running on purpose goes on.
    pub(in crate::drivers) fn disarm(&mut self) {
        self.leader.disarm();
        self.tree.release();
    }

    /// Ends the group now.
    #[cfg(unix)]
    pub(in crate::drivers) fn kill_now(&mut self) {
        self.leader.kill_now();
        self.tree.close();
    }
}

/// Starts a command as the leader of its own group. The child is killed when it is dropped.
/// While the Vault fence is on nothing starts here: the programs would run without it, with the person's sign-in.
pub(in crate::drivers) fn spawn(command: Command) -> io::Result<(Child, Group)> {
    goat2_engine_api::vault_fence::refuse_unasked()?;
    let mut command = tokio::process::Command::from(command);
    #[cfg(unix)]
    command.process_group(0);
    let (child, tree) =
        ProcessTree::spawn(&mut command, |command| spawn_locked(|| command.spawn()))?;
    let leader = GroupGuard::new(child.id());
    Ok((child, Group { leader, tree }))
}

/// What a program said and how it ended. The code is None when a signal ended it.
#[derive(Debug, Default)]
pub(in crate::drivers) struct Output {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    /// The output was longer than what is kept.
    pub cut: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(in crate::drivers) enum RunError {
    /// Nothing ran.
    NotStarted,
    /// It ran and did not end in time.
    TimedOut,
    /// Nothing ran because of the Vault fence, in words for the person.
    Fenced(String),
}

/// Reads into kept until the end, so what came is there also when the end does not come.
async fn read_some(from: Option<impl AsyncRead + Unpin>, most: usize, kept: &mut Vec<u8>) -> bool {
    let mut cut = false;
    let Some(mut from) = from else { return cut };
    let mut buffer = [0; 8192];
    while let Ok(count @ 1..) = from.read(&mut buffer).await {
        let room = most.saturating_sub(kept.len()).min(count);
        kept.extend_from_slice(&buffer[..room]);
        cut |= room < count;
    }
    cut
}

/// Runs a command to its end. Its whole group is killed at the limit and when the caller goes away, also in the last
/// second, while the output of a program that is gone is still read.
pub(in crate::drivers) async fn run(
    command: Command,
    input: Option<String>,
    limit: Duration,
) -> Result<Output, RunError> {
    run_keeping(command, input, limit, MAX_OUTPUT).await
}

/// [run] for a program that says more than usual. Keeps at most most bytes of each of its outputs.
pub(in crate::drivers) async fn run_keeping(
    mut command: Command,
    input: Option<String>,
    limit: Duration,
    most: usize,
) -> Result<Output, RunError> {
    let stdin = if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    };
    command
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Err(refused) = goat2_engine_api::vault_fence::refuse_unasked() {
        return Err(RunError::Fenced(refused.to_string()));
    }
    let started = spawn(command).map_err(|_| RunError::NotStarted)?;
    finish(started, input, limit, most).await
}

/// [run] for git and gh, which start what a repository or a settings folder names. Both are open to agents, so while the Vault
/// fence is on they run behind it, or not at all.
pub(in crate::drivers) async fn run_for_work(
    command: Command,
    limit: Duration,
) -> Result<Output, RunError> {
    let until = tokio::time::Instant::now() + limit;
    let refused = |error: io::Error| {
        log_refusal("git or gh for a cloud agent", &error);
        match FenceStartError::of(&error) {
            Some(reason) => RunError::Fenced(reason.to_string()),
            None => RunError::NotStarted,
        }
    };
    let start = async {
        let program = PathBuf::from(command.get_program());
        let folder = command.get_current_dir().map(Path::to_path_buf);
        let folder = folder.unwrap_or_else(std::env::temp_dir);
        let found = find_for_work(&program, &folder, &[]).await?;
        let Some(request) = found.fence else {
            return Ok(None);
        };
        let launcher = fenced_like(request, &found.path, false, &command).spawn()?;
        launcher.confirm().await.map(Some)
    };
    let fenced = tokio::time::timeout_at(until, start).await;
    let Some(child) = fenced.map_err(|_| RunError::TimedOut)?.map_err(refused)? else {
        return run(command, None, limit).await;
    };
    let left = until.saturating_duration_since(tokio::time::Instant::now());
    let leader = GroupGuard::new(child.id());
    let tree = ProcessTree::default();
    let output = finish((child, Group { leader, tree }), None, left, MAX_OUTPUT).await?;
    if never_ran(true, output.code) {
        return Err(RunError::Fenced(NEVER_RAN.to_owned()));
    }
    Ok(output)
}

async fn finish(
    (mut child, mut group): (Child, Group),
    input: Option<String>,
    limit: Duration,
    most: usize,
) -> Result<Output, RunError> {
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let write = async move {
        if let (Some(mut stdin), Some(input)) = (stdin, input) {
            // A program that ends without reading its input says why itself.
            let _ = stdin.write_all(input.as_bytes()).await;
        }
    };
    let (mut said, mut errors) = (Vec::new(), Vec::new());
    let mut cut = false;
    let work = async {
        let talk = async {
            let ((), a, b) = tokio::join!(
                write,
                read_some(stdout, most, &mut said),
                read_some(stderr, most, &mut errors)
            );
            cut = a || b;
        };
        tokio::pin!(talk);
        tokio::select! {
            _ = &mut talk => child.wait().await,
            status = child.wait() => {
                // A helper can hold the output open after its program is gone.
                let _ = tokio::time::timeout(Duration::from_secs(1), talk).await;
                status
            }
        }
    };
    let status = (tokio::time::timeout(limit, work).await).map_err(|_| RunError::TimedOut)?;
    group.disarm();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    Ok(Output {
        code: status.ok().and_then(|status| status.code()),
        stdout: text(&said),
        stderr: text(&errors),
        cut,
    })
}

/// Removes inherited variables whose name matches.
pub(in crate::drivers) fn forget(command: &mut Command, matches: impl Fn(&str) -> bool) {
    let names: Vec<OsString> = (std::env::vars_os().map(|(name, _)| name))
        .filter(|name| matches(&name.to_string_lossy()))
        .collect();
    for name in names {
        command.env_remove(name);
    }
}

#[cfg(all(test, windows))]
#[path = "cli_windows_tests.rs"]
mod windows_tests;
