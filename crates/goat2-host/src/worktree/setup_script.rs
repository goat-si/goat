//! The project's setup script (`runOnWorktreeCreate`), run in a new worktree.
//!
//! Adapted from v1 `project/ProjectSetupScriptRunner.ts:500-732` and
//! `packages/shared/src/projectScripts.ts:96-112`. v1 types the script into a terminal shell and
//! watches for a completion sentinel; GOAT 2 has no terminal yet (Part 3), so the host runs the
//! script as a login shell command (`$SHELL -l -c`) in the worktree, with the same environment,
//! and reads its output lines. Semantics as v1 (`ThreadLaunchService.ts:780-822`): a script with
//! `async: false` must exit 0 before the agent starts; an async script (the default) keeps running
//! while the agent works and its failure only marks the setup step failed.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::io::AsyncReadExt;

use super::git::{GroupGuard, LineSplitter};
use tokio::process::Command;

/// The fields of v1 `ProjectScript` (`packages/contracts/src/project.ts:35-50`) the setup step
/// reads. Replaced by the contracts type once C5 lands.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProjectScriptSpec {
    pub id: String,
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub run_on_worktree_create: bool,
    #[serde(default, rename = "async")]
    pub run_async: Option<bool>,
}

impl ProjectScriptSpec {
    /// `async: script.async !== false` (`ProjectSetupScriptRunner.ts:722`).
    pub fn is_async(&self) -> bool {
        self.run_async != Some(false)
    }
}

/// v1 `setupProjectScript` (`projectScripts.ts:110-112`): the first `runOnWorktreeCreate` script.
pub fn setup_project_script(scripts: &[ProjectScriptSpec]) -> Option<&ProjectScriptSpec> {
    scripts.iter().find(|s| s.run_on_worktree_create)
}

/// v1 `projectScriptRuntimeEnv` (`projectScripts.ts:96-108`) with its legacy `T3CODE_*` names
/// (`legacyT3Names.ts:50-55,110-117`): what v1 sets in every project script and drawer terminal.
pub fn project_script_runtime_env(
    project_root: &Path,
    worktree: Option<&Path>,
) -> Vec<(String, String)> {
    let mut env = vec![(
        "GOAT_PROJECT_ROOT".to_string(),
        project_root.to_string_lossy().into_owned(),
    )];
    if let Some(w) = worktree {
        env.push((
            "GOAT_WORKTREE_PATH".into(),
            w.to_string_lossy().into_owned(),
        ));
    }
    let legacy: Vec<(String, String)> = env
        .iter()
        .map(|(k, v)| (k.replacen("GOAT_", "T3CODE_", 1), v.clone()))
        .collect();
    env.extend(legacy);
    env
}

