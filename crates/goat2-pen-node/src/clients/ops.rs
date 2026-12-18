//! This lane's control ops, each answered in Go's shape (`{"error":...}` on failure; the server serves them only on a
//! verified connection of a node that has not failed closed): `temp_web.list`, `temp_web.revoke`,
//! `phone.account.pending`, `phone.account.watch`, `phone.account.answer`, `account.room.key`, `account.room.rotate`,
//! `revoke_jwt` and `revocation_status`.
//!
//! Owner: lane P2-H (phones and browsers). Ports these cases of `pen/internal/daemon/control.go:296-590` and
//! `ListTempWebSessions` / `RevokeTempWeb` (`temp_web.go:537-606`).

use std::sync::Arc;

use goat2_pen_proto::control::Request;
use goat2_pen_proto::control::answers::{
    RequestsReply, RevokeJwtReply, TempWebListResult, TempWebRevokeResult,
};
use goat2_pen_proto::control::error_line;
use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::tokens::tempweb::valid_temp_web_id;
use serde::Serialize;

use super::Clients;
use super::revocation::Event;
use crate::control::{OpCall, OpFuture, OpHandler};
use crate::runtime::Install;

/// The ops this lane serves.
pub const OPS: &[&str] = &[
    "temp_web.list",
    "temp_web.revoke",
    "phone.account.pending",
    "phone.account.watch",
    "phone.account.answer",
    "account.room.key",
    "account.room.rotate",
    "revoke_jwt",
    "revocation_status",
];

pub(crate) fn register(c: &Arc<Clients>, at: &mut Install<'_>) -> Result<(), String> {
    for op in OPS {
        let c = Arc::clone(c);
        let h: Arc<dyn OpHandler> =
            Arc::new(move |call: OpCall| -> OpFuture { Box::pin(serve(Arc::clone(&c), call)) });
        at.op(op, h)?;
    }
    Ok(())
}

fn reply<T: Serialize>(r: Result<T, String>) -> Vec<u8> {
    match r {
        Ok(v) => encoder_line(&v),
        Err(e) => error_line(&e),
    }
}

async fn serve(c: Arc<Clients>, call: OpCall) {
    let OpCall {
        request, mut conn, ..
    } = call;
    if request.op == "phone.account.watch" {
        c.watch_phone_admits(conn).await;
        return;
    }
    let line = answer(&c, &request).await;
    let _ = conn.write(&line).await;
}

/// The answer line of a one-shot op.
pub(crate) async fn answer(c: &Arc<Clients>, req: &Request) -> Vec<u8> {
    match req.op.as_str() {
        "temp_web.list" => reply(Ok(c.list_temp_web().await)),
        "temp_web.revoke" => reply(
            c.revoke_temp_web(&req.session_id, &req.grant_id, req.all)
                .await,
        ),
        "phone.account.pending" => reply(Ok(RequestsReply {
            requests: c.admits.views(c.core.now_ms()),
        })),
        "phone.account.answer" => reply(c.answer_phone_admit(&req.id, req.accept)),
        "account.room.key" => reply(
            c.room_key_for_phone(&req.caller_noise_pub, &req.caller_paired_at)
                .await,
        ),
        "account.room.rotate" => reply(c.rotate_room_key(req.revoke_phones.as_ref()).await),
        "revoke_jwt" => {
            let mut ev = Event {
                jti: req.jti.clone(),
                subject: req.subject.clone(),
                node_id: req.node_id.clone(),
                reason: req.reason.clone(),
                ..Event::default()
            };
            if req.ttl_ms > 0 {
                ev.expires_at =
                    Some(c.revocations.cache.now_ns() + i128::from(req.ttl_ms) * 1_000_000);
            }
            let (res, kicked) = c.revocations.apply(ev, None);
            reply(
                res.map(|e| RevokeJwtReply {
                    event: e.answer(),
                    kicked: i64::try_from(kicked).unwrap_or(i64::MAX),
                })
                .map_err(|e| e.to_string()),
            )
        }
        "revocation_status" => reply(Ok(c.revocations.cache.stats())),
        op => goat2_pen_proto::control::unknown_op(op),
    }
}

impl Clients {
    /// `ListTempWebSessions`: expired sessions closed first, then the live ones, newest first.
    pub async fn list_temp_web(&self) -> TempWebListResult {
        self.expire_temp_web().await;
        TempWebListResult {
            sessions: self
                .temp_web
                .list(u64::try_from(self.core.now_ms()).unwrap_or(0)),
        }
    }

    /// `RevokeTempWeb`: a durable tombstone for one session or grant (or every live session with `all`), then every
    /// matching tunnel closed 4401 before the answer.
    pub async fn revoke_temp_web(
        &self,
        session_id: &str,
        grant_id: &str,
        all: bool,
    ) -> Result<TempWebRevokeResult, String> {
        let now = u64::try_from(self.core.now_ms()).unwrap_or(0);
        if all {
            let (revoked, saved) = self.temp_web.revoke_all(now);
            let closed = self.close_temp_web(None).await;
            saved?;
            return Ok(TempWebRevokeResult {
                ok: true,
                revoked: i64::try_from(revoked).unwrap_or(i64::MAX),
                closed: i64::try_from(closed).unwrap_or(i64::MAX),
            });
        }
        let (sid, gid) = (session_id.trim(), grant_id.trim());
        if sid.is_empty() && gid.is_empty() {
            return Err("sessionId, grantId, or all=true is required".into());
        }
        if !sid.is_empty() && !valid_temp_web_id(sid) {
            return Err("invalid sessionId".into());
        }
        if !gid.is_empty() && !valid_temp_web_id(gid) {
            return Err("invalid grantId".into());
        }
        let (revoked, rs, rg, saved) = self.temp_web.revoke_one(sid, gid, now);
        let closed = self
            .close_temp_web(Some(&|s| {
                (!rs.is_empty() && s.session_id == rs) || (!rg.is_empty() && s.grant_id == rg)
            }))
            .await;
        saved?;
        Ok(TempWebRevokeResult {
            ok: true,
            revoked: i64::try_from(revoked).unwrap_or(i64::MAX),
            closed: i64::try_from(closed).unwrap_or(i64::MAX),
        })
    }
}
