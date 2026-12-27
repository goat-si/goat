//! Actor methods: the native subagents and workflows that run now, with or without a running turn.
//! Their state is [goat2_engine_api::native_work::NativeWork]. Here it is redacted, stored and sent.

use goat2_contracts::TurnItem;
use goat2_engine_api::native_work::{Ends, NewWork, SubagentReport, WorkChange};

use super::*;

impl Actor {
    /// The run of `turn_id` in this session, also after it ended.
    pub(super) fn run_of_turn(&self, turn_id: &str) -> Option<RunId> {
        run_of(&self.turn_runs, turn_id)
    }

    /// The run a started item belongs to: the running one, or the ended run of native work that goes
    /// on. None: nobody waits for this item, so it is not shown.
    pub(super) fn run_of_started_item(&self, turn_id: &str, item: &TurnItem) -> Option<RunId> {
        if let Phase::Running(run) = &self.phase
            && run.turn_id == turn_id
        {
            return Some(run.run_id.clone());
        }
        let open = !is_terminal(item.status.clone()) && !self.cut_items.contains_key(&item.id);
        (open && self.native.outlives_turn(item))
            .then(|| self.run_of_turn(turn_id))
            .flatten()
    }

    pub(super) fn note_started_work(&mut self, turn_id: &str, item: &TurnItem) {
        let in_turn = matches!(&self.phase, Phase::Running(run) if run.turn_id == turn_id);
        let (active, new) = (self.active_run_id(), self.new_work());
        let clean = |text: &mut String| self.host.clean_live_text(text);
        let (turn, now) = ((turn_id, in_turn), crate::util::now_rfc3339());
        let change = (self.native).start(turn, item, active.as_ref(), new, &now, clean);
        self.live_work_changed(change);
    }

    /// Progress of an unfinished native subagent: live only (`thread_live_work`), not stored (PRD
    /// storage.md: no progress updates in the log). The finished subagent arrives as an item. A
    /// running one keeps the engine from being idle-stopped.
    pub(super) fn on_subagent_update(&mut self, event: EngineEvent) {
        let Some(report) = SubagentReport::of(event) else {
            return;
        };
        let running = match &self.phase {
            Phase::Running(run) if !run.turn_id.is_empty() => Some(run.turn_id.clone()),
            _ => None,
        };
        let ended = is_terminal(report.status.clone());
        let (new, now) = (self.new_work(), crate::util::now_rfc3339());
        let clean = |text: &mut String| self.host.clean_live_text(text);
        let run_of = |turn: &str| run_of(&self.turn_runs, turn);
        let change = (self.native).report(report, running, run_of, new, &now, clean);
        self.live_work_changed(change);
        if ended && matches!(self.phase, Phase::Idle) && self.native.all_ended() {
            self.arm_idle();
        }
    }

    /// What work heard of now belongs to. Outside any turn it is shown on the session's latest run.
    fn new_work(&self) -> Option<NewWork> {
        let latest = || self.turn_runs.back().map(|(_, run)| run.clone());
        Some(NewWork {
            driver: self.session.as_ref()?.engine_ref.driver.clone(),
            run_id: self.active_run_id().or_else(latest),
        })
    }

    fn live_work_changed(&self, change: WorkChange) {
        match change {
            WorkChange::Same => {}
            WorkChange::Changed => self.publish_live_work(Vec::new()),
            WorkChange::Ended(task) => self.publish_live_work(vec![task]),
            WorkChange::Full => {
                tracing::warn!(thread = %self.id, "too many running native subagents to show");
            }
        }
    }

    /// An item completed. A subagent's ends its hold on its turn and on the engine, also when the item
    /// itself cannot be filed, and stores the ends of what it left open.
    pub(super) async fn end_completed_work(&mut self, turn_id: &str, item: &TurnItem) {
        let run = self.run_of_turn(turn_id);
        let now = crate::util::now_rfc3339();
        let ends = self.native.complete(turn_id, run.as_ref(), item, &now);
        // The others (if any) only wait for their items: the idle check runs again.
        if ends.released && matches!(self.phase, Phase::Idle) && self.native.all_ended() {
            self.arm_idle();
        }
        let events = self.settle_ends(ends);
        if !events.is_empty() {
            self.append_async(events).await;
        }
    }

    /// Rows of native work that outlived its turn. The end of a later run leaves them running.
    pub(super) fn outlived_items(&self) -> Vec<goat2_contracts::ItemId> {
        self.native.outlived(self.active_run_id().as_ref())
    }

    pub(super) fn end_turn_live_work(&mut self, turn_id: &str, completed: bool) {
        if self.native.end_turn(turn_id, completed) {
            self.publish_live_work(Vec::new());
        }
    }

    pub(super) fn end_session_live_work(&mut self) -> Vec<LogEvent> {
        let ends = self.native.end_session(&crate::util::now_rfc3339());
        self.settle_ends(ends)
    }

    pub(super) fn prune_ended_subagents(&mut self) {
        let grace = self.host.inner.opts.subagent_item_grace;
        let run_of = |turn: &str| run_of(&self.turn_runs, turn);
        let ends = (self.native).prune(grace, run_of, &crate::util::now_rfc3339());
        let events = self.settle_ends(ends);
        if !events.is_empty() {
            self.append(events);
        }
    }

    /// Publish that these tasks ended. Returns the stored ends of their rows.
    fn settle_ends(&mut self, ends: Ends) -> Vec<LogEvent> {
        if !ends.tasks.is_empty() {
            self.publish_live_work(ends.tasks);
        }
        self.cut_items.extend(ends.cut);
        let end = |mut item: TurnItem| {
            // Values registered since the row arrived.
            redact_approval_item(&self.host, &mut item);
            self.host.clean_item_workflow(&mut item);
            let done = ItemCompleted::new(item.run_id.clone()?, item, None);
            Some(LogEvent::ItemCompleted(Box::new(done)))
        };
        ends.rows.into_iter().filter_map(end).collect()
    }

    fn publish_live_work(&self, ended: Vec<String>) {
        let items = self.native.items().to_vec();
        self.host.publish_live_work(&self.id, items, ended);
    }
}

fn run_of(runs: &std::collections::VecDeque<(String, RunId)>, turn_id: &str) -> Option<RunId> {
    let known = runs.iter().rev().find(|(turn, _)| turn == turn_id);
    known.map(|(_, run)| run.clone())
}
