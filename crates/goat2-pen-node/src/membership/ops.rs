//! The membership control ops: `invite` (plain), `push`, `revoke`, `leave`, `join`, `name`, `owner`, `reconnect`,
//! `adopt` and `lock`, each answered in Go's shape (`{"error":...}` on failure). The server serves them only on a
//! verified connection of a node that has not failed closed (P2-A's gates). `relays` is P2-C's op.
//!
//! Owner: lane P2-B (membership). Ports the cases of `pen/internal/daemon/control.go:291-590` for these ops and
//! `ops.go` (`setOwner`, `revoke`, `rename`), `account.go:381-403` (`setLock`). `lock on` signs account state:
//! it is refused ([`LOCK_ON_REFUSED`]) unless the daemon honours account state (`Settings::honour_accounts`, D7a
//! lifted with the account lane).

use std::sync::Arc;

use goat2_pen_proto::control::answers::{LockReply, PushResult, ResultsReply};
use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::control::{error_line, go_quote, unknown_op_message};
use goat2_pen_proto::identity::valid_node_name;
use goat2_pen_proto::mesh::owner::{ERR_OWNER_REQUIRES_V2, valid_owner_name};
use goat2_pen_proto::mesh::record::{
    EPOCH_SHARED, RecordFields, TYPE_LOCK, TYPE_NAME, TYPE_OWNER, TYPE_REVOKE,
};
use goat2_pen_proto::mesh::set::ERR_NOT_MEMBER;

use super::node::Membership;
use crate::control::status::{base_status, ls, ls_line, owner_status};
use crate::control::{OpCall, OpFuture, OpHandler};
use crate::runtime::{CommitError, Core, Install, StopReason, check_config};

/// The ops this lane serves.
pub const OPS: &[&str] = &[
    "invite",
    "push",
    "revoke",
    "leave",
    "join",
    "name",
    "owner",
    "reconnect",
    "adopt",
    "lock",
];

/// The refusal of `lock on` on a daemon that does not honour account state: a lock-on record is account state D7a
/// refuses.
pub const LOCK_ON_REFUSED: &str = "lock mode is account state goat2-pen-rust cannot honour yet (D7a), so it signs no lock; run the Go goat2-pen on this home to turn it on";

/// Registers every op of [`OPS`].
pub(crate) fn register(m: &Arc<Membership>, at: &mut Install<'_>) -> Result<(), String> {
    for op in OPS {
        let m = Arc::clone(m);
        let h: Arc<dyn OpHandler> =
            Arc::new(move |call: OpCall| -> OpFuture { Box::pin(serve(Arc::clone(&m), call)) });
        at.op(op, h)?;
    }
    Ok(())
}

fn results_line(results: Option<Vec<PushResult>>) -> Vec<u8> {
    encoder_line(&ResultsReply { results })
}

fn spawn_push(m: &Arc<Membership>) {
    let m = Arc::clone(m);
    tokio::spawn(async move {
        m.push_all().await;
    });
}

/// `join`'s answer: the `ls` line, with `requiresPostJoinSignIn` when the person still has to sign in here.
fn joined_line(core: &Core, requires_post_join_sign_in: bool) -> Vec<u8> {
    #[derive(serde::Serialize)]
    struct Joined<T: serde::Serialize> {
        #[serde(flatten)]
        ls: T,
        #[serde(
            rename = "requiresPostJoinSignIn",
            skip_serializing_if = "std::ops::Not::not"
        )]
        requires_post_join_sign_in: bool,
    }
    encoder_line(&Joined {
        ls: ls(core),
        requires_post_join_sign_in,
    })
}

