//! A durable, per-host admission fence. Taking a ticket and closing the gate share a
//! mutex. No lock is held over a network operation or while an actor runs.
use std::path::Path;
use std::sync::{Arc, Mutex};

use goat2_host_ports::bot::brain_fence::HubNow;

pub const ASSIGNMENT: &str = "fleet-assignment.json";
const MARKER: &str = "hub-writes.frozen";

#[derive(Default)]
pub struct Admission {
    #[cfg(test)]
    pub(crate) stall: std::sync::OnceLock<super::Stall>,
    #[cfg(test)]
    pub(crate) stalled: tokio::sync::Notify,
    // None until first use, including hosts started with auto formation disabled.
    closed: Mutex<Option<bool>>,
    tickets: Arc<()>,
    assigned_at_open: std::sync::OnceLock<bool>,
    pub(crate) roster: tokio::sync::RwLock<()>,
}

impl super::Host {
    /// What the Hub's record shows now, for the text of a refused message.
    pub(crate) fn hub_now(&self) -> HubNow {
        if self.hub_unavailable() {
            return HubNow::Away;
        }
        if self
            .bot_admission()
            .enter(&self.options().data_dir)
            .is_err()
        {
            return HubNow::Locked;
        }
        let Some(node) = self.control_plane_slot().get().and_then(|cp| cp.node()) else {
            return HubNow::Ready;
        };
        let view = node.metrics_view();
        match node.read_applied(|s| s.hub.as_ref().map(|h| h.ready())) {
            Some(_) if view.leader.is_none() || (view.leading && !view.quorum_fresh) => {
                HubNow::Away
            }
            Some(false) => HubNow::Moving,
            _ => HubNow::Ready,
        }
    }

    /// The assignment is committed before a desktop can join or retire. An
    /// absent, disabled or broken node cannot turn that record into a solo.
    pub fn hub_managed(&self) -> bool {
        self.control_plane_slot()
            .get()
            .is_some_and(|cp| cp.is_auto())
            || *self.bot_admission().assigned_at_open.get_or_init(|| {
                !matches!(std::fs::symlink_metadata(self.options().data_dir.join(ASSIGNMENT)),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound)
            })
    }

    pub(super) fn hub_unavailable(&self) -> bool {
        self.hub_managed()
            && self
                .control_plane_slot()
                .get()
                .is_none_or(|cp| !cp.is_active() || !cp.is_auto())
    }
}

impl Admission {
    #[cfg(feature = "test-support")]
    pub fn drained_for_tests(&self) -> bool {
        Arc::strong_count(&self.tickets) == 1
    }

    pub fn enter(&self, root: &Path) -> Result<Arc<()>, String> {
        let mut closed = self
            .closed
            .lock()
            .map_err(|_| "bot admission lock unavailable")?;
        if *closed.get_or_insert_with(|| {
            !matches!(std::fs::symlink_metadata(root.join(MARKER)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        }) {
            return Err(
                "Hub bot writes are frozen on this computer until it finishes joining".into(),
            );
        }
        Ok(self.tickets.clone())
    }

    // Serialize the drain check with enter(). A racing edit cannot interrupt
    // an admitted writer between releasing its transfer guard and sealing.
    pub(crate) fn try_edit(&self) -> Option<tokio::sync::RwLockWriteGuard<'_, ()>> {
        let _closed = self.closed.lock().ok()?;
        (Arc::strong_count(&self.tickets) == 1).then(|| self.roster.try_write().ok())?
    }

    pub fn freeze(&self, root: &Path) -> Result<(), String> {
        let mut closed = self
            .closed
            .lock()
            .map_err(|_| "bot admission lock unavailable")?;
        *closed = Some(true);
        goat2_host_kit::durable_fs::write_file_atomic(&root.join(MARKER), b"1")
            .map_err(|e| format!("Cannot persist Hub freeze: {e}"))?;
        if Arc::strong_count(&self.tickets) != 1 {
            return Err("Hub is waiting for admitted bot work to finish".into());
        }
        Ok(())
    }

    pub fn thaw(&self, root: &Path) -> Result<(), String> {
        let mut closed = self
            .closed
            .lock()
            .map_err(|_| "bot admission lock unavailable")?;
        *closed = Some(true);
        match std::fs::remove_file(root.join(MARKER)) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(format!("Cannot clear Hub freeze: {e}")),
        }
        goat2_host_kit::durable_fs::sync_parent_dir(root)
            .map_err(|e| format!("Cannot sync Hub thaw: {e}"))?;
        *closed = Some(false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freeze_closes_admission_before_drain_and_survives_restart() {
        let dir = tempfile::tempdir().unwrap();
        let gate = Admission::default();
        let first = gate.enter(dir.path()).unwrap();
        let second = gate.enter(dir.path()).unwrap();
        assert!(gate.freeze(dir.path()).is_err());
        assert!(gate.enter(dir.path()).is_err());
        drop(first);
        assert!(gate.freeze(dir.path()).is_err());
        drop(second);
        gate.freeze(dir.path()).unwrap();
        assert!(gate.enter(dir.path()).is_err());
        let restarted = Admission::default();
        assert!(restarted.enter(dir.path()).is_err());
        restarted.thaw(dir.path()).unwrap();
        assert!(Admission::default().enter(dir.path()).is_ok());
    }

    #[test]
    fn inaccessible_marker_fails_closed_even_after_a_failed_thaw() {
        let dir = tempfile::tempdir().unwrap();
        let gate = Admission::default();
        std::fs::create_dir(dir.path().join(MARKER)).unwrap();
        assert!(gate.enter(dir.path()).is_err());
        assert!(gate.freeze(dir.path()).is_err());
        assert!(gate.thaw(dir.path()).is_err());
        assert!(gate.enter(dir.path()).is_err());
    }
}
