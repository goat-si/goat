//! R-20F turn-item omitted-output / summarized-input / search-result parsers & `get_turn_item`
//! lazy hydration (iOS Build 19 & Android Beta .18 parity).

use serde_json::{Map, Value};

use super::inline_diff::{extract_file_change_failure_detail, extract_inline_file_patch_from_obj};
use super::omitted_parsers::{
    bool_any, collect_output_images, collect_output_links, collect_screen_cell_images,
    compact_output_meta_summary, extract_screen_cell_error, extract_screen_cell_receipts,
    format_tool_input_value, format_tool_output_value, i32_opt_any, is_summarized_value,
    non_empty_str_any, parse_file_search_results, parse_web_search_results, string_list_opt,
    unwrap_turn_item_objects,
};
use super::screen_cell::{
    ScreenCellDetail, parse_dynamic_tool_screen_cell, parse_screen_cell_item,
};
use super::{MAX_USAGE_OMITTED_PAYLOAD_BYTES, UsageOmittedError};

pub use super::deferred_page::{
    DeferredTurnRange, DeferredWorkNextPageCursor, DeferredWorkReadPagePlan,
    DeferredWorkReadPagePlanInput, MergedTurnLinesResult, TurnDiffStat, TurnSeqAnchor,
    collect_turn_diff_stats_from_page_json, merge_paginated_turn_lines_json,
    parse_folded_turn_ranges_json, parse_turn_diff_stat_json, plan_deferred_work_read_page,
    plan_next_deferred_work_page, resolve_deferred_turn_range,
};
pub use super::inline_diff::{
    FileChangeInlineDiffResult, FileChangeInlineDiffStatus, FilePatchExtraction,
    extract_file_patch, inline_diff_line_count, parse_file_change_inline_diff_json,
};

/// Kind of parsed turn item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParsedTurnItemKind {
    CommandExecution,
    DynamicTool,
    WebSearch,
    FileSearch,
    FileChange,
    Checkpoint,
    ScreenCell,
    Unknown,
}

/// Kind of search result entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchResultKind {
    Web,
    File,
}

/// Normalized `web_search` or `file_search` result row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResultEntry {
    pub kind: SearchResultKind,
    pub title: Option<String>,
    pub url: Option<String>,
    pub snippet: Option<String>,
    pub file_name: Option<String>,
    pub line: Option<i32>,
    pub column: Option<i32>,
    pub preview: Option<String>,
}

/// Normalized resource link extracted from tool or web search outputs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutputLink {
    pub uri: String,
    pub name: String,
}

/// Normalized image extracted from tool outputs (attachment-backed or safe raster base64; SVG blocked).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutputImage {
    pub index: u32,
    pub attachment_id: Option<String>,
    pub mime_type: String,
    pub base64_data: Option<String>,
}

/// Canonical summary of a turn item from a log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedTurnItemSummary {
    pub kind: ParsedTurnItemKind,
    pub item_id: Option<String>,
    /// Lowercase item status as the host sent it, for example `running`.
    pub status: Option<String>,
    pub tool_name: Option<String>,
    /// The host's one-line outcome of a dynamic tool.
    pub tool_summary: Option<String>,
    pub call_text: Option<String>,
    /// Text to show: the output without the links in `output_links`, else a summary of it.
    pub output_text: Option<String>,
    /// The item's own output with link addresses kept, never a summary. `None` when omitted.
    pub full_output_text: Option<String>,
    /// Short label from `outputMeta` for an omitted output.
    pub output_meta_summary: Option<String>,
    pub exit_code: Option<i32>,
    pub indicates_failure: bool,
    pub output_omitted: bool,
    pub input_summarized: bool,
    pub needs_lazy_fetch: bool,
    pub can_expand: bool,
    pub search_query: Option<String>,
    pub search_patterns: Vec<String>,
    pub search_glob: Option<String>,
    pub search_target: Option<String>,
    pub search_results: Vec<SearchResultEntry>,
    pub output_links: Vec<ToolOutputLink>,
    pub output_images: Vec<ToolOutputImage>,
    /// Set for `screen_cell` items and `screen_run` tools.
    pub screen_cell: Option<ScreenCellDetail>,
}

