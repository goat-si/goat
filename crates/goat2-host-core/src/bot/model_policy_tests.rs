use super::*;
use goat2_contracts::{
    ConsentScope, ProviderBoundaryConsent, ProviderOptionSelection, ProviderOptionSelectionValue,
    ServerProviderModel,
};

fn m(slug: &str) -> ServerProviderModel {
    serde_json::from_value(serde_json::json!({
        "slug": slug, "name": slug.to_uppercase(), "isCustom": false, "capabilities": null
    }))
    .unwrap()
}

/// A catalog model whose `reasoningEffort` offers only low / medium / high.
fn m_effort(slug: &str) -> ServerProviderModel {
    serde_json::from_value(serde_json::json!({
        "slug": slug, "name": slug.to_uppercase(), "isCustom": false,
        "capabilities": { "optionDescriptors": [{
            "type": "select", "id": "reasoningEffort", "label": "Reasoning", "role": "reasoning",
            "options": [{"id": "low", "label": "Low"}, {"id": "medium", "label": "Medium"}, {"id": "high", "label": "High"}]
        }] }
    }))
    .unwrap()
}

fn entry(instance: &str, models: &[ServerProviderModel]) -> ServerProviderEntry {
    serde_json::from_value(serde_json::json!({
        "instanceId": instance,
        "driver": instance,
        "enabled": true,
        "capabilities": crate::engine::codex::codex_capabilities(),
        "probe": {
            "installed": true,
            "version": "1.0",
            "status": "ready",
            "auth": { "status": "authenticated" },
            "models": models,
            "checkedAt": "2026-12-05T00:00:00Z"
        }
    }))
    .unwrap()
}

fn sel(instance: &str, model: &str) -> ModelSelection {
    ModelSelection {
        instance_id: instance.into(),
        model: model.into(),
        options: None,
    }
}

fn with_effort(mut selection: ModelSelection, effort: &str) -> ModelSelection {
    selection.options = Some(vec![ProviderOptionSelection {
        id: "reasoningEffort".into(),
        value: ProviderOptionSelectionValue::Text(effort.into()),
    }]);
    selection
}

fn reason(result: Result<ModelSelection, Box<ModelUnavailable>>) -> ModelUnavailableReason {
    result.expect_err("refused").reason
}

const NOW: u64 = 1_764_900_000_000;

#[test]
fn classify_fails_closed_on_every_unverified_state() {
    use ModelUnavailableReason as Why;
    let want = sel("codex", "gpt-6.2-astra");
    assert_eq!(reason(classify(None, &want, None, NOW)), Why::Unverified);
    let other = [entry("claude", &[m("claude-opus-5-5")])];
    assert_eq!(
        reason(classify(Some(&other), &want, None, NOW)),
        Why::Unverified
    );

    let mut checking = entry("codex", &[m("gpt-6.2-astra")]);
    checking.probe.status = ServerProviderState::Warning;
    checking.probe.message = Some("Checking status…".into());
    assert_eq!(
        reason(classify(Some(&[checking]), &want, None, NOW)),
        Why::Unverified
    );

    let mut unreadable = entry("codex", &[m("gpt-6.2-astra")]);
    unreadable.probe.checked_at = "a while ago".into();
    assert_eq!(
        reason(classify(Some(&[unreadable]), &want, None, NOW)),
        Why::Unverified
    );

    let no_catalog = entry("codex", &[]);
    assert_eq!(
        reason(classify(Some(&[no_catalog]), &want, None, NOW)),
        Why::Unverified
    );
}

