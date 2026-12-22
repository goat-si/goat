//! UniFFI megazord facade for Wave 20-R Lane R-20E + R-20F:
//! - **R-20E**: Usage peer-collapse (`usage_collapse_limit_peers`), `omittedMachines` validation
//!   and localized notice formatting, scoped fleet/peer `query_usage` parsers, and disjoint
//!   multi-hub fleet aggregation (`usage_aggregate_fleet_with_collapse`).
//! - **R-20F**: `deferredWork` folded-turn `read_page` range planner & chronological pagination
//!   merge, `command_execution`/`dynamic_tool`/`web_search`/`file_search` parsers, `get_turn_item`
//!   lazy hydration, `TurnDiffStat` (`± N files +A −D` from `filesTotal.count`), and bounded
//!   400-line `file_change` inline diff extraction.
//!
//! Strictly synchronous and panic-contained (`catch_unwind`).

mod omitted_types;
mod usage_types;

use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::usage_omitted as core;

pub use omitted_types::{
    FfiDeferredTurnRange, FfiDeferredWorkNextPageCursor, FfiDeferredWorkReadPagePlan,
    FfiDeferredWorkReadPagePlanInput, FfiFileChangeInlineDiffResult, FfiFileChangeInlineDiffStatus,
    FfiFilePatchExtraction, FfiHydratedTurnItemDetail, FfiHydratedTurnItemStatus,
    FfiMergedTurnLinesResult, FfiParsedTurnItemKind, FfiParsedTurnItemSummary, FfiScreenCellDetail,
    FfiScreenCellImage, FfiScreenCellReceipt, FfiScreenCellStatus, FfiScreenCellTargetKind,
    FfiSearchResultEntry, FfiSearchResultKind, FfiToolOutputImage, FfiToolOutputImageSource,
    FfiToolOutputImageState, FfiToolOutputLink, FfiTurnDiffStat, FfiTurnSeqAnchor,
};
pub use usage_types::{
    FfiFleetHubUsageInput, FfiFleetLedgerStatus, FfiFleetUsageCollapseInput,
    FfiFleetUsageCollapseResult, FfiMachineLedgerRow, FfiMachineLedgerStatus, FfiPairedNodeMapping,
    FfiPeerScopedUsageResult, FfiPeerScopedUsageStatus, FfiScopedFleetUsageParseResult,
    FfiUsageFleetTotals, FfiUsageOmittedError, FfiUsagePeerCollapseResult,
    FfiUsagePeerCollapseScope, FfiUsagePeerLimitCard,
};

fn contain_result<T, F>(f: F) -> Result<T, FfiUsageOmittedError>
where
    F: FnOnce() -> Result<T, FfiUsageOmittedError>,
{
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(res) => res,
        Err(_) => Err(FfiUsageOmittedError::InternalError),
    }
}

// ============================================================================
// R-20E Exports: Usage Peer-Collapse & Omitted-Machines Aggregation
// ============================================================================

/// Collapses empty "No reading"/offline peer cards into visible active peers + one compact
/// summary/detail disclosure record (iOS Build 19 & Android Beta .18 parity).
#[uniffi::export]
pub fn usage_collapse_limit_peers(
    peers: Vec<FfiUsagePeerLimitCard>,
    scope: FfiUsagePeerCollapseScope,
    locale_tag: Option<String>,
) -> FfiUsagePeerCollapseResult {
    catch_unwind(AssertUnwindSafe(|| {
        let core_peers: Vec<core::UsagePeerLimitCard> = peers.into_iter().map(Into::into).collect();
        let core_scope: core::UsagePeerCollapseScope = scope.into();
        core::collapse_usage_limit_peers(&core_peers, &core_scope, locale_tag.as_deref()).into()
    }))
    .unwrap_or(FfiUsagePeerCollapseResult {
        visible_peers: Vec::new(),
        collapsed_empty_peers: Vec::new(),
        collapsed_count: 0,
        collapsed_online_count: 0,
        collapsed_offline_count: 0,
        summary_en: String::new(),
        summary_ko: String::new(),
        summary_localized: String::new(),
        detail_en: String::new(),
        detail_ko: String::new(),
        detail_localized: String::new(),
        single_peer_empty_label: None,
    })
}

