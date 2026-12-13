//! Host-bound bot model policy helpers (pure policy rules live in `goat2_host_ports::bot::model_policy`).

use std::sync::atomic::Ordering;

#[cfg(test)]
use goat2_contracts::{
    ApprovedFallback, ExecutionOptions, ExecutionText, FallbackKind, ServerProviderAuthStatus,
    ServerProviderEntry, ServerProviderState,
};
use goat2_contracts::{
    ConsentScopeKnown, ModelSelection, ModelUnavailable, ModelUnavailableReason, ReplyModelOverride,
};

use crate::core::Host;

pub use goat2_host_ports::bot::model_policy::*;

/// Whether the bot model policy is on for this host.
pub fn enabled(host: &Host) -> bool {
    host.inner
        .bot
        .state()
        .model_policy_on
        .load(Ordering::Relaxed)
}

/// Turns the policy on or off (tests; production reads [SWITCH_ENV] once).
#[cfg(any(test, feature = "test-support"))]
pub fn set_enabled(host: &Host, on: bool) {
    host.inner
        .bot
        .state()
        .model_policy_on
        .store(on, Ordering::Relaxed);
}

/// [classify] against this host's providers now. The host has no per-worker provider catalogs
/// (the control record holds Pool membership only), so it never has evidence for
/// `worker_only_model` and reports `model_unavailable` instead.
pub(crate) fn check(
    host: &Host,
    selection: &ModelSelection,
) -> Result<ModelSelection, Box<ModelUnavailable>> {
    let list = host.inner.providers.current();
    classify(list.as_deref(), selection, None, now_ms())
}

/// Why a `send_input.modelOverride` is refused before it is admitted (plain text for the
/// person), or `Ok`. `own` is the thread's selection.
pub(crate) fn admit_override(
    host: &Host,
    own: &ModelSelection,
    model_override: &ReplyModelOverride,
) -> Result<(), OverrideRefusal> {
    if !enabled(host) {
        return Err(OverrideRefusal::Off);
    }
    let selection = &model_override.selection;
    if selection.model.trim().is_empty() {
        return Err(OverrideRefusal::Invalid(
            "a model override needs a model".into(),
        ));
    }
    if selection.instance_id != own.instance_id
        && !goat2_contracts::consent_covers(
            model_override.consent.as_ref(),
            &own.instance_id,
            selection,
            ConsentScopeKnown::OneReply,
        )
    {
        return Err(OverrideRefusal::Invalid(format!(
            "{} runs on provider {}, not this thread's {}: it needs the person's consent to that provider, model and options for this reply",
            selection.model, selection.instance_id, own.instance_id
        )));
    }
    plan_override(own, model_override, |s| check(host, s))
        .map(|_| ())
        .map_err(OverrideRefusal::Unavailable)
}

/// An explicit pick (`create_bot`, `update_bot`, `change_thread`): with the policy on, options the
/// model does not offer are refused as `options_unsupported`; off, they are dropped as before.
pub fn explicit_pick(
    host: &Host,
    selection: &ModelSelection,
    cross_provider: bool,
) -> Result<ModelSelection, Box<ModelUnavailable>> {
    let (sanitized, dropped) =
        super::models::sanitize_selection_options_reporting(host, selection, cross_provider);
    if dropped.is_empty() || !enabled(host) {
        return Ok(sanitized);
    }
    Err(Box::new(ModelUnavailable {
        unsupported_options: dropped,
        ..refusal(ModelUnavailableReason::OptionsUnsupported, selection, None)
    }))
}

#[cfg(test)]
#[path = "model_policy_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "model_policy_host_tests.rs"]
mod host_tests;
