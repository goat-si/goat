//! Host-core's side of `crate::bot::mcp` (goat2-host-bot): `bot.notes_read` and `bot.notes_change`.

pub(crate) use goat2_host_memory::bot::mcp::NOTES_LOCK;

use crate::api::{BotNotesChangeArgs, BotNotesReadArgs, Caller, SurfaceResult};
use crate::core::Host;

pub(crate) async fn notes_read(
    host: &Host,
    caller: &Caller,
    args: BotNotesReadArgs,
) -> SurfaceResult {
    host.bot_runtime().notes_read(host, caller, args).await
}

pub(crate) async fn notes_change(
    host: &Host,
    caller: &Caller,
    args: BotNotesChangeArgs,
) -> SurfaceResult {
    host.bot_runtime().notes_change(host, caller, args).await
}
