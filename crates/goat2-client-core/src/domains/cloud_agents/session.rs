//! The list and the page of sessions.

use goat2_contracts::{
    CloudAgentLifecycle, CloudAgentProviderOverview, CloudAgentResourceSample,
    CloudAgentSessionState,
};
use serde::Serialize;

use super::actions::{self, CloudActionView, CloudSessionNotice};
use super::badge::{CloudBadge, CloudBadgeTone, badge};
use super::page;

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
    pub actions: Vec<CloudActionView>,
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
    // An account can do less than its provider, depending on how it signs in.
    let can = provider
        .filter(|provider| provider.available)
        .and_then(|provider| {
            (account.and_then(|account| account.capabilities.as_ref()))
                .or(provider.capabilities.as_ref())
        });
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
        badge: badge(&state.lifecycle),
        notice: actions::notice(state, can),
        url: page(state.url.as_deref()),
        pull_request_url: page(state.pull_request_url.as_deref()),
        keep_awake: !ended && state.keep_awake == Some(true),
        spent_cents: state.spent_cents,
        max_cost_cents: state.max_cost_cents,
        resources: state.resources.clone(),
        actions: actions::actions(state, can),
        created_at: state.created_at.clone(),
        updated_at: state.updated_at.clone(),
    }
}
