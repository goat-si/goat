//! The computer use helper's service mode (G36): port of the grants path of v1
//! apps/desktop/src/cua/ComputerUseHelper.ts @ 916b5ccc1b2 (probeHelperGrants / helperGrants):
//! the host starts the helper's executable without --mcp, reads its hello line, asks
//! `permissions` (with `prompt` to have macOS show its own Accessibility and Screen Recording
//! prompts for the helper, v1 main.swift permissions(prompt:)), and closes its stdin, which ends it.
//! macOS caches grants per process, so every read starts a fresh helper (v1 main.swift).

use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::driver::HelperApp;

/// The helper's own grants (v1 HelperGrants).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HelperGrants {
    pub accessibility: bool,
    pub screen_recording: bool,
}

impl HelperGrants {
    pub fn complete(&self) -> bool {
        self.accessibility && self.screen_recording
    }
}

/// One answer line is at most this long (v1 maxLineBytes).
const MAX_LINE: usize = 1 << 20;

/// Ask a fresh helper for its grants; with `prompt`, macOS shows its prompts for the missing
/// ones first. None when the helper does not start, refuses, or answers nothing usable by
/// `deadline`.
pub async fn grants(
    app: &HelperApp,
    prompt: bool,
    deadline: tokio::time::Instant,
) -> Option<HelperGrants> {
    let mut command = tokio::process::Command::new(&app.executable);
    command
        .env_clear()
        .envs(std::env::vars().filter(|(k, _)| {
            ["PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG"].contains(&k.as_str())
        }))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    // Its own group, ended with this read (v1 kills -pid; H2+H3 review P2-3). Unix only.
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .spawn()
        .map_err(|e| tracing::warn!(target: "goat2_host::cua::helper", "helper start: {e}"))
        .ok()?;
    // The whole group goes with this read while its leader is still ours (v1 kills -pid; review P2-3).
    let _group = child.id().map(super::driver::ProcessGroup);
    let mut stdin = child.stdin.take()?;
    let mut lines = BufReader::new(child.stdout.take()?).lines();
    let answer = tokio::time::timeout_at(deadline, async {
        let hello: Value = serde_json::from_str(&lines.next_line().await.ok()??).ok()?;
        if hello.get("type").and_then(Value::as_str) != Some("hello")
            || hello.get("bundleId").and_then(Value::as_str) != Some(app.bundle_id.as_str())
        {
            tracing::warn!(target: "goat2_host::cua::helper", "helper did not say hello as {}", app.bundle_id);
            return None;
        }
        let request = json!({"id": "grants", "method": "permissions", "params": {"prompt": prompt}});
        stdin.write_all(format!("{request}\n").as_bytes()).await.ok()?;
        stdin.flush().await.ok()?;
        loop {
            let line = lines.next_line().await.ok()??;
            if line.len() > MAX_LINE {
                return None;
            }
            let Ok(value) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if value.get("id").and_then(Value::as_str) != Some("grants") {
                continue;
            }
            let result = value.get("result")?;
            return Some(HelperGrants {
                accessibility: result.get("accessibility")?.as_bool()?,
                screen_recording: result.get("screenRecording")?.as_bool()?,
            });
        }
    })
    .await
    .ok()
    .flatten();
    // EOF ends the service (v1: "The host owns this process through stdin").
    drop(stdin);
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    answer
}

#[cfg(test)]
mod tests {
    use super::*;

    /// G36 live: a real helper answers its own grants without prompting.
    #[tokio::test]
    #[ignore = "real macOS: needs GOAT2_CUA_HELPER (a built GOAT 2 Computer Use .app)"]
    async fn a_helper_answers_its_own_grants() {
        let app = std::env::var_os(super::super::driver::HELPER_ENV).expect("GOAT2_CUA_HELPER");
        let app = HelperApp::at(std::path::Path::new(&app)).expect("a signed GOAT 2 helper");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let grants = grants(&app, false, deadline).await.expect("grants");
        eprintln!("grants: {grants:?}");
    }
}
