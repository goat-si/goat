//! The Google Workspace AI-transfer policy of this host's provider sign-ins, and the two commands a
//! person answers it with. Only digests leave this module, never a key, a token or an email.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::{BotRole, GoogleAiTransferPolicyState, ModelSelection, ThreadId};
use goat2_host_ports::api::{TransferCommandError, TransferStates};
use goat2_host_ports::connectors::google_ai_transfer::{
    GeminiKeyUse, TransferConsentStore, TransferDecision, TransferStoreError, TransferSubject,
    WORKSPACE_CONNECTORS, classify, decide,
};
use serde_json::{Value, json};

use super::Host;
use super::workspace_taint::WorkspaceSet;
use crate::providers::transfer_facts::{GeminiKey, TransferFacts};

/// The reason of a turn the policy stopped at the provider write.
pub(crate) const REFUSED_AT_SEND: &str = "Google Workspace data is no longer allowed for this AI account. Review it in Settings > Connectors, then try again.";

/// Voice and media keys by the id clients see and consent to.
const KEYED_RECEIVERS: [&str; 7] = [
    "live-voice:openai",
    "live-voice:gemini",
    "live-voice:xai",
    "live-voice:elevenlabs",
    "media-gen:openai",
    "media-gen:gemini",
    "media-gen:xai",
];

/// Why Google Workspace data may not go to a provider now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferRefusal {
    Blocked {
        reason: Option<String>,
    },
    ConsentRequired {
        connectors: BTreeSet<String>,
    },
    /// The host could not check, so it does not send.
    Unavailable,
}

impl TransferRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Blocked { .. } => goat2_contracts::GOOGLE_AI_TRANSFER_BLOCKED,
            Self::ConsentRequired { .. } => goat2_contracts::GOOGLE_AI_TRANSFER_CONSENT_REQUIRED,
            Self::Unavailable => goat2_contracts::GOOGLE_AI_TRANSFER_UNAVAILABLE,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::Blocked { .. } => "This AI account cannot receive Google Workspace data. Choose another provider for this chat.".into(),
            Self::ConsentRequired { .. } => "Allow Google Workspace data for this AI account in Settings > Connectors, then try again.".into(),
            Self::Unavailable => "GOAT could not check whether Google Workspace data may go to this AI account. Try again.".into(),
        }
    }
}

impl From<TransferRefusal> for goat2_host_mcp::oauth::TransferDenial {
    fn from(refusal: TransferRefusal) -> Self {
        let (code, message) = (refusal.code(), refusal.message());
        match refusal {
            TransferRefusal::Unavailable => Self::unavailable(),
            TransferRefusal::ConsentRequired { .. } => Self {
                status: axum::http::StatusCode::FORBIDDEN,
                code,
                message,
                reason: None,
            },
            TransferRefusal::Blocked { reason } => Self {
                status: axum::http::StatusCode::FORBIDDEN,
                code,
                message,
                reason,
            },
        }
    }
}

/// The provider sign-in a live engine session really uses, recorded when a turn starts. Tool calls are
/// checked against it, since the thread's card can already name another model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferReceiver {
    pub process_generation: u64,
    pub selection: ModelSelection,
    /// The sign-in's fingerprint when the session started.
    pub fingerprint: Option<String>,
}

/// Turns facts into a keyed digest; None when the host has no durable private key store.
type Digest<'a> = &'a dyn Fn(&Value) -> Option<String>;

fn paid_key_digest(digest: Digest<'_>, instance_id: &str, facts: &TransferFacts) -> Option<String> {
    let GeminiKey::Exact(key) = &facts.gemini_key else {
        return None;
    };
    digest(&json!(["google-ai-transfer/paid-key/v1", instance_id, key]))
}

