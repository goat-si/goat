//! Host-core's side of `crate::bot::proposals` (goat2-host-bot): the switch (pure) and the proposal
//! surfaces.

use goat2_contracts::{BotProposal, CommandError, CommandValue};

use crate::api::{BotProposeArgs, Caller, SurfaceResult};
use crate::core::Host;

/// Proposals are enabled unless the environment contains a kill switch value.
pub const SWITCH_ENV: &str = "GOAT2_BOT_PROPOSALS";

pub fn enabled() -> bool {
    switch_on(std::env::var(SWITCH_ENV).ok().as_deref())
}

pub fn switch_on(value: Option<&str>) -> bool {
    goat2_host_ports::bot::watchdog::switch_on(value)
}

pub async fn list(host: &Host) -> Result<CommandValue, CommandError> {
    host.bot_runtime().proposals_list(host).await
}

pub async fn resolve(host: &Host, id: &str, accept: bool) -> Result<CommandValue, CommandError> {
    host.bot_runtime().proposals_resolve(host, id, accept).await
}

pub async fn propose(host: &Host, caller: &Caller, args: BotProposeArgs) -> SurfaceResult {
    let _ticket = match crate::bot::runtime::BotWrite::effect(host, caller) {
        Ok(ticket) => ticket,
        Err(refused) => return *refused,
    };
    host.bot_runtime().propose(host, caller, args).await
}

pub async fn list_for_bot(
    host: &Host,
    caller: &Caller,
    key: &str,
) -> Result<Vec<BotProposal>, CommandError> {
    host.bot_runtime()
        .proposals_for_bot(host, caller, key)
        .await
}

pub async fn expire(host: &Host) -> Result<(), String> {
    host.bot_runtime().proposals_expire(host).await
}

pub async fn forget_creation(host: &Host, bot_id: &goat2_contracts::BotId) -> Result<(), String> {
    host.bot_runtime()
        .proposals_forget_creation(host, bot_id)
        .await
}
