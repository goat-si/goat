//! Outbound MCP tool-result sizing, driver byte caps, write/handoff bypass, and paging-safe
//! truncation.

use rmcp::{
    ErrorData,
    model::{CallToolResult, ContentBlock},
};
use serde_json::{Map, Value, json};

use crate::api::{SurfaceResult, envelope::extract_paging_metadata};

/// Default outbound byte cap for serialized MCP tool JSON payloads.
pub const DEFAULT_MCP_RESULT_MAX_BYTES: usize = 32 * 1024;
/// Tighter outbound byte cap for Antigravity callers to protect their tool context.
pub const ANTIGRAVITY_MCP_RESULT_MAX_BYTES: usize = 8 * 1024;
/// Safe per-page serialized JSON budget for MCP list/search tool payloads (`thread.list`,
/// `project.list`, `thread.search`) so every page fits strictly below
/// `ANTIGRAVITY_MCP_RESULT_MAX_BYTES` (8,192 bytes) even after the outer `SurfaceResult::Ok`
/// envelope is wrapped, returning clean JSON with working cursors instead of hitting truncation.
pub const MCP_LIST_PAGE_MAX_BYTES: usize = 7_200;
/// Hard safety ceiling even for write receipts so runaway multi-megabyte payloads cannot blow up
/// a transport while normal write receipts remain untruncated.
pub const WRITE_RECEIPT_HARD_MAX_BYTES: usize = 256 * 1024;
/// Small responses up to this byte size keep both `content[0].text` and `structuredContent` so
/// existing MCP callers and tests stay untouched. Larger responses carry the complete capped JSON
/// in `content[0].text` (read by every MCP 2025-03-26 / 2025-06-18 client, including Pi, Claude,
/// Antigravity, Codex, and `goat2-contracts::tool_output`) and omit `structuredContent` so
/// serialized bytes are not doubled.
pub const STRUCTURED_CONTENT_DUPLICATE_MAX_BYTES: usize = 2 * 1024;
/// Maximum raw byte slice included in a truncated envelope's `preview` field.
const TRUNCATED_PREVIEW_MAX_BYTES: usize = 1024;
const TRUNCATED_HINT: &str = "Response exceeded outbound MCP byte cap and items on this page were omitted; re-read this page with a smaller limit/maxBytes (or narrower query) before advancing any preserved cursor.";
const CURSOR_KEYS: &[&str] = &[
    "nextCursor",
    "nextTextOffset",
    "nextOffset",
    "nextBefore",
    "afterSequence",
    "cursor",
];

pub fn mcp_result_max_bytes(driver_kind: Option<&str>) -> usize {
    match driver_kind {
        Some("antigravity") => ANTIGRAVITY_MCP_RESULT_MAX_BYTES,
        _ => DEFAULT_MCP_RESULT_MAX_BYTES,
    }
}

pub fn is_write_effect(entry: Option<&Value>) -> bool {
    entry
        .and_then(|e| e.get("effect"))
        .and_then(Value::as_str)
        .is_some_and(|effect| matches!(effect, "write" | "destructive"))
}

/// Whether a tool's `Ok` result qualifies for the 256 KiB write-receipt bypass.
/// `code.run` (`goat_run`) is registered with `effect: "write"`, but returns arbitrary JS values
/// and enforces its own per-call journal/receipts, so its outbound payload stays bounded by the
/// caller's `max_bytes` cap (e.g. 8 KiB for Antigravity, 32 KiB default) whether called directly
/// or through `goat_call`.
pub fn uses_write_receipt_cap(entry: Option<&Value>) -> bool {
    entry.is_some_and(|e| {
        e.get("path").and_then(Value::as_str) != Some("code.run") && is_write_effect(Some(e))
    })
}

