//! Blobs: item fields over the 64 KB line threshold, tool output, and attachments the host stores.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use goat2_contracts::limits::{
    TOOL_OUTPUT_BLOB_MAX_BYTES, TOOL_OUTPUT_EARLIER_MARKER, TOOL_OUTPUT_READ_MAX_BYTES,
    TOOL_OUTPUT_TRUNCATED_MARKER,
};
use serde_json::Value;

use crate::contract::*;
use crate::error::{Result, StoreError};
use crate::fsutil::{random_hex, sanitize_name, sync_dir};

pub const BLOB_DIR: &str = "blobs";
/// How much of an externalized field stays in the log line.
pub const HEAD_BYTES: usize = 2048;
fn encoded_len<T: serde::Serialize>(value: &T) -> Result<usize> {
    Ok(serde_json::to_vec(value)?.len())
}

/// Apply the contract's omission rules and return the text the item's one blob gets, if any.
///
/// A command's or dynamic tool's output leaves the line (`outputOmitted: true`) and becomes the
/// blob, redacted and capped ([seal_command_output], [seal_dynamic_output]; owner 2026-12-01), or,
/// over [TOOL_OUTPUT_READ_MAX_BYTES], is not kept (no blob; `outputOmitted` stays). An
/// empty output (`""`, `null`) stays on the line. A non-empty file change `patch` leaves the line
/// (`patchOmitted: true`) and becomes the item's blob, redacted whole and kept up to
/// [TOOL_OUTPUT_BLOB_MAX_BYTES] ([seal_file_change_patch]), or over the cap is not kept (no blob;
/// `patchOmitted` stays so a unified diff is never cut mid-hunk).
/// Any other item still over [BLOB_THRESHOLD_BYTES] moves its one main-text field out. These two
/// uses never meet: tool items have no main-text field, and a `FileChange` with a kept `patch`
/// blob cannot also move `diff_str` into the same one blob.
pub fn prepare_item(item: &mut ItemCompleted) -> Result<Option<String>> {
    item.item.redact_screen_tool();
    redact_item_metadata(&mut item.item);
    let tool_output = match &mut item.item.body {
        TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        } if output.as_ref().is_some_and(|o| !o.is_empty()) => {
            *output_omitted = Some(true);
            output.take().and_then(|o| seal_command_output(&o))
        }
        TurnItemBody::DynamicTool {
            output,
            output_omitted,
            ..
        } if output.as_ref().is_some_and(|o| !o.is_null()) => {
            *output_omitted = Some(true);
            output.take().and_then(seal_dynamic_output)
        }
        TurnItemBody::FileChange {
            patch,
            patch_omitted,
            ..
        } if patch.as_ref().is_some_and(|p| !p.is_empty()) => {
            *patch_omitted = Some(true);
            patch.take().and_then(|p| seal_file_change_patch(&p))
        }
        TurnItemBody::FileChange { patch, .. } if patch.is_some() => {
            // An empty patch string carries no diff; drop it without claiming an omitted patch.
            *patch = None;
            None
        }
        _ => None,
    };
    let size = encoded_len(item)?;
    if size <= BLOB_THRESHOLD_BYTES {
        return Ok(tool_output);
    }
    let kind = item.item.body.type_tag().to_owned();
    if tool_output.is_some() {
        return Err(StoreError::PayloadTooLarge(format!(
            "{kind} item {} is {size} bytes without its output",
            item.item.id
        )));
    }
    let field: Option<&mut String> = match &mut item.item.body {
        TurnItemBody::UserMessage { text, .. }
        | TurnItemBody::AssistantMessage { text, .. }
        | TurnItemBody::Reasoning { text, .. } => Some(text),
        TurnItemBody::ProposedPlan { markdown, .. } => Some(markdown),
        TurnItemBody::FileChange { diff_str, .. } => diff_str.as_mut(),
        TurnItemBody::Subagent { result, .. } => result.as_mut(),
        TurnItemBody::SystemNotice { message, .. } => Some(message),
        TurnItemBody::Compaction { summary, .. } => summary.as_mut(),
        _ => None,
    };
    let Some(field) = field else {
        return Err(StoreError::PayloadTooLarge(format!(
            "{kind} item {} is {size} bytes and has no field that can move to a blob",
            item.item.id
        )));
    };
    let full = std::mem::take(field);
    *field = clamp_bytes(&full, HEAD_BYTES);
    let after = encoded_len(item)?;
    if after > BLOB_THRESHOLD_BYTES {
        return Err(StoreError::PayloadTooLarge(format!(
            "{kind} item {} is still {after} bytes after moving its main text to a blob",
            item.item.id
        )));
    }
    Ok(Some(full))
}

/// How far into a command's kept window the cut looks for a line start (v1 cut at the first
/// newline of the window, CommandOutputHub.ts:91-95; bounded here so one long line keeps its tail).
const LINE_START_BYTES: usize = 4096;

/// A command's redacted text cut to [TOOL_OUTPUT_BLOB_MAX_BYTES], keeping its end (v1
/// `CommandOutputHub.ts` `persistedCommandOutput`: the end of a command's output is where it
/// failed): [TOOL_OUTPUT_EARLIER_MARKER] first, inside the cap, then the tail from a character
/// boundary, after the first newline within [LINE_START_BYTES] when there is one. A text that fits
/// stays as it is (a sealed output, or a tail an engine already kept the same way). The flag says
/// whether it cut.
fn tail_capped(text: String) -> (String, bool) {
    if text.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES {
        return (text, false);
    }
    let budget = TOOL_OUTPUT_BLOB_MAX_BYTES - TOOL_OUTPUT_EARLIER_MARKER.len();
    let mut start = text.len() - budget;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let window = (start + LINE_START_BYTES).min(text.len());
    if let Some(at) = text.as_bytes()[start..window]
        .iter()
        .position(|b| *b == b'\n')
        && start + at + 1 < text.len()
    {
        start += at + 1;
    }
    (
        format!("{TOOL_OUTPUT_EARLIER_MARKER}{}", &text[start..]),
        true,
    )
}

/// A command's kept output and whether it was cut: the whole output through the shared ruleset
/// (goat2-secret-redaction), so every rule sees all of its context, then cut to its end
/// ([tail_capped]); redaction runs before the cut, so the cut never leaves part of a secret. None
/// (not kept) over [TOOL_OUTPUT_READ_MAX_BYTES]: nothing is kept from text the rules did not read
/// (review P0: a quoted secret read only in part was never matched). It borrows the output, which
/// stays as it came (the host keeps a cut one's original for its reseal). Sealing a sealed output
/// returns it unchanged.
pub fn seal_command_text(output: &str) -> Option<(String, bool)> {
    if output.len() > TOOL_OUTPUT_READ_MAX_BYTES {
        return None;
    }
    Some(tail_capped(goat2_secret_redaction::redact_text(output)))
}