/// Strictly validates and extracts `usageLedgerScope.omittedMachines` from a JSON object string.
#[uniffi::export]
pub fn usage_parse_omitted_machines_json(scope_json: String) -> Result<u64, FfiUsageOmittedError> {
    contain_result(|| core::parse_omitted_machines_from_scope_json(&scope_json).map_err(Into::into))
}

/// Formats the localized notice for `omittedMachines` (`"Machines not asked: N"` / `"조회하지 않은 머신: N대"`).
#[uniffi::export]
pub fn usage_format_omitted_machines_notice(count: u64, locale_tag: Option<String>) -> String {
    catch_unwind(AssertUnwindSafe(|| {
        core::format_omitted_machines_notice(count, locale_tag.as_deref())
    }))
    .unwrap_or_default()
}

/// Parses a single hub's scoped `query_usage { fleet: true }` response.
#[uniffi::export]
pub fn usage_parse_scoped_fleet_payload(
    hub_environment_id: String,
    hub_label: String,
    raw_json: String,
    since_day: String,
    until_day: String,
    now_epoch_ms: i64,
) -> Result<FfiScopedFleetUsageParseResult, FfiUsageOmittedError> {
    contain_result(|| {
        core::parse_scoped_fleet_usage_payload(
            &hub_environment_id,
            &hub_label,
            &raw_json,
            &since_day,
            &until_day,
            now_epoch_ms,
        )
        .map(Into::into)
        .map_err(Into::into)
    })
}

/// Parses a single-peer `query_usage { machine }` response (rejecting non-reporting ledgers).
#[uniffi::export]
pub fn usage_parse_peer_scoped_payload(
    peer_node_id: String,
    peer_name: String,
    raw_json: String,
    since_day: String,
    until_day: String,
    now_epoch_ms: i64,
) -> Result<FfiPeerScopedUsageResult, FfiUsageOmittedError> {
    contain_result(|| {
        core::parse_peer_scoped_usage_payload(
            &peer_node_id,
            &peer_name,
            &raw_json,
            &since_day,
            &until_day,
            now_epoch_ms,
        )
        .map(Into::into)
        .map_err(Into::into)
    })
}

/// Parses the `query_usage` reply of a machine this app is connected to directly, which carries no
/// `usageLedgerScope`. Use it only when the request named no `machine`. A relayed reply belongs in
/// `usage_parse_peer_scoped_payload`, which refuses one without a scope.
#[uniffi::export]
pub fn usage_parse_direct_machine_payload(
    node_id: String,
    machine_name: String,
    raw_json: String,
    since_day: String,
    until_day: String,
    now_epoch_ms: i64,
) -> Result<FfiPeerScopedUsageResult, FfiUsageOmittedError> {
    contain_result(|| {
        core::parse_direct_machine_usage_payload(
            &node_id,
            &machine_name,
            &raw_json,
            &since_day,
            &until_day,
            now_epoch_ms,
        )
        .map(Into::into)
        .map_err(Into::into)
    })
}

/// Canonical R-20E aggregator over multi-hub fleet usage payloads + peer limit-card collapse +
/// `omittedMachines` count & summary + disjoint fleet totals.
#[uniffi::export]
pub fn usage_aggregate_fleet_with_collapse(
    input: FfiFleetUsageCollapseInput,
) -> Result<FfiFleetUsageCollapseResult, FfiUsageOmittedError> {
    contain_result(|| {
        let core_input: core::FleetUsageCollapseInput = input.into();
        core::aggregate_fleet_usage_with_collapse(&core_input)
            .map(Into::into)
            .map_err(Into::into)
    })
}

// ============================================================================
// R-20F Exports: Omitted-Output Hydration, Deferred-Work Planner & TurnDiffStat
// ============================================================================

