use std::sync::Arc;

use serde_json::Value;

use super::super::Inner;
use super::super::settle::{detach, set_detached};
use super::super::state::{ChildStatus, State, Texts, Tool, Turn, data, field, is_terminal, kind};
use crate::v2::events::js_text;

/// The most a child's streamed text part may hold (`session.ts:501,570`), in UTF-16 units.
const MAX_CHILD_TEXT: usize = 1024 * 1024;
const MAX_CHILD_TEXTS: usize = 4096;

/// A string's JavaScript length.
fn js_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// A terminal event's child status.
fn terminal_status(kind: &str) -> ChildStatus {
    match kind {
        "session.execution.succeeded" => ChildStatus::Completed,
        "session.execution.failed" => ChildStatus::Failed,
        _ => ChildStatus::Interrupted,
    }
}

/// The text key and new value of a child text event over its earlier value.
fn child_text(event: &Value, texts: Option<&Texts>) -> (String, String) {
    let key = format!(
        "{}:{}",
        js_text(data(event).get("assistantMessageID")),
        js_text(data(event).get("ordinal"))
    );
    let value = if kind(event) == "session.text.delta" {
        format!(
            "{}{}",
            texts.and_then(|texts| texts.get(&key)).unwrap_or_default(),
            js_text(data(event).get("delta"))
        )
    } else {
        field(event, "text").unwrap_or_default().to_owned()
    };
    (key, value)
}

fn matching_subagent_tool_ids(turn: &Turn, child: &str) -> Vec<String> {
    turn.tools
        .iter()
        .filter(|(_, tool)| tool.name == "subagent" && tool.child_id.as_deref() == Some(child))
        .map(|(id, _)| id.clone())
        .collect()
}

impl Inner {
    fn finish_or_wait_detached(
        self: &Arc<Self>,
        st: &mut State,
        id: &str,
        status: ChildStatus,
        ambiguous: bool,
    ) {
        if status == ChildStatus::Failed && !ambiguous {
            self.finish_detached(st, id, status, None);
        } else {
            let waiting = if status == ChildStatus::Failed {
                ChildStatus::Interrupted
            } else {
                status
            };
            self.wait_for_report(st, id, waiting);
        }
    }

    /// `session.ts:490-517`: events of a child that has detached subagents. True when consumed.
    pub(super) fn route_detached_child(
        self: &Arc<Self>,
        st: &mut State,
        event: &Value,
        child: &str,
    ) -> bool {
        let kind = kind(event);
        if kind == "session.execution.started" {
            st.add_running_child(child);
            // It works again, so its earlier end is not this run's.
            let sessions = &st.subagent_sessions;
            st.early_ends
                .retain(|id, _| sessions.get(id).map(String::as_str) != Some(child));
        } else if is_terminal(kind) {
            st.remove_running_child(child);
        }
        let children: Vec<String> = st
            .detached
            .iter()
            .filter(|(_, c)| c.child_id == child)
            .map(|(id, _)| id.clone())
            .collect();
        let active_children = st
            .active
            .as_ref()
            .map(|turn| matching_subagent_tool_ids(turn, child))
            .unwrap_or_default();
        if children.len() + active_children.len() > 1 {
            for (id, detached) in st.detached.iter_mut() {
                if children.contains(id) {
                    detached.ambiguous = true;
                }
            }
            if let Some(turn) = st.active.as_mut() {
                for (id, tool) in turn.tools.iter_mut() {
                    if active_children.contains(id) {
                        tool.ambiguous = true;
                    }
                }
            }
        }
        let text_event = kind == "session.text.delta" || kind == "session.text.ended";
        if children.is_empty() || !(text_event || is_terminal(kind)) {
            return false;
        }
        for id in &children {
            let Some(detached) = st
                .detached
                .iter_mut()
                .find(|(key, _)| key == id)
                .map(|(_, c)| c)
            else {
                continue;
            };
            let ambiguous = detached.ambiguous;
            if !ambiguous && text_event {
                let (key, value) = child_text(event, Some(&detached.texts));
                if js_len(&value) > MAX_CHILD_TEXT || detached.texts.len() > MAX_CHILD_TEXTS {
                    self.broken(st, "OpenCode 2 detached child output exceeded its limit");
                    return true;
                }
                detached.texts.set(key, value);
            }
            if is_terminal(kind) {
                let status = terminal_status(kind);
                self.finish_or_wait_detached(st, id, status, ambiguous);
            }
        }
        if is_terminal(kind)
            && let Some(turn_id) = st.active.as_ref().map(|turn| turn.id.clone())
        {
            for id in &active_children {
                let Some(tool) = st
                    .active
                    .as_ref()
                    .and_then(|turn| turn.tool(id))
                    .filter(|tool| tool.background)
                    .cloned()
                else {
                    continue;
                };
                set_detached(st, id.clone(), detach(child, &turn_id, id, tool, true));
                let status = if kind == "session.execution.succeeded" {
                    ChildStatus::Completed
                } else {
                    ChildStatus::Interrupted
                };
                self.wait_for_report(st, id, status);
                if let Some(turn) = st.active.as_mut() {
                    turn.remove_tool(id);
                    turn.completed_tools.insert(id.clone());
                }
            }
        }
        true
    }