/// [seal_command_text] without the flag.
pub fn seal_command_output(output: &str) -> Option<String> {
    seal_command_text(output).map(|(kept, _)| kept)
}

/// Redact a unified diff patch through `redact`, preserving `+`/`-`/` ` diff prefixes while
/// scrubbing individual body lines, reconstructed old/new hunk sides (catching multi-line secrets
/// including line-collapsing PEM blocks fail-closed), headers, and the final assembled patch.
pub fn scrub_unified_patch_with(patch: &str, mut redact: impl FnMut(&str) -> String) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut hunk_body_indices: Vec<usize> = Vec::new();

    let scrub_hunk_sides = |lines: &mut [String],
                            indices: &mut Vec<usize>,
                            redact: &mut dyn FnMut(&str) -> String| {
        if indices.is_empty() {
            return;
        }
        for include_prefix in [b'-', b'+'] {
            let side: Vec<(usize, u8)> = indices
                .iter()
                .copied()
                .filter_map(|idx| {
                    let first = lines[idx].as_bytes().first().copied()?;
                    (first == b' ' || first == include_prefix).then_some((idx, first))
                })
                .collect();
            if side.len() < 2 {
                continue;
            }
            let view = side
                .iter()
                .map(|&(idx, _)| &lines[idx][1..])
                .collect::<Vec<_>>()
                .join("\n");
            let scrubbed = redact(&view);
            if scrubbed == view {
                continue;
            }
            let scrubbed_lines: Vec<&str> = scrubbed.split('\n').collect();
            if scrubbed_lines.len() == side.len() {
                for (&(idx, prefix), new_body) in side.iter().zip(scrubbed_lines) {
                    if &lines[idx][1..] != new_body {
                        let mut rebuilt = String::with_capacity(1 + new_body.len());
                        rebuilt.push(prefix as char);
                        rebuilt.push_str(new_body);
                        lines[idx] = rebuilt;
                    }
                }
            } else {
                // Fail closed when a multi-line secret (e.g. a PEM private key) collapses into
                // fewer lines: replace every line in the changed span with `<prefix>[REDACTED]`
                // so no secret material survives and unified hunk line counts stay intact.
                let orig_lines: Vec<&str> = side.iter().map(|&(idx, _)| &lines[idx][1..]).collect();
                let min_len = orig_lines.len().min(scrubbed_lines.len());
                let prefix_len = orig_lines
                    .iter()
                    .zip(&scrubbed_lines)
                    .take(min_len)
                    .take_while(|(a, b)| a == b)
                    .count();
                let max_suffix =
                    (orig_lines.len() - prefix_len).min(scrubbed_lines.len() - prefix_len);
                let suffix_len = orig_lines
                    .iter()
                    .rev()
                    .zip(scrubbed_lines.iter().rev())
                    .take(max_suffix)
                    .take_while(|(a, b)| a == b)
                    .count();
                let end = side.len().saturating_sub(suffix_len);
                let replacement = goat2_secret_redaction::replacement();
                let range = if prefix_len < end {
                    prefix_len..end
                } else {
                    0..side.len()
                };
                for &(idx, prefix) in &side[range] {
                    let mut rebuilt = String::with_capacity(1 + replacement.len());
                    rebuilt.push(prefix as char);
                    rebuilt.push_str(replacement);
                    lines[idx] = rebuilt;
                }
            }
        }
        indices.clear();
    };

    for line in patch.split('\n') {
        let is_header = line.starts_with("--- ")
            || line.starts_with("+++ ")
            || line.starts_with("diff --git ")
            || line.starts_with("@@ ");
        if !is_header
            && let Some(first) = line.as_bytes().first().copied()
            && matches!(first, b'+' | b'-' | b' ')
        {
            let scrubbed = redact(&line[1..]);
            let mut rebuilt = String::with_capacity(1 + scrubbed.len());
            rebuilt.push(first as char);
            rebuilt.push_str(&scrubbed);
            hunk_body_indices.push(lines.len());
            lines.push(rebuilt);
        } else {
            if is_header {
                scrub_hunk_sides(&mut lines, &mut hunk_body_indices, &mut redact);
            }
            lines.push(redact(line));
        }
    }
    scrub_hunk_sides(&mut lines, &mut hunk_body_indices, &mut redact);
    redact(&lines.join("\n"))
}

/// A file change's kept unified patch and whether redaction changed it: read whole through the
/// unified-diff-aware secret ruleset ([scrub_unified_patch_with]), then kept whole when within
/// [TOOL_OUTPUT_BLOB_MAX_BYTES]. None (not kept: `patchOmitted` stays, no blob) over
/// [TOOL_OUTPUT_READ_MAX_BYTES] or when the redacted patch exceeds [TOOL_OUTPUT_BLOB_MAX_BYTES]
/// (a unified diff is never cut mid-hunk). Sealing a sealed patch returns it unchanged.
pub fn seal_file_change_patch_text(patch: &str) -> Option<(String, bool)> {
    if patch.len() > TOOL_OUTPUT_READ_MAX_BYTES {
        return None;
    }
    let redacted = scrub_unified_patch_with(patch, goat2_secret_redaction::redact_text);
    if redacted.len() > TOOL_OUTPUT_BLOB_MAX_BYTES {
        return None;
    }
    let changed = redacted != patch;
    Some((redacted, changed))
}

/// [seal_file_change_patch_text] without the flag.
pub fn seal_file_change_patch(patch: &str) -> Option<String> {
    seal_file_change_patch_text(patch).map(|(kept, _)| kept)
}

/// A dynamic tool's kept output as a value: every string (keys included) through the shared
/// ruleset and every value under a key that names a credential replaced whole, as the Codex driver
/// redacts tool arguments (`goat2-engine-codex` `output.rs` `redact_credentials`). The redacted
/// value when its compact JSON fits in [TOOL_OUTPUT_BLOB_MAX_BYTES]; otherwise a string capped with
/// the marker: a string output's start, or the start of any other value's JSON text (v1
/// `WireProjection.ts` `boundDynamicValue` cut a string as text and any other value as its JSON).
/// None (not kept) when its strings and keys hold more than [TOOL_OUTPUT_READ_MAX_BYTES]. It
/// consumes the value and redacts its strings in place: no copy of the output is made, and the JSON
/// text is never built whole (its size is counted, and only a cut builds its first 256 KiB).
/// Sealing a sealed output returns it unchanged.
pub fn seal_dynamic_value(mut output: Value) -> Option<Value> {
    let mut left = TOOL_OUTPUT_READ_MAX_BYTES;
    if !text_within(&output, &mut left) {
        return None;
    }
    redact_value(&mut output);
    Some(fit_value(output).0)
}

