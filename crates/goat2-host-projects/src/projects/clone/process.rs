//! Supervising one git attempt: settling its process group, reading its stderr, and the stall and
//! total deadlines.

use goat2_host_kit::fenced_start::{NEVER_RAN, never_ran, sign_in_hint_for};
#[cfg(unix)]
use goat2_host_kit::fenced_start::{find_for_work, log_refusal};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::Duration;

use goat2_contracts::ProjectCloneFailureReason;
use regex::Regex;

use super::progress::{is_progress, is_ssh_rejection};
use super::spawn::GitChild;
use super::{
    Claim, CloneEffect, CloneError, CloneOptions, GitCloneProgressLine, PinnedFolder, STDERR_TAIL,
    classify_git_clone_failure, parse_git_clone_progress_line, redact_url_credentials,
};

/// After this long waiting for git's process group to be gone (helpers finishing a kernel write after SIGKILL), a
/// warning is logged; the wait, and the claim, continue until the group is gone.
#[cfg(unix)]
const GROUP_EXIT_WARN: Duration = Duration::from_secs(30);

/// The running git and its helpers (one process group on Unix), and the claim on the destination. git is started with
/// [PinnedFolder::spawn_git], so nothing reaps it behind our back: its pid, which is also the group id, stays pinned until
/// [settle_git] has killed the group. Every attempt ends in [settle_git], on success, failure, timeout or (from
/// `Drop`, on a detached thread) a cancelled clone, and the claim is released only after it.
pub(super) struct GitProcess {
    pub(super) child: Option<GitChild>,
    pub(super) claim: std::sync::Arc<Claim>,
}

impl GitProcess {
    /// Stop the current attempt (see [settle_git]) and return git's exit status.
    pub(super) async fn settle(&mut self, abort: bool) -> Option<std::process::ExitStatus> {
        let child = self.child.take()?;
        let claim = self.claim.clone();
        // The claim clone travels with the blocking work, so a cancel while this awaits still holds the destination
        // until the group is gone.
        tokio::task::spawn_blocking(move || {
            let status = settle_git(child, abort);
            drop(claim);
            status
        })
        .await
        .ok()
        .flatten()
    }
}

impl Drop for GitProcess {
    fn drop(&mut self) {
        let Some(child) = self.child.take() else {
            return;
        };
        let claim = self.claim.clone();
        // Cancelled mid-clone: stop on a thread of its own, holding the claim until the group is gone. If no thread
        // can start, stop here instead.
        let slot = std::sync::Arc::new(std::sync::Mutex::new(Some((child, claim))));
        let stop = {
            let slot = slot.clone();
            move || {
                let taken = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
                if let Some((child, claim)) = taken {
                    settle_git(child, true);
                    drop(claim);
                }
            }
        };
        if std::thread::Builder::new()
            .name("goat2-clone-stop".to_owned())
            .spawn(stop)
            .is_err()
        {
            let taken = slot.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some((child, claim)) = taken {
                settle_git(child, true);
                drop(claim);
            }
        }
    }
}

/// Block until git has exited, without reaping it: its pid (and so its process group id) stays reserved.
#[cfg(unix)]
fn wait_exited_unreaped(pid: i32) {
    loop {
        // SAFETY: waitid with WNOWAIT only reads the state of our own child; a zeroed siginfo_t is a valid buffer.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if r == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return;
        }
    }
}

