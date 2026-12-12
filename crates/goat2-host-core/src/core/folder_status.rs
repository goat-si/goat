//! Folders whose disk checks do not answer (fs_gate) and the host-status watch on them; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// Folders whose disk checks do not answer in time (fs_gate) plus provider state volumes that are
/// unavailable or blocked by OS permissions (e.g. locked external SSD or macOS TCC), as
/// host_status shows them: oldest first, at most 32, each with the hint for this platform.
pub(crate) fn folders_not_responding() -> Vec<goat2_contracts::HostFolderNotResponding> {
    let macos = cfg!(target_os = "macos");
    let entries = goat2_host_worktree::fs_gate::not_responding_folders()
        .into_iter()
        .map(|folder| goat2_contracts::HostFolderNotResponding {
            path: folder.path.to_string_lossy().into_owned(),
            since: chrono::DateTime::<chrono::Utc>::from(folder.since)
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            likely_macos_permission: macos,
            hint: crate::engine::codex::folder_not_responding_hint(macos).to_owned(),
        })
        .collect();
    crate::engine::codex::merge_codex_volume_issues(entries)
}

impl Host {
    /// Wake `subscribe_host_status` subscribers whenever the folders that do not answer change
    /// (fs_gate): at once when a probe times out or a stuck one returns, and within 5 s otherwise
    /// (a backoff that runs out, or a probe whose request was cancelled turning stuck, wakes nobody
    /// by itself; the recheck is one scan of the gate's small map).
    pub(crate) fn spawn_folder_status_watch(&self) {
        let weak = Arc::downgrade(&self.inner);
        let mut changes = goat2_host_worktree::fs_gate::watch_changes();
        let mut volume_changes = crate::engine::codex::watch_codex_volume_issues();
        let task = tokio::spawn(async move {
            let mut last: Vec<(String, String)> = Vec::new();
            loop {
                let listed: Vec<(String, String)> = folders_not_responding()
                    .into_iter()
                    .map(|folder| (folder.path, folder.hint))
                    .collect();
                if listed != last {
                    let Some(inner) = weak.upgrade() else {
                        return;
                    };
                    Host { inner }.notify_host_status();
                    last = listed;
                }
                let recheck = Duration::from_secs(5);
                tokio::select! {
                    changed = changes.changed() => if changed.is_err() { return },
                    changed = volume_changes.changed() => if changed.is_err() { return },
                    _ = tokio::time::sleep(recheck) => crate::engine::codex::recheck_codex_volume_issues().await,
                }
                if weak.strong_count() == 0 {
                    return;
                }
            }
        });
        self.track(&task);
    }
}
