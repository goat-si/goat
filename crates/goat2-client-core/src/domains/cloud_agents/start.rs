//! The requests of a start: the check of the repository and the start itself, built from the choice and the accounts as they are now.
//!
//! A start is refused here when the choice is gone or the repository was not found reachable. The app then has nothing it could send.

use goat2_contracts::{
    CLOUD_AGENT_MAX_PROMPT, CloudAgentPreflightRequest, CloudAgentProviderOverview,
    CloudAgentRepoTarget, CloudAgentRequest, CloudAgentSpawnRequest,
};
use serde::{Deserialize, Serialize};

use super::answer::CloudStepOutcome;
use super::choice::{self, CloudAccountRef, CloudChoiceProblem, CloudStartChoice};
use super::preflight::CloudPreflightState;
use super::{CloudAgentsError, read, request};

/// The longest title, in characters.
const MAX_TITLE: usize = 200;

/// The repository a session works in, as `github.com/owner/name`. Without a branch the provider takes the default one.
#[derive(Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Place {
    repository: String,
    #[serde(default)]
    branch: Option<String>,
}

/// What a check said, with what was asked. It counts for no other account, repository or branch.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Checked {
    account: CloudAccountRef,
    place: Place,
    state: CloudPreflightState,
}

#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Step {
    /// The provider names the account's models while it is asked, so a model that is gone does not stop it.
    Check {
        choice: CloudStartChoice,
        place: Place,
        /// Ask the provider again.
        #[serde(default)]
        refresh: bool,
    },
    Start {
        choice: CloudStartChoice,
        message: String,
        /// Absent: the agent gets an empty folder.
        #[serde(default)]
        place: Option<Place>,
        #[serde(default)]
        check: Option<Checked>,
        /// A person agreed to start although the access could not be verified.
        #[serde(default)]
        is_agreed: bool,
    },
}

/// Why a start is refused before it is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudStartRefusal {
    Choice(CloudChoiceProblem),
    NoMessage,
    /// A secret of GOAT stays on the machine.
    SecretInMessage,
    MessageTooLong,
    NotChecked,
    RepositoryBlocked,
    RepositoryUnverified,
}

impl CloudStartRefusal {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Choice(problem) => problem.code(),
            Self::NoMessage => "no_message",
            Self::SecretInMessage => "secret_in_message",
            Self::MessageTooLong => "message_too_long",
            Self::NotChecked => "not_checked",
            Self::RepositoryBlocked => "repository_blocked",
            Self::RepositoryUnverified => "repository_unverified",
        }
    }
}

/// What to do about an earlier start without a definite answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudStartRetry {
    /// Send with a new id.
    New,
    /// Send with the id of the earlier start, which the computer never runs twice.
    Repeat,
    /// The earlier one may run and cost money. A person has to say that this one is meant as another.
    Ask,
}

impl CloudStartRetry {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Repeat => "repeat",
            Self::Ask => "ask",
        }
    }
}

/// The first line, as the window names a session too.
fn title(message: &str) -> Option<String> {
    let line = message.trim().lines().next().unwrap_or_default();
    let title: String = line.chars().take(MAX_TITLE).collect();
    Some(title.trim().to_owned()).filter(|title| !title.is_empty())
}

fn repo(place: Place) -> CloudAgentRepoTarget {
    CloudAgentRepoTarget {
        remote_url: Some(format!("https://{}", place.repository)),
        branch: place.branch,
    }
}

fn refuse(refusal: CloudStartRefusal) -> CloudAgentsError {
    CloudAgentsError::StartRefused(refusal)
}

pub(super) fn start(
    step_json: &str,
    providers: &[CloudAgentProviderOverview],
) -> Result<String, CloudAgentsError> {
    let step: Step = read("the step", step_json).map_err(CloudAgentsError::InvalidRequest)?;
    request::write(&match step {
        Step::Check {
            choice,
            place,
            refresh,
        } => {
            let account = allowed(providers, choice, |problem| {
                !matches!(
                    problem,
                    CloudChoiceProblem::ModelGone | CloudChoiceProblem::EffortGone
                )
            })?
            .0;
            CloudAgentRequest::Preflight {
                input: CloudAgentPreflightRequest {
                    provider_id: account.provider_id,
                    provider_instance_id: Some(account.provider_instance_id),
                    repos: vec![repo(place)],
                    refresh,
                    include_alternatives: false,
                },
            }
        }
        Step::Start {
            choice,
            message,
            place,
            check,
            is_agreed,
        } => {
            let (account, choice) = allowed(providers, choice, |_| true)?;
            let check = check
                .filter(|check| check.account == account && Some(&check.place) == place.as_ref());
            let refusal = if message.trim().is_empty() {
                Some(CloudStartRefusal::NoMessage)
            } else if message.contains("[secret:") {
                Some(CloudStartRefusal::SecretInMessage)
            } else if message.chars().count() > CLOUD_AGENT_MAX_PROMPT {
                Some(CloudStartRefusal::MessageTooLong)
            } else if place.is_none() {
                None
            } else {
                match check.map(|check| check.state) {
                    None => Some(CloudStartRefusal::NotChecked),
                    Some(CloudPreflightState::Blocked) => {
                        Some(CloudStartRefusal::RepositoryBlocked)
                    }
                    Some(CloudPreflightState::Unverified) if !is_agreed => {
                        Some(CloudStartRefusal::RepositoryUnverified)
                    }
                    Some(_) => None,
                }
            };
            if let Some(refusal) = refusal {
                return Err(refuse(refusal));
            }
            CloudAgentRequest::Spawn {
                input: CloudAgentSpawnRequest {
                    provider_id: account.provider_id,
                    // Always named, so an account the person did not see is never charged.
                    provider_instance_id: Some(account.provider_instance_id),
                    title: title(&message),
                    prompt: message,
                    repos: place.map(repo).into_iter().collect(),
                    model: choice.model.map(|model| model.id),
                    effort: choice.effort,
                    vm_preset: None,
                    operating_system: None,
                    max_cost_cents: None,
                },
            }
        }
    })
}

/// The account and the choice, unless something about them `stops` the step.
fn allowed(
    providers: &[CloudAgentProviderOverview],
    choice: CloudStartChoice,
    stops: impl Fn(CloudChoiceProblem) -> bool,
) -> Result<(CloudAccountRef, CloudStartChoice), CloudAgentsError> {
    // A step names the account the person saw. Without one, none is proposed here.
    let account = (choice.account.clone())
        .ok_or_else(|| refuse(CloudStartRefusal::Choice(CloudChoiceProblem::NoAccount)))?;
    let form = choice::form(providers, choice, None);
    match form.problem.filter(|problem| stops(*problem)) {
        Some(problem) => Err(refuse(CloudStartRefusal::Choice(problem))),
        None => Ok((account, form.choice)),
    }
}

/// `held` is the outcome of the earlier start. `is_same` says that its request was the same.
pub fn cloud_start_retry(held: Option<CloudStepOutcome>, is_same: bool) -> CloudStartRetry {
    match held {
        None => CloudStartRetry::New,
        Some(CloudStepOutcome::Lost) if is_same => CloudStartRetry::Repeat,
        Some(_) => CloudStartRetry::Ask,
    }
}
