//! What a preflight answer means for a start.

use goat2_contracts::{CloudAgentRepoAccess, CloudAgentRepoPreflight, CloudAgentRepoResult};
use serde::{Deserialize, Serialize};

use super::page;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudPreflightState {
    /// Every repository is reachable.
    Ready,
    /// At least one repository is not.
    Blocked,
    /// Nothing is known to be blocked, and at least one answer is missing.
    Unverified,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudRepoView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub state: CloudPreflightState,
    /// The message key. An access value of a newer host is `unrecognized`.
    pub access: String,
    /// The page where a person can fix it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudPreflightView {
    pub provider_id: String,
    pub provider_instance_id: String,
    pub state: CloudPreflightState,
    pub reachable: u32,
    pub total: u32,
    pub repos: Vec<CloudRepoView>,
    /// Another account that reaches every repository.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_instead: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<String>,
    pub checked_at: String,
}

fn state(access: &CloudAgentRepoAccess) -> CloudPreflightState {
    match access {
        CloudAgentRepoAccess::Accessible => CloudPreflightState::Ready,
        CloudAgentRepoAccess::UnknownUnverified | CloudAgentRepoAccess::Unknown(_) => {
            CloudPreflightState::Unverified
        }
        _ => CloudPreflightState::Blocked,
    }
}

fn repo(result: &CloudAgentRepoResult) -> CloudRepoView {
    let known = result.access.is_known();
    CloudRepoView {
        repository: result.repository.clone(),
        branch: result.branch.clone(),
        state: state(&result.access),
        access: if known {
            result.access.as_str()
        } else {
            "unrecognized"
        }
        .to_owned(),
        action_url: page(result.action_url.as_deref()),
    }
}

pub(super) fn project(preflight: &CloudAgentRepoPreflight) -> CloudPreflightView {
    let repos: Vec<_> = preflight.repo_results.iter().map(repo).collect();
    let count = |state| repos.iter().filter(|repo| repo.state == state).count();
    let reachable = count(CloudPreflightState::Ready);
    let overall = if count(CloudPreflightState::Blocked) > 0 {
        CloudPreflightState::Blocked
    } else if repos.is_empty() || reachable < repos.len() {
        CloudPreflightState::Unverified
    } else {
        CloudPreflightState::Ready
    };
    let other = (preflight.suggested_alternatives.iter())
        .find(|other| other.covers_all && other.provider_id == preflight.provider_id);
    CloudPreflightView {
        provider_id: preflight.provider_id.as_str().to_owned(),
        provider_instance_id: preflight.provider_instance_id.as_str().to_owned(),
        state: overall,
        reachable: u32::try_from(reachable).unwrap_or(u32::MAX),
        total: u32::try_from(repos.len()).unwrap_or(u32::MAX),
        use_instead: (other.filter(|_| overall != CloudPreflightState::Ready))
            .map(|other| other.provider_instance_id.as_str().to_owned()),
        repos,
        retry_at: preflight.retry_at.clone(),
        checked_at: preflight.checked_at.clone(),
    }
}
