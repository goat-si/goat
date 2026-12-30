use super::*;

struct MockFetcher(Result<String, String>);

impl PricingFetcher for MockFetcher {
    fn fetch(&self, _url: &str) -> Result<String, String> {
        self.0.clone()
    }
}

fn assert_approx(actual: f64, expected: f64) {
    let diff = (actual - expected).abs();
    assert!(
        diff < 1e-9,
        "expected {expected}, got {actual} (diff {diff})"
    );
}

#[test]
fn parse_litellm_catalog_handles_cache_rates_context_tiers_and_skips_malformed() {
    let payload = r#"{
        "sample_spec": { "input_cost_per_token": 0.0, "output_cost_per_token": 0.0 },
        "anthropic/claude-sonnet-4-6": {
            "litellm_provider": "anthropic",
            "input_cost_per_token": 0.000003,
            "output_cost_per_token": 0.000015,
            "cache_read_input_token_cost": 0.0000003,
            "cache_creation_input_token_cost": 0.00000375,
            "cache_creation_input_token_cost_above_1hr": 0.000006,
            "input_cost_per_token_above_200k_tokens": 0.000006,
            "output_cost_per_token_above_200k_tokens": 0.0000225,
            "cache_read_input_token_cost_above_200k_tokens": 0.0000006,
            "cache_creation_input_token_cost_above_200k_tokens": 0.0000075
        },
        "bedrock/anthropic.claude-sonnet-4-6-v1:0": {
            "litellm_provider": "bedrock",
            "input_cost_per_token": 0.000009,
            "output_cost_per_token": 0.000045
        },
        "bad-negative": {
            "input_cost_per_token": -0.000001,
            "output_cost_per_token": 0.000002
        },
        "missing-output": {
            "input_cost_per_token": 0.000001
        }
    }"#;

    let parsed = parse_litellm_catalog(payload).expect("valid LiteLLM JSON");
    assert!(!parsed.contains_key("sample_spec"));
    assert!(!parsed.contains_key("bad-negative"));
    assert!(!parsed.contains_key("missing-output"));

    // First-party Anthropic rate wins over Bedrock reseller for the bare slug.
    let sonnet = parsed.get("claude-sonnet-4-6").expect("bare alias present");
    assert_approx(sonnet.input_per_million, 3.0);
    assert_approx(sonnet.output_per_million, 15.0);
    assert_approx(sonnet.cache_read_per_million, 0.3);
    assert_approx(sonnet.cache_write_per_million, 3.75);
    assert_approx(sonnet.cache_write_1h_per_million.unwrap(), 6.0);
    assert_eq!(sonnet.context_tiers.len(), 1);
    assert_eq!(sonnet.context_tiers[0].threshold_tokens, 200_000);
    assert_approx(sonnet.context_tiers[0].input_per_million, 6.0);
    assert_approx(sonnet.context_tiers[0].output_per_million, 22.5);

    // Context tier triggers when total_input_tokens > 200_000.
    let under = TokenCounts {
        input_tokens: 150_000,
        cache_read_tokens: 50_000,
        output_tokens: 100_000,
        ..Default::default()
    };
    let over = TokenCounts {
        input_tokens: 200_001,
        output_tokens: 100_000,
        ..Default::default()
    };
    // Under (200k exact): base tier => 0.15*3 + 0.05*0.3 + 0.1*15 = 0.45 + 0.015 + 1.5 = 1.965
    assert_approx(sonnet.estimate_tokens(&under).unwrap().total_usd, 1.965);
    // Over (200,001): >200k tier => 0.200001*6 + 0.1*22.5 = 1.200006 + 2.25 = 3.450006
    assert_approx(sonnet.estimate_tokens(&over).unwrap().total_usd, 3.450006);
}

#[test]
fn precedence_overrides_beat_remote_cache_which_beats_pinned_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let cache_path = tmp.path().join("usage-pricing-cache.json");

    let mut catalog = PricingCatalog::default_offline();
    // Pinned gpt-5.4 is $2.50/M input.
    assert_approx(catalog.lookup("gpt-5.4").unwrap().input_per_million, 2.50);
    assert!(catalog.lookup("custom-litellm-model").is_none());

    let fetcher = MockFetcher(Ok(r#"{
        "gpt-5.4": { "input_cost_per_token": 0.000004, "output_cost_per_token": 0.000020 },
        "custom-litellm-model": { "input_cost_per_token": 0.000001, "output_cost_per_token": 0.000005 }
    }"#
    .to_owned()));
    let count = catalog
        .refresh_remote(
            "https://example.invalid/prices.json",
            &fetcher,
            Some(&cache_path),
        )
        .expect("refresh succeeds");
    assert_eq!(count, 2);
    assert!(cache_path.exists());
    assert_approx(catalog.lookup("gpt-5.4").unwrap().input_per_million, 4.0);
    assert_approx(
        catalog
            .lookup("custom-litellm-model")
            .unwrap()
            .input_per_million,
        1.0,
    );

    // Per-host override beats remote cache AND pinned defaults.
    let mut overrides = BTreeMap::new();
    overrides.insert(
        "gpt-5.4".to_owned(),
        ModelPriceOverride {
            input_per_million: 9.5,
            output_per_million: 30.0,
            cache_read_per_million: Some(1.0),
            cache_write_per_million: None,
            cache_write_1h_per_million: None,
            reasoning_per_million: None,
        },
    );
    catalog.set_overrides(overrides).expect("valid override");
    assert_approx(catalog.lookup("gpt-5.4").unwrap().input_per_million, 9.5);
    assert_approx(
        catalog.lookup("gpt-5.4").unwrap().cache_read_per_million,
        1.0,
    );
    // Unoverridden model still resolves from remote cache.
    assert_approx(
        catalog
            .lookup("custom-litellm-model")
            .unwrap()
            .input_per_million,
        1.0,
    );
    // Pinned-only model still resolves from pinned defaults.
    assert_approx(catalog.lookup("o3-mini").unwrap().input_per_million, 1.10);
}

#[test]
fn invalid_overrides_are_rejected_without_mutating_catalog() {
    let mut catalog = PricingCatalog::default_offline();
    for bad in [-1.0, f64::NAN, f64::INFINITY] {
        let mut map = BTreeMap::new();
        map.insert(
            "gpt-5.4".to_owned(),
            ModelPriceOverride {
                input_per_million: bad,
                output_per_million: 10.0,
                cache_read_per_million: None,
                cache_write_per_million: None,
                cache_write_1h_per_million: None,
                reasoning_per_million: None,
            },
        );
        assert!(catalog.set_overrides(map).is_err());
    }
    assert_eq!(catalog.status().override_models, 0);
}
