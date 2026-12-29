use goat2_host_kit::lightweight_model::{AutoChoice, pick_auto};

use super::super::*;
use super::{
    DreamActiveProviderHint, DreamExecutionTier, DreamModelConsentConfig, DreamModelDescriptor,
    DreamModelPolicy, DreamModelResolution, DreamProviderCandidate,
};

fn tier0(reason: impl Into<String>) -> DreamModelResolution {
    DreamModelResolution {
        tier: DreamExecutionTier::Tier0Deterministic,
        fallback_reason: Some(reason.into()),
    }
}

fn validate_pinned_candidate(
    provider_instance_id: &str,
    model_id: &str,
    consent: &DreamModelConsentConfig,
    candidates: &[DreamProviderCandidate],
    supports_mode: impl Fn(&DreamProviderCandidate) -> bool,
    missing_mode_reason: &'static str,
) -> Result<DreamModelResolution, &'static str> {
    let cand = candidates
        .iter()
        .find(|c| c.provider_instance_id == provider_instance_id)
        .ok_or("pinned_provider_unavailable")?;
    if !cand.authenticated || !cand.ready {
        return Err("pinned_provider_not_ready_or_unauthenticated");
    }
    if !supports_mode(cand) {
        return Err(missing_mode_reason);
    }
    if !consent.is_provider_authorized(provider_instance_id) {
        return Err("pinned_provider_egress_not_authorized");
    }
    if model_id.trim().is_empty()
        || !is_chat_model_id(model_id)
        || !cand.models.iter().any(|m| m.id == model_id)
    {
        return Err("pinned_model_unavailable");
    }
    Ok(DreamModelResolution {
        tier: DreamExecutionTier::Tier2PinnedOverride {
            provider_instance_id: provider_instance_id.to_owned(),
            model_id: model_id.to_owned(),
        },
        fallback_reason: None,
    })
}

fn filter_authorized_candidates<'a>(
    candidates: &'a [DreamProviderCandidate],
    consent: &DreamModelConsentConfig,
    supports_mode: impl Fn(&DreamProviderCandidate) -> bool,
    missing_mode_reason: &'static str,
) -> Result<Vec<&'a DreamProviderCandidate>, DreamModelResolution> {
    let ready_auth: Vec<&DreamProviderCandidate> = candidates
        .iter()
        .filter(|c| c.authenticated && c.ready)
        .collect();
    if ready_auth.is_empty() {
        return Err(tier0("no_authenticated_ready_provider"));
    }
    let capable: Vec<&DreamProviderCandidate> = ready_auth
        .into_iter()
        .filter(|c| supports_mode(c))
        .collect();
    if capable.is_empty() {
        return Err(tier0(missing_mode_reason));
    }
    let authorized: Vec<&DreamProviderCandidate> = capable
        .into_iter()
        .filter(|c| consent.is_provider_authorized(&c.provider_instance_id))
        .collect();
    if authorized.is_empty() {
        return Err(tier0("no_authorized_memory_egress_provider"));
    }
    Ok(authorized)
}

/// Select a tier. Only authenticated, ready providers with tool isolation and permission under
/// the stored egress policy can receive memory.
pub fn resolve_dream_model(
    policy: &DreamModelPolicy,
    consent: &DreamModelConsentConfig,
    candidates: &[DreamProviderCandidate],
    active_hint: Option<&DreamActiveProviderHint>,
) -> DreamModelResolution {
    match policy {
        DreamModelPolicy::DeterministicOnly => tier0("policy_deterministic_only"),
        DreamModelPolicy::Pinned {
            provider_instance_id,
            model_id,
        } => match validate_pinned_candidate(
            provider_instance_id,
            model_id,
            consent,
            candidates,
            |c| c.supports_tool_disabled_isolation,
            "pinned_provider_lacks_tool_isolation",
        ) {
            Ok(resolution) => resolution,
            Err(reason) => tier0(reason),
        },
        DreamModelPolicy::Auto => {
            let authorized = match filter_authorized_candidates(
                candidates,
                consent,
                |c| c.supports_tool_disabled_isolation,
                "no_tool_isolated_provider",
            ) {
                Ok(list) => list,
                Err(fallback) => return fallback,
            };

            // Prefer the active session's provider when authorized: its best eligible model (known
            // lowest input cost, else a lightweight sibling), or its active model when that model
            // is itself eligible and no cheaper or lighter sibling is known.
            if let Some(hint) = active_hint
                && let Some(cand) = authorized
                    .iter()
                    .find(|c| c.provider_instance_id == hint.provider_instance_id)
            {
                let active_eligible = hint.model_id.as_deref().filter(|active| {
                    match cand.models.iter().find(|m| m.id == *active) {
                        Some(m) => is_tier1_eligible_model(m),
                        None => false,
                    }
                });
                let chosen = match (pick_best_model(&cand.models), active_eligible) {
                    (Some(best), Some(active))
                        if best.id != active
                            && best.input_cost_micros_per_mtok.is_none()
                            && !(best.is_lightweight || is_lightweight_model_id(&best.id)) =>
                    {
                        Some((active.to_owned(), "active_provider_reuse".to_owned()))
                    }
                    (Some(best), _) => {
                        Some((best.id.clone(), ranked_reason("active_provider", best)))
                    }
                    (None, Some(active)) => {
                        Some((active.to_owned(), "active_provider_reuse".to_owned()))
                    }
                    (None, None) => None,
                };
                if let Some((model_id, selection_reason)) = chosen {
                    return DreamModelResolution {
                        tier: DreamExecutionTier::Tier1AutoProvider {
                            provider_instance_id: cand.provider_instance_id.clone(),
                            driver_kind: cand.driver_kind.clone(),
                            model_id,
                            selection_reason,
                        },
                        fallback_reason: None,
                    };
                }
            }

            // Pool order breaks ties across authorized providers.
            let best = authorized
                .iter()
                .enumerate()
                .filter_map(|(order, cand)| pick_best_model(&cand.models).map(|m| (order, cand, m)))
                .min_by(|a, b| {
                    model_rank_key(a.2)
                        .cmp(&model_rank_key(b.2))
                        .then(a.0.cmp(&b.0))
                });
            if let Some((_, cand, model)) = best {
                return DreamModelResolution {
                    tier: DreamExecutionTier::Tier1AutoProvider {
                        provider_instance_id: cand.provider_instance_id.clone(),
                        driver_kind: cand.driver_kind.clone(),
                        model_id: model.id.clone(),
                        selection_reason: ranked_reason("authorized_pool", model),
                    },
                    fallback_reason: None,
                };
            }

            tier0("no_eligible_model_in_authorized_pool")
        }
    }
}

