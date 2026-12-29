//! The single writer of the mesh (P2-B commits through it) and the publication of a new view.
//!
//! [`Core::commit_mesh`] runs the writer's change on a copy of the record set, judges the copy's freshly computed view
//! with the D7a transition rule, saves it with the store's guard (which judges the union with what another process
//! wrote to mesh.json under the state lock), and only then makes it the node's set and publishes its view. A D7a
//! refusal, before or during the save, commits nothing and puts the node in the fail-closed state before the writer
//! lock is released; a commit that finds the node failed closed (checked under the same lock) changes nothing. A save
//! that fails for any other reason (an unwritable folder, a full disk, mesh.json replaced) still commits a merge in
//! memory and publishes it, as Go does for synced records: received revocations must take effect even when they
//! cannot be written. The failure is kept for `ls` (`saveError`), returned so the caller does not acknowledge the
//! sync, and retried every minute. [`Core::replace_mesh`] is the other policy, for a join or an adopt that replaces
//! the set: it takes effect only once saved, so a failed save leaves the old mesh, its view and its sessions as they
//! were (`pen/internal/daemon/ops.go:279-289`).
//!
//! Owner: lane P2-A (runtime + control). Ports `pen/internal/daemon/daemon.go:1245-1340` (`onMerged`, `saveMesh`,
//! `retrySave`, `viewChanged` for the parts P2-A serves) and the D7a transition check of the blueprint.

use std::cell::RefCell;
use std::sync::Arc;

use goat2_pen_proto::control::reply::WatchLine;
use goat2_pen_proto::mesh::view::View;
use goat2_pen_store::account_state::{Refusal, check_view};
use goat2_pen_store::mesh_file::{MESH_FILE, MeshFile};

use super::Core;
use super::bus::Event;
use super::hub::{CloseWhy, Line, Live};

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
    /// [`Core::replace_mesh`] could not save; nothing changed.
    #[error("{0}")]
    Unsaved(String),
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Policy {
    /// A merge: kept and published even when the save fails.
    Keep,
    /// A replacement: only a saved one takes effect.
    RequireSaved,
}

