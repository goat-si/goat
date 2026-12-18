//! The control ops of part `local`: `account.status`, `entitlement.set`, `account.early_access.redeem` and
//! `account.logout`, answered as `pen/internal/daemon/control.go:522-555` does (one JSON line; `{"error":...}` on
//! failure).
//!
//! Owner: lane P2-G (account), part `local`.

use std::sync::Arc;

use goat2_pen_proto::control::error_line;
use goat2_pen_proto::control::goencode::encoder_line;

use super::super::Account;
use super::super::client::Ctx;
use super::signout::reject_remote_self_lockout;
use crate::control::{OpCall, OpFuture, OpHandler};
use crate::runtime::Install;

/// The ops this part serves.
pub const OPS: &[&str] = &[
    "account.status",
    "entitlement.set",
    "account.early_access.redeem",
    "account.logout",
];

pub(crate) fn register(acct: &Arc<Account>, at: &mut Install<'_>) -> Result<(), String> {
    for op in OPS {
        let a = Arc::clone(acct);
        let h: Arc<dyn OpHandler> =
            Arc::new(move |call: OpCall| -> OpFuture { Box::pin(serve(Arc::clone(&a), call)) });
        at.op(op, h)?;
    }
    Ok(())
}

/// The answer line of one op.
pub(crate) async fn answer(acct: &Account, req: &goat2_pen_proto::control::Request) -> Vec<u8> {
    let out: Result<Vec<u8>, String> = match req.op.as_str() {
        "account.status" => Ok(encoder_line(&acct.account_status())),
        "entitlement.set" => {
            acct.set_entitlement_token(&req.token);
            Ok(encoder_line(&acct.account_status()))
        }
        "account.early_access.redeem" => acct
            .account_redeem_early_access_code(&Ctx::background(), &req.code, &req.login_url)
            .await
            .map(|r| encoder_line(&r.to_answer()))
            .map_err(|e| e.to_string()),
        "account.logout" => match reject_remote_self_lockout(req) {
            Err(e) => Err(e),
            Ok(()) => acct
                .account_logout_context(&Ctx::background())
                .await
                .map(|r| encoder_line(&r)),
        },
        op => Err(goat2_pen_proto::control::unknown_op_message(op)),
    };
    out.unwrap_or_else(|e| error_line(&e))
}

async fn serve(acct: Arc<Account>, mut call: OpCall) {
    let line = answer(&acct, &call.request).await;
    let _ = call.conn.write(&line).await;
}