/// The state of one provider instance, for the model about to run when it is known.
fn state_of(
    instance_id: &str,
    model: Option<&str>,
    facts: &TransferFacts,
    digest: Digest<'_>,
    store: &TransferConsentStore,
) -> GoogleAiTransferPolicyState {
    let paid_key = paid_key_digest(digest, instance_id, facts);
    let class = classify(&TransferSubject {
        driver: &facts.driver,
        vendor: facts.vendor.as_deref(),
        auth_kind: facts.auth_kind.as_deref(),
        plan: facts.plan.as_deref(),
        custom_endpoint: facts.custom_endpoint,
        key_override: facts.key_override,
        model,
        gemini_key: match &facts.gemini_key {
            GeminiKey::None => GeminiKeyUse::None,
            GeminiKey::NotRuledOut => GeminiKeyUse::NotRuledOut,
            GeminiKey::Unreadable => GeminiKeyUse::Present {
                readable: false,
                attested: false,
            },
            GeminiKey::Exact(_) => GeminiKeyUse::Present {
                readable: paid_key.is_some(),
                attested: paid_key
                    .as_deref()
                    .is_some_and(|key| store.is_paid_key(instance_id, key)),
            },
        },
        verified_local_runtime: false,
    });
    let account_id = facts.identity.as_ref().and_then(|identity| {
        digest(&json!([
            "google-ai-transfer/account/v1",
            facts.driver,
            identity
        ]))
    });
    // Without a known account there is nothing to bind a consent to.
    let fingerprint = account_id.as_ref().and_then(|account| {
        digest(&json!([
            "google-ai-transfer/fingerprint/v1",
            instance_id,
            facts.driver,
            account,
            facts.auth_kind,
            facts.plan,
            facts.custom_endpoint,
            facts.key_override
        ]))
    });
    GoogleAiTransferPolicyState {
        policy: class.policy,
        provider_id: Some(facts.driver.clone()),
        provider_instance_id: Some(instance_id.to_owned()),
        account_id,
        plan_tier: facts.plan.clone().or_else(|| facts.auth_kind.clone()),
        fingerprint,
        reason: class.reason.map(str::to_owned),
        can_attest_paid_gemini_key: class.can_attest_paid_gemini_key.then_some(true),
        paid_gemini_key_attested: class
            .can_attest_paid_gemini_key
            .then_some(class.paid_gemini_key_attested),
    }
}

fn set_consent(
    states: &BTreeMap<String, GoogleAiTransferPolicyState>,
    store: &TransferConsentStore,
    connector_id: &str,
    fingerprint: &str,
    consented: bool,
    now_ms: i64,
) -> Result<(), TransferCommandError> {
    if !WORKSPACE_CONNECTORS.contains(&connector_id) {
        return Err(TransferCommandError::InvalidConnector);
    }
    let (instance_id, state) = states
        .iter()
        .find(|(_, s)| s.fingerprint.as_deref() == Some(fingerprint) && !fingerprint.is_empty())
        .ok_or(TransferCommandError::FingerprintStale)?;
    if consented && state.policy == goat2_contracts::GoogleAiTransferPolicy::FreeGeminiBlocked {
        return Err(TransferCommandError::Blocked(state.reason.clone()));
    }
    store
        .set_consent(connector_id, instance_id, fingerprint, consented, now_ms)
        .map_err(store_error)
}

fn store_error(error: TransferStoreError) -> TransferCommandError {
    match error {
        TransferStoreError::InvalidField(_) => TransferCommandError::InvalidConnector,
        TransferStoreError::Unavailable => TransferCommandError::Unavailable,
    }
}

impl Host {
    /// The AI-transfer policy of a provider instance now. None when the host cannot check it: no such
    /// instance, or no connector records.
    pub fn google_ai_transfer_state(
        &self,
        instance_id: &str,
        model: Option<&str>,
    ) -> Option<GoogleAiTransferPolicyState> {
        let store = &self.inner.mcp.connectors()?.transfer_consents;
        let facts = self.transfer_facts_of(instance_id)?;
        let keys = self.keys();
        let digest = |value: &Value| keys.durable().map(|store| store.digest(value));
        Some(state_of(instance_id, model, &facts, &digest, store))
    }

    /// The facts of a provider instance, or of a voice or media key by its reserved id.
    fn transfer_facts_of(&self, id: &str) -> Option<TransferFacts> {
        let Some((driver, vendor)) = id.split_once(':').filter(|_| KEYED_RECEIVERS.contains(&id))
        else {
            return self.inner.providers.transfer_facts(id);
        };
        // Media and voice read the same stored keys.
        use goat2_host_speech::realtime::byok_vault::{parse_provider_slug, resolve_byok_api_key};
        let key = resolve_byok_api_key(&self.inner.opts.data_dir, parse_provider_slug(vendor)?);
        Some(TransferFacts::of_key(driver, vendor, key.ok()?.expose()))
    }

