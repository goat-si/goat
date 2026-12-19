//! Bot model policy (Clean-Slate Bot PRD v3 §2.4 B1-B3 and §3.1, Wave 5 S5c-C1b): pre-approved
//! backup models, the one-reply model override, structured refusals when a model cannot run, and
//! what a reply actually ran on.
//!
//! The host turns the runtime half on with `GOAT2_BOT_OFFLINE_MODEL_POLICY=1` and then advertises
//! [BOT_MODEL_POLICY_CAPABILITY] (`HostStatus.botModelPolicy`, and the mesh and phone hellos). A
//! client sends `SendInput.modelOverride` only to a host that advertises it: an older host ignores
//! the field and would run the thread's own model, and a host with the switch off refuses it.
//!
//! Every field here is optional on the wire, so files and lines written before it read as before.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::ProviderInstanceId;
use crate::model::{ModelSelection, ProviderOptionSelection};

/// The host capability that says this host runs approved fallbacks and one-reply overrides and
/// records `actualExecution`.
pub const BOT_MODEL_POLICY_CAPABILITY: &str = "bot_model_policy/1";

crate::open_enum! {
    /// What a person's consent to a provider change covers.
    pub enum ConsentScope => ConsentScopeKnown {
    /// The bot may run on this backup model whenever its own model cannot run.
    BotFallback => "bot_fallback",
    /// One reply only (`SendInput.modelOverride`).
    OneReply => "one_reply",
    }
}

/// A person agreed that a bot's conversation may go to another provider (its data boundary
/// changes). It names exactly what was agreed: the provider it leaves, and the provider, model and
/// options it goes to. Changing any of them needs a new consent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProviderBoundaryConsent {
    /// The provider the conversation runs on when the person agreed.
    pub from_provider: ProviderInstanceId,
    /// The provider, model and options the person agreed to.
    pub selection: ModelSelection,
    /// RFC 3339 time the person agreed.
    pub consented_at: String,
    pub scope: ConsentScope,
}

/// One pre-approved backup model of a bot (`BotProfile.approvedFallbacks`, in the order tried).
/// An entry on another provider than the bot's own carries the person's consent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ApprovedFallback {
    pub selection: ModelSelection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub consent: Option<ProviderBoundaryConsent>,
}

/// `SendInput.modelOverride`: this one reply runs on `selection`; the thread's and the bot's own
/// model stay as they are, and so does every later reply. Bound to the input (and its
/// `clientRequestId`): a retry with the same key and another override is `idempotency_conflict`.
/// An override on another provider than the thread's carries consent with scope `one_reply`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReplyModelOverride {
    pub selection: ModelSelection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub consent: Option<ProviderBoundaryConsent>,
}

crate::open_enum! {
    /// Why a model cannot run now: one cause, so a client can offer the one fix that applies.
    pub enum ModelUnavailableReason => ModelUnavailableReasonKnown {
    /// The provider says it is signed out.
    Unauthenticated => "unauthenticated",
    /// The provider's program is not installed on this machine.
    NotInstalled => "not_installed",
    /// The provider's catalog does not have the model (nor a same-or-newer version of it).
    ModelUnavailable => "model_unavailable",
    /// The model does not offer some of the selected options (`unsupportedOptions`).
    OptionsUnsupported => "options_unsupported",
    /// Fresh Pool evidence shows the model only on worker machines, not on the machine that
    /// answers for this conversation.
    WorkerOnlyModel => "worker_only_model",
    /// The provider is turned off on this machine, or its last check failed.
    Offline => "offline",
    /// Not verified: no catalog yet, the provider is still being checked, its last check is
    /// stale, or it is not set up here. Never taken as available.
    Unverified => "unknown",
    /// The model is on another provider than the thread's; one reply on another provider is not
    /// run by this host yet.
    CrossProviderUnsupported => "cross_provider_unsupported",
    }
}

/// A structured refusal: the model that was checked and the one cause it cannot run. Sent in
/// `CommandError.details` and on `run.finished.modelUnavailable`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ModelUnavailable {
    pub reason: ModelUnavailableReason,
    pub selection: ModelSelection,
    /// For `options_unsupported`: the option ids the model does not offer with these values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub unsupported_options: Vec<String>,
    /// The provider check this was decided on (RFC 3339), when there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub checked_at: Option<String>,
}

