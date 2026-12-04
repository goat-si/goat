//! Lifecycle pieces of goat2-host's tracked project scripts (`goat2_host::projects::scripts`): the per-thread
//! counts that let a start authorized before a stop, delete or settle tell, and the child-slot rules that never
//! signal a process group whose leader was already reaped (its id may belong to someone else by then).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::ThreadId;

/// A tracked child slot: `None` once the child was reaped (or taken to be stopped).
pub type ChildSlot = Arc<Mutex<Option<tokio::process::Child>>>;

/// A tracked child taken out of the registry to be stopped: its slot, group id and reaped flag.
pub type TrackedChildTarget = (ChildSlot, u32, Arc<AtomicBool>);

/// How often a thread's scripts were stopped (stop, delete) and settled.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ScriptEpochs {
    stops: u64,
    settles: u64,
}

impl ScriptEpochs {
    /// Whether a start authorized at `self` may still go on at `now`: no stop or delete since, and
    /// for a `stop_on_settle` script no settlement either.
    pub fn still_valid(self, now: ScriptEpochs, stop_on_settle: bool) -> bool {
        now.stops == self.stops && (!stop_on_settle || now.settles == self.settles)
    }
}

/// [ScriptEpochs] per thread, kept after a delete so a late start of a deleted thread still sees it.
#[derive(Debug, Default)]
pub struct ScriptEpochTable(Mutex<HashMap<ThreadId, ScriptEpochs>>);

impl ScriptEpochTable {
    pub fn get(&self, thread_id: &ThreadId) -> ScriptEpochs {
        let table = self.0.lock().unwrap_or_else(|p| p.into_inner());
        table.get(thread_id).copied().unwrap_or_default()
    }

    /// Count a stop (`settle` false) or a settlement of the thread's scripts.
    pub fn bump(&self, thread_id: &ThreadId, settle: bool) {
        let mut table = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let entry = table.entry(thread_id.clone()).or_default();
        *if settle {
            &mut entry.settles
        } else {
            &mut entry.stops
        } += 1;
    }
}

/// Reaps the child in `slot` if it has exited: `None` while it runs, else its exit code (`None` when
/// another caller reaped it, or the code could not be read).
pub fn reap_if_exited(
    slot: &Mutex<Option<tokio::process::Child>>,
    reaped: &AtomicBool,
) -> Option<Option<i32>> {
    if reaped.load(Ordering::SeqCst) {
        return Some(None);
    }
    let mut guard = slot.lock().unwrap_or_else(|p| p.into_inner());
    let code = match guard.as_mut().map(tokio::process::Child::try_wait) {
        Some(Ok(None)) => return None,
        Some(Ok(Some(status))) => status.code(),
        Some(Err(_)) | None => None,
    };
    *guard = None;
    reaped.store(true, Ordering::SeqCst);
    Some(code)
}

/// SIGKILL the group `pgid` only while its leader is provably unreaped (still in `slot`, try_wait sees it
/// running, slot locked meanwhile); else mark it reaped and signal nothing. Callers hold their registry lock first,
/// the order every reap takes.
#[cfg(unix)]
pub fn kill_group_if_unreaped(
    slot: &Mutex<Option<tokio::process::Child>>,
    reaped: &AtomicBool,
    pgid: u32,
) {
    let mut slot = slot.lock().unwrap_or_else(|p| p.into_inner());
    let Some(child) = slot.as_mut() else { return };
    if matches!(child.try_wait(), Ok(None)) {
        // SAFETY: the leader is unreaped and the slot stays locked, so the group id is still this child's.
        unsafe { libc::kill(-(pgid as libc::pid_t), libc::SIGKILL) };
        let _ = child.start_kill();
    } else {
        *slot = None;
        reaped.store(true, Ordering::SeqCst);
    }
}

/// A start waiting for its confirmation; dropped armed (it failed, was stopped or was cancelled), it kills the child
/// while it is unreaped ([kill_group_if_unreaped], under the registry lock) and removes its registry entry by identity.
#[cfg(unix)]
pub struct PendingStart<'a, T> {
    pub registry: &'a Mutex<Vec<T>>,
    pub entry_child: fn(&T) -> &ChildSlot,
    pub child: ChildSlot,
    pub reaped: Arc<AtomicBool>,
    pub pgid: u32,
    pub armed: bool,
}

#[cfg(unix)]
impl<T> Drop for PendingStart<'_, T> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let mut registry = self.registry.lock().unwrap_or_else(|p| p.into_inner());
        kill_group_if_unreaped(&self.child, &self.reaped, self.pgid);
        // Dropping the entry drops the child (kill_on_drop); tokio reaps it in the background.
        registry.retain(|entry| !Arc::ptr_eq((self.entry_child)(entry), &self.child));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_refuses_every_start_and_a_settle_only_stop_on_settle_ones() {
        let (table, thread) = (ScriptEpochTable::default(), ThreadId::new("t1"));
        let before = table.get(&thread);
        table.bump(&thread, true);
        assert!(before.still_valid(table.get(&thread), false));
        assert!(!before.still_valid(table.get(&thread), true));
        let settled = table.get(&thread);
        table.bump(&thread, false);
        assert!(!settled.still_valid(table.get(&thread), false));
        assert_eq!(
            ScriptEpochTable::default().get(&thread),
            ScriptEpochs::default()
        );
    }
}
