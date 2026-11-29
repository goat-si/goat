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
/// (`legacyT3Names.ts:50-55,110-117`), plus the colour settings of `ProjectSetupScriptRunner.ts:543-551`.
pub fn setup_script_env(project_root: &Path, worktree: Option<&Path>) -> Vec<(String, String)> {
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

/// v1 `stripTerminalControl` (`ProjectSetupScriptRunner.ts:154-160`). The line is not cut here: the
/// preparation log redacts it whole (so a PEM opening anywhere in it is seen) and then cuts it
/// for display.
fn clean_line(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        break;
                    }
                }
            }
            continue;
        }
        if c.is_control() && c != '\t' {
            continue;
        }
        out.push(c);
    }
    out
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
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn()?;
    let mut guard = GroupGuard::new(child.id());
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(tokio::spawn(read_lines(out, on_line.clone())));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(tokio::spawn(read_lines(err, on_line.clone())));
    }
    let status = child.wait().await?;
    guard.disarm();
    let drain = async {
        for r in &mut readers {
            let _ = r.await;
        }
    };
    let _ = tokio::time::timeout(EXIT_DRAIN, drain).await;
    for r in readers {
        r.abort();
    }
    Ok(SetupCompletion {
        exit_code: status.code(),
        duration: started.elapsed(),
    })
}

async fn read_lines(
    mut reader: impl tokio::io::AsyncRead + Unpin,
    on_line: Arc<dyn Fn(&str) + Send + Sync>,
) {
    let mut lines = LineSplitter::new(PARTIAL_LINE_MAX);
    let mut buf = vec![0u8; 8192];
    // This stream's own redaction state: the other stream's lines never break its folds.
    let mut state = super::redact::LineState::default();
    let mut sink = |raw: &str, cut: bool| {
        let line = super::redact::redact_log_line(&clean_line(raw), &mut state);
        if cut {
            // The dropped rest of the line is unseen: hide what may continue it.
            state.hide_rest();
        }
        if !line.trim().is_empty() {
            on_line(&line);
        }
    };
    loop {
        match reader.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => lines.push(&buf[..n], &mut sink),
        }
    }
    lines.emit(&mut sink);
}
