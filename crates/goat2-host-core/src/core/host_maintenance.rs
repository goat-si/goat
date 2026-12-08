//! Dev import, active-run watch, provider session restarts and engine memory sampling on [Host]; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

impl Host {
    /// Current Dev-to-Nightly/Release import availability and one-time prompt state.
    pub fn dev_import_status(&self) -> Option<goat2_contracts::DevImportStatus> {
        // Fresh hosts auto-create the default main GOAT bot thread at startup; only count
        // user-created threads or a main bot thread with activity as non-fresh.
        let has_threads = self.inner.store.cards().iter().any(|card| {
            let is_untouched_default_main_bot = card.kind == goat2_contracts::ThreadKind::Bot
                && card.bot_id.as_ref().map(|b| b.as_str()) == Some("goat")
                && card.latest_user_message_at.is_none()
                && card.active_run_id.is_none()
                && card.latest_run_outcome.is_none()
                && card.latest_run_completed_at.is_none()
                && card.latest_answer_excerpt.is_empty();
            !is_untouched_default_main_bot
        });
        crate::dev_import::status(
            &self.inner.opts.data_dir,
            self.inner.opts.dev_data_dir.as_deref(),
            has_threads,
        )
    }

    /// Person-only import from the local GOAT 2 (Dev) data directory.
    ///
    /// P0-01.8 (v1 #3973): the import can turn memory off on a live host, so it runs under the
    /// memory send fence like the settings change: it waits (bounded) for provider writes that
    /// carry memory to finish and holds new ones until the imported settings are applied; when
    /// such a write does not finish in time the import is refused and nothing is imported.
    pub async fn import_from_dev(
        &self,
    ) -> Result<goat2_contracts::DevImportReport, crate::dev_import::DevImportError> {
        let Some(memory_fence) = self.inner.memory.send_fence_pause().await else {
            return Err(crate::dev_import::DevImportError::Internal(
                "Nothing was imported: a provider write that carries memory is still in progress. Try again."
                    .into(),
            ));
        };
        let host = self.clone();
        // The fence moves into the blocking task: a cancelled caller cannot release it while the
        // import still runs (a running blocking task is not cancelled with its awaiting future).
        tokio::task::spawn_blocking(move || {
            let _memory_fence = memory_fence;
            let _guard = host
                .inner
                .dev_import_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let result = crate::dev_import::run_import(
                &host,
                &host.inner.opts.data_dir,
                host.inner.opts.dev_data_dir.as_deref(),
            );
            host.notify_host_status();
            result
        })
        .await
        .map_err(|e| crate::dev_import::DevImportError::Internal(format!("dev import join: {e}")))?
    }

    /// Person-only dismissal of the one-time first-run offer to import from GOAT 2 (Dev).
    pub fn dismiss_dev_import_offer(&self) -> Result<(), crate::dev_import::DevImportError> {
        let _guard = self
            .inner
            .dev_import_lock
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        crate::dev_import::dismiss_offer(
            &self.inner.opts.data_dir,
            self.inner.opts.dev_data_dir.as_deref(),
        )?;
        self.notify_host_status();
        Ok(())
    }

    /// Admitted runs include parked runs: they remain running in v1's activity projection.
    pub fn watch_active_runs(&self) -> tokio::sync::watch::Receiver<usize> {
        self.inner.sched.watch_active()
    }

    /// PRD providers P9 (`restart_provider_sessions`): stop every live engine session of
    /// `instance_id` whose thread is idle (no run, no start in flight) and whose program changed
    /// since it started ([crate::engine::EngineSession::program_status] Stale), under the idle
    /// stop's conditions (no open runless request or session sign-in, no running engine
    /// subagent, no queued engine continuation). Each thread's actor decides on its own state; a
    /// busy thread is skipped and restarts before its next turn instead. Each actor has
    /// [HostOptions::restart_stale_deadline] to answer, so one actor stuck in its current
    /// message cannot hold the answer for every thread: a late answer counts as not stopped,
    /// and an actor that reads the ask after the deadline leaves its session alone. The next
    /// turn of a stopped thread starts a new process that resumes the engine thread. Returns how
    /// many sessions were stopped.
    pub async fn restart_stale_sessions(&self, instance_id: &str) -> usize {
        let live: Vec<ThreadId> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .keys()
            .cloned()
            .collect();
        // A thread's provider instance is fixed once it has an input, so the card names the
        // instance its session runs on.
        let threads = live.into_iter().filter(|id| {
            self.inner
                .store
                .card(id)
                .is_some_and(|c| c.engine.provider_instance_id.as_str() == instance_id)
        });
        let deadline = tokio::time::Instant::now() + self.inner.opts.restart_stale_deadline;
        let mut asks = tokio::task::JoinSet::new();
        for id in threads {
            let (tx, rx) = oneshot::channel();
            if self.send_if_live(&id, Msg::RestartIfStale(tx)) {
                // At the deadline the receiver drops, which tells the actor nobody waits.
                asks.spawn(tokio::time::timeout_at(deadline, rx));
            }
        }
        let (mut stopped, mut timed_out) = (0, 0);
        while let Some(answer) = asks.join_next().await {
            match answer {
                Ok(Ok(Ok(Ok(true)))) => stopped += 1,
                Ok(Err(_elapsed)) => timed_out += 1,
                _ => {}
            }
        }
        if timed_out > 0 {
            tracing::warn!(
                instance = instance_id,
                timed_out,
                stopped,
                "restarting stale engine sessions: some threads were busy past the deadline and were not stopped"
            );
        }
        stopped
    }