    /// Whether what this thread holds may go to a receiver other than its own model: a background
    /// model, or a voice or media vendor by its reserved id.
    pub fn may_send_thread_to(&self, id: &ThreadId, receiver: &ModelSelection) -> bool {
        self.thread_transfer_refusal(id, receiver).is_none()
    }

    /// [Self::may_send_thread_to] for a receiver without a model name.
    pub fn may_send_thread_to_id(&self, id: &ThreadId, receiver: &str) -> bool {
        let receiver = ModelSelection {
            instance_id: receiver.into(),
            model: String::new(),
            options: None,
        };
        self.may_send_thread_to(id, &receiver)
    }

    /// Whether a connector call's arguments may go to the background model that reviews it.
    pub(crate) fn may_review_call(
        &self,
        id: &ThreadId,
        server: &str,
        receiver: &ModelSelection,
    ) -> bool {
        goat2_thread_store::off_async_workers(|| {
            let Ok(mut data) = self.workspace_data_of(id) else {
                return false;
            };
            data.extend(self.connectors_of_server(server));
            self.transfer_refusal_for(&data, receiver).is_none()
        })
    }

    pub(super) fn google_ai_transfer_all(&self) -> TransferStates {
        self.transfer_states_now()
    }

    /// Why data of these connectors may not go to the selected provider now. Ordinary content (an
    /// empty set) is never refused and reads nothing.
    pub fn transfer_refusal_for(
        &self,
        data: &WorkspaceSet,
        selection: &ModelSelection,
    ) -> Option<TransferRefusal> {
        if data.is_empty() {
            return None;
        }
        let instance = selection.instance_id.as_str();
        let (Some(connectors), Some(state)) = (
            self.inner.mcp.connectors(),
            self.google_ai_transfer_state(instance, Some(&selection.model)),
        ) else {
            return Some(TransferRefusal::Unavailable);
        };
        match decide(&state, data, &connectors.transfer_consents) {
            TransferDecision::Allowed => None,
            TransferDecision::Blocked { reason } => Some(TransferRefusal::Blocked { reason }),
            TransferDecision::ConsentRequired { connectors } => {
                Some(TransferRefusal::ConsentRequired { connectors })
            }
        }
    }

    /// Why the thread's content may not go to the selected provider now. A side chat also sends its
    /// parent's text on every turn, so the parent's data counts and is recorded once allowed.
    pub(crate) fn thread_transfer_refusal(
        &self,
        id: &ThreadId,
        selection: &ModelSelection,
    ) -> Option<TransferRefusal> {
        goat2_thread_store::off_async_workers(|| {
            let Ok(own) = self.workspace_data_of(id) else {
                return Some(TransferRefusal::Unavailable);
            };
            let parent = self.inner.store.card(id).and_then(|card| card.side_chat_of);
            let Ok(incoming) = self.inherited_workspace_data(&parent) else {
                return Some(TransferRefusal::Unavailable);
            };
            let incoming: WorkspaceSet = incoming.into_iter().collect();
            let all = own.union(&incoming).cloned().collect();
            self.transfer_refusal_for(&all, selection).or_else(|| {
                self.note_workspace_data(id, &incoming)
                    .is_err()
                    .then_some(TransferRefusal::Unavailable)
            })
        })
    }

    /// Why data of these connectors may not go to the model a thread's live session runs now. Asks
    /// about the recorded receiver, never the card. With `record` an allowed answer first marks the
    /// thread durably.
    pub(crate) fn running_model_refusal(
        &self,
        id: &ThreadId,
        incoming: &WorkspaceSet,
        record: bool,
    ) -> Option<TransferRefusal> {
        let live = self.runtime_of(id).and_then(|rt| {
            rt.transfer_receiver
                .filter(|r| rt.session_alive && r.process_generation == rt.process_generation)
        });
        let Some(receiver) = live else {
            return Some(TransferRefusal::Unavailable);
        };
        goat2_thread_store::off_async_workers(|| {
            let Ok(own) = self.workspace_data_of(id) else {
                return Some(TransferRefusal::Unavailable);
            };
            let all = own.union(incoming).cloned().collect();
            // Policy first, so a blocked account is reported as blocked.
            if let Some(refusal) = self.transfer_refusal_for(&all, &receiver.selection) {
                return Some(refusal);
            }
            let now = self.transfer_fingerprint(receiver.selection.instance_id.as_str());
            if now.is_none() || now != receiver.fingerprint {
                self.runtime_update(id, |rt| rt.transfer_session_stale = true);
                return Some(TransferRefusal::Unavailable);
            }
            (record && self.note_workspace_data(id, incoming).is_err())
                .then_some(TransferRefusal::Unavailable)
        })
    }

