//! Closed GitHub issue write inputs and receipts.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[schemars(extend("allOf" = [
    {"if": {"properties": {"kind": {"const": "state"}, "state": {"const": "open"}}}, "then": {"properties": {"stateReason": {"const": "reopened"}}}},
    {"if": {"properties": {"kind": {"const": "state"}, "state": {"const": "closed"}}}, "then": {"properties": {"stateReason": {"enum": ["completed", "not_planned"]}}}}
]))]
pub enum IssueWriteInput {
    Capabilities,
    Candidates {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 100))]
        query: Option<String>,
    },
    Create {
        #[schemars(length(min = 1, max = 1024))]
        title: String,
        #[schemars(length(max = 65536))]
        body: String,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(max = 30))]
        labels: Option<Vec<String>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(max = 30))]
        assignees: Option<Vec<String>>,
    },
    Comment {
        #[schemars(length(min = 1, max = 65536))]
        body: String,
    },
    Update {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(min = 1, max = 1024))]
        title: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "String", length(max = 65536))]
        body: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(max = 30))]
        labels: Option<Vec<String>>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "Vec<String>", length(max = 30))]
        assignees: Option<Vec<String>>,
    },
    State {
        state: IssueWriteState,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "IssueWriteStateReason")]
        state_reason: Option<IssueWriteStateReason>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IssueWriteState {
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IssueWriteStateReason {
    Completed,
    NotPlanned,
    Reopened,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum IssueWriteResult {
    Capabilities {
        account_id: String,
        create: bool,
        comment: bool,
        update: bool,
        close: bool,
        reopen: bool,
        metadata: bool,
    },
    Candidates {
        labels: Vec<String>,
        assignees: Vec<String>,
        truncated: bool,
    },
    Created {
        number: u32,
        url: String,
    },
    Applied,
}

impl IssueWriteInput {
    pub fn is_mutation(&self) -> bool {
        !matches!(self, Self::Capabilities | Self::Candidates { .. })
    }

    pub fn valid(&self) -> bool {
        let title_ok =
            |value: &str| !value.trim().is_empty() && value.encode_utf16().count() <= 1024;
        let body_ok = |value: &str| value.encode_utf16().count() <= 65536;
        let names_ok = |names: &Option<Vec<String>>, max: usize| {
            names.as_ref().is_none_or(|values| {
                let mut seen = std::collections::HashSet::new();
                values.len() <= 30
                    && values.iter().all(|value| {
                        !value.is_empty()
                            && value.trim() == value
                            && value.encode_utf16().count() <= max
                            && !value.chars().any(char::is_control)
                            && seen.insert(value.to_lowercase())
                    })
            })
        };
        match self {
            Self::Capabilities => true,
            Self::Candidates { query } => query
                .as_ref()
                .is_none_or(|q| !q.is_empty() && q.trim() == q && q.encode_utf16().count() <= 100),
            Self::Create {
                title,
                body,
                labels,
                assignees,
            } => {
                title_ok(title)
                    && body_ok(body)
                    && names_ok(labels, 256)
                    && names_ok(assignees, 100)
            }
            Self::Comment { body } => !body.trim().is_empty() && body_ok(body),
            Self::Update {
                title,
                body,
                labels,
                assignees,
            } => {
                (title.is_some() || body.is_some() || labels.is_some() || assignees.is_some())
                    && title.as_ref().is_none_or(|v| title_ok(v))
                    && body.as_ref().is_none_or(|v| body_ok(v))
                    && names_ok(labels, 256)
                    && names_ok(assignees, 100)
            }
            Self::State {
                state,
                state_reason,
            } => matches!(
                (state, state_reason),
                (
                    IssueWriteState::Open,
                    None | Some(IssueWriteStateReason::Reopened)
                ) | (
                    IssueWriteState::Closed,
                    None | Some(
                        IssueWriteStateReason::Completed | IssueWriteStateReason::NotPlanned
                    )
                )
            ),
        }
    }
}
