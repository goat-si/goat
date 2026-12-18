//! The single writer of the mesh (P2-B commits through it) and the publication of a new view.
//!
//! [`Core::commit_mesh`] runs the writer's change on a copy of the record set, judges the copy's freshly computed view
//! with the D7a transition rule, saves it with the store's guard (which judges the union with what another process
//! wrote to mesh.json under the state lock), and only then makes it the node's set and publishes its view. A D7a
//! refusal, before or during the save, commits nothing and puts the node in the fail-closed state. A save that fails
//! for any other reason (an unwritable folder, a full disk, mesh.json replaced) still commits the change in memory and
//! publishes it, as Go does: received revocations must take effect even when they cannot be written. The failure is
//! kept for `ls` (`saveError`), returned so the caller does not acknowledge the sync, and retried every minute.
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/daemon.go:1245-1340` (`onMerged`, `saveMesh`,
//! `retrySave`, `viewChanged` for the parts P2-A serves) and the D7a transition check of the blueprint.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_pen_proto::control::reply::WatchLine;
use goat2_pen_proto::mesh::view::View;
use goat2_pen_store::account_state::{Refusal, check_view};
use goat2_pen_store::mesh_file::{MESH_FILE, MeshFile};

use super::Core;
use super::bus::Event;
use super::hub::{CloseWhy, Line};

/// Why a commit did not take effect.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommitError {
    /// The writer's own change refused; nothing changed.
    #[error("{0}")]
    Rejected(String),
    /// D7a: the change (or the union with mesh.json) binds an account or locks the mesh. Nothing was committed and the
    /// node is now failed closed.
    #[error("{0}")]
    Refused(Refusal),
    /// The node was already failed closed; nothing was committed.
    #[error("this node failed closed: {0}")]
    FailedClosed(String),
}

/// A commit that took effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Committed<R> {
    /// What the writer's change returned.
    pub value: R,
    /// The save failed: the change is in memory and published but not on disk; do not acknowledge the sync.
    pub save_error: Option<String>,
}

enum Saved {
    Ok,
    Failed(String),
    Refused(Refusal),
}

impl Core {
    /// Commits one change to the mesh (see the module docs). `change` runs under the writer's lock and must not block
    /// on the network; it returns `Err` to abandon the change.
    pub fn commit_mesh<R>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut MeshFile) -> Result<R, String>,
    ) -> Result<Committed<R>, CommitError> {
        if let Some(r) = self.fail_closed() {
            return Err(CommitError::FailedClosed(r));
        }
        let mut w = self.mesh.lock().unwrap_or_else(|e| e.into_inner());
        let mut cand = w.clone();
        let value = change(&mut cand).map_err(CommitError::Rejected)?;
        cand.set.self_key.clone_from(&self.keys().sign_pub);
        cand.set.invalidate();
        if let Err(refusal) = check_view(&cand.set.compute_view()) {
            drop(w);
            self.enter_fail_closed(&refusal.to_string());
            return Err(CommitError::Refused(refusal));
        }
        let save_error = match self.save_locked(&mut cand) {
            Saved::Refused(refusal) => {
                drop(w);
                self.enter_fail_closed(&refusal.to_string());
                return Err(CommitError::Refused(refusal));
            }
            Saved::Failed(e) => Some(e),
            Saved::Ok => None,
        };
        let view = Arc::new(cand.set.view().clone());
        let records = cand.set.len();
        *w = cand;
        // The sequence is taken under the writer's lock and the view is published after it is released, so close
        // callbacks never run under it and an older commit can never overwrite a newer one's view.
        let seq = self.commit_seq.fetch_add(1, Ordering::SeqCst) + 1;
        drop(w);
        self.publish_view(view, records, seq);
        Ok(Committed { value, save_error })
    }

    /// `retrySave`: writes what an earlier save could not; a D7a refusal from mesh.json fails the node closed.
    pub(crate) fn retry_save(self: &Arc<Self>) {
        let mut w = self.mesh.lock().unwrap_or_else(|e| e.into_inner());
        if !w.unsaved() || self.fail_closed().is_some() {
            return;
        }
        if let Saved::Refused(refusal) = self.save_locked(&mut w) {
            drop(w);
            self.enter_fail_closed(&refusal.to_string());
        }
    }

    /// `saveMesh` with the D7a guard; records the outcome for `ls`.
    fn save_locked(&self, m: &mut MeshFile) -> Saved {
        let refused: RefCell<Option<Refusal>> = RefCell::new(None);
        let guard = |v: &View| {
            check_view(v).map_err(|r| {
                let msg = r.to_string();
                *refused.borrow_mut() = Some(Refusal {
                    file: MESH_FILE.into(),
                    reason: r.reason,
                });
                msg
            })
        };
        let res = m.save_file(self.home(), MESH_FILE, Some(&guard));
        if let Some(r) = refused.into_inner() {
            return Saved::Refused(r);
        }
        let mut slot = self.save_error.lock().unwrap_or_else(|e| e.into_inner());
        let was = std::mem::take(&mut *slot);
        match res {
            Ok(()) => {
                if !was.is_empty() {
                    self.log("mesh save: the state folder is writable again; every record is kept");
                }
                Saved::Ok
            }
            Err(e) => {
                *slot = e.to_string();
                self.log(&format!(
                    "mesh save: {e}; records received are not kept, so syncs are not acknowledged until a save succeeds"
                ));
                Saved::Failed(e.to_string())
            }
        }
    }

    /// `viewChanged` for P2-A: publish the view to `watch` and `watch.snapshot`, close what it no longer admits, then
    /// announce it and recheck the zero-relay gate. A view equal to the published one, or from an older commit than
    /// the published one (`seq`), changes nothing.
    pub(crate) fn publish_view(&self, view: Arc<View>, records: usize, seq: u64) {
        let (old, doomed, generation) = {
            let mut st = self.hub.lock();
            if seq <= st.view_seq {
                return;
            }
            st.view_seq = seq;
            if *st.last_view == *view {
                st.records = records;
                return;
            }
            let line: Line = Arc::from(watch_line(&view, self.now_ms()));
            let old = Arc::clone(&st.last_view);
            let doomed = st.swap_view(Arc::clone(&view), records, &line);
            st.publish_snapshot(|s| self.snapshot_line(s));
            (old, doomed, st.snap_gen)
        };
        for l in doomed {
            (l.close)(CloseWhy::NotMember);
        }
        self.bus().emit(Event::ViewChanged { generation });
        let revoked: Vec<String> = view
            .revoked
            .iter()
            .filter(|(k, _)| !old.revoked.contains_key(*k))
            .map(|(_, m)| m.node_id.clone())
            .collect();
        if !revoked.is_empty() {
            self.bus().emit(Event::Revoked { node_ids: revoked });
        }
        self.poke_reach();
    }
}

/// `watchLine`: `{"t":"view","at":...,"members":[...],"revoked":[...]}` plus LF.
pub(crate) fn watch_line(v: &View, at_ms: i64) -> Vec<u8> {
    WatchLine::line(
        at_ms,
        crate::control::status::refs(&v.sorted_members()),
        crate::control::status::refs(&v.sorted_revoked()),
    )
}

