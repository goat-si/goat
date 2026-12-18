//! Pushes: a sync with each other member, with bounded concurrency and a time limit each, and the result each member
//! gave (`taken`, `offline`, `refused` or a reason). The session itself is opened by a [`MemberDialer`], the port the
//! sessions lane (P2-D) implements with its path race and Noise initiator; a node without one answers every member
//! with [`NO_DIALER`] and changes nothing.
//!
//! Owner: lane P2-B (membership). Ports `pen/internal/daemon/push.go:21-186` (`pushAll`, `pushTo`, `pushWithin`,
//! `push`, `directClose`) and the dial seams `openMemberPathsFallback` and `OpenAny` as a port.

use std::sync::Arc;

use futures_util::StreamExt as _;
use futures_util::future::BoxFuture;
use goat2_pen_net::conn::LinkError;
use goat2_pen_net::direct::DIRECT_LABEL;
use goat2_pen_proto::control::answers::PushResult;
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::view::Member;
use goat2_pen_proto::tokens::invite::InviteToken;
use goat2_pen_proto::wire::close_code;
use tokio::time::{Duration, Instant};

use super::lines::{DEADLINE, MeshLink, SessionError};
use super::node::Membership;
use super::sync::Side;
use crate::runtime::Core;

/// What a member answers when this node has no session dialer.
pub const NO_DIALER: &str =
    "goat2-pen-rust cannot open sessions to members yet (no session dialer is installed)";
/// A push whose member or mesh this node no longer has.
pub const STALE_PUSH: &str = "this node's mesh changed during the push";

/// The sessions this lane opens; P2-D implements it (Go's `openMemberPathsFallback` and `OpenAny` with the Noise
/// initiator). Errors carry the close code that ended the attempt (Go's `relay.CodeOf`).
pub trait MemberDialer: Send + Sync {
    /// A confirmed kind 0x01 session with payload `{"v":1,"stream":"mesh"}` to member `m` over its direct candidates,
    /// the relay plan and the fallback relays (with the entitlement); the link and the path label that won (a relay
    /// URL, or [`DIRECT_LABEL`]).
    fn open_mesh<'a>(
        &'a self,
        core: &'a Arc<Core>,
        m: &'a Member,
    ) -> BoxFuture<'a, Result<(MeshLink, String), LinkError>>;

    /// A confirmed kind 0x03 join session to the node `tok` names, through its relays (`OpenAny`, retrying a 4404 after
    /// 300 ms, 1 s and 2 s), with the join PSK of its secret and payload `{"v":1,"stream":"join","invite":..,"name":..}`.
    fn open_join<'a>(
        &'a self,
        core: &'a Arc<Core>,
        id: &'a PenIdentity,
        tok: &'a InviteToken,
        name: &'a str,
    ) -> BoxFuture<'a, Result<MeshLink, LinkError>>;
}

/// `directClose`: a close code on a direct path is plain ws and never the member's refusal.
fn direct_close(used: &str, e: SessionError) -> SessionError {
    if used == DIRECT_LABEL {
        return SessionError::other(format!("direct path: {}", e.msg));
    }
    e
}

impl Membership {
    /// `pushAll`.
    pub async fn push_all(self: &Arc<Self>) -> Option<Vec<PushResult>> {
        self.push_to(self.core.view().sorted_members()).await
    }

    /// `pushTo`: retries an unsaved mesh first, then pushes within the push limit.
    pub async fn push_to(self: &Arc<Self>, members: Vec<Member>) -> Option<Vec<PushResult>> {
        self.core.retry_save();
        self.push_within(members, self.opts.push_timeout).await
    }

