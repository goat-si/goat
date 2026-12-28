//! goat2-host-core's `core` module and the MCP effects (`mcp_ops`) that moved up from it.

pub use goat2_host_core::core::*;

pub(crate) mod cross_thread_access;
pub mod mcp_ops;
mod mcp_terminal_activity;
pub(crate) mod scope_ceiling;

// Tests of goat2-host-core's `core` that call McpHost on a whole Host.
#[cfg(test)]
mod bot_api_grant_tests;
#[cfg(test)]
pub(crate) mod bot_work_kind_tests;
#[cfg(test)]
mod child_model_inherit_tests;
#[cfg(test)]
mod context_screen_tests;
#[cfg(test)]
mod continue_round_report_tests;
#[cfg(test)]
mod external_mailbox_tests;
#[cfg(test)]
mod host_tokens_tests;
#[cfg(test)]
mod launch_status_tests;
#[cfg(all(test, unix))]
mod mcp_telemetry_tests;
#[cfg(all(test, unix))]
mod mcp_terminal_tests;
#[cfg(test)]
mod media_only_turn_tests;
#[cfg(test)]
mod pen2_cross_thread_tests;
#[cfg(test)]
mod pen2_cross_thread_wait_tests;
#[cfg(test)]
mod quoted_reply_tests;
#[cfg(test)]
mod remote_mcp_tunnel_tests;
#[cfg(test)]
mod repo_map_tests;
#[cfg(test)]
mod run_origin_tests;
#[cfg(test)]
mod scope_ceiling_tests;
#[cfg(test)]
mod thread_send_target_tests;
#[cfg(test)]
mod thread_send_validation_tests;
#[cfg(test)]
mod thread_start_replay_tests;
#[cfg(test)]
mod tool_output_seal_mcp_tests;

pub mod actor {
    pub use goat2_host_core::core::actor::*;

    #[cfg(test)]
    mod switch_blocker_tests;
}

pub mod commands {
    pub use goat2_host_core::core::commands::*;

    #[cfg(test)]
    mod merge_back_tests;
}
