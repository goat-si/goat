//! The `request` of a `cloud_agent` command for each thing a client does. A read has no way to ask for a wake.

use goat2_contracts::{CloudAgentControl, CloudAgentPreflightRequest, CloudAgentRequest};
use serde::Deserialize;

use super::actions::CloudSessionAction;
use super::{CloudAgentsError, read};

/// Sessions a phone loads at once.
const PAGE: u32 = 30;

#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Step {
    Overview {},
    List {
        #[serde(default)]
        cursor: Option<String>,
    },
    /// `refresh` asks the provider. The host never wakes a machine for it.
    Open {
        id: String,
        #[serde(default)]
        refresh: bool,
    },
    Preflight {
        input: CloudAgentPreflightRequest,
    },
    Act {
        id: String,
        action: CloudSessionAction,
        /// A person agreed that the machine may start.
        #[serde(default)]
        allow_wake: bool,
        #[serde(default)]
        max_cost_cents: Option<u32>,
    },
}

/// Builds the request as JSON. The host's own rules for the text and the numbers are checked here too.
pub fn cloud_agent_request(step_json: &str) -> Result<String, CloudAgentsError> {
    let step = read("the step", step_json).map_err(CloudAgentsError::InvalidRequest)?;
    let request = match step {
        Step::Overview {} => CloudAgentRequest::Overview {},
        Step::List { cursor } => CloudAgentRequest::Sessions {
            limit: Some(PAGE),
            cursor,
        },
        Step::Open { id, refresh } => CloudAgentRequest::Session { id, refresh },
        Step::Preflight { input } => CloudAgentRequest::Preflight { input },
        Step::Act {
            id,
            action,
            allow_wake,
            max_cost_cents,
        } => {
            if action.wakes() && !allow_wake {
                return Err(CloudAgentsError::WouldWake);
            }
            CloudAgentRequest::Control {
                id,
                control: control(action, max_cost_cents)?,
            }
        }
    };
    write(&request)
}

/// Writes a request the way the host reads it, so its own rules for the text and the numbers hold here too.
pub(super) fn write(request: &CloudAgentRequest) -> Result<String, CloudAgentsError> {
    let invalid = |_| CloudAgentsError::InvalidRequest("the step has an invalid value".to_owned());
    let json = serde_json::to_string(request).map_err(invalid)?;
    serde_json::from_str::<CloudAgentRequest>(&json).map_err(invalid)?;
    Ok(json)
}

fn control(
    action: CloudSessionAction,
    max_cost_cents: Option<u32>,
) -> Result<CloudAgentControl, CloudAgentsError> {
    let invalid = |text: &str| Err(CloudAgentsError::InvalidRequest(text.to_owned()));
    Ok(match (action, max_cost_cents) {
        (CloudSessionAction::RaiseBudget, Some(max_cost_cents)) => {
            CloudAgentControl::RaiseBudgetAndResume { max_cost_cents }
        }
        (CloudSessionAction::RaiseBudget, None) => return invalid("the new cost limit is missing"),
        (_, Some(_)) => return invalid("only raise_budget takes a cost limit"),
        (CloudSessionAction::Wake, None) => CloudAgentControl::Wake {},
        (CloudSessionAction::Sleep, None) => CloudAgentControl::Sleep {},
        (CloudSessionAction::KeepAwake, None) => CloudAgentControl::KeepAwake {},
        (CloudSessionAction::CancelKeepAwake, None) => CloudAgentControl::CancelKeepAwake {},
        (CloudSessionAction::Stop, None) => CloudAgentControl::Stop {},
    })
}