/// Resolution status of a lazy `get_turn_item` hydration response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HydratedTurnItemStatus {
    Loaded,
    Empty,
}

/// Hydrated detail extracted from a `get_turn_item` response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HydratedTurnItemDetail {
    pub status: HydratedTurnItemStatus,
    pub item_type: Option<String>,
    pub call_text: Option<String>,
    pub output_text: Option<String>,
    pub exit_code: Option<i32>,
    pub output_still_omitted: bool,
    pub empty_note: Option<String>,
    pub links: Vec<ToolOutputLink>,
    pub images: Vec<ToolOutputImage>,
    /// Set for `screen_cell` items and `screen_run` tools, also when `status` is `Empty`.
    pub screen_cell: Option<ScreenCellDetail>,
}

/// Returns `true` when `raw_json` represents `{"truncated": true, "summary": "..."}`.
pub fn is_summarized_input_json(raw_json: &str) -> bool {
    raw_json.len() <= MAX_USAGE_OMITTED_PAYLOAD_BYTES
        && serde_json::from_str::<Value>(raw_json)
            .ok()
            .is_some_and(|val| is_summarized_value(&val))
}

/// Parses a completed turn item JSON object (`command_execution`, `dynamic_tool`/`tool_call`,
/// `web_search`, `file_search`, `file_change`, `checkpoint`, `screen_cell`).
pub fn parse_turn_item_summary_json(
    item_json: &str,
) -> Result<ParsedTurnItemSummary, UsageOmittedError> {
    UsageOmittedError::check_payload_len(item_json)?;
    let root: Value = serde_json::from_str(item_json)
        .map_err(|err| UsageOmittedError::invalid_json(err.to_string()))?;
    let obj = root
        .as_object()
        .ok_or_else(|| UsageOmittedError::invalid_json("turn item must be a JSON object"))?;
    let item_id = non_empty_str_any(obj, &["id"]).map(ToOwned::to_owned);
    let raw_type = non_empty_str_any(obj, &["type"])
        .unwrap_or("")
        .to_ascii_lowercase();

    let mut summary = match raw_type.as_str() {
        "command_execution" => parse_command_execution_summary(obj, item_id),
        "dynamic_tool" | "tool_call" => parse_dynamic_tool_summary(obj, item_id),
        "web_search" => parse_web_search_summary(obj, item_id),
        "file_search" => parse_file_search_summary(obj, item_id),
        "file_change" => parse_file_change_summary(obj, item_id),
        "checkpoint" => ParsedTurnItemSummary {
            item_id,
            tool_name: Some("checkpoint".to_owned()),
            call_text: non_empty_str_any(obj, &["checkpointId", "checkpoint_id"])
                .map(ToOwned::to_owned),
            ..empty_turn_summary(ParsedTurnItemKind::Checkpoint)
        },
        "screen_cell" => parse_screen_cell_summary(obj, item_id),
        _ => ParsedTurnItemSummary {
            item_id,
            tool_name: (!raw_type.is_empty()).then_some(raw_type),
            output_omitted: bool_any(obj, &["outputOmitted", "output_omitted"]),
            ..empty_turn_summary(ParsedTurnItemKind::Unknown)
        },
    };
    summary.status = non_empty_str_any(obj, &["status"]).map(str::to_ascii_lowercase);
    Ok(summary)
}

fn empty_turn_summary(kind: ParsedTurnItemKind) -> ParsedTurnItemSummary {
    ParsedTurnItemSummary {
        kind,
        item_id: None,
        status: None,
        tool_name: None,
        tool_summary: None,
        call_text: None,
        output_text: None,
        full_output_text: None,
        output_meta_summary: None,
        exit_code: None,
        indicates_failure: false,
        output_omitted: false,
        input_summarized: false,
        needs_lazy_fetch: false,
        can_expand: false,
        search_query: None,
        search_patterns: Vec::new(),
        search_glob: None,
        search_target: None,
        search_results: Vec::new(),
        output_links: Vec::new(),
        output_images: Vec::new(),
        screen_cell: None,
    }
}

