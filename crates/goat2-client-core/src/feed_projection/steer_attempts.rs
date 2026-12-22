//! Attempts cut off by a steer: the "Superseded attempt · Cut off by a steer" row of
//! apps/web/src/components/chat/MessagesTimeline.tsx, folded by deriveSupersededAttemptFolds
//! (apps/web/src/timeline/messages-timeline/turnFolds.ts).
//!
//! In a GOAT 2 log a run is one attempt. A message sent with mode "interrupt" while a run works
//! stops that run and starts the next one with the message, so the stopped run is the attempt that
//! was cut off. A plain steer (mode "steer") joins the running turn, which goes on: it cuts nothing
//! off. A run a person stopped, or that finished or failed by itself, was not cut off either.

use std::collections::{HashMap, HashSet};

use goat2_contracts::is_substantive_assistant_reply_text;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::is_placeholder_reply;

type Line = Map<String, Value>;

/// One attempt that a steer cut off, as a collapsed row that hides the attempt's work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectedSteerCutAttempt {
    /// "attempt:<runId>", the same id the web timeline gives the run's attempt.
    pub attempt_id: String,
    pub run_id: String,
    /// The message that cut the attempt off.
    pub steer_input_id: String,
    /// The run that took over; None while it has not started or is not in these lines.
    pub superseded_by_run_id: Option<String>,
    /// The row stands in front of this item, the first hidden one.
    pub anchor_item_id: String,
    /// Items the collapsed row hides, in log order. The attempt's other items stay visible.
    pub hidden_item_ids: Vec<String>,
    /// When the first hidden item started (or finished, when its start is unknown).
    pub created_at: Option<String>,
    /// When the attempt was cut off.
    pub cut_at: Option<String>,
}

fn text<'a>(line: &'a Line, key: &str) -> Option<&'a str> {
    let value = line.get(key)?.as_str()?.trim();
    (!value.is_empty()).then_some(value)
}

fn ids(value: Option<&Value>) -> impl Iterator<Item = &str> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

struct Attempt<'a> {
    run_id: &'a str,
    items: Vec<(&'a Line, Option<&'a str>)>,
    /// The first interrupting message accepted while the run worked.
    interrupted_by: Option<&'a str>,
    cut_at: Option<&'a str>,
    cut: bool,
}

#[derive(Default)]
struct AttemptFold<'a> {
    attempts: Vec<Attempt<'a>>,
    by_run: HashMap<&'a str, usize>,
    active: Option<&'a str>,
    /// The run each message started.
    started: HashMap<&'a str, &'a str>,
}

