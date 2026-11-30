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
/// empty output (`""`, `null`) stays on the line. File patches are dropped (`patchOmitted`).
/// Any other item still over [BLOB_THRESHOLD_BYTES] moves its one main-text field out. These two
/// uses never meet: tool items have no main-text field, so a tool item still over the threshold
/// without its output is refused, as before.
pub fn prepare_item(item: &mut ItemCompleted) -> Result<Option<String>> {
    item.item.redact_screen_tool();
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
        } => {
            if patch.take().is_some() {
                *patch_omitted = Some(true);
            }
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

/// The redacted value as it is when its compact JSON fits the cap, else cut to a string; the flag
/// says whether it cut.
fn fit_value(redacted: Value) -> (Value, bool) {
    if json_fits(&redacted, TOOL_OUTPUT_BLOB_MAX_BYTES) {
        return (redacted, false);
    }
    // A string is cut as text (v1 boundDynamicValue cut a string directly); any other value as
    // its JSON text, of which only the start that can be kept is built.
    let start = match &redacted {
        Value::String(s) => cut_string(s),
        other => cut_string(&json_start(other, TOOL_OUTPUT_BLOB_MAX_BYTES)),
    };
    (Value::String(start), true)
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
            seal_tool_output(&mut done.item.body);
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
}
