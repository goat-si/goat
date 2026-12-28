//! Wire types for `PeerRpcBody::{OpenProviderSecret, AnswerProviderSecret}`
//! (`ui_thread_control.secret_envelopes/2` + `ui_remote_panels.provider_secret_envelope/1`).
//!
//! Zero plaintext secret values ever appear in these request/reply structs; plaintext travels only
//! inside the AEAD ciphertext of [goat2_contracts::SealedSecretEnvelopeV2].

use goat2_contracts::{
    ProviderAuthState, ProviderInstanceId, SecretAllowedCallers, SecretDurability,
    SecretEnvelopeReceipt, SecretIntakeOfferV2, SecretRouteTrust,
};
use serde::{Deserialize, Serialize};

/// Concrete destination for a v2 bound secret envelope delivered over `/mesh/rpc`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ProviderSecretTarget {
    /// Active provider auth flow credential or terminal prompt on the target host.
    ProviderCredential {
        instance_id: ProviderInstanceId,
        flow_id: String,
        interaction_id: String,
        field: String,
        #[serde(default)]
        terminal: bool,
    },
    /// External stdio MCP server env secret bound to the server's executable, argv, and revision.
    McpEnvSecret {
        server_id: String,
        env_key: String,
        executable_sha256: String,
        argv_sha256: String,
        /// Required when `durability == SecretDurability::Run`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
    },
}

impl std::fmt::Debug for ProviderSecretTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ProviderCredential {
                instance_id,
                flow_id,
                terminal,
                ..
            } => f
                .debug_struct("ProviderCredential")
                .field("instance_id", instance_id)
                .field("flow_id", flow_id)
                .field("terminal", terminal)
                .finish_non_exhaustive(),
            Self::McpEnvSecret { server_id, .. } => f
                .debug_struct("McpEnvSecret")
                .field("server_id", server_id)
                .finish_non_exhaustive(),
        }
    }
}

/// Request payload for `PeerRpcBody::OpenProviderSecret` and `PeerRpcBody::AnswerProviderSecret`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSecretOpenRequest {
    pub offer_id: String,
    /// Base64url-encoded 32-byte SHA-256 of the approval context (never all zeros).
    pub approval_offer_hash: String,
    pub target: ProviderSecretTarget,
    pub config_revision: u64,
    #[serde(default)]
    pub durability: SecretDurability,
    pub allowed_callers: SecretAllowedCallers,
    /// Unix milliseconds when the approval was recorded.
    pub approved_at_ms: i64,
    /// Optional expiry in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<i64>,
}

impl std::fmt::Debug for ProviderSecretOpenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderSecretOpenRequest")
            .field("offer_id", &self.offer_id)
            .field("target", &self.target)
            .field("config_revision", &self.config_revision)
            .field("durability", &self.durability)
            .finish_non_exhaustive()
    }
}

/// Answer to `PeerRpcBody::OpenProviderSecret`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSecretOpenReply {
    pub offer: SecretIntakeOfferV2,
    pub route_trust: SecretRouteTrust,
}

/// Answer to `PeerRpcBody::AnswerProviderSecret` (never carries plaintext).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderSecretAnswerReply {
    pub receipt: SecretEnvelopeReceipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_state: Option<Box<ProviderAuthState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_secret_ref: Option<String>,
}
