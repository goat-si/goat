//! Subagents and workflows as live agents: a started row, progress, and one finished row each, also when they
//! end after the turn that started them.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::Inner;
use super::notify::{revision_not_newer, string};
use super::state::State;
use crate::muse::items::{
    WorkflowChild, project_item, project_started, subagent_update_event, workflow_children,
};

pub(super) fn is_agent(native: &Value) -> bool {
    matches!(string(native, "kind"), Some("subagent" | "workflow"))
}

/// What the host already saw of one subagent or workflow item.
#[derive(Default)]
pub(super) struct Agent {
    started: bool,
    children: BTreeMap<String, WorkflowChild>,
}

/// An agent or background tool call still running when its turn ended.
pub(super) struct Outliving {
    /// The GOAT turn its rows belong to.
    pub(super) turn_id: String,
    pub(super) native: Value,
    pub(super) agent: Agent,
}

impl Inner {
    /// Report one revision of an agent. Its own finished row is the caller's. A tool call reports nothing here.
    pub(super) fn agent_progress(&self, agent: &mut Agent, turn_id: &str, native: &Value) {
        if !is_agent(native) {
            return;
        }
        let row = format!("{turn_id}:{}", string(native, "itemId").unwrap_or_default());
        let instance = &self.config.model_instance_id;
        if !agent.started && string(native, "status") == Some("inProgress") {
            agent.started = true;
            self.emit_started(turn_id, native, &row);
        }
        self.emit(subagent_update_event(turn_id, native));
        if string(native, "kind") != Some("workflow") {
            return;
        }
        for child in workflow_children(native) {
            let known = agent.children.get(&child.key);
            if known.is_some_and(|known| !known.is_running() || *known == child) {
                continue;
            }
            let now = Self::now();
            if known.is_none() && child.is_running() {
                let item = child.row(turn_id, native, &row, &now, instance);
                self.emit(json!({ "type": "item_started", "turnId": turn_id, "item": item }));
            }
            self.emit(child.update_event(turn_id, native));
            if !child.is_running() {
                let item = child.row(turn_id, native, &row, &now, instance);
                self.emit(json!({
                    "type": "item_completed",
                    "turnId": turn_id,
                    "item": item,
                    "locator": null,
                }));
            }
            agent.children.insert(child.key.clone(), child);
        }
    }

    /// The row of an item that just started, if its kind has one.
    pub(super) fn emit_started(&self, turn_id: &str, native: &Value, row: &str) {
        let now = Self::now();
        let instance = &self.config.model_instance_id;
        if let Some(item) = project_started(native, turn_id, row, &now, instance) {
            self.emit(json!({ "type": "item_started", "turnId": turn_id, "item": item }));
        }
    }

    /// An item notification for one whose turn already ended. True when it was one.
    pub(super) fn notify_outliving(&self, state: &mut State, method: &str, p: &Value) -> bool {
        if !matches!(method, "item/started" | "item/updated" | "item/completed") {
            return false;
        }
        let Some(native) = p.get("item") else {
            return false;
        };
        let Some(id) = string(native, "itemId") else {
            return false;
        };
        let Some(mut agent) = state.outliving.remove(id) else {
            return false;
        };
        if !revision_not_newer(&agent.native, native) {
            agent.native = native.clone();
            if method == "item/completed" || string(native, "status") != Some("inProgress") {
                self.finish_outliving(state, agent);
                return true;
            }
            self.agent_progress(&mut agent.agent, &agent.turn_id, native);
        }
        state.outliving.insert(id.to_string(), agent);
        self.item_changed.notify_waiters();
        true
    }

    pub(super) fn finish_outliving(&self, state: &mut State, ended: Outliving) {
        let Outliving {
            turn_id,
            native,
            mut agent,
        } = ended;
        self.agent_progress(&mut agent, &turn_id, &native);
        let id = string(&native, "itemId").unwrap_or_default();
        let row = format!("{turn_id}:{id}");
        let instance = &self.config.model_instance_id;
        if let Some(item) = project_item(&native, &turn_id, &row, &Self::now(), instance) {
            self.emit(json!({
                "type": "item_completed",
                "turnId": turn_id,
                "item": item,
                "locator": { "turnId": turn_id, "itemId": id },
            }));
        }
        state.finished.put(&native);
        self.item_changed.notify_waiters();
    }

    /// The process ends: so does what it still ran.
    pub(super) fn cancel_outliving(&self, state: &mut State) {
        for (_, mut agent) in std::mem::take(&mut state.outliving) {
            agent.native["status"] = json!("cancelled");
            self.finish_outliving(state, agent);
        }
    }
}
