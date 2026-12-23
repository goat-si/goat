//! The conversation a fork took over from the threads before it (`InheritedHistory`, goat2-contracts).
//!
//! It stays apart from the fork's own lines: each thread counts its lines from 1. Segments are ordered oldest first, and
//! the host sends the newest part first, so older parts go in front.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

const PENDING: &str = "pending";

/// The parts loaded so far and where the next older one starts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InheritedPages {
    /// `pending`, `resolved` or `incomplete`.
    pub status: String,
    pub segments: Vec<Value>,
    /// The host's cursor for the next older part, kept as it came.
    pub next_cursor: Option<Value>,
    pub rest: Map<String, Value>,
}

impl InheritedPages {
    pub fn from_json(value: Value) -> Option<Self> {
        let Value::Object(mut fields) = value else {
            return None;
        };
        let next_cursor = fields.remove("nextCursor").filter(Value::is_object);
        let segments = match fields.remove("segments") {
            Some(Value::Array(segments)) => segments,
            _ => Vec::new(),
        };
        let status = match fields.remove("status") {
            Some(Value::String(status)) => status,
            _ if next_cursor.is_some() => PENDING.to_owned(),
            _ => "resolved".to_owned(),
        };
        Some(InheritedPages {
            status,
            segments,
            next_cursor,
            rest: fields,
        })
    }

    pub fn into_json(self) -> Value {
        let mut fields = self.rest;
        fields.insert("status".into(), self.status.into());
        fields.insert("segments".into(), self.segments.into());
        if let Some(cursor) = self.next_cursor {
            fields.insert("nextCursor".into(), cursor);
        }
        Value::Object(fields)
    }

    /// Whether the host has a part that is not loaded yet.
    pub fn has_more(&self) -> bool {
        self.next_cursor.is_some() || self.status == PENDING
    }
}

/// Which part of which thread a segment is.
fn segment_key(segment: &Value) -> (Option<&str>, Option<&str>, Option<u64>) {
    (
        segment["threadId"].as_str(),
        segment["epoch"].as_str(),
        segment["through"].as_u64(),
    )
}

fn has_all(held: &[Value], segments: &[Value]) -> bool {
    segments
        .iter()
        .all(|new| held.iter().any(|old| segment_key(old) == segment_key(new)))
}

/// Joins what a newest page says about inherited history with what is held. The host sends the newest part again each
/// time: older parts that are loaded stay, and so does the place to continue from.
pub fn join_newest_inherited(
    held: Option<InheritedPages>,
    incoming: Option<InheritedPages>,
) -> Option<InheritedPages> {
    match (held, incoming) {
        (Some(held), Some(incoming)) => {
            let is_known = has_all(&held.segments, &incoming.segments);
            Some(if is_known && !held.segments.is_empty() {
                held
            } else {
                incoming
            })
        }
        (held, incoming) => incoming.or(held),
    }
}

/// Puts an older part in front of the held ones. It also says where to go on. `None` for `older` means the request did not
/// ask for inherited history.
///
/// A held part that came again with other lines goes, and so does everything before it: the new cursor continues before the
/// part as it is now, so the host sends the rest again.
pub fn join_older_inherited(
    held: Option<InheritedPages>,
    older: Option<InheritedPages>,
) -> Option<InheritedPages> {
    let Some(mut older) = older else {
        return held;
    };
    if let Some(mut held) = held {
        let is_outdated = |segment: &Value| {
            let is_again = |new: &Value| segment_key(new) == segment_key(segment) && new != segment;
            older.segments.iter().any(is_again)
        };
        if let Some(last) = held.segments.iter().rposition(is_outdated) {
            held.segments.drain(..=last);
        }
        let new = |segment: &Value| !has_all(&held.segments, std::slice::from_ref(segment));
        older.segments.retain(new);
        older.segments.extend(held.segments);
    }
    Some(older)
}

/// The history as a screen may show it. A request that was still open where the fork was made belongs to the other thread:
/// nobody can answer it here, so its lines are left out. Answered requests stay. Pass every loaded part, because the answer
/// can be in a newer one than the request.
pub fn without_open_requests(mut inherited: InheritedPages) -> InheritedPages {
    let mut answered = HashSet::new();
    let mut id_by_item = HashMap::new();
    for segment in &inherited.segments {
        let thread = segment["threadId"].as_str().unwrap_or_default();
        for line in LINE_KEYS
            .iter()
            .filter_map(|key| segment[key].as_array())
            .flatten()
        {
            let Some(id) = line["requestId"].as_str() else {
                continue;
            };
            let id = (thread.to_owned(), id.to_owned());
            match line["type"].as_str() {
                Some("request.resolved") => {
                    answered.insert(id);
                }
                Some("request.opened") => {
                    if let Some(item) = line["itemId"].as_str().or(line["item"]["id"].as_str()) {
                        id_by_item.insert(item_key(thread, line, item), id);
                    }
                }
                _ => {}
            }
        }
    }
    for segment in &mut inherited.segments {
        let thread = segment["threadId"].as_str().unwrap_or_default().to_owned();
        for key in LINE_KEYS {
            let Some(lines) = segment.get_mut(key).and_then(Value::as_array_mut) else {
                continue;
            };
            lines.retain(|line| {
                let id = match line["type"].as_str() {
                    Some("request.opened") => line["requestId"]
                        .as_str()
                        .map(|id| (thread.clone(), id.to_owned())),
                    Some("item.completed") if is_request_item(&line["item"]) => line["item"]["id"]
                        .as_str()
                        .and_then(|item| id_by_item.get(&item_key(&thread, line, item)))
                        .cloned(),
                    _ => return true,
                };
                // Without its opening line nobody can tell whether a request was answered.
                id.is_some_and(|id| answered.contains(&id))
            });
        }
    }
    inherited
}

const LINE_KEYS: [&str; 2] = ["contextLines", "lines"];

fn is_request_item(item: &Value) -> bool {
    matches!(
        item["type"].as_str(),
        Some("approval_request" | "user_input_request")
    )
}

/// An item id is unique within its run.
fn item_key(thread: &str, line: &Value, item: &str) -> (String, Option<String>, String) {
    let run = line["runId"].as_str().map(str::to_owned);
    (thread.to_owned(), run, item.to_owned())
}
