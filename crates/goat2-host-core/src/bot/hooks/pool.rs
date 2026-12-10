//! Host-core's side of `crate::bot::pool` (goat2-host-bot): what the registry asks the Pool at host
//! start.

use crate::core::Host;

pub(crate) fn remember_role_from_env(host: &Host) {
    host.bot_runtime().remember_role_from_env(host)
}

pub(crate) fn blocks_local_main(host: &Host) -> Option<&'static str> {
    host.bot_runtime().blocks_local_main(host)
}
