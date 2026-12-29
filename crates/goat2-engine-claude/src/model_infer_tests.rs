use super::*;
use crate::models::merge_reported_models;
use crate::probe::manifest_models;

#[test]
fn haiku_5_5_and_future_haiku_infer_1m_context_and_adaptive_effort() {
    for slug in ["claude-haiku-5-5", "claude-haiku-5-6"] {
        let caps = build_reported_model_capabilities(
            slug,
            &ReportedClaudeModel {
                value: slug.into(),
                ..Default::default()
            },
        );
        assert_eq!(
            caps.context_window_tokens,
            Some(1_000_000),
            "{slug} must infer 1M context window"
        );
        assert_eq!(
            caps.supports_adaptive_thinking,
            Some(true),
            "{slug} inherits adaptive thinking by default"
        );
        assert_eq!(caps.supports_reasoning, Some(true), "{slug}");
        assert!(
            caps.option_descriptors
                .as_deref()
                .unwrap_or_default()
                .iter()
                .any(
                    |d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "effort")
                ),
            "{slug} inherits Day-0 adaptive effort ladder"
        );
    }

    // Explicit supportsEffort=false suppresses Day-0 fallback on future Haiku too.
    let no_effort = build_reported_model_capabilities(
        "claude-haiku-5-6",
        &ReportedClaudeModel {
            value: "claude-haiku-5-6".into(),
            supports_effort: Some(false),
            supports_adaptive_thinking: Some(false),
            ..Default::default()
        },
    );
    assert_eq!(no_effort.context_window_tokens, Some(1_000_000));
    assert_eq!(no_effort.supports_adaptive_thinking, Some(false));
    assert_eq!(no_effort.supports_reasoning, None);

    // Older Haiku < 5.5 must NOT inherit 1M context without an explicit [1m] suffix.
    let haiku_4_5 = build_reported_model_capabilities(
        "claude-haiku-4-5",
        &ReportedClaudeModel {
            value: "claude-haiku-4-5".into(),
            ..Default::default()
        },
    );
    assert_eq!(haiku_4_5.context_window_tokens, None);
    assert_eq!(haiku_4_5.supports_adaptive_thinking, None);
}

