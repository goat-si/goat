//! Claude's scheduled tasks (cron jobs and `/loop` ticks) that keep a session's process alive.

use super::*;

/// How long past its time a wakeup may still fire.
const WAKEUP_GRACE_MS: i64 = 60_000;

#[derive(Debug)]
struct Scheduled {
    /// A `/loop` tick, which only an active loop ends with a terminal update.
    is_loop: bool,
    tool_use_id: Option<String>,
    /// The task stops counting then, also without a terminal update.
    until_ms: Option<i64>,
}

/// The live scheduled tasks of one Claude process, by task id.
///
/// A `loop` task left by a `ScheduleWakeup` outside any loop belongs to no loop, so nothing ends it
/// and the session would count as busy for good. Its timer is real, though, so it counts until the
/// wakeup is due (plus a grace period) and not at all when that time is unknown. This holds whether
/// the call's result or the task's own frame comes first. Cron and scheduled tasks always count.
#[derive(Debug, Default)]
pub(super) struct ScheduledTasks {
    live: HashMap<String, Scheduled>,
    /// Task ids and `ScheduleWakeup` tool_use ids known to be outside a loop, with their end.
    outside_loop: HashMap<String, Option<i64>>,
}

impl ScheduledTasks {
    pub(super) fn is_scheduled(task: &Value) -> bool {
        matches!(
            task.get("task_type").and_then(Value::as_str),
            Some("cron" | "scheduled" | "scheduled_task" | "loop")
        )
    }

    /// Whether no scheduled task needs the process now.
    pub(super) fn is_empty(&self) -> bool {
        let now = util::now_ms();
        !self
            .live
            .values()
            .any(|task| task.until_ms.is_none_or(|until| until > now))
    }

    pub(super) fn clear(&mut self) {
        self.live.clear();
        self.outside_loop.clear();
    }

    /// Keep one scheduled task frame or roster entry.
    pub(super) fn insert(&mut self, task_id: String, task: &Value) {
        let is_loop = task.get("task_type").and_then(Value::as_str) == Some("loop");
        let tool_use_id = protocol::str_field(task, "tool_use_id");
        let known = [Some(&task_id), tool_use_id.as_ref()]
            .into_iter()
            .flatten()
            .find_map(|id| self.outside_loop.get(id).copied())
            .or_else(|| items::is_outside_loop(task).then(|| hold_until(&Value::Null, Some(task))))
            .filter(|_| is_loop);
        self.live.insert(
            task_id.clone(),
            Scheduled {
                is_loop,
                tool_use_id,
                until_ms: None,
            },
        );
        if let Some(until) = known {
            self.end_at(&task_id, until);
        }
    }

    /// The task is outside a loop: it counts until `until`, or no longer.
    fn end_at(&mut self, task_id: &str, until: Option<i64>) {
        self.outside_loop.insert(task_id.to_owned(), until);
        if until.is_none() {
            self.live.remove(task_id);
        } else if let Some(task) = self.live.get_mut(task_id) {
            task.until_ms = until;
        }
    }

    /// The task ended.
    pub(super) fn remove(&mut self, task_id: &str) {
        self.live.remove(task_id);
        self.outside_loop.remove(task_id);
    }

    /// Claude's whole roster replaces the live tasks. Its entries may lack the `tool_use_id` their
    /// start frame had.
    pub(super) fn replace<'a>(&mut self, tasks: impl Iterator<Item = &'a Value>) {
        let mut before = std::mem::take(&mut self.live);
        for task in tasks.filter(|task| Self::is_scheduled(task)) {
            let Some(task_id) = protocol::str_field(task, "task_id").filter(|id| !id.is_empty())
            else {
                continue;
            };
            let known = before.remove(&task_id).and_then(|old| old.tool_use_id);
            self.insert(task_id.clone(), task);
            if let Some(entry) = self.live.get_mut(&task_id)
                && entry.tool_use_id.is_none()
            {
                entry.tool_use_id = known;
            }
        }
    }

    /// A `ScheduleWakeup` call ran outside any loop: its `loop` task, now or later, ends with it.
    pub(super) fn wakeup_outside_loop(
        &mut self,
        tool_use_id: &str,
        input: &Value,
        structured: Option<&Value>,
    ) {
        let until = hold_until(input, structured);
        self.outside_loop.insert(tool_use_id.to_owned(), until);
        let tied: Vec<String> = self
            .live
            .iter()
            .filter(|(_, task)| task.is_loop && task.tool_use_id.as_deref() == Some(tool_use_id))
            .map(|(id, _)| id.clone())
            .collect();
        for task_id in tied {
            self.end_at(&task_id, until);
        }
    }
}

/// When a wakeup no longer needs the process: its `scheduledFor`, else its delay from now, plus the
/// grace period.
fn hold_until(input: &Value, structured: Option<&Value>) -> Option<i64> {
    let number = |key: &str| {
        [structured, Some(input)]
            .into_iter()
            .flatten()
            .find_map(|value| value.get(key).and_then(Value::as_f64))
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| n as i64)
    };
    number("scheduledFor")
        .or_else(|| {
            number("clampedDelaySeconds")
                .or_else(|| number("delaySeconds"))
                .map(|delay| util::now_ms().saturating_add(delay.saturating_mul(1000)))
        })
        .map(|due| due.saturating_add(WAKEUP_GRACE_MS))
}
