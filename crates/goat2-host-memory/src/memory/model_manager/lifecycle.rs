use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use goat2_contracts::{MemorySemanticState, MemorySemanticStatus};
use goat2_memory::semantic::{BekkoOnnxEmbedder, Embedder};
use tokio::time::Instant;

use super::{BEKKO_ESTIMATED_RAM_BYTES, BekkoModelManager};

fn is_failed_state(state: MemorySemanticState) -> bool {
    matches!(
        state,
        MemorySemanticState::Error | MemorySemanticState::FallbackFtsOnly
    )
}

impl BekkoModelManager {
    fn last_used_elapsed(&self) -> Duration {
        self.last_used_at
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .elapsed()
    }

    /// Pass the warm, enabled embedder to `f`, or `None` for Exact and FTS5 only.
    pub fn with_ready_embedder<R>(&self, f: impl FnOnce(Option<&dyn Embedder>) -> R) -> R {
        if !self.is_vector_ready() {
            return f(None);
        }
        // Give waiting searches a chance to take the lock between rebuild batches.
        let yield_until = std::time::Instant::now() + Duration::from_millis(5);
        while self.search_waiters.load(Ordering::SeqCst) > 0
            && std::time::Instant::now() < yield_until
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        self.run_with_embedder(self.lock_embedder(), f)
    }

