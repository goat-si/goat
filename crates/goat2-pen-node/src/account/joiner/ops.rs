//! This part's control ops, answered in Go's shapes (`control.go:491-571`): `account.login` (with or without `wait`),
//! `account.login.complete`, `account.fleet.reset.complete`, `account.join.cancel`, `account.join.qr.refresh` and `account.delete`, which always answers
//! the full result with its error filled in.
//!
//! Owner: lane P2-G (account), part `joiner`.

use std::sync::Arc;

use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_proto::control::{Request, coded_error_line, error_line, unknown_op_message};

use super::delete::DeleteAccountOptions;
use super::fleet_reset::FleetResetRequest;
use super::login::{AccountLoginResult, login_line};
use super::seams::LoginErr;
use crate::account::Account;
use crate::account::client::{INTENT_FLEET_RESET, Start};
use crate::account::local::reject_remote_self_lockout;
use crate::control::{OpCall, OpFuture, OpHandler};
use crate::runtime::Install;

/// The ops this part serves.
pub const OPS: &[&str] = &[
    "account.login",
    "account.login.complete",
    "account.fleet.reset.complete",
    "account.join.cancel",
    "account.join.qr.refresh",
    "account.delete",
];

/// Registers every op of [`OPS`].
pub(crate) fn register(acct: &Arc<Account>, at: &mut Install<'_>) -> Result<(), String> {
    for op in OPS {
        let acct = Arc::clone(acct);
        let h: Arc<dyn OpHandler> =
            Arc::new(move |call: OpCall| -> OpFuture { Box::pin(serve(Arc::clone(&acct), call)) });
        at.op(op, h)?;
    }
    Ok(())
}

/// The options of `account.delete`: `deleteAccount`, with the top-level confirmation when it carries none.
pub(crate) fn delete_options(req: &Request) -> DeleteAccountOptions {
    let mut opts = req
        .delete_account
        .as_ref()
        .map(|o| DeleteAccountOptions {
            account_id: o.account_id.clone(),
            login_url: o.login_url.clone(),
            disconnect_relay: o.disconnect_relay,
            push_device_ids: o.push_device_ids.items().to_vec(),
            confirm: o.confirm,
            confirm_phrase: o.confirm_phrase.clone(),
        })
        .unwrap_or_default();
    if !opts.confirm && req.confirm {
        opts.confirm = true;
    }
    if opts.confirm_phrase.is_empty() && !req.confirm_phrase.is_empty() {
        opts.confirm_phrase.clone_from(&req.confirm_phrase);
    }
    opts
}

/// The `login.Start` an `account.login.complete` carries.
fn start_of(req: &Request) -> Start {
    Start {
        device_code: req.device_code.clone(),
        user_code: req.user_code.clone(),
        verification_uri: req.verification_uri.clone(),
        provider: req.provider.clone(),
        interval: req.interval,
        expires_in: req.expires_in,
        ..Start::default()
    }
}

fn login_answer(r: Result<AccountLoginResult, LoginErr>) -> Vec<u8> {
    match r {
        Ok(r) => login_line(&r),
        Err(e) => coded_error_line(&e.to_string(), e.code()),
    }
}

