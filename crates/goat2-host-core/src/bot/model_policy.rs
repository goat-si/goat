//! Bot model policy on this host (Clean-Slate Bot PRD v3 `2.4 B1-B3 and `3.1, S5c-C1b).
//!
//! Off unless `GOAT2_BOT_OFFLINE_MODEL_POLICY=1` ([SWITCH_ENV]), read once when the host is made.
//! On, this host:
//!
//! - checks a model before a bot's reply or a one-reply override is sent ([classify]): only a
//!   provider check that says the model runs here counts; a provider still being checked, without a
//!   readable check time, not set up here, or with no catalog yet is `unknown` and never sent;
//! - runs a bot's pre-approved backup model ([plan_bot_turn]) when its own cannot run, only an
//!   entry the person approved (with consent for another provider) and only once this check
//!   passes for it;
//! - runs `send_input.modelOverride` for that one reply ([plan_override]);
//! - refuses explicit picks whose options the model does not offer ([explicit_pick]) instead of
//!   dropping them;
//! - records `run.accepted.actualExecution` ([actual_execution]).
//!
//! A reply on another provider than the thread's needs its own engine session for one turn; the
//! actor has one session per thread, so such a reply is refused as `cross_provider_unsupported`
//! (fail closed) and the saved consent waits for that slice.
//!
//! Off, nothing here changes behavior: explicit picks keep the old option sanitizing and a
//! `modelOverride` is refused (never ignored). The no-silent-downgrade rules of [super::models]
//! hold either way.
//!
//! Probe freshness: provider checks here run at start, after a settings change, a sign-in and a
//! refresh; a check started before a settings change never lands. There is no periodic re-check,
//! so an age limit would end up refusing every bot. A check is taken as current while it is the
//! provider's row and carries a readable `checkedAt`.

use std::sync::atomic::Ordering;

use goat2_contracts::{
    ActualExecution, ApprovedFallback, ConsentScopeKnown, ExecutionOptions, ExecutionText,
    FallbackKind, FallbackReason, ModelSelection, ModelUnavailable, ModelUnavailableReason,
    ReplyModelOverride, ServerProviderAuthStatus, ServerProviderEntry, ServerProviderState,
};

use super::models::{ModelRefusal, is_checking_status, resolve_selection};
use crate::core::Host;

/// The switch: `1` turns the bot model policy on.
pub const SWITCH_ENV: &str = "GOAT2_BOT_OFFLINE_MODEL_POLICY";

/// How old Pool evidence about worker machines may be to name a model `worker_only_model`.
pub const WORKER_EVIDENCE_FRESH_MS: u64 = 60_000;

pub(crate) fn enabled_from_env() -> bool {
    std::env::var(SWITCH_ENV).is_ok_and(|value| value == "1")
}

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

fn refusal(
    reason: ModelUnavailableReason,
    selection: &ModelSelection,
    checked_at: Option<&str>,
) -> ModelUnavailable {
    ModelUnavailable {
        reason,
        selection: selection.clone(),
        unsupported_options: Vec::new(),
        checked_at: checked_at.map(str::to_owned),
    }
}

/// One machine of the Pool as fresh evidence shows it: its role and whether its provider check
/// for the selection's provider is ready, with the models it lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MachineModels {
    pub machine: String,
    pub worker: bool,
    pub provider_ready: bool,
    pub models: Vec<String>,
}

/// What the Pool says about every member's provider at one time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkerEvidence {
    pub checked_at_ms: u64,
    /// The list holds every Pool member (no member missing or unreachable).
    pub full_membership: bool,
    /// The machine that answers for the conversation (the brain).
    pub brain: String,
    pub machines: Vec<MachineModels>,
}

/// Whether fresh, complete Pool evidence proves the model is listed on a worker machine whose
/// provider is ready while the machine answering for the conversation does not list it.
pub(crate) fn worker_only(evidence: Option<&WorkerEvidence>, model: &str, now_ms: u64) -> bool {
    let Some(evidence) = evidence else {
        return false;
    };
    let fresh = now_ms.saturating_sub(evidence.checked_at_ms) <= WORKER_EVIDENCE_FRESH_MS
        && evidence.checked_at_ms <= now_ms;
    let brain = evidence
        .machines
        .iter()
        .find(|m| m.machine == evidence.brain);
    fresh
        && evidence.full_membership
        && brain.is_some_and(|b| b.provider_ready && !b.models.iter().any(|m| m == model))
        && evidence
            .machines
            .iter()
            .any(|m| m.worker && m.provider_ready && m.models.iter().any(|s| s == model))
}