/// [seal_dynamic_value] from a borrowed output, which stays as it came, and whether it was cut:
/// the host keeps a cut output's original for its reseal. The redacted copy is built string by
/// string from the original (each string is new text after redaction anyway), never cloned first.
pub fn seal_dynamic_copy(output: &Value) -> Option<(Value, bool)> {
    let mut left = TOOL_OUTPUT_READ_MAX_BYTES;
    if !text_within(output, &mut left) {
        return None;
    }
    Some(fit_value(redacted_copy(output)))
}

/// A dynamic tool's kept output as the blob's JSON text (at most [TOOL_OUTPUT_BLOB_MAX_BYTES]).
pub fn seal_dynamic_output(output: Value) -> Option<String> {
    seal_dynamic_value(output).map(|kept| kept.to_string())
}

/// The redacted value as it is when its compact JSON fits the cap, else cut to a string (or, when
/// the value carries persisted image attachment references, an array keeping those compact image
/// blocks plus a truncated text block); the flag says whether it cut.
fn fit_value(redacted: Value) -> (Value, bool) {
    if json_fits(&redacted, TOOL_OUTPUT_BLOB_MAX_BYTES) {
        return (redacted, false);
    }
    if let Some(mixed) = fit_value_preserving_image_refs(&redacted) {
        return (mixed, true);
    }
    // A string is cut as text (v1 boundDynamicValue cut a string directly); any other value as
    // its JSON text, of which only the start that can be kept is built.
    let start = match &redacted {
        Value::String(s) => cut_string(s),
        other => cut_string(&json_start(other, TOOL_OUTPUT_BLOB_MAX_BYTES)),
    };
    (Value::String(start), true)
}

/// True when `block` is a compact persisted tool-output image reference (`{"type":"image",
/// "mimeType":"image/...","attachmentId":"..."}` with no inline `"data"`).
fn is_persisted_image_ref(block: &Value) -> bool {
    let Some(map) = block.as_object() else {
        return false;
    };
    map.get("type").and_then(Value::as_str) == Some("image")
        && map.get("data").is_none()
        && map.get("source").is_none()
        && map
            .get("attachmentId")
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
        && map
            .get("mimeType")
            .and_then(Value::as_str)
            .is_some_and(|m| m.starts_with("image/"))
}

/// When an over-cap dynamic tool output contains persisted image references alongside huge text or
/// structured content, keep the compact image references (at most 8) and truncate the remaining
/// text/JSON into one trailing text block so the total compact JSON stays within
/// [TOOL_OUTPUT_BLOB_MAX_BYTES].
fn fit_value_preserving_image_refs(redacted: &Value) -> Option<Value> {
    const MAX_KEPT_IMAGE_REFS: usize = 8;
    let blocks: &[Value] = match redacted {
        Value::Array(items) => items.as_slice(),
        Value::Object(map) => map.get("content").and_then(Value::as_array)?.as_slice(),
        _ => return None,
    };
    let image_refs: Vec<Value> = blocks
        .iter()
        .filter(|b| is_persisted_image_ref(b))
        .take(MAX_KEPT_IMAGE_REFS)
        .cloned()
        .collect();
    if image_refs.is_empty() {
        return None;
    }
    let refs_array = Value::Array(image_refs.clone());
    let refs_bytes = serde_json::to_vec(&refs_array).ok()?.len();
    // Reserve space for `,{"type":"text","text":"..."}` wrapping the truncated text block.
    const TEXT_WRAPPER_OVERHEAD: usize = 32;
    let marker = escaped_width(TOOL_OUTPUT_TRUNCATED_MARKER);
    let text_budget =
        TOOL_OUTPUT_BLOB_MAX_BYTES.checked_sub(refs_bytes + TEXT_WRAPPER_OVERHEAD + marker)?;
    if text_budget == 0 {
        return json_fits(&refs_array, TOOL_OUTPUT_BLOB_MAX_BYTES).then_some(refs_array);
    }
    let raw_prefix = json_start(redacted, text_budget.saturating_mul(2).max(256));
    let mut used = 0;
    let mut end = 0;
    for (at, c) in raw_prefix.char_indices() {
        let width = escaped_char_width(c);
        if used + width > text_budget {
            break;
        }
        used += width;
        end = at + c.len_utf8();
    }
    let mut truncated_text = String::with_capacity(end + TOOL_OUTPUT_TRUNCATED_MARKER.len());
    truncated_text.push_str(&raw_prefix[..end]);
    truncated_text.push_str(TOOL_OUTPUT_TRUNCATED_MARKER);
    let mut out = image_refs;
    out.push(serde_json::json!({ "type": "text", "text": truncated_text }));
    let result = Value::Array(out);
    if json_fits(&result, TOOL_OUTPUT_BLOB_MAX_BYTES) {
        Some(result)
    } else if json_fits(&refs_array, TOOL_OUTPUT_BLOB_MAX_BYTES) {
        Some(refs_array)
    } else {
        None
    }
}

/// A writer that counts what it is given and, when it keeps bytes, keeps at most `limit`; it
/// fails once more than `limit` arrived, which stops the serializer there.
struct Bounded {
    limit: usize,
    seen: usize,
    kept: Option<Vec<u8>>,
}

impl Write for Bounded {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let room = self.limit - self.seen.min(self.limit);
        if let Some(kept) = &mut self.kept {
            kept.extend_from_slice(&bytes[..bytes.len().min(room)]);
        }
        self.seen += bytes.len();
        if self.seen > self.limit {
            return Err(std::io::Error::other("over the bound"));
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Whether the value's compact JSON is at most `limit` bytes, counted without building it.
fn json_fits(value: &Value, limit: usize) -> bool {
    let mut counter = Bounded {
        limit,
        seen: 0,
        kept: None,
    };
    serde_json::to_writer(&mut counter, value).is_ok()
}

/// The first `limit` bytes (or fewer, on a character boundary) of the value's compact JSON,
/// without building the rest.
fn json_start(value: &Value, limit: usize) -> String {
    let mut prefix = Bounded {
        limit,
        seen: 0,
        kept: Some(Vec::with_capacity(limit)),
    };
    let _ = serde_json::to_writer(&mut prefix, value);
    let bytes = prefix.kept.unwrap_or_default();
    match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => {
            let valid = e.utf8_error().valid_up_to();
            let mut bytes = e.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).expect("valid up to here")
        }
    }
}