    /// `pushWithin`: every member but this node, at most `push_concurrency` at once, each within `limit`; sorted by
    /// name. None (Go's nil) when there is nobody to push to. A push the daemon's stop ends answers Go's canceled text.
    pub async fn push_within(
        self: &Arc<Self>,
        members: Vec<Member>,
        limit: Duration,
    ) -> Option<Vec<PushResult>> {
        let me = self.core.keys().node_id.clone();
        let targets: Vec<Member> = members.into_iter().filter(|m| m.node_id != me).collect();
        if targets.is_empty() {
            return None;
        }
        let workers = self.opts.push_concurrency.max(1).min(targets.len());
        let mut out: Vec<PushResult> = futures_util::stream::iter(targets)
            .map(|m| {
                let this = Arc::clone(self);
                async move {
                    let mut stop = this.core.stop_signal();
                    let result = if stop.is_stopped() {
                        "error: context canceled".to_owned()
                    } else {
                        tokio::select! {
                            r = this.push_one(&m, limit) => r,
                            _ = stop.stopped() => "error: context canceled".to_owned(),
                        }
                    };
                    PushResult {
                        node_id: m.node_id,
                        name: m.name,
                        result,
                    }
                }
            })
            .buffer_unordered(workers)
            .collect()
            .await;
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Some(out)
    }

    /// `push`: one member's sync and its result.
    async fn push_one(&self, m: &Member, limit: Duration) -> String {
        if b64::decode_key(&m.noise_pub).is_none() {
            return "error: bad member key".into();
        }
        // D7a: a node that failed closed (perhaps on a batch an earlier push of this round received) dials nobody
        if let Some(r) = self.core.fail_closed() {
            return format!("error: this node failed closed: {r}");
        }
        let Some(dialer) = self.dialer() else {
            return format!("error: {NO_DIALER}");
        };
        // the push belongs to the mesh it was asked in: a member of that mesh, synced only while it is this node's
        let pinned = {
            let v = self.core.view();
            if !v.members.contains_key(&m.sign_pub) {
                return format!("error: {STALE_PUSH}");
            }
            v.mesh_id.clone()
        };
        let deadline = Instant::now() + limit;
        let opened = tokio::time::timeout_at(deadline, dialer.open_mesh(&self.core, m)).await;
        let (link, used) = match opened {
            Err(_) => return self.result_of(m, &SessionError::other(DEADLINE)),
            Ok(Err(e)) => return self.result_of(m, &e.into()),
            Ok(Ok(x)) => x,
        };
        if let Some(r) = self.core.fail_closed() {
            link.close(close_code::NORMAL).await;
            return format!("error: this node failed closed: {r}");
        }
        let r = self
            .sync(
                link.as_ref(),
                &m.noise_pub,
                Side::Initiator,
                Some(&pinned),
                None,
                deadline,
            )
            .await;
        link.close(close_code::NORMAL).await;
        match r {
            Err(e) => self.result_of(m, &direct_close(&used, e)),
            Ok(()) => {
                self.core.mark_seen(&m.noise_pub, true, &used);
                self.relay_hooks().note_member_relay(&self.core, &used);
                "taken".into()
            }
        }
    }

    /// The result text of a failed push (`push`'s `res`).
    fn result_of(&self, m: &Member, e: &SessionError) -> String {
        match e.code {
            close_code::OFFLINE => {
                self.core.mark_seen(&m.noise_pub, false, "");
                "offline".into()
            }
            close_code::NOT_ADMITTED => "refused".into(),
            close_code::CAPS => {
                "not taken: the relay is busy (4429); run goat2-pen push to retry".into()
            }
            close_code::MESH_FULL => "not taken: its mesh is full (4508)".into(),
            close_code::EPOCH => {
                "not taken: it runs an older Pen than this mesh needs (4509)".into()
            }
            close_code::NOT_KEPT => "not taken: it cannot write its state folder (4507)".into(),
            _ => {
                // a sleeping machine's dials time out instead of closing 4404: not reachable now either way
                self.core.mark_seen(&m.noise_pub, false, "");
                format!("error: {}", e.msg)
            }
        }
    }
}