#[test]
fn classify_names_each_verified_cause() {
    use ModelUnavailableReason as Why;
    let want = sel("codex", "gpt-6.2-astra");
    let ok = entry("codex", &[m("gpt-6.2-astra")]);
    assert_eq!(
        classify(Some(std::slice::from_ref(&ok)), &want, None, NOW),
        Ok(want.clone())
    );

    let mut off = ok.clone();
    off.enabled = false;
    assert_eq!(
        reason(classify(Some(&[off]), &want, None, NOW)),
        Why::Offline
    );
    let mut failed = ok.clone();
    failed.probe.status = ServerProviderState::Error;
    assert_eq!(
        reason(classify(Some(&[failed]), &want, None, NOW)),
        Why::Offline
    );
    let mut missing = ok.clone();
    missing.probe.installed = false;
    assert_eq!(
        reason(classify(Some(&[missing]), &want, None, NOW)),
        Why::NotInstalled
    );
    let mut signed_out = ok.clone();
    signed_out.probe.auth.status = ServerProviderAuthStatus::Unauthenticated;
    assert_eq!(
        reason(classify(Some(&[signed_out]), &want, None, NOW)),
        Why::Unauthenticated
    );
    // Only an older version of the family: the model is not here (never a silent downgrade).
    let older = entry("codex", &[m("gpt-6.1-astra")]);
    let refused = classify(Some(&[older]), &want, None, NOW).unwrap_err();
    assert_eq!(refused.reason, Why::ModelUnavailable);
    assert_eq!(refused.checked_at.as_deref(), Some("2026-12-05T00:00:00Z"));
    // An option the model does not offer is named, never dropped.
    let effort = entry("codex", &[m_effort("gpt-6.2-astra")]);
    let refused = classify(Some(&[effort]), &with_effort(want, "xhigh"), None, NOW).unwrap_err();
    assert_eq!(refused.reason, Why::OptionsUnsupported);
    assert_eq!(
        refused.unsupported_options,
        vec!["reasoningEffort".to_owned()]
    );
}

fn evidence(at: u64, full: bool, brain_lists: bool, worker_lists: bool) -> WorkerEvidence {
    let models = |lists: bool| {
        if lists {
            vec!["gpt-6.2-astra".to_owned()]
        } else {
            vec!["gpt-6.1-terra".to_owned()]
        }
    };
    WorkerEvidence {
        checked_at_ms: at,
        full_membership: full,
        brain: "mbp".into(),
        machines: vec![
            MachineModels {
                machine: "mbp".into(),
                worker: false,
                provider_ready: true,
                models: models(brain_lists),
            },
            MachineModels {
                machine: "cc-01".into(),
                worker: true,
                provider_ready: true,
                models: models(worker_lists),
            },
        ],
    }
}

#[test]
fn worker_only_model_needs_fresh_complete_pool_evidence() {
    let want = sel("codex", "gpt-6.2-astra");
    let here = [entry("codex", &[m("gpt-6.1-terra")])];
    let proven = evidence(NOW - 1_000, true, false, true);
    assert_eq!(
        reason(classify(Some(&here), &want, Some(&proven), NOW)),
        ModelUnavailableReason::WorkerOnlyModel
    );
    for weak in [
        evidence(NOW - WORKER_EVIDENCE_FRESH_MS - 1, true, false, true),
        evidence(NOW - 1_000, false, false, true),
        evidence(NOW - 1_000, true, true, true),
        evidence(NOW - 1_000, true, false, false),
    ] {
        assert_eq!(
            reason(classify(Some(&here), &want, Some(&weak), NOW)),
            ModelUnavailableReason::ModelUnavailable,
            "{weak:?}"
        );
    }
    assert_eq!(
        reason(classify(Some(&here), &want, None, NOW)),
        ModelUnavailableReason::ModelUnavailable
    );
}

fn catalog_check(
    list: &[ServerProviderEntry],
) -> impl FnMut(&ModelSelection) -> Result<ModelSelection, Box<ModelUnavailable>> + '_ {
    move |s| classify(Some(list), s, None, NOW)
}

#[test]
fn no_approved_fallbacks_means_no_switch() {
    let own = sel("codex", "gpt-6.2-astra");
    let list = [entry("codex", &[m("gpt-6.1-terra")])];
    let refused = plan_bot_turn(&own, &own, &[], catalog_check(&list)).unwrap_err();
    assert_eq!(refused.reason, ModelUnavailableReason::ModelUnavailable);
    assert_eq!(refused.selection, own);
    // Its own model runs: nothing is planned.
    let ok = [entry("codex", &[m("gpt-6.2-astra")])];
    assert_eq!(plan_bot_turn(&own, &own, &[], catalog_check(&ok)), Ok(None));
}

#[test]
fn the_own_model_is_sent_as_the_catalog_verified_it() {
    // Review r1 P1: the check verified the newer family version; that slug is what is sent, and
    // it is not a fallback.
    let own = sel("codex", "gpt-6-astra");
    let list = [entry("codex", &[m("gpt-6.2-astra")])];
    assert_eq!(
        plan_bot_turn(&own, &own, &[], catalog_check(&list)),
        Ok(Some((sel("codex", "gpt-6.2-astra"), None)))
    );
}