/// Whether the value's strings and keys hold at most `left` bytes (what is left is updated).
fn text_within(value: &Value, left: &mut usize) -> bool {
    fn take(left: &mut usize, n: usize) -> bool {
        match left.checked_sub(n) {
            Some(rest) => {
                *left = rest;
                true
            }
            None => false,
        }
    }
    match value {
        Value::String(s) => take(left, s.len()),
        Value::Array(items) => items.iter().all(|item| text_within(item, left)),
        Value::Object(map) => map
            .iter()
            .all(|(key, v)| take(left, key.len()) && text_within(v, left)),
        _ => true,
    }
}

/// The start of `text` and the marker, as a string whose JSON encoding takes at most
/// [TOOL_OUTPUT_BLOB_MAX_BYTES]. The cut is measured in the string's encoded width (an escaped
/// quote takes two bytes, a control character six), so it fits in one pass whatever the text
/// holds (lane A review P1: a cut measured in raw bytes underflowed on a run of quotes).
fn cut_string(text: &str) -> String {
    let marker = escaped_width(TOOL_OUTPUT_TRUNCATED_MARKER);
    let budget = TOOL_OUTPUT_BLOB_MAX_BYTES - 2 - marker;
    let mut used = 0;
    let mut end = 0;
    for (at, c) in text.char_indices() {
        let width = escaped_char_width(c);
        if used + width > budget {
            break;
        }
        used += width;
        end = at + c.len_utf8();
    }
    let mut start = String::with_capacity(end + TOOL_OUTPUT_TRUNCATED_MARKER.len());
    start.push_str(&text[..end]);
    start.push_str(TOOL_OUTPUT_TRUNCATED_MARKER);
    start
}

/// [cut_string] as its JSON text.
#[cfg(test)]
fn cut_as_json_string(text: &str) -> String {
    let encoded = Value::String(cut_string(text)).to_string();
    debug_assert!(encoded.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES);
    encoded
}

/// Bytes `c` takes inside a JSON string as serde_json writes it.
fn escaped_char_width(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

fn escaped_width(text: &str) -> usize {
    text.chars().map(escaped_char_width).sum()
}

/// Seal the tool output of every `item.completed` in place ([seal_tool_output]).
pub fn seal_tool_outputs(events: &mut [LogEvent]) {
    for event in events {
        if let LogEvent::ItemCompleted(done) = event {
            done.item.redact_screen_tool();
            redact_item_metadata(&mut done.item);
            seal_tool_output(&mut done.item.body);
        }
    }
}

fn ensure_compact_output_writable(meta: &mut goat2_contracts::CompactToolOutput) {
    goat2_contracts::tool_output_meta::fit_compact_tool_output(meta);
}

/// Scrub secrets from `TurnItem.title`, `DynamicTool.tool_summary`, `output_meta.inner_calls`,
/// and `output_meta.screen_run`. `goat_screen_run` is fail-closed: any secret in `screen_run.title`
/// clears the title and resets the row title to `"Screen tool"`, and any secret in a target label
/// drops that target.
fn redact_item_metadata(item: &mut TurnItem) {
    match &mut item.body {
        TurnItemBody::DynamicTool {
            tool_name,
            input,
            tool_summary,
            output_meta,
            ..
        } => {
            let is_screen = goat2_contracts::is_screen_tool_call(tool_name.as_deref(), input);
            if is_screen {
                if let Some(title) = item.title.as_deref()
                    && goat2_secret_redaction::redact_text(title) != title
                {
                    item.title = Some("Screen tool".to_owned());
                }
                let mut drop_empty_meta = false;
                if let Some(meta) = output_meta.as_deref_mut() {
                    if let Some(sr) = meta.screen_run.as_mut() {
                        if let Some(title) = sr.title.as_deref()
                            && goat2_secret_redaction::redact_text(title) != title
                        {
                            sr.title = None;
                            item.title = Some("Screen tool".to_owned());
                        }
                        if let Some(targets) = sr.targets.as_mut() {
                            targets.retain(|t| {
                                goat2_secret_redaction::redact_text(&t.label) == t.label
                                    && t.bundle_id
                                        .as_deref()
                                        .is_none_or(|b| goat2_secret_redaction::redact_text(b) == b)
                            });
                            if targets.is_empty() {
                                sr.targets = None;
                            }
                        }
                        if let Some(calls) = sr.calls.as_mut() {
                            for call in calls {
                                if call.subject.as_ref().is_some_and(|subject| {
                                    goat2_secret_redaction::redact_text(&subject.label)
                                        != subject.label
                                }) {
                                    call.subject = None;
                                }
                                if call.error_code.as_ref().is_some_and(|code| {
                                    goat2_secret_redaction::redact_text(code) != *code
                                }) {
                                    call.error_code = None;
                                }
                            }
                        }
                        meta.screen_run = goat2_contracts::sanitize_screen_run_meta(sr);
                        *tool_summary = meta
                            .screen_run
                            .as_ref()
                            .and_then(goat2_contracts::format_screen_run_summary);
                        if meta.screen_run.is_none() {
                            drop_empty_meta = true;
                        }
                    } else if let Some(summary) = tool_summary.as_deref()
                        && goat2_secret_redaction::redact_text(summary) != summary
                    {
                        *tool_summary = None;
                    }
                    ensure_compact_output_writable(meta);
                } else if let Some(summary) = tool_summary.as_deref()
                    && goat2_secret_redaction::redact_text(summary) != summary
                {
                    *tool_summary = None;
                }
                if drop_empty_meta {
                    *output_meta = None;
                }
                if let Some(summary) = tool_summary.as_deref()
                    && goat2_secret_redaction::redact_text(summary) != summary
                {
                    *tool_summary = None;
                }
            } else {
                if let Some(title) = item.title.as_mut() {
                    redact_string(title);
                }
                if let Some(summary) = tool_summary.as_mut() {
                    redact_string(summary);
                }
                if let Some(meta) = output_meta.as_deref_mut() {
                    if let Some(calls) = meta.inner_calls.as_mut() {
                        for call in calls.iter_mut() {
                            if let Some(args) = call.args_summary.as_mut() {
                                redact_string(args);
                            }
                            if let Some(sum) = call.summary.as_mut() {
                                redact_string(sum);
                            }
                        }
                    }
                    if let Some(sr) = meta.screen_run.as_mut() {
                        if let Some(title) = sr.title.as_deref()
                            && goat2_secret_redaction::redact_text(title) != title
                        {
                            sr.title = None;
                        }
                        if let Some(targets) = sr.targets.as_mut() {
                            targets.retain(|t| {
                                goat2_secret_redaction::redact_text(&t.label) == t.label
                                    && t.bundle_id
                                        .as_deref()
                                        .is_none_or(|b| goat2_secret_redaction::redact_text(b) == b)
                            });
                            if targets.is_empty() {
                                sr.targets = None;
                            }
                        }
                        if let Some(calls) = sr.calls.as_mut() {
                            for call in calls {
                                if call.subject.as_ref().is_some_and(|subject| {
                                    goat2_secret_redaction::redact_text(&subject.label)
                                        != subject.label
                                }) {
                                    call.subject = None;
                                }
                                if call.error_code.as_ref().is_some_and(|code| {
                                    goat2_secret_redaction::redact_text(code) != *code
                                }) {
                                    call.error_code = None;
                                }
                            }
                        }
                        meta.screen_run = goat2_contracts::sanitize_screen_run_meta(sr);
                    }
                    ensure_compact_output_writable(meta);
                }
            }
        }
        TurnItemBody::FileChange { diff_str, .. } => {
            if let Some(title) = item.title.as_mut() {
                redact_string(title);
            }
            if let Some(diff_str) = diff_str.as_mut() {
                *diff_str = scrub_unified_patch_with(diff_str, goat2_secret_redaction::redact_text);
            }
        }
        _ => {
            if let Some(title) = item.title.as_mut() {
                redact_string(title);
            }
        }
    }
}

/// Replace a tool item's output with its sealed form, so the costly part (the whole output through
/// the rules) runs before any lock: callers seal before they append, and [prepare_item], which
/// seals again under the thread's lock, then reads at most [TOOL_OUTPUT_BLOB_MAX_BYTES] and
/// changes nothing. The output is moved out and sealed, never copied first; one not kept
/// ([TOOL_OUTPUT_READ_MAX_BYTES]) is removed here (`outputOmitted: true`).
pub fn seal_tool_output(body: &mut TurnItemBody) {
    match body {
        TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        } if output.as_ref().is_some_and(|o| !o.is_empty()) => {
            let original = output.take().expect("checked above");
            *output = seal_command_output(&original);
            drop(original);
            if output.is_none() {
                *output_omitted = Some(true);
            }
        }
        TurnItemBody::DynamicTool {
            output,
            output_omitted,
            ..
        } if output.as_ref().is_some_and(|o| !o.is_null()) => {
            *output = output.take().and_then(seal_dynamic_value);
            if output.is_none() {
                *output_omitted = Some(true);
            }
        }
        TurnItemBody::FileChange {
            patch,
            patch_omitted,
            ..
        } if patch.as_ref().is_some_and(|p| !p.is_empty()) => {
            let original = patch.take().expect("checked above");
            *patch = seal_file_change_patch(&original);
            drop(original);
            if patch.is_none() {
                *patch_omitted = Some(true);
            }
        }
        _ => {}
    }
}

