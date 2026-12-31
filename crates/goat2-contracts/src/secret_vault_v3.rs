//! Metadata of host-managed secrets and Vault items, and the log line of a removed secret.
//!
//! Only [VaultReply] can carry a value. The metadata has no field for one, nor for a user name or a card number.
//! [ManagedSecretEntry] is also the row of the Vault's list on disk, so the enums in [VaultItemMetadataSummary] are open: one unknown value must not make the list unreadable.
//!
//! The list repeats what is sealed in an item. Every use reads the sealed [VaultAgentAccessPolicy].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::{InputId, ItemId, ThreadId};
use crate::secret::SecretPlaintext;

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
    pub enum VaultItemKind => VaultItemKindKnown {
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
    pub enum VaultAgentAccessPolicy => VaultAgentAccessPolicyKnown {
    /// Without asking, on the item's own sites.
    AutoUse => "auto_use",
    AskEveryTime => "ask_every_time",
    /// Asks for every request, like [Self::AskEveryTime]. No host remembers one approval for a whole thread yet.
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

/// What update_secret_metadata changes. An absent field stays as it is. An empty description or list clears it, and a name
/// cannot be empty. An unknown kind or rule is refused, so that a mistyped rule is never saved as a weaker one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecretMetadataPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_kind: Option<VaultItemKindKnown>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_access: Option<VaultAgentAccessPolicyKnown>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub allowed_hosts: Option<Vec<String>>,
}

/// What create_vault_item saves. A card has no field for its security code, which is never stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewVaultItem {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub description: Option<String>,
    /// Absent until the owner sets one. A card then asks every time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub agent_access: Option<VaultAgentAccessPolicyKnown>,
    pub content: NewVaultItemContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum NewVaultItemContent {
    Login {
        username: SecretPlaintext,
        password: SecretPlaintext,
        /// The setup key or otpauth link of its sign-in codes.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        authenticator_setup_key: Option<SecretPlaintext>,
    },
    PaymentCard {
        number: SecretPlaintext,
        expiry_month: SecretPlaintext,
        expiry_year: SecretPlaintext,
        name: SecretPlaintext,
    },
    ApiKey {
        value: SecretPlaintext,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[ts(optional, as = "Option<Vec<String>>")]
        allowed_hosts: Vec<String>,
    },
    TotpOnly {
        authenticator_setup_key: SecretPlaintext,
    },
}

/// A user name and password that a page used.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VaultPageLogin {
    pub origin: String,
    pub username: SecretPlaintext,
    pub password: SecretPlaintext,
}

/// The one field of a Vault item that reveal_secret_field shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VaultSecretField {
    Value,
    Username,
    Password,
    PreviousPassword,
    CardNumber,
    AuthenticatorSetupKey,
}

crate::open_enum! {
    /// What happened to a Vault item.
    pub enum VaultAuditAction {
    Created => "created",
    Changed => "changed",
    Revealed => "revealed",
    Filled => "filled",
    CodeShown => "code_shown",
    Refused => "refused",
    Deleted => "deleted",
    }
}

/// One line of the Vault's history. It has no value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct VaultAuditEntry {
    pub at: String,
    pub action: VaultAuditAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub item_id: Option<String>,
    /// The thread whose agent used the item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    /// The site the value went to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub origin: Option<String>,
}

/// What saving a login did. After exists nothing changed: the login has another password, and nobody agreed to replace it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VaultLoginSaved {
    Created,
    Updated,
    Unchanged,
    Exists,
    Locked,
}

/// Whether the Vault has a login. Changed means with another password.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VaultLoginState {
    New,
    Changed,
    Same,
    Locked,
}

/// Whether a Vault that can be locked is locked now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct VaultLockStatus {
    pub locked: bool,
}

/// Result of a Vault command. Only revealed and totp_code carry a value, and Debug never prints it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum VaultReply {
    Revealed {
        value: SecretPlaintext,
    },
    TotpCode {
        code: SecretPlaintext,
        /// RFC 3339.
        expires_at: String,
    },
    /// The host keeps the value and the message carries only this id.
    Held {
        held_id: String,
        expires_at: String,
    },
    Audit {
        entries: Vec<VaultAuditEntry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        next_cursor: Option<String>,
    },
    LockState {
        locked: bool,
    },
    Scrubbed {
        replacements: u32,
    },
    LoginSaved {
        outcome: VaultLoginSaved,
    },
    LoginState {
        state: VaultLoginState,
    },
}
