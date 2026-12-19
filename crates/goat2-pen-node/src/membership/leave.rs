//! Leaving the mesh: this node revokes its own key, pushes the revoke to the members it had, stops its uplinks and,
//! under the state lock, writes the `left` marker and deletes its keys, mesh, invites and addresses. A leave that wrote
//! the marker but could not delete every file is finished by the next `leave` (here, or by the CLI without a daemon).
//!
//! Owner: lane P2-B (membership). Ports `pen/internal/daemon/ops.go:67-187` (`leave`, `FinishLeave`,
//! `FinishLeaveOrEmpty`, `removeNodeFiles`, `ErrNotLeaving`). The account steps of Go's leave (the login service's
//! `Forget` and the push revocation of this node's devices, `ops.go:118-137`) are the account lane's
//! ([`super::AccountHooks::leaving`]), run after the uplinks stop and before the left marker is written; without the
//! account lane there are none.

use std::sync::Arc;

use goat2_pen_proto::control::answers::PushResult;
use goat2_pen_proto::mesh::record::{RecordFields, TYPE_REVOKE};
use goat2_pen_store::Home;
use goat2_pen_store::dirs::LEFT_MARKER;
use goat2_pen_store::identity::IDENTITY_FILE;
use goat2_pen_store::mesh_file::MESH_FILE;
use goat2_pen_store::offers::OFFERS_FILE;

use super::node::Membership;
use crate::runtime::relays::halt;

/// `ErrNotLeaving`: the left marker is gone (a node was started here again), so nothing is deleted.
pub const ERR_NOT_LEAVING: &str = "this node is not leaving its mesh";
/// The addresses this node signed (`addrsFile`).
pub const ADDRS_FILE: &str = "addrs.json";
/// A leave no member took.
pub const NOT_TAKEN: &str = "no member took the leave; this node keeps running and pushes it when an uplink returns, or run goat2-pen leave again";

/// `removeNodeFiles` (the caller holds the state lock): an error names the file still on this machine.
pub fn remove_node_files(home: &Home) -> Result<(), String> {
    for f in [IDENTITY_FILE, MESH_FILE, OFFERS_FILE, ADDRS_FILE] {
        if let Err(e) = home.remove(f) {
            return Err(format!(
                "this node left its mesh, but {} could not be deleted ({e}); run goat2-pen leave again",
                home.path(f).display()
            ));
        }
    }
    Ok(())
}

/// `FinishLeave`: under the state lock, deletes what a leave that wrote the marker could not; nothing without it.
pub fn finish_leave(home: &Home) -> Result<(), String> {
    let _g = home.lock().map_err(|e| e.to_string())?;
    if !home.has(LEFT_MARKER).map_err(|e| e.to_string())? {
        return Err(ERR_NOT_LEAVING.into());
    }
    remove_node_files(home)
}

/// `FinishLeaveOrEmpty`: with the marker, finishes the deletion (true); with no marker and no identity, nothing of a
/// node is here (false); with an identity and no marker a node was started meanwhile ([`ERR_NOT_LEAVING`]).
pub fn finish_leave_or_empty(home: &Home) -> Result<bool, String> {
    let _g = home.lock().map_err(|e| e.to_string())?;
    if home.has(LEFT_MARKER).map_err(|e| e.to_string())? {
        return remove_node_files(home).map(|()| true);
    }
    match home.load_identity() {
        Ok(None) => Ok(false),
        Ok(Some(_)) => Err(ERR_NOT_LEAVING.into()),
        Err(e) => Err(e.to_string()),
    }
}

impl Membership {
    /// `leave`; the caller answers and then stops the daemon.
    pub(crate) async fn leave(self: &Arc<Self>) -> Result<Option<Vec<PushResult>>, String> {
        let home = self.core.home().clone();
        if home.has(LEFT_MARKER).unwrap_or(false) {
            return finish_leave(&home).map(|()| None);
        }
        let v = self.core.view();
        let before = v.sorted_members();
        // a retried leave finds its own revoke already signed and only pushes it again
        if !v.revoked.contains_key(self.self_key()) {
            self.append(
                TYPE_REVOKE,
                &RecordFields {
                    subjects: Some(vec![self.self_key().to_owned()]),
                    ..RecordFields::default()
                },
            )?;
        }
        let mut res = self.push_to(before).await;
        // D7a: a batch refused during the push failed the node closed; it keeps its keys and says why
        if let Some(r) = self.core.fail_closed() {
            return Err(format!("this node failed closed: {r}"));
        }
        if let Some(rs) = res.as_mut() {
            // a member that refuses this key already holds a revoke of it
            for r in rs.iter_mut().filter(|r| r.result == "refused") {
                r.result = "taken".into();
            }
            if !rs.is_empty() && !rs.iter().any(|r| r.result == "taken") {
                return Err(NOT_TAKEN.into());
            }
        }
        self.core.stop_uplinks(halt::LEFT);
        // ops.go:118-137: the registry stops offering this node and its devices are revoked, before the keys go.
        if let Some(h) = self.account_hooks() {
            h.leaving().await;
        }
        // The keys go under the mesh writer, which the D7a fail-closed transition also takes: a node that failed
        // closed during the push (a refused batch may carry revocations) keeps its keys and reports why.
        let _writer = self.core.mesh.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = self.core.fail_closed() {
            return Err(format!("this node failed closed: {r}"));
        }
        let _g = home.lock().map_err(|e| e.to_string())?;
        // written before the keys go, so a supervisor restarting the node finds it
        home.write_atomic(LEFT_MARKER, b"", 0o600)
            .map_err(|e| e.to_string())?;
        remove_node_files(&home)?;
        Ok(res)
    }
}