fn parse_command_execution_summary(
    obj: &Map<String, Value>,
    item_id: Option<String>,
) -> ParsedTurnItemSummary {
    let call_text = non_empty_str_any(obj, &["input", "command"]).map(ToOwned::to_owned);
    let raw_out = obj.get("output").and_then(Value::as_str).unwrap_or("");
    let output_omitted = bool_any(obj, &["outputOmitted", "output_omitted"]);
    let exit_code = i32_opt_any(obj, &["exitCode", "exit_code"]);
    let status_failed = matches!(
        non_empty_str_any(obj, &["status"])
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "failed" | "error"
    );
    let indicates_failure = exit_code.is_some_and(|c| c != 0)
        || status_failed
        || bool_any(obj, &["outputIndicatesFailure", "output_indicates_failure"]);
    let out_blank = raw_out.trim().is_empty();
    ParsedTurnItemSummary {
        item_id,
        tool_name: Some("shell".to_owned()),
        call_text: call_text.clone(),
        output_text: (!raw_out.is_empty()).then(|| raw_out.to_owned()),
        full_output_text: (!raw_out.is_empty()).then(|| raw_out.to_owned()),
        exit_code,
        indicates_failure,
        output_omitted,
        needs_lazy_fetch: output_omitted && out_blank,
        can_expand: output_omitted || call_text.is_some() || !out_blank,
        ..empty_turn_summary(ParsedTurnItemKind::CommandExecution)
    }
}

fn parse_dynamic_tool_summary(
    obj: &Map<String, Value>,
    item_id: Option<String>,
) -> ParsedTurnItemSummary {
    let tool_name = non_empty_str_any(obj, &["toolName", "tool_name", "name"])
        .unwrap_or("tool")
        .to_owned();
    let raw_input = obj.get("input").or_else(|| obj.get("arguments"));
    let input_summarized = raw_input.is_some_and(is_summarized_value);
    let call_text = raw_input.and_then(|v| format_tool_input_value(v, false));
    let output_omitted = bool_any(obj, &["outputOmitted", "output_omitted"]);
    let output_meta = obj
        .get("outputMeta")
        .or_else(|| obj.get("output_meta"))
        .and_then(Value::as_object);
    let tool_summary =
        non_empty_str_any(obj, &["toolSummary", "tool_summary"]).map(ToOwned::to_owned);
    let raw_output = obj
        .get("output")
        .or_else(|| obj.get("result"))
        .filter(|v| !v.is_null());

    let (output_links, output_images, raw_out_text, full_output_text) = if output_omitted {
        (Vec::new(), Vec::new(), None, None)
    } else if let Some(val) = raw_output {
        let links = collect_output_links(val, 0);
        let images = collect_output_images(val, 0);
        let text = format_tool_output_value(val, !images.is_empty(), !links.is_empty());
        let full_text = if links.is_empty() {
            text.clone()
        } else {
            format_tool_output_value(val, !images.is_empty(), false)
        };
        (links, images, text, full_text)
    } else {
        (Vec::new(), Vec::new(), None, None)
    };
    let output_meta_summary = compact_output_meta_summary(output_meta);
    let output_text = raw_out_text
        .clone()
        .or_else(|| tool_summary.clone())
        .or_else(|| output_meta_summary.clone());
    let exit_code = i32_opt_any(obj, &["exitCode", "exit_code"]);
    let meta_err = output_meta
        .and_then(|m| m.get("isError").or_else(|| m.get("is_error")))
        .and_then(Value::as_bool)
        == Some(true);
    let indicates_failure = matches!(
        non_empty_str_any(obj, &["status"])
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "failed" | "error"
    ) || bool_any(obj, &["isError", "is_error", "indicatesFailure"])
        || meta_err
        || exit_code.is_some_and(|c| c != 0);
    let needs_lazy_fetch = (output_omitted && raw_out_text.is_none()) || input_summarized;
    let can_expand = needs_lazy_fetch
        || call_text.is_some()
        || output_text.is_some()
        || !output_links.is_empty()
        || !output_images.is_empty();

    ParsedTurnItemSummary {
        item_id,
        tool_name: Some(tool_name),
        tool_summary,
        call_text,
        output_text,
        full_output_text,
        output_meta_summary,
        exit_code,
        indicates_failure,
        output_omitted,
        input_summarized,
        needs_lazy_fetch,
        can_expand,
        output_links,
        output_images,
        screen_cell: parse_dynamic_tool_screen_cell(obj, obj, false),
        ..empty_turn_summary(ParsedTurnItemKind::DynamicTool)
    }
}

