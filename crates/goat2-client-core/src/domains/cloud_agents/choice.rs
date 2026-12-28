//! What a person can choose for a start: an account, one of its models and an effort of that model.
//!
//! A choice is checked against the accounts as they are now each time. One that is gone stays in view and is named, and nothing starts
//! until the person chooses again. No other model is ever put in its place.

use goat2_contracts::{
    AccountHealthStatus, CloudAgentAccountAccess, CloudAgentAccountState, CloudAgentCapabilities,
    CloudAgentModel, CloudAgentProviderIdKnown, CloudAgentProviderOverview, ProviderInstanceId,
};
use serde::{Deserialize, Serialize};

/// An account of one provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudAccountRef {
    pub provider_id: CloudAgentProviderIdKnown,
    pub provider_instance_id: ProviderInstanceId,
}

/// The label is kept, so that a model the account lost can still be named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudStartModel {
    pub id: String,
    pub label: String,
}

/// What a person chose. An app hands it back as it came and changes it only with a [CloudStartChange].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct CloudStartChoice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<CloudAccountRef>,
    /// Absent: the provider's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<CloudStartModel>,
    /// Absent: the model's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CloudStartChange {
    /// The models belong to one sign-in, so another account starts from its provider's default.
    Account {
        provider_id: CloudAgentProviderIdKnown,
        provider_instance_id: ProviderInstanceId,
    },
    /// Without an id: the default. The effort belonged to the model before.
    Model {
        #[serde(default)]
        id: Option<String>,
    },
    /// Without a value: the default.
    Effort {
        #[serde(default)]
        value: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudAccountStanding {
    Ready,
    /// At its limit. A person may still try it, because the limit may have ended.
    Limited,
    Closed,
    CredentialMissing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudStartAccount {
    pub provider_id: CloudAgentProviderIdKnown,
    pub provider_instance_id: ProviderInstanceId,
    /// The provider's name.
    pub provider: String,
    /// Names the provider's mark.
    pub driver: String,
    /// The account's name on that machine.
    pub name: String,
    pub standing: CloudAccountStanding,
    /// A person can pick it.
    pub available: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CloudStartEffort {
    pub value: String,
    pub label: String,
}

/// Whether there is an effort to choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudEffortState {
    Choose,
    /// Some model of the account takes one, and none is chosen.
    NeedsModel,
    /// The chosen model, or every model of the account, takes none.
    None,
}

/// Why nothing can start with the choice as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloudChoiceProblem {
    NoAccount,
    AccountGone,
    AccountClosed,
    ModelGone,
    EffortGone,
}

impl CloudChoiceProblem {
    pub const fn code(self) -> &'static str {
        match self {
            Self::NoAccount => "no_account",
            Self::AccountGone => "account_gone",
            Self::AccountClosed => "account_closed",
            Self::ModelGone => "model_gone",
            Self::EffortGone => "effort_gone",
        }
    }
}

/// The start page's choices, as the accounts are now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudStartForm {
    pub choice: CloudStartChoice,
    pub accounts: Vec<CloudStartAccount>,
    /// The chosen one. Absent when there is none, or it is gone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<CloudStartAccount>,
    /// Without the default, which is always there to choose.
    pub models: Vec<CloudStartModel>,
    pub efforts: Vec<CloudStartEffort>,
    pub effort_state: CloudEffortState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<CloudChoiceProblem>,
    /// The name of the model or the effort that is gone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// What an account can do. It can do less than its provider, depending on how it signs in.
pub(super) fn capabilities<'a>(
    provider: &'a CloudAgentProviderOverview,
    account: Option<&'a CloudAgentAccountAccess>,
) -> Option<&'a CloudAgentCapabilities> {
    let own = account.and_then(|account| account.capabilities.as_ref());
    (own.or(provider.capabilities.as_ref())).filter(|_| provider.available)
}

/// The accounts of the providers that work here and that this version can name in a request.
fn usable(
    providers: &[CloudAgentProviderOverview],
) -> impl Iterator<Item = (CloudAgentProviderIdKnown, &CloudAgentProviderOverview)> {
    providers.iter().filter_map(|provider| {
        let known: Option<CloudAgentProviderIdKnown> = provider.provider_id.clone().into();
        known
            .filter(|_| provider.available)
            .map(|id| (id, provider))
    })
}

fn standing(account: &CloudAgentAccountAccess) -> CloudAccountStanding {
    let health = account.health.as_ref().map(|health| &health.status);
    match (&account.state, health) {
        (CloudAgentAccountState::CredentialMissing, _) => CloudAccountStanding::CredentialMissing,
        (CloudAgentAccountState::Ready, Some(AccountHealthStatus::Closed)) => {
            CloudAccountStanding::Closed
        }
        (CloudAgentAccountState::Ready, Some(AccountHealthStatus::Cooldown)) => {
            CloudAccountStanding::Limited
        }
        (CloudAgentAccountState::Ready, _) => CloudAccountStanding::Ready,
        // A state this version does not know is not taken for an open account.
        _ => CloudAccountStanding::Closed,
    }
}

/// The provider's name, and the name of its mark.
const fn names(provider: CloudAgentProviderIdKnown) -> (&'static str, &'static str) {
    match provider {
        CloudAgentProviderIdKnown::Devin => ("Devin", "devinCloud"),
        CloudAgentProviderIdKnown::Grok => ("Grok", "grok"),
        CloudAgentProviderIdKnown::Codex => ("Codex", "codex"),
        CloudAgentProviderIdKnown::Claude => ("Claude", "claudeAgent"),
        CloudAgentProviderIdKnown::Antigravity => ("Antigravity", "antigravity"),
    }
}