    pub(crate) fn transfer_fingerprint(&self, instance_id: &str) -> Option<String> {
        self.google_ai_transfer_state(instance_id, None)?
            .fingerprint
    }

    fn transfer_states_now(&self) -> TransferStates {
        let per_provider: BTreeMap<_, _> = self
            .inner
            .providers
            .instance_ids()
            .into_iter()
            .filter(|id| self.inner.providers.instance(id).is_some_and(|i| i.enabled))
            .filter_map(|id| {
                let state = self.google_ai_transfer_state(&id, None)?;
                Some((id, state))
            })
            // Without a stored key there is no receiver to answer for.
            .chain(KEYED_RECEIVERS.iter().filter_map(|id| {
                let state = self.google_ai_transfer_state(id, None)?;
                Some(((*id).to_owned(), state))
            }))
            .collect();
        let bots = goat2_host_ports::api::WsHost::bots(self);
        let of_bot = |bot: &goat2_contracts::BotProfile| {
            let selection = &bot.default_model_selection;
            self.google_ai_transfer_state(selection.instance_id.as_str(), Some(&selection.model))
        };
        let default = bots
            .iter()
            .find(|bot| bot.role == BotRole::Main)
            .and_then(of_bot)
            .or_else(|| {
                self.inner
                    .providers
                    .instance_ids()
                    .iter()
                    .find_map(|id| per_provider.get(id).cloned())
            });
        TransferStates {
            default,
            per_bot: bots
                .iter()
                .filter_map(|bot| Some((bot.bot_id.as_str().to_owned(), of_bot(bot)?)))
                .collect(),
            per_provider,
        }
    }

    pub(super) fn google_ai_transfer_consent(
        &self,
        connector_id: &str,
        fingerprint: &str,
        consented: bool,
    ) -> Result<(), TransferCommandError> {
        let connectors = self
            .inner
            .mcp
            .connectors()
            .ok_or(TransferCommandError::Unavailable)?;
        set_consent(
            &self.google_ai_transfer_all().per_provider,
            &connectors.transfer_consents,
            connector_id,
            fingerprint,
            consented,
            goat2_host_ports::connectors::ConnectorService::now_ms(),
        )
    }

    pub(super) fn google_ai_transfer_paid_key(
        &self,
        instance_id: &str,
        fingerprint: &str,
        attested: bool,
    ) -> Result<(), TransferCommandError> {
        let store = &self
            .inner
            .mcp
            .connectors()
            .ok_or(TransferCommandError::Unavailable)?
            .transfer_consents;
        // One read of the settings: the fingerprint checked and the key saved are the same key.
        let facts = self
            .transfer_facts_of(instance_id)
            .ok_or(TransferCommandError::UnknownProvider)?;
        let keys = self.keys();
        let durable = keys.durable().ok_or(TransferCommandError::Unavailable)?;
        let digest = |value: &Value| Some(durable.digest(value));
        set_paid_key(
            instance_id,
            &facts,
            &digest,
            store,
            fingerprint,
            attested,
            goat2_host_ports::connectors::ConnectorService::now_ms(),
        )
    }
}

fn set_paid_key(
    instance_id: &str,
    facts: &TransferFacts,
    digest: Digest<'_>,
    store: &TransferConsentStore,
    fingerprint: &str,
    attested: bool,
    now_ms: i64,
) -> Result<(), TransferCommandError> {
    let key = paid_key_digest(digest, instance_id, facts)
        .ok_or(TransferCommandError::KeyNotAttestable)?;
    let current = state_of(instance_id, None, facts, digest, store).fingerprint;
    if fingerprint.is_empty() || current.as_deref() != Some(fingerprint) {
        return Err(TransferCommandError::FingerprintStale);
    }
    store
        .set_paid_key(instance_id, &key, attested, now_ms)
        .map_err(store_error)
}

#[cfg(test)]
#[path = "google_ai_transfer_tests.rs"]
mod tests;
