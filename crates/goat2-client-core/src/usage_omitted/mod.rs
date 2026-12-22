//! Wave 20-R Rust core modules for:
//! - **R-20E**: Usage peer-collapse (`visibleLimitPeers` vs collapsed empty/offline peer summary),
//!   strict `usageLedgerScope.omittedMachines` validation/formatting, disjoint multi-hub fleet
//!   aggregation, and peer-scoped `query_usage { machine }` parsing (iOS Build 19 & Android Beta
//!   .18 parity).
//! - **R-20F**: Omitted-output lazy hydration (`get_turn_item`), `deferredWork` folded-turn
//!   `read_page` range planning & chronological multi-page merge, `command_execution` /
//!   `dynamic_tool` (`outputOmitted` + summarized input) / `web_search` / `file_search` parsers,
//!   `TurnDiffStat` (`± N files +A −D` from `filesTotal.count`), and bounded 400-line
//!   `file_change` inline diff extraction.

pub mod deferred_page;
pub mod inline_diff;
pub mod omitted_hydration;
mod omitted_parsers;
pub mod screen_cell;
pub mod tool_images;
pub mod usage_collapse;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_r3;
#[cfg(test)]
mod tests_tool_images;

use thiserror::Error;

/// Maximum JSON payload size accepted by R-20E / R-20F parsers (4 MiB).
pub const MAX_USAGE_OMITTED_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;

/// Maximum safe IEEE-754 / JS wire integer (`2^53 - 1`, `9_007_199_254_740_991`).
pub const MAX_SAFE_WIRE_INTEGER: u64 = 9_007_199_254_740_991;

/// Default inline diff line cap (`packages/goat2-client/src/work-log/fileChangeDiff.ts:13`).
pub const INLINE_DIFF_MAX_LINES: u32 = 400;

/// Maximum `read_page` limit per deferred-work fetch request.
pub const DEFERRED_WORK_PAGE_LIMIT: u32 = 500;

/// Maximum sequential pages fetched while hydrating one deferred-work fold.
pub const DEFERRED_WORK_MAX_PAGES: u32 = 4;

/// Default maximum cached lines kept when merging paginated turn history.
pub const DEFAULT_MERGED_LINES_CAP: u32 = 800;

/// Canonical error surface for R-20E and R-20F pure helpers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UsageOmittedError {
    #[error("payload exceeded maximum allowed byte size ({max_bytes} bytes)")]
    PayloadTooLarge { max_bytes: u64 },
    #[error("invalid JSON payload: {reason}")]
    InvalidJson { reason: String },
    #[error("invalid input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
}

impl UsageOmittedError {
    pub(crate) fn check_payload_len(raw: &str) -> Result<(), Self> {
        if raw.len() > MAX_USAGE_OMITTED_PAYLOAD_BYTES {
            return Err(Self::PayloadTooLarge {
                max_bytes: MAX_USAGE_OMITTED_PAYLOAD_BYTES as u64,
            });
        }
        Ok(())
    }

    pub(crate) fn invalid_json(reason: impl Into<String>) -> Self {
        Self::InvalidJson {
            reason: reason.into(),
        }
    }

    pub(crate) fn invalid_input(field: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::InvalidInput {
            field: field.into(),
            reason: reason.into(),
        }
    }
}

pub use deferred_page::{
    DeferredTurnRange, DeferredWorkNextPageCursor, DeferredWorkReadPagePlan,
    DeferredWorkReadPagePlanInput, MergedTurnLinesResult, TurnDiffStat, TurnSeqAnchor,
    collect_turn_diff_stats_from_page_json, merge_paginated_turn_lines_json,
    parse_folded_turn_ranges_json, parse_turn_diff_stat_json, plan_deferred_work_read_page,
    plan_next_deferred_work_page, resolve_deferred_turn_range,
};
pub use inline_diff::{
    FileChangeInlineDiffResult, FileChangeInlineDiffStatus, FilePatchExtraction,
    extract_file_patch, inline_diff_line_count, parse_file_change_inline_diff_json,
};
pub use omitted_hydration::{
    HydratedTurnItemDetail, HydratedTurnItemStatus, ParsedTurnItemKind, ParsedTurnItemSummary,
    SearchResultEntry, SearchResultKind, ToolOutputLink, is_summarized_input_json,
    parse_get_turn_item_response_json, parse_turn_item_summary_json,
};
pub use screen_cell::{
    ScreenCellDetail, ScreenCellImage, ScreenCellReceipt, ScreenCellStatus, ScreenCellTargetKind,
};
pub use tool_images::{ToolOutputImage, ToolOutputImageSource, ToolOutputImageState};
pub use usage_collapse::{
    FleetHubUsageInput, FleetLedgerStatus, FleetUsageCollapseInput, FleetUsageCollapseResult,
    MachineLedgerRow, MachineLedgerStatus, PeerScopedUsageResult, PeerScopedUsageStatus,
    ScopedFleetUsageParseResult, UsagePeerCollapseResult, UsagePeerCollapseScope,
    UsagePeerLimitCard, aggregate_fleet_usage_with_collapse, collapse_usage_limit_peers,
    format_omitted_machines_notice, parse_direct_machine_usage_payload,
    parse_omitted_machines_from_scope_json, parse_peer_scoped_usage_payload,
    parse_scoped_fleet_usage_payload,
};
