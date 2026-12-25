//! One bounded read from git, without the host's own git settings and behind the Vault fence when there is one.

use std::path::Path;
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::ProcessTree;
use goat2_host_kit::fenced_start;

/// Bytes a git child may print before it is stopped (v1 VcsProcess `maxOutputBytes` 16 MiB).
pub(in crate::files) const GIT_OUTPUT_MAX: usize = 16 * 1024 * 1024;
/// How long a git child may run (v1 `timeoutMs: 10_000`).
const GIT_TIMEOUT: Duration = Duration::from_secs(10);

thread_local! {
    /// When all git reads of the work on this thread must be over ([with_git_deadline]).
    static GIT_DEADLINE: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Runs `work` (blocking, on this thread) with one limit over all its git reads: each still has
/// its own, and none runs past `limit` from now.
pub(in crate::files) fn with_git_deadline<T>(limit: Duration, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<Instant>);
    impl Drop for Restore {
        fn drop(&mut self) {
            GIT_DEADLINE.set(self.0);
        }
    }
    let _restore = Restore(GIT_DEADLINE.replace(Some(Instant::now() + limit)));
    work()
}

/// One git read's limit under `workdir`: longer when every file is read across the WSL bridge.
fn git_timeout(workdir: Option<&Path>) -> Duration {
    if workdir.is_some_and(goat2_host_kit::wsl::slow_git_path) {
        goat2_host_kit::wsl::CROSS_MOUNT_GIT_TIMEOUT
    } else {
        GIT_TIMEOUT
    }
}

/// Why a git read gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::files) enum ReadFailure {
    /// It ran past its limit and was stopped.
    TimedOut,
    /// It could not run, printed too much or was ended by a signal.
    Failed,
}

/// Shared by metadata queries, check-ignore and the isolated status read. Never inherit
/// another repository, injected command-line config or an external diff from the host.
pub(in crate::files) fn read_command(workdir: &Path) -> std::process::Command {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let mut command = std::process::Command::new("git");
    command.no_console_window();
    goat2_engine_api::process::scrub_host_runtime_env(&mut command);
    goat2_engine_api::node_inspector::remove_inspector_node_options(&mut command, true);
    for name in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_COMMON_DIR",
        "GIT_OBJECT_DIRECTORY",
        "GIT_ALTERNATE_OBJECT_DIRECTORIES",
        "GIT_CONFIG",
        "GIT_CONFIG_PARAMETERS",
        "GIT_CONFIG_COUNT",
        "GIT_EXTERNAL_DIFF",
    ] {
        command.env_remove(name);
    }
    let hooks = if cfg!(windows) {
        "core.hooksPath=NUL"
    } else {
        "core.hooksPath=/dev/null"
    };
    command
        .current_dir(workdir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .args(["--no-pager", "--no-optional-locks"])
        .args(["-c", "core.fsmonitor=false", "-c", hooks])
        // Never a repository laid out in the folder itself, which a sandboxed program can make.
        .args(["-c", "safe.bareRepository=explicit"])
        .args(["-c", "core.sshCommand=", "-c", "protocol.ext.allow=never"])
        .args(["-c", "core.pager=cat", "-c", "diff.external="]);
    command
}

pub(in crate::files) fn run_git(
    workdir: &Path,
    args: &[&str],
    stdin: Option<Vec<u8>>,
) -> Option<(i32, Vec<u8>)> {
    run_read(read_command(workdir).args(args), stdin)
}

/// Bound all reads to [git_timeout] and 16 MiB. No retry with a less restrictive command.
pub(in crate::files) fn run_read(
    command: &mut std::process::Command,
    stdin: Option<Vec<u8>>,
) -> Option<(i32, Vec<u8>)> {
    let limit = git_timeout(command.get_current_dir());
    run_read_within(command, stdin, limit).ok()
}

/// [run_read] with its own limit, telling a read that ran out of time from one that failed.
pub(in crate::files) fn run_read_within(
    command: &mut std::process::Command,
    stdin: Option<Vec<u8>>,
    limit: Duration,
) -> Result<(i32, Vec<u8>), ReadFailure> {
    let limit = GIT_DEADLINE.get().map_or(limit, |end| {
        limit.min(end.saturating_duration_since(Instant::now()))
    });
    if limit.is_zero() {
        return Err(ReadFailure::TimedOut);
    }
    let failed = || ReadFailure::Failed;
    use std::process::Stdio;
    // What a repository configures can run with git, so with a Vault fence git always starts behind it. Its time begins after
    // that.
    let refused = |error: std::io::Error| {
        fenced_start::log_refusal("git", &error);
        failed()
    };
    let folder = command.get_current_dir().unwrap_or(Path::new("/"));
    let found = fenced_start::find_for_work_blocking(Path::new(command.get_program()), folder, &[])
        .map_err(refused)?;
    let is_fenced = found.fence.is_some();
    command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(test)]
    crate::files::git_probe::starting(command);
    // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard); the stdin
    // writer and the reads run outside it.
    let (child, tree) = match found.fence {
        None => ProcessTree::spawn_std(command, |command| {
            goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
        })
        .map_err(|_| failed())?,
        Some(request) => {
            let fenced = fenced_start::fenced_like(request, &found.path, stdin.is_some(), command);
            let mut child = fenced
                .spawn_std()
                .and_then(goat2_engine_api::vault_fence::StartingStdChild::confirm_blocking)
                .map_err(refused)?;
            // Nobody reads it, as in a plain start.
            if let Some(mut errors) = child.stderr.take() {
                std::thread::spawn(move || std::io::copy(&mut errors, &mut std::io::sink()));
            }
            (child, ProcessTree::default())
        }
    };
    let (code, out) = crate::files::git_read::finish_read(child, &tree, stdin, limit)?;
    if fenced_start::never_ran(is_fenced, Some(code)) {
        return Err(failed());
    }
    Ok((code, out))
}
