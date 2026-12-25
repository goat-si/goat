//! Blobs: item fields over the 64 KB line threshold, tool output, and attachments the host stores.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use goat2_contracts::MESSAGE_PREVIEW_MAX_CHARS;
use goat2_contracts::limits::{
    CARD_TITLE_MAX_CHARS, TOOL_OUTPUT_BLOB_MAX_BYTES, TOOL_OUTPUT_EARLIER_MARKER,
    TOOL_OUTPUT_READ_MAX_BYTES, TOOL_OUTPUT_TRUNCATED_MARKER,
};
use goat2_contracts::tool_output::thread_send_entry;
use serde_json::Value;

mod fit;
mod io;
pub(crate) mod pack;
pub use fit::bound_item;
pub(crate) use fit::fit_event;
#[cfg(test)]
use io::read_bounded;
pub use io::{read_blob, read_blob_bounded, write_blob};
pub(crate) use io::{read_loose, valid_blob_name as is_blob_name};
#[cfg(test)]
mod bounded_tests;
#[cfg(test)]
mod pack_tests;
#[cfg(test)]
mod seal_tests;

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
/// Any other item over the line limit moves its one main-text field out. An item still too large
/// (a long command beside its output, tool arguments, a long list) is cut on its line and kept
/// whole in a second blob ([fit::fit_item], #7241), so no item is refused for its size.
pub(crate) fn prepare_item(item: &mut ItemCompleted) -> Result<ItemBlobs> {
    // The last barrier before the disk: a raw Google Workspace output is never stored.
    strip_google_tool_data(&mut item.item);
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
    let mut blobs = ItemBlobs {
        blob: tool_output,
        full_item: None,
    };
    if encoded_len(item)? <= fit::ITEM_MAX {
        return Ok(blobs);
    }
    if blobs.blob.is_none()
        && let Some(field) = main_text(&mut item.item.body)
        && field.len() > HEAD_BYTES
    {
        let full = std::mem::take(field);
        *field = clamp_bytes(&full, HEAD_BYTES);
        blobs.blob = Some(full);
        if encoded_len(item)? <= fit::ITEM_MAX {
            return Ok(blobs);
        }
    }
    blobs.full_item = Some(fit::fit_item(item)?);
    Ok(blobs)
}

/// What an item's line leaves to blobs: its main text or output, and the whole item when its line
/// was cut.
#[derive(Default)]
pub(crate) struct ItemBlobs {
    pub blob: Option<String>,
    pub full_item: Option<String>,
}

/// The one text of an item that moves to its blob as it is, for the readers of that text.
fn main_text(body: &mut TurnItemBody) -> Option<&mut String> {
    match body {
        TurnItemBody::UserMessage { text, .. }
        | TurnItemBody::AssistantMessage { text, .. }
        | TurnItemBody::Reasoning { text, .. } => Some(text),
        TurnItemBody::ProposedPlan { markdown, .. } => Some(markdown),
        TurnItemBody::FileChange { diff_str, .. } => diff_str.as_mut(),
        TurnItemBody::Subagent { result, .. } => result.as_mut(),
        TurnItemBody::SystemNotice { message, .. } => Some(message),
        TurnItemBody::Compaction { summary, .. } => summary.as_mut(),
        _ => None,
    }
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
            String::from_utf8_lossy(&bytes).into_owned()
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
            strip_google_tool_data(&mut done.item);
            done.item.redact_screen_tool();
            redact_item_metadata(&mut done.item);
            seal_tool_output(&mut done.item.body);
        }
    }
}

fn ensure_compact_output_writable(meta: &mut goat2_contracts::CompactToolOutput) {
    goat2_contracts::tool_output_meta::fit_compact_tool_output(meta);
}

/// A `thread.send` line keeps whom the message reached and a preview of it as one `outputMeta.threads`
/// row, read from the result while the item still carries it ([thread_send_entry]). A result that is
/// already off the line, or a row that is already there, changes nothing.
fn attach_thread_send_target(
    tool_name: Option<&str>,
    input: &Value,
    output: Option<&Value>,
    meta: &mut Option<Box<goat2_contracts::CompactToolOutput>>,
) {
    if meta.as_deref().is_some_and(|m| m.threads.is_some())
        || !goat2_contracts::is_thread_send_tool_call(tool_name, input)
    {
        return;
    }
    if let Some(entry) = output.and_then(thread_send_entry) {
        meta.get_or_insert_default().threads = Some(vec![entry]);
    }
}

/// Secrets leave the labels and the preview of every thread row whole, before each is cut to its
/// length: a cut token can escape the rules.
fn redact_thread_entries(meta: &mut goat2_contracts::CompactToolOutput) {
    let clean = |field: &mut Option<String>, max: usize| {
        *field = field.take().and_then(|text| {
            goat2_contracts::single_line_text(&goat2_secret_redaction::redact_text(&text), max)
        });
    };
    for entry in meta.threads.iter_mut().flatten() {
        clean(&mut entry.title, CARD_TITLE_MAX_CHARS);
        clean(&mut entry.bot_name, CARD_TITLE_MAX_CHARS);
        clean(&mut entry.message_preview, MESSAGE_PREVIEW_MAX_CHARS);
    }
}

/// Scrub secrets from `TurnItem.title`, `DynamicTool.tool_summary`, `output_meta.inner_calls`,
/// the labels and previews in `output_meta.threads`, and `output_meta.screen_run`. `goat_screen_run` is fail-closed: any secret in `screen_run.title`
/// clears the title and resets the row title to `"Screen tool"`, and any secret in a target label
/// drops that target.
fn redact_item_metadata(item: &mut TurnItem) {
    match &mut item.body {
        TurnItemBody::DynamicTool {
            tool_name,
            input,
            tool_summary,
            output_meta,
            output,
            ..
        } => {
            attach_thread_send_target(tool_name.as_deref(), input, output.as_ref(), output_meta);
            if let Some(meta) = output_meta.as_deref_mut() {
                redact_thread_entries(meta);
            }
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
            *output = output
                .take()
                .and_then(|original| seal_command_output(&original));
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
            *patch = patch
                .take()
                .and_then(|original| seal_file_change_patch(&original));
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
        let mut n = 2;
        loop {
            let candidate = format!("{key} {n}");
            if !map.contains_key(&candidate) {
                break candidate;
            }
            n += 1;
        }
    } else {
        key
    };
    map.insert(key, value);
}
