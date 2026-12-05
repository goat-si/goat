//! Bounded filesystem probes for request paths (P0 2026-12-05, macmini). Red step: only the test
//! hook (a folder whose probes hang) and the bounds the regression test names.

use std::time::Duration;

/// How long one probe of a folder may take before the request answers "not responding".
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// At most this many probes of one folder run at once.
pub const PROBES_PER_FOLDER: usize = 2;

/// Test hook: a folder whose probes block until released, standing in for a hung disk.
#[cfg(any(test, feature = "test-support"))]
pub mod test_hooks {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Condvar, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct State {
        released: bool,
        entered: usize,
        parked: usize,
    }

    type Shared = Arc<(Mutex<State>, Condvar)>;

    fn registry() -> &'static Mutex<Vec<(PathBuf, Shared)>> {
        static REGISTRY: OnceLock<Mutex<Vec<(PathBuf, Shared)>>> = OnceLock::new();
        REGISTRY.get_or_init(Default::default)
    }

    /// Every probe of the prefix or a path inside it blocks until this is released or dropped.
    pub struct StuckFolder {
        prefix: PathBuf,
        shared: Shared,
    }

    /// Make every probe of `prefix` (and below) hang until the returned guard is released.
    pub fn stick(prefix: &Path) -> StuckFolder {
        let shared: Shared = Arc::default();
        registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((prefix.to_path_buf(), shared.clone()));
        StuckFolder {
            prefix: prefix.to_path_buf(),
            shared,
        }
    }

    impl StuckFolder {
        /// How many probes reached the folder so far.
        pub fn entered(&self) -> usize {
            self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).entered
        }

        /// How many probes are blocked in the folder right now.
        pub fn parked(&self) -> usize {
            self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).parked
        }

        /// Wait (bounded) until at least `n` probes have reached the folder.
        pub fn wait_entered(&self, n: usize, limit: Duration) -> bool {
            let deadline = Instant::now() + limit;
            let (lock, cvar) = &*self.shared;
            let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
            while state.entered < n {
                let now = Instant::now();
                if now >= deadline {
                    return false;
                }
                state = cvar
                    .wait_timeout(state, deadline - now)
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
            true
        }

        /// Let every blocked probe return; later probes no longer block.
        pub fn release(&self) {
            let (lock, cvar) = &*self.shared;
            lock.lock().unwrap_or_else(|e| e.into_inner()).released = true;
            cvar.notify_all();
        }
    }

    impl Drop for StuckFolder {
        fn drop(&mut self) {
            self.release();
            registry()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(p, s)| !(p == &self.prefix && Arc::ptr_eq(s, &self.shared)));
        }
    }

    /// Called right before a probe touches `path`: blocks while a stuck folder covers it.
    pub(crate) fn maybe_block(path: &Path) {
        let shared = registry()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(prefix, s)| {
                path.starts_with(prefix) && !s.0.lock().unwrap_or_else(|e| e.into_inner()).released
            })
            .map(|(_, s)| s.clone());
        let Some(shared) = shared else {
            return;
        };
        let (lock, cvar) = &*shared;
        let mut state = lock.lock().unwrap_or_else(|e| e.into_inner());
        state.entered += 1;
        state.parked += 1;
        cvar.notify_all();
        while !state.released {
            state = cvar.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        state.parked -= 1;
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) use test_hooks::maybe_block;

#[cfg(not(any(test, feature = "test-support")))]
#[inline(always)]
pub(crate) fn maybe_block(_path: &std::path::Path) {}
