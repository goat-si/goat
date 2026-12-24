//! This part's control ops, each answered in Go's shape (`{"error":...}` on failure): `login-bind`,
//! `account-unbind`, `pending`, `account.pending`, `pending.watch`, `account.pending.watch`, `approve`,
//! `account.approve`, `deny`, `account.deny`, `account.denied`, `account.undeny`, `account.qr.inspect` and
//! `account.qr.approve`.
//!
//! Owner: lane P2-G (account), part `admission`. Ports the cases of `pen/internal/daemon/control.go:291-590` for these
//! ops (`handleControl`'s `pending.watch`, `do`'s cases) and `pending.go:412-455` (`watchPending`).

use std::sync::Arc;

use goat2_pen_proto::control::answers::{
    ApproveResult as ApproveReply, BindReply, ClearedReply, DeniedReply, Pending as PendingJson,
    PendingReply, RequestsReply,
};
use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::control::request::Account as RequestAccount;
use goat2_pen_proto::control::{Request, error_line, unknown_op_message};
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::mesh::record::{Account as MeshAccount, Card, LoginKey};
use goat2_pen_store::pending::Pending;
use serde::Serialize;
use serde::ser::SerializeMap as _;

use super::approve::ApproveResult;
use super::pending::pending_view;
use crate::account::Account;
use crate::account::client::Ctx;
use crate::control::status::base_status;
use crate::control::{MemberJson, OpCall, OpFuture, OpHandler};
use crate::runtime::Install;

/// The ops this part serves.
pub(crate) const OPS: &[&str] = &[
    "login-bind",
    "account-unbind",
    "pending",
    "account.pending",
    "pending.watch",
    "account.pending.watch",
    "approve",
    "account.approve",
    "deny",
    "account.deny",
    "account.denied",
    "account.undeny",
    "account.qr.inspect",
    "account.qr.approve",
];

/// Registers every op of [`OPS`].
pub(crate) fn register(acct: &Arc<Account>, at: &mut Install<'_>) -> Result<(), String> {
    for op in OPS {
        let a = Arc::clone(acct);
        let h: Arc<dyn OpHandler> =
            Arc::new(move |call: OpCall| -> OpFuture { Box::pin(serve(Arc::clone(&a), call)) });
        at.op(op, h)?;
    }
    Ok(())
}

/// A card as Go's `*mesh.Card` marshals (`{"body","sig"}`, base64url).
pub(super) struct CardJson(Card);

impl Serialize for CardJson {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = s.serialize_map(Some(2))?;
        m.serialize_entry("body", &b64::encode(&self.0.body))?;
        m.serialize_entry("sig", &b64::encode(&self.0.sig))?;
        m.end()
    }
}

/// A request as op `pending` lists it and op `deny` answers it (Go's `Pending`, every field).
pub(super) fn pending_json(p: &Pending) -> PendingJson<CardJson> {
    PendingJson {
        id: p.id.clone(),
        fingerprint: p.fingerprint.clone(),
        name: p.name.clone(),
        node_id: p.node_id.clone(),
        sign_pub: p.sign_pub.clone(),
        email: p.email.clone(),
        sub: p.sub.clone(),
        account_id: p.account_id.clone(),
        kid: p.kid.clone(),
        issuer: p.issuer.clone(),
        assertion: p.assertion.as_str().into(),
        at: p.at,
        card: p.card.clone().map(CardJson),
        request_id: p.request_id.clone(),
        qr_challenge: p.qr_challenge.as_str().into(),
        qr_expires_at: p.qr_expires_at,
        qr_used: p.qr_used,
        verify_code: p.verify_code.as_str().into(),
        device_os: p.device_os.clone(),
        observed_remote_addr: p.observed_remote_addr.clone(),
        host_fingerprint: p.host_fingerprint.clone(),
        mesh_id: p.mesh_id.clone(),
        approver_node_id: p.approver_node_id.clone(),
        acct_gen: p.acct_gen,
    }
}

fn approve_line(r: ApproveResult) -> Vec<u8> {
    encoder_line(&ApproveReply {
        member: MemberJson(r.member),
        results: r.results,
    })
}

/// A control request's binding as a mesh record's.
pub(crate) fn mesh_account(a: &RequestAccount) -> MeshAccount {
    MeshAccount {
        login_url: a.login_url.clone(),
        login_key: LoginKey {
            kid: a.login_key.kid.clone(),
            pub_key: a.login_key.public.clone(),
        },
        sub: a.sub.clone(),
        account_id: a.account_id.clone(),
        provider: a.provider.clone(),
    }
}