    /// Wait up to `wait` for a busy embedder, then fall back to Exact and FTS5 with `None`.
    /// Pass elapsed time to `f` so search can reduce its remaining budget.
    pub fn with_ready_embedder_within<R>(
        &self,
        wait: Duration,
        f: impl FnOnce(Option<&dyn Embedder>, Duration) -> R,
    ) -> R {
        if !self.is_vector_ready() {
            return f(None, Duration::ZERO);
        }
        let started = std::time::Instant::now();
        self.search_waiters.fetch_add(1, Ordering::SeqCst);
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }
        let waiting = Waiting(&self.search_waiters);
        let guard = loop {
            match self.embedder.try_lock() {
                Ok(guard) => break Some(guard),
                Err(std::sync::TryLockError::Poisoned(p)) => break Some(p.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) if started.elapsed() >= wait => {
                    break None;
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        };
        drop(waiting);
        let waited = started.elapsed();
        match guard {
            Some(guard) => self.run_with_embedder(guard, |emb| f(emb, waited)),
            None => f(None, waited),
        }
    }

    fn run_with_embedder<R>(
        &self,
        guard: std::sync::MutexGuard<'_, BekkoOnnxEmbedder>,
        f: impl FnOnce(Option<&dyn Embedder>) -> R,
    ) -> R {
        let mut guard = guard;
        self.touch_used();
        let out = if guard.is_ready() {
            f(Some(&*guard as &dyn Embedder))
        } else {
            f(None)
        };
        // Stamp before unlocking so even a long embedding gets the full idle interval.
        self.touch_used();
        // After a worker crash or timeout, publish ReadyUnloaded. The next search rewarms in
        // the background while Exact and FTS5 remain available.
        if self.loaded.load(Ordering::SeqCst) && !guard.is_ready() {
            self.unload_locked(&mut guard);
            drop(guard);
            goat2_host_kit::heap::release_free_heap();
        }
        out
    }

    /// Installs a lock-free/cheap predicate reporting whether host memory pressure is active.
    pub fn set_memory_pressure_probe(&self, probe: Arc<dyn Fn() -> bool + Send + Sync>) {
        *self
            .memory_pressure_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Some(probe);
    }

    /// Suppress automatic prewarm and vector sync for at least `duration` under pressure.
    pub fn suppress_prewarm_for(&self, duration: Duration) {
        let until = std::time::Instant::now() + duration;
        let mut slot = self
            .pressure_suppress_until
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if slot.is_none_or(|cur| until > cur) {
            *slot = Some(until);
        }
    }

    /// Includes watchdog suppression after pressure subsides.
    pub fn is_memory_pressure_active(&self) -> bool {
        let suppressed = {
            let mut slot = self
                .pressure_suppress_until
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(until) = *slot {
                if std::time::Instant::now() < until {
                    true
                } else {
                    *slot = None;
                    false
                }
            } else {
                false
            }
        };
        if suppressed {
            return true;
        }
        let probe = self
            .memory_pressure_probe
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        probe.is_some_and(|p| p())
    }

    /// Run one pressure unload at a time off-thread and suppress prewarm for `suppress_for`.
    /// Safe for synchronous watchdog hooks.
    pub fn trigger_pressure_unload(self: &Arc<Self>, suppress_for: Duration) {
        self.suppress_prewarm_for(suppress_for);
        // A held embedder can be a load in progress: the unload then waits for it.
        if !self.loaded.load(Ordering::SeqCst) && self.embedder.try_lock().is_ok() {
            return;
        }
        if self
            .pressure_unload_in_flight
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let mm = Arc::clone(self);
        let run_unload = move || {
            struct ResetGuard<'a>(&'a AtomicBool);
            impl Drop for ResetGuard<'_> {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::SeqCst);
                }
            }
            let _guard = ResetGuard(&mm.pressure_unload_in_flight);
            mm.unload_if_loaded();
        };
        if let Ok(rt) = tokio::runtime::Handle::try_current() {
            rt.spawn_blocking(run_unload);
        } else if std::thread::Builder::new()
            .name("bekko-pressure-unload".to_owned())
            .spawn(run_unload)
            .is_err()
        {
            self.pressure_unload_in_flight
                .store(false, Ordering::SeqCst);
            self.unload_if_loaded();
        }
    }

    fn unload_if_loaded(&self) {
        let mut embedder = self.lock_embedder();
        if self.loaded.load(Ordering::SeqCst) {
            self.unload_locked(&mut embedder);
            drop(embedder);
            goat2_host_kit::heap::release_free_heap();
        }
    }

    /// Moves a failed state (`Error` / `FallbackFtsOnly`) back to `ReadyUnloaded` when the attached
    /// backend says its failure may be retried now ([`goat2_memory::semantic::BekkoInferenceBackend::can_retry_load`]), so the
    /// next search rewarms the model. Returns `true` when it re-armed. The idle reaper calls it.
    pub fn maybe_rearm_after_backend_failure(&self) -> bool {
        if !self.is_enabled() || self.loaded.load(Ordering::SeqCst) {
            return false;
        }
        if !is_failed_state(self.status().state) {
            return false;
        }
        let backend = self
            .backend
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if !backend.is_some_and(|b| b.can_retry_load()) || !self.is_installed_on_disk() {
            return false;
        }
        self.status_tx.send_if_modified(|st| {
            if !is_failed_state(st.state)
                || !self.is_enabled()
                || self.loaded.load(Ordering::SeqCst)
            {
                return false;
            }
            st.state = MemorySemanticState::ReadyUnloaded;
            st.error = None;
            true
        })
    }

    /// Load installed artifacts without downloading. Missing files yield `FallbackFtsOnly`
    /// unless already `Downloading`.
    pub fn prewarm(&self) -> MemorySemanticStatus {
        if !self.is_enabled() {
            return self.status();
        }
        let status = self.prewarm_locked(&mut self.lock_embedder());
        // Parsing tokenizer.json peaks near 400 MB and glibc keeps that heap after the parse.
        goat2_host_kit::heap::release_free_heap();
        status
    }

    fn prewarm_locked(&self, embedder: &mut BekkoOnnxEmbedder) -> MemorySemanticStatus {
        if !self.is_installed_on_disk() {
            self.loaded.store(false, Ordering::SeqCst);
            embedder.unload();
            return self.update_status(|st| {
                st.ram_bytes = 0;
                if self.is_enabled() && st.state != MemorySemanticState::Downloading {
                    st.state = MemorySemanticState::FallbackFtsOnly;
                }
            });
        }
        // Two callers can find the model cold at once; the second must not load it again.
        let result = if !self.is_enabled() || embedder.is_ready() {
            Ok(())
        } else {
            embedder.prewarm().inspect(|()| self.touch_used())
        };
        // Turned off before the lock or during the load, or the host ends.
        if !self.is_enabled() || self.shutting_down.load(Ordering::SeqCst) {
            return self.unload_locked(embedder);
        }
        self.loaded.store(result.is_ok(), Ordering::SeqCst);
        match result {
            Ok(()) => self.update_status(|st| {
                st.state = MemorySemanticState::ReadyWarm;
                st.download_percent = Some(100);
                st.ram_bytes = match embedder.ram_bytes() {
                    0 => BEKKO_ESTIMATED_RAM_BYTES,
                    bytes => bytes,
                };
                st.error = None;
            }),
            Err(err) => {
                let broken = self.has_inference_backend()
                    && embedder.semantic_state() == MemorySemanticState::Error;
                self.update_status(|st| {
                    st.state = if broken {
                        MemorySemanticState::Error
                    } else {
                        MemorySemanticState::FallbackFtsOnly
                    };
                    st.download_percent = Some(100);
                    st.ram_bytes = 0;
                    st.error = Some(err.to_string());
                })
            }
        }
    }

    /// Unloads the model from memory (`ReadyUnloaded`, `ram_bytes = 0`). Waits for a load or an
    /// embedding in progress, so async callers run it on the blocking pool.
    pub fn unload(&self) -> MemorySemanticStatus {
        let status = self.unload_locked(&mut self.lock_embedder());
        goat2_host_kit::heap::release_free_heap();
        status
    }

    /// For a host that ends. It waits for nobody who uses the model: the helper ends when its input
    /// closes, and without a helper a load goes on until the process ends. Nothing is loaded afterwards,
    /// except by a load that has checked the model file already.
    pub fn shut_down(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.cancel_download();
        if let Ok(mut embedder) = self.embedder.try_lock() {
            self.unload_locked(&mut embedder);
        }
    }

    /// Return true on unload after `idle_unload_after` since last embedding, regardless of
    /// sessions. Skip a busy embedder without waiting.
    pub fn maybe_unload_if_idle(&self) -> bool {
        if !self.loaded.load(Ordering::SeqCst) {
            return false;
        }
        if self.last_used_elapsed() < self.idle_unload_after {
            return false;
        }
        let Ok(mut guard) = self.embedder.try_lock() else {
            return false;
        };
        // An embedding may have run and finished between the check above and the lock.
        if self.last_used_elapsed() < self.idle_unload_after {
            return false;
        }
        self.unload_locked(&mut guard);
        drop(guard);
        goat2_host_kit::heap::release_free_heap();
        true
    }

    /// Reaps a loaded model at its idle deadline and retries a failed backend while needed.
    /// Stops when the owning manager is dropped.
    pub fn start_idle_reaper(
        self: &Arc<Self>,
        check_interval: Duration,
    ) -> tokio::task::JoinHandle<()> {
        let weak = Arc::downgrade(self);
        let wake = Arc::clone(&self.reaper_wake);
        let mut status = self.watch_status();
        let interval = check_interval.max(Duration::from_millis(5));
        tokio::spawn(async move {
            let mut retry_at = None;
            loop {
                let Some(mgr) = weak.upgrade() else { break };
                let loaded = mgr.loaded.load(Ordering::SeqCst);
                let deadline = if loaded {
                    retry_at = None;
                    let last = *mgr.last_used_at.lock().unwrap_or_else(|p| p.into_inner());
                    Some((last + mgr.idle_unload_after).max(Instant::now()))
                } else if mgr.is_enabled() && is_failed_state(mgr.status().state) {
                    // The backend exposes only a boolean retry predicate, not its next deadline.
                    Some(*retry_at.get_or_insert_with(|| Instant::now() + interval))
                } else {
                    retry_at = None;
                    None
                };
                drop(mgr);
                tokio::select! {
                    changed = status.changed() => {
                        if changed.is_err() { break; }
                        status.borrow_and_update();
                    }
                    _ = wake.notified() => {}
                    _ = async {
                        match deadline {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending().await,
                        }
                    } => {
                        retry_at = None;
                        let Some(mgr) = weak.upgrade() else { break };
                        #[cfg(test)]
                        mgr.reaper_ticks.fetch_add(1, Ordering::SeqCst);
                        let unload_due = loaded && mgr.last_used_elapsed() >= mgr.idle_unload_after;
                        let rearm_due = !loaded
                            && mgr.is_enabled()
                            && is_failed_state(mgr.status().state);
                        // Offload unload (`guard.unload()`, `malloc_trim(0)`, disk stat) and
                        // backend rearm off the Tokio async worker thread.
                        let unloaded = if unload_due || rearm_due {
                            let mgr_blocking = Arc::clone(&mgr);
                            match tokio::task::spawn_blocking(move || {
                                let unloaded = mgr_blocking.maybe_unload_if_idle();
                                mgr_blocking.maybe_rearm_after_backend_failure();
                                unloaded
                            })
                            .await
                            {
                                Ok(unloaded) => unloaded,
                                Err(err) => {
                                    tracing::warn!(%err, "bekko idle reaper blocking task failed");
                                    false
                                }
                            }
                        } else {
                            false
                        };
                        // A busy embedder can outlive the deadline; wait before trying again.
                        let still_due = mgr.last_used_elapsed() >= mgr.idle_unload_after;
                        if loaded && !unloaded && mgr.loaded.load(Ordering::SeqCst) && still_due {
                            drop(mgr);
                            tokio::select! {
                                _ = tokio::time::sleep(interval) => {},
                                _ = wake.notified() => {},
                                changed = status.changed() => if changed.is_err() { break; },
                            }
                        }
                    }
                }
            }
        })
    }
}
