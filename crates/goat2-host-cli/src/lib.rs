//! GOAT 2 host: the `goat2` CLI (`cli`) and `goat2 connect` (`connect`), moved out of goat2-host (PART_HOT
//! Wave 2, W2-cli, `docs/lanes/PART_HOT_W2.md`). The two name each other, so they share this crate. goat2-host
//! re-exports each at its old path (`goat2_host::cli::...`, `goat2_host::connect::...`), and
//! `goat2_host::server::run_cli` stamps the build info before it calls [cli::run_args].
//!
//! The module layout is goat2-host's, so moved files are git renames and their test names stay
//! `cli::...` and `connect::...`.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod cli;
pub mod connect;
pub(crate) mod qr;

// Path aliases for the moved bodies: `crate::config::...`, `crate::scheduled_tasks::...` and the rest
// name what goat2-host re-exports at those paths.
pub(crate) use goat2_host_api as api;
pub(crate) use goat2_host_engines::providers;
pub(crate) use goat2_host_gateway::mcp_servers;
pub(crate) use goat2_host_kit::{auth, util};
pub(crate) use goat2_host_ports::scheduled_tasks;
pub(crate) use goat2_host_secrets as secrets;
pub(crate) use goat2_host_service::{config, service, update};

pub(crate) mod control {
    pub(crate) use goat2_host_ports::control::{machine, provider, settings};
    pub(crate) use goat2_host_secrets::redact::redact_value;
}

pub(crate) mod pen_service {
    pub(crate) use goat2_host_peer::pen::pen_node;
}

pub(crate) mod server {
    pub(crate) use goat2_host_service::host_process::{
        HostJson, get_health, read_host_json, record_gone, status,
    };
}