#[test]
fn an_approved_backup_runs_only_when_its_check_passes() {
    let own = sel("codex", "gpt-6.2-astra");
    let backup = ApprovedFallback {
        selection: sel("codex", "gpt-6.1-terra"),
        consent: None,
    };
    let list = [entry("codex", &[m("gpt-6.1-terra")])];
    let (next, why) = plan_bot_turn(
        &own,
        &own,
        std::slice::from_ref(&backup),
        catalog_check(&list),
    )
    .unwrap()
    .expect("the backup runs");
    let why = why.expect("a fallback says why");
    assert_eq!(next, backup.selection);
    assert_eq!(why.kind, FallbackKind::ApprovedFallback);
    assert_eq!(why.default_selection, own);
    assert_eq!(
        why.unavailable.map(|u| u.reason),
        Some(ModelUnavailableReason::ModelUnavailable)
    );
    // The backup is not available either: the thread's own cause is reported.
    let neither = [entry("codex", &[m("gpt-5")])];
    assert_eq!(
        plan_bot_turn(&own, &own, &[backup], catalog_check(&neither))
            .unwrap_err()
            .selection,
        own
    );
}

#[test]
fn a_consented_backup_on_another_provider_is_not_run_here() {
    let own = sel("codex", "gpt-6.2-astra");
    let claude = sel("claude", "claude-opus-5-5");
    let consented = ApprovedFallback {
        selection: claude.clone(),
        consent: Some(ProviderBoundaryConsent {
            from_provider: "codex".into(),
            selection: claude,
            consented_at: "2026-12-05T00:00:00Z".into(),
            scope: ConsentScope::BotFallback,
        }),
    };
    let list = [
        entry("codex", &[m("gpt-6.1-terra")]),
        entry("claude", &[m("claude-opus-5-5")]),
    ];
    assert_eq!(
        plan_bot_turn(&own, &own, &[consented], catalog_check(&list))
            .unwrap_err()
            .reason,
        ModelUnavailableReason::ModelUnavailable
    );
}

#[test]
fn a_reply_override_runs_on_its_own_provider_only() {
    let own = sel("codex", "gpt-6.2-astra");
    let list = [
        entry("codex", &[m("gpt-6.2-astra"), m("gpt-6.1-terra")]),
        entry("claude", &[m("claude-opus-5-5")]),
    ];
    let same = ReplyModelOverride {
        selection: sel("codex", "gpt-6.1-terra"),
        consent: None,
    };
    let (next, why) = plan_override(&own, &same, catalog_check(&list)).unwrap();
    assert_eq!(next, same.selection);
    assert_eq!(why.kind, FallbackKind::ReplyOverride);
    assert_eq!(why.default_selection, own);
    let other = ReplyModelOverride {
        selection: sel("claude", "claude-opus-5-5"),
        consent: None,
    };
    assert_eq!(
        plan_override(&own, &other, catalog_check(&list))
            .unwrap_err()
            .reason,
        ModelUnavailableReason::CrossProviderUnsupported
    );
    let gone = ReplyModelOverride {
        selection: sel("codex", "gpt-7"),
        consent: None,
    };
    assert_eq!(
        plan_override(&own, &gone, catalog_check(&list))
            .unwrap_err()
            .reason,
        ModelUnavailableReason::ModelUnavailable
    );
}

#[test]
fn actual_execution_never_guesses_the_model() {
    let requested = with_effort(sel("codex", "gpt-6.1-terra"), "high");
    let actual = actual_execution(&requested, "codex", None, None);
    assert_eq!(actual.requested, requested);
    assert_eq!(
        actual.provider,
        ExecutionText::Confirmed {
            value: "codex".into()
        }
    );
    assert_eq!(actual.model, ExecutionText::Unknown);
    assert_eq!(actual.options, ExecutionOptions::Unknown);
    assert_eq!(actual.machine, ExecutionText::Unknown);
    let on_machine = actual_execution(&requested, "codex", Some("node-1".into()), None);
    assert_eq!(
        on_machine.machine,
        ExecutionText::Confirmed {
            value: "node-1".into()
        }
    );
}
