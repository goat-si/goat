//! OmO's own work beside the conversation: its background tasks and task graphs, and the limits of the
//! subscription accounts. The engine sends the whole set each time something in it changed.

use std::collections::{HashMap, HashSet};

use goat2_contracts::{
    ProviderUsageSnapshot, ProviderUsageWindow, SubagentOrigin, TurnItemBody, TurnItemStatus,
    UsageWindowKind, WorkflowAgentSnapshot, WorkflowAgentState, WorkflowPhaseSnapshot,
    WorkflowRunSnapshot, WorkflowRunStatus,
};
use goat2_engine_api::{EngineEvent, SubagentUpdateDetail};
use serde_json::Value;

use super::{Translator, number, s};

/// The engine lists at most this many tasks and graphs at once.
const MAX_LISTED: usize = 256;
/// More work than this is forgotten: ended work first, then what was not listed for longest.
const MAX_KNOWN: usize = 4 * MAX_LISTED;
const MAX_LINE: usize = 200;
const MAX_RESULT: usize = 10_000;
const MAX_ACCOUNTS: usize = 16;

/// One task or graph as it was last shown.
struct Shown {
    turn: Option<String>,
    /// How often it was started: a finished task that is written to runs again under its id.
    runs: u32,
    ended: bool,
    status: TurnItemStatus,
    title: Option<String>,
    progress: Option<String>,
    detail: SubagentUpdateDetail,
    /// What its finished row shows.
    prompt: String,
    model: Option<String>,
    /// When it was last listed, for forgetting the oldest.
    listed: u64,
}

#[derive(Default)]
pub(super) struct OmoWork {
    tasks: HashMap<String, Shown>,
    graphs: HashMap<String, Shown>,
    /// Whether the last set of each was whole. Without one before it, a set also lists what ended before
    /// this session saw it.
    whole_tasks: bool,
    whole_graphs: bool,
    /// The graph that runs a task, by task id.
    owners: HashMap<String, String>,
    reports: u64,
    model_provider: Option<String>,
    limits: Vec<(String, ProviderUsageSnapshot)>,
}

/// One entry of a set, read.
struct Report {
    id: String,
    status: TurnItemStatus,
    title: Option<String>,
    progress: Option<String>,
    detail: SubagentUpdateDetail,
    prompt: String,
    result: Option<String>,
    model: Option<String>,
}

fn is_over(status: &TurnItemStatus) -> bool {
    use TurnItemStatus::{Cancelled, Completed, Failed, Interrupted};
    matches!(status, Completed | Failed | Cancelled | Interrupted)
}

fn small(value: &Value, key: &str) -> Option<u32> {
    u32::try_from(number(value, key)?).ok()
}

