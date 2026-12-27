//! All native work of one engine session: what holds the engine, what people see, and the started
//! rows to close.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ItemId, LiveWorkItem, RunId, TurnItem, TurnItemBody, TurnItemStatus, WorkflowRunSnapshot,
};

use super::list::{NativeWorkList, NewWork, WorkChange};
use super::rows::{StartedRows, is_terminal, settle_row, task_of};
use crate::{EngineEvent, SubagentUpdateDetail};

/// A subagent that holds the engine: the turn it came from (unknown = None) and when it reported its
/// end, if it did.
#[derive(Debug)]
struct Held {
    origin: Option<String>,
    ended: Option<Instant>,
    /// The workflow as it was when the end was reported, for a row whose item never comes.
    last: Option<Box<WorkflowRunSnapshot>>,
}

/// One [crate::EngineEvent::SubagentUpdate].
pub struct SubagentReport {
    pub turn_id: Option<String>,
    pub subagent_id: String,
    pub status: TurnItemStatus,
    pub title: Option<String>,
    pub progress: Option<String>,
    pub detail: Option<Box<SubagentUpdateDetail>>,
}

impl SubagentReport {
    pub fn of(event: EngineEvent) -> Option<Self> {
        match event {
            EngineEvent::SubagentUpdate {
                turn_id,
                subagent_id,
                status,
                title,
                progress,
                detail,
            } => Some(Self {
                turn_id,
                subagent_id,
                status,
                title,
                progress,
                detail,
            }),
            _ => None,
        }
    }
}

/// What ended with a task, a turn or the session.
#[derive(Debug, Default)]
pub struct Ends {
    /// Shown tasks that ended.
    pub tasks: Vec<String>,
    /// Rows to store: finished, but not redacted again.
    pub rows: Vec<TurnItem>,
    /// Of these, the items (with their turn) whose own late end must not be stored a second time. A
    /// native subagent is none of them: it may complete again under its id.
    pub cut: Vec<(ItemId, String)>,
    /// The task held the engine until now.
    pub released: bool,
}

/// `held` decides what keeps the engine alive. `list` is what people see of the same work, plus
/// subagents of the running turn that so far have only an item. Those hold the engine once their
/// turn completed without them.
#[derive(Debug, Default)]
pub struct NativeWork {
    held: HashMap<String, Held>,
    list: NativeWorkList,
    rows: StartedRows,
}

impl NativeWork {
    pub fn items(&self) -> &[LiveWorkItem] {
        self.list.items()
    }

    /// The items of native work that outlived its turn, which the end of the `active` run leaves
    /// running: rows started outside a turn, and subagents of an earlier one that still run.
    pub fn outlived(&self, active: Option<&RunId>) -> Vec<ItemId> {
        self.rows.outlived(active, |task| runs(&self.held, task))
    }

    pub fn holds_engine(&self) -> bool {
        !self.held.is_empty()
    }

    /// Whatever still holds the engine only waits for its finished item.
    pub fn all_ended(&self) -> bool {
        self.running() == 0
    }

    pub fn running(&self) -> usize {
        self.held
            .values()
            .filter(|held| held.ended.is_none())
            .count()
    }

    /// Whether `turn_id` may be the origin of a held subagent. One of unknown origin holds them all.
    pub fn holds_turn(&self, turn_id: &str) -> bool {
        let mut origins = self.held.values().map(|held| held.origin.as_deref());
        origins.any(|origin| origin.is_none_or(|origin| origin == turn_id))
    }

    /// Whether an item that starts outside its turn is one of native work that still runs.
    pub fn outlives_turn(&self, item: &TurnItem) -> bool {
        match task_of(item) {
            Some(task) => !self.end_reported(task),
            None => (item.parent_item_id.as_ref()).is_some_and(|id| self.list.runs_item(id)),
        }
    }

    fn end_reported(&self, task: &str) -> bool {
        self.held.get(task).is_some_and(|held| held.ended.is_some())
    }

    fn hold(&mut self, task: &str, origin: Option<String>) -> &mut Held {
        (self.held.entry(task.to_owned())).or_insert_with(|| Held {
            origin,
            ended: None,
            last: None,
        })
    }

    /// An item started. A subagent's outside its turn also holds the engine, as an update does. A
    /// start that arrives after the end was reported starts nothing.
    pub fn start(
        &mut self,
        (turn_id, in_turn): (&str, bool),
        item: &TurnItem,
        active: Option<&RunId>,
        new: Option<NewWork>,
        now: &str,
        clean: impl Fn(&mut String),
    ) -> WorkChange {
        self.rows.note(item, active);
        let Some(task) = task_of(item) else {
            return WorkChange::Same;
        };
        if self.end_reported(task) || is_terminal(&item.status) {
            return WorkChange::Same;
        }
        if !in_turn {
            self.hold(task, Some(turn_id.to_owned()));
        }
        self.list.start(item, new, now, clean)
    }