#[test]
fn live_initialize_reconciles_capabilities_onto_manifest_models() {
    let base = manifest_models(Some("2.1.358"));
    let (merged, _) = merge_reported_models(
        base,
        &[
            // Opus 5.6 gains fastMode live and reports full effort ladder + adaptive thinking.
            ReportedClaudeModel {
                value: "default".into(),
                resolved_model: Some("claude-opus-5-6".into()),
                supports_effort: Some(true),
                supported_effort_levels: vec![
                    "low".into(),
                    "medium".into(),
                    "high".into(),
                    "xhigh".into(),
                    "max".into(),
                ],
                supports_fast_mode: Some(true),
                supports_adaptive_thinking: Some(true),
                supports_thinking_off: Some(false),
                overflow: None,
                ..Default::default()
            },
            // Opus 5.5 loses fastMode live and disables adaptive thinking live.
            ReportedClaudeModel {
                value: "claude-opus-5-5".into(),
                resolved_model: Some("claude-opus-5-5".into()),
                supports_effort: Some(true),
                supported_effort_levels: vec!["low".into(), "medium".into(), "high".into()],
                supports_fast_mode: Some(false),
                supports_adaptive_thinking: Some(false),
                supports_thinking_off: Some(false),
                overflow: Some(true),
                ..Default::default()
            },
            // Opus 4.6 gains xhigh effort level live.
            ReportedClaudeModel {
                value: "claude-opus-4-6".into(),
                resolved_model: Some("claude-opus-4-6".into()),
                supports_effort: Some(true),
                supported_effort_levels: vec![
                    "low".into(),
                    "medium".into(),
                    "high".into(),
                    "xhigh".into(),
                    "max".into(),
                ],
                supports_adaptive_thinking: Some(true),
                ..Default::default()
            },
            // Haiku 4.5 loses thinking-off switch live.
            ReportedClaudeModel {
                value: "claude-haiku-4-5-20251001".into(),
                resolved_model: Some("claude-haiku-4-5-20251001".into()),
                supports_thinking_off: Some(false),
                ..Default::default()
            },
        ],
    );

    let opus56 = merged.iter().find(|m| m.slug == "claude-opus-5-6").unwrap();
    let opus56_caps = opus56.capabilities.as_ref().unwrap();
    assert_eq!(opus56_caps.supports_fast_mode, Some(true));
    assert_eq!(opus56_caps.supports_adaptive_thinking, Some(true));
    let opus56_descs = opus56_caps.option_descriptors.as_deref().unwrap();
    assert!(
        opus56_descs
            .iter()
            .any(|d| matches!(d, ProviderOptionDescriptor::Boolean { id, .. } if id == "fastMode")),
        "live supportsFastMode=true must add fastMode descriptor to manifest opus-5-6"
    );
    let opus56_effort_ids: Vec<&str> = opus56_descs
        .iter()
        .find_map(|d| match d {
            ProviderOptionDescriptor::Select { id, options, .. } if id == "effort" => {
                Some(options.iter().map(|o| o.id.as_str()).collect())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(
        opus56_effort_ids,
        vec![
            "low",
            "medium",
            "high",
            "xhigh",
            "max",
            "ultracode",
            "ultrathink"
        ],
        "manifest ultracode option must be preserved alongside live effort levels and ultrathink"
    );

    let opus55 = merged.iter().find(|m| m.slug == "claude-opus-5-5").unwrap();
    let opus55_caps = opus55.capabilities.as_ref().unwrap();
    assert_eq!(opus55_caps.supports_fast_mode, None);
    assert_eq!(opus55_caps.supports_adaptive_thinking, Some(false));
    let opus55_descs = opus55_caps.option_descriptors.as_deref().unwrap();
    assert!(
        !opus55_descs
            .iter()
            .any(|d| matches!(d, ProviderOptionDescriptor::Boolean { id, .. } if id == "fastMode")),
        "live supportsFastMode=false must remove fastMode descriptor from manifest opus-5-5"
    );
    let (opus55_effort_ids, opus55_injected): (Vec<&str>, Option<&[String]>) = opus55_descs
        .iter()
        .find_map(|d| match d {
            ProviderOptionDescriptor::Select {
                id,
                options,
                prompt_injected_values,
                ..
            } if id == "effort" => Some((
                options.iter().map(|o| o.id.as_str()).collect(),
                prompt_injected_values.as_deref(),
            )),
            _ => None,
        })
        .unwrap();
    assert_eq!(opus55_effort_ids, vec!["low", "medium", "high"]);
    assert_eq!(opus55_injected, None);

    let opus46 = merged.iter().find(|m| m.slug == "claude-opus-4-6").unwrap();
    let opus46_descs = opus46
        .capabilities
        .as_ref()
        .unwrap()
        .option_descriptors
        .as_deref()
        .unwrap();
    let opus46_effort_ids: Vec<&str> = opus46_descs
        .iter()
        .find_map(|d| match d {
            ProviderOptionDescriptor::Select { id, options, .. } if id == "effort" => {
                Some(options.iter().map(|o| o.id.as_str()).collect())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(
        opus46_effort_ids,
        vec!["low", "medium", "high", "xhigh", "max", "ultrathink"]
    );
    assert!(
        opus46_descs.iter().any(
            |d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "contextWindow")
        ),
        "manifest contextWindow descriptor must be preserved"
    );

    let haiku45 = merged
        .iter()
        .find(|m| m.slug == "claude-haiku-4-5")
        .unwrap();
    let haiku45_caps = haiku45.capabilities.as_ref().unwrap();
    assert_eq!(haiku45_caps.supports_reasoning, None);
    assert!(
        !haiku45_caps
            .option_descriptors
            .as_deref()
            .unwrap_or_default()
            .iter()
            .any(|d| matches!(d, ProviderOptionDescriptor::Boolean { id, .. } if id == "thinking")),
        "live supportsThinkingOff=false must drop thinking boolean descriptor"
    );
}

#[test]
fn sparse_live_report_preserves_manifest_defaults_and_direct_row_beats_alias() {
    let base = manifest_models(Some("2.1.358"));
    let (merged, _) = merge_reported_models(
        base,
        &[
            // Sparse report on opus-5-5 must not strip manifest fastMode or effort descriptors.
            ReportedClaudeModel {
                value: "claude-opus-5-5".into(),
                overflow: Some(true),
                ..Default::default()
            },
            // Alias says fastMode=true, direct row says fastMode=false -> direct wins.
            ReportedClaudeModel {
                value: "opus".into(),
                resolved_model: Some("claude-opus-5-6".into()),
                supports_fast_mode: Some(true),
                ..Default::default()
            },
            ReportedClaudeModel {
                value: "claude-opus-5-6".into(),
                supports_fast_mode: Some(false),
                ..Default::default()
            },
            // Effort disabled + thinking off enabled switches a model cleanly to thinking boolean.
            ReportedClaudeModel {
                value: "claude-opus-4-5".into(),
                supports_effort: Some(false),
                supports_thinking_off: Some(true),
                ..Default::default()
            },
        ],
    );

    let opus55 = merged.iter().find(|m| m.slug == "claude-opus-5-5").unwrap();
    let opus55_caps = opus55.capabilities.as_ref().unwrap();
    assert_eq!(opus55_caps.supports_fast_mode, Some(true));
    assert_eq!(opus55_caps.supports_adaptive_thinking, Some(true));
    assert_eq!(opus55_caps.supports_reasoning, Some(true));

    let opus56 = merged.iter().find(|m| m.slug == "claude-opus-5-6").unwrap();
    let opus56_caps = opus56.capabilities.as_ref().unwrap();
    assert_eq!(opus56_caps.supports_fast_mode, None);

    let opus45 = merged.iter().find(|m| m.slug == "claude-opus-4-5").unwrap();
    let opus45_caps = opus45.capabilities.as_ref().unwrap();
    assert_eq!(opus45_caps.supports_reasoning, Some(true));
    let opus45_descs = opus45_caps.option_descriptors.as_deref().unwrap();
    assert!(
        !opus45_descs
            .iter()
            .any(|d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "effort"))
    );
    assert!(
        opus45_descs
            .iter()
            .any(|d| matches!(d, ProviderOptionDescriptor::Boolean { id, .. } if id == "thinking"))
    );
}

#[test]
fn explicit_1m_sibling_row_does_not_inflate_plain_non_1m_model_context() {
    let base = manifest_models(Some("2.1.358"));
    let (merged, _) = merge_reported_models(
        base,
        &[
            ReportedClaudeModel {
                value: "gateway/plain-first".into(),
                display_name: Some("Gateway Plain".into()),
                ..Default::default()
            },
            ReportedClaudeModel {
                value: "gateway/plain-first[1m]".into(),
                display_name: Some("Gateway Plain 1M".into()),
                ..Default::default()
            },
            ReportedClaudeModel {
                value: "claude-sonnet-4-5".into(),
                display_name: Some("Sonnet 4.5".into()),
                ..Default::default()
            },
            ReportedClaudeModel {
                value: "claude-sonnet-4-5[1m]".into(),
                display_name: Some("Sonnet 4.5 1M".into()),
                ..Default::default()
            },
        ],
    );

    let gw = merged
        .iter()
        .find(|m| m.slug == "gateway/plain-first")
        .expect("gateway model present");
    assert_eq!(
        gw.capabilities
            .as_ref()
            .and_then(|c| c.context_window_tokens),
        None,
        "plain gateway slug without [1m] must not inherit 1M from a deduplicated [1m] sibling"
    );

    let sonnet45 = merged
        .iter()
        .find(|m| m.slug == "claude-sonnet-4-5")
        .expect("sonnet 4.5 present");
    assert_eq!(
        sonnet45
            .capabilities
            .as_ref()
            .and_then(|c| c.context_window_tokens),
        None,
        "plain pre-5.5 sonnet without contextWindow option must not inflate to 1M"
    );
}