fn cut(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

fn window_kind(minutes: Option<u64>) -> UsageWindowKind {
    match minutes {
        Some(1..=1_440) => UsageWindowKind::Session,
        Some(10_080) => UsageWindowKind::Weekly,
        Some(40_320..=44_640) => UsageWindowKind::Monthly,
        _ => UsageWindowKind::Other,
    }
}

impl Translator {
    /// The first of `keys` that says something, scrubbed and on one line's length.
    fn line(&self, value: &Value, keys: &[&str]) -> Option<String> {
        let text = keys.iter().find_map(|key| {
            let text = s(value, key)?.trim();
            (!text.is_empty()).then_some(text)
        })?;
        // Scrubbed before it is cut: a cut inside a secret would leave its first half.
        Some(cut(&self.redaction.scrub_text(text), MAX_LINE))
    }

    fn task(&self, task: &Value) -> Option<Report> {
        let id = s(task, "task_id").filter(|id| !id.is_empty())?;
        let waits = !task["awaiting_input"].is_null();
        let status = match s(task, "status")? {
            "pending" => TurnItemStatus::Pending,
            "running" if !waits => TurnItemStatus::Running,
            "running" | "paused" => TurnItemStatus::Waiting,
            "completed" => TurnItemStatus::Completed,
            "error" => TurnItemStatus::Failed,
            "cancelled" => TurnItemStatus::Cancelled,
            "interrupted" | "lost" => TurnItemStatus::Interrupted,
            _ => return None,
        };
        let (live, stats) = (&task["live_progress"], &task["run_stats"]);
        let result = match &status {
            TurnItemStatus::Completed => (s(task, "final_response"))
                .map(|text| cut(&self.redaction.scrub_text(text), MAX_RESULT)),
            // The provider's own text is never passed on.
            TurnItemStatus::Failed => Some(super::super::failure::safe(
                self.name(),
                s(task, "error_message"),
                "task failed.",
            )),
            _ => None,
        };
        let prompt = s(task, "description").or_else(|| s(task, "task_summary"));
        Some(Report {
            id: id.to_owned(),
            title: self.line(task, &["task_summary", "name", "agent_type", "category"]),
            progress: (!is_over(&status))
                .then(|| self.line(live, &["last_assistant_line", "activity"]))
                .flatten(),
            detail: SubagentUpdateDetail {
                parent_task_id: self.omo.owners.get(id).cloned(),
                last_tool_name: self.line(live, &["current_tool"]),
                tokens: number(stats, "total_tokens").or_else(|| number(live, "total_tokens")),
                tool_calls: small(stats, "tool_calls").or_else(|| small(live, "tool_calls")),
                duration_ms: number(stats, "runtime_ms"),
                ..Default::default()
            },
            prompt: cut(&self.redaction.scrub_text(prompt.unwrap_or("")), MAX_RESULT),
            result: result.filter(|text| !text.is_empty()),
            model: (s(task, "model")).and_then(super::subagent_detail::one_line_name),
            status,
        })
    }

    fn graph(&self, run: &Value) -> Option<Report> {
        use WorkflowAgentState as Node;
        let id = s(run, "run_id").filter(|id| !id.is_empty())?;
        let (status, state) = match s(run, "status")? {
            "pending" => (TurnItemStatus::Pending, WorkflowRunStatus::Queued),
            "running" => (TurnItemStatus::Running, WorkflowRunStatus::Running),
            "paused" => (TurnItemStatus::Waiting, WorkflowRunStatus::Queued),
            "completed" => (TurnItemStatus::Completed, WorkflowRunStatus::Completed),
            "failed" => (TurnItemStatus::Failed, WorkflowRunStatus::Failed),
            "cancelled" => (TurnItemStatus::Cancelled, WorkflowRunStatus::Cancelled),
            _ => return None,
        };
        let list = |key: &str| run[key].as_array().map(Vec::as_slice).unwrap_or_default();
        let index = |at: usize| u32::try_from(at).unwrap_or(u32::MAX);
        let mut phase_of: HashMap<&str, u32> = HashMap::new();
        let mut phases = Vec::new();
        for (at, wave) in list("waves").iter().enumerate() {
            let nodes = wave["node_ids"].as_array().into_iter().flatten();
            phase_of.extend(nodes.filter_map(Value::as_str).map(|id| (id, index(at))));
            phases.push(WorkflowPhaseSnapshot {
                index: index(at),
                title: format!("Wave {}", at + 1),
                detail: None,
                counts: Default::default(),
            });
        }
        let agents = list("nodes").iter().enumerate().map(|(at, node)| {
            let state = match s(node, "state") {
                Some("running") => Node::Running,
                Some("completed") => Node::Completed,
                Some("failed") => Node::Failed,
                Some("cancelled" | "skipped") => Node::Stopped,
                _ => Node::Queued,
            };
            let failure = s(&node["last_error"], "message").filter(|_| state == Node::Failed);
            WorkflowAgentSnapshot {
                index: index(at),
                label: self.line(node, &["label", "id"]).unwrap_or_default(),
                agent_id: s(node, "task_id").map(str::to_owned),
                phase_index: s(node, "id").and_then(|id| phase_of.get(id)).copied(),
                model: None,
                error: failure.map(|text| {
                    super::super::failure::safe(self.name(), Some(text), "task failed.")
                }),
                last_tool_name: None,
                last_tool_summary: None,
                tokens: None,
                tool_calls: None,
                duration_ms: None,
                state,
            }
        });
        let title = self.line(run, &["name", "run_key"]);
        let mut snapshot = WorkflowRunSnapshot {
            run_id: Some(id.to_owned()),
            workflow_name: title.clone(),
            phases,
            agents: agents.collect(),
            ..WorkflowRunSnapshot::new(id, state)
        };
        snapshot.limit_lists();
        Some(Report {
            id: id.to_owned(),
            status,
            title: title.clone(),
            progress: None,
            detail: SubagentUpdateDetail {
                workflow: Some(snapshot),
                ..Default::default()
            },
            prompt: title.unwrap_or_default(),
            result: None,
            model: None,
        })
    }

    /// An event of one of the engine's extensions. `turn`: the turn that runs, or the last one.
    pub(in crate::pi) fn omo_event(
        &mut self,
        record: &Value,
        turn: Option<&str>,
    ) -> Vec<EngineEvent> {
        let data = &record["data"];
        let list = |key: &str| {
            let entries = data[key].as_array();
            entries.map(|all| &all[..all.len().min(MAX_LISTED)])
        };
        // Every id of the set, also of entries that cannot be read. None: the set was cut.
        let whole = |key: &str, cut: &str, id: &str| -> Option<HashSet<String>> {
            let all = data[key].as_array()?;
            let is_whole = all.len() <= MAX_LISTED && number(data, cut).unwrap_or(0) == 0;
            is_whole.then(|| {
                let ids = all.iter().filter_map(|entry| s(entry, id));
                ids.map(str::to_owned).collect()
            })
        };
        match s(record, "name") {
            Some("omo.task.updated") => {
                let Some(tasks) = list("tasks") else {
                    return Vec::new();
                };
                let reports = tasks.iter().filter_map(|task| self.task(task)).collect();
                let whole = whole("tasks", "truncated_tasks", "task_id");
                self.take_reports(reports, whole, turn, false)
            }
            Some("omo.dag.updated") => {
                let Some(runs) = list("runs") else {
                    return Vec::new();
                };
                self.omo.owners.clear();
                for run in runs {
                    let nodes = run["nodes"].as_array().into_iter().flatten();
                    let tasks = nodes.filter_map(|node| s(node, "task_id"));
                    if let Some(id) = s(run, "run_id") {
                        (self.omo.owners)
                            .extend(tasks.map(|task| (task.to_owned(), id.to_owned())));
                    }
                }
                let reports = runs.iter().filter_map(|run| self.graph(run)).collect();
                let whole = whole("runs", "truncated_runs", "run_id");
                self.take_reports(reports, whole, turn, true)
            }
            _ => Vec::new(),
        }
    }

    fn take_reports(
        &mut self,
        reports: Vec<Report>,
        whole: Option<HashSet<String>>,
        turn: Option<&str>,
        is_graph: bool,
    ) -> Vec<EngineEvent> {
        self.omo.reports += 1;
        let listed = self.omo.reports;
        let (known, had_whole) = match is_graph {
            true => (&mut self.omo.graphs, &mut self.omo.whole_graphs),
            false => (&mut self.omo.tasks, &mut self.omo.whole_tasks),
        };
        let can_tell_new = std::mem::replace(had_whole, whole.is_some());
        let mut known = std::mem::take(known);
        let mut out = Vec::new();
        for report in reports {
            let over = is_over(&report.status);
            let earlier = known.get(&report.id);
            let was_over = earlier.is_some_and(|shown| shown.ended);
            // Its end was told, or it can have ended before this session saw it.
            let is_old = over && (was_over || (earlier.is_none() && !can_tell_new));
            let starts = !over && (was_over || earlier.is_none());
            let same = earlier.is_some_and(|shown| {
                shown.status == report.status
                    && shown.title == report.title
                    && shown.progress == report.progress
                    && shown.detail == report.detail
            });
            let shown = Shown {
                turn: match earlier.filter(|_| !starts) {
                    Some(shown) => shown.turn.clone(),
                    None => turn.map(str::to_owned),
                },
                runs: earlier.map_or(0, |shown| shown.runs)
                    + u32::from(starts || earlier.is_none()),
                ended: over,
                status: report.status,
                title: report.title,
                progress: report.progress,
                detail: report.detail,
                prompt: report.prompt,
                model: report.model,
                listed,
            };
            if !is_old && !same {
                self.show(&report.id, &shown, &mut out);
                if over {
                    self.finish(&report.id, &shown, report.result, &mut out);
                }
            }
            known.insert(report.id, shown);
        }
        // The engine lists all it runs, so what left a whole set no longer runs.
        if let Some(whole) = whole {
            let mut gone: Vec<_> = (known.iter_mut())
                .filter(|(id, shown)| !shown.ended && !whole.contains(*id))
                .collect();
            gone.sort_by_key(|(id, _)| *id);
            for (id, shown) in gone {
                self.interrupt_shown(id, shown, &mut out);
            }
        }
        if known.len() > MAX_KNOWN {
            let mut unlisted: Vec<(bool, u64, String)> = (known.iter())
                .filter(|(_, shown)| shown.listed < listed)
                .map(|(id, shown)| (!shown.ended, shown.listed, id.clone()))
                .collect();
            unlisted.sort();
            for (runs, _, id) in unlisted.into_iter().take(known.len() - MAX_KNOWN) {
                if let Some(mut shown) = known.remove(&id)
                    && runs
                {
                    self.interrupt_shown(&id, &mut shown, &mut out);
                }
            }
        }
        match is_graph {
            true => self.omo.graphs = known,
            false => self.omo.tasks = known,
        }
        self.apply_redaction(out)
    }

    fn show(&self, id: &str, shown: &Shown, out: &mut Vec<EngineEvent>) {
        out.push(EngineEvent::SubagentUpdate {
            turn_id: shown.turn.clone(),
            subagent_id: id.to_owned(),
            status: shown.status.clone(),
            title: shown.title.clone(),
            progress: shown.progress.clone(),
            detail: Some(Box::new(shown.detail.clone())),
        });
    }

    /// The finished row, under the turn it was started in.
    fn finish(
        &mut self,
        id: &str,
        shown: &Shown,
        result: Option<String>,
        out: &mut Vec<EngineEvent>,
    ) {
        let Some(turn) = &shown.turn else {
            return;
        };
        let body = TurnItemBody::Subagent {
            subagent_id: id.to_owned(),
            origin: SubagentOrigin::ProviderNative,
            driver: self.driver.into(),
            provider_instance_id: self.provider_instance_id.clone(),
            child_thread_id: None,
            child_session_id: None,
            model: shown.model.clone(),
            duration_ms: shown.detail.duration_ms,
            prompt: shown.prompt.clone(),
            progress: None,
            result,
            workflow: shown.detail.workflow.clone().map(Box::new),
        };
        let native = match shown.runs {
            1 => format!("task:{id}"),
            again => format!("task:{id}:{again}"),
        };
        let (status, title) = (shown.status.clone(), shown.title.clone());
        out.push(self.emit(turn, &native, status, title, body, None));
    }

    /// Work that ended without a report of its own.
    fn interrupt_shown(&mut self, id: &str, shown: &mut Shown, out: &mut Vec<EngineEvent>) {
        shown.ended = true;
        shown.status = TurnItemStatus::Interrupted;
        shown.progress = None;
        if let Some(run) = &mut shown.detail.workflow {
            run.status = WorkflowRunStatus::Interrupted;
        }
        self.show(id, shown, out);
        self.finish(id, shown, None, out);
    }

    /// The process ends, and with it what it still ran.
    pub(in crate::pi) fn end_omo_work(&mut self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        for is_graph in [false, true] {
            let known = match is_graph {
                true => std::mem::take(&mut self.omo.graphs),
                false => std::mem::take(&mut self.omo.tasks),
            };
            let mut left: Vec<_> = (known.into_iter())
                .filter(|(_, shown)| !shown.ended)
                .collect();
            left.sort_by(|(a, _), (b, _)| a.cmp(b));
            for (id, mut shown) in left {
                self.interrupt_shown(&id, &mut shown, &mut out);
            }
        }
        self.apply_redaction(out)
    }

    /// What `id` names and whether that still runs: a task (true) or a whole graph (false).
    pub(in crate::pi) fn running_omo_work(&self, id: &str) -> Option<bool> {
        let runs = |known: &HashMap<String, Shown>| known.get(id).is_some_and(|shown| !shown.ended);
        if runs(&self.omo.tasks) {
            Some(true)
        } else {
            runs(&self.omo.graphs).then_some(false)
        }
    }

    pub(super) fn set_omo_provider(&mut self, model: &Value) {
        if let Some(provider) = s(model, "provider") {
            self.omo.model_provider = Some(provider.to_owned());
        }
    }

    /// The limits one account reported, when the session's model runs on that account's provider.
    pub(in crate::pi) fn omo_limits(&mut self, account: &Value) -> Option<EngineEvent> {
        let provider = s(account, "provider")?;
        let windows: Vec<ProviderUsageWindow> = (account["windows"].as_array()?.iter())
            .filter_map(|window| {
                let minutes = number(window, "windowMinutes").filter(|n| *n > 0);
                let used = window["usedPercent"].as_f64()?;
                Some(ProviderUsageWindow {
                    id: s(window, "id")?.to_owned(),
                    kind: window_kind(minutes),
                    label: self.line(window, &["label", "id"])?,
                    model_ids: None,
                    used_percent: used.clamp(0.0, 100.0),
                    resets_at: s(window, "resetsAt").map(str::to_owned),
                    window_duration_mins: minutes,
                    exhausted: None,
                    observed_at: None,
                })
            })
            .collect();
        if windows.is_empty() {
            return None;
        }
        let usage = ProviderUsageSnapshot {
            provider_instance_id: self.provider_instance_id.as_str().into(),
            account_id: s(account, "account").map(str::to_owned),
            checked_at: s(account, "reportedAt").map_or_else(super::now, str::to_owned),
            windows,
            status: None,
            status_detail: None,
            credits: None,
            reset_credits: None,
        };
        (self.omo.limits)
            .retain(|(known, old)| known != provider || old.account_id != usage.account_id);
        if self.omo.limits.len() >= MAX_ACCOUNTS {
            self.omo.limits.remove(0);
        }
        self.omo.limits.push((provider.to_owned(), usage));
        self.omo_usage()
    }

    /// The newest limits of the provider the session's model runs on.
    pub(in crate::pi) fn omo_usage(&self) -> Option<EngineEvent> {
        let provider = self.omo.model_provider.as_ref()?;
        let mut newest = self.omo.limits.iter().rev();
        let (_, usage) = newest.find(|(known, _)| known == provider)?;
        Some(EngineEvent::ProviderUsage {
            usage: usage.clone(),
        })
    }

    /// When the used-up limit of the model's provider ends: the last one to end, if there are several.
    pub(super) fn omo_reset_at(&self) -> Option<String> {
        let EngineEvent::ProviderUsage { usage } = self.omo_usage()? else {
            return None;
        };
        (usage.windows.into_iter())
            .filter(|window| window.used_percent >= 100.0)
            .filter_map(|window| window.resets_at.filter(|at| at.ends_with('Z')))
            .max()
    }
}

#[cfg(test)]
#[path = "omo_work_tests.rs"]
mod tests;
