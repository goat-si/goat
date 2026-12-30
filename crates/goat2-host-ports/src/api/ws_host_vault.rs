//! The answers of a host that serves no sealed secrets or Vault commands, and the short names of [super::WsHost].

use std::sync::Arc;

use goat2_contracts::CommandError;
use tokio::sync::watch::Receiver;

use super::CommandReply;
use super::types::not_available;

pub(super) type BoxCmdRes<T> = Result<T, Box<CommandError>>;
pub(super) type OptArc<T> = Option<Arc<T>>;
pub(super) type OptWatch<T> = Option<Receiver<T>>;

#[allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type
pub(super) fn sealed_unavailable() -> CommandReply {
    Err(not_available(
        "sealed answers are not available on this machine",
    ))
}

#[allow(clippy::result_large_err)] // reason: CommandError is the command router's wire error type
pub(super) fn vault_unavailable() -> CommandReply {
    Err(not_available(
        "this Vault action is not available on this machine",
    ))
}