async fn serve(m: Arc<Membership>, mut call: OpCall) {
    let req = call.request.clone();
    let out: Result<Vec<u8>, String> = match req.op.as_str() {
        "invite" => return super::invite::serve(m, call).await,
        "leave" => return leave(m, call).await,
        "push" => Ok(results_line(m.push_all().await)),
        "revoke" => m
            .revoke(&req.subject, req.compromised)
            .await
            .map(results_line),
        "join" => m
            .join(req.token.as_ref(), &req.name)
            .await
            .map(|needs_sign_in| joined_line(&m.core, needs_sign_in)),
        "adopt" => m.adopt().await.map(|()| ls_line(&m.core)),
        "name" => m
            .rename(&req.name)
            .map(|()| encoder_line(&base_status(&m.core))),
        "owner" => m.set_owner(&req.owner_name).map(|()| {
            let mut s = base_status(&m.core);
            s.owner = owner_status(&m.core);
            encoder_line(&s)
        }),
        "reconnect" => m.reconnect().map(|()| encoder_line(&base_status(&m.core))),
        "lock" => m.set_lock(req.on).await.map(|results| {
            encoder_line(&LockReply {
                locked: m.core.view().locked,
                results,
            })
        }),
        op => Err(unknown_op_message(op)),
    };
    let line = out.unwrap_or_else(|e| error_line(&e));
    let _ = call.conn.write(&line).await;
}

/// `leave`: one at a time; it runs to its end even when the client stops waiting, then the daemon stops.
async fn leave(m: Arc<Membership>, mut call: OpCall) {
    use std::sync::atomic::Ordering;
    if m.leaving.swap(true, Ordering::SeqCst) {
        let e = "this node is already leaving its mesh; run goat2-pen leave again once that has finished";
        let _ = call.conn.write(&error_line(e)).await;
        return;
    }
    // After the mark, which a fleet reset looks at after its own: they never both go on.
    if let Some(e) = m.account_hooks().and_then(|h| h.leave_refused()) {
        m.leaving.store(false, Ordering::SeqCst);
        let _ = call.conn.write(&error_line(&e)).await;
        return;
    }
    match m.leave().await {
        Ok(res) => {
            let _ = call.conn.write(&results_line(res)).await;
            m.core.stop(StopReason::Left);
        }
        Err(e) => {
            m.leaving.store(false, Ordering::SeqCst);
            let _ = call.conn.write(&error_line(&e)).await;
        }
    }
}

const SAME_OWNER: &str = "\u{0}same owner";

impl Membership {
    /// `revoke`: signs a revoke of `subject` (a member's signPub) and pushes it. A key already revoked can be revoked
    /// again as compromised (a machine found stolen after it left). The revoked node's push devices are revoked
    /// through the account lane before the push (`ops.go:60-63`).
    pub(crate) async fn revoke(
        self: &Arc<Self>,
        subject: &str,
        compromised: bool,
    ) -> Result<Option<Vec<PushResult>>, String> {
        let v = self.core.view();
        let target = match (v.members.get(subject), v.revoked.get(subject)) {
            (Some(m), _) => m.node_id.clone(),
            (None, Some(m)) if compromised => m.node_id.clone(),
            _ => {
                return Err(
                    "not a current member (a revoked one can only be revoked again with --compromised)"
                        .into(),
                );
            }
        };
        if subject == self.self_key() {
            return Err("to remove this node, use goat2-pen leave".into());
        }
        self.append(
            TYPE_REVOKE,
            &RecordFields {
                subjects: Some(vec![subject.to_owned()]),
                compromised,
                ..RecordFields::default()
            },
        )?;
        if !target.is_empty()
            && let Some(h) = self.account_hooks()
        {
            h.revoked(&target).await;
        }
        Ok(self.push_all().await)
    }

    /// `rename`: signs a name record for this node and saves the name in config.json.
    pub(crate) fn rename(self: &Arc<Self>, name: &str) -> Result<(), String> {
        if !valid_node_name(name) {
            return Err(format!("invalid name {}", go_quote(name.as_bytes())));
        }
        let v = self.core.view();
        if v.members
            .get(self.self_key())
            .is_some_and(|m| m.name == name)
        {
            return Ok(());
        }
        self.append(
            TYPE_NAME,
            &RecordFields {
                subject: self.self_key().to_owned(),
                name: name.to_owned(),
                ..RecordFields::default()
            },
        )?;
        self.core.update_config(|c| c.name = name.to_owned());
        self.save_config()?;
        spawn_push(self);
        Ok(())
    }

