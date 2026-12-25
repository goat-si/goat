//! Progress an MCP server reports on a running tool call (`item/mcpToolCall/progress`), shown as the
//! one-line summary of the call's running row.
//!
//! The row is sent again as it started, with the new summary: the host and its clients replace a
//! running item by its id, and the completed item takes its place without the progress text.

use std::collections::HashMap;
use std::time::Duration;

use goat2_contracts::{TurnItem, TurnItemBody};
use tokio::time::Instant;

use super::Actor;
use crate::protocol::client::{GOAT_DIRECT_MCP_SERVER, GOAT_MCP_SERVER};
use crate::protocol::server::{McpToolCallProgress, ThreadItem};

/// A row is sent at most this often. The latest message in between goes out when it is over.
const INTERVAL: Duration = Duration::from_millis(250);

/// The running MCP calls of one turn.
#[derive(Default)]
pub(super) struct McpProgress {
    rows: HashMap<String, Row>,
    /// Codex is retrying its provider. The host takes a started item as the provider answering
    /// again, so progress waits until Codex really goes on.
    held: bool,
}

struct Row {
    item: TurnItem,
    shown: String,
    waiting: Option<String>,
    next: Option<Instant>,
}

impl Row {
    fn show(&mut self, text: String, now: Instant) -> TurnItem {
        self.waiting = None;
        self.next = Some(now + INTERVAL);
        self.shown.clone_from(&text);
        let mut item = self.item.clone();
        item.updated_at = goat2_engine_api::now_rfc3339();
        if let TurnItemBody::DynamicTool { tool_summary, .. } = &mut item.body {
            *tool_summary = Some(text);
        }
        item
    }
}

impl McpProgress {
    /// A started item. GOAT's own servers are left out: the host shows their progress itself.
    pub(super) fn started(&mut self, native: &ThreadItem, item: &TurnItem) {
        if let ThreadItem::McpToolCall { id, server, .. } = native
            && server != GOAT_MCP_SERVER
            && server != GOAT_DIRECT_MCP_SERVER
        {
            let row = Row {
                item: item.clone(),
                shown: String::new(),
                waiting: None,
                next: None,
            };
            self.rows.insert(id.clone(), row);
        }
    }

    pub(super) fn finished(&mut self, id: &str) {
        self.rows.remove(id);
    }

    pub(super) fn hold(&mut self, held: bool) {
        self.held = held;
    }

    /// The row to send now for a new message, if any.
    fn report(&mut self, id: &str, text: String, now: Instant) -> Option<TurnItem> {
        let row = self.rows.get_mut(id)?;
        if text.is_empty() || text == row.shown {
            // Back to what is shown: nothing newer is left to send.
            row.waiting = None;
            return None;
        }
        if self.held || row.next.is_some_and(|next| now < next) {
            row.waiting = Some(text);
            return None;
        }
        Some(row.show(text, now))
    }

    fn due(&mut self, now: Instant) -> Vec<TurnItem> {
        if self.held {
            return Vec::new();
        }
        let ready = |row: &&mut Row| row.next.is_none_or(|next| now >= next);
        (self.rows.values_mut().filter(ready))
            .filter_map(|row| {
                let text = row.waiting.take()?;
                Some(row.show(text, now))
            })
            .collect()
    }

    /// When a waiting message may go out.
    pub(super) fn deadline(&self, now: Instant) -> Option<Instant> {
        if self.held {
            return None;
        }
        (self.rows.values())
            .filter(|row| row.waiting.is_some())
            .map(|row| row.next.unwrap_or(now))
            .min()
    }
}

impl Actor {
    pub(super) fn on_mcp_progress(&mut self, n: McpToolCallProgress) {
        let Some(owned) = self.owned.as_mut().filter(|o| o.turn_id == n.turn_id) else {
            return;
        };
        // Redacted whole, then cut: a secret across the cut would no longer be recognised.
        let text = self.output_redaction.scrub_output_text(&n.message);
        let text = crate::items::summary_line(&self.redact.apply(&text));
        if let Some(item) = owned.mcp_progress.report(&n.item_id, text, Instant::now()) {
            self.emit(goat2_engine_api::EngineEvent::ItemStarted {
                turn_id: n.turn_id,
                item: Box::new(item),
            });
        }
    }

    pub(super) fn send_due_mcp_progress(&mut self, now: Instant) {
        let Some(owned) = self.owned.as_mut() else {
            return;
        };
        let turn_id = owned.turn_id.clone();
        for item in owned.mcp_progress.due(now) {
            self.emit(goat2_engine_api::EngineEvent::ItemStarted {
                turn_id: turn_id.clone(),
                item: Box::new(item),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tracker(server: &str) -> McpProgress {
        let native: ThreadItem = serde_json::from_value(json!({
            "type": "mcpToolCall", "id": "call-1", "server": server, "tool": "build",
            "arguments": {}, "status": "inProgress",
        }))
        .unwrap();
        let ctx = crate::items::ItemContext {
            thread_id: &goat2_contracts::ThreadId::new("t"),
            codex_thread_id: "c",
            turn_id: "turn-1",
            ordinal: 0,
            started_at_ms: Some(0),
            completed_at_ms: 0,
            root: None,
        };
        let item = crate::items::started_item(&native, &ctx).unwrap();
        let mut progress = McpProgress::default();
        progress.started(&native, &item);
        progress
    }

    fn summaries(items: impl IntoIterator<Item = TurnItem>) -> Vec<String> {
        (items.into_iter())
            .map(|item| match item.body {
                TurnItemBody::DynamicTool { tool_summary, .. } => tool_summary.unwrap(),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_burst_sends_the_first_and_then_the_latest_message() {
        let mut p = tracker("ci");
        let t0 = Instant::now();
        let say = |p: &mut McpProgress, text: &str, at| {
            summaries(p.report("call-1", text.to_owned(), at))
        };
        assert_eq!(say(&mut p, "1/9", t0), ["1/9"]);
        assert!(say(&mut p, "1/9", t0 + INTERVAL).is_empty(), "unchanged");
        assert!(say(&mut p, "2/9", t0).is_empty());
        assert!(say(&mut p, "3/9", t0).is_empty());
        assert_eq!(p.deadline(t0), Some(t0 + INTERVAL));
        assert!(p.due(t0).is_empty());
        assert_eq!(summaries(p.due(t0 + INTERVAL)), ["3/9"]);
        assert_eq!(p.deadline(t0), None);
        assert!(say(&mut p, "", t0 + INTERVAL * 9).is_empty());
    }

    #[test]
    fn progress_waits_while_the_provider_is_retried() {
        let mut p = tracker("ci");
        let t0 = Instant::now();
        p.hold(true);
        assert!(p.report("call-1", "half".into(), t0).is_none());
        assert_eq!(p.deadline(t0), None);
        assert!(p.due(t0).is_empty());
        p.hold(false);
        assert_eq!(p.deadline(t0), Some(t0));
        assert_eq!(summaries(p.due(t0)), ["half"]);
    }

    #[test]
    fn finished_unknown_and_goat_calls_send_nothing() {
        let t0 = Instant::now();
        let mut p = tracker("ci");
        assert!(p.report("other", "x".into(), t0).is_none());
        p.finished("call-1");
        assert!(p.report("call-1", "x".into(), t0).is_none());
        for server in [GOAT_MCP_SERVER, GOAT_DIRECT_MCP_SERVER] {
            assert!(tracker(server).report("call-1", "x".into(), t0).is_none());
        }
    }
}
