//! Cursor's file diffs as the shared driver reads them.
//!
//! cursor-agent splits a unified diff into an old and a new text by each line's first character and
//! does not skip the two file header lines (`src/acp/tool-call-presentation.ts`, checked on
//! 2026.12.23): a new file arrives as `oldText: "-- /dev/null"` with `++ b/<path>` as the first line of its
//! text. It also reports an edit whose earlier content it does not know with `oldText: null`, which in
//! ACP means that the file is new.
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

/// Most edit calls remembered at once.
const MAX_CALLS: usize = 1024;

/// The calls of a session's process that Cursor said are edits: an update that brings the diff
/// names no kind.
#[derive(Debug, Default)]
pub struct EditCalls(Mutex<VecDeque<(String, String)>>);

impl EditCalls {
    /// Normalize the diffs of one `session/update`.
    pub fn normalize(&self, params: &mut Value) {
        let session = params["sessionId"].as_str().unwrap_or_default().to_owned();
        let Some(update) = params.get_mut("update").and_then(Value::as_object_mut) else {
            return;
        };
        if !matches!(
            update.get("sessionUpdate").and_then(Value::as_str),
            Some("tool_call" | "tool_call_update")
        ) {
            return;
        }
        let call = update
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let kind = update.get("kind").and_then(Value::as_str);
        let edit = self.is_edit(session, call, kind);
        for entry in update
            .get_mut("content")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            if entry.get("type").and_then(Value::as_str) == Some("diff") {
                normalize_entry(entry, edit);
            }
        }
    }

    fn is_edit(&self, session: String, call: String, kind: Option<&str>) -> bool {
        let mut calls = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (session, call);
        let known = calls.contains(&key);
        match kind {
            Some("edit") if !known => {
                if calls.len() >= MAX_CALLS {
                    calls.pop_front();
                }
                calls.push_back(key);
                true
            }
            Some(kind) => kind == "edit",
            None => known,
        }
    }
}

/// The path of a header line (`-- a/<path>` or `++ b/<path>`), and the text after that line.
fn header<'a>(text: &'a str, marker: &str) -> Option<(&'a str, &'a str)> {
    let rest = text.strip_prefix(marker)?;
    Some(rest.split_once('\n').unwrap_or((rest, "")))
}

fn normalize_entry(entry: &mut Value, edit: bool) {
    let field = |name: &str| entry.get(name).and_then(Value::as_str);
    let (old, new) = (field("oldText"), field("newText").unwrap_or_default());
    match old {
        Some(old) if old.trim_end() == "-- /dev/null" => {
            let text = header(new, "++ b/").map(|(_, text)| text.to_owned());
            entry["oldText"] = Value::Null;
            if let Some(text) = text {
                entry["newText"] = text.into();
            }
        }
        Some(old) => {
            // Both headers with one path: anything else can be the file's own text.
            if let (Some((from, before)), Some((to, after))) =
                (header(old, "-- a/"), header(new, "++ b/"))
                && from == to
            {
                let (before, after) = (before.to_owned(), after.to_owned());
                entry["oldText"] = before.into();
                entry["newText"] = after.into();
            }
        }
        None if edit => entry["oldText"] = "".into(),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn one(old: Value, new: &str, kind: &str) -> (Value, Value) {
        let mut params = json!({"sessionId":"s","update":{"sessionUpdate":"tool_call_update",
            "toolCallId":"t","kind":kind,
            "content":[{"type":"diff","path":"/w/a","oldText":old,"newText":new}]}});
        EditCalls::default().normalize(&mut params);
        let entry = &params["update"]["content"][0];
        (entry["oldText"].clone(), entry["newText"].clone())
    }

    #[test]
    fn header_lines_go_only_when_they_are_headers() {
        let old = json!("-- /dev/null");
        assert_eq!(
            one(old.clone(), "++ b/w/a\nx\ny", "edit"),
            (Value::Null, json!("x\ny"))
        );
        assert_eq!(one(old, "++ b/w/a", "edit"), (Value::Null, json!("")));
        assert_eq!(
            one(json!("-- a/w/a\nold"), "++ b/w/a\nnew", "edit"),
            (json!("old"), json!("new"))
        );
        // The file's own lines look like one header: kept.
        for (old, new) in [
            ("-- a/w/a\nold", "new"),
            ("-- a/x\nold", "++ b/y\nnew"),
            ("-- a comment", "++ b/w/a\nnew"),
        ] {
            assert_eq!(one(json!(old), new, "edit"), (json!(old), json!(new)));
        }
    }

    #[test]
    fn only_an_edit_without_old_text_is_an_edit_of_an_empty_text() {
        assert_eq!(one(Value::Null, "x", "edit").0, json!(""));
        assert_eq!(one(Value::Null, "x", "other").0, Value::Null);
        assert_eq!(one(json!("a"), "b", "edit"), (json!("a"), json!("b")));
    }
}
