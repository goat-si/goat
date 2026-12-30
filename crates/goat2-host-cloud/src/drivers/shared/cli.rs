//! Running the provider programs that cloud drivers start: their environment, their empty repository, and a run with an end.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use goat2_engine_api::private_fs::create_private_dir_all;
use goat2_engine_api::process::{GroupGuard, scrub_inherited_env_for_provider};
use goat2_engine_api::spawn_guard::{ProcessTree, spawn_locked};
use goat2_engine_api::vault_fence::FenceStartError;
use goat2_host_kit::fenced_start::{NEVER_RAN, find_for_work, log_refusal, never_ran};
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
/// provider keys of the environment. Each driver removes what only its provider reads with [forget].
pub(in crate::drivers) fn command(program: &Path, args: &[String], cwd: &Path) -> Command {
    let mut command = crate::drivers::codex::cli::new_command(program);
    command.args(args).current_dir(cwd);
    scrub_inherited_env_for_provider(&mut command, &[]);
    goat2_engine_api::node_inspector::remove_inspector_node_options(&mut command, true);
    command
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
        crate::drivers::codex::cli::spawn_fenced(request, &found.path, &command)
            .await
            .map(Some)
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
pub(in crate::drivers) mod windows_tests {
    // git on PATH is a wrapper that starts the real git, so ending only the started program leaves the rest running.
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::Arc;
    use std::time::Instant;

    use goat2_engine_api::windows_process::is_alive;
    use goat2_host_testkit::held_git::HeldGit;

    use super::*;

    pub(in crate::drivers) fn git(held: &HeldGit) -> Command {
        let args = held.args().map(str::to_owned);
        command("git".as_ref(), &args, held.dir())
    }

    /// The process below git, once it runs.
    async fn started(held: &Arc<HeldGit>) -> u32 {
        let held = Arc::clone(held);
        tokio::task::spawn_blocking(move || held.started())
            .await
            .unwrap()
    }

    /// The clock stands still until the process below git was seen, so the limit cannot pass before that.
    #[tokio::test(start_paused = true)]
    async fn a_run_past_its_limit_ends_what_the_program_started() {
        let held = Arc::new(HeldGit::waiting());
        let limit = Duration::from_secs(3600);
        let running = tokio::spawn(run(git(&held), None, limit));
        let pid = started(&held).await;
        assert!(is_alive(pid));
        // discipline-allow: test-wall-clock real children: the run must end long before they would by themselves
        let began = Instant::now();
        tokio::time::advance(limit).await;
        assert_eq!(running.await.unwrap().unwrap_err(), RunError::TimedOut);
        assert!(held.ends(pid), "a process outlived the run");
        // discipline-allow: test-wall-clock same bound
        assert!(began.elapsed() < Duration::from_secs(20));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_dropped_run_ends_what_the_program_started() {
        let held = Arc::new(HeldGit::waiting());
        let running = tokio::spawn(run(git(&held), None, Duration::from_secs(60)));
        let pid = started(&held).await;
        running.abort();
        let _ = running.await;
        assert!(held.ends(pid), "a process outlived the dropped run");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_a_program_leaves_running_goes_on_after_a_normal_exit() {
        let held = Arc::new(HeldGit::leaving(false));
        let output = run(git(&held), None, Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(output.code, Some(0));
        let pid = started(&held).await;
        assert!(
            !held.ends(pid),
            "a normal exit ended what the program left running"
        );
    }

    /// As git holds a pack it writes, and still does for a moment after it was ended.
    #[test]
    fn a_folder_with_a_file_in_use_goes_once_the_file_is_closed() {
        let scratch = Scratch::new().unwrap();
        let path = scratch.path().to_path_buf();
        let held = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(path.join("pack"))
            .unwrap();
        drop(scratch);
        assert!(path.join("pack").exists(), "Windows removed a file in use");
        drop(held);
        // discipline-allow: test-wall-clock bounded wait for the removal, which gives up after 5 s
        let deadline = Instant::now() + Duration::from_secs(10);
        while path.exists() {
            // discipline-allow: test-wall-clock same bounded wait
            assert!(Instant::now() < deadline, "the folder stayed");
            // discipline-allow: test-fixed-sleep poll interval of the bounded wait
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