crate::open_enum! {
    /// Why a reply ran on another model than the thread's.
    pub enum FallbackKind => FallbackKindKnown {
    /// The thread's model could not run; a backup the person approved ran instead.
    ApprovedFallback => "approved_fallback",
    /// The person picked another model for this one reply.
    ReplyOverride => "reply_override",
    /// B-13 opt-in fast replies: a quick message ran on a fast sibling model of the same provider
    /// instance, or on a lower reasoning effort of the bot's own model.
    FastRoute => "fast_route",
    }
}

/// `ActualExecution.fallbackReason`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FallbackReason {
    pub kind: FallbackKind,
    /// The thread's own selection, which this reply did not run on.
    pub default_selection: ModelSelection,
    /// For `approved_fallback`: why the thread's own model could not run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unavailable: Option<ModelUnavailable>,
}

/// One fact about a reply: confirmed, or explicitly unknown. Never guessed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ExecutionText {
    Confirmed { value: String },
    Unknown,
}

/// [ExecutionText] for the options a reply ran with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ExecutionOptions {
    Confirmed { value: Vec<ProviderOptionSelection> },
    Unknown,
}

/// `run.accepted.actualExecution`: what the reply ran on, as far as it is confirmed. `provider` is
/// confirmed by the provider session that accepted the turn and `machine` by the host that runs
/// that session; `model` and `options` are confirmed only when the driver reports them, and are
/// `unknown` otherwise. `requested` is what the host asked the driver to run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ActualExecution {
    pub requested: ModelSelection,
    pub provider: ExecutionText,
    pub model: ExecutionText,
    pub options: ExecutionOptions,
    /// The machine's node id.
    pub machine: ExecutionText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub fallback_reason: Option<FallbackReason>,
}

/// Whether `consent` covers running `selection` instead of a model on `from`, for `scope`.
pub fn consent_covers(
    consent: Option<&ProviderBoundaryConsent>,
    from: &ProviderInstanceId,
    selection: &ModelSelection,
    scope: ConsentScopeKnown,
) -> bool {
    consent.is_some_and(|consent| {
        consent.scope == ConsentScope::from(scope)
            && consent.from_provider == *from
            && consent.selection == *selection
            && crate::serde_util::is_rfc3339(&consent.consented_at)
    })
}

/// Checks a bot's approved fallbacks against its own model `default`: at most
/// [crate::limits::BOT_APPROVED_FALLBACKS_MAX], none equal to the default or to an earlier entry,
/// and every entry on another provider covered by consent with scope `bot_fallback` from the
/// default's provider. The error is a sentence a person can act on.
pub fn validate_approved_fallbacks(
    default: &ModelSelection,
    fallbacks: &[ApprovedFallback],
) -> Result<(), String> {
    if fallbacks.len() > crate::limits::BOT_APPROVED_FALLBACKS_MAX {
        return Err(format!(
            "a bot has at most {} backup models",
            crate::limits::BOT_APPROVED_FALLBACKS_MAX
        ));
    }
    for (at, entry) in fallbacks.iter().enumerate() {
        let selection = &entry.selection;
        if selection.model.trim().is_empty() {
            return Err("a backup model needs a model".to_owned());
        }
        if *selection == *default {
            return Err(format!(
                "{} is the bot's own model, not a backup",
                selection.model
            ));
        }
        if fallbacks[..at].iter().any(|e| e.selection == *selection) {
            return Err(format!("{} is listed twice", selection.model));
        }
        if selection.instance_id != default.instance_id
            && !consent_covers(
                entry.consent.as_ref(),
                &default.instance_id,
                selection,
                ConsentScopeKnown::BotFallback,
            )
        {
            return Err(format!(
                "{} runs on provider {}, not the bot's {}: it needs the person's consent to that provider, model and options",
                selection.model, selection.instance_id, default.instance_id
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "model_policy_tests.rs"]
mod tests;