fn row(id: CloudAgentProviderIdKnown, account: &CloudAgentAccountAccess) -> CloudStartAccount {
    let (provider, driver) = names(id);
    let name = account.display_name.as_deref().map(str::trim);
    let standing = standing(account);
    CloudStartAccount {
        provider_id: id,
        provider_instance_id: account.provider_instance_id.clone(),
        provider: provider.to_owned(),
        driver: driver.to_owned(),
        name: (name.filter(|name| !name.is_empty()))
            .unwrap_or(account.provider_instance_id.as_str())
            .to_owned(),
        available: matches!(
            standing,
            CloudAccountStanding::Ready | CloudAccountStanding::Limited
        ),
        standing,
    }
}

/// The computer's own choice, only while that account is open and not at a limit.
fn proposed(providers: &[CloudAgentProviderOverview]) -> Option<CloudAccountRef> {
    usable(providers).find_map(|(provider_id, provider)| {
        let selected = provider.selected_instance_id.as_ref()?;
        (provider.accounts.iter())
            .find(|account| account.provider_instance_id == *selected)
            .filter(|account| standing(account) == CloudAccountStanding::Ready)?;
        Some(CloudAccountRef {
            provider_id,
            provider_instance_id: selected.clone(),
        })
    })
}

fn label(model: &CloudAgentModel) -> CloudStartModel {
    CloudStartModel {
        id: model.id.clone(),
        label: model.label.clone().unwrap_or_else(|| model.id.clone()),
    }
}

/// The providers' own words, written as a name.
fn effort_label(value: &str) -> String {
    if value == "xhigh" {
        return "Extra High".to_owned();
    }
    let mut letters = value.chars();
    (letters.next()).map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

fn changed(
    mut choice: CloudStartChoice,
    change: CloudStartChange,
    offered: impl Fn(&CloudAccountRef) -> Vec<CloudAgentModel>,
) -> CloudStartChoice {
    match change {
        CloudStartChange::Account {
            provider_id,
            provider_instance_id,
        } => {
            let account = Some(CloudAccountRef {
                provider_id,
                provider_instance_id,
            });
            // A menu can also report the entry that is chosen already.
            if choice.account == account {
                return choice;
            }
            CloudStartChoice {
                account,
                ..CloudStartChoice::default()
            }
        }
        CloudStartChange::Model { id } => {
            if choice.model.as_ref().map(|model| &model.id) == id.as_ref() {
                return choice;
            }
            let models = choice.account.as_ref().map(offered).unwrap_or_default();
            choice.model = id.map(|id| {
                (models.iter().find(|model| model.id == id).map(label)).unwrap_or_else(|| {
                    CloudStartModel {
                        label: id.clone(),
                        id,
                    }
                })
            });
            choice.effort = None;
            choice
        }
        CloudStartChange::Effort { value } => {
            choice.effort = value;
            choice
        }
    }
}

pub(super) fn form(
    providers: &[CloudAgentProviderOverview],
    mut choice: CloudStartChoice,
    change: Option<CloudStartChange>,
) -> CloudStartForm {
    let find = |wanted: &CloudAccountRef| {
        usable(providers).find_map(|(id, provider)| {
            let account = (provider.accounts.iter())
                .find(|account| account.provider_instance_id == wanted.provider_instance_id);
            (account.filter(|_| id == wanted.provider_id)).map(|account| (id, provider, account))
        })
    };
    let offered = |wanted: &CloudAccountRef| {
        find(wanted)
            .and_then(|(_, provider, account)| capabilities(provider, Some(account)))
            .map(|can| can.models.clone())
            .unwrap_or_default()
    };
    if choice.account.is_none() {
        choice.account = proposed(providers);
    }
    if let Some(change) = change {
        choice = changed(choice, change, offered);
    }
    let models = choice.account.as_ref().map(offered).unwrap_or_default();
    let account = (choice.account.as_ref().and_then(find)).map(|(id, _, account)| row(id, account));
    let chosen = (choice.model.as_ref())
        .map(|wanted| models.iter().find(|model| model.id == wanted.id).cloned());
    let efforts = (chosen.clone().flatten()).map_or_else(Vec::new, |model| model.efforts);
    let effort_state = match &chosen {
        Some(_) if !efforts.is_empty() => CloudEffortState::Choose,
        None if models.iter().any(|model| !model.efforts.is_empty()) => {
            CloudEffortState::NeedsModel
        }
        _ => CloudEffortState::None,
    };
    let is_effort_gone = (choice.effort.as_ref()).is_some_and(|effort| !efforts.contains(effort));
    let problem = match (&choice.account, &account) {
        (None, _) => Some(CloudChoiceProblem::NoAccount),
        (Some(_), None) => Some(CloudChoiceProblem::AccountGone),
        (_, Some(account)) if !account.available => Some(CloudChoiceProblem::AccountClosed),
        _ if chosen == Some(None) => Some(CloudChoiceProblem::ModelGone),
        _ if is_effort_gone => Some(CloudChoiceProblem::EffortGone),
        _ => None,
    };
    let unavailable = match problem {
        Some(CloudChoiceProblem::ModelGone) => {
            choice.model.as_ref().map(|model| model.label.clone())
        }
        Some(CloudChoiceProblem::EffortGone) => choice.effort.as_deref().map(effort_label),
        _ => None,
    };
    CloudStartForm {
        accounts: usable(providers)
            .flat_map(|(id, provider)| {
                (provider.accounts.iter()).map(move |account| row(id, account))
            })
            .collect(),
        account,
        models: models.iter().map(label).collect(),
        efforts: (efforts.into_iter())
            .map(|value| CloudStartEffort {
                label: effort_label(&value),
                value,
            })
            .collect(),
        effort_state,
        problem,
        unavailable,
        choice,
    }
}