fn redact_string(s: &mut String) {
    *s = goat2_secret_redaction::redact_text(s);
}

fn redact_value(value: &mut Value) {
    match value {
        Value::String(s) => redact_string(s),
        Value::Array(items) => items.iter_mut().for_each(redact_value),
        Value::Object(map) => {
            for (mut key, mut v) in std::mem::take(map) {
                if goat2_secret_redaction::is_secret_name(&key) && !v.is_null() {
                    v = Value::from(goat2_secret_redaction::replacement());
                } else {
                    redact_value(&mut v);
                }
                redact_string(&mut key);
                insert_apart(map, key, v);
            }
        }
        _ => {}
    }
}

/// [redact_value] into a new value, the original left as it is.
fn redacted_copy(value: &Value) -> Value {
    match value {
        Value::String(s) => Value::String(goat2_secret_redaction::redact_text(s)),
        Value::Array(items) => Value::Array(items.iter().map(redacted_copy).collect()),
        Value::Object(source) => {
            let mut map = serde_json::Map::new();
            for (key, v) in source {
                let v = if goat2_secret_redaction::is_secret_name(key) && !v.is_null() {
                    Value::from(goat2_secret_redaction::replacement())
                } else {
                    redacted_copy(v)
                };
                insert_apart(&mut map, goat2_secret_redaction::redact_text(key), v);
            }
            Value::Object(map)
        }
        other => other.clone(),
    }
}

/// Two keys redacted alike stay two entries (as the Codex driver's insert_apart).
fn insert_apart(map: &mut serde_json::Map<String, Value>, key: String, value: Value) {
    let key = if map.contains_key(&key) {
        (2..)
            .map(|n| format!("{key} {n}"))
            .find(|k| !map.contains_key(k))
            .expect("a free key")
    } else {
        key
    };
    map.insert(key, value);
}

/// Write a new blob file under `<thread>/blobs/` (exclusive create, synced) and return its ref.
pub fn write_blob(
    thread_dir: &Path,
    name_hint: &str,
    bytes: &[u8],
    fsync: bool,
) -> Result<BlobRef> {
    let dir = thread_dir.join(BLOB_DIR);
    if !dir.exists() {
        fs::create_dir(&dir)?;
        if fsync {
            sync_dir(thread_dir)?;
        }
    }
    let name = format!("{}-{}.txt", sanitize_name(name_hint), random_hex(8));
    let path = dir.join(&name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(bytes)?;
    if fsync {
        file.sync_all()?;
        sync_dir(&dir)?;
    }
    Ok(BlobRef {
        path: format!("{BLOB_DIR}/{name}"),
        size_bytes: bytes.len() as u64,
    })
}

fn valid_blob_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Read a blob by its `BlobRef.path` (`blobs/<name>`). The blobs directory and the file are opened
/// without following symlinks.
pub fn read_blob(thread_dir: &Path, blob_path: &str) -> Result<Vec<u8>> {
    let mut file = open_blob(thread_dir, blob_path)?;
    let mut out = Vec::new();
    file.read_to_end(&mut out)?;
    Ok(out)
}

fn open_blob(thread_dir: &Path, blob_path: &str) -> Result<File> {
    let name = blob_path
        .strip_prefix("blobs/")
        .filter(|n| valid_blob_name(n))
        .ok_or_else(|| StoreError::InvalidBlobPath(blob_path.to_owned()))?;
    let file = open_no_follow(&thread_dir.join(BLOB_DIR), name, blob_path)?;
    if !file.metadata()?.is_file() {
        return Err(StoreError::InvalidBlobPath(blob_path.to_owned()));
    }
    Ok(file)
}

/// Read at most `max_bytes` plus one detection byte and check the recorded length.
pub fn read_blob_bounded(thread_dir: &Path, blob: &BlobRef, max_bytes: usize) -> Result<Vec<u8>> {
    let file = open_blob(thread_dir, &blob.path)?;
    read_bounded(file, blob, max_bytes)
}

fn read_bounded(mut reader: impl Read, blob: &BlobRef, max_bytes: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let remaining = max_bytes - out.len();
        let request = buffer.len().min(remaining.saturating_add(1));
        let count = reader.read(&mut buffer[..request])?;
        if count == 0 {
            break;
        }
        if count > remaining {
            return Err(StoreError::PayloadTooLarge(format!(
                "blob {} exceeds {max_bytes} bytes",
                blob.path
            )));
        }
        out.extend_from_slice(&buffer[..count]);
    }
    if out.len() as u64 != blob.size_bytes {
        return Err(StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "blob {} has length {}, expected {}",
                blob.path,
                out.len(),
                blob.size_bytes
            ),
        )));
    }
    Ok(out)
}

