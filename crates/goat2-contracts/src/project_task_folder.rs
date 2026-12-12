//! Multi-repo task folders and project secrets (P15-PR5), both additive on [crate::Project]: a
//! single-folder project writes neither, so its row and every payload carrying it stay as they were.
//!
//! A task folder is a project with several member folders ([TaskFolderMember]). The primary member
//! is always the project's `workspaceRoot`, so threads and worktrees keep using that folder. A member
//! inherits the project's scripts and secrets; its own script (by id) or secret (by key) wins.
//!
//! [ProjectSecrets] are references into a password manager (`op://...` for 1Password,
//! `aws://<region>/<secret-id>[#<json-key>]` for AWS Secrets Manager), never values: the machine that
//! starts a process reads them then and passes them only through that process's environment.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::project::{ProjectScript, ProjectText};

/// At most this many members in one task folder.
pub const MAX_TASK_FOLDER_MEMBERS: usize = 16;
/// At most this many secrets on a project or one member.
pub const MAX_PROJECT_SECRETS: usize = 64;

/// One folder of a task folder project, as the host stores it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TaskFolderMember {
    /// Stable within the project: 1-24 of `[a-z0-9-]`, a letter or digit first.
    pub id: String,
    /// The folder's real path on the project's machine.
    pub path: String,
    pub label: String,
    /// Whether the folder held a git repository when it was added.
    pub is_git: bool,
    /// Exactly one member is primary: the project's `workspaceRoot`.
    pub primary: bool,
    /// Scripts that replace the project's script of the same id here (others are inherited).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ProjectScript>")]
    pub scripts: Option<Vec<ProjectScript>>,
    /// Secrets that replace the project's secret of the same key here, and options that replace
    /// the project's (others are inherited).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectSecrets")]
    pub secrets: Option<ProjectSecrets>,
}

/// One member as a client sends it in `project.update` / `update_project` (`memberRoots`). The host
/// resolves the path to its real folder, keeps the id and label of a folder that already was a member,
/// and records whether it is a git repository. Leaving every `primary` out makes the member at
/// `workspaceRoot` primary (added when missing).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskFolderMemberInput {
    pub path: ProjectText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub id: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectText")]
    pub label: Option<ProjectText>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub primary: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<ProjectScript>")]
    pub scripts: Option<Vec<ProjectScript>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProjectSecrets")]
    pub secrets: Option<ProjectSecrets>,
}

/// The secrets a project's processes get on the machine that starts them, as environment variables,
/// and the password-manager options their references read with.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSecrets {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<ProjectSecretBinding>>")]
    pub env: Vec<ProjectSecretBinding>,
    /// AWS CLI profile for `aws://` references (else the CLI's default credentials).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub aws_profile: Option<String>,
    /// 1Password account (sign-in address or id) for `op://` references.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub one_password_account: Option<String>,
    /// Vault an `op://<item>/<field>` reference (vault left out) reads from.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub one_password_vault: Option<String>,
}

impl ProjectSecrets {
    /// No secrets and no options.
    pub fn is_empty(&self) -> bool {
        self.env.is_empty()
            && self.aws_profile.is_none()
            && self.one_password_account.is_none()
            && self.one_password_vault.is_none()
    }
}

/// One environment variable and the reference its value is read from. `Debug` shows the key only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSecretBinding {
    /// The variable's name: a letter or `_` first, then letters, digits and `_` (at most 128).
    pub key: String,
    /// `op://...` or `aws://<region>/<secret-id>[#<json-key>]`.
    pub reference: String,
}

impl std::fmt::Debug for ProjectSecretBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ProjectSecretBinding({}, <reference>)", self.key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_round_trips_and_omits_what_it_does_not_override() {
        let member: TaskFolderMember = serde_json::from_value(serde_json::json!({
            "id": "api", "path": "/w/api", "label": "API", "isGit": true, "primary": true
        }))
        .unwrap();
        assert_eq!(member.scripts, None);
        assert_eq!(member.secrets, None);
        assert_eq!(
            serde_json::to_value(&member).unwrap(),
            serde_json::json!({"id": "api", "path": "/w/api", "label": "API", "isGit": true, "primary": true})
        );
        let input = serde_json::from_value::<TaskFolderMemberInput>(
            serde_json::json!({"path": "/w/web", "extra": 1}),
        );
        assert!(input.is_err(), "an input refuses unknown fields");
    }

    #[test]
    fn secrets_debug_never_shows_a_reference() {
        let secrets = ProjectSecrets {
            env: vec![ProjectSecretBinding {
                key: "DATABASE_URL".into(),
                reference: "op://Private/db/url".into(),
            }],
            ..ProjectSecrets::default()
        };
        let shown = format!("{secrets:?}");
        assert!(
            shown.contains("DATABASE_URL") && !shown.contains("op://"),
            "{shown}"
        );
        assert!(ProjectSecrets::default().is_empty() && !secrets.is_empty());
    }
}