    /// `session.ts:563-587`: a child event of the running turn.
    pub(super) fn route_turn_child(self: &Arc<Self>, st: &mut State, event: &Value, child: &str) {
        let kind = kind(event);
        let Some(turn) = st.active.as_mut() else {
            return;
        };
        let turn_id = turn.id.clone();
        if kind == "session.text.delta" || kind == "session.text.ended" {
            let matches = matching_subagent_tool_ids(turn, child);
            if let [only] = matches.as_slice()
                && let Some(tool) = turn.tool_mut(only)
            {
                let texts = tool.texts.get_or_insert_with(Texts::default);
                let (key, value) = child_text(event, Some(texts));
                if js_len(&value) > MAX_CHILD_TEXT
                    || (texts.len() >= MAX_CHILD_TEXTS && !texts.has(&key))
                {
                    self.broken(st, "OpenCode 2 child output exceeded its limit");
                    return;
                }
                texts.set(key, value);
            }
        }
        // A terminal event without a session names no child, so it never completes a subagent still
        // waiting for its id.
        if is_terminal(kind) {
            let status = terminal_status(kind);
            let entries: Vec<(String, Tool)> = st
                .active
                .as_ref()
                .map(|turn| {
                    turn.tools
                        .iter()
                        .filter(|(_, tool)| {
                            tool.name == "subagent" && tool.child_id.as_deref() == Some(child)
                        })
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            for (id, tool) in entries {
                if tool.background {
                    self.end_background_call(st, &turn_id, &id, child, tool, status);
                    continue;
                }
                st.early_ends.insert(id.clone(), status);
                if !tool.ambiguous {
                    self.sink.subagent_update(
                        Some(&turn_id),
                        &id,
                        status.item_status(),
                        tool.description().as_deref(),
                        None,
                    );
                }
            }
        }
    }

    /// The child of background call `id` ended in the turn that made the call.
    pub(super) fn end_background_call(
        self: &Arc<Self>,
        st: &mut State,
        turn_id: &str,
        id: &str,
        child: &str,
        tool: Tool,
        status: ChildStatus,
    ) {
        let ambiguous = tool.ambiguous;
        set_detached(
            st,
            id.to_owned(),
            detach(child, turn_id, id, tool, ambiguous),
        );
        self.finish_or_wait_detached(st, id, status, ambiguous);
        if let Some(turn) = st.active.as_mut() {
            turn.remove_tool(id);
            turn.completed_tools.insert(id.to_owned());
        }
    }
}
