//! Authenticated agent MCP endpoint, in three crates (PART_HOT Wave 2, host-core split): the router (`Service`,
//! `describe`, Code Mode's `code_run`, the circuit breaker, operations and the router halves of the
//! dispatch files) is goat2-host-mcp; the host halves are the `mcp` of -core and -mcp-dispatch.
//! `crate::mcp::...` and `goat2_host::mcp::...` keep resolving: the modules both crates have are named
//! below, and each split dispatch file is a local module with both halves (PART_HOT_W2 §3 rule 2).

pub use goat2_host_mcp::*;

pub use goat2_host_core::mcp::{
    SCREEN_TARGET_API, cell_recover, code_mode, keys, remote_dispatch, schedule,
};
pub use goat2_host_mcp_dispatch::mcp::host_status;
// The outbound caps (goat2-host-ports) the router tests below check results against.
#[cfg(test)]
use goat2_host_ports::mcp::outbound;

/// `device_dispatch`: the router half (goat2-host-mcp) and the host half (goat2-host-mcp-dispatch).
pub mod device_dispatch {
    pub use goat2_host_mcp::device_dispatch::*;
    pub use goat2_host_mcp_dispatch::mcp::device_dispatch::*;
}

/// `extra_dispatch`: the router half (goat2-host-mcp) and the host half (goat2-host-mcp-dispatch).
pub mod extra_dispatch {
    pub use goat2_host_mcp::extra_dispatch::{dispatch, validate};
    pub use goat2_host_mcp_dispatch::mcp::extra_dispatch::*;

    // The two extra_dispatch tests that call the router on a whole host.
    #[cfg(test)]
    #[path = "host_tests.rs"]
    mod tests;
}

/// `part5_ops`: the router half (goat2-host-mcp) and the host half (goat2-host-mcp-dispatch).
pub mod part5_ops {
    pub use goat2_host_mcp::part5_ops::*;
    pub use goat2_host_mcp_dispatch::mcp::part5_ops::*;
}

// MCP router tests that need a whole `Host`.
#[cfg(test)]
#[path = "mcp/host_tests.rs"]
mod tests;