    /// Progress or the end of a subagent. `running` is the turn that runs now.
    pub fn report(
        &mut self,
        report: SubagentReport,
        running: Option<String>,
        run_of: impl Fn(&str) -> Option<RunId>,
        new: Option<NewWork>,
        now: &str,
        clean: impl Fn(&mut String),
    ) -> WorkChange {
        let task = &report.subagent_id;
        self.rows.report(task, &report.status);
        let shown = (self.list.workflow(task))
            .filter(|_| is_terminal(&report.status))
            .cloned();
        // The subagent's origin turn: the one an update names; for a first update without one, the
        // turn running now (drivers report a subagent during the turn that started it); with no turn
        // running it stays unknown, which stops all eviction while it lives.
        let held = self.hold(task, report.turn_id.clone().or(running));
        if is_terminal(&report.status) {
            // Its finished item comes separately: keep its origin and the hold until that item is
            // recorded, or until the grace runs out. A subagent first heard of at its end gets the
            // same hold.
            held.ended.get_or_insert_with(Instant::now);
            let told = report.detail.and_then(|detail| detail.workflow);
            if let Some(last) = told.or(shown) {
                held.last = Some(Box::new(last));
            }
            let ended = self.list.retain(|work| work.task_id != *task);
            return ended
                .into_iter()
                .next()
                .map_or(WorkChange::Same, WorkChange::Ended);
        }
        held.ended = None;
        held.last = None;
        // A later named turn replaces it.
        if report.turn_id.is_some() {
            held.origin.clone_from(&report.turn_id);
        }
        let run_id = held.origin.as_deref().and_then(run_of);
        let id = report.subagent_id.clone();
        self.list.change(&id, new, now, clean, |work| {
            super::list::apply_report(work, report, run_id);
        })
    }

    /// The item of `turn_id` completed. A subagent's ends its hold, and with it what it started and
    /// never completed: rows outside the turn, and subagents.
    pub fn complete(
        &mut self,
        turn_id: &str,
        run: Option<&RunId>,
        item: &TurnItem,
        now: &str,
    ) -> Ends {
        self.rows.forget(&item.id);
        let Some(task) = task_of(item).filter(|_| is_terminal(&item.status)) else {
            return Ends::default();
        };
        // Clients got such a row as running, so it ends as the item did.
        let mut others = run.map_or(Vec::new(), |run| self.rows.take_other_rows(run, task));
        for row in &mut others {
            row.status = item.status.clone();
            self.settle(row, now);
        }
        // What it started may name either item as its parent.
        let mut ids = vec![item.id.clone()];
        ids.extend(others.iter().map(|row| row.id.clone()));
        let mut ends = self.end_task(Some((turn_id, run)), task, &ids, now);
        ends.rows.append(&mut others);
        ends
    }

    fn end_task(
        &mut self,
        turn: Option<(&str, Option<&RunId>)>,
        task: &str,
        items: &[ItemId],
        now: &str,
    ) -> Ends {
        let mut ends = Ends::default();
        let mut gone = vec![task.to_owned()];
        if let Some((turn_id, Some(run))) = turn {
            for mut row in self.rows.take_children(run, task, items) {
                self.settle(&mut row, now);
                match task_of(&row) {
                    Some(child) => gone.push(child.to_owned()),
                    None => ends.cut.push((row.id.clone(), turn_id.to_owned())),
                }
                ends.rows.push(row);
            }
        }
        for task in &gone {
            ends.released |= self.held.remove(task).is_some();
        }
        ends.tasks = self.list.retain(|work| !gone.contains(&work.task_id));
        ends
    }

    /// Subagents that reported their end longer than `grace` ago and whose item never came (a driver
    /// that sends none) no longer hold a turn or the engine. Their rows end as reported.
    pub fn prune(
        &mut self,
        grace: Duration,
        run_of: impl Fn(&str) -> Option<RunId>,
        now: &str,
    ) -> Ends {
        let late = |held: &Held| held.ended.is_some_and(|ended| ended.elapsed() >= grace);
        let late: Vec<_> = (self.held.iter().filter(|(_, held)| late(held)))
            .map(|(task, held)| (task.clone(), held.origin.clone()))
            .collect();
        let mut all = Ends::default();
        for (task, origin) in late {
            let own = self.rows.take_task(&task).map(|mut row| {
                self.settle(&mut row, now);
                row
            });
            let ids: Vec<_> = own.iter().map(|row| row.id.clone()).collect();
            let run = origin.as_deref().and_then(&run_of);
            let turn = origin.as_deref().map(|turn| (turn, run.as_ref()));
            let ends = self.end_task(turn, &task, &ids, now);
            all.tasks.extend(ends.tasks);
            all.rows.extend(ends.rows);
            all.cut.extend(ends.cut);
            all.rows.extend(own);
        }
        all
    }

    /// A turn ended. Work known only from its item runs on when the turn completed without that item.
    /// A turn cut short can leave the item of an abandoned call open, so there it is no longer shown.
    /// That is no reported end. Returns whether the list changed.
    pub fn end_turn(&mut self, turn_id: &str, completed: bool) -> bool {
        let mut changed = false;
        if completed {
            let shown: Vec<_> = self.items().iter().map(|w| w.task_id.clone()).collect();
            for task in shown {
                self.hold(&task, Some(turn_id.to_owned()));
            }
        } else {
            let held = &self.held;
            let gone = self.list.retain(|work| held.contains_key(&work.task_id));
            changed = !gone.is_empty();
        }
        let held = &self.held;
        self.rows.end_turn(|task| held.contains_key(task));
        changed
    }

    /// The session is gone, and its work with it, also that of a turn that still ran.
    pub fn end_session(&mut self, now: &str) -> Ends {
        let mut rows = self.rows.end_session();
        for row in &mut rows {
            self.settle(row, now);
        }
        self.held.clear();
        Ends {
            tasks: self.list.retain(|_| false),
            rows,
            ..Ends::default()
        }
    }

    fn settle(&self, row: &mut TurnItem, now: &str) {
        let shown = match &row.body {
            TurnItemBody::Subagent { subagent_id, .. } => {
                let last = || self.held.get(subagent_id)?.last.as_deref();
                self.list.workflow(subagent_id).or_else(last)
            }
            _ => None,
        };
        settle_row(row, shown, now);
    }
}

/// Whether the engine still works on this subagent, as far as the host knows.
fn runs(held: &HashMap<String, Held>, task: &str) -> bool {
    held.get(task).is_some_and(|held| held.ended.is_none())
}