/// `subject`, else `id` (`approve`, `account.approve`, `account.deny`, `account.undeny`).
fn subject_or_id(req: &Request) -> &str {
    if req.subject.is_empty() {
        &req.id
    } else {
        &req.subject
    }
}

async fn serve(acct: Arc<Account>, mut call: OpCall) {
    let req = call.request.clone();
    let now = acct.core.now_ms();
    let out: Result<Vec<u8>, String> = match req.op.as_str() {
        "pending.watch" | "account.pending.watch" => return watch_pending(acct, call).await,
        "login-bind" | "account-unbind" => login_bind(&acct, &req).await,
        "pending" => {
            // Go's `append([]Pending(nil), b.list...)`: no request is `null`.
            let list = acct.admission.pending.all(now);
            Ok(encoder_line(&PendingReply {
                pending: (!list.is_empty()).then(|| list.iter().map(pending_json).collect()),
            }))
        }
        "account.pending" => Ok(encoder_line(&RequestsReply {
            requests: acct.admission.pending.views(now),
        })),
        "approve" | "account.approve" => acct.approve(subject_or_id(&req)).await.map(approve_line),
        "deny" => acct.deny(&req.subject).map(|p| {
            encoder_line(&DeniedReply {
                denied: pending_json(&p),
            })
        }),
        "account.deny" => acct.deny(subject_or_id(&req)).map(|p| {
            encoder_line(&DeniedReply {
                denied: pending_view(&p),
            })
        }),
        "account.denied" => crate::account::local::reject_remote_self_lockout(&req).map(|()| {
            encoder_line(&DeniedReply {
                denied: acct.admission.pending.denied_views(now),
            })
        }),
        "account.undeny" => crate::account::local::reject_remote_self_lockout(&req)
            .and_then(|()| acct.admission.pending.undeny(subject_or_id(&req), now))
            .map(|cleared| encoder_line(&ClearedReply { cleared })),
        "account.qr.inspect" => acct.inspect_account_qr(&req).map(|r| encoder_line(&r)),
        "account.qr.approve" => acct.approve_account_qr(&req).await.map(approve_line),
        op => Err(unknown_op_message(op)),
    };
    let line = out.unwrap_or_else(|e| error_line(&e));
    let _ = call.conn.write(&line).await;
}

/// `login-bind` and `account-unbind`: a remote caller may not change this node's account; an unbind signs the node
/// out afterwards.
async fn login_bind(acct: &Arc<Account>, req: &Request) -> Result<Vec<u8>, String> {
    crate::account::local::reject_remote_self_lockout(req)?;
    let unbind = req.op == "account-unbind";
    let binding = if unbind {
        None
    } else {
        Some(
            req.account
                .as_ref()
                .map(mesh_account)
                .ok_or_else(|| "login-bind needs an account".to_owned())?,
        )
    };
    let results = acct.bind_account(binding).await?;
    if unbind {
        acct.account_logout_context(&Ctx::background()).await?;
    }
    Ok(encoder_line(&BindReply {
        results,
        status: base_status(&acct.core),
    }))
}

/// `watchPending`: the sanitized pending requests at once, then a line at each change; at most eight watchers.
async fn watch_pending(acct: Arc<Account>, mut call: OpCall) {
    let book = &acct.admission.pending;
    let (key, mut rx, first) = match book.watch(acct.core.now_ms()) {
        Ok(w) => w,
        Err(e) => {
            let _ = call.conn.write(&error_line(&e)).await;
            return;
        }
    };
    struct Unwatch<'a>(&'a super::pending::PendingBook, u64);
    impl Drop for Unwatch<'_> {
        fn drop(&mut self) {
            self.0.unwatch(self.1);
        }
    }
    let _unwatch = Unwatch(book, key);
    let mut parts = call.conn.into_parts();
    let (reader, writer) = (&mut parts.reader, &mut parts.writer);
    if writer.write(&first).await.is_err() {
        return;
    }
    let mut stop = acct.core.stop_signal();
    loop {
        tokio::select! {
            line = rx.recv() => match line {
                Some(l) => if writer.write(&l).await.is_err() { return },
                None => return,
            },
            () = reader.gone() => return,
            _ = stop.stopped() => return,
        }
    }
}