#[cfg(unix)]
fn open_no_follow(dir: &Path, name: &str, shown: &str) -> Result<File> {
    use std::ffi::CString;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let refuse = |err: std::io::Error| -> StoreError {
        match err.raw_os_error() {
            Some(libc::ELOOP) | Some(libc::ENOTDIR) => {
                StoreError::InvalidBlobPath(shown.to_owned())
            }
            _ => StoreError::Io(err),
        }
    };
    let c_dir = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| StoreError::InvalidBlobPath(shown.to_owned()))?;
    let c_name = CString::new(name).map_err(|_| StoreError::InvalidBlobPath(shown.to_owned()))?;
    // SAFETY: c_dir is a valid NUL-terminated path; the returned descriptor is owned below.
    let dir_fd = unsafe {
        libc::open(
            c_dir.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if dir_fd < 0 {
        return Err(refuse(std::io::Error::last_os_error()));
    }
    // SAFETY: dir_fd is a fresh descriptor we own.
    let dir_fd = unsafe { OwnedFd::from_raw_fd(dir_fd) };
    use std::os::fd::AsRawFd;
    // SAFETY: dir_fd is open; c_name is a single path component (validated above).
    let fd = unsafe {
        libc::openat(
            dir_fd.as_raw_fd(),
            c_name.as_ptr(),
            libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Err(refuse(std::io::Error::last_os_error()));
    }
    // SAFETY: fd is a fresh descriptor we own.
    Ok(unsafe { File::from_raw_fd(fd) })
}

#[cfg(not(unix))]
fn open_no_follow(dir: &Path, name: &str, shown: &str) -> Result<File> {
    if fs::symlink_metadata(dir)?.file_type().is_symlink() {
        return Err(StoreError::InvalidBlobPath(shown.to_owned()));
    }
    let path = dir.join(name);
    if fs::symlink_metadata(&path)?.file_type().is_symlink() {
        return Err(StoreError::InvalidBlobPath(shown.to_owned()));
    }
    Ok(File::open(path)?)
}

#[cfg(test)]
mod bounded_tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn oversized_stream_consumes_only_limit_plus_one() {
        let mut input = Cursor::new(vec![0; 100_000]);
        let blob = BlobRef {
            path: "blobs/test.txt".into(),
            size_bytes: 1,
        };
        assert!(matches!(
            read_bounded(&mut input, &blob, 32),
            Err(StoreError::PayloadTooLarge(_))
        ));
        assert_eq!(input.position(), 33);
    }
}
#[cfg(test)]
mod seal_tests {
    use super::*;
    use serde_json::json;

    /// Review r2 P0: a quoted secret whose closing quote is megabytes away is still redacted, at
    /// the kept end of a command and the kept start of a dynamic tool (an 8 MiB partial read kept
    /// both).
    #[test]
    fn a_secret_far_from_its_closing_quote_is_redacted() {
        let filler = "a".repeat(9 * 1024 * 1024);
        let command = format!("\"password\":\"{filler}TAILSECRET\"}}\nexit 1\n");
        let kept = seal_command_output(&command).unwrap();
        assert!(!kept.contains("TAILSECRET") && kept.ends_with("exit 1\n"));
        let dynamic = Value::String(format!("{{\"password\":\"HEADSECRET{filler}\"}}"));
        let kept = seal_dynamic_output(dynamic).unwrap();
        assert!(!kept.contains("HEADSECRET"), "{}", &kept[..40]);
    }

    /// Over the read bound nothing is kept: no text the rules did not read reaches a blob.
    #[test]
    fn an_output_over_the_read_bound_is_not_kept() {
        let huge = "a".repeat(TOOL_OUTPUT_READ_MAX_BYTES + 1);
        assert_eq!(seal_command_output(&huge), None);
        assert_eq!(seal_dynamic_output(json!({"out": huge})), None);
        let mut body = TurnItemBody::CommandExecution {
            input: "cat".into(),
            command_actions: None,
            output: Some(huge),
            output_omitted: None,
            output_indicates_failure: None,
            exit_code: None,
        };
        seal_tool_output(&mut body);
        assert!(matches!(
            body,
            TurnItemBody::CommandExecution {
                output: None,
                output_omitted: Some(true),
                ..
            }
        ));
        let at_bound = "a ".repeat(TOOL_OUTPUT_READ_MAX_BYTES / 4);
        assert!(seal_command_output(&at_bound).is_some());
    }

    /// A command keeps its end (v1 CommandOutputHub): the marker first and inside the cap, the tail
    /// from a line start, on a character boundary; resealing changes nothing.
    #[test]
    fn a_long_command_keeps_its_end() {
        let lines: String = (0..60_000).map(|n| format!("line {n} 가😀\n")).collect();
        let sealed = seal_command_output(&lines).unwrap();
        assert!(
            sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES,
            "{}",
            sealed.len()
        );
        assert!(sealed.len() > TOOL_OUTPUT_BLOB_MAX_BYTES - LINE_START_BYTES - 64);
        let tail = sealed.strip_prefix(TOOL_OUTPUT_EARLIER_MARKER).unwrap();
        assert!(lines.ends_with(tail) && tail.starts_with("line "));
        assert!(lines[..lines.len() - tail.len()].ends_with('\n'));
        assert_eq!(seal_command_output(&sealed).unwrap(), sealed);
        // One long line: cut on a character boundary.
        let long = "가".repeat(200_000);
        let sealed = seal_command_output(&long).unwrap();
        let tail = sealed.strip_prefix(TOOL_OUTPUT_EARLIER_MARKER).unwrap();
        assert!(
            sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES
                && sealed.len() > TOOL_OUTPUT_BLOB_MAX_BYTES - 4
        );
        assert!(tail.chars().all(|c| c == '가'));
        assert_eq!(seal_command_output(&sealed).unwrap(), sealed);
    }

    /// Engines that keep a command's end (Codex: this marker; ACP: its own) hand the store a tail
    /// of at most 256 KiB, which stays as it is; one over the cap (a tail plus a marker) is cut
    /// again to its end, with one marker.
    #[test]
    fn an_engine_kept_tail_keeps_its_end() {
        let body = |n: usize| -> String {
            (0..)
                .map(|i| format!("row {i}\n"))
                .take_while({
                    let mut len = 0;
                    move |l: &String| {
                        len += l.len();
                        len <= n
                    }
                })
                .collect()
        };
        let codex = format!(
            "{TOOL_OUTPUT_EARLIER_MARKER}{}",
            body(TOOL_OUTPUT_BLOB_MAX_BYTES - TOOL_OUTPUT_EARLIER_MARKER.len())
        );
        assert_eq!(seal_command_output(&codex).unwrap(), codex);
        let acp_marker = "[Earlier output truncated]\n\n";
        let acp = format!(
            "{acp_marker}{}",
            body(TOOL_OUTPUT_BLOB_MAX_BYTES - acp_marker.len())
        );
        assert_eq!(seal_command_output(&acp).unwrap(), acp);
        let over = format!("{acp_marker}{}", body(TOOL_OUTPUT_BLOB_MAX_BYTES));
        let sealed = seal_command_output(&over).unwrap();
        assert!(sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES);
        let tail = sealed.strip_prefix(TOOL_OUTPUT_EARLIER_MARKER).unwrap();
        assert!(over.ends_with(tail) && !tail.contains(acp_marker));
    }

    #[test]
    fn sealing_a_sealed_output_changes_nothing() {
        for output in [
            "short Authorization: Bearer abc.def.ghi".to_owned(),
            "x".repeat(TOOL_OUTPUT_BLOB_MAX_BYTES + 10),
            "y ".repeat(4 * 1024 * 1024),
        ] {
            let once = seal_command_output(&output).unwrap();
            assert!(once.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES);
            assert_eq!(seal_command_output(&once).unwrap(), once);
        }
        for output in [
            json!({"token": "a", "Authorization": "b", "list": ["Bearer abcdefgh12345678"]}),
            json!({"big": "\"".repeat(TOOL_OUTPUT_BLOB_MAX_BYTES)}),
            json!(["z".repeat(300_000)]),
        ] {
            let once = seal_dynamic_output(output).unwrap();
            assert!(once.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES, "{}", once.len());
            let parsed: Value = serde_json::from_str(&once).unwrap();
            assert_eq!(seal_dynamic_output(parsed).unwrap(), once);
        }
    }

    /// Lane A review P1: a cut start made only of characters JSON escapes (two bytes for a quote or
    /// a backslash, six for a control character) still fits, parses and seals again unchanged.
    #[test]
    fn a_cut_of_escaped_characters_fits_and_parses() {
        for unit in ["\"", "\\", "\u{1}"] {
            let output = Value::String(unit.repeat(300_000));
            let mut body = TurnItemBody::DynamicTool {
                tool_name: None,
                input: Value::Null,
                output: Some(output.clone()),
                output_omitted: None,
                tool_summary: None,
                output_meta: None,
            };
            seal_tool_output(&mut body);
            let sealed = seal_dynamic_output(output).unwrap();
            assert!(
                sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES,
                "{unit:?} {}",
                sealed.len()
            );
            assert!(
                sealed.len() > TOOL_OUTPUT_BLOB_MAX_BYTES - 16,
                "{unit:?} {}",
                sealed.len()
            );
            let Value::String(cut) = serde_json::from_str(&sealed).unwrap() else {
                panic!("{unit:?}: a cut output is a JSON string")
            };
            assert!(cut.ends_with(TOOL_OUTPUT_TRUNCATED_MARKER), "{unit:?}");
            let TurnItemBody::DynamicTool {
                output: Some(Value::String(pre)),
                ..
            } = &body
            else {
                panic!("{unit:?}: sealed in place")
            };
            assert_eq!(pre, &cut, "{unit:?}");
            assert_eq!(
                seal_dynamic_output(Value::String(cut)).unwrap(),
                sealed,
                "{unit:?}"
            );
        }
    }

    /// Seeded property check of the cut at the cap: runs of plain, multi-byte and escaped characters
    /// whose escaped width lands within a few characters of the cap (where a miscount shows) always
    /// give a JSON string within the cap that parses to a start of the text plus the marker.
    #[test]
    fn the_cut_fits_for_any_text_near_the_cap() {
        const UNITS: [&str; 9] = [
            "a", "\"", "\\", "\n", "\u{1}", "\u{1f}", "가", "😀", "\u{7f}",
        ];
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let budget = TOOL_OUTPUT_BLOB_MAX_BYTES - 2 - escaped_width(TOOL_OUTPUT_TRUNCATED_MARKER);
        for case in 0..60 {
            let single = case % 3 == 0;
            let first = UNITS[next() as usize % UNITS.len()];
            // Escaped width from 12 under the budget to 12 over it.
            let target = budget - 12 + next() as usize % 25;
            let mut text = String::new();
            let mut width = 0;
            while width < target {
                let unit = if single {
                    first
                } else {
                    UNITS[next() as usize % UNITS.len()]
                };
                text.push_str(unit);
                width += escaped_width(unit);
            }
            let out = cut_as_json_string(&text);
            assert!(
                out.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES,
                "case {case}: {}",
                out.len()
            );
            assert!(
                out.len() + 6 > TOOL_OUTPUT_BLOB_MAX_BYTES || width <= budget,
                "case {case}: {}",
                out.len()
            );
            let Value::String(cut) = serde_json::from_str(&out).unwrap() else {
                panic!("case {case}: not a JSON string")
            };
            let start = cut
                .strip_suffix(TOOL_OUTPUT_TRUNCATED_MARKER)
                .expect("marker");
            assert!(text.starts_with(start), "case {case}");
        }
    }

    /// A string output is cut as text, not as its JSON (no added quotes or escapes; v1 cut a
    /// string directly).
    #[test]
    fn a_long_string_output_is_cut_as_text() {
        let text = "say \"hi\"\n".repeat(40_000);
        let Value::String(cut) =
            serde_json::from_str(&seal_dynamic_output(Value::String(text.clone())).unwrap())
                .unwrap()
        else {
            panic!("a string")
        };
        let start = cut.strip_suffix(TOOL_OUTPUT_TRUNCATED_MARKER).unwrap();
        assert!(start.starts_with("say \"hi\"\nsay") && text.starts_with(start));
    }

    #[test]
    fn prepare_item_scrubs_code_run_and_fail_closes_screen_run_metadata() {
        use goat2_contracts::{
            CodeRunInnerCall, CompactToolOutput, ScreenRunMeta, ScreenTargetLabel, TurnItemStatus,
        };
        let mut code_item = ItemCompleted {
            run_id: "run-1".into(),
            item: TurnItem {
                id: "item-code".into(),
                thread_id: "thr-1".into(),
                run_id: Some("run-1".into()),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 1,
                status: TurnItemStatus::Completed,
                title: Some("Fetch Bearer abcdefgh12345678".into()),
                started_at: None,
                completed_at: None,
                updated_at: "2026-12-02T00:00:00Z".into(),
                body: TurnItemBody::DynamicTool {
                    tool_name: Some("goat_run".into()),
                    input: json!({}),
                    output: None,
                    output_omitted: Some(true),
                    tool_summary: Some("Fetch Bearer abcdefgh12345678 · 1 call".into()),
                    output_meta: Some(Box::new(CompactToolOutput {
                        inner_calls: Some(vec![CodeRunInnerCall {
                            path: "thread.read".into(),
                            args_summary: Some("{\"auth\":\"Bearer abcdefgh12345678\"}".into()),
                            status: "completed".into(),
                            duration_ms: Some(10u64.into()),
                            summary: Some("Bearer abcdefgh12345678".into()),
                            error_code: None,
                            parallel: None,
                            extra: Default::default(),
                        }]),
                        inner_calls_total: Some(1u64.into()),
                        ..Default::default()
                    })),
                },
            },
            engine_locator: None,
            blob: None,
        };
        prepare_item(&mut code_item).unwrap();
        assert!(
            !code_item
                .item
                .title
                .as_deref()
                .unwrap()
                .contains("abcdefgh12345678")
        );
        let TurnItemBody::DynamicTool {
            tool_summary,
            output_meta,
            ..
        } = &code_item.item.body
        else {
            panic!("expected DynamicTool");
        };
        assert!(
            !tool_summary
                .as_deref()
                .unwrap()
                .contains("abcdefgh12345678")
        );
        let call = &output_meta
            .as_deref()
            .unwrap()
            .inner_calls
            .as_ref()
            .unwrap()[0];
        assert!(
            !call
                .args_summary
                .as_deref()
                .unwrap()
                .contains("abcdefgh12345678")
        );
        assert!(
            !call
                .summary
                .as_deref()
                .unwrap()
                .contains("abcdefgh12345678")
        );

        let mut screen_item = ItemCompleted {
            run_id: "run-1".into(),
            item: TurnItem {
                id: "item-screen".into(),
                thread_id: "thr-1".into(),
                run_id: Some("run-1".into()),
                provider_thread_id: None,
                provider_turn_id: None,
                native_item_ref: None,
                parent_item_id: None,
                ordinal: 2,
                status: TurnItemStatus::Completed,
                title: Some("Login Bearer abcdefgh12345678".into()),
                started_at: None,
                completed_at: None,
                updated_at: "2026-12-02T00:00:00Z".into(),
                body: TurnItemBody::DynamicTool {
                    tool_name: Some("goat_screen_run".into()),
                    input: Value::Null,
                    output: None,
                    output_omitted: None,
                    tool_summary: None,
                    output_meta: Some(Box::new(CompactToolOutput {
                        screen_run: Some(ScreenRunMeta {
                            cell_id: Some("cell_1".into()),
                            title: Some("Login Bearer abcdefgh12345678".into()),
                            status: Some("completed".into()),
                            action: Some("open".into()),
                            action_count: Some(2u64.into()),
                            duration_ms: Some(50u64.into()),
                            steps: Some(vec!["openTab".into(), "observe".into()]),
                            targets: Some(vec![
                                ScreenTargetLabel {
                                    kind: "tab".into(),
                                    label: "Bearer abcdefgh12345678".into(),
                                    bundle_id: None,
                                    tab_id: None,
                                    icon_hash: None,
                                    extra: Default::default(),
                                },
                                ScreenTargetLabel {
                                    kind: "tab".into(),
                                    label: "example.com".into(),
                                    bundle_id: None,
                                    tab_id: None,
                                    icon_hash: None,
                                    extra: Default::default(),
                                },
                            ]),
                            error_code: None,
                            calls: None,
                            extra: Default::default(),
                        }),
                        ..Default::default()
                    })),
                },
            },
            engine_locator: None,
            blob: None,
        };
        prepare_item(&mut screen_item).unwrap();
        assert_eq!(screen_item.item.title.as_deref(), Some("Screen tool"));
        let TurnItemBody::DynamicTool {
            tool_summary,
            output_meta,
            ..
        } = &screen_item.item.body
        else {
            panic!("expected DynamicTool");
        };
        let sr = output_meta
            .as_deref()
            .and_then(|m| m.screen_run.as_ref())
            .expect("screen_run kept with safe fields");
        assert_eq!(sr.title, None);
        let targets = sr.targets.as_ref().expect("clean target preserved");
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].label, "example.com");
        assert!(
            tool_summary
                .as_deref()
                .is_some_and(|s| s.contains("example.com") && !s.contains("abcdefgh12345678"))
        );
    }

    #[test]
    fn fit_value_keeps_persisted_image_refs_when_mixed_output_exceeds_cap() {
        let huge_text = format!(
            "Authorization: Bearer super-secret-tok-123\n{}",
            "x".repeat(TOOL_OUTPUT_BLOB_MAX_BYTES + 4096)
        );
        let value = serde_json::json!([
            {"type": "image", "mimeType": "image/png", "attachmentId": "timg_keep1", "sizeBytes": 1234},
            {"type": "text", "text": huge_text}
        ]);
        let sealed = seal_dynamic_output(value).expect("sealed");
        assert!(
            sealed.len() <= TOOL_OUTPUT_BLOB_MAX_BYTES,
            "sealed len {} exceeded cap",
            sealed.len()
        );
        assert!(!sealed.contains("super-secret-tok-123"));
        let parsed: Value = serde_json::from_str(&sealed).expect("valid JSON");
        let blocks = parsed.as_array().expect("array preserved");
        assert_eq!(blocks[0]["type"], "image");
        assert_eq!(blocks[0]["mimeType"], "image/png");
        assert_eq!(blocks[0]["attachmentId"], "timg_keep1");
        assert_eq!(blocks[1]["type"], "text");
        assert!(
            blocks[1]["text"]
                .as_str()
                .unwrap()
                .ends_with(TOOL_OUTPUT_TRUNCATED_MARKER)
        );
    }
}
