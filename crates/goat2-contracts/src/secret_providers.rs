//! Settings of the 1Password accounts that op:// references are read from (secret-providers.json of a machine).
//!
//! An account is a name for `op --account`, never a credential. No reply holds a secret or an op:// path.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

crate::open_enum! {
    /// Result of a connection test. It never reads an item.
    pub enum SecretProviderTestResult {
        Ok => "ok",
        /// The 1Password CLI is not installed on that machine.
        CliMissing => "cli_missing",
        SignedOut => "signed_out",
        VaultNotFound => "vault_not_found",
        TimedOut => "timed_out",
        /// Another test is still running there.
        Busy => "busy",
        Failed => "failed",
    }
}

crate::open_enum! {
    pub enum SecretProviderUseKind {
        Project => "project",
        McpServer => "mcp_server",
        SourceControl => "source_control",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct OnePasswordAccount {
    /// Name of the entry. References carry it as their provider.
    pub id: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub label: Option<String>,
    /// Sign-in address or account id for op.
    pub account: String,
    /// Vault for references that name only an item and a field.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub vault: Option<String>,
}

/// A place that reads from an account. It never names the item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretProviderUse {
    pub kind: SecretProviderUseKind,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum SecretProvidersRequest {
    List,
    /// Adds the account, or replaces the one with this id.
    #[serde(rename_all = "camelCase")]
    Set {
        account: OnePasswordAccount,
        /// The revision this edit started from. Another one is refused as a conflict.
        revision: String,
    },
    #[serde(rename_all = "camelCase")]
    Remove {
        id: String,
        revision: String,
        /// The person saw where the account is used. Without it, an account in use is refused.
        #[serde(default)]
        in_use_confirmed: bool,
    },
    #[serde(rename_all = "camelCase")]
    Test {
        id: String,
    },
    #[serde(rename_all = "camelCase")]
    WhereUsed {
        id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretProvidersReply {
    pub revision: String,
    pub accounts: Vec<OnePasswordAccount>,
    /// Answer to where_used, and to a remove that was refused because the account is in use.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "Vec<SecretProviderUse>")]
    pub uses: Option<Vec<SecretProviderUse>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "SecretProviderTestResult")]
    pub test: Option<SecretProviderTestResult>,
}