/// Whether `selection` can run on this machine now, by the provider list (`None` until the first
/// list): the selection it runs as (an alias or same-or-newer family version normalized, every
/// option kept), or the one cause it cannot. `worker` is the Pool's evidence, when there is any.
pub(crate) fn classify(
    list: Option<&[ServerProviderEntry]>,
    selection: &ModelSelection,
    worker: Option<&WorkerEvidence>,
    now_ms: u64,
) -> Result<ModelSelection, Box<ModelUnavailable>> {
    use ModelUnavailableReason as Why;
    let missing_here = |checked_at: Option<&str>, otherwise: Why| {
        let why = if worker_only(worker, &selection.model, now_ms) {
            Why::WorkerOnlyModel
        } else {
            otherwise
        };
        refusal(why, selection, checked_at)
    };
    let Some(list) = list else {
        return Err(Box::new(refusal(Why::Unverified, selection, None)));
    };
    let Some(entry) = list.iter().find(|e| e.instance_id == selection.instance_id) else {
        return Err(Box::new(missing_here(None, Why::Unverified)));
    };
    let probe = &entry.probe;
    let checked_at = Some(probe.checked_at.as_str());
    if !entry.enabled || probe.status == ServerProviderState::Disabled {
        return Err(Box::new(refusal(Why::Offline, selection, checked_at)));
    }
    if is_checking_status(entry) || !goat2_contracts::serde_util::is_rfc3339(&probe.checked_at) {
        return Err(Box::new(refusal(Why::Unverified, selection, checked_at)));
    }
    if !probe.installed {
        return Err(Box::new(refusal(Why::NotInstalled, selection, checked_at)));
    }
    if probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
        return Err(Box::new(refusal(
            Why::Unauthenticated,
            selection,
            checked_at,
        )));
    }
    if probe.status == ServerProviderState::Error {
        return Err(Box::new(refusal(Why::Offline, selection, checked_at)));
    }
    if probe.models.is_empty() {
        return Err(Box::new(refusal(Why::Unverified, selection, checked_at)));
    }
    match resolve_selection(&probe.models, &entry.driver, selection, false) {
        Ok(next) => Ok(next),
        Err(ModelRefusal::OptionsDropped { dropped, .. }) => Err(Box::new(ModelUnavailable {
            unsupported_options: dropped,
            ..refusal(Why::OptionsUnsupported, selection, checked_at)
        })),
        Err(_) => Err(Box::new(missing_here(checked_at, Why::ModelUnavailable))),
    }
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

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The reply a bot thread's turn runs: `Ok(None)` its own model as it is; `Ok(Some((s, None)))`
/// its own model as the catalog runs it (an alias or a same-or-newer family version, every option
/// kept), so the driver gets the verified slug; `Ok(Some((s, Some(why))))` an approved backup;
/// `Err` why nothing may run (the cause of its own model). `own` is the thread's selection,
/// `bot_default` the bot's own model whose provider consent is from.
pub(crate) fn plan_bot_turn(
    own: &ModelSelection,
    bot_default: &ModelSelection,
    fallbacks: &[ApprovedFallback],
    mut check: impl FnMut(&ModelSelection) -> Result<ModelSelection, Box<ModelUnavailable>>,
) -> Result<Option<(ModelSelection, Option<FallbackReason>)>, Box<ModelUnavailable>> {
    let cause = match check(own) {
        Ok(resolved) if resolved == *own => return Ok(None),
        Ok(resolved) => return Ok(Some((resolved, None))),
        Err(cause) => cause,
    };
    for entry in fallbacks {
        let selection = &entry.selection;
        if selection.instance_id != own.instance_id {
            // Another provider: only with the person's consent, and even then not run here yet
            // (one turn on another provider needs its own engine session).
            let consented = goat2_contracts::consent_covers(
                entry.consent.as_ref(),
                &bot_default.instance_id,
                selection,
                ConsentScopeKnown::BotFallback,
            );
            tracing::info!(
                instance = %selection.instance_id,
                model = %selection.model,
                consented,
                "approved backup model on another provider skipped: not run on this host yet"
            );
            continue;
        }
        if let Ok(next) = check(selection) {
            return Ok(Some((
                next,
                Some(FallbackReason {
                    kind: FallbackKind::ApprovedFallback,
                    default_selection: own.clone(),
                    unavailable: Some(*cause),
                }),
            )));
        }
    }
    Err(cause)
}