/// Stop one git attempt, blocking. On Unix: SIGKILL the whole group while git is still unreaped (a zombie leader keeps
/// the group id from being reused, so the signal cannot reach anyone else), then reap git, then wait until the group
/// is gone. Once the leader is reaped the group id still cannot be reused while any helper of it remains, so polling
/// with signal 0 (harmless whoever it reaches) shows when the last helper is gone. It fails closed: the wait (and so
/// the claim) lasts until the group is gone, with a warning after [GROUP_EXIT_WARN]. Off Unix: kill git when aborting,
/// then wait for it; its descendants are not tracked yet (Windows job objects come with the Windows checks, later).
fn settle_git(child: GitChild, abort: bool) -> Option<std::process::ExitStatus> {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        let _ = abort;
        let pid = i32::try_from(child.id()).ok()?;
        let mut raw = 0;
        // SAFETY: plain syscalls on our own unreaped child and its process group.
        let reaped = unsafe {
            libc::kill(-pid, libc::SIGKILL);
            loop {
                let r = libc::waitpid(pid, &mut raw, 0);
                if r == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                break r == pid;
            }
        };
        let started = std::time::Instant::now();
        let mut warned = false;
        let mut pause = Duration::from_millis(5);
        loop {
            // SAFETY: signal 0 delivers nothing; it only asks whether the group still has members.
            let gone = unsafe { libc::kill(-pid, 0) } == -1
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
            if gone {
                break;
            }
            if !warned && started.elapsed() >= GROUP_EXIT_WARN {
                warned = true;
                tracing::warn!(
                    target: "goat2_host_projects::projects::clone",
                    pid,
                    "clone helpers still running after SIGKILL; the destination stays held until they are gone"
                );
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(200));
        }
        reaped.then(|| std::process::ExitStatus::from_raw(raw))
    }
    #[cfg(not(unix))]
    {
        let mut child = child;
        if abort {
            let _ = child.kill();
        }
        child.wait().ok()
    }
}

/// Read git's stderr to its end, blocking: the redacted tail and the raw text (bounded) for the SSH check.
/// Signals `activity` whenever bytes arrive so the progress-aware stall timer resets.
fn read_stderr(
    mut stderr: impl std::io::Read,
    callback: Option<std::sync::Arc<dyn Fn(GitCloneProgressLine) + Send + Sync>>,
    activity: tokio::sync::watch::Sender<u64>,
) -> (Vec<String>, String) {
    let mut tail = Vec::new();
    let mut all = String::new();
    let mut pending = Vec::new();
    let mut bytes = [0u8; 4096];
    let mut consume = |piece: &[u8]| {
        let line = String::from_utf8_lossy(piece);
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        if let Some(mut progress) = parse_git_clone_progress_line(line) {
            progress.detail = progress.detail.map(|s| redact_url_credentials(&s));
            if let Some(callback) = &callback {
                callback(progress);
            }
            return;
        }
        if line.starts_with("Cloning into") || is_progress(line) {
            return;
        }
        if all.len() < 64 * 1024 {
            let available = (64 * 1024 - all.len()).min(line.len());
            let mut end = available;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            all.push_str(&line[..end]);
            if all.len() < 64 * 1024 {
                all.push('\n');
            }
        }
        tail.push(redact_url_credentials(line));
        if tail.len() > STDERR_TAIL {
            tail.remove(0);
        }
    };
    loop {
        match stderr.read(&mut bytes) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                activity.send_modify(|ticks| *ticks = ticks.wrapping_add(1));
                for &byte in &bytes[..n] {
                    if byte == b'\r' || byte == b'\n' {
                        consume(&pending);
                        pending.clear();
                    } else if pending.len() < 64 * 1024 {
                        pending.push(byte);
                    }
                }
            }
        }
    }
    consume(&pending);
    (tail, all)
}

/// Resolves after `limit` elapses with no stderr activity ticks. Each tick resets the deadline;
/// if `activity` closes (stderr EOF), the timer keeps counting until `limit` so a wedged process
/// that closed stderr early is still stopped.
pub(super) async fn wait_for_stall(
    limit: Duration,
    mut activity: tokio::sync::watch::Receiver<u64>,
    #[cfg(test)] mut arm: Option<tokio::sync::watch::Receiver<bool>>,
) -> Duration {
    #[cfg(test)]
    if let Some(arm_rx) = arm.as_mut() {
        while !*arm_rx.borrow_and_update() {
            if arm_rx.changed().await.is_err() {
                return std::future::pending().await;
            }
        }
        let _ = activity.borrow_and_update();
    }
    let mut deadline = tokio::time::Instant::now() + limit;
    let mut eof = false;
    loop {
        tokio::select! {
            biased;
            changed = activity.changed(), if !eof => {
                match changed {
                    Ok(()) => {
                        deadline = tokio::time::Instant::now() + limit;
                    }
                    Err(_) => {
                        eof = true;
                    }
                }
            }
            () = tokio::time::sleep_until(deadline) => {
                return limit;
            }
        }
    }
}

