//! The mesh sync session, both sides, over a confirmed session's link (Go's `SyncInitiateAs` and `SyncRespondAs`), and
//! `serveMesh`, the entry the sessions lane (P2-D) calls for an admitted `mesh` stream.
//!
//! Every records line merges through [`Core::commit_mesh`], so the D7a transition check judges each batch before it
//! is committed: a batch that would bind an account or lock the mesh commits nothing, fails the node closed and ends
//! the session with 4507 (not kept). A batch whose save fails stays in memory and is published (received revocations
//! take effect), but the session closes 4507 so the peer does not count it as taken (Go's save-failure rule); the
//! responder's `done` retries an unsaved set first.
//!
//! Owner: lane P2-B (membership). Ports `pen/internal/mesh/sync.go` (the session loops and `take` over the store),
//! `pen/internal/daemon/accept.go:281-308,383-408` (`serveMesh`, `carriesPeerRevoke`) and `daemon.go:1247-1256`
//! (`onMerged`'s log).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_pen_net::conn::Link;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::lines::Msg;
use goat2_pen_proto::mesh::record::{Record, TYPE_REVOKE};
use goat2_pen_proto::mesh::set::{MAX_ORDINARY, MAX_RECORDS};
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

const NOTHING_NEW: &str = "\u{0}nothing new";
const NOTHING_NEW_FULL: &str = "\u{0}nothing new, full";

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
    fn mesh(&self) -> std::sync::MutexGuard<'_, MeshFile> {
        self.core.mesh.lock().unwrap_or_else(|e| e.into_inner())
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
            .sync(link, &noise, Side::Responder, deferred, deadline)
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

    /// One sync session with the member whose Noise key (base64url) is `peer`, until `deadline`.
    pub(crate) async fn sync(
        &self,
        link: &dyn Link,
        peer: &str,
        side: Side,
        deferred: Option<&AtomicBool>,
        deadline: Instant,
    ) -> Result<(), SessionError> {
        let mut lines = Lines::new(link, deadline);
        let hello = {
            let m = self.mesh();
            Msg {
                t: "hello".into(),
                pen: announce(&m.set, &self.announce()),
                have: Some(m.set.hashes()),
                ..Msg::default()
            }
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
                    let (epoch, missing) = {
                        let mf = self.mesh();
                        (
                            refuse_epoch(&mf.set, &m),
                            mf.set.missing_from(m.have.as_deref().unwrap_or(&[])),
                        )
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
                "records" => self.take(&lines, &m, &mut received, peer, deferred).await?,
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
                    if self.mesh().unsaved() {
                        self.core.retry_save();
                        if self.mesh().unsaved() {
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
        let res = self.core.commit_mesh(|mf| {
            let merged = mf.set.merge(&recs);
            if merged.added.is_empty() {
                return Err(if merged.full {
                    NOTHING_NEW_FULL
                } else {
                    NOTHING_NEW
                }
                .to_owned());
            }
            if let Some(d) = deferred
                && carries_peer_revoke(mf.set.view(), peer, &merged.added)
            {
                d.store(true, Ordering::SeqCst);
            }
            Ok(merged.full)
        });
        match res {
            Ok(c) => {
                let n = self.core.records();
                if n >= MAX_ORDINARY {
                    self.core.log(&format!(
                        "mesh holds {n} records: new members, names, locks and bindings are refused (revokes until {MAX_RECORDS}); start a new mesh"
                    ));
                }
                if c.save_error.is_some() {
                    return Err(lines.close(close_code::NOT_KEPT).await);
                }
                if c.value {
                    return Err(lines.close(close_code::MESH_FULL).await);
                }
                Ok(())
            }
            Err(CommitError::Rejected(r)) if r == NOTHING_NEW => Ok(()),
            Err(CommitError::Rejected(r)) if r == NOTHING_NEW_FULL => {
                Err(lines.close(close_code::MESH_FULL).await)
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