    /// Interrupt active runs and shut down warm engine sessions bound to `instance_id` before
    /// signing that provider instance out, preventing live agent processes (e.g. `agy acp`) from
    /// refreshing and rewriting stale OAuth credentials back onto disk after logout.
    pub async fn stop_sessions_for_instance(&self, instance_id: &str) -> usize {
        let mut live: std::collections::HashSet<ThreadId> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .keys()
            .cloned()
            .collect();
        live.extend(self.inner.actors.lock().expect("actors").keys().cloned());
        let threads: Vec<ThreadId> = live
            .into_iter()
            .filter(|id| {
                self.inner
                    .store
                    .card(id)
                    .is_some_and(|c| c.engine.provider_instance_id.as_str() == instance_id)
            })
            .collect();
        if threads.is_empty() {
            return 0;
        }
        let deadline = tokio::time::Instant::now() + self.inner.opts.restart_stale_deadline;
        let mut asks = tokio::task::JoinSet::new();
        for id in threads {
            let (tx, rx) = oneshot::channel();
            if self.send_if_live(&id, actor::Msg::StopForProviderLogout(tx)) {
                asks.spawn(tokio::time::timeout_at(deadline, rx));
            }
        }
        let mut stopped = 0;
        while let Some(answer) = asks.join_next().await {
            if matches!(answer, Ok(Ok(Ok(true)))) {
                stopped += 1;
            }
        }
        stopped
    }

    /// Sample every live engine group once (idle-stopped processes have no session).
    pub fn sample_memory(&self) {
        self.sample_memory_with_snapshot(read_os_group_rss_snapshot);
    }

    /// Like [Self::sample_memory], taking a caller-supplied O(1) process-table snapshot function
    /// (maps Unix `pgid -> total RSS bytes`) for sessions with `uses_os_group_rss() == true`.
    pub fn sample_memory_with_snapshot<F>(&self, snapshot_os: F)
    where
        F: FnOnce() -> Option<HashMap<u32, u64>>,
    {
        self.sample_memory_inner(snapshot_os, None);
    }

    pub(super) fn sample_memory_inner<F>(
        &self,
        snapshot_os: F,
        cancelled: Option<&std::sync::atomic::AtomicBool>,
    ) where
        F: FnOnce() -> Option<HashMap<u32, u64>>,
    {
        let is_cancelled =
            || cancelled.is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire));
        if is_cancelled() {
            return;
        }
        let limit = self.inner.opts.memory_limit_bytes;
        let sessions: Vec<_> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .iter()
            .map(|(id, (pgen, s))| (id.clone(), *pgen, s.clone()))
            .collect();
        if sessions.is_empty() {
            return;
        }
        let needs_os_snapshot = sessions.iter().any(|(_, _, s)| {
            s.uses_os_group_rss() && s.process_group_id().is_some_and(|pgid| pgid > 0)
        });
        let os_snapshot = if needs_os_snapshot {
            snapshot_os()
        } else {
            None
        };
        if is_cancelled() {
            return;
        }
        for (id, pgen, session) in sessions {
            if is_cancelled() {
                return;
            }
            let bytes = if session.uses_os_group_rss() {
                let Some(pgid) = session
                    .process_group_id()
                    .and_then(|g| u32::try_from(g).ok())
                    .filter(|&g| g > 0)
                else {
                    continue;
                };
                let Some(ref table) = os_snapshot else {
                    continue;
                };
                table.get(&pgid).copied().unwrap_or(0)
            } else {
                let Some(bytes) = session.group_rss_bytes() else {
                    continue;
                };
                bytes
            };
            if is_cancelled() {
                return;
            }
            if bytes > limit {
                self.send(&id, Msg::MemoryLimit { pgen, bytes });
            } else if bytes.saturating_mul(100)
                >= limit.saturating_mul(u64::from(ENGINE_MEMORY_WARN_PERCENT))
                && self
                    .inner
                    .memory_warned
                    .lock()
                    .expect("warned")
                    .insert((id.clone(), pgen))
            {
                self.inner.stall.note(
                    "memory_warning",
                    serde_json::json!({ "thread": id, "rssBytes": bytes, "limitBytes": limit }),
                );
            }
        }
    }
}

/// Read resident set size (bytes) summed by process group id in one O(1) `/bin/ps` invocation.
#[cfg(unix)]
pub(super) fn read_os_group_rss_snapshot() -> Option<HashMap<u32, u64>> {
    let mut ps = std::process::Command::new("/bin/ps");
    ps.args(["-A", "-o", "pgid=,rss="])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // std output()'s stdio, spawned under the host's spawn lock (goat2_engine_api::spawn_guard);
    // the wait runs outside it.
    let output = goat2_engine_api::spawn_guard::spawn_locked(|| ps.spawn())
        .and_then(std::process::Child::wait_with_output)
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut totals: HashMap<u32, u64> = HashMap::new();
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let (Some(group), Some(rss)) = (fields.next(), fields.next()) else {
            continue;
        };
        let (Ok(pgid), Ok(rss_kib)) = (group.parse::<u32>(), rss.parse::<u64>()) else {
            continue;
        };
        if pgid == 0 {
            continue;
        }
        let entry = totals.entry(pgid).or_insert(0);
        *entry = entry.saturating_add(rss_kib.saturating_mul(1024));
    }
    Some(totals)
}

#[cfg(not(unix))]
pub(super) fn read_os_group_rss_snapshot() -> Option<HashMap<u32, u64>> {
    None
}
