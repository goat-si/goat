//! The steps of this session's native subagents, kept while their updates arrive so that a person
//! can open a subagent before and after it ends ([EngineSession::read_subagent_detail]).
//!
//! [EngineSession::read_subagent_detail]: goat2_engine_api::EngineSession::read_subagent_detail
use super::{Translator, content, s};
use crate::event_redaction::EngineRedaction;
use goat2_contracts::{
    IsoDateTime, SubagentActivity, SubagentStep, SubagentStepKind,
    limits::{
        SUBAGENT_ACTIVITY_MAX_BYTES, SUBAGENT_STEP_TEXT_MAX_UTF16, TOOL_OUTPUT_TRUNCATED_MARKER,
    },
};
use goat2_engine_api::{SubagentDetail, time::rfc3339_ms};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};

/// Subagents kept per session. The one first seen the longest ago goes first, a finished one before
/// a running one.
const MAX_AGENTS: usize = 64;
const MAX_STEPS: usize = 128;
const MAX_RESULT_CHARS: usize = 10_000;
/// The contract's limits for a step's tool names, and for one name.
const MAX_STEP_TOOLS: usize = 16;
const MAX_NAME_UTF16: usize = 200;
/// `{"steps":[],"truncated":false}`.
const EMPTY_BYTES: usize = 32;

/// A one-line name as the contract takes it.
pub(super) fn one_line_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    let valid = !name.is_empty()
        && name.encode_utf16().count() <= MAX_NAME_UTF16
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'));
    valid.then(|| name.to_owned())
}

#[derive(Default)]
struct Agent {
    /// Oldest first, each with its size on the wire.
    steps: VecDeque<(SubagentStep, usize)>,
    bytes: usize,
    truncated: bool,
    /// Messages of the child already read. Every update repeats the ones before it.
    read: usize,
    /// The tool and text a child last said it was at.
    at: (Option<String>, Option<String>),
    model: Option<String>,
    result: Option<String>,
    duration_ms: Option<u64>,
    ended: bool,
}

#[derive(Default)]
pub(super) struct SubagentDetails {
    agents: HashMap<String, Agent>,
    order: VecDeque<String>,
}

impl SubagentDetails {
    fn agent(&mut self, item_id: &str) -> &mut Agent {
        if !self.agents.contains_key(item_id) {
            if self.order.len() >= MAX_AGENTS {
                let ended = |id: &String| self.agents.get(id).is_none_or(|agent| agent.ended);
                let oldest = self.order.iter().position(ended).unwrap_or(0);
                if let Some(id) = self.order.remove(oldest) {
                    self.agents.remove(&id);
                }
            }
            self.order.push_back(item_id.to_owned());
        }
        self.agents.entry(item_id.to_owned()).or_default()
    }

    /// One child of a subagent tool's result: its messages, or where it says it is without them.
    /// `text` is what its finished item shows.
    pub(super) fn result(
        &mut self,
        item_id: &str,
        entry: &Value,
        finished: bool,
        text: &str,
        redaction: &EngineRedaction,
    ) {
        let agent = self.agent(item_id);
        match entry.get("messages").and_then(Value::as_array) {
            Some(messages) if !messages.is_empty() => {
                if messages.len() < agent.read {
                    // Another attempt of the child, with its own messages.
                    *agent = Agent::default();
                }
                for message in &messages[agent.read..] {
                    if let Some(step) = message_step(message, redaction) {
                        agent.push(step);
                    }
                }
                agent.read = messages.len();
            }
            // The last update can leave out the messages the ones before it carried.
            _ if agent.read == 0 && entry["progress"].is_object() => {
                agent.at(&entry["progress"], &entry["progress"], redaction);
            }
            _ => {}
        }
        agent.model_name(entry, redaction);
        let duration = entry.get("durationMs").or_else(|| entry.get("duration_ms"));
        agent.duration_ms = duration.and_then(Value::as_u64).or(agent.duration_ms);
        agent.ended = finished;
        if finished && !text.is_empty() {
            let text = redaction.scrub_text(text);
            agent.result = Some(text.chars().take(MAX_RESULT_CHARS).collect());
        }
    }

    /// One child of an asynchronous run, as its status snapshot lists it.
    pub(super) fn listed(&mut self, item_id: &str, node: &Value, redaction: &EngineRedaction) {
        let agent = self.agent(item_id);
        agent.at(&node["activity"], node, redaction);
        agent.model_name(node, redaction);
        let time = |key: &str| node.get(key).and_then(Value::as_u64);
        if let (Some(started), Some(ended)) = (time("startedAt"), time("endedAt")) {
            agent.duration_ms = ended.checked_sub(started);
        }
    }

    fn read(&self, item_id: &str) -> Option<SubagentDetail> {
        let agent = self.agents.get(item_id)?;
        if agent.steps.is_empty() && agent.result.is_none() {
            return None;
        }
        Some(SubagentDetail {
            activity: SubagentActivity {
                steps: agent.steps.iter().map(|(step, _)| step.clone()).collect(),
                truncated: agent.truncated,
            },
            result: agent.result.clone(),
            model: agent.model.clone(),
            duration_ms: agent.duration_ms,
        })
    }
}

