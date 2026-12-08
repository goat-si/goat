//! Bounded, redacted traces of Claude subagent runs (model, steps, duration).

use super::*;

pub(super) const MAX_SUBAGENT_TRACES: usize = 256;
pub(super) const MAX_SUBAGENT_STEPS: usize = 128;

#[derive(Debug, Clone)]
pub(super) struct SubagentTraceStep {
    pub(super) kind: goat2_contracts::SubagentStepKind,
    pub(super) at_ms: i64,
    pub(super) model: Option<String>,
    pub(super) text: Option<String>,
    pub(super) tools: Vec<String>,
    pub(super) error: bool,
}

#[derive(Debug, Clone)]
pub(super) struct SubagentTrace {
    pub(super) started_ms: i64,
    pub(super) last_ms: i64,
    pub(super) model: Option<String>,
    pub(super) result: Option<String>,
    pub(super) steps: Vec<SubagentTraceStep>,
    pub(super) truncated: bool,
}

pub(super) fn sanitize_subagent_name(raw: &str, max_utf16: usize) -> Option<String> {
    let mut out = String::new();
    let mut used = 0usize;
    let mut last_space = false;
    for ch in raw.chars() {
        let mapped = if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
            ' '
        } else {
            ch
        };
        if mapped.is_whitespace() {
            if out.is_empty() || last_space {
                continue;
            }
            if used + 1 > max_utf16 {
                break;
            }
            out.push(' ');
            used += 1;
            last_space = true;
        } else {
            let w = mapped.len_utf16();
            if used + w > max_utf16 {
                break;
            }
            out.push(mapped);
            used += w;
            last_space = false;
        }
    }
    let trimmed = out.trim().to_owned();
    (!trimmed.is_empty() && trimmed.encode_utf16().count() <= max_utf16).then_some(trimmed)
}

pub(super) fn cut_subagent_step_text(text: &str) -> (String, bool) {
    let max = goat2_contracts::limits::SUBAGENT_STEP_TEXT_MAX_UTF16;
    if text.encode_utf16().count() <= max {
        return (text.to_owned(), false);
    }
    let marker = goat2_contracts::limits::TOOL_OUTPUT_TRUNCATED_MARKER;
    let budget = max.saturating_sub(marker.encode_utf16().count());
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = ch.len_utf16();
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str(marker);
    (out, true)
}

impl SubagentTrace {
    pub(super) fn new(started_ms: i64, model: Option<String>, prompt: Option<&str>) -> Self {
        let mut steps = Vec::new();
        let mut truncated = false;
        if let Some(prompt) = prompt.map(str::trim).filter(|p| !p.is_empty()) {
            let (text, cut) = cut_subagent_step_text(prompt);
            truncated |= cut;
            steps.push(SubagentTraceStep {
                kind: goat2_contracts::SubagentStepKind::Input,
                at_ms: started_ms,
                model: None,
                text: Some(text),
                tools: Vec::new(),
                error: false,
            });
        }
        Self {
            started_ms,
            last_ms: started_ms,
            model,
            result: None,
            steps,
            truncated,
        }
    }

    pub(super) fn push_step(&mut self, step: SubagentTraceStep) {
        self.last_ms = self.last_ms.max(step.at_ms);
        if self.steps.len() >= MAX_SUBAGENT_STEPS {
            self.steps.remove(0);
            self.truncated = true;
        }
        self.steps.push(step);
    }

    pub(super) fn to_detail(
        &self,
        scrub: &dyn Fn(&str) -> String,
    ) -> goat2_engine_api::SubagentDetail {
        use goat2_contracts::{
            SubagentActivity, SubagentStep, limits::SUBAGENT_ACTIVITY_MAX_BYTES,
        };
        let mut total = 32usize;
        let mut steps = Vec::new();
        let mut truncated = self.truncated;
        for step in self.steps.iter().rev() {
            let text = step.text.as_deref().map(|t| {
                let s = scrub(t);
                let (bounded, cut) = cut_subagent_step_text(&s);
                if cut {
                    truncated = true;
                }
                bounded
            });
            let tools: Vec<String> = step
                .tools
                .iter()
                .take(16)
                .filter_map(|t| sanitize_subagent_name(&scrub(t), 200))
                .collect();
            let at = serde_json::from_value(Value::String(util::rfc3339_ms(step.at_ms))).ok();
            let kept = SubagentStep {
                kind: step.kind.clone(),
                at,
                model: step
                    .model
                    .as_deref()
                    .and_then(|m| sanitize_subagent_name(m, 200)),
                text,
                tools: (!tools.is_empty()).then_some(tools),
                error: step.error.then_some(true),
            };
            let Ok(bytes) = serde_json::to_vec(&kept) else {
                truncated = true;
                continue;
            };
            if total + bytes.len() + 1 > SUBAGENT_ACTIVITY_MAX_BYTES {
                truncated = true;
                break;
            }
            total += bytes.len() + 1;
            steps.push(kept);
        }
        if steps.len() < self.steps.len() {
            truncated = true;
        }
        steps.reverse();
        let duration_ms =
            (self.last_ms > self.started_ms).then(|| (self.last_ms - self.started_ms) as u64);
        goat2_engine_api::SubagentDetail {
            activity: SubagentActivity { steps, truncated },
            result: self.result.as_deref().map(scrub),
            model: self
                .model
                .as_deref()
                .and_then(|m| sanitize_subagent_name(m, 200)),
            duration_ms,
        }
    }
}