    /// `setOwner` with `RenameOwner`: a new owner record with `name` (Pen 2 meshes), keeping the current record's
    /// account id and avatar; the same name signs nothing.
    pub(crate) fn set_owner(self: &Arc<Self>, name: &str) -> Result<(), String> {
        if !valid_owner_name(name) {
            return Err(
                "invalid owner name: 1 to 64 characters, not blank, no control characters".into(),
            );
        }
        let at = self.core.now_ms();
        let res = self.core.commit_mesh(|mf| {
            if !mf.set.shares || mf.set.version < EPOCH_SHARED {
                return Err(ERR_OWNER_REQUIRES_V2.to_owned());
            }
            if !mf.set.is_member(&self.id) {
                return Err(ERR_NOT_MEMBER.to_owned());
            }
            // the current owner's account id and avatar were checked when its record was replayed
            let mut f = RecordFields {
                owner_name: name.to_owned(),
                lamport: 1,
                updated_at: at,
                ..RecordFields::default()
            };
            if let Some(o) = mf.set.owner() {
                if o.owner_name == name {
                    return Err(SAME_OWNER.to_owned());
                }
                f.lamport = o
                    .lamport
                    .checked_add(1)
                    .ok_or("mesh: owner lamport overflow")?;
                f.account_id = o.account_id;
                f.avatar = o.avatar;
            }
            mf.set.append(&self.id, TYPE_OWNER, at, &f).map_err(|e| e.0)
        });
        match res {
            Err(CommitError::Rejected(e)) if e == SAME_OWNER => Ok(()),
            Err(CommitError::Rejected(e)) if e == ERR_OWNER_REQUIRES_V2 => {
                Err("this mesh has no owner name: it was made by an older Pen".into())
            }
            Err(e) => Err(e.to_string()),
            Ok(c) => match c.save_error {
                Some(e) => Err(e),
                None => {
                    spawn_push(self);
                    Ok(())
                }
            },
        }
    }

    /// `reconnect`: reloads the relay list from config.json and restarts the uplinks when it changed (or P2-C
    /// replaced one).
    pub(crate) fn reconnect(&self) -> Result<(), String> {
        let (cfg, found) = self
            .core
            .home()
            .load_config_found()
            .map_err(|e| e.to_string())?;
        let mut changed = false;
        if found {
            check_config(&cfg).map_err(|e| e.to_string())?;
            let list = cfg.relay_list();
            changed = list != self.core.config().relay_list();
            self.core.update_config(|c| {
                if changed {
                    c.set_relays(&list);
                }
                c.relays_off = cfg.relays_off;
            });
            if changed {
                self.relay_hooks().forget_learned(&self.core);
            }
        }
        if changed || self.relay_hooks().any_replaced(&self.core) {
            self.core.start_uplinks();
        } else {
            self.relay_hooks().redial_disconnected(&self.core);
        }
        Ok(())
    }

    /// `setLock`: signs a lock record once every member runs pen 1.1. Turning lock mode on signs an account-state
    /// record: on a daemon that does not honour account state D7a refuses it, so it is refused here before any effect;
    /// on one that does, on and off are Go's.
    pub(crate) async fn set_lock(
        self: &Arc<Self>,
        on: bool,
    ) -> Result<Option<Vec<PushResult>>, String> {
        let v = self.core.view();
        if !on && !v.locked {
            return Ok(None);
        }
        if on && v.locked && v.explicit_lock {
            return Ok(None);
        }
        if on && !self.core.settings().honour_accounts {
            return Err(LOCK_ON_REFUSED.into());
        }
        self.require_v11("lock mode changes").await?;
        self.append(
            TYPE_LOCK,
            &RecordFields {
                on,
                ..RecordFields::default()
            },
        )?;
        if self.core.view().locked != on {
            return Err("the lock record had no effect (a lock signed elsewhere is not in its past yet; sync and try again)".into());
        }
        Ok(self.push_all().await)
    }
}