/// [project_script_runtime_env] plus the colour settings of `ProjectSetupScriptRunner.ts:543-551`.
pub fn setup_script_env(project_root: &Path, worktree: Option<&Path>) -> Vec<(String, String)> {
    let mut env = project_script_runtime_env(project_root, worktree);
    env.push(("COLORTERM".into(), String::new()));
    env.push(("NO_COLOR".into(), "1".into()));
    env.push(("FORCE_COLOR".into(), "0".into()));
    env
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupCompletion {
    /// `None` when the script was killed by a signal.
    pub exit_code: Option<i32>,
    pub duration: Duration,
}

/// The shell scripts run in: `$SHELL`, else `/bin/sh`.
pub fn default_shell() -> PathBuf {
    std::env::var_os("SHELL")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/bin/sh"))
}

/// v1 `PARTIAL_LINE_MAX_LENGTH` (`ProjectSetupScriptRunner.ts:143`): an unterminated line is cut
/// here, so a script printing without newlines cannot grow memory.
const PARTIAL_LINE_MAX: usize = 4_096;
/// After the shell exits, how long its pipes are still read: a background child it started may
/// hold them open for as long as it runs.
const EXIT_DRAIN: Duration = Duration::from_secs(1);

/// Runs the script until its shell exits. Each output line goes to `on_line`. Dropping the
/// future kills the script's process group; once the shell has exited, anything it left running
/// in the background is left alone (as v1's terminal does).
#[cfg(unix)]
pub async fn run_setup_script(
    shell: &Path,
    script: &ProjectScriptSpec,
    project_root: &Path,
    worktree: &Path,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    let started = Instant::now();
    let mut cmd = Command::new(shell);
    cmd.arg("-l")
        .arg("-c")
        .arg(&script.command)
        .current_dir(worktree);
    for (k, v) in setup_script_env(project_root, Some(worktree)) {
        cmd.env(k, v);
    }
    cmd.stdin(Stdio::null()).kill_on_drop(true);
    // Stdout and stderr share one pipe, as in v1's terminal: the script's output is read in the
    // order it was written, so a prompt on one stream always comes before the value on the other.
    let (merged, writer) = std::io::pipe()?;
    cmd.stdout(Stdio::from(writer.try_clone()?))
        .stderr(Stdio::from(writer));
    cmd.process_group(0);
    // The person's own setup commands (often npm or pnpm): no inspector from the host's environment.
    goat2_engine_api::node_inspector::remove_inspector_node_options(cmd.as_std_mut(), true);
    let mut child = cmd.spawn()?;
    // The command holds the parent's copies of the pipe's write end; without them the reader sees
    // the end of output once the script (and anything it left running) closes its own.
    drop(cmd);
    let mut guard = GroupGuard::new(child.id());
    let mut readers = Vec::new();
    // One redaction state for all output.
    let state = Arc::new(std::sync::Mutex::new(super::redact::LineState::default()));
    // Cleared once the run is over: later output (from anything the script left running) is
    // still read, so its writers never hit a closed pipe, but no longer logged.
    let forward = Arc::new(std::sync::atomic::AtomicBool::new(true));
    // Stops logging on every way out: the end of the run, an error, or the future being dropped.
    let stop_logging = StopLogging {
        state: state.clone(),
        forward: forward.clone(),
    };
    readers.push(tokio::spawn(read_lines(
        tokio::net::unix::pipe::Receiver::from_owned_fd(std::os::fd::OwnedFd::from(merged))?,
        on_line.clone(),
        state.clone(),
        forward.clone(),
    )));
    let status = child.wait().await?;
    guard.disarm();
    let drain = async {
        for r in &mut readers {
            let _ = r.await;
        }
    };
    let _ = tokio::time::timeout(EXIT_DRAIN, drain).await;
    // A background child the script started may still hold the pipe: keep reading (and
    // discarding) until it closes it, so it never gets SIGPIPE; the readers end on their own.
    drop(stop_logging);
    drop(readers);
    Ok(SetupCompletion {
        exit_code: status.code(),
        duration: started.elapsed(),
    })
}

/// Elsewhere the setup script is refused with its reason: GOAT 2 runs it through a login shell
/// with one ordered output pipe and kills its process group on cancel, which this host has only
/// on macOS and Linux so far (Windows shells come with Part 2's Windows support).
#[cfg(not(unix))]
pub async fn run_setup_script(
    _shell: &Path,
    _script: &ProjectScriptSpec,
    _project_root: &Path,
    _worktree: &Path,
    _on_line: Arc<dyn Fn(&str) + Send + Sync>,
) -> std::io::Result<SetupCompletion> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "Setup scripts run on macOS and Linux for now; this host cannot run them yet.",
    ))
}

/// Ends logging for a run when dropped, under the state lock every logged line holds, so no line
/// reaches the log after it.
#[cfg(unix)]
struct StopLogging {
    state: Arc<std::sync::Mutex<super::redact::LineState>>,
    forward: Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(unix)]
impl Drop for StopLogging {
    fn drop(&mut self) {
        let _state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.forward
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(unix)]
async fn read_lines(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
    state: Arc<std::sync::Mutex<super::redact::LineState>>,
    forward: Arc<std::sync::atomic::AtomicBool>,
) {
    let mut lines = LineSplitter::new(PARTIAL_LINE_MAX);
    let mut buf = vec![0u8; 8192];
    let mut sink = |raw: &str, cut: bool| {
        // v1 `stripTerminalControl` (`ProjectSetupScriptRunner.ts:154-160`) happens in the redactor, before
        // it looks for credentials: complete CSI/OSC sequences and control characters are dropped,
        // a leftover escape hides the rest. The line is redacted whole, then cut for display.
        let mut state = state.lock().unwrap();
        let line = super::redact::redact_log_line(raw, &mut state);
        if cut {
            // The dropped rest of the line is unseen: hide what may continue it.
            state.hide_rest();
        }
        // Checked under the lock the run takes to stop logging.
        if !line.trim().is_empty() && forward.load(std::sync::atomic::Ordering::SeqCst) {
            on_line(&line);
        }
    };
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                let state = state.lock().unwrap();
                if forward.load(std::sync::atomic::Ordering::SeqCst) {
                    on_line(&format!(
                        "GOAT could not read the rest of the setup script's output ({}).",
                        e.kind()
                    ));
                }
                drop(state);
                break;
            }
            Ok(n) => {
                lines.push(&buf[..n], &mut sink);
                // A line not finished yet that names a credential (a prompt waiting for its
                // value) hides what follows at once.
                if lines.partial_names_credential() {
                    state.lock().unwrap().hide_rest();
                }
            }
        }
    }
    lines.emit(&mut sink);
}
