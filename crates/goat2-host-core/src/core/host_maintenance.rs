//! Dev import, active-run watch, provider session restarts and engine memory sampling on [Host]; moved out of `core/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;

/// How often background work is looked at again while no run holds the machine awake.
const BACKGROUND_WORK_RECHECK: Duration = Duration::from_secs(2);

impl Host {
    /// Current Dev-to-Nightly/Release import availability and one-time prompt state.
    pub fn dev_import_status(&self) -> Option<goat2_contracts::DevImportStatus> {
        // Fresh hosts auto-create the default main GOAT bot thread at startup; only count
        // user-created threads or a main bot thread with activity as non-fresh.
        let has_threads = self.inner.store.any_card(&mut |card| {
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
        let Some(memory_fence) = self.inner.secrets.memory().send_fence_pause().await else {
            return Err(crate::dev_import::DevImportError::Internal(
                "Nothing was imported: a provider write that carries memory is still in progress. Try again."
                    .into(),
            ));
        };
        let host = self.clone();
        // The accounts in it name programs and homes, which only a person may choose while the Vault fence is on.
        let sender = goat2_engine_api::vault_fence::Sender::of_this_task();
        // The fence moves into the blocking task: a cancelled caller cannot release it while the
        // import still runs (a running blocking task is not cancelled with its awaiting future).
        tokio::task::spawn_blocking(move || {
            let _memory_fence = memory_fence;
            let _guard = host
                .inner
                .dev_import_lock
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            let result = sender.run(|| {
                crate::dev_import::run_import(
                    &host,
                    &host.inner.opts.data_dir,
                    host.inner.opts.dev_data_dir.as_deref(),
                )
            });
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

    /// The work that keeps this machine awake: admitted runs (parked ones too: they remain running
    /// in v1's activity projection) and threads whose engine works on after its run, on a native
    /// subagent or a background command.
    pub fn watch_active_runs(&self) -> tokio::sync::watch::Receiver<usize> {
        let mut runs = self.inner.sched.watch_active();
        let now = *runs.borrow_and_update();
        let (active, receiver) = tokio::sync::watch::channel(self.active_work(now));
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return receiver;
        };
        let host = self.downgrade();
        runtime.spawn(async move {
            loop {
                // Nothing announces that background work ended. It needs an engine session, and a
                // session starts only with a run, so without one there is no timer.
                let look_again = {
                    let Some(host) = host.upgrade() else {
                        break;
                    };
                    *runs.borrow() == 0 && !host.inner.sessions.lock().expect("sessions").is_empty()
                };
                tokio::select! {
                    // The reader is gone (most read once).
                    () = active.closed() => break,
                    changed = runs.changed() => {
                        if changed.is_err() {
                            break;
                        }
                    }
                    () = tokio::time::sleep(BACKGROUND_WORK_RECHECK), if look_again => {}
                }
                let Some(host) = host.upgrade() else {
                    break;
                };
                let now = host.active_work(*runs.borrow_and_update());
                active.send_if_modified(|count| std::mem::replace(count, now) != now);
            }
        });
        receiver
    }

    /// `runs` plus the threads with background work and no run of their own.
    fn active_work(&self, runs: usize) -> usize {
        let sessions: Vec<_> = self
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .iter()
            .map(|(id, (_, session))| (id.clone(), session.clone()))
            .collect();
        let mut background: HashSet<ThreadId> = sessions
            .into_iter()
            .filter(|(_, session)| session.has_pending_background_work())
            .map(|(id, _)| id)
            .collect();
        let runtime = self.inner.runtime.lock().expect("runtime");
        background.extend(
            runtime
                .iter()
                .filter(|(_, rt)| rt.live_subagents > 0)
                .map(|(id, _)| id.clone()),
        );
        if runs > 0 {
            // An engine is busy during its own run too, which is counted already.
            background.retain(|id| {
                !runtime
                    .get(id)
                    .is_some_and(|rt| rt.busy || rt.active_run.is_some())
            });
        }
        runs + background.len()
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

    /// Stop sessions bound to `instance_id` before sign-out (holding queues).
    pub async fn stop_sessions_for_instance(&self, instance_id: &str) -> usize {
        self.stop_sessions_for_instance_with(instance_id, actor::Msg::StopForProviderLogout)
            .await
            .stopped
    }

    /// Apply an auth-transition action (`Hold`, `Release`, or `Recycle`) to `id`'s sessions.
    pub async fn auth_transition_sessions(
        &self,
        id: &str,
        mode: goat2_host_engines::AuthStopMode,
    ) -> goat2_host_engines::AuthSessionStopReport {
        self.stop_sessions_for_instance_with(id, move |reply| {
            actor::Msg::StopForProviderAuthChange { mode, reply }
        })
        .await
    }

    async fn stop_sessions_for_instance_with(
        &self,
        instance_id: &str,
        make_msg: impl Fn(oneshot::Sender<bool>) -> actor::Msg,
    ) -> goat2_host_engines::AuthSessionStopReport {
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
            return goat2_host_engines::AuthSessionStopReport::default();
        }
        let deadline = tokio::time::Instant::now() + self.inner.opts.restart_stale_deadline;
        let mut asks = tokio::task::JoinSet::new();
        for id in threads {
            let (tx, rx) = oneshot::channel();
            if self.send_if_live(&id, make_msg(tx)) {
                asks.spawn(tokio::time::timeout_at(deadline, rx));
            }
        }
        let mut report = goat2_host_engines::AuthSessionStopReport::default();
        while let Some(answer) = asks.join_next().await {
            match answer {
                Ok(Ok(Ok(true))) => report.stopped += 1,
                Ok(Err(_elapsed)) => report.timed_out += 1,
                _ => {}
            }
        }
        if report.timed_out > 0 {
            tracing::warn!(
                instance = instance_id,
                timed_out = report.timed_out,
                stopped = report.stopped,
                "stopping provider sessions for auth change timed out for some threads"
            );
        }
        report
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
                && self.inner.secrets.note_memory_warned((id.clone(), pgen))
            {
                self.inner.stall.note(
                    "memory_warning",
                    serde_json::json!({ "thread": id, "rssBytes": bytes, "limitBytes": limit }),
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "host_maintenance_tests.rs"]
mod tests;