fn parse_web_search_summary(
    obj: &Map<String, Value>,
    item_id: Option<String>,
) -> ParsedTurnItemSummary {
    let patterns = string_list_opt(obj.get("patterns"));
    let query = non_empty_str_any(obj, &["query", "pattern"])
        .map(ToOwned::to_owned)
        .or_else(|| (!patterns.is_empty()).then(|| patterns.join(", ")));
    let (results, formatted, links) = parse_web_search_results(obj.get("results"));
    ParsedTurnItemSummary {
        item_id,
        tool_name: Some("web_search".to_owned()),
        call_text: query.clone(),
        output_text: formatted.clone(),
        full_output_text: formatted,
        indicates_failure: matches!(
            non_empty_str_any(obj, &["status"])
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "failed" | "error"
        ),
        can_expand: !results.is_empty() || query.is_some(),
        search_query: query,
        search_patterns: patterns,
        search_results: results,
        output_links: links,
        ..empty_turn_summary(ParsedTurnItemKind::WebSearch)
    }
}

fn parse_file_search_summary(
    obj: &Map<String, Value>,
    item_id: Option<String>,
) -> ParsedTurnItemSummary {
    let patterns = string_list_opt(obj.get("patterns"));
    let query = non_empty_str_any(obj, &["query", "pattern"])
        .map(ToOwned::to_owned)
        .or_else(|| (!patterns.is_empty()).then(|| patterns.join(", ")));
    let (results, formatted) = parse_file_search_results(obj.get("results"));
    ParsedTurnItemSummary {
        item_id,
        tool_name: Some("file_search".to_owned()),
        call_text: query.clone(),
        output_text: formatted.clone(),
        full_output_text: formatted,
        indicates_failure: matches!(
            non_empty_str_any(obj, &["status"])
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str(),
            "failed" | "error"
        ),
        can_expand: !results.is_empty() || query.is_some(),
        search_query: query,
        search_patterns: patterns,
        search_glob: non_empty_str_any(obj, &["glob"]).map(ToOwned::to_owned),
        search_target: non_empty_str_any(obj, &["target", "path"]).map(ToOwned::to_owned),
        search_results: results,
        ..empty_turn_summary(ParsedTurnItemKind::FileSearch)
    }
}

fn parse_file_change_summary(
    obj: &Map<String, Value>,
    item_id: Option<String>,
) -> ParsedTurnItemSummary {
    let patch_omitted = bool_any(obj, &["patchOmitted", "patch_omitted"]);
    let failed = matches!(
        non_empty_str_any(obj, &["status"])
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "failed" | "error"
    ) || bool_any(obj, &["isError", "is_error"]);
    let has_inline = extract_inline_file_patch_from_obj(obj, patch_omitted, &[], None).is_some();
    let needs_lazy_fetch = !failed && patch_omitted && !has_inline;
    ParsedTurnItemSummary {
        item_id,
        tool_name: Some("file_change".to_owned()),
        call_text: non_empty_str_any(obj, &["fileName", "file_name"]).map(ToOwned::to_owned),
        output_text: failed
            .then(|| extract_file_change_failure_detail(obj))
            .flatten(),
        indicates_failure: failed,
        output_omitted: !failed && patch_omitted,
        needs_lazy_fetch,
        can_expand: needs_lazy_fetch || has_inline || failed,
        ..empty_turn_summary(ParsedTurnItemKind::FileChange)
    }
}

