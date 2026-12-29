//! The todo lists and proposed plans of a turn (ACP `plan`, `plan_update` and `plan_removed`).
//!
//! A list is written whenever it changes, as Codex does: a finished row again under the same id. A
//! running row would count as work the turn waits on, and the host would not say that the provider went
//! silent. The end of the turn writes the current list once more. Clients show the list written last, so that is always the current one. A stored row cannot be
//! taken back: a list the agent removes is written again without steps, and the list it had displaced is
//! written after it.

use goat2_contracts::{ItemId, PlanId, PlanStep, PlanStepStatus, TurnItemBody, TurnItemStatus};
use goat2_engine_api::EngineEvent;
use serde_json::Value;

use super::TurnProjector;
use crate::wire::{str_field, text_field};

/// What the row of a list says once the agent removed the list.
const REMOVED_LIST: &str = "The agent removed this list.";

impl TurnProjector {
    /// Record a proposed plan (v1 `captureProposedPlan`).
    pub fn proposed_plan(&mut self, markdown: String, out: &mut Vec<EngineEvent>) {
        let id = match &self.proposed {
            Some((id, ..)) => id.clone(),
            None => ItemId::new(format!("{}:proposed-plan", self.turn_id)),
        };
        self.proposed_plan_item(id, markdown, out);
    }

    /// [Self::proposed_plan] as the item `id`; another item's plan stays written as it is.
    fn proposed_plan_item(&mut self, id: ItemId, markdown: String, out: &mut Vec<EngineEvent>) {
        // v1 adapter.ts:1157-1192: trimmed, empty skipped, the same plan twice in a turn skipped; a
        // changed plan updates its item.
        let markdown = markdown.trim().to_owned();
        if markdown.is_empty() {
            return;
        }
        let current = self.proposed.take_if(|(current, ..)| *current == id);
        if let Some(same) = current.as_ref().filter(|(_, _, _, last)| *last == markdown) {
            self.proposed = Some(same.clone());
            return;
        }
        self.close_segments(out);
        let (plan_id, ordinal) = match current {
            Some((_, plan_id, ordinal, _)) => (plan_id, ordinal),
            None => {
                let ordinal = self.ordinal;
                self.ordinal += 1;
                (PlanId::new(id.as_str()), ordinal)
            }
        };
        self.proposed = Some((id.clone(), plan_id.clone(), ordinal, markdown.clone()));
        let mut item = self.item(
            id,
            None,
            TurnItemStatus::Completed,
            None,
            None,
            TurnItemBody::ProposedPlan {
                plan_id,
                markdown,
                streaming: false,
            },
        );
        // `item` took the next ordinal; the plan keeps the one it was first given.
        self.ordinal -= 1;
        item.ordinal = ordinal;
        out.push(self.completed(item));
    }

    /// v1 `lastProposedPlanMarkdown` (adapter.ts:1252-1258): the plan captured in this turn.
    pub fn last_proposed_plan(&self) -> Option<String> {
        self.proposed
            .as_ref()
            .map(|(_, _, _, markdown)| markdown.clone())
    }

    /// Write the current todo list, if it has steps or replaces a written one that had.
    pub(super) fn write_plan(&mut self, out: &mut Vec<EngineEvent>) {
        self.plan_changed = false;
        let Some((plan_id, steps)) = self.plans.last().cloned() else {
            return;
        };
        let written = self.written_plans.get(&plan_id);
        if steps.is_empty() && written.is_none_or(|(_, before)| before.is_empty()) {
            return;
        }
        self.write_list(plan_id, steps, None, out);
    }

    /// The row of the list `plan_id`, at the ordinal it was first given.
    fn write_list(
        &mut self,
        plan_id: PlanId,
        steps: Vec<PlanStep>,
        explanation: Option<String>,
        out: &mut Vec<EngineEvent>,
    ) {
        let ordinal = match self.written_plans.get(&plan_id) {
            Some((ordinal, _)) => *ordinal,
            None => self.take_ordinal(),
        };
        self.written_plans
            .insert(plan_id.clone(), (ordinal, steps.clone()));
        let item = self.item_at(
            ordinal,
            ItemId::new(plan_id.as_str()),
            None,
            TurnItemStatus::Completed,
            None,
            None,
            TurnItemBody::TodoList {
                plan_id,
                steps,
                explanation,
            },
        );
        out.push(self.completed(item));
    }

    /// The current list is written as it is now.
    fn plan_is_written(&self) -> bool {
        self.plans.last().is_some_and(|(id, steps)| {
            (self.written_plans.get(id)).is_some_and(|(_, written)| written == steps)
        })
    }