/// The selection a one-reply override runs as, with why, or why it cannot run.
pub(crate) fn plan_override(
    own: &ModelSelection,
    model_override: &ReplyModelOverride,
    check: impl FnOnce(&ModelSelection) -> Result<ModelSelection, Box<ModelUnavailable>>,
) -> Result<(ModelSelection, FallbackReason), Box<ModelUnavailable>> {
    let selection = &model_override.selection;
    if selection.instance_id != own.instance_id {
        return Err(Box::new(refusal(
            ModelUnavailableReason::CrossProviderUnsupported,
            selection,
            None,
        )));
    }
    let next = check(selection)?;
    Ok((
        next,
        FallbackReason {
            kind: FallbackKind::ReplyOverride,
            default_selection: own.clone(),
            unavailable: None,
        },
    ))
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

/// [admit_override]'s refusals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OverrideRefusal {
    /// The policy is off on this host.
    Off,
    /// The override itself is not acceptable (no model, no consent for another provider).
    Invalid(String),
    /// The model cannot run now.
    Unavailable(Box<ModelUnavailable>),
}

/// An explicit pick (`create_bot`, `update_bot`, `change_thread`): with the policy on, options the
/// model does not offer are refused as `options_unsupported`; off, they are dropped as before.
pub(crate) fn explicit_pick(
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

/// `run.accepted.actualExecution` for a turn the session of `provider` accepted with `requested`:
/// the provider is confirmed by that session and the machine by this host (`None` when it has no
/// machine id yet); no driver reports the model or options it ran, so they are `unknown`.
pub(crate) fn actual_execution(
    requested: &ModelSelection,
    provider: &str,
    machine: Option<String>,
    fallback_reason: Option<FallbackReason>,
) -> ActualExecution {
    ActualExecution {
        requested: requested.clone(),
        provider: ExecutionText::Confirmed {
            value: provider.to_owned(),
        },
        model: ExecutionText::Unknown,
        options: ExecutionOptions::Unknown,
        machine: match machine {
            Some(value) => ExecutionText::Confirmed { value },
            None => ExecutionText::Unknown,
        },
        fallback_reason,
    }
}

/// A [ModelUnavailable] as a command refusal: `not_available` with the refusal in `details`.
pub(crate) fn command_refusal(unavailable: &ModelUnavailable) -> goat2_contracts::CommandError {
    let mut error =
        crate::api::command_error(crate::api::Reason::NotAvailable, describe(unavailable));
    error.details = serde_json::to_value(unavailable).ok();
    error
}

/// One sentence for a person.
pub(crate) fn describe(unavailable: &ModelUnavailable) -> String {
    use ModelUnavailableReason as Why;
    let model = &unavailable.selection.model;
    let provider = &unavailable.selection.instance_id;
    match &unavailable.reason {
        Why::Unauthenticated => format!("{model} cannot run: provider {provider} is signed out"),
        Why::NotInstalled => {
            format!("{model} cannot run: provider {provider} is not installed here")
        }
        Why::ModelUnavailable => format!("{model} is not available on provider {provider} here"),
        Why::OptionsUnsupported => format!(
            "{model} does not offer {}",
            unavailable.unsupported_options.join(", ")
        ),
        Why::WorkerOnlyModel => format!(
            "{model} is only available on worker machines, not on the machine answering here"
        ),
        Why::Offline => {
            format!("{model} cannot run: provider {provider} is off or failed its check")
        }
        Why::CrossProviderUnsupported => format!(
            "{model} is on another provider; one reply on another provider is not run here yet"
        ),
        Why::Unverified | Why::Unknown(_) => format!(
            "{model} is not confirmed available on provider {provider} yet, so nothing was sent"
        ),
    }
}

#[cfg(test)]
#[path = "model_policy_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "model_policy_host_tests.rs"]
mod host_tests;