/// Extracts `foldedTurns` / `folded_turns` ranges from a wire `read_page` JSON payload.
#[uniffi::export]
pub fn deferred_parse_folded_turn_ranges_json(
    page_json: String,
) -> Result<Vec<FfiDeferredTurnRange>, FfiUsageOmittedError> {
    contain_result(|| {
        core::parse_folded_turn_ranges_json(&page_json)
            .map(|items| items.into_iter().map(Into::into).collect())
            .map_err(Into::into)
    })
}

/// Resolves the deferred-work sequence range for `run_id` (checking explicit `folded_ranges`
/// first, including `:steer:` base fallback, then chronological `existing_items`).
#[uniffi::export]
pub fn deferred_resolve_turn_range(
    folded_ranges: Vec<FfiDeferredTurnRange>,
    existing_items_chronological: Vec<FfiTurnSeqAnchor>,
    run_id: String,
) -> Option<FfiDeferredTurnRange> {
    catch_unwind(AssertUnwindSafe(|| {
        let ranges: Vec<core::DeferredTurnRange> =
            folded_ranges.into_iter().map(Into::into).collect();
        let anchors: Vec<core::TurnSeqAnchor> = existing_items_chronological
            .into_iter()
            .map(Into::into)
            .collect();
        core::resolve_deferred_turn_range(&ranges, &anchors, &run_id).map(Into::into)
    }))
    .ok()
    .flatten()
}

/// Plans a `deferredWork` folded-turn `read_page` RPC request (`before = toSeq + 1`,
/// `limit = toSeq - fromSeq + 1`, remote machine routing).
#[uniffi::export]
pub fn deferred_plan_read_page(
    input: FfiDeferredWorkReadPagePlanInput,
) -> Result<FfiDeferredWorkReadPagePlan, FfiUsageOmittedError> {
    contain_result(|| {
        let core_input: core::DeferredWorkReadPagePlanInput = input.into();
        core::plan_deferred_work_read_page(&core_input)
            .map(Into::into)
            .map_err(Into::into)
    })
}

/// Computes the next backward page cursor for multi-page `deferredWork` hydration.
#[uniffi::export]
pub fn deferred_plan_next_read_page(
    range: FfiDeferredTurnRange,
    previous_before: u64,
    page_oldest_seq: Option<u64>,
    page_has_more: bool,
    pages_fetched: u32,
    max_pages: Option<u32>,
    max_limit: Option<u32>,
) -> Option<FfiDeferredWorkNextPageCursor> {
    catch_unwind(AssertUnwindSafe(|| {
        let core_range: core::DeferredTurnRange = range.into();
        core::plan_next_deferred_work_page(
            &core_range,
            previous_before,
            page_oldest_seq,
            page_has_more,
            pages_fetched,
            max_pages,
            max_limit,
        )
        .map(Into::into)
    }))
    .ok()
    .flatten()
}

/// Chronologically merges one or more paginated `read_page` responses or line arrays.
#[uniffi::export]
pub fn deferred_merge_paginated_turn_lines_json(
    pages_json: Vec<String>,
    max_lines: Option<u32>,
    filter_run_id: Option<String>,
    min_seq: Option<u64>,
    max_seq: Option<u64>,
) -> Result<FfiMergedTurnLinesResult, FfiUsageOmittedError> {
    contain_result(|| {
        core::merge_paginated_turn_lines_json(
            &pages_json,
            max_lines,
            filter_run_id.as_deref(),
            min_seq,
            max_seq,
        )
        .map(Into::into)
        .map_err(Into::into)
    })
}

/// Returns `true` when `raw_json` is a host summarized input (`{"truncated":true,"summary":"..."}`).
#[uniffi::export]
pub fn omitted_is_summarized_input_json(raw_json: String) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        core::is_summarized_input_json(&raw_json)
    }))
    .unwrap_or(false)
}

