//! Subagents and workflows as live agents: a started row, progress, and one finished row each, also when they
//! end after the turn that started them.

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_engine_api::EngineError;
use serde_json::{Map, Value, json};

use super::Inner;
use super::notify::{revision_not_newer, string};
use super::state::State;
use crate::muse::items::{
    WorkflowChild, agent_id, project_item, project_started, subagent_update_event,
    workflow_children,
};
use crate::muse::wire::MspError;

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
    /// Stop one subagent or workflow and nothing else. Its end arrives as its item's.
    pub(super) async fn stop_agent(self: &Arc<Self>, target: &str) -> Result<(), EngineError> {
        let command = {
            let state = self.lock();
            let turn = state.active.iter().flat_map(|turn| &turn.items);
            let left = state.outliving.values().map(|agent| &agent.native);
            let mut running = (turn.map(|(_, native)| native).chain(left)).filter(|native| {
                !state.closed && is_agent(native) && string(native, "status") == Some("inProgress")
            });
            running.find_map(|native| {
                if agent_id(native) == target {
                    let is_workflow = string(native, "kind") == Some("workflow");
                    return Some(if is_workflow {
                        ("workflow/cancel", "workflowRunId")
                    } else {
                        ("subagent/stop", "subagentId")
                    });
                }
                let children = workflow_children(native);
                (children.iter())
                    .any(|child| child.is_running() && child.subagent_id(native) == target)
                    .then_some(("", ""))
            })
        };
        let not_running = || EngineError::Unavailable("the Muse subagent is not working".into());
        let (method, key) = command.ok_or_else(not_running)?;
        if method.is_empty() {
            return Err(EngineError::Unsupported(
                "Muse stops a workflow only as a whole".into(),
            ));
        }
        let params = Map::from_iter([(key.to_owned(), json!(target))]);
        match self.command(method, params, None, None).await {
            Ok(_) => Ok(()),
            Err(MspError::Remote { kind, .. }) => Err(match kind.as_str() {
                "commandRejected" | "notFound" => not_running(),
                "methodNotFound" => {
                    EngineError::Unsupported("stopping a subagent needs a newer Muse".into())
                }
                _ => EngineError::Transport("Muse did not stop the subagent".into()),
            }),
            Err(_) => Err(EngineError::Transport(
                "Muse did not stop the subagent".into(),
            )),
        }
    }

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

    fn finish_outliving(&self, state: &mut State, ended: Outliving) {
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
