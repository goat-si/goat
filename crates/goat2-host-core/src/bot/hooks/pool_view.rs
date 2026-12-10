//! Host-core's side of `crate::bot::pool_view` (goat2-host-bot): the Pool's main bot and brain as
//! clients see them, and `pool_primary_set`.

use goat2_contracts::{PoolBrainStatus, PoolMainBot, PoolPrimaryResult};

use crate::core::Host;

/// Why `pool_primary_set` did not change the primary computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrimarySetError {
    /// Nothing to set here (the switch is off, or this machine is in no Pool).
    Unavailable(String),
    /// The record could not take it now (no running record, no leader, an older leader); try again.
    Retry(String),
    /// The record refused the machine itself (a worker, an empty or too long id).
    Refused(String),
}

pub(crate) fn for_clients(host: &Host) -> Option<PoolMainBot> {
    host.bot_runtime().pool_main_for_clients(host)
}

pub(crate) fn brain_for_clients(host: &Host) -> Option<PoolBrainStatus> {
    host.bot_runtime().pool_brain_for_clients(host)
}

pub(crate) async fn set_primary(
    host: &Host,
    machine: Option<String>,
) -> Result<PoolPrimaryResult, PrimarySetError> {
    host.bot_runtime().set_pool_primary(host, machine).await
}
