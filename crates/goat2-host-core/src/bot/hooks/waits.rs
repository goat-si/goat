//! Host-core's side of `crate::bot::waits` (goat2-host-bot): the wait wake fence the actor claims and
//! the `bot.wait_until` / `bot.list_waits` / `bot.cancel_wait` surfaces.

use goat2_contracts::ThreadId;

use crate::api::{BotCancelWaitArgs, BotListWaitsArgs, BotWaitUntilArgs, Caller, SurfaceResult};
use crate::core::Host;

pub fn claim_wake_fence(
    host: &Host,
    thread: &ThreadId,
    request: &str,
) -> Option<tokio::sync::OwnedMutexGuard<()>> {
    host.bot_runtime().claim_wake_fence(host, thread, request)
}

pub fn wake_fence_valid(host: &Host, thread: &ThreadId) -> bool {
    host.bot_runtime().wake_fence_valid(host, thread)
}

pub async fn wait_until(host: &Host, caller: &Caller, args: BotWaitUntilArgs) -> SurfaceResult {
    let _ticket = match crate::bot::runtime::BotWrite::effect(host, caller) {
        Ok(ticket) => ticket,
        Err(refused) => return *refused,
    };
    host.bot_runtime().wait_until(host, caller, args).await
}

pub fn list_waits(host: &Host, caller: &Caller, args: BotListWaitsArgs) -> SurfaceResult {
    host.bot_runtime().list_waits(host, caller, args)
}

pub fn cancel_wait(host: &Host, caller: &Caller, args: BotCancelWaitArgs) -> SurfaceResult {
    let _ticket = match crate::bot::runtime::BotWrite::effect(host, caller) {
        Ok(ticket) => ticket,
        Err(refused) => return *refused,
    };
    host.bot_runtime().cancel_wait(host, caller, args)
}