/// One op's answer line.
pub(crate) async fn answer(acct: &Account, req: &Request) -> Vec<u8> {
    let ctx = &acct.joiner.run;
    let out: Result<Vec<u8>, String> = match req.op.as_str() {
        "account.login" => match reject_remote_self_lockout(req) {
            Err(e) => Err(e),
            Ok(()) if req.wait && req.intent == INTENT_FLEET_RESET => Err(
                "a fleet reset sign-in cannot be waited for; finish it with account.fleet.reset.complete"
                    .into(),
            ),
            Ok(()) => {
                return login_answer(
                    acct.account_login_for(
                        ctx,
                        &req.provider,
                        &req.login_url,
                        &req.intent,
                        req.wait,
                    )
                    .await,
                );
            }
        },
        "account.fleet.reset.complete" => match reject_remote_self_lockout(req) {
            Err(e) => Err(e),
            Ok(()) => {
                let start = Start {
                    user_code: Default::default(),
                    verification_uri: String::new(),
                    ..start_of(req)
                };
                let r = FleetResetRequest {
                    provider: req.provider.clone(),
                    login_url: req.login_url.clone(),
                    start,
                    confirm_phrase: req.confirm_phrase.clone(),
                    recovery_code: req.recovery_code.clone(),
                };
                return login_answer(acct.fleet_reset_complete(ctx, r).await);
            }
        },
        "account.login.complete" => match reject_remote_self_lockout(req) {
            Err(e) => Err(e),
            Ok(()) => {
                return login_answer(
                    acct.account_login_complete_device_with_options(
                        ctx,
                        &req.provider,
                        &req.login_url,
                        start_of(req),
                        req.has_host_phones,
                    )
                    .await,
                );
            }
        },
        "account.join.cancel" => Ok(encoder_line(&acct.cancel_account_join())),
        "account.join.qr.refresh" => acct
            .account_join_qr_refresh()
            .await
            .map(|s| encoder_line(&s))
            .map_err(|e| e.to_string()),
        "account.delete" => {
            let (mut res, err) = acct.delete_account_cascade(ctx, delete_options(req)).await;
            if let Some(e) = err
                && res.error.is_empty()
            {
                res.error = e;
            }
            // Always the full result (completed, steps, error), so a caller reads each step's partial failure.
            Ok(encoder_line(&res))
        }
        op => Err(unknown_op_message(op)),
    };
    out.unwrap_or_else(|e| error_line(&e))
}

async fn serve(acct: Arc<Account>, mut call: OpCall) {
    let line = answer(&acct, &call.request).await;
    let _ = call.conn.write(&line).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_options_take_the_top_level_confirmation() {
        let req = Request::decode(
            br#"{"op":"account.delete","confirm":true,"confirmPhrase":"DELETE ACCOUNT"}"#,
        )
        .unwrap();
        let o = delete_options(&req);
        assert!(o.confirm);
        assert_eq!(o.confirm_phrase, "DELETE ACCOUNT");
        let req = Request::decode(
            br#"{"op":"account.delete","confirmPhrase":"x","deleteAccount":{"accountId":"a","confirmPhrase":"DELETE ACCOUNT","pushDeviceIds":["p"],"disconnectRelay":true}}"#,
        )
        .unwrap();
        let o = delete_options(&req);
        assert!(!o.confirm && o.disconnect_relay);
        assert_eq!(o.confirm_phrase, "DELETE ACCOUNT");
        assert_eq!(o.account_id, "a");
        assert_eq!(o.push_device_ids, vec!["p".to_owned()]);
    }

    #[test]
    fn remote_callers_cannot_sign_in() {
        let req = Request::decode(br#"{"op":"account.login","caller":"remote"}"#).unwrap();
        assert_eq!(
            reject_remote_self_lockout(&req).unwrap_err(),
            crate::account::local::ERR_REMOTE_SELF_LOCKOUT_BLOCKED
        );
        let req = Request::decode(br#"{"op":"account.login","caller":"local"}"#).unwrap();
        assert!(reject_remote_self_lockout(&req).is_ok());
    }

    #[test]
    fn complete_carries_the_device_flow() {
        let req = Request::decode(br#"{"op":"account.login.complete","deviceCode":"dc","userCode":"uc","verificationUri":"https://v","provider":"github","interval":3,"expiresIn":90}"#).unwrap();
        let st = start_of(&req);
        assert_eq!(st.device_code, "dc");
        assert_eq!(st.user_code, "uc");
        assert_eq!(st.verification_uri, "https://v");
        assert_eq!(st.provider, "github");
        assert_eq!((st.interval, st.expires_in), (3, 90));
    }
}
