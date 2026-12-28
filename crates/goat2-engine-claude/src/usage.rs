//! Context usage and rate limits of Claude. The parsing lives in goat2-usage; this module gives it the
//! bundled model catalog and Claude's settings files.

use std::path::PathBuf;

use goat2_contracts::ProviderInstanceId;
use serde_json::{Map, Value};

pub(crate) use goat2_usage::claude::usage::stated_reset;
pub use goat2_usage::claude::usage::{
    CacheMissTelemetry, ClaudeScopedLimitNames, SESSION_WINDOW_MINS, UsageSample,
    WEEKLY_WINDOW_MINS, auto_compact_threshold, clamp_percent, claude_rate_limit_event_to_window,
    claude_usage_response_to_outcome, merge_stream_usage, merge_usage_window, message_input_tokens,
    parse_cache_miss_telemetry, record_reported_windows, result_cost, scope_token,
    scoped_window_id, settings_files, snapshot, sort_usage_windows, token_count,
    unavailable_usage_snapshot,
};

/// [goat2_usage::claude::usage::ClaudeUsageProbeOutcome] of a configured provider instance.
pub type ClaudeUsageProbeOutcome =
    goat2_usage::claude::usage::ClaudeUsageProbeOutcome<ProviderInstanceId>;

/// [goat2_usage::claude::usage::catalog_context_window] in the bundled catalog.
pub fn catalog_context_window(api_model_id: &str) -> Option<u64> {
    goat2_usage::claude::usage::catalog_context_window(crate::probe::MANIFEST, api_model_id)
}

/// [goat2_usage::claude::usage::resolve_auto_compact_window] over the settings files on disk.
pub fn resolve_auto_compact_window(
    model: &str,
    launch_settings: &Map<String, Value>,
    files: &[PathBuf],
    env: &dyn Fn(&str) -> Option<String>,
) -> Option<u64> {
    goat2_usage::claude::usage::resolve_auto_compact_window(
        model,
        launch_settings,
        files,
        env,
        &|file| {
            crate::project_mcp::read_regular_file_capped(
                file,
                crate::project_mcp::MAX_APPROVAL_FILE_BYTES,
            )
        },
    )
}

#[cfg(test)]
mod tests;
