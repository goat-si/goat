//! Long tool output: what is shown of it, and the file that keeps the whole.

use goat2_host_kit::output_spill::{
    INLINE_TEXT_BYTES, SavedOutput, head_tail, save, thread_folder,
};
use serde_json::{Value, json};

use super::*;
use crate::mcp::outbound::mcp_result_max_bytes;

impl McpSurface {
    /// What the thread's agent may get in one answer.
    pub(super) fn answer_bytes(&self, thread: &ThreadId) -> usize {
        let engine = self.store().card(thread).map(|card| card.engine);
        let (_, driver, _) = self.provider_registry().grant_facts(engine.as_ref());
        mcp_result_max_bytes(driver.as_deref())
    }

    /// Whether the thread's agent may read this machine's files: a local thread in full access. Any
    /// other agent gets no path.
    pub(super) fn may_read_saved_files(&self, thread: &ThreadId) -> bool {
        !goat2_contracts::is_remote_app_thread(thread)
            && self.store().card(thread).is_some_and(|card| {
                card.engine.runtime_mode == goat2_contracts::RuntimeMode::FullAccess
                    && !card.execution_fence.is_confined()
            })
    }

    /// Saves a redacted copy for an agent that may read this machine's files.
    pub(super) fn mcp_save_long_output(
        &self,
        thread: &ThreadId,
        text: &str,
    ) -> Option<SavedOutput> {
        // A screen cell can return what a code cell of the thread left in a global.
        if !self.may_read_saved_files(thread) || self.mcp_state().has_private_cells(thread) {
            return None;
        }
        let folder = thread_folder(&self.options().data_dir, thread.as_str());
        match save(
            &folder,
            &new_id("output"),
            &McpHost::redact_text(self, text),
        ) {
            Ok(saved) => Some(saved),
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "a long tool output was not saved");
                None
            }
        }
    }
}

/// Records a shortened text: where it is, the whole of it, and the bytes and lines left out.
type Note<'a> = dyn FnMut(&str, &str, Option<(usize, usize)>) + 'a;

/// Shortens a finished screen cell's long texts in place and returns what was left out of each:
/// every string of its value over [INLINE_TEXT_BYTES] or half of the `answer` it goes in, its
/// console, and the page reads the host had already shortened for the cell (`reads`, by observation
/// id). The other half is for JSON escapes and the rest of the cell.
pub(super) fn fit_screen_frame(
    frame: &mut Value,
    reads: Vec<(String, String)>,
    answer: usize,
    redact: &dyn Fn(&str) -> String,
    save: &dyn Fn(&str) -> Option<SavedOutput>,
) -> Vec<Value> {
    let mut cut = Vec::new();
    let mut note = |at: &str, whole: &str, omitted: Option<(usize, usize)>| {
        let mut entry = json!({"at": at, "bytes": whole.len(), "lines": whole.lines().count()});
        if let Some((bytes, lines)) = omitted {
            entry["omittedBytes"] = json!(bytes);
            entry["omittedLines"] = json!(lines);
        }
        if let Some(saved) = save(whole) {
            entry["path"] = json!(saved.path);
        }
        cut.push(entry);
    };
    if let Some(whole) = frame.as_object_mut().and_then(|f| f.remove("consoleAll"))
        && let Some(lines) = whole.as_array()
    {
        let lines: Vec<&str> = lines.iter().filter_map(Value::as_str).collect();
        let part = frame
            .as_object_mut()
            .and_then(|f| f.remove("consoleAllCut"));
        let at = if part.is_some() {
            "console (its first part; later lines were too many to keep)"
        } else {
            "console"
        };
        note(at, &redact(&lines.join("\n")), None);
    }
    if let Some(value) = frame.get_mut("value") {
        for (id, whole) in reads {
            if names(value, &id) {
                note(&format!("observation {id}"), &redact(&whole), None);
            }
        }
        let inline = INLINE_TEXT_BYTES.min(answer / 2);
        shorten(value, "value", inline, redact, &mut note);
    }
    cut
}

/// Whether a value holds this exact string anywhere.
fn names(value: &Value, wanted: &str) -> bool {
    match value {
        Value::String(text) => text == wanted,
        Value::Array(items) => items.iter().any(|v| names(v, wanted)),
        Value::Object(map) => map.values().any(|v| names(v, wanted)),
        _ => false,
    }
}

fn shorten(
    value: &mut Value,
    at: &str,
    inline: usize,
    redact: &dyn Fn(&str) -> String,
    note: &mut Note<'_>,
) {
    match value {
        Value::String(text) if text.len() > inline => {
            let whole = redact(text);
            if let Some(cut) = head_tail(&whole, inline) {
                note(at, &whole, Some((cut.omitted_bytes, cut.omitted_lines)));
                *text = cut.joined();
            } else {
                *text = whole;
            }
        }
        Value::Array(items) => {
            for (n, item) in items.iter_mut().enumerate() {
                shorten(item, &format!("{at}[{n}]"), inline, redact, note);
            }
        }
        Value::Object(map) => {
            for (key, item) in map.iter_mut() {
                shorten(item, &format!("{at}.{key}"), inline, redact, note);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "long_output_tests.rs"]
mod tests;
