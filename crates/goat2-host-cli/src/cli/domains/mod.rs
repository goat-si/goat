//! Modular domain CLI subcommand handlers for `goat2`.

pub mod auth_cmd;
pub mod board_cmd;
pub mod bot_cmd;
pub mod channel_cmd;
pub mod cloud_cmd;
pub mod config_cmd;
mod console;
pub mod decommission_cmd;
pub mod dispatch_cmd;
pub mod doctor_check;
pub mod doctor_storage;
pub mod history_cmd;
pub mod mcp_cmd;
pub mod pr_cmd;
pub mod prompt_audit_cmd;
pub mod provider_cmd;
#[cfg(test)]
mod provider_cmd_tests;
pub mod receipt_cmd;
pub mod repl_cmd;
pub mod schedule_cmd;
pub mod schema_cmd;
pub mod secret_cmd;
mod sign_in;
mod sign_in_page;
pub mod ssh_cmd;
pub mod stats_cmd;
pub mod stats_telemetry;
pub mod storage_build_outputs;
pub mod storage_cmd;
pub mod teleport_cmd;
pub mod thread_cleanup_cmd;
pub mod voters_cmd;
pub mod wait_cmd;
