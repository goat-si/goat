//! Google Workspace AI-transfer policy: pure classification, server matching and the durable
//! consent and paid-key records. The host supplies the facts and enforces the decision.

mod classify;
mod history;
mod servers;
mod store;
#[cfg(test)]
mod tests;

pub use classify::{Classification, GeminiKeyUse, TransferSubject, classify};
pub use history::{
    KnownServers, ThreadsRead, connectors_in_line, threads_read_by_item,
    unchecked_connectors_in_item,
};
pub use servers::{
    WORKSPACE_CONNECTORS, workspace_connectors_of, workspace_connectors_of_config,
    workspace_connectors_of_input,
};
pub use store::{TransferConsentStore, TransferStoreError};

use std::collections::BTreeSet;

use goat2_contracts::{GoogleAiTransferPolicy, GoogleAiTransferPolicyState};

/// Whether data of the given connectors may go to one provider sign-in now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferDecision {
    Allowed,
    Blocked {
        reason: Option<String>,
    },
    /// Consent is missing for these connectors.
    ConsentRequired {
        connectors: BTreeSet<String>,
    },
}

/// Decides for data of "connectors" and a receiver in "state". No connectors means ordinary content,
/// which is always allowed, whatever the provider.
pub fn decide(
    state: &GoogleAiTransferPolicyState,
    connectors: &BTreeSet<String>,
    store: &TransferConsentStore,
) -> TransferDecision {
    if connectors.is_empty() {
        return TransferDecision::Allowed;
    }
    match state.policy {
        GoogleAiTransferPolicy::LocalOnly => TransferDecision::Allowed,
        GoogleAiTransferPolicy::FreeGeminiBlocked => TransferDecision::Blocked {
            reason: state.reason.clone(),
        },
        GoogleAiTransferPolicy::PersonalPlanConfirm
        | GoogleAiTransferPolicy::CommercialOrApiConfirm => {
            let missing: BTreeSet<String> = connectors
                .iter()
                .filter(|connector| {
                    !state
                        .fingerprint
                        .as_deref()
                        .is_some_and(|fp| store.has_consent(connector, fp))
                })
                .cloned()
                .collect();
            if missing.is_empty() {
                TransferDecision::Allowed
            } else {
                TransferDecision::ConsentRequired {
                    connectors: missing,
                }
            }
        }
    }
}