impl Core {
    /// Commits one change that merges into the mesh (see the module docs). `change` runs under the writer's lock,
    /// must not block on the network or call back into the core's writers, and returns `Err` to abandon the change.
    pub fn commit_mesh<R>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut MeshFile) -> Result<R, String>,
    ) -> Result<Committed<R>, CommitError> {
        self.commit(Policy::Keep, change, || ())
    }

    /// Commits a change that replaces the mesh (a join by token, an adopt): as [`Core::commit_mesh`], but a save that
    /// fails leaves everything as it was ([`CommitError::Unsaved`]).
    pub fn replace_mesh<R>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut MeshFile) -> Result<R, String>,
    ) -> Result<Committed<R>, CommitError> {
        self.commit(Policy::RequireSaved, change, || ())
    }

    /// [`Core::replace_mesh`] with `on_saved` run once the new mesh is on disk and right before it is published, under
    /// the writer's lock: it must not block or call back into the core's writers.
    pub fn replace_mesh_with<R>(
        self: &Arc<Self>,
        change: impl FnOnce(&mut MeshFile) -> Result<R, String>,
        on_saved: impl FnOnce(),
    ) -> Result<Committed<R>, CommitError> {
        self.commit(Policy::RequireSaved, change, on_saved)
    }

    fn commit<R>(
        self: &Arc<Self>,
        policy: Policy,
        change: impl FnOnce(&mut MeshFile) -> Result<R, String>,
        on_saved: impl FnOnce(),
    ) -> Result<Committed<R>, CommitError> {
        let w = self.mesh.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = self.fail_closed() {
            return Err(CommitError::FailedClosed(r));
        }
        let mut cand = w.clone();
        let value = change(&mut cand).map_err(CommitError::Rejected)?;
        cand.set.self_key.clone_from(&self.keys().sign_pub);
        cand.set.invalidate();
        let judged = if self.honours_accounts() {
            Ok(())
        } else {
            check_view(&cand.set.compute_view())
        };
        let refusal = match judged {
            Err(refusal) => refusal,
            Ok(()) => match self.save_locked(&mut cand, policy == Policy::Keep) {
                Saved::Refused(refusal) => refusal,
                Saved::Failed(e) if policy == Policy::RequireSaved => {
                    return Err(CommitError::Unsaved(e));
                }
                Saved::Failed(e) => {
                    return Ok(self.install(w, cand, value, Some(e)));
                }
                Saved::Ok => {
                    on_saved();
                    return Ok(self.install(w, cand, value, None));
                }
            },
        };
        let reason = refusal.to_string();
        let lives = self.close_admission(&reason);
        drop(w);
        if let Some(lives) = lives {
            self.finish_fail_closed(&reason, lives);
        }
        Err(CommitError::Refused(refusal))
    }

    /// Makes `cand` the node's set and swaps its view into the hub while the writer lock is still held (so a
    /// fail-closed transition, which takes the writer, is never followed by this commit's publication), then closes
    /// what the view no longer keeps and announces it with no lock held.
    fn install<R>(
        &self,
        mut w: std::sync::MutexGuard<'_, MeshFile>,
        mut cand: MeshFile,
        value: R,
        save_error: Option<String>,
    ) -> Committed<R> {
        let view = Arc::new(cand.set.view().clone());
        let records = cand.set.len();
        *w = cand;
        let published = self.swap_view(view, records);
        drop(w);
        if let Some(p) = published {
            self.announce(p);
        }
        Committed { value, save_error }
    }

    /// `retrySave`: writes what an earlier save could not; a D7a refusal from mesh.json fails the node closed.
    pub(crate) fn retry_save(self: &Arc<Self>) {
        let mut w = self.mesh.lock().unwrap_or_else(|e| e.into_inner());
        if !w.unsaved() || self.fail_closed().is_some() {
            return;
        }
        if let Saved::Refused(refusal) = self.save_locked(&mut w, true) {
            let reason = refusal.to_string();
            let lives = self.close_admission(&reason);
            drop(w);
            if let Some(lives) = lives {
                self.finish_fail_closed(&reason, lives);
            }
        }
    }

    /// `saveMesh` with the D7a guard (none once the node honours account state); `record` keeps the outcome for `ls`
    /// (a merge's, never a replacement's: Go's replacement returns its error and leaves `saveErr` alone).
    fn save_locked(&self, m: &mut MeshFile, record: bool) -> Saved {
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
        let honour = self.honours_accounts();
        let res = m.save_file(
            self.home(),
            MESH_FILE,
            if honour { None } else { Some(&guard) },
        );
        if let Some(r) = refused.into_inner() {
            return Saved::Refused(r);
        }
        if !record {
            return match res {
                Ok(()) => Saved::Ok,
                Err(e) => Saved::Failed(e.to_string()),
            };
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

    /// `viewChanged`'s part under the hub lock (the caller holds the mesh writer): publish the view to `watch` and
    /// `watch.snapshot` and take what it no longer admits. None when it equals the published view.
    fn swap_view(&self, view: Arc<View>, records: usize) -> Option<Published> {
        let mut st = self.hub.lock();
        if *st.last_view == *view {
            st.records = records;
            self.hub.publish_records(records);
            return None;
        }
        let line: Line = Arc::from(watch_line(&view, self.now_ms()));
        let old = Arc::clone(&st.last_view);
        let doomed = st.swap_view(Arc::clone(&view), records);
        // counted before the view is visible to readers, so a reach check that sees it waits for
        // the close frames of what it dooms (`super::closes`)
        let closing = (!doomed.is_empty()).then(|| self.wire_closes().begin());
        self.hub.publish_view_snapshot(Arc::clone(&view), records);
        st.notify_view_watchers(&line);
        st.publish_snapshot(|s| self.snapshot_line(s));
        Some(Published {
            old,
            view,
            doomed,
            closing,
            generation: st.snap_gen,
        })
    }

    /// The rest of `viewChanged`, with no lock held: close the taken handles, announce the view and its revokes,
    /// recheck the zero-relay gate.
    fn announce(&self, p: Published) {
        let Published {
            old,
            view,
            doomed,
            closing,
            generation,
        } = p;
        for l in doomed {
            (l.close)(CloseWhy::NotMember);
        }
        // each close holds its own count until its frame is written
        drop(closing);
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

/// A view swapped into the hub, to be announced.
struct Published {
    old: Arc<View>,
    view: Arc<View>,
    doomed: Vec<Live>,
    closing: Option<super::closes::WireCloseGuard>,
    generation: u64,
}

/// `watchLine`: `{"t":"view","at":...,"members":[...],"revoked":[...]}` plus LF.
pub(crate) fn watch_line(v: &View, at_ms: i64) -> Vec<u8> {
    WatchLine::line(
        at_ms,
        crate::control::status::refs(&v.sorted_members()),
        crate::control::status::refs(&v.sorted_revoked()),
    )
}
