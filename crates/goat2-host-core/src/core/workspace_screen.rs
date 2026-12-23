//! Reduces a tool result to ids, states and numbers where it speaks about a thread whose Google
//! Workspace data the reader may not get. Pure: the host says which ids are hidden.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

/// Text under these names never carries what a chat said. Any other text is dropped, so a field
/// added later is left out until someone looks at it.
const PLAIN_TEXT_FIELDS: [&str; 40] = [
    "id",
    "threadId",
    "childThreadId",
    "parentThreadId",
    "taskId",
    "runId",
    "childRunId",
    "activeRunId",
    "inputId",
    "itemId",
    "eventId",
    "boardId",
    "memberId",
    "projectId",
    "nodeId",
    "hostId",
    "host",
    "status",
    "phase",
    "kind",
    "type",
    "state",
    "outcome",
    "view",
    "mode",
    "role",
    "epoch",
    "cursor",
    "nextCursor",
    "createdAt",
    "updatedAt",
    "startedAt",
    "completedAt",
    "lastActivityAt",
    "expiresAt",
    "providerInstanceId",
    "instanceId",
    "driver",
    "model",
    "runtimeMode",
];

/// Every text of `value` that could be an id, split by whether it sits inside a list.
pub(crate) fn ids_in(value: &Value, in_list: bool, found: &mut dyn FnMut(&str, bool)) {
    match value {
        Value::String(text) if text.len() <= 200 && !text.contains(char::is_whitespace) => {
            found(text, in_list);
        }
        Value::Array(items) => items.iter().for_each(|item| ids_in(item, true, found)),
        Value::Object(fields) => fields.values().for_each(|v| ids_in(v, in_list, found)),
        _ => {}
    }
}

/// `value` without lists and without text outside [PLAIN_TEXT_FIELDS].
pub(crate) fn reduced(value: &Value) -> Value {
    let Value::Object(fields) = value else {
        return match value {
            Value::String(_) | Value::Array(_) => Value::Null,
            plain => plain.clone(),
        };
    };
    let kept: Map<String, Value> = fields
        .iter()
        .filter(|(name, value)| match value {
            Value::String(_) => PLAIN_TEXT_FIELDS.contains(&name.as_str()),
            Value::Array(items) => items.is_empty(),
            _ => true,
        })
        .map(|(name, value)| {
            let value = match value {
                Value::Object(_) => reduced(value),
                plain => plain.clone(),
            };
            (name.clone(), value)
        })
        .collect();
    Value::Object(kept)
}

/// Reduces each list entry that names a hidden id and leaves the others as they are.
pub(crate) fn reduce_entries(value: &mut Value, hidden: &BTreeSet<String>) {
    match value {
        Value::Array(items) => {
            for item in items {
                let mut names_hidden = false;
                ids_in(item, true, &mut |id, _| names_hidden |= hidden.contains(id));
                if names_hidden {
                    *item = reduced(item);
                }
            }
        }
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|value| reduce_entries(value, hidden)),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_reduced_result_keeps_ids_and_states_and_no_words() {
        let status = json!({
            "threadId": "thr_1", "status": "idle", "busy": false, "seq": 7, "lines": [],
            "title": "Mail from Ann", "link": "[Mail](goat-thread://v1/thr_1)", "newField": "x",
            "card": {"id": "thr_1", "latestAnswerExcerpt": "Dear Ann"}, "items": ["words"]
        });
        assert_eq!(
            reduced(&status),
            json!({
                "threadId": "thr_1", "status": "idle", "busy": false, "seq": 7, "lines": [],
                "card": {"id": "thr_1"}
            })
        );
        assert_eq!(reduced(&reduced(&status)), reduced(&status));
        assert_eq!(reduced(&json!("words")), Value::Null);
    }

    #[test]
    fn only_entries_that_name_a_hidden_thread_are_reduced() {
        let mut list = json!({"threads": [
            {"id": "thr_1", "title": "Mail"},
            {"id": "thr_2", "title": "Code"},
            {"thread": {"id": "thr_1"}, "snippet": "Dear Ann"}
        ], "hasMore": false});
        reduce_entries(&mut list, &BTreeSet::from(["thr_1".to_owned()]));
        assert_eq!(
            list,
            json!({"threads": [
                {"id": "thr_1"},
                {"id": "thr_2", "title": "Code"},
                {"thread": {"id": "thr_1"}}
            ], "hasMore": false})
        );
    }
}
