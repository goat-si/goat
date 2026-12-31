//! The Vault commands of [ClientFrame]. They act on the machine they reach. Passing one on to another machine needs a peer
//! capability and a host status flag of its own, because an older host would ignore the machine and use its own Vault.

use super::*;

macro_rules! client_frame_vault {
    ($($variants:tt)*) => {
        client_frame_providers_bots! {
            $($variants)*
            /// Change what the Vault says about an item. Its value stays. Answered with secret.
            UpdateSecretMetadata {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                id: String,
                patch: crate::SecretMetadataPatch,
            },
            /// Show one field of an item. Only the window of this computer may ask. Answered with vault revealed.
            RevealSecretField {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                id: String,
                field: crate::VaultSecretField,
            },
            /// The current sign-in code of an item. Answered with vault totp_code.
            VaultTotpCode {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                id: String,
            },
            /// Keep a secret that was typed into a message, so that the message does not carry it. Answered with vault held.
            HoldComposerSecret {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                value: crate::secret::SecretPlaintext,
                /// The one site whose pages may get the value. Without it only desktop and phone apps do.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                site_origin: Option<String>,
            },
            /// Save a login, a card, an API key or a code generator. Answered with secret.
            CreateVaultItem {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                item: crate::NewVaultItem,
            },
            /// Give a login a new password. The Vault keeps the earlier one. Answered with secret.
            ChangeVaultPassword {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                id: String,
                password: crate::secret::SecretPlaintext,
            },
            /// Save the login a page just used. Only the window of this computer may ask. Answered with vault login_saved.
            SaveVaultLogin {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                login: crate::VaultPageLogin,
                /// The person agreed to replace another password.
                replace: bool,
            },
            /// Whether the Vault has this login. Only the window of this computer may ask. Answered with vault login_state.
            CheckVaultLogin {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                login: crate::VaultPageLogin,
            },
            /// The history of the Vault, newest first. Answered with vault audit.
            ListVaultAudit {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Only this item.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                cursor: Option<String>,
            },
            /// Forget the Vault's key until a person unlocks it. Answered with vault lock_state.
            LockVault {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Only the window of this computer may ask. Answered with vault lock_state.
            UnlockVault {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Absent when the system's own prompt unlocks it.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                passphrase: Option<crate::secret::SecretPlaintext>,
            },
            /// Take a secret out of what a thread has stored. Answered with vault scrubbed.
            ScrubThreadSecret {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                value: crate::secret::SecretPlaintext,
            },
        }
    };
}

impl ClientFrame {
    /// A Vault command that only the window of this computer may send.
    pub fn is_local_window_vault(&self) -> bool {
        matches!(
            self,
            Self::RevealSecretField { .. }
                | Self::UnlockVault { .. }
                | Self::SaveVaultLogin { .. }
                | Self::CheckVaultLogin { .. }
        )
    }

    /// One of the Vault commands. The host answers them outside the command log and its cache.
    pub fn is_vault(&self) -> bool {
        self.is_local_window_vault()
            || matches!(
                self,
                Self::UpdateSecretMetadata { .. }
                    | Self::CreateVaultItem { .. }
                    | Self::ChangeVaultPassword { .. }
                    | Self::VaultTotpCode { .. }
                    | Self::HoldComposerSecret { .. }
                    | Self::ListVaultAudit { .. }
                    | Self::LockVault { .. }
                    | Self::ScrubThreadSecret { .. }
            )
    }

    /// The clientRequestId of a command about secrets.
    pub(super) fn secret_client_request_id(&self) -> Option<&str> {
        match self {
            Self::AnswerSecretRequest {
                client_request_id, ..
            }
            | Self::OpenSecretIntake {
                client_request_id, ..
            }
            | Self::AnswerSecretEnvelope {
                client_request_id, ..
            }
            | Self::RemoteVault {
                client_request_id, ..
            }
            | Self::SecretProviders {
                client_request_id, ..
            }
            | Self::ListSecrets {
                client_request_id, ..
            }
            | Self::CreateSecret {
                client_request_id, ..
            }
            | Self::RotateSecret {
                client_request_id, ..
            }
            | Self::RevokeSecret {
                client_request_id, ..
            }
            | Self::UpdateSecretMetadata {
                client_request_id, ..
            }
            | Self::RevealSecretField {
                client_request_id, ..
            }
            | Self::VaultTotpCode {
                client_request_id, ..
            }
            | Self::HoldComposerSecret {
                client_request_id, ..
            }
            | Self::CreateVaultItem {
                client_request_id, ..
            }
            | Self::ChangeVaultPassword {
                client_request_id, ..
            }
            | Self::SaveVaultLogin {
                client_request_id, ..
            }
            | Self::CheckVaultLogin {
                client_request_id, ..
            }
            | Self::ListVaultAudit {
                client_request_id, ..
            }
            | Self::LockVault {
                client_request_id, ..
            }
            | Self::UnlockVault {
                client_request_id, ..
            }
            | Self::ScrubThreadSecret {
                client_request_id, ..
            } => Some(client_request_id),
            _ => None,
        }
    }
}
