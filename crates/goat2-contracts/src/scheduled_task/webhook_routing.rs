//! Routing of webhook routines: semantic filter, delivery mode and coalescing. The field names are those of the
//! `schedule.create` and `schedule.update` MCP tools, so every surface shares one shape.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Most characters of a semantic filter instruction.
pub const WEBHOOK_SEMANTIC_INSTRUCTION_MAX_CHARS: usize = 2_000;
/// Longest time, in seconds, a rotated webhook secret or URL token may keep working (7 days).
pub const WEBHOOK_ROTATION_GRACE_MAX_SECONDS: u32 = 604_800;
/// Most bytes of the edited body a replay may send.
pub const WEBHOOK_REPLAY_BODY_MAX_BYTES: usize = 65_536;

/// A plain-language condition a model checks for each event, after the JSON-path filters pass.
#[derive(Debug, Clone, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScheduledTaskSemanticFilter {
    /// What the event must be about, such as "a failed deploy of the api service".
    #[serde(deserialize_with = "instruction")]
    #[schemars(length(min = 1, max = 2000), regex(pattern = r"\S"))]
    pub instruction: String,
    /// How sure the model must be (0 to 1). Omitted: 0.7.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "confidence"
    )]
    #[ts(optional)]
    #[schemars(range(min = 0.0, max = 1.0))]
    pub min_confidence: Option<f64>,
    /// The model that checks events. Omitted: the host's background text model.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "model"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub model: Option<String>,
}

impl PartialEq for ScheduledTaskSemanticFilter {
    fn eq(&self, other: &Self) -> bool {
        self.instruction == other.instruction
            && self.min_confidence.map(f64::to_bits) == other.min_confidence.map(f64::to_bits)
            && self.model == other.model
    }
}

impl Eq for ScheduledTaskSemanticFilter {}

fn instruction<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let text = String::deserialize(d)?;
    if text.trim().is_empty() || text.chars().count() > WEBHOOK_SEMANTIC_INSTRUCTION_MAX_CHARS {
        return Err(serde::de::Error::custom(
            "semanticFilter.instruction must be 1 to 2000 characters",
        ));
    }
    Ok(text)
}

fn confidence<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    let value = Option::<f64>::deserialize(d)?;
    if value.is_some_and(|v| !(0.0..=1.0).contains(&v)) {
        return Err(serde::de::Error::custom(
            "semanticFilter.minConfidence must be a number from 0 to 1",
        ));
    }
    Ok(value)
}

fn model<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = Option::<String>::deserialize(d)?;
    if value
        .as_deref()
        .is_some_and(|v| v.is_empty() || v.chars().count() > 256)
    {
        return Err(serde::de::Error::custom(
            "semanticFilter.model must be 1 to 256 characters",
        ));
    }
    Ok(value)
}

/// What an admitted webhook event does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledTaskWebhookDeliveryMode {
    /// Start an agent turn with the rendered prompt.
    Run,
    /// Post the rendered template to the routine's bound thread without a model call.
    Post,
}

/// What a coalescing window hands to its run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduledTaskWebhookCoalesceMode {
    /// The newest event of the window.
    Latest,
    /// Every event of the window, together.
    Batch,
}