/// Parses a completed turn item (`command_execution`, `dynamic_tool`, `web_search`, `file_search`,
/// `file_change`, `checkpoint`, `screen_cell`) into a canonical summary.
#[uniffi::export]
pub fn omitted_parse_turn_item_summary_json(
    item_json: String,
) -> Result<FfiParsedTurnItemSummary, FfiUsageOmittedError> {
    contain_result(|| {
        core::parse_turn_item_summary_json(&item_json)
            .map(Into::into)
            .map_err(Into::into)
    })
}

/// Parses a `get_turn_item` RPC reply into a hydrated detail record. Pass `"screen_cell"` as
/// `expected_item_type` for a row already shown as a screen cell.
#[uniffi::export]
pub fn omitted_parse_get_turn_item_response_json(
    raw_json: String,
    expected_item_type: Option<String>,
) -> Result<FfiHydratedTurnItemDetail, FfiUsageOmittedError> {
    contain_result(|| {
        core::parse_get_turn_item_response_json(&raw_json, expected_item_type.as_deref())
            .map(Into::into)
            .map_err(Into::into)
    })
}

/// Parses a single `checkpoint` turn item JSON into a [`FfiTurnDiffStat`] (`± N files +A −D`).
#[uniffi::export]
pub fn turn_diff_parse_stat_json(
    checkpoint_item_json: String,
    run_id_override: Option<String>,
) -> Result<Option<FfiTurnDiffStat>, FfiUsageOmittedError> {
    contain_result(|| {
        core::parse_turn_diff_stat_json(&checkpoint_item_json, run_id_override.as_deref())
            .map(|opt| opt.map(Into::into))
            .map_err(Into::into)
    })
}

/// Collects all `checkpoint` [`FfiTurnDiffStat`] entries from a wire `read_page` JSON payload.
#[uniffi::export]
pub fn turn_diff_collect_stats_from_page_json(
    page_json: String,
) -> Result<Vec<FfiTurnDiffStat>, FfiUsageOmittedError> {
    contain_result(|| {
        core::collect_turn_diff_stats_from_page_json(&page_json)
            .map(|items| items.into_iter().map(Into::into).collect())
            .map_err(Into::into)
    })
}

/// Counts diff lines inside `@@` hunks (or total lines when no `@@` hunk exists).
#[uniffi::export]
pub fn file_change_inline_diff_line_count(patch: String) -> u32 {
    catch_unwind(AssertUnwindSafe(|| core::inline_diff_line_count(&patch))).unwrap_or(0)
}

/// Extracts the git diff section(s) of `target_paths` from a multi-file git patch.
///
/// Check `matched` before showing `patch` from a turn or checkpoint diff. It is `false` when no
/// requested path matched or none was requested, and `patch` is then the whole input.
#[uniffi::export]
pub fn file_change_extract_file_patch(
    patch: String,
    target_paths: Vec<String>,
    workspace_root: Option<String>,
) -> FfiFilePatchExtraction {
    catch_unwind(AssertUnwindSafe(|| {
        core::extract_file_patch(&patch, &target_paths, workspace_root.as_deref()).into()
    }))
    .unwrap_or(FfiFilePatchExtraction {
        matched: false,
        patch: String::new(),
    })
}

/// Parses a `file_change` wire item or `get_turn_item` reply and extracts a bounded (400-line
/// default) inline diff.
#[uniffi::export]
pub fn file_change_parse_inline_diff_json(
    raw_json: String,
    target_paths: Vec<String>,
    fallback_display_path: Option<String>,
    workspace_root: Option<String>,
    max_lines: Option<u32>,
    is_fetched_turn_item: bool,
) -> Result<FfiFileChangeInlineDiffResult, FfiUsageOmittedError> {
    contain_result(|| {
        core::parse_file_change_inline_diff_json(
            &raw_json,
            &target_paths,
            fallback_display_path.as_deref(),
            workspace_root.as_deref(),
            max_lines,
            is_fetched_turn_item,
        )
        .map(Into::into)
        .map_err(Into::into)
    })
}
