//! Metadata of host-managed secrets and Vault items, and the log line of a removed secret.
//!
//! No type here has a field for a value, a user name or a card number. [ManagedSecretEntry] is also the row of the Vault's
//! list on disk, so the enums in [VaultItemMetadataSummary] are open: one unknown value must not make the list unreadable.
//!
//! Nothing in this build writes that metadata or enforces its [VaultAgentAccessPolicy].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{InputId, ItemId};

/// Maximum UTF-16 code unit length of a managed secret name.
pub const MAX_MANAGED_SECRET_NAME_UTF16: usize = 128;

/// Maximum character length of a managed secret domain.
pub const MAX_MANAGED_SECRET_DOMAIN_CHARS: usize = 255;

/// Maximum UTF-16 code unit length of a managed secret description.
pub const MAX_MANAGED_SECRET_DESCRIPTION_UTF16: usize = 512;

/// Maximum byte length of a managed secret plaintext value (64 KiB).
pub const MAX_MANAGED_SECRET_VALUE_BYTES: usize = 64 * 1024;

/// Longest id of a Vault item an answer may name.
pub const MAX_VAULT_ITEM_ID_BYTES: usize = 128;

/// Scope category for a host-managed secret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SecretScope {
    Global,
    Project,
    Provider,
    Mcp,
    Webhook,
}

/// Origin kind for a host-managed secret entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SecretSourceKind {
    LocalVault,
    SecretReference,
}

/// Metadata-only descriptor for a host-managed secret.
/// Structurally omits raw secret bytes so values can never be serialized onto the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManagedSecretEntry {
    pub id: String,
    pub name: String,
    pub scope: SecretScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    pub source: SecretSourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub provider_hint: Option<String>,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rotated_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_used_at: Option<String>,
    /// The person allowed this item to be sent to another machine without a tap, when both machines are protected.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub allow_cross_machine_auto_transfer: bool,
    /// What the Vault knows about the item beyond this entry. Absent on an item saved before this field, and on every item
    /// after an older build rewrote the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub vault: Option<VaultItemMetadataSummary>,
}

crate::open_enum! {
    /// What a Vault item holds.
    pub enum VaultItemKind {
    Login => "login",
    PaymentCard => "payment_card",
    ApiKey => "api_key",
    /// Sign-in codes without a password.
    TotpOnly => "totp_only",
    /// One value without a user name.
    Secret => "secret",
    Other => "other",
    }
}

crate::open_enum! {
    /// When an agent may use a Vault item. Code that enforces it must treat an absent or unknown value as
    /// [Self::AskEveryTime] or stricter.
    pub enum VaultAgentAccessPolicy {
    /// Without asking, on the item's own sites.
    AutoUse => "auto_use",
    AskEveryTime => "ask_every_time",
    /// Once for each thread, also when a broader permission would allow it.
    AlwaysAskOnce => "always_ask_once",
    /// Never.
    NeverShare => "never_share",
    }
}

/// What a person sees about a Vault item. Every field can be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VaultItemMetadataSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_kind: Option<VaultItemKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_access: Option<VaultAgentAccessPolicy>,
    /// Hosts the value may be filled into besides [ManagedSecretEntry::domain].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub allowed_hosts: Vec<String>,
    /// The Vault keeps the password this one replaced.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub has_previous_password: bool,
    /// The item can produce sign-in codes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional, as = "Option<bool>")]
    pub has_totp: bool,
    /// RFC 3339. Left out inside a [ManagedSecretEntry], which has its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_used_at: Option<String>,
}

/// secret.scrubbed: a secret was taken out of earlier lines of this thread. It names neither the value nor the Vault item,
/// because agents can read a thread's log. A copy of the named items and inputs from before this line is out of date.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SecretScrubbed {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<ItemId>>")]
    pub item_ids: Vec<ItemId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<InputId>>")]
    pub input_ids: Vec<InputId>,
    /// How many places were replaced.
    pub replacements: u32,
}