/// Wait until git has exited, leaving it unreaped on Unix.
pub(super) async fn git_exited(process: &mut GitProcess) {
    #[cfg(unix)]
    {
        let Some(pid) = process
            .child
            .as_ref()
            .and_then(|c| i32::try_from(c.id()).ok())
        else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || wait_exited_unreaped(pid)).await;
    }
    #[cfg(not(unix))]
    loop {
        match process.child.as_mut().map(|c| c.try_wait()) {
            Some(Ok(None)) => tokio::time::sleep(Duration::from_millis(50)).await,
            _ => return,
        }
    }
}

/// One `git clone` (v1 runClone, SourceControlRepositoryService.ts:366-448). git's stderr is read on a blocking
/// thread while git runs; when git exits (or the timeout hits) the attempt is settled ([settle_git]): the group is
/// killed, which also closes stderr copies held by helpers, so the read ends. The attempt has fully stopped before
/// this returns.
pub(super) async fn run_clone(
    folder: &PinnedFolder,
    clone_url: &str,
    options: &CloneOptions,
    process: &mut GitProcess,
    mut cancel: Option<&mut tokio::sync::watch::Receiver<bool>>,
) -> Result<(), CloneError> {
    static QUERY_AFTER_HOST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)^([a-z][a-z0-9+.-]*://[^/?#]+)\?").expect("valid pattern")
    });
    // Git misreads @ in a pathless URL's query as userinfo (v1 :389).
    let normalized = QUERY_AFTER_HOST.replace(clone_url, "$1/?").into_owned();
    if cancel.as_ref().is_some_and(|rx| *rx.borrow()) {
        return Err(CloneError::unknown("The clone was cancelled.")
            .with_reason(ProjectCloneFailureReason::Cancelled));
    }
    // A previous attempt (the SSH try before the HTTPS retry) is fully stopped first.
    process.settle(true).await;
    let program = options.git.clone().unwrap_or_else(|| PathBuf::from("git"));
    // git runs inside the pinned folder and clones into it as `.` (an existing empty folder, as v1 allows).
    let args = [
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "protocol.fd.allow=never",
        "clone",
        "--progress",
        "--",
        &normalized,
        ".",
    ]
    .map(std::ffi::OsStr::new);
    // A git written a moment ago can be "busy" (ETXTBSY) while another thread of this process forks
    // and briefly holds the writer's descriptor: retry a few times, as the host's other Git spawns do.
    // ETXTBSY is a Unix errno (libc is a Unix-only dependency here); Windows spawns once.
    #[cfg(unix)]
    let fenced = {
        let found = match folder.path() {
            Ok(path) => find_for_work(&program, &path, &[]).await,
            Err(e) if goat2_engine_api::vault_fence::installed().is_some() => Err(e),
            // Without a fence nobody needs it.
            Err(_) => find_for_work(&program, std::path::Path::new("."), &[]).await,
        };
        match found {
            Err(e) => Some(Err(e)),
            Ok(found) => match found.fence {
                Some(request) => Some(folder.spawn_git_fenced(request, &found.path, &args).await),
                None => None,
            },
        }
    };
    #[cfg(unix)]
    let is_fenced = fenced.is_some();
    #[cfg(not(unix))]
    let is_fenced = false;
    #[cfg(unix)]
    let spawned = if let Some(spawned) = fenced {
        spawned.inspect_err(|e| log_refusal("git", e))
    } else {
        let mut attempts = 0u64;
        loop {
            match folder.spawn_git(&program, &args) {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    tokio::time::sleep(Duration::from_millis(20 * attempts)).await;
                }
                spawned => break spawned,
            }
        }
    };
    #[cfg(not(unix))]
    let spawned = folder.spawn_git(&program, &args);
    let (child, stderr) = spawned.map_err(|e| {
        let reason = if e.kind() == std::io::ErrorKind::NotFound {
            ProjectCloneFailureReason::GitUnavailable
        } else {
            ProjectCloneFailureReason::CloneFailed
        };
        CloneError::new(format!("git could not start: {e}")).with_reason(reason)
    })?;
    process.child = Some(child);
    let callback = options.on_progress.clone();
    let (activity_tx, activity_rx) = tokio::sync::watch::channel(0u64);
    let reader = tokio::task::spawn_blocking(move || read_stderr(stderr, callback, activity_tx));
    enum WaitOutcome {
        Exited,
        TimedOut(Duration),
        Stalled(Duration),
        Cancelled,
    }
    let total_wait = async {
        match options.timeout {
            Some(limit) => {
                tokio::time::sleep(limit).await;
                limit
            }
            None => std::future::pending().await,
        }
    };
    #[cfg(test)]
    let stall_arm = options.stall_arm.clone();
    let stall_wait = async {
        match options.stall_timeout {
            Some(limit) => {
                #[cfg(test)]
                {
                    wait_for_stall(limit, activity_rx, stall_arm).await
                }
                #[cfg(not(test))]
                {
                    wait_for_stall(limit, activity_rx).await
                }
            }
            None => std::future::pending().await,
        }
    };
    let outcome = tokio::select! {
        biased;
        () = git_exited(process) => WaitOutcome::Exited,
        limit = total_wait => WaitOutcome::TimedOut(limit),
        limit = stall_wait => WaitOutcome::Stalled(limit),
        () = async {
            if let Some(rx) = cancel.as_mut() {
                loop {
                    if *rx.borrow() { return; }
                    if rx.changed().await.is_err() { break; }
                }
            }
            std::future::pending::<()>().await
        } => WaitOutcome::Cancelled,
    };
    let abort = !matches!(outcome, WaitOutcome::Exited);
    let status = process.settle(abort).await;
    if status.is_some_and(|s| s.success()) {
        return Ok(());
    }
    match outcome {
        WaitOutcome::Cancelled => {
            return Err(CloneError::unknown("The clone was cancelled.")
                .with_reason(ProjectCloneFailureReason::Cancelled));
        }
        WaitOutcome::TimedOut(limit) => {
            return Err(CloneError::unknown(format!(
                "The clone timed out after {}s.",
                limit.as_secs()
            ))
            .with_reason(ProjectCloneFailureReason::Timeout));
        }
        WaitOutcome::Stalled(limit) => {
            let detail = if limit.as_secs() > 0 {
                format!("The clone stalled with no output for {}s.", limit.as_secs())
            } else {
                format!(
                    "The clone stalled with no output for {}ms.",
                    limit.as_millis()
                )
            };
            return Err(CloneError::unknown(detail).with_reason(ProjectCloneFailureReason::Timeout));
        }
        WaitOutcome::Exited => {}
    }
    // The group is gone, so stderr has closed unless a helper left the group; do not wait on such a helper forever.
    let (tail, all) = tokio::time::timeout(Duration::from_secs(5), reader)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    if status.is_some_and(|s| s.success()) {
        return Ok(());
    }
    let detail = if never_ran(is_fenced, status.and_then(|s| s.code())) {
        format!("git could not start: {NEVER_RAN}")
    } else if tail.is_empty() {
        "The repository could not be cloned.".to_owned()
    } else {
        tail.join(" ") + sign_in_hint_for(is_fenced, &all)
    };
    Err(CloneError {
        detail,
        ssh_rejection: is_ssh_rejection(&all),
        reason: classify_git_clone_failure(&all),
        effect: CloneEffect::Unknown,
        leftover_notice: None,
    })
}
