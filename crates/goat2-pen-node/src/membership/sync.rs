//! The mesh sync session, both sides, over a confirmed session's link (Go's `SyncInitiateAs` and `SyncRespondAs`), and
//! `serveMesh`, the entry the sessions lane (P2-D) calls for an admitted `mesh` stream.
//!
//! Every records line merges through [`Core::commit_mesh`], so the D7a transition check judges each batch before it
//! is committed: a batch that would bind an account or lock the mesh commits nothing, fails the node closed and ends
//! the session with 4507 (not kept). A batch whose save fails stays in memory and is published (received revocations
//! take effect), but the session closes 4507 so the peer does not count it as taken (Go's save-failure rule); the
//! responder's `done` retries an unsaved set first. A line whose records only wait in the pool (their signer's admit
//! has not arrived yet) is committed too, so the pool keeps them until the admit promotes them (Go's store keeps its
//! pool across lines); it changes no saved record, so a failed save does not fail the session.
//!
//! A session is pinned to the mesh it started in (Go's session holds the `*mesh.Store` it was given): once a join or
//! an adopt replaced the mesh, the session reads, sends and merges nothing more and closes 4401.
//!
//! [`Core::commit_mesh`]: crate::runtime::Core::commit_mesh
//!
//! Owner: lane P2-B (membership). Ports `pen/internal/mesh/sync.go` (the session loops and `take` over the store),
//! `pen/internal/daemon/accept.go:281-308,383-408` (`serveMesh`, `carriesPeerRevoke`) and `daemon.go:1247-1256`
//! (`onMerged`'s log).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, MutexGuard};

use goat2_pen_net::conn::Link;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::lines::Msg;
use goat2_pen_proto::mesh::record::{Record, TYPE_REVOKE};
use goat2_pen_proto::mesh::set::{MAX_ORDINARY, MAX_RECORDS, RecordSet};
use goat2_pen_proto::mesh::sync::{MAX_SESSION_RECORDS, announce, refuse_epoch};
use goat2_pen_proto::mesh::view::View;
use goat2_pen_proto::wire::close_code;
use goat2_pen_store::mesh_file::MeshFile;
use tokio::time::Instant;

use super::lines::{Lines, SessionError, protocol_error};
use super::node::{MESH_SESSION_TIMEOUT, Membership};
use crate::runtime::CommitError;

/// Which end of the session this node is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    Initiator,
    Responder,
}

/// The sentinel of a commit abandoned because the mesh was replaced since the session began.
const STALE: &str = "\u{0}the mesh was replaced";

/// What one records line did.
struct Took {
    /// The stored records changed (records added, or under shares dropped).
    changed: bool,
    full: bool,
}

/// What a set stores, as its view is computed from: the record hashes and the bare hashes, sorted.
fn stored(s: &RecordSet) -> (Vec<String>, Vec<String>) {
    let mut h = s.hashes();
    h.sort();
    (h, s.bare())
}

/// What a line that may store nothing did.
enum Pooled {
    /// The mesh was replaced since the session began.
    Stale,
    FailedClosed,
    /// Nothing stored: the pool kept what waits for its signer's admit.
    Kept {
        full: bool,
    },
    /// The line stores records: it goes through the writer's commit.
    Stores,
}

/// `carriesPeerRevoke`: whether a batch merged on a peer's own session holds that peer's revoke (a revoke naming it,
/// or a compromised revoke after which it is no longer a member). `v` is the view after the batch.
fn carries_peer_revoke(v: &View, noise: &str, added: &[Record]) -> bool {
    if v.member_by_noise(noise).is_some() {
        return false;
    }
    let peer = v
        .revoked
        .iter()
        .filter(|(_, m)| m.noise_pub == noise)
        .map(|(k, _)| k.clone())
        .next_back()
        .unwrap_or_default();
    added
        .iter()
        .filter(|r| r.b.typ == TYPE_REVOKE)
        .any(|r| r.b.compromised == Some(true) || r.b.subjects().contains(&peer))
}