impl Agent {
    fn model_name(&mut self, source: &Value, redaction: &EngineRedaction) {
        let name = s(source, "model").and_then(|raw| one_line_name(&redaction.scrub_text(raw)));
        self.model = name.or(self.model.take());
    }

    /// The tool the child runs now and its own progress text, a step each time one of them changes.
    fn at(&mut self, tool: &Value, text: &Value, redaction: &EngineRedaction) {
        let tool = s(tool, "currentTool").and_then(|raw| tool_name(raw, redaction));
        let progress = s(text, "progressText")
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| cut(redaction.scrub_text(text)));
        let new_tool = tool.clone().filter(|_| tool != self.at.0);
        let new_text = progress.clone().filter(|_| progress != self.at.1);
        self.at = (tool, progress);
        if new_tool.is_some() || new_text.is_some() {
            let updated = s_ms(text, "progressUpdatedAt").or_else(|| s_ms(text, "updatedAt"));
            self.push(SubagentStep {
                at: updated.and_then(iso),
                text: new_text,
                tools: new_tool.map(|tool| vec![tool]),
                ..step(SubagentStepKind::Model)
            });
        }
    }

    fn push(&mut self, step: SubagentStep) {
        // A step that does not serialize breaks a limit of the contract.
        let Ok(wire) = serde_json::to_vec(&step) else {
            return;
        };
        let marker = |text: &String| text.ends_with(TOOL_OUTPUT_TRUNCATED_MARKER);
        self.truncated |= step.text.as_ref().is_some_and(marker);
        let size = wire.len() + 1;
        self.bytes += size;
        self.steps.push_back((step, size));
        while self.steps.len() > MAX_STEPS || self.bytes + EMPTY_BYTES > SUBAGENT_ACTIVITY_MAX_BYTES
        {
            let Some((_, size)) = self.steps.pop_front() else {
                return;
            };
            self.bytes -= size;
            self.truncated = true;
        }
    }
}

fn s_ms(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64).filter(|ms| *ms > 0)
}

/// None for a time the contract does not take.
fn iso(ms: i64) -> Option<IsoDateTime> {
    serde_json::from_value(Value::String(rfc3339_ms(ms))).ok()
}

fn step(kind: SubagentStepKind) -> SubagentStep {
    SubagentStep {
        kind,
        at: None,
        model: None,
        text: None,
        tools: None,
        error: None,
    }
}

fn tool_name(raw: &str, redaction: &EngineRedaction) -> Option<String> {
    one_line_name(&redaction.scrub_text(raw))
}

/// A message of the child as a step. A model's error text is left out, as on the subagent's item.
fn message_step(message: &Value, redaction: &EngineRedaction) -> Option<SubagentStep> {
    let kind = match s(message, "role")? {
        "user" => SubagentStepKind::Input,
        "assistant" => SubagentStepKind::Model,
        "toolResult" => SubagentStepKind::ToolOutput,
        _ => return None,
    };
    let mut tools: Vec<String> = Vec::new();
    if kind == SubagentStepKind::Model {
        let blocks = message["content"].as_array().map(Vec::as_slice);
        tools.extend(
            blocks
                .unwrap_or_default()
                .iter()
                .filter(|block| s(block, "type") == Some("toolCall"))
                .filter_map(|block| tool_name(s(block, "name")?, redaction))
                .take(MAX_STEP_TOOLS),
        );
    } else if let Some(name) = s(message, "toolName") {
        tools.extend(tool_name(name, redaction));
    }
    // Redacted before it is cut: a cut inside a secret would leave its first half.
    let text = redaction.scrub_text(&content(&message["content"]));
    let text = (!text.trim().is_empty()).then(|| cut(text));
    if text.is_none() && tools.is_empty() {
        return None;
    }
    let error = kind == SubagentStepKind::ToolOutput && message["isError"] == true;
    Some(SubagentStep {
        at: s_ms(message, "timestamp").and_then(iso),
        model: s(message, "model").and_then(|raw| tool_name(raw, redaction)),
        text,
        tools: (!tools.is_empty()).then_some(tools),
        error: error.then_some(true),
        ..step(kind)
    })
}

/// At most the contract's length, the marker included.
fn cut(text: String) -> String {
    if text.encode_utf16().count() <= SUBAGENT_STEP_TEXT_MAX_UTF16 {
        return text;
    }
    let marker = TOOL_OUTPUT_TRUNCATED_MARKER.encode_utf16().count();
    let mut left = SUBAGENT_STEP_TEXT_MAX_UTF16 - marker;
    let kept: String = text
        .chars()
        .take_while(|c| {
            let fits = c.len_utf16() <= left;
            left = left.saturating_sub(c.len_utf16());
            fits
        })
        .collect();
    format!("{kept}{TOOL_OUTPUT_TRUNCATED_MARKER}")
}

impl Translator {
    pub(in crate::pi) fn subagent_detail(&self, item_id: &str) -> Option<SubagentDetail> {
        self.details.read(item_id)
    }
}

#[cfg(test)]
#[path = "subagent_detail_tests.rs"]
mod tests;
