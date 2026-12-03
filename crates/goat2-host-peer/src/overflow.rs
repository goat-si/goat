//! The per-host test-only overflow trigger of the cards stream (moved from goat2-host ws/mod.rs,
//! PART_HOT Wave 0b; `goat2_host::ws::OverflowTrigger` re-exports it).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// The test-only overflow trigger (R-D S10; lane D's mesh-30 phase 2 cannot make a browser stop reading a socket).
/// Off unless the host's mesh test switch is on (a debug build with `GOAT2_MESH_TEST=1`); then every cards
/// subscription registers its drop flag, and [trigger] marks each live one behind, as a full queue would: its frames
/// drop until the client has read the queue down, then it catches up in place from its cursor (taking effect at the
/// subscription's next card change).
/// The test-only overflow trigger of one host (lane D's POST /debug/overflow, behind the mesh test switch): every
/// live cards subscription of that host is marked behind, so it catches up in place from its client's cursor. Per
/// host, never process-wide, so one host's trigger cannot reach another's subscriptions (two hosts in one test
/// process raced each other this way).
#[derive(Default)]
pub struct OverflowTrigger {
    subs: std::sync::Mutex<Vec<std::sync::Weak<AtomicBool>>>,
}

impl OverflowTrigger {
    pub fn register(&self, dropped: &Option<Arc<AtomicBool>>) {
        if let Some(flag) = dropped {
            let mut subs = self.subs.lock().unwrap_or_else(|p| p.into_inner());
            subs.retain(|w| w.strong_count() > 0);
            subs.push(Arc::downgrade(flag));
        }
    }

    /// Mark every live cards subscription of this host behind; returns how many.
    pub fn trigger(&self) -> usize {
        let mut subs = self.subs.lock().unwrap_or_else(|p| p.into_inner());
        subs.retain(|w| w.strong_count() > 0);
        subs.iter()
            .filter_map(std::sync::Weak::upgrade)
            .map(|flag| flag.store(true, Ordering::SeqCst))
            .count()
    }
}
