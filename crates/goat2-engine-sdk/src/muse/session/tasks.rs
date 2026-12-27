//! Native work that keeps running without the foreground turn, and the finished items a later read needs.

use std::collections::{HashMap, HashSet, VecDeque};

use serde_json::Value;

fn string<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Subagents, workflows and background tool calls in progress. Updated as each notification arrives, before
/// any turn buffer, so it follows Muse's own order.
#[derive(Default)]
pub(super) struct BackgroundTasks {
    running: HashSet<String>,
    /// Foreground tool calls in progress, with the native turn that waits on them.
    foreground: HashMap<String, String>,
    /// Native turns whose foreground work is done while they stay open.
    detached: HashSet<String>,
}

impl BackgroundTasks {
    pub(super) fn is_running(&self) -> bool {
        !self.running.is_empty()
    }

    pub(super) fn observe(&mut self, method: &str, p: &Value) {
        match method {
            "item/started" | "item/updated" | "item/completed" => self.observe_item(method, p),
            "turn/foregroundCompleted" => {
                let Some(turn) = string(p, "turnId") else {
                    return;
                };
                self.detached.insert(turn.to_string());
                let left: Vec<String> = self
                    .foreground
                    .iter()
                    .filter(|(_, owner)| *owner == turn)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in left {
                    self.foreground.remove(&id);
                    self.running.insert(id);
                }
            }
            "turn/completed" => {
                if let Some(turn) = string(p, "turnId") {
                    self.detached.remove(turn);
                    self.foreground.retain(|_, owner| owner != turn);
                }
            }
            _ => {}
        }
    }

    fn observe_item(&mut self, method: &str, p: &Value) {
        let Some(item) = p.get("item") else { return };
        let Some(id) = string(item, "itemId") else {
            return;
        };
        self.foreground.remove(id);
        if method == "item/completed" || string(item, "status") != Some("inProgress") {
            self.running.remove(id);
            return;
        }
        match string(item, "kind") {
            Some("subagent" | "workflow") => {
                self.running.insert(id.to_string());
            }
            Some("toolCall") => {
                let turn = string(item, "turnId").or_else(|| string(p, "turnId"));
                if item.get("background").and_then(Value::as_bool) == Some(true)
                    || turn.is_some_and(|turn| self.detached.contains(turn))
                {
                    self.running.insert(id.to_string());
                } else if !self.running.contains(id) {
                    self.foreground
                        .insert(id.to_string(), turn.unwrap_or_default().to_string());
                }
            }
            _ => {}
        }
    }
}

/// How much of the finished items is kept for later reads. Older ones are read from Muse's own history.
const STORE_MAX_BYTES: usize = 8 * 1024 * 1024;
const STORE_MAX_ITEM_BYTES: usize = 256 * 1024;

/// Finished native items a person may open later: those with stored output, and subagents with their result.
#[derive(Default)]
pub(super) struct FinishedItems {
    items: VecDeque<(String, Value, usize)>,
    bytes: usize,
}

impl FinishedItems {
    pub(super) fn get(&self, id: &str) -> Option<&Value> {
        self.items
            .iter()
            .rev()
            .find(|(key, ..)| key == id)
            .map(|(_, native, _)| native)
    }

    pub(super) fn put(&mut self, native: &Value) {
        let Some(id) = string(native, "itemId") else {
            return;
        };
        let readable = string(native, "kind") == Some("subagent")
            || ["outputRef", "patchRef"]
                .iter()
                .any(|key| native.get(*key).is_some_and(Value::is_object));
        if !readable {
            return;
        }
        let mut native = native.clone();
        if let Some(fields) = native.as_object_mut() {
            // The stored output replaces the shown part on a read.
            if fields.get("outputRef").is_some_and(Value::is_object) {
                fields.remove("visibleOutput");
            }
        }
        let size = native.to_string().len();
        let id = id.to_string();
        if let Some(at) = self.items.iter().position(|(key, ..)| *key == id)
            && let Some((_, _, old)) = self.items.remove(at)
        {
            self.bytes -= old;
        }
        if size > STORE_MAX_ITEM_BYTES {
            return;
        }
        self.bytes += size;
        self.items.push_back((id, native, size));
        while self.bytes > STORE_MAX_BYTES
            && let Some((_, _, old)) = self.items.pop_front()
        {
            self.bytes -= old;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn item(kind: &str, status: &str, extra: Value) -> Value {
        let mut item = json!({ "itemId": "i", "turnId": "t", "kind": kind, "status": status });
        if let (Some(item), Some(extra)) = (item.as_object_mut(), extra.as_object()) {
            item.extend(extra.clone());
        }
        json!({ "turnId": "t", "item": item })
    }

    #[test]
    fn only_work_that_outlives_the_foreground_counts() {
        let mut tasks = BackgroundTasks::default();
        tasks.observe("item/started", &item("toolCall", "inProgress", json!({})));
        assert!(
            !tasks.is_running(),
            "the turn itself protects its tool call"
        );
        tasks.observe("turn/foregroundCompleted", &json!({ "turnId": "t" }));
        assert!(tasks.is_running());
        tasks.observe("turn/completed", &json!({ "turnId": "t" }));
        assert!(tasks.is_running(), "it still runs after the turn");
        tasks.observe("item/completed", &item("toolCall", "completed", json!({})));
        assert!(!tasks.is_running());

        tasks.observe("item/started", &item("toolCall", "inProgress", json!({})));
        tasks.observe("turn/completed", &json!({ "turnId": "t" }));
        assert!(!tasks.is_running());
        tasks.observe(
            "item/updated",
            &item("toolCall", "inProgress", json!({ "background": true })),
        );
        assert!(tasks.is_running());
        tasks.observe("item/updated", &item("toolCall", "failed", json!({})));
        assert!(!tasks.is_running());

        for kind in ["subagent", "workflow"] {
            tasks.observe("item/started", &item(kind, "inProgress", json!({})));
            assert!(tasks.is_running(), "{kind}");
            tasks.observe("item/completed", &item(kind, "cancelled", json!({})));
            assert!(!tasks.is_running(), "{kind}");
        }
    }

    #[test]
    fn finished_items_are_bounded_and_the_latest_revision_wins() {
        let mut store = FinishedItems::default();
        store.put(&json!({ "itemId": "plain", "kind": "toolCall" }));
        assert!(store.get("plain").is_none());
        let agent = |id: usize, text: &str| json!({ "itemId": id.to_string(), "kind": "subagent", "objective": text });
        store.put(&agent(0, "old"));
        store.put(&agent(0, "new"));
        assert_eq!(store.get("0").map(|v| &v["objective"]), Some(&json!("new")));
        store.put(&agent(1, &"x".repeat(STORE_MAX_ITEM_BYTES)));
        assert!(store.get("1").is_none());
        for id in 2..60 {
            store.put(&agent(id, &"x".repeat(200 * 1024)));
        }
        assert!(store.bytes <= STORE_MAX_BYTES);
        assert!(store.get("0").is_none() && store.get("59").is_some());
    }
}
