use super::*;
use serde_json::json;

fn sel(instance: &str, model: &str) -> ModelSelection {
    ModelSelection {
        instance_id: ProviderInstanceId::new(instance),
        model: model.into(),
        options: None,
    }
}

fn consent(from: &str, to: &ModelSelection, scope: ConsentScope) -> ProviderBoundaryConsent {
    ProviderBoundaryConsent {
        from_provider: ProviderInstanceId::new(from),
        selection: to.clone(),
        consented_at: "2026-12-05T01:00:00Z".into(),
        scope,
    }
}

#[test]
fn empty_fallbacks_are_valid_and_same_provider_needs_no_consent() {
    let default = sel("codex", "gpt-6.2-astra");
    assert_eq!(validate_approved_fallbacks(&default, &[]), Ok(()));
    let same = ApprovedFallback {
        selection: sel("codex", "gpt-6.1-terra"),
        consent: None,
    };
    assert_eq!(validate_approved_fallbacks(&default, &[same]), Ok(()));
}

#[test]
fn cross_provider_fallback_without_matching_consent_is_rejected() {
    let default = sel("codex", "gpt-6.2-astra");
    let claude = sel("claude", "claude-opus-5-5");
    let missing = ApprovedFallback {
        selection: claude.clone(),
        consent: None,
    };
    assert!(validate_approved_fallbacks(&default, &[missing]).is_err());
    // Consent to other options, from another provider, for one reply, or without a valid time
    // does not cover this entry.
    let mut other_options = claude.clone();
    other_options.options = Some(vec![ProviderOptionSelection {
        id: "effort".into(),
        value: crate::ProviderOptionSelectionValue::Text("high".into()),
    }]);
    let wrong = [
        consent("codex", &other_options, ConsentScope::BotFallback),
        consent("cursor", &claude, ConsentScope::BotFallback),
        consent("codex", &claude, ConsentScope::OneReply),
        ProviderBoundaryConsent {
            consented_at: "yesterday".into(),
            ..consent("codex", &claude, ConsentScope::BotFallback)
        },
    ];
    for c in wrong {
        let entry = ApprovedFallback {
            selection: claude.clone(),
            consent: Some(c),
        };
        assert!(validate_approved_fallbacks(&default, &[entry]).is_err());
    }
    let consented = ApprovedFallback {
        selection: claude.clone(),
        consent: Some(consent("codex", &claude, ConsentScope::BotFallback)),
    };
    assert_eq!(validate_approved_fallbacks(&default, &[consented]), Ok(()));
}

#[test]
fn fallbacks_reject_the_default_duplicates_and_too_many() {
    let default = sel("codex", "gpt-6.2-astra");
    let own = ApprovedFallback {
        selection: default.clone(),
        consent: None,
    };
    assert!(validate_approved_fallbacks(&default, &[own]).is_err());
    let twice = ApprovedFallback {
        selection: sel("codex", "gpt-6.1-terra"),
        consent: None,
    };
    assert!(validate_approved_fallbacks(&default, &[twice.clone(), twice]).is_err());
    let many: Vec<ApprovedFallback> = (0..=crate::limits::BOT_APPROVED_FALLBACKS_MAX)
        .map(|i| ApprovedFallback {
            selection: sel("codex", &format!("model-{i}")),
            consent: None,
        })
        .collect();
    assert!(validate_approved_fallbacks(&default, &many).is_err());
}

#[test]
fn actual_execution_writes_unknown_explicitly() {
    let actual = ActualExecution {
        requested: sel("codex", "gpt-6.2-astra"),
        provider: ExecutionText::Confirmed {
            value: "codex".into(),
        },
        model: ExecutionText::Unknown,
        options: ExecutionOptions::Unknown,
        machine: ExecutionText::Confirmed {
            value: "node-1".into(),
        },
        fallback_reason: None,
    };
    let value = serde_json::to_value(&actual).unwrap();
    assert_eq!(
        value,
        json!({
            "requested": { "instanceId": "codex", "model": "gpt-6.2-astra" },
            "provider": { "status": "confirmed", "value": "codex" },
            "model": { "status": "unknown" },
            "options": { "status": "unknown" },
            "machine": { "status": "confirmed", "value": "node-1" }
        })
    );
    assert_eq!(
        serde_json::from_value::<ActualExecution>(value).unwrap(),
        actual
    );
}

#[test]
fn model_unavailable_reasons_keep_their_wire_names_and_read_newer_ones() {
    for (reason, wire) in [
        (ModelUnavailableReason::Unauthenticated, "unauthenticated"),
        (ModelUnavailableReason::NotInstalled, "not_installed"),
        (
            ModelUnavailableReason::ModelUnavailable,
            "model_unavailable",
        ),
        (
            ModelUnavailableReason::OptionsUnsupported,
            "options_unsupported",
        ),
        (ModelUnavailableReason::WorkerOnlyModel, "worker_only_model"),
        (ModelUnavailableReason::Offline, "offline"),
        (ModelUnavailableReason::Unverified, "unknown"),
        (
            ModelUnavailableReason::CrossProviderUnsupported,
            "cross_provider_unsupported",
        ),
    ] {
        assert_eq!(serde_json::to_value(&reason).unwrap(), json!(wire));
    }
    assert_eq!(
        serde_json::from_value::<ModelUnavailableReason>(json!("quota")).unwrap(),
        ModelUnavailableReason::Unknown("quota".into())
    );
}