    /// After an update that changed the current list. The first list waits for the next update when it
    /// arrives (`arrived`) beside a tool shown running, so that a turn ending there closes the tool first.
    pub(super) fn show_plan(&mut self, arrived: bool, out: &mut Vec<EngineEvent>) {
        let first = (self.plans.last()).is_some_and(|(id, _)| !self.written_plans.contains_key(id));
        if first && arrived && !self.tool_ordinals.is_empty() {
            return;
        }
        self.write_plan(out);
    }

    /// A plain `plan`, which has no id: each one replaces the one before.
    pub(super) fn plain_plan(&mut self, update: &Value, out: &mut Vec<EngineEvent>) {
        let id = PlanId::new(format!("{}:plan", self.turn_id));
        self.set_todo_plan(id, plan_steps(update), out);
    }

    /// Make this the current list. One it displaces is written before it.
    fn set_todo_plan(&mut self, id: PlanId, steps: Vec<PlanStep>, out: &mut Vec<EngineEvent>) {
        let displaces = self.plans.last().is_some_and(|(open, _)| *open != id);
        if displaces && !self.plan_is_written() {
            self.write_plan(out);
        }
        self.plans.retain(|(open, _)| *open != id);
        self.plans.push((id, steps));
        // After another list, the same steps are written again: the last list is the current one.
        self.plan_changed = displaces || !self.plan_is_written();
    }

    fn todo_plan_id(&self, id: &str) -> PlanId {
        PlanId::new(format!("{}:plan:{id}", self.turn_id))
    }

    fn proposed_plan_id(&self, id: &str) -> ItemId {
        ItemId::new(format!("{}:proposed-plan:{id}", self.turn_id))
    }

    /// ACP `plan_update` (v1 runtimeModel.ts:1337-1387, `emitPlan` adapter.ts:2875-2970): the content
    /// replaces the whole plan `id`, also when its kind changes. Entries are a todo list, Markdown is a
    /// proposed plan. Content of an unknown kind only ends the earlier one.
    pub(super) fn replace_plan(&mut self, id: &str, plan: &Value, out: &mut Vec<EngineEvent>) {
        match str_field(plan, "type") {
            Some("items") if plan.get("entries").is_some_and(Value::is_array) => {
                self.forget_proposed_plan(id);
                self.set_todo_plan(self.todo_plan_id(id), plan_steps(plan), out);
            }
            Some("markdown") if plan.get("content").is_some_and(Value::is_string) => {
                self.forget_todo_plan(id, out);
                let markdown = str_field(plan, "content").unwrap_or_default().to_owned();
                self.proposed_plan_item(self.proposed_plan_id(id), markdown, out);
            }
            Some("items" | "markdown") => {}
            _ => self.remove_plan(id, out),
        }
    }

    /// ACP `plan_removed`: a removal of an unknown plan changes nothing. A Markdown plan already shown
    /// stays in the timeline and is no longer the turn's current plan.
    pub(super) fn remove_plan(&mut self, id: &str, out: &mut Vec<EngineEvent>) {
        self.forget_todo_plan(id, out);
        self.forget_proposed_plan(id);
    }

    /// End the list `id`. Its row, if it has one, loses its steps, and the list before it is current again.
    fn forget_todo_plan(&mut self, id: &str, out: &mut Vec<EngineEvent>) {
        let plan_id = self.todo_plan_id(id);
        let Some(index) = self.plans.iter().position(|(open, _)| *open == plan_id) else {
            return;
        };
        let was_current = index + 1 == self.plans.len();
        self.plans.remove(index);
        let row_has_steps = (self.written_plans.get(&plan_id)).map(|(_, steps)| !steps.is_empty());
        if was_current {
            self.plan_changed = row_has_steps.is_some() && !self.plans.is_empty();
        }
        if row_has_steps == Some(true) {
            self.write_list(plan_id, Vec::new(), Some(REMOVED_LIST.into()), out);
        }
    }

    fn forget_proposed_plan(&mut self, id: &str) {
        let item_id = self.proposed_plan_id(id);
        self.proposed.take_if(|(open, ..)| *open == item_id);
    }
}

fn plan_steps(update: &Value) -> Vec<PlanStep> {
    update
        .get("entries")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .enumerate()
                // v1 `emitPlan` (adapter.ts:2926-2931): a cancelled entry is no work left to do, and
                // a step has no such status.
                .filter(|(_, entry)| str_field(entry, "status") != Some("cancelled"))
                .filter_map(|(index, entry)| {
                    let text = text_field(entry, "content")?;
                    let status = match entry.get("status").and_then(Value::as_str) {
                        Some("in_progress") => PlanStepStatus::Running,
                        Some("completed") => PlanStepStatus::Completed,
                        _ => PlanStepStatus::Pending,
                    };
                    Some(PlanStep {
                        id: format!("step-{}", index + 1),
                        text,
                        status,
                        duration_anchor_at: None,
                        duration_ms: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}
