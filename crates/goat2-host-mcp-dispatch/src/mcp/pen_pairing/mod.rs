//! Host-backed MCP handlers for guided Pen pairing and VM attach/detach (`pen.phone_pairings`,
//! `pen.pair_machine`, `pen.unpair_machine`, `pen.create_phone_invite`, `pen.answer_phone_pairing`,
//! `pen.cancel_phone_invite`).
//!
//! The write tools need a top-level conversation of the owner and pass the control-plane write gate.
//! An approval is bound to the resolved identity and the state it was shown for. An invite is in one
//! tool answer: receipts, logs, errors and `pen.phone_pairings` never hold it.

use serde_json::Value;

use crate::api::{Caller, SurfaceResult};
use crate::core::Host;

mod execute;
mod policy;
mod summary;

#[cfg(test)]
mod tests;

/// Dispatch any `pen.*` guided pairing MCP path.
pub(crate) async fn handle_host(
    host: &Host,
    caller: &Caller,
    path: &str,
    args: Value,
) -> Option<SurfaceResult> {
    match path {
        "pen.phone_pairings" => Some(execute::handle_phone_pairings(host, caller, args).await),
        "pen.pair_machine" => Some(execute::handle_pair_machine(host, caller, args).await),
        "pen.unpair_machine" => Some(execute::handle_unpair_machine(host, caller, args).await),
        "pen.create_phone_invite" => {
            Some(execute::handle_create_phone_invite(host, caller, args).await)
        }
        "pen.answer_phone_pairing" => {
            Some(execute::handle_answer_phone_pairing(host, caller, args).await)
        }
        "pen.cancel_phone_invite" => {
            Some(execute::handle_cancel_phone_invite(host, caller, args).await)
        }
        _ => None,
    }
}
