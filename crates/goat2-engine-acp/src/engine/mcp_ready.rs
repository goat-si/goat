//! Holds the first prompt back until the agent has GOAT's tools.
//!
//! `agy` 1.6.3 loads a session's MCP servers while it opens the session, for at most about 5 s. Past that it
//! stops the server and still answers with success. It starts the server again with the next prompt but does not
//! wait for it, so that whole turn runs without `mcp_goat_*` and each call fails with "unknown tool". Opening the same
//! session again before the prompt loads the tools. That request must be identical: `agy` registers a server
//! whose environment changed under another name.
//!
//! GOAT's stdio bridge reports what the agent holds ([goat2_acp_mcp_bridge::ready]).

use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use agent_client_protocol::v1::schema::{EnvVariable, McpServer};
use goat2_acp_mcp_bridge::ready::{READY_DIR_ENV, tools_delivered};

use super::Shared;
use crate::wire::SessionSetup;

/// How long an answered session setup may be ahead of the bridge's report.
const REPORT_GRACE: Duration = Duration::from_millis(500);
const REPORT_POLL: Duration = Duration::from_millis(10);
/// Setups sent again after the first one, and the time all of them may take.
const REPEATS: usize = 2;
const REPEAT_BUDGET: Duration = Duration::from_secs(20);

/// Shown on the first turn of an agent that never loaded GOAT's tools.
pub(super) const MISSING_TOOLS_NOTICE: &str = "The agent started this turn without GOAT's tools because they did not load in time. They usually load by the next turn.";

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ToolsLoad {
    Loaded,
    /// The agent works, without GOAT's tools.
    Missing,
    /// The send gate refused a repeat; nothing was written.
    Refused,
}

/// The private folder of one handshake that the bridge reports in; removed with this value.
pub(super) struct McpReady {
    dir: PathBuf,
}

impl McpReady {
    /// Names a new ready folder in the environment of GOAT's stdio server. Call it once, before the first
    /// setup. None without a stdio server (nothing would report), or when no private folder can be made: the
    /// session then opens unchecked, as for every other agent.
    pub(super) fn arm(servers: &mut [McpServer]) -> Option<Self> {
        let server = servers.iter_mut().find_map(|server| match server {
            McpServer::Stdio(stdio) if stdio.name == crate::mcp::SERVER_NAME => Some(stdio),
            _ => None,
        })?;
        let dir =
            std::env::temp_dir().join(format!("goat2-mcp-ready-{}", uuid::Uuid::new_v4().simple()));
        goat2_engine_api::private_fs::create_private_dir_all(&dir).ok()?;
        server.env.push(EnvVariable::new(
            READY_DIR_ENV,
            dir.to_string_lossy().into_owned(),
        ));
        Some(Self { dir })
    }

    /// After a successful setup: waits for the tools, sending the setup again while they are missing. The
    /// session is open by now, so a repeat that fails only ends the attempts.
    pub(super) async fn load<F, Fut>(&self, shared: &Shared, repeat: Option<F>) -> ToolsLoad
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<SessionSetup, agent_client_protocol::Error>>,
    {
        let deadline = tokio::time::Instant::now() + REPEAT_BUDGET;
        for _ in 0..REPEATS {
            if self.reported().await {
                return ToolsLoad::Loaded;
            }
            let Some(repeat) = repeat
                .as_ref()
                .filter(|_| tokio::time::Instant::now() < deadline)
                .filter(|_| !shared.stopping.load(Ordering::SeqCst))
            else {
                return ToolsLoad::Missing;
            };
            let answer = tokio::time::timeout_at(deadline, repeat()).await;
            if shared.send_refused.load(Ordering::SeqCst) {
                return ToolsLoad::Refused;
            }
            if !matches!(answer, Ok(Ok(_))) {
                return ToolsLoad::Missing;
            }
        }
        if self.reported().await {
            ToolsLoad::Loaded
        } else {
            ToolsLoad::Missing
        }
    }

    async fn reported(&self) -> bool {
        let deadline = tokio::time::Instant::now() + REPORT_GRACE;
        while !tools_delivered(&self.dir) {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(REPORT_POLL).await;
        }
        true
    }
}

impl Drop for McpReady {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use serde_json::json;

    use super::super::test_support::{active_turn, test_shared};
    use super::*;

    /// The turn exists before its prompt is written, and a refused prompt discards it. Session metadata can
    /// arrive in between, so it must not use up the warning.
    #[tokio::test]
    async fn the_warning_waits_for_an_update_only_a_received_prompt_causes() {
        let (shared, mut events) = test_shared();
        {
            let mut state = shared.state.lock().unwrap();
            state.turn = Some(active_turn(1, "go"));
            state.goat_tools_missing = true;
        }
        let update = |update: serde_json::Value| json!({"sessionId": "sess-1", "update": update});
        shared.on_session_update(&update(
            json!({"sessionUpdate": "available_commands_update", "availableCommands": []}),
        ));
        assert!(shared.state.lock().unwrap().goat_tools_missing);

        let chunk = update(
            json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}}),
        );
        shared.on_session_update(&chunk);
        shared.on_session_update(&chunk);
        let mut warnings = 0;
        while let Ok(event) = events.try_recv() {
            warnings += usize::from(format!("{event:?}").contains("without GOAT's tools"));
        }
        assert!(!shared.state.lock().unwrap().goat_tools_missing);
        assert_eq!(warnings, 1);
    }

    /// A repeat written after the budget ended would still run in the agent beside the first prompt.
    #[tokio::test(start_paused = true)]
    async fn no_repeat_is_sent_once_the_budget_is_spent() {
        let (shared, _events) = test_shared();
        let dir = tempfile::tempdir().unwrap();
        let ready = McpReady {
            dir: dir.path().join("ready"),
        };
        let sent = AtomicUsize::new(0);
        let slow_repeat = || async {
            sent.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(REPEAT_BUDGET - REPORT_GRACE - Duration::from_millis(100)).await;
            Ok(SessionSetup::default())
        };
        assert_eq!(
            ready.load(&shared, Some(slow_repeat)).await,
            ToolsLoad::Missing
        );
        assert_eq!(sent.load(Ordering::SeqCst), 1);
    }
}