fn parse_screen_cell_summary(
    obj: &Map<String, Value>,
    item_id: Option<String>,
) -> ParsedTurnItemSummary {
    let output_omitted = bool_any(obj, &["outputOmitted", "output_omitted"]);
    let images = collect_screen_cell_images(obj.get("images"));
    let has_receipts = obj
        .get("receipts")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let cell_status = non_empty_str_any(obj, &["cellStatus", "cell_status"])
        .unwrap_or("")
        .to_ascii_lowercase();
    let failed = matches!(
        cell_status.as_str(),
        "failed"
            | "error"
            | "deadline"
            | "timeout"
            | "resource_exhausted"
            | "blocked"
            | "denied"
            | "refused"
    );
    let needs_lazy_fetch = output_omitted && images.is_empty() && !has_receipts;
    ParsedTurnItemSummary {
        item_id,
        tool_name: Some("screen_cell".to_owned()),
        call_text: non_empty_str_any(obj, &["action"]).map(ToOwned::to_owned),
        output_text: extract_screen_cell_error(obj),
        indicates_failure: failed,
        output_omitted,
        needs_lazy_fetch,
        can_expand: needs_lazy_fetch || !images.is_empty() || has_receipts || failed,
        output_images: images,
        screen_cell: Some(parse_screen_cell_item(obj, obj)),
        ..empty_turn_summary(ParsedTurnItemKind::ScreenCell)
    }
}

