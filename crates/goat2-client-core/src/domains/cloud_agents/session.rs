//! The list and the page of sessions.

use goat2_contracts::{
    CloudAgentDiffStats, CloudAgentLifecycle, CloudAgentProviderOverview, CloudAgentResourceSample,
    CloudAgentSessionState, CloudAgentTimelineEntry, CloudAgentTimelineMode,
};
use serde::Serialize;

use super::actions::{self, CloudActionView, CloudSessionNotice};
use super::badge::{CloudBadge, CloudBadgeTone, badge};
use super::{choice, page};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSessionView {
    pub id: String,
    pub provider_id: String,
    pub provider_instance_id: String,
    /// The account's name on that machine.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The message is GOAT's own note, so it is not shown as the agent's words.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub message_is_note: bool,
    pub badge: CloudBadge,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<CloudSessionNotice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request_url: Option<String>,
    pub keep_awake: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spent_cents: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_cost_cents: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resources: Option<CloudAgentResourceSample>,
    /// The model and effort the start named. Absent: the provider's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_stats: Option<CloudAgentDiffStats>,
    /// How much of the conversation the machine gets. Absent: an older machine does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<CloudAgentTimelineMode>,
    /// The conversation, oldest first. Only the answer about one session has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeline: Option<Vec<CloudAgentTimelineEntry>>,
    pub actions: Vec<CloudActionView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_prompt_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentsProjection {
    /// In the order the machine sent them, newest first.
    pub sessions: Vec<CloudSessionView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// Sessions of this page that wait for a person.
    pub needs_you: u32,
    /// Sessions of this page that work now.
    pub working: u32,
}

pub(super) fn project(
    sessions: &[CloudAgentSessionState],
    next_cursor: Option<String>,
    providers: &[CloudAgentProviderOverview],
) -> CloudAgentsProjection {
    let sessions: Vec<_> = sessions
        .iter()
        .map(|state| view(state, providers))
        .collect();
    let count = |tone| {
        let found = sessions.iter().filter(|view| view.badge.tone == tone);
        u32::try_from(found.count()).unwrap_or(u32::MAX)
    };
    CloudAgentsProjection {
        needs_you: count(CloudBadgeTone::NeedsYou),
        working: count(CloudBadgeTone::Working),
        sessions,
        next_cursor,
    }
}

fn view(
    state: &CloudAgentSessionState,
    providers: &[CloudAgentProviderOverview],
) -> CloudSessionView {
    let provider = (providers.iter()).find(|provider| provider.provider_id == state.provider_id);
    let account = provider.and_then(|provider| {
        (provider.accounts.iter())
            .find(|account| account.provider_instance_id == state.provider_instance_id)
    });
    let can = provider.and_then(|provider| choice::capabilities(provider, account));
    let ended = matches!(
        state.lifecycle,
        CloudAgentLifecycle::Expired | CloudAgentLifecycle::Failed
    );
    CloudSessionView {
        id: state.id.clone(),
        provider_id: state.provider_id.as_str().to_owned(),
        provider_instance_id: state.provider_instance_id.as_str().to_owned(),
        account_name: account.and_then(|account| account.display_name.clone()),
        title: state.title.clone(),
        repository: state.repository.clone(),
        branch: state.branch.clone(),
        message: state.message.clone(),
        message_is_note: state.message_is_note == Some(true),
        badge: badge(&state.lifecycle),
        notice: actions::notice(state, can),
        url: page(state.url.as_deref()),
        pull_request_url: page(state.pull_request_url.as_deref()),
        keep_awake: !ended && state.keep_awake == Some(true),
        spent_cents: state.spent_cents,
        max_cost_cents: state.max_cost_cents,
        resources: state.resources.clone(),
        model: state.model.clone(),
        effort: state.effort.clone(),
        diff_stats: state.diff_stats.clone(),
        conversation: can.and_then(|can| can.timeline.clone()),
        timeline: None,
        actions: actions::actions(state, can),
        last_prompt_at: state.last_prompt_at.clone(),
        completed_at: state.completed_at.clone(),
        created_at: state.created_at.clone(),
        updated_at: state.updated_at.clone(),
    }
}