/// Resolve multi-turn Agentic Dreaming. Both pinned and automatic picks require authorization,
/// authentication, readiness and sandbox support. Auto uses the shared `lightweight_model`
/// ranking. Deterministic mode makes no agent calls. For Auto and Pinned, Tier 0 means
/// unavailable and the run fails without local writes.
pub fn resolve_agentic_dream_model(
    policy: &DreamModelPolicy,
    consent: &DreamModelConsentConfig,
    candidates: &[DreamProviderCandidate],
) -> DreamModelResolution {
    if matches!(policy, DreamModelPolicy::DeterministicOnly) {
        return tier0("policy_deterministic_only");
    }
    let DreamModelPolicy::Pinned {
        provider_instance_id,
        model_id,
    } = policy
    else {
        return auto_agentic(consent, candidates);
    };
    match validate_pinned_candidate(
        provider_instance_id,
        model_id,
        consent,
        candidates,
        |c| c.supports_agentic_sandbox,
        "pinned_provider_lacks_agentic_sandbox",
    ) {
        Ok(resolution) => resolution,
        Err(reason) => {
            let mut fallback = auto_agentic(consent, candidates);
            fallback.fallback_reason = Some(reason.into());
            fallback
        }
    }
}

fn auto_agentic(
    consent: &DreamModelConsentConfig,
    candidates: &[DreamProviderCandidate],
) -> DreamModelResolution {
    let authorized = match filter_authorized_candidates(
        candidates,
        consent,
        |c| c.supports_agentic_sandbox,
        "no_agentic_sandbox_provider",
    ) {
        Ok(list) => list,
        Err(fallback) => return fallback,
    };

    // The shared Auto ranker preserves pool order on ties.
    let pool: Vec<(&DreamProviderCandidate, &DreamModelDescriptor)> = authorized
        .iter()
        .flat_map(|cand| {
            cand.models
                .iter()
                .filter(|m| is_tier1_eligible_model(m))
                .map(move |m| (*cand, m))
        })
        .collect();
    let ranked: Vec<_> = pool.iter().map(|(c, m)| auto_candidate(c, m)).collect();
    if let Some((at, choice)) = pick_auto(&ranked)
        && let Some((cand, model)) = pool.get(at)
    {
        let selection_reason = match choice {
            AutoChoice::Chain { index, step } => step.reason(index),
            AutoChoice::LowestTier => ranked_reason("t3_submodel", model),
        };
        return DreamModelResolution {
            tier: DreamExecutionTier::Tier1AutoProvider {
                provider_instance_id: cand.provider_instance_id.clone(),
                driver_kind: cand.driver_kind.clone(),
                model_id: model.id.clone(),
                selection_reason,
            },
            fallback_reason: None,
        };
    }

    tier0("no_eligible_model_in_provider_pool")
}

/// Re-rank a fresh snapshot. Prefer a different account when the first may be out of quota.
pub(in crate::memory::dream) fn retry_agentic(
    consent: &DreamModelConsentConfig,
    mut candidates: Vec<DreamProviderCandidate>,
    failed: &DreamExecutionTier,
) -> DreamModelResolution {
    let (pid, model) = match failed {
        DreamExecutionTier::Tier1AutoProvider {
            provider_instance_id,
            model_id,
            ..
        }
        | DreamExecutionTier::Tier2PinnedOverride {
            provider_instance_id,
            model_id,
        } => (provider_instance_id, model_id),
        DreamExecutionTier::Tier0Deterministic => return auto_agentic(consent, &[]),
    };
    let mut sibling = None;
    if let Some(at) = candidates
        .iter()
        .position(|c| c.provider_instance_id == *pid)
    {
        let mut previous = candidates.remove(at);
        previous.models.retain(|m| m.id != *model);
        sibling = Some(previous);
    }
    let other = auto_agentic(consent, &candidates);
    if matches!(other.tier, DreamExecutionTier::Tier0Deterministic) {
        return auto_agentic(consent, sibling.as_slice());
    }
    other
}