impl Membership {
    /// A line that leaves the stored records as they were (records waiting for their signer's admit only enter the
    /// pool) changes no saved record and no view: it is kept in place under the writer, with no save and no
    /// publication. Any other line, one that adds records or one whose shared replay drops some, goes through the
    /// writer's commit and its D7a check.
    fn keep_pooled(&self, pinned: &str, recs: &[Record]) -> Pooled {
        let mut w = self.core.mesh.lock().unwrap_or_else(|e| e.into_inner());
        if w.set.mesh_id != pinned {
            return Pooled::Stale;
        }
        if self.core.fail_closed().is_some() {
            return Pooled::FailedClosed;
        }
        let mut probe = w.set.clone();
        let merged = probe.merge(recs);
        if !merged.added.is_empty() || stored(&probe) != stored(&w.set) {
            return Pooled::Stores;
        }
        w.set = probe;
        Pooled::Kept { full: merged.full }
    }

    /// The mesh writer's state while it is still the mesh `pinned` names; none once it was replaced.
    fn pinned_mesh(&self, pinned: &str) -> Option<MutexGuard<'_, MeshFile>> {
        let m = self.core.mesh.lock().unwrap_or_else(|e| e.into_inner());
        (m.set.mesh_id == pinned).then_some(m)
    }

    /// `serveMesh`: the responder side of a `mesh` stream from the member whose Noise key is `peer`. `deferred`, when
    /// given, is set before the commit that revokes the peer itself, so the session's admission handle (whose `keep`
    /// reads it) stays open until this side's `done` tells the peer its push was taken; every other session of a
    /// revoked key closes at once. Closes the link and returns the code it used.
    pub async fn serve_mesh(
        &self,
        link: &dyn Link,
        peer: &[u8; 32],
        deferred: Option<&AtomicBool>,
    ) -> u16 {
        let noise = b64::encode(peer);
        let deadline = Instant::now() + MESH_SESSION_TIMEOUT;
        match self
            .sync(link, &noise, Side::Responder, None, deferred, deadline)
            .await
        {
            Err(e) if e.code == 0 => {
                link.close(close_code::TIMEOUT).await;
                close_code::TIMEOUT
            }
            Err(e) => e.code,
            Ok(()) => {
                let code = if self.core.view().member_by_noise(&noise).is_some() {
                    close_code::NORMAL
                } else {
                    close_code::NOT_ADMITTED
                };
                link.close(code).await;
                code
            }
        }
    }

    /// One sync session with the member whose Noise key (base64url) is `peer`, until `deadline`, pinned to the mesh
    /// this node is in when it starts. `expect` (a push's) is the mesh the session was asked for; when this node is in
    /// another one by now, or `peer` is no member of it, the session sends nothing and ends.
    pub(crate) async fn sync(
        &self,
        link: &dyn Link,
        peer: &str,
        side: Side,
        expect: Option<&str>,
        deferred: Option<&AtomicBool>,
        deadline: Instant,
    ) -> Result<(), SessionError> {
        let mut lines = Lines::new(link, deadline);
        let start = {
            let m = self.core.mesh.lock().unwrap_or_else(|e| e.into_inner());
            let current = expect.is_none_or(|e| e == m.set.mesh_id);
            let member = m.set.compute_view().member_by_noise(peer).is_some();
            (current && member).then(|| {
                let hello = Msg {
                    t: "hello".into(),
                    pen: announce(&m.set, &self.announce()),
                    have: Some(m.set.hashes()),
                    ..Msg::default()
                };
                (m.set.mesh_id.clone(), hello)
            })
        };
        let Some((pinned, hello)) = start else {
            link.close(close_code::NOT_ADMITTED).await;
            return Err(match side {
                Side::Initiator => SessionError::other(super::push::STALE_PUSH),
                Side::Responder => SessionError::closed(close_code::NOT_ADMITTED),
            });
        };
        lines.write(&hello).await?;
        let (mut sent_done, mut got_hello, mut received) = (false, false, 0usize);
        loop {
            let m = lines.read().await?;
            match m.t.as_str() {
                "hello" => {
                    if (side == Side::Initiator && sent_done)
                        || (side == Side::Responder && got_hello)
                    {
                        return Err(protocol_error(&lines).await);
                    }
                    got_hello = true;
                    let read = self.pinned_mesh(&pinned).map(|mf| {
                        (
                            refuse_epoch(&mf.set, &m),
                            mf.set.missing_from(m.have.as_deref().unwrap_or(&[])),
                        )
                    });
                    let Some((epoch, missing)) = read else {
                        return Err(lines.close(close_code::NOT_ADMITTED).await);
                    };
                    if let Err(c) = epoch {
                        return Err(lines.close(c.0).await);
                    }
                    self.hello_from(peer, &m.pen);
                    lines.write_records(&missing).await?;
                    if side == Side::Initiator {
                        lines
                            .write(&Msg {
                                t: "done".into(),
                                ..Msg::default()
                            })
                            .await?;
                        sent_done = true;
                    }
                }
                "records" => {
                    self.take(&lines, &m, &mut received, peer, &pinned, deferred)
                        .await?;
                }
                "done" => {
                    if side == Side::Initiator {
                        if !sent_done {
                            return Err(protocol_error(&lines).await);
                        }
                        return Ok(());
                    }
                    if !got_hello {
                        return Err(protocol_error(&lines).await);
                    }
                    // done tells the initiator its records are kept: a set still holding unwritten records retries first
                    let Some(unsaved) = self.pinned_mesh(&pinned).map(|m| m.unsaved()) else {
                        return Err(lines.close(close_code::NOT_ADMITTED).await);
                    };
                    if unsaved {
                        self.core.retry_save();
                        let still = self.pinned_mesh(&pinned).map(|m| m.unsaved());
                        if still != Some(false) {
                            return Err(lines.close(close_code::NOT_KEPT).await);
                        }
                    }
                    return lines
                        .write(&Msg {
                            t: "done".into(),
                            ..Msg::default()
                        })
                        .await;
                }
                _ => {}
            }
        }
    }

    /// `take`: merges one records line through the single writer, cutting the session past the record budget.
    async fn take(
        &self,
        lines: &Lines<'_>,
        m: &Msg,
        received: &mut usize,
        peer: &str,
        pinned: &str,
        deferred: Option<&AtomicBool>,
    ) -> Result<(), SessionError> {
        *received += m.records.as_ref().map_or(0, Vec::len);
        if *received > MAX_SESSION_RECORDS {
            return Err(protocol_error(lines).await);
        }
        let recs: Vec<Record> = m.records.iter().flatten().flatten().cloned().collect();
        if recs.is_empty() {
            return Ok(());
        }
        match self.keep_pooled(pinned, &recs) {
            Pooled::Stale => return Err(lines.close(close_code::NOT_ADMITTED).await),
            Pooled::FailedClosed => return Err(lines.close(close_code::NOT_KEPT).await),
            Pooled::Kept { full: true } => return Err(lines.close(close_code::MESH_FULL).await),
            Pooled::Kept { full: false } => return Ok(()),
            Pooled::Stores => {}
        }
        let res = self.core.commit_mesh(|mf| {
            if mf.set.mesh_id != pinned {
                return Err(STALE.to_owned());
            }
            let before = stored(&mf.set);
            let merged = mf.set.merge(&recs);
            if let Some(d) = deferred
                && !merged.added.is_empty()
                && carries_peer_revoke(mf.set.view(), peer, &merged.added)
            {
                d.store(true, Ordering::SeqCst);
            }
            Ok(Took {
                changed: !merged.added.is_empty() || stored(&mf.set) != before,
                full: merged.full,
            })
        });
        match res {
            Ok(c) => {
                let n = self.core.records();
                if c.value.changed && n >= MAX_ORDINARY {
                    self.core.log(&format!(
                        "mesh holds {n} records: new members, names, locks and bindings are refused (revokes until {MAX_RECORDS}); start a new mesh"
                    ));
                }
                // a failed save of records received fails the sync
                if c.save_error.is_some() && c.value.changed {
                    return Err(lines.close(close_code::NOT_KEPT).await);
                }
                if c.value.full {
                    return Err(lines.close(close_code::MESH_FULL).await);
                }
                Ok(())
            }
            Err(CommitError::Rejected(r)) if r == STALE => {
                Err(lines.close(close_code::NOT_ADMITTED).await)
            }
            // a D7a refusal (the node is failed closed now) or a node already failed closed: nothing was kept
            Err(_) => Err(lines.close(close_code::NOT_KEPT).await),
        }
    }
}

/// [`Membership::serve_mesh`] for a caller that owns its handles (a spawned session task).
pub async fn serve_mesh_owned(
    m: Arc<Membership>,
    link: Arc<dyn Link>,
    peer: [u8; 32],
    deferred: Option<Arc<AtomicBool>>,
) -> u16 {
    m.serve_mesh(link.as_ref(), &peer, deferred.as_deref())
        .await
}
