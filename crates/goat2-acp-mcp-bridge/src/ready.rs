//! Tells GOAT that an agent holds GOAT's tools.
//!
//! An ACP agent loads the MCP servers of a session itself. `agy` gives up after about 5 s and still answers
//! `session/resume` with success, so the answer does not say whether the tools are there. The bridge knows:
//! it delivered `tools/list`, and the agent has not closed it. While both hold, the bridge keeps one locked file
//! in the folder GOAT names in [READY_DIR_ENV]. The system drops the lock when the process ends, so a bridge
//! that was killed before it could remove its file does not count.

use std::{
    fs::{File, TryLockError},
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use serde_json::Value;

/// The folder a bridge keeps its file in; GOAT makes and removes it.
pub const READY_DIR_ENV: &str = "GOAT_ACP_MCP_READY_DIR";

enum Phase {
    Waiting,
    Delivered { _locked: File, path: PathBuf },
    Closed,
}

/// One bridge's file in the ready folder.
pub struct ToolsReady {
    dir: PathBuf,
    phase: Mutex<Phase>,
}

impl ToolsReady {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            phase: Mutex::new(Phase::Waiting),
        }
    }

    /// [Self::new] for the folder in [READY_DIR_ENV], if GOAT named one.
    pub fn from_env() -> Option<Self> {
        std::env::var_os(READY_DIR_ENV)
            .filter(|dir| !dir.is_empty())
            .map(Self::new)
    }

    /// The agent has GOAT's tools: called after a `tools/list` result was written and flushed. Does nothing once
    /// the agent closed the bridge, or when the folder is gone (GOAT only looks while a session opens).
    pub fn delivered(&self) {
        let mut phase = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
        if !matches!(*phase, Phase::Waiting) {
            return;
        }
        let path = self.dir.join(std::process::id().to_string());
        // GOAT's look at the file holds the lock for an instant, so wait for it.
        if let Ok(file) = File::create(&path)
            && file.lock().is_ok()
        {
            *phase = Phase::Delivered {
                _locked: file,
                path,
            };
        }
    }

    /// The agent closed the bridge: its tools are gone, and a result still on its way does not count.
    pub fn closed(&self) {
        let mut phase = self.phase.lock().unwrap_or_else(PoisonError::into_inner);
        if let Phase::Delivered { path, .. } = std::mem::replace(&mut *phase, Phase::Closed) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Whether `message` answers `tools/list`; no other MCP result has a `tools` array.
pub(crate) fn is_tool_list(message: &Value) -> bool {
    message
        .pointer("/result/tools")
        .is_some_and(Value::is_array)
}

/// Whether a live bridge that delivered GOAT's tools keeps its file in `dir`.
pub fn tools_delivered(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            File::open(entry.path())
                .is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_tools_count_from_delivery_until_the_bridge_is_closed() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = ToolsReady::new(dir.path());
        assert!(!tools_delivered(dir.path()));
        bridge.delivered();
        assert!(tools_delivered(dir.path()));
        bridge.closed();
        assert!(!tools_delivered(dir.path()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_list_delivered_after_the_agent_closed_the_bridge_does_not_count() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = ToolsReady::new(dir.path());
        bridge.closed();
        bridge.delivered();
        assert!(!tools_delivered(dir.path()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_file_left_by_a_killed_bridge_does_not_count() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("4242"), b"").unwrap();
        assert!(!tools_delivered(dir.path()));
    }

    #[test]
    fn a_missing_folder_is_never_made() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        ToolsReady::new(&gone).delivered();
        assert!(!gone.exists());
        assert!(!tools_delivered(&gone));
    }

    #[test]
    fn only_a_tool_list_result_is_one() {
        assert!(is_tool_list(&json!({"id": 1, "result": {"tools": []}})));
        for other in [
            json!({"id": 1, "result": {"content": []}}),
            json!({"id": 1, "result": {"capabilities": {"tools": {}}}}),
            json!({"id": 1, "error": {"code": -32603, "message": "tools"}}),
        ] {
            assert!(!is_tool_list(&other), "{other}");
        }
    }
}
