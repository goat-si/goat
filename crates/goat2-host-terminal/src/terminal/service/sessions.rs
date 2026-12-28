//! The persisted session list and the reaping of orphaned terminals it drives.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};

use super::super::client::HcError;
use super::close::{is_missing_managed_worktree, normalize_path_for_match};
use super::{
    LABEL_DATA, PersistedTerminal, SESSIONS_FILE, TerminalError, TerminalInfo, TerminalService,
};

impl TerminalService {
    fn sessions_file(&self) -> PathBuf {
        self.config.data_dir.join(SESSIONS_FILE)
    }

    /// True when `<data_dir>/terminal-sessions.json` records at least one prior terminal session
    /// (or exists with unreadable contents, failing safe so startup runs a cleanup sweep).
    pub fn has_persisted_sessions(&self) -> bool {
        let _guard = self
            .sessions_file_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.sessions_file();
        match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Vec<PersistedTerminal>>(&bytes) {
                Ok(list) => !list.is_empty(),
                Err(_) => true,
            },
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(_) => true,
        }
    }

    fn read_persisted_sessions_locked(&self) -> Vec<PersistedTerminal> {
        let Ok(bytes) = std::fs::read(self.sessions_file()) else {
            return Vec::new();
        };
        serde_json::from_slice(&bytes).unwrap_or_default()
    }

    fn write_persisted_sessions_locked(&self, entries: &[PersistedTerminal]) {
        let path = self.sessions_file();
        if entries.is_empty() {
            let _ = std::fs::remove_file(&path);
            return;
        }
        if !self.config.data_dir.is_dir() {
            return;
        }
        let Ok(bytes) = serde_json::to_vec_pretty(entries) else {
            return;
        };
        let tmp = self.config.data_dir.join(format!(
            "{SESSIONS_FILE}.tmp.{}.{}",
            std::process::id(),
            self.next_epoch.fetch_add(1, Ordering::Relaxed)
        ));
        if std::fs::write(&tmp, bytes).is_ok() && std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    pub(super) fn record_persisted_session(&self, info: &TerminalInfo) {
        if !self.config.data_dir.is_dir() {
            return;
        }
        let _guard = self
            .sessions_file_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut entries = self.read_persisted_sessions_locked();
        let entry = PersistedTerminal {
            address: info.address.clone(),
            thread_id: info.thread_id.clone(),
            cwd: info.cwd.clone(),
        };
        if let Some(slot) = entries.iter_mut().find(|e| e.address == entry.address) {
            *slot = entry;
        } else {
            entries.push(entry);
        }
        self.write_persisted_sessions_locked(&entries);
    }

    pub(super) fn forget_persisted_sessions(
        &self,
        should_remove: impl Fn(&PersistedTerminal) -> bool,
    ) {
        let _guard = self
            .sessions_file_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = self.sessions_file();
        if !path.exists() {
            return;
        }
        let mut entries = self.read_persisted_sessions_locked();
        let before = entries.len();
        entries.retain(|e| !should_remove(e));
        if entries.len() != before || entries.is_empty() {
            self.write_persisted_sessions_locked(&entries);
        }
    }

    fn persisted_session_addresses(&self) -> HashSet<String> {
        let _guard = self
            .sessions_file_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.read_persisted_sessions_locked()
            .into_iter()
            .map(|e| e.address)
            .collect()
    }

    /// Reconcile `terminal-sessions.json` after an orphan sweep without clobbering terminals
    /// opened concurrently while the sweep was in flight:
    /// - Confirmed-reaped addresses are always removed.
    /// - Pre-sweep entries (`pre_sweep_addresses`) stay only if still present in `kept`.
    /// - Entries opened after the sweep began (`!pre_sweep_addresses.contains(&e.address)`) are
    ///   preserved intact.
    /// - Any owned `kept` terminal not yet persisted is upserted.
    fn reconcile_persisted_sessions(
        &self,
        pre_sweep_addresses: &HashSet<String>,
        reaped_addresses: &HashSet<String>,
        kept: &[TerminalInfo],
    ) {
        let _guard = self
            .sessions_file_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let kept_set: HashSet<&str> = kept.iter().map(|t| t.address.as_str()).collect();
        let mut entries = self.read_persisted_sessions_locked();
        entries.retain(|e| {
            if reaped_addresses.contains(&e.address) {
                return false;
            }
            kept_set.contains(e.address.as_str()) || !pre_sweep_addresses.contains(&e.address)
        });
        for terminal in kept {
            let updated = PersistedTerminal {
                address: terminal.address.clone(),
                thread_id: terminal.thread_id.clone(),
                cwd: terminal.cwd.clone(),
            };
            if let Some(slot) = entries.iter_mut().find(|e| e.address == updated.address) {
                *slot = updated;
            } else {
                entries.push(updated);
            }
        }
        self.write_persisted_sessions_locked(&entries);
    }

    /// Reaps terminals owned by this host (`goat2.data=<this host's data_dir>` + `goat2.thread`)
    /// left orphaned in `herdr-core` across a host restart or crash:
    /// - any owned terminal whose thread no longer exists or is archived (`!is_live_thread(tid)`),
    /// - any owned terminal whose `cwd` points inside this host's managed `worktrees/` directory
    ///   at a folder that no longer exists on disk.
    ///
    /// Never spawns a stopped `herdr-core` daemon, never touches terminals without this host's exact
    /// ownership labels, cleans up stale persisted session metadata without clobbering concurrent
    /// opens, and is bounded by a timeout so a wedged daemon never stalls startup.
    pub async fn reap_orphan_terminals(
        &self,
        is_live_thread: impl Fn(&str) -> bool,
    ) -> Result<usize, TerminalError> {
        const REAP_ORPHANS_TIMEOUT: Duration = Duration::from_secs(5);
        self.reap_orphan_terminals_with_timeout(is_live_thread, REAP_ORPHANS_TIMEOUT)
            .await
    }

    pub async fn reap_orphan_terminals_with_timeout(
        &self,
        is_live_thread: impl Fn(&str) -> bool,
        timeout: Duration,
    ) -> Result<usize, TerminalError> {
        let managed_worktrees_root =
            normalize_path_for_match(&self.config.data_dir.join("worktrees"));
        let pre_sweep_addresses = self.persisted_session_addresses();
        let mut first_error: Option<TerminalError> = None;
        let mut reaped = 0usize;
        let daemon_reap = async {
            match self.try_existing_client().await {
                Ok(Some(client)) => {
                    match client
                        .call(
                            "terminal.list",
                            json!({"all": true, "labels": {LABEL_DATA: &*self.owner.data_label}}),
                        )
                        .await
                    {
                        Ok(result) => {
                            // Strictly filter via `self.owner.info` so we never touch foreign or
                            // unlabelled terminals. Evaluate `is_live_thread` after listing so
                            // threads created concurrently after startup are never misclassified.
                            let owned: Vec<TerminalInfo> = result
                                .get("terminals")
                                .and_then(Value::as_array)
                                .into_iter()
                                .flatten()
                                // Servers of projects outlive the threads that started them.
                                .filter(|record| !super::server_ops::server_record(record))
                                .filter_map(|r| self.owner.info(r))
                                .collect();
                            let mut kept = Vec::new();
                            let mut orphans = Vec::new();
                            for terminal in owned {
                                let orphan = !is_live_thread(&terminal.thread_id)
                                    || is_missing_managed_worktree(
                                        &terminal.cwd,
                                        &managed_worktrees_root,
                                    );
                                if orphan {
                                    orphans.push(terminal);
                                } else {
                                    kept.push(terminal);
                                }
                            }
                            let mut reaped_addresses = HashSet::new();
                            for terminal in orphans {
                                match self.close_with_client(&client, &terminal.address).await {
                                    Ok(()) => {
                                        reaped += 1;
                                        reaped_addresses.insert(terminal.address.clone());
                                        if terminal.is_tui && !is_live_thread(&terminal.thread_id) {
                                            let _ = self.remove_tui_marker(&terminal.thread_id);
                                        }
                                    }
                                    Err(TerminalError::Core(HcError::Rpc { kind, .. }))
                                        if kind == "not_found" =>
                                    {
                                        reaped_addresses.insert(terminal.address);
                                    }
                                    Err(err) => {
                                        if first_error.is_none() {
                                            first_error = Some(err);
                                        }
                                        kept.push(terminal);
                                    }
                                }
                            }
                            self.reconcile_persisted_sessions(
                                &pre_sweep_addresses,
                                &reaped_addresses,
                                &kept,
                            );
                        }
                        Err(err) => {
                            first_error = Some(err.into());
                        }
                    }
                }
                Ok(None) => {
                    // No daemon is listening (e.g. after reboot): prune stale pre-sweep entries
                    // without dropping anything opened concurrently.
                    self.reconcile_persisted_sessions(&pre_sweep_addresses, &HashSet::new(), &[]);
                }
                Err(err) => {
                    first_error = Some(err.into());
                }
            }
        };
        if tokio::time::timeout(timeout, daemon_reap).await.is_err() && first_error.is_none() {
            first_error = Some(TerminalError::Core(HcError::Unavailable(
                "terminal daemon timed out while reaping orphan terminals".into(),
            )));
        }
        let persisted_live = self.persisted_session_addresses();
        let forgotten = {
            let mut registry = self
                .registry
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let forgotten = registry.forget_where(|attached| {
                !is_live_thread(&attached.thread_id)
                    || is_missing_managed_worktree(&attached.cwd, &managed_worktrees_root)
            });
            registry.prune_controls_outside(&persisted_live);
            forgotten
        };
        if !forgotten.is_empty() {
            let mut gens = self
                .generations
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for address in &forgotten {
                gens.remove(address);
            }
        }
        match first_error {
            Some(err) => Err(err),
            None => Ok(reaped),
        }
    }
}