fn utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Preserve the turn range while fitting the serialized envelope to the caller's cap.
pub fn clip_turn_diff(result: &mut SurfaceResult, max_bytes: usize) {
    if serde_json::to_vec(&*result).is_ok_and(|bytes| bytes.len() <= max_bytes) {
        return;
    }
    let SurfaceResult::Ok { value, meta, .. } = result else {
        return;
    };
    let Some(diff) = value.get("diff").and_then(Value::as_str).map(str::to_owned) else {
        return;
    };
    value["truncated"] = json!(true);
    // Size the actual JSON, including escaped characters and the surface envelope.
    let mut low = 0;
    let mut high = diff.len();
    while low < high {
        let mid = low + (high - low).div_ceil(2);
        value["diff"] = json!(utf8_prefix(&diff, mid));
        let envelope = json!({"status":"ok", "value":value, "meta":meta});
        if envelope.to_string().len() <= max_bytes {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    value["diff"] = json!(utf8_prefix(&diff, low));
}

/// Shown once on a compacted host.status fan-out (v1 hostStatusBudget.ts OMITTED_METRICS_NOTICE, given once per answer
/// instead of per host so 100 hosts fit).
const HOST_STATUS_OMITTED_METRICS: &str = "Per-host metrics omitted to fit the response budget; call host.status with host (or local:true) for one host's full metrics.";

/// Fits a multi-host host.status fan-out into the caller's outbound cap without dropping a host (ported from v1
/// apps/server/src/mcp/hostStatusBudget.ts compactHostStatusForBudget; docs/lanes/goat2_fleet_scale_100.md H10):
/// first every entry keeps its summary (host, machine, reachability, versions, pressure level, running/waiting, message),
/// then, if that is still too big, only host, machine name, reachability and running/waiting, and last (a tight cap
/// such as Antigravity's 8 KiB at 100 hosts) only the host id, with reachability and running/waiting kept where they
/// are not "reachable" and zero (an absent reachability then means reachable). The placement ranking is kept whole.
/// A single-host answer is never compacted.
pub fn compact_host_status(result: &mut SurfaceResult, max_bytes: usize) {
    let fits = |r: &SurfaceResult| serde_json::to_vec(r).is_ok_and(|b| b.len() <= max_bytes);
    if fits(result) {
        return;
    }
    let SurfaceResult::Ok { value, .. } = result else {
        return;
    };
    let Some(hosts) = value.get("hosts").and_then(Value::as_array).cloned() else {
        return;
    };
    if hosts.len() <= 1 {
        return;
    }
    let counts = |entry: &Value, out: &mut Map<String, Value>| {
        let admission = entry.pointer("/metrics/admission");
        for key in ["running", "waiting"] {
            if let Some(n) = entry
                .get(key)
                .or_else(|| admission.and_then(|a| a.get(key)))
            {
                out.insert(key.into(), n.clone());
            }
        }
    };
    let summary: Vec<Value> = hosts
        .iter()
        .map(|entry| {
            let mut out = Map::new();
            for key in [
                "host",
                "machine",
                "reachability",
                "lastKnown",
                "serverVersion",
                "compatibility",
                "drainState",
                "message",
            ] {
                if let Some(v) = entry.get(key) {
                    out.insert(key.into(), v.clone());
                }
            }
            if let Some(level) = entry.pointer("/pressure/level") {
                out.insert("pressure".into(), json!({ "level": level }));
            }
            counts(entry, &mut out);
            Value::Object(out)
        })
        .collect();
    value["hosts"] = Value::Array(summary);
    value["omittedMetrics"] = json!(HOST_STATUS_OMITTED_METRICS);
    if fits(result) {
        return;
    }
    let SurfaceResult::Ok { value, .. } = result else {
        return;
    };
    let minimal: Vec<Value> = hosts
        .iter()
        .map(|entry| {
            let mut out = Map::new();
            for key in ["host", "reachability"] {
                if let Some(v) = entry.get(key) {
                    out.insert(key.into(), v.clone());
                }
            }
            if let Some(name) = entry.pointer("/machine/name") {
                out.insert("name".into(), name.clone());
            }
            counts(entry, &mut out);
            Value::Object(out)
        })
        .collect();
    value["hosts"] = Value::Array(minimal);
    if fits(result) {
        return;
    }
    let SurfaceResult::Ok { value, .. } = result else {
        return;
    };
    let ids: Vec<Value> = hosts
        .iter()
        .map(|entry| {
            let mut out = Map::new();
            if let Some(v) = entry.get("host") {
                out.insert("host".into(), v.clone());
            }
            if let Some(r) = entry.get("reachability").filter(|r| *r != "reachable") {
                out.insert("reachability".into(), r.clone());
            }
            let mut work = Map::new();
            counts(entry, &mut work);
            for (key, n) in work {
                if n.as_u64() != Some(0) {
                    out.insert(key, n);
                }
            }
            Value::Object(out)
        })
        .collect();
    value["hosts"] = Value::Array(ids);
    value["hostsCompact"] =
        json!("ids only: reachability absent means reachable, running/waiting absent means 0");
    if fits(result) {
        return;
    }
    // Last: the placement ranking keeps its recommendation and top 5, with totals for the rest.
    let SurfaceResult::Ok { value, .. } = result else {
        return;
    };
    if let Some(placement) = value.get_mut("placement").and_then(Value::as_object_mut) {
        if let Some(eligible) = placement.get("eligible").and_then(Value::as_array).cloned() {
            placement.insert("eligibleTotal".into(), json!(eligible.len()));
            placement.insert(
                "eligible".into(),
                Value::Array(eligible.into_iter().take(5).collect()),
            );
        }
        if let Some(skipped) = placement
            .remove("skipped")
            .and_then(|s| s.as_array().map(Vec::len))
        {
            placement.insert("skippedTotal".into(), json!(skipped));
        }
    }
}

fn collect_paging_metadata(
    value: &Value,
    from_result: Option<Map<String, Value>>,
) -> Option<Map<String, Value>> {
    let mut merged = Map::new();
    if let Some(top) = extract_paging_metadata(value) {
        merged.extend(top);
    }
    if let Some(inner) = value.get("value").and_then(extract_paging_metadata) {
        merged.extend(inner);
    }
    if let Some(result_paging) = from_result {
        merged.extend(result_paging);
    }
    (!merged.is_empty()).then_some(merged)
}

fn attach_cursor_keys(obj: &mut Map<String, Value>, paging: Option<&Map<String, Value>>) {
    let Some(paging) = paging else {
        return;
    };
    for &key in CURSOR_KEYS {
        if let Some(v) = paging.get(key) {
            obj.insert(key.to_owned(), v.clone());
        }
    }
}

fn preserved_error(value: &Value) -> Option<Value> {
    let status = value.get("status").and_then(Value::as_str).unwrap_or("ok");
    if status != "error" {
        return None;
    }
    let err_obj = value.get("error").and_then(Value::as_object)?;
    let mut preserved = Map::new();
    for key in ["code", "reason", "retryable"] {
        if let Some(v) = err_obj.get(key) {
            preserved.insert(key.to_owned(), v.clone());
        }
    }
    if let Some(msg) = err_obj.get("message").and_then(Value::as_str) {
        preserved.insert(
            "message".to_owned(),
            Value::String(utf8_prefix(msg, 256).to_owned()),
        );
    }
    Some(Value::Object(preserved))
}

fn compact_cell_abort(raw: &Value, args_summary_cap: usize) -> Option<Value> {
    let obj = raw.as_object()?;
    let mut out = Map::new();
    for key in ["journalId", "lineageId", "completedCount"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    if let Some(keys) = obj.get("recentKeys").and_then(Value::as_array) {
        let tail: Vec<Value> = if keys.len() > crate::screen::journal::MAX_RECENT_KEYS {
            keys[keys.len() - crate::screen::journal::MAX_RECENT_KEYS..].to_vec()
        } else {
            keys.clone()
        };
        if !tail.is_empty() {
            out.insert("recentKeys".to_owned(), Value::Array(tail));
        }
    }
    if let Some(ids) = obj.get("possiblyLandedCallIds").and_then(Value::as_array)
        && !ids.is_empty()
    {
        out.insert(
            "possiblyLandedCallIds".to_owned(),
            Value::Array(ids.clone()),
        );
    }
    if let Some(blocked) = obj.get("blockedCall").and_then(Value::as_object) {
        let mut b = Map::new();
        for key in ["stepIndex", "path", "line"] {
            if let Some(v) = blocked.get(key) {
                b.insert(key.to_owned(), v.clone());
            }
        }
        if let Some(summary) = blocked.get("argsSummary").and_then(Value::as_str)
            && args_summary_cap > 0
        {
            b.insert(
                "argsSummary".to_owned(),
                Value::String(utf8_prefix(summary, args_summary_cap).to_owned()),
            );
        }
        out.insert("blockedCall".to_owned(), Value::Object(b));
    }
    Some(Value::Object(out))
}

fn compact_handoff(raw: &Value, title_cap: usize) -> Option<Value> {
    let obj = raw.as_object()?;
    let mut out = Map::new();
    for key in ["handoffId", "kind", "state", "expiresAt", "targetPath"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    if let Some(title) = obj.get("title").and_then(Value::as_str) {
        out.insert(
            "title".to_owned(),
            Value::String(utf8_prefix(title, title_cap).to_owned()),
        );
    }
    Some(Value::Object(out))
}

fn attach_needs_human_fields(
    out: &mut Value,
    value: &Value,
    title_cap: usize,
    args_summary_cap: usize,
    include_next: bool,
) {
    if value.get("status").and_then(Value::as_str) != Some("needs_human") {
        return;
    }
    if let Some(handoff) = value
        .get("handoff")
        .and_then(|h| compact_handoff(h, title_cap))
    {
        out["handoff"] = handoff;
    }
    if include_next && let Some(next) = value.get("next") {
        out["next"] = next.clone();
    }
    if let Some(abort) = value
        .get("cellAbort")
        .and_then(|a| compact_cell_abort(a, args_summary_cap))
    {
        out["cellAbort"] = abort;
    }
}

fn build_truncated_envelope(
    value: &Value,
    original_bytes: usize,
    max_bytes: usize,
    preview: &str,
    paging: Option<&Map<String, Value>>,
) -> Value {
    let status = value.get("status").and_then(Value::as_str).unwrap_or("ok");
    let mut out = json!({
        "status": status,
        "truncated": true,
        "originalBytes": original_bytes,
        "maxBytes": max_bytes,
        "preview": preview,
        "hint": TRUNCATED_HINT,
    });
    if let Some(err) = preserved_error(value) {
        out["error"] = err;
    }
    attach_needs_human_fields(
        &mut out,
        value,
        512,
        crate::screen::journal::MAX_ARGS_SUMMARY_BYTES,
        true,
    );
    if let Some(paging_map) = paging
        && !paging_map.is_empty()
        && let Some(obj) = out.as_object_mut()
    {
        attach_cursor_keys(obj, Some(paging_map));
        obj.insert("paging".to_owned(), Value::Object(paging_map.clone()));
    }
    out
}

fn truncate_value_to_cap(
    value: &Value,
    serialized: &str,
    max_bytes: usize,
    paging: Option<&Map<String, Value>>,
) -> Value {
    let original_bytes = serialized.len();
    let mut preview_limit = TRUNCATED_PREVIEW_MAX_BYTES.min(max_bytes / 2);
    loop {
        let preview = utf8_prefix(serialized, preview_limit);
        let candidate = build_truncated_envelope(value, original_bytes, max_bytes, preview, paging);
        if candidate.to_string().len() <= max_bytes {
            return candidate;
        }
        if preview_limit == 0 {
            let status = value.get("status").and_then(Value::as_str).unwrap_or("ok");
            // Fallback 0: drop preview while preserving paging metadata and top-level cursors.
            let mut no_preview = json!({
                "status": status,
                "truncated": true,
                "originalBytes": original_bytes,
                "maxBytes": max_bytes,
                "hint": TRUNCATED_HINT,
            });
            if let Some(err) = preserved_error(value) {
                no_preview["error"] = err;
            }
            attach_needs_human_fields(&mut no_preview, value, 256, 128, true);
            if let Some(paging_map) = paging
                && !paging_map.is_empty()
                && let Some(obj) = no_preview.as_object_mut()
            {
                attach_cursor_keys(obj, Some(paging_map));
                obj.insert("paging".to_owned(), Value::Object(paging_map.clone()));
            }
            if no_preview.to_string().len() <= max_bytes {
                return no_preview;
            }
            // Fallback A: drop paging map, keep hint + top-level cursor keys.
            let mut minimal = json!({
                "status": status,
                "truncated": true,
                "originalBytes": original_bytes,
                "maxBytes": max_bytes,
                "hint": TRUNCATED_HINT,
            });
            attach_needs_human_fields(&mut minimal, value, 256, 128, true);
            if let Some(obj) = minimal.as_object_mut() {
                attach_cursor_keys(obj, paging);
            }
            if minimal.to_string().len() <= max_bytes {
                return minimal;
            }
            // Fallback B: smallest possible envelope, still NEVER dropping cursor keys or handoff/cellAbort.
            let mut bare = json!({
                "status": status,
                "truncated": true,
                "originalBytes": original_bytes,
            });
            attach_needs_human_fields(&mut bare, value, 128, 0, false);
            if let Some(obj) = bare.as_object_mut() {
                attach_cursor_keys(obj, paging);
            }
            return bare;
        }
        preview_limit /= 2;
    }
}

/// The MCP tool result for a surface result using the default outbound byte cap (read policy).
#[cfg_attr(not(test), allow(dead_code))]
pub fn tool_result(result: SurfaceResult) -> Result<CallToolResult, ErrorData> {
    tool_result_with_policy(result, DEFAULT_MCP_RESULT_MAX_BYTES, false)
}

/// The MCP tool result for a surface result using a custom read cap.
#[cfg_attr(not(test), allow(dead_code))]
pub fn tool_result_with_cap(
    result: SurfaceResult,
    max_bytes: usize,
) -> Result<CallToolResult, ErrorData> {
    tool_result_with_policy(result, max_bytes, false)
}

/// The MCP tool result for a surface result: its JSON capped to `max_bytes` in `content[0].text`
/// (and also in `structuredContent` for small responses up to
/// `STRUCTURED_CONTENT_DUPLICATE_MAX_BYTES`, omitted for larger responses so the payload is not
/// duplicated twice on the wire), plus one image block per screenshot a screen cell returned.
/// Write receipts (`is_write == true`) and `needs_human` handoffs are never truncated.
/// Screenshots travel outside the JSON (never serialized) and are base64-encoded only here, at
/// the edge.
pub fn tool_result_with_policy(
    mut result: SurfaceResult,
    max_bytes: usize,
    is_write: bool,
) -> Result<CallToolResult, ErrorData> {
    let is_error = result.is_error();
    // Write receipts (`Ok` from a write/destructive tool) stay untruncated up to the hard safety
    // ceiling; standard `NeedsHuman` handoffs are never truncated; `goat_run` cell-abort
    // `NeedsHuman` envelopes stay bounded by `max_bytes` while preserving compacted `handoff` +
    // `cellAbort` resume metadata; errors are always bounded by `max_bytes`.
    let effective_max_bytes = if result.is_needs_human() && !result.has_cell_abort() {
        usize::MAX
    } else if is_write && result.is_ok() {
        max_bytes.max(WRITE_RECEIPT_HARD_MAX_BYTES)
    } else {
        max_bytes
    };
    let result_paging = result.paging_metadata();
    let images = match &mut result {
        SurfaceResult::Ok { images, .. } => std::mem::take(images),
        _ => Vec::new(),
    };
    let mut value =
        serde_json::to_value(result).map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
    let mut serialized = value.to_string();
    if serialized.len() > effective_max_bytes {
        let paging = collect_paging_metadata(&value, result_paging);
        value = truncate_value_to_cap(&value, &serialized, effective_max_bytes, paging.as_ref());
        serialized = value.to_string();
    }
    let keep_structured = serialized.len() <= STRUCTURED_CONTENT_DUPLICATE_MAX_BYTES;
    let mut content = vec![ContentBlock::text(serialized)];
    for image in images {
        use base64::Engine as _;
        content.push(ContentBlock::image(
            base64::engine::general_purpose::STANDARD.encode(&image.bytes),
            image.mime_type,
        ));
    }
    let mut output = CallToolResult::success(content);
    output.structured_content = keep_structured.then_some(value);
    output.is_error = Some(is_error);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Handoff, NextCall};

    #[test]
    fn driver_byte_caps_keep_antigravity_at_8kib_and_lift_grok_fx_acp_to_32kib() {
        assert_eq!(
            mcp_result_max_bytes(Some("antigravity")),
            ANTIGRAVITY_MCP_RESULT_MAX_BYTES
        );
        assert_eq!(mcp_result_max_bytes(Some("antigravity")), 8 * 1024);
        const {
            assert!(
                MCP_LIST_PAGE_MAX_BYTES + 256 < ANTIGRAVITY_MCP_RESULT_MAX_BYTES,
                "list/search page budget must stay strictly below Antigravity 8 KiB cap"
            );
        }
        for driver in [
            Some("grok"),
            Some("fx"),
            Some("acpRegistry"),
            Some("codex"),
            Some("claude"),
            None,
        ] {
            assert_eq!(
                mcp_result_max_bytes(driver),
                DEFAULT_MCP_RESULT_MAX_BYTES,
                "driver {driver:?} should use 32 KiB cap"
            );
        }
    }

    #[test]
    fn write_receipts_and_needs_human_handoffs_are_never_truncated() {
        let huge_receipt = SurfaceResult::ok(json!({
            "receiptId": "rcpt-1",
            "payload": "w".repeat(40 * 1024),
        }));
        let out =
            tool_result_with_policy(huge_receipt, ANTIGRAVITY_MCP_RESULT_MAX_BYTES, true).unwrap();
        let content = serde_json::to_value(&out.content).unwrap();
        let text = content[0]["text"].as_str().unwrap();
        let parsed: Value = serde_json::from_str(text).unwrap();
        assert_eq!(parsed["status"], "ok");
        assert!(parsed.get("truncated").is_none());
        assert_eq!(parsed["value"]["receiptId"], "rcpt-1");
        assert_eq!(
            parsed["value"]["payload"].as_str().unwrap().len(),
            40 * 1024
        );

        let huge_handoff = SurfaceResult::needs_human(
            Handoff {
                handoff_id: "h-big".into(),
                request_id: None,
                approval_digest: None,
                kind: "approval".into(),
                title: "t".repeat(12 * 1024),
                state: "open".into(),
                expires_at: None,
                target_path: "thread.launch".into(),
            },
            Some(NextCall {
                after: "approval".into(),
                path: "thread.launch".into(),
                args: None,
            }),
        );
        let nh_out =
            tool_result_with_policy(huge_handoff, ANTIGRAVITY_MCP_RESULT_MAX_BYTES, false).unwrap();
        let nh_content = serde_json::to_value(&nh_out.content).unwrap();
        let nh_text = nh_content[0]["text"].as_str().unwrap();
        let nh_parsed: Value = serde_json::from_str(nh_text).unwrap();
        assert_eq!(nh_parsed["status"], "needs_human");
        assert!(nh_parsed.get("truncated").is_none());
        assert_eq!(nh_parsed["handoff"]["handoffId"], "h-big");
        assert_eq!(
            nh_parsed["handoff"]["title"].as_str().unwrap().len(),
            12 * 1024
        );

        // Oversized Error on a write path MUST still be bounded by max_bytes (write bypass is for Ok receipts).
        let huge_write_err = SurfaceResult::err(
            crate::api::ErrorCode::InvalidRequest,
            "write_err_huge",
            "e".repeat(16 * 1024),
            false,
        );
        let err_out =
            tool_result_with_policy(huge_write_err, ANTIGRAVITY_MCP_RESULT_MAX_BYTES, true)
                .unwrap();
        let err_text = serde_json::to_value(&err_out.content).unwrap()[0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(err_text.len() <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        let err_val: Value = serde_json::from_str(&err_text).unwrap();
        assert_eq!(err_val["status"], "error");
        assert_eq!(err_val["truncated"], true);
        assert_eq!(err_val["error"]["reason"], "write_err_huge");
    }

    #[test]
    fn truncated_reads_preserve_paging_cursors_even_under_tight_caps() {
        let paged = SurfaceResult::ok(json!({
            "items": "x".repeat(12 * 1024),
            "nextCursor": "cur_page_2_opaque_token",
            "nextTextOffset": 4096,
            "nextOffset": 32768,
            "nextBefore": "2026-12-01T00:00:00Z",
            "afterSequence": 99,
            "cursor": "cur_page_1",
            "total": 250,
            "returned": 50,
            "hasMore": true,
            "eof": false,
            "surfaceVersion": "deadbeef"
        }));

        // Under Antigravity 8 KiB cap: preview + paging + top-level cursors all preserved.
        let out = tool_result_with_cap(paged.clone(), ANTIGRAVITY_MCP_RESULT_MAX_BYTES).unwrap();
        let text = serde_json::to_value(&out.content).unwrap()[0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(text.len() <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        let val: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(val["truncated"], true);
        assert_eq!(val["nextCursor"], "cur_page_2_opaque_token");
        assert_eq!(val["nextTextOffset"], 4096);
        assert_eq!(val["nextOffset"], 32768);
        assert_eq!(val["nextBefore"], "2026-12-01T00:00:00Z");
        assert_eq!(val["afterSequence"], 99);
        assert_eq!(val["cursor"], "cur_page_1");
        assert_eq!(val["paging"]["nextCursor"], "cur_page_2_opaque_token");
        assert_eq!(val["paging"]["nextOffset"], 32768);
        assert_eq!(val["paging"]["nextBefore"], "2026-12-01T00:00:00Z");
        assert_eq!(val["paging"]["afterSequence"], 99);
        assert_eq!(val["paging"]["total"], 250);
        assert_eq!(val["paging"]["returned"], 50);
        assert_eq!(val["paging"]["hasMore"], true);
        assert_eq!(val["paging"]["eof"], false);
        assert_eq!(val["paging"]["surfaceVersion"], "deadbeef");

        // Under an ultra-tight cap (128 bytes) where preview hits 0: cursors MUST STILL survive.
        let tight = tool_result_with_cap(paged, 128).unwrap();
        let tight_text = serde_json::to_value(&tight.content).unwrap()[0]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        let tight_val: Value = serde_json::from_str(&tight_text).unwrap();
        assert_eq!(tight_val["truncated"], true);
        assert_eq!(tight_val["nextCursor"], "cur_page_2_opaque_token");
        assert_eq!(tight_val["nextTextOffset"], 4096);
        assert_eq!(tight_val["nextOffset"], 32768);
        assert_eq!(tight_val["nextBefore"], "2026-12-01T00:00:00Z");
        assert_eq!(tight_val["afterSequence"], 99);
        assert_eq!(tight_val["cursor"], "cur_page_1");
    }
    /// Fleet of 100 (docs/lanes/goat2_fleet_scale_100.md H10): a host.status fan-out over 100 hosts fits the default
    /// 32 KiB cap with every host kept (no outbound truncation envelope), the placement ranking intact; a single host
    /// is never compacted.
    #[test]
    fn host_status_fan_out_of_100_hosts_fits_the_cap_without_dropping_a_host() {
        let host = |i: usize| {
            json!({
                "host": format!("{i:08x}-d38d-412d-847f-fa77111a861f"),
                "machine": {"nodeId": format!("{i:08x}-d38d-412d-847f-fa77111a861f"), "name": format!("Worker {i:03}")},
                "reachability": "reachable",
                "serverVersion": "goat2-v0.1.0-nightly.20261204.8",
                "drainState": "active",
                "protocol": {"protocolVersion": 1, "minProtocolVersion": 1, "capabilities": ["cards", "host_status", "usage", "remote_dispatch/1", "mux/1"]},
                "compatibility": "compatible",
                "pressure": {"level": "ok", "since": "2026-12-05T00:00:00Z", "reasons": [], "loadPerCore": 0.4},
                "metrics": {
                    "collectedAt": "2026-12-05T00:00:00Z",
                    "platform": {"os": "linux", "arch": "x86_64"},
                    "capacity": {"cpuPercent": 12, "memoryUsedBytes": 1u64 << 33, "memoryTotalBytes": 1u64 << 34, "loadPerCore": 0.4,
                        "disk": {"level": "ok", "availableBytes": 1u64 << 38, "totalBytes": 1u64 << 39}},
                    "admission": {"running": i % 3, "waiting": i % 2, "maxRuns": 4},
                    "threads": {"running": i % 3, "waiting": i % 2, "queued": 0, "subagentsRunning": 0},
                    "providers": [{"instanceId": "codex", "driver": "codex", "enabled": true, "status": "ready", "installed": true}],
                },
            })
        };
        let placement = json!({"recommended": "00000007-d38d-412d-847f-fa77111a861f", "eligible": [{"rank": 1, "host": "00000007-d38d-412d-847f-fa77111a861f", "score": 0.9}], "skipped": []});
        let mut result = SurfaceResult::ok(json!({
            "hosts": (0..100).map(host).collect::<Vec<_>>(),
            "placement": placement.clone(),
        }));
        let mut tight = SurfaceResult::ok(json!({
            "hosts": (0..100).map(host).collect::<Vec<_>>(),
            "placement": placement.clone(),
        }));
        compact_host_status(&mut tight, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        let SurfaceResult::Ok {
            value: tight_value, ..
        } = &tight
        else {
            panic!()
        };
        assert_eq!(tight_value["hosts"].as_array().unwrap().len(), 100);
        eprintln!(
            "host.status 100 hosts at the 8 KiB cap: {} bytes (ids only)",
            serde_json::to_vec(&tight).unwrap().len()
        );
        assert!(serde_json::to_vec(&tight).unwrap().len() <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        assert_eq!(tight_value["hosts"][5]["running"], 2);
        assert!(tight_value["hosts"][6].get("running").is_none());
        let before = serde_json::to_vec(&result).unwrap().len();
        compact_host_status(&mut result, DEFAULT_MCP_RESULT_MAX_BYTES);
        let after = serde_json::to_vec(&result).unwrap().len();
        eprintln!("host.status 100 hosts: {before} bytes -> {after} bytes");
        assert!(before > DEFAULT_MCP_RESULT_MAX_BYTES);
        assert!(after <= DEFAULT_MCP_RESULT_MAX_BYTES, "{after}");
        let SurfaceResult::Ok { value, .. } = &result else {
            panic!()
        };
        let hosts = value["hosts"].as_array().unwrap();
        assert_eq!(hosts.len(), 100);
        assert_eq!(hosts[5]["machine"]["name"], "Worker 005");
        assert_eq!(hosts[5]["running"], 2);
        assert_eq!(hosts[5]["waiting"], 1);
        assert_eq!(value["placement"], placement);

        let mut single = SurfaceResult::ok(json!({"hosts": [host(1)], "pad": "x".repeat(40_000)}));
        let untouched = serde_json::to_value(&single).unwrap();
        compact_host_status(&mut single, DEFAULT_MCP_RESULT_MAX_BYTES);
        assert_eq!(serde_json::to_value(&single).unwrap(), untouched);
    }
    /// Review r2: the real fan-out shape (the local host, 32 queried, 67 listed not_queried, UUID ids) with a full
    /// placement ranking still fits the 8 KiB cap, every host kept and the recommendation intact.
    #[test]
    fn host_status_real_fan_out_shape_fits_the_tight_cap() {
        let id = |i: usize| format!("{i:08x}-d38d-412d-847f-fa77111a861f");
        let mut hosts = vec![
            json!({"host": null, "machine": {"nodeId": "local", "name": "Local"}, "reachability": "reachable",
            "metrics": {"admission": {"running": 1, "waiting": 0, "maxRuns": 4}, "threads": {"running": 1}}}),
        ];
        for i in 0..32 {
            hosts.push(json!({"host": id(i), "machine": {"nodeId": id(i), "name": format!("Worker {i:03}")}, "reachability": "reachable",
                "serverVersion": "goat2-v0.1.0-nightly.20261204.8", "compatibility": "compatible",
                "metrics": {"admission": {"running": i % 2, "waiting": 0, "maxRuns": 4}, "providers": [{"instanceId": "codex"}]}}));
        }
        for i in 32..99 {
            hosts.push(json!({"host": id(i), "machine": {"nodeId": id(i), "name": format!("Worker {i:03}")}, "reachability": "not_queried",
                "message": "not queried in this fan-out; call host.status with host to query it", "lastKnown": true, "running": 0, "waiting": 0}));
        }
        let eligible: Vec<Value> = (0..33)
            .map(|i| json!({"rank": i + 1, "host": id(i), "score": 0.5, "pressure": "ok", "loadPerCore": 0.3, "running": 0, "relayed": false}))
            .collect();
        let mut result = SurfaceResult::ok(json!({
            "hosts": hosts,
            "notQueriedHosts": 67,
            "placement": {"recommended": id(3), "eligible": eligible, "skipped": [{"host": id(40), "reasons": ["unreachable"]}]},
        }));
        compact_host_status(&mut result, ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
        let bytes = serde_json::to_vec(&result).unwrap().len();
        eprintln!("host.status real fan-out shape at the 8 KiB cap: {bytes} bytes");
        assert!(bytes <= ANTIGRAVITY_MCP_RESULT_MAX_BYTES, "{bytes}");
        let SurfaceResult::Ok { value, .. } = &result else {
            panic!()
        };
        assert_eq!(value["hosts"].as_array().unwrap().len(), 100);
        assert_eq!(value["hosts"][50]["reachability"], "not_queried");
        assert_eq!(value["placement"]["recommended"], id(3));
        assert_eq!(value["placement"]["eligibleTotal"], 33);
    }
}
