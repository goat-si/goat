//! Cloud agents on a phone: how a session looks, what a person can do with it, and the request for each step.
//!
//! The functions are pure and return codes, never display text. The host decides every step again
//! (`goat2-host-cloud`, `control_refusal`). `tests/fixtures/cloud-agents.json` holds the cases that Rust, Swift and Kotlin share.

mod actions;
mod answer;
mod badge;
mod choice;
mod preflight;
mod request;
mod session;
mod start;
mod thread;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_start;

pub use actions::{
    CloudActionConfirm, CloudActionReason, CloudActionView, CloudSessionAction, CloudSessionNotice,
};
pub use answer::{
    CloudStepOutcome, cloud_cost_limit_cents, cloud_refresh_settles, cloud_step_outcome,
};
pub use badge::{CloudBadge, CloudBadgeTone};
pub use choice::{
    CloudAccountRef, CloudAccountStanding, CloudChoiceProblem, CloudEffortState, CloudStartAccount,
    CloudStartChange, CloudStartChoice, CloudStartEffort, CloudStartForm, CloudStartModel,
};
pub use preflight::{CloudPreflightState, CloudPreflightView, CloudRepoView};
pub use request::cloud_agent_request;
pub use session::{CloudAgentsProjection, CloudSessionView};
pub use start::{CloudStartRefusal, CloudStartRetry, cloud_start_retry};
pub use thread::{
    CloudThread, CloudThreadMarks, CloudThreadStatus, cloud_thread, cloud_thread_key, cloud_threads,
};

use goat2_contracts::{CloudAgentProviderOverview, CloudAgentResult};
use serde::Deserialize;
use serde::de::DeserializeOwned;

/// Version of the JSON this module returns.
pub const CLOUD_AGENTS_SCHEMA_VERSION: i32 = 1;
/// The longest input that is read. A full page of sessions is far below it.
const MAX_INPUT_BYTES: usize = 2 * 1024 * 1024;

/// Input that cannot be used. The text names a place in the input and never repeats its content.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CloudAgentsError {
    #[error("{0}")]
    InvalidResult(String),
    #[error("{0}")]
    InvalidRequest(String),
    /// The step can wake a machine and cost money, and nobody said that it may.
    #[error("this step can wake the machine and needs allowWake")]
    WouldWake,
    #[error("nothing was started: {}", .0.code())]
    StartRefused(CloudStartRefusal),
}

impl CloudAgentsError {
    /// Stable code for the FFI envelope.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidResult(_) => "invalid_result",
            Self::InvalidRequest(_) => "invalid_request",
            Self::WouldWake => "would_wake",
            Self::StartRefused(refusal) => refusal.code(),
        }
    }
}

/// serde's own message can quote the input, so only the position is kept.
fn read<T: DeserializeOwned>(what: &str, json: &str) -> Result<T, String> {
    if json.len() > MAX_INPUT_BYTES {
        return Err(format!("{what} is too long"));
    }
    serde_json::from_str(json).map_err(|error| {
        let (line, column) = (error.line(), error.column());
        format!("{what} is not valid at line {line} column {column}")
    })
}

fn read_result(what: &str, json: &str) -> Result<CloudAgentResult, CloudAgentsError> {
    read(what, json).map_err(CloudAgentsError::InvalidResult)
}

/// Whether the machine that sent this `host_status` runs cloud agents. Anything else than `true` is no.
pub fn cloud_agents_available(host_status_json: &str) -> bool {
    read::<serde_json::Value>("the host status", host_status_json)
        .is_ok_and(|status| status.get("cloudAgents") == Some(&serde_json::Value::Bool(true)))
}

/// The sessions of a `sessions` or `session` answer. `overview_json` is the machine's `overview` answer, which says what each
/// provider can do. Empty text means it was not loaded, and then no step is offered.
pub fn project_cloud_agents(
    result_json: &str,
    overview_json: &str,
) -> Result<CloudAgentsProjection, CloudAgentsError> {
    let providers = read_overview(overview_json)?;
    match read_result("the answer", result_json)? {
        CloudAgentResult::Sessions {
            sessions,
            next_cursor,
        } => Ok(session::project(&sessions, next_cursor, &providers)),
        CloudAgentResult::Session { session, timeline } => {
            let session = std::slice::from_ref(session.as_ref());
            let mut shown = session::project(session, None, &providers);
            if let Some(view) = shown.sessions.first_mut() {
                view.timeline = timeline;
            }
            Ok(shown)
        }
        _ => Err(wrong_kind("the answer")),
    }
}

/// The providers of an `overview` answer. None when it was not loaded.
fn read_overview(overview_json: &str) -> Result<Vec<CloudAgentProviderOverview>, CloudAgentsError> {
    if overview_json.trim().is_empty() {
        return Ok(Vec::new());
    }
    match read_result("the overview", overview_json)? {
        CloudAgentResult::Overview { providers } => Ok(providers),
        _ => Err(wrong_kind("the overview")),
    }
}

/// What a `preflight` answer means for a start.
pub fn project_cloud_preflight(result_json: &str) -> Result<CloudPreflightView, CloudAgentsError> {
    match read_result("the answer", result_json)? {
        CloudAgentResult::Preflight { preflight } => Ok(preflight::project(&preflight)),
        _ => Err(wrong_kind("the answer")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FormInput {
    #[serde(default)]
    choice: CloudStartChoice,
    #[serde(default)]
    change: Option<CloudStartChange>,
}

/// The choices of a start after `change`, checked against the machine's `overview` answer as it is now. `input_json` is
/// `{ choice?, change? }`, with the `choice` of the form before.
pub fn cloud_start_form(
    overview_json: &str,
    input_json: &str,
) -> Result<CloudStartForm, CloudAgentsError> {
    let input: FormInput =
        read("the choice", input_json).map_err(CloudAgentsError::InvalidRequest)?;
    let providers = read_overview(overview_json)?;
    Ok(choice::form(&providers, input.choice, input.change))
}

/// The request of a `check` or a `start`. `overview_json` has to be the machine's newest answer: a choice that is gone from it is refused
/// with its code, and never replaced.
pub fn cloud_start_request(
    overview_json: &str,
    step_json: &str,
) -> Result<String, CloudAgentsError> {
    start::start(step_json, &read_overview(overview_json)?)
}

fn wrong_kind(what: &str) -> CloudAgentsError {
    CloudAgentsError::InvalidResult(format!("{what} is of another kind"))
}

/// A page a person can open: https, a host and no sign-in data in the address.
fn page(url: Option<&str>) -> Option<String> {
    let url = url::Url::parse(url?).ok()?;
    let plain = url.username().is_empty() && url.password().is_none();
    (url.scheme() == "https" && url.has_host() && plain).then(|| url.to_string())
}