impl<'a> AttemptFold<'a> {
    fn attempt(&mut self, run_id: &'a str) -> &mut Attempt<'a> {
        let index = *self.by_run.entry(run_id).or_insert_with(|| {
            self.attempts.push(Attempt {
                run_id,
                items: Vec::new(),
                interrupted_by: None,
                cut_at: None,
                cut: false,
            });
            self.attempts.len() - 1
        });
        &mut self.attempts[index]
    }

    fn interrupt(&mut self, input: &'a Line) {
        if text(input, "mode") == Some("interrupt")
            && let Some(input_id) = text(input, "inputId")
            && let Some(run_id) = self.active
        {
            self.attempt(run_id).interrupted_by.get_or_insert(input_id);
        }
    }

    fn apply(&mut self, line: &'a Line) {
        match text(line, "type").unwrap_or_default() {
            "checkpoint" => {
                let Some(fold) = line.get("fold").and_then(Value::as_object) else {
                    return;
                };
                self.active = text(fold, "activeRunId");
                let queued = fold.get("queuedInputs").and_then(Value::as_array);
                for input in queued.into_iter().flatten().filter_map(Value::as_object) {
                    self.interrupt(input);
                }
            }
            "input.accepted" => self.interrupt(line),
            "run.started" => {
                self.active = text(line, "runId");
                if let Some(run_id) = self.active {
                    self.attempt(run_id);
                    for input_id in ids(line.get("inputIds")) {
                        self.started.insert(input_id, run_id);
                    }
                }
            }
            "run.finished" => {
                let Some(run_id) = text(line, "runId") else {
                    return;
                };
                if self.active == Some(run_id) {
                    self.active = None;
                }
                // The host names who stopped a run only for a real stop. An interrupting message
                // redirects the run, so its line names no one.
                let redirected = text(line, "outcome") == Some("interrupted")
                    && text(line, "stoppedBy").is_none();
                let attempt = self.attempt(run_id);
                attempt.cut = redirected && attempt.interrupted_by.is_some();
                attempt.cut_at = text(line, "at");
            }
            "item.completed" => {
                if let Some(item) = line.get("item").and_then(Value::as_object)
                    && let Some(run_id) = text(line, "runId").or_else(|| text(item, "runId"))
                {
                    self.attempt(run_id).items.push((item, text(line, "at")));
                }
            }
            _ => {}
        }
    }
}

/// A reply worth reading by itself. An attempt that holds one is not folded.
fn is_retained_reply(item: &Line) -> bool {
    if text(item, "type") != Some("assistant_message") {
        return false;
    }
    match text(item, "phase") {
        Some(phase) => phase == "final_answer",
        None => {
            let reply = text(item, "text").unwrap_or_default();
            text(item, "status") == Some("completed")
                && !is_placeholder_reply(reply)
                && is_substantive_assistant_reply_text(reply)
        }
    }
}

/// A message the agent showed to the person with goat_message_show, by itself or through goat_call.
fn shows_message(item: &Line) -> bool {
    let tool = text(item, "toolName").unwrap_or_default();
    let path = item
        .get("input")
        .and_then(Value::as_object)
        .and_then(|input| text(input, "path"));
    text(item, "status") == Some("completed")
        && (tool.ends_with("goat_message_show")
            || (tool.ends_with("goat_call")
                && matches!(path, Some("message.show" | "goat_message_show"))))
}

/// Items the row never hides: what a person wrote, cards that are still useful or answerable, and
/// host notices.
fn stays_visible(item: &Line) -> bool {
    match text(item, "type").unwrap_or_default() {
        "user_message" | "handoff" | "thread_created" | "system_notice" => true,
        "subagent" => matches!(
            text(item, "status"),
            Some("pending" | "running" | "waiting")
        ),
        "dynamic_tool" => {
            let has_card = |meta: &Line| {
                ["htmlRender", "goatMcpApp"]
                    .iter()
                    .any(|key| meta.get(*key).is_some_and(|card| !card.is_null()))
            };
            item.get("outputMeta")
                .and_then(Value::as_object)
                .is_some_and(has_card)
                || shows_message(item)
        }
        _ => false,
    }
}

/// Lists the attempts a steer cut off, oldest first, from a thread's own log lines in any order.
///
/// An attempt whose start is not in the lines still counts when a checkpoint names it as the active
/// run. A run with an error item keeps its own failure presentation and is left out, as on the web.
pub fn project_steer_cut_attempts(lines: &[&Line]) -> Vec<ProjectedSteerCutAttempt> {
    let mut ordered: Vec<(u64, usize, &Line)> = Vec::with_capacity(lines.len());
    let mut seen = HashSet::new();
    let mut last_seq = 0;
    for (index, line) in lines.iter().enumerate() {
        let seq = line.get("seq").and_then(Value::as_u64);
        // Overlapping pages repeat lines.
        if seq.is_some_and(|seq| !seen.insert(seq)) {
            continue;
        }
        last_seq = seq.unwrap_or(last_seq);
        ordered.push((last_seq, index, line));
    }
    ordered.sort_by_key(|(seq, index, _)| (*seq, *index));

    let mut fold = AttemptFold::default();
    for (_, _, line) in ordered {
        fold.apply(line);
    }

    let started = fold.started;
    fold.attempts
        .iter()
        .filter(|attempt| attempt.cut)
        .filter_map(|attempt| {
            let steer_input_id = attempt.interrupted_by?;
            let keeps_own_view = attempt
                .items
                .iter()
                .any(|(item, _)| is_retained_reply(item) || text(item, "type") == Some("error"));
            if keeps_own_view {
                return None;
            }
            let hidden: Vec<_> = attempt
                .items
                .iter()
                .filter(|(item, _)| !stays_visible(item))
                .filter_map(|(item, at)| Some((text(item, "id")?, *item, *at)))
                .collect();
            let (anchor_item_id, first, first_at) = *hidden.first()?;
            Some(ProjectedSteerCutAttempt {
                attempt_id: format!("attempt:{}", attempt.run_id),
                run_id: attempt.run_id.to_owned(),
                steer_input_id: steer_input_id.to_owned(),
                superseded_by_run_id: started
                    .get(steer_input_id)
                    .map(|run_id| (*run_id).to_owned()),
                anchor_item_id: anchor_item_id.to_owned(),
                hidden_item_ids: hidden.iter().map(|(id, _, _)| (*id).to_owned()).collect(),
                created_at: text(first, "startedAt").or(first_at).map(str::to_owned),
                cut_at: attempt.cut_at.map(str::to_owned),
            })
        })
        .collect()
}