/// Parses a `get_turn_item` RPC reply into a hydrated detail record.
///
/// Pass `"screen_cell"` as `expected_item_type` for a row already shown as a screen cell, so a
/// dynamic tool reply is read as one even when its name does not say so.
pub fn parse_get_turn_item_response_json(
    raw_json: &str,
    expected_item_type: Option<&str>,
) -> Result<HydratedTurnItemDetail, UsageOmittedError> {
    UsageOmittedError::check_payload_len(raw_json)?;
    let trimmed = raw_json.trim();
    if trimmed.is_empty() {
        return Ok(empty_hydrated(
            None,
            false,
            "Output is no longer available.",
        ));
    }

    let parsed = match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::Object(obj)) => obj,
        Ok(Value::String(text)) => {
            let clean = text.trim();
            return if clean.is_empty() {
                Ok(empty_hydrated(
                    None,
                    false,
                    "Output is no longer available.",
                ))
            } else {
                Ok(HydratedTurnItemDetail {
                    status: HydratedTurnItemStatus::Loaded,
                    item_type: expected_item_type.map(ToOwned::to_owned),
                    call_text: None,
                    output_text: Some(clean.to_owned()),
                    exit_code: None,
                    output_still_omitted: false,
                    empty_note: None,
                    links: Vec::new(),
                    images: Vec::new(),
                    screen_cell: None,
                })
            };
        }
        Ok(_) => {
            return Ok(empty_hydrated(
                None,
                false,
                "Output is no longer available.",
            ));
        }
        Err(_) => {
            return Ok(HydratedTurnItemDetail {
                status: HydratedTurnItemStatus::Loaded,
                item_type: expected_item_type.map(ToOwned::to_owned),
                call_text: None,
                output_text: Some(raw_json.to_owned()),
                exit_code: None,
                output_still_omitted: false,
                empty_note: None,
                links: Vec::new(),
                images: Vec::new(),
                screen_cell: None,
            });
        }
    };

    let (item_obj, body_obj) = unwrap_turn_item_objects(&parsed);
    let raw_type = non_empty_str_any(body_obj, &["type"])
        .or_else(|| non_empty_str_any(item_obj, &["type"]))
        .or(expected_item_type.map(str::trim).filter(|s| !s.is_empty()))
        .map(str::to_ascii_lowercase);
    let output_still_omitted = bool_any(body_obj, &["outputOmitted", "output_omitted"])
        || bool_any(item_obj, &["outputOmitted", "output_omitted"]);

    let is_command = raw_type.as_deref() == Some("command_execution");
    let raw_input = body_obj
        .get("input")
        .or_else(|| item_obj.get("input"))
        .or_else(|| body_obj.get("arguments"))
        .or_else(|| item_obj.get("arguments"))
        .or_else(|| body_obj.get("command"));
    let call_text = raw_input.and_then(|v| format_tool_input_value(v, is_command));
    let raw_output = body_obj
        .get("output")
        .or_else(|| item_obj.get("output"))
        .or_else(|| body_obj.get("result"))
        .or_else(|| item_obj.get("result"))
        .or_else(|| body_obj.get("text"))
        .filter(|v| !v.is_null());
    let exit_code = i32_opt_any(body_obj, &["exitCode", "exit_code"])
        .or_else(|| i32_opt_any(item_obj, &["exitCode", "exit_code"]));

    if raw_type.as_deref() == Some("screen_cell") {
        let images =
            collect_screen_cell_images(body_obj.get("images").or_else(|| item_obj.get("images")));
        let receipts = extract_screen_cell_receipts(
            body_obj
                .get("receipts")
                .or_else(|| item_obj.get("receipts")),
        );
        let mut lines = Vec::new();
        if let Some(e) =
            extract_screen_cell_error(body_obj).or_else(|| extract_screen_cell_error(item_obj))
        {
            lines.push(format!("Error: {e}"));
        }
        lines.extend(receipts);
        let output_text = (!lines.is_empty()).then(|| lines.join("\n"));
        let screen_cell = Some(parse_screen_cell_item(body_obj, item_obj));
        return Ok(if output_text.is_none() && images.is_empty() {
            HydratedTurnItemDetail {
                screen_cell,
                ..empty_hydrated(raw_type, output_still_omitted, "No output.")
            }
        } else {
            HydratedTurnItemDetail {
                status: HydratedTurnItemStatus::Loaded,
                item_type: raw_type,
                call_text,
                output_text,
                exit_code,
                output_still_omitted,
                empty_note: None,
                links: Vec::new(),
                images,
                screen_cell,
            }
        });
    }

    let links = raw_output
        .map(|v| collect_output_links(v, 0))
        .unwrap_or_default();
    let mut images = raw_output
        .map(|v| collect_output_images(v, 0))
        .unwrap_or_default();
    let output_text =
        raw_output.and_then(|v| format_tool_output_value(v, !images.is_empty(), !links.is_empty()));
    let known_screen_cell =
        expected_item_type.is_some_and(|t| t.trim().eq_ignore_ascii_case("screen_cell"));
    let screen_cell = matches!(raw_type.as_deref(), Some("dynamic_tool" | "tool_call"))
        .then(|| parse_dynamic_tool_screen_cell(body_obj, item_obj, known_screen_cell))
        .flatten();
    for shot in screen_cell.iter().flat_map(|cell| &cell.images) {
        let known = images
            .iter()
            .any(|img| img.attachment_id.as_ref() == Some(&shot.attachment_id));
        if !known {
            images.push(ToolOutputImage {
                index: u32::try_from(images.len()).unwrap_or(u32::MAX),
                attachment_id: Some(shot.attachment_id.clone()),
                mime_type: shot.mime_type.clone(),
                base64_data: None,
            });
        }
    }

    if call_text.is_none()
        && output_text.is_none()
        && exit_code.is_none()
        && links.is_empty()
        && images.is_empty()
    {
        let note = if is_command || raw_type.as_deref() == Some("dynamic_tool") {
            "No output."
        } else {
            "Output is no longer available."
        };
        return Ok(HydratedTurnItemDetail {
            screen_cell,
            ..empty_hydrated(raw_type, output_still_omitted, note)
        });
    }

    Ok(HydratedTurnItemDetail {
        status: HydratedTurnItemStatus::Loaded,
        item_type: raw_type,
        call_text,
        output_text,
        exit_code,
        output_still_omitted,
        empty_note: None,
        links,
        images,
        screen_cell,
    })
}

fn empty_hydrated(
    item_type: Option<String>,
    output_still_omitted: bool,
    note: &str,
) -> HydratedTurnItemDetail {
    HydratedTurnItemDetail {
        status: HydratedTurnItemStatus::Empty,
        item_type,
        call_text: None,
        output_text: None,
        exit_code: None,
        output_still_omitted,
        empty_note: Some(note.to_owned()),
        links: Vec::new(),
        images: Vec::new(),
        screen_cell: None,
    }
}
