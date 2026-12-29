use super::*;
use axum::{Json, Router, routing::get};
use goat2_engine_api::LaunchSpec;

#[tokio::test]
async fn external_inventory_maps_models_and_catalog() {
    let app = Router::new()
        .route("/global/health", get(|| async { Json(json!({"healthy":true,"version":"1.15.13"})) }))
        .route("/provider", get(|| async { Json(json!({"all":[{"id":"openai","models":{"x":{"id":"x","name":"X","variants":{"low":{},"medium":{}}}}}],"connected":["openai"],"default":{"openai":"x"}})) }))
        .route("/skill", get(|| async { Json(json!([{"name":"test","location":"/skill"}])) }))
        .route("/command", get(|| async { Json(json!([{"name":"foo"}])) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let params = ProbeParams {
        instance_id: "opencode".into(),
        cwd: None,
        launch: None,
        external: Some(crate::seam::ExternalServer {
            url,
            password: String::new(),
        }),
    };
    let result = probe(params).await.unwrap();
    assert_eq!(
        result.probe.status,
        goat2_contracts::ServerProviderState::Ready
    );
    assert_eq!(result.probe.models[0].slug, "openai/x");
    assert_eq!(
        result.probe.auth.uses_gemini_api, None,
        "a model without its API package"
    );
    assert!(result.probe.models[0].capabilities.is_some());
    assert!(
        matches!(result.catalog, ProbeCatalogUpdate::Listed(ref catalog) if catalog.skills.len() == 1 && catalog.slash_commands.len() == 2)
    );
    assert_eq!(result.usage, UsageReport::Unchanged);
    assert_eq!(result.probe.message, None);
}

/// A server without a provider is installed and answers, so the person has to be told what is missing.
#[tokio::test]
async fn an_inventory_without_a_usable_provider_says_to_connect_one() {
    let model = json!({"x": {"id": "x", "name": "X"}});
    for inventory in [
        json!({"all": [{"id": "openai", "models": model}], "connected": []}),
        json!({"all": [{"id": "openai", "models": {}}], "connected": ["openai"]}),
        json!({"all": []}),
    ] {
        let app = Router::new()
            .route(
                "/global/health",
                get(|| async { Json(json!({"healthy": true, "version": "1.19.6"})) }),
            )
            .route("/provider", get(|| async { Json(inventory) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let params = ProbeParams {
            instance_id: "opencode".into(),
            cwd: None,
            launch: None,
            external: Some(crate::seam::ExternalServer {
                url,
                password: String::new(),
            }),
        };
        let probe = probe(params).await.unwrap().probe;
        assert_eq!(probe.status, goat2_contracts::ServerProviderState::Warning);
        assert_eq!(probe.message.as_deref(), Some(CONNECT_PROVIDER_EXTERNAL));
    }
    assert!(CONNECT_PROVIDER.contains("opencode auth login"));
    assert!(CONNECT_PROVIDER_EXTERNAL.contains("opencode auth login"));
}

#[test]
fn a_gemini_api_is_found_in_connected_providers_only() {
    let provider = |id: &str, npm: &str| json!({"id":id,"models":{"m":{"id":"m","name":"M","api":{"id":"m","npm":npm,"url":""}}}});
    let all = json!([
        provider("openai", "@ai-sdk/openai"),
        provider("work", "@ai-sdk/google")
    ]);
    for (connected, expected) in [
        (json!(["openai"]), Some(false)),
        (json!(["openai", "work"]), Some(true)),
        (json!(["openai", "missing"]), None),
        (json!(["work", "missing"]), Some(true)),
        (json!([]), None),
    ] {
        assert_eq!(
            uses_gemini_api(&json!({"all": all, "connected": connected})),
            expected,
            "{connected}"
        );
    }
    assert_eq!(uses_gemini_api(&json!({"all": all})), None);
}

#[test]
fn a_gemini_key_from_a_config_file_is_not_the_stored_one() {
    let stored = |source: &str, options: Value, connected: Value| {
        let model = json!({"id":"m","name":"M","api":{"id":"m","npm":"@ai-sdk/google","url":""}});
        uses_stored_gemini_key(&json!({"connected": connected, "all": [
            {"id":"google","source":source,"options":options,"models":{"m":model}}
        ]}))
    };
    assert!(stored("api", json!({}), json!(["google"])));
    assert!(stored("env", json!({}), json!(["google"])));
    assert!(!stored("config", json!({}), json!(["google"])));
    assert!(!stored("api", json!({"apiKey": "k"}), json!(["google"])));
    assert!(!stored("api", json!({}), json!(["google", "missing"])));
}

#[test]
fn variant_default_rules_follow_provider() {
    let variants = ["low".into(), "high".into()];
    let caps = variant_capabilities("anthropic", &variants).unwrap();
    let encoded = serde_json::to_value(caps).unwrap();
    assert_eq!(encoded["optionDescriptors"][0]["currentValue"], "high");
    assert_eq!(encoded["optionDescriptors"][0]["role"], "reasoning");
    let caps = variant_capabilities("other", &variants).unwrap();
    let encoded = serde_json::to_value(caps).unwrap();
    assert_eq!(
        encoded["optionDescriptors"][0]["currentValue"],
        "goat:default"
    );
    assert_eq!(encoded["optionDescriptors"][0]["role"], "reasoning");
}

#[test]
fn inventory_parses_live_opencode_1_19_6_capabilities_and_edge_cases() {
    use goat2_contracts::{
        ModelInputModalities, ProviderOptionDescriptor, ProviderOptionRole,
        limits::MAX_SAFE_WIRE_INTEGER,
    };

    let inventory = json!({
        "connected": ["openai", "anthropic", "xai", "google"],
        "default": { "openai": "gpt-6.3-astra" },
        "all": [
            {
                "id": "openai",
                "models": {
                    "gpt-6.3-astra": {
                        "id": "gpt-6.3-astra",
                        "name": "GPT-6.3 Astra",
                        "limit": { "context": 400_000, "input": 272_000, "output": 128_000 },
                        "capabilities": {
                            "reasoning": true,
                            "input": { "text": true, "image": true, "audio": false, "video": false, "pdf": true }
                        },
                        "variants": { "low": {}, "medium": {}, "high": {}, "xhigh": {} }
                    },
                    "gpt-4.1-mini": {
                        "id": "gpt-4.1-mini",
                        "name": "GPT-4.1 Mini",
                        "limit": { "context": 128_000, "output": 16_384 },
                        "capabilities": {
                            "reasoning": false,
                            "input": { "text": true, "image": false, "audio": false, "video": false, "pdf": false }
                        },
                        "variants": {}
                    },
                    "edge-limits": {
                        "id": "edge-limits",
                        "name": "Edge Limits",
                        "limit": { "context": 0, "output": MAX_SAFE_WIRE_INTEGER + 1 },
                        "capabilities": { "reasoning": "yes", "input": "invalid" },
                        "variants": {}
                    },
                    "safe-boundary": {
                        "id": "safe-boundary",
                        "name": "Safe Boundary",
                        "limit": { "context": MAX_SAFE_WIRE_INTEGER, "output": 32_768.0 },
                        "variants": {}
                    },
                    "bad-numbers": {
                        "id": "bad-numbers",
                        "name": "Bad Numbers",
                        "limit": { "context": -100, "output": 128.5 },
                        "variants": {}
                    }
                }
            },
            {
                "id": "anthropic",
                "models": {
                    "claude-opus-5-6": {
                        "id": "claude-opus-5-6",
                        "name": "Claude Opus 5.6",
                        "limit": { "context": 1_000_000, "output": 128_000 },
                        "capabilities": {
                            "reasoning": true,
                            "input": { "text": true, "image": true, "audio": false, "video": false, "pdf": true }
                        },
                        "variants": { "low": {}, "medium": {}, "high": {}, "max": {} }
                    }
                }
            },
            {
                "id": "xai",
                "models": {
                    "grok-4.7": {
                        "id": "grok-4.7",
                        "name": "Grok 4.7",
                        "limit": { "context": 256_000, "output": 64_000 },
                        "capabilities": {
                            "reasoning": true,
                            "input": { "text": true, "image": true, "audio": false, "video": false, "pdf": false }
                        }
                    }
                }
            },
            {
                "id": "google",
                "models": {
                    "gemini-4-neon": {
                        "id": "gemini-4-neon",
                        "name": "Gemini 4 Neon",
                        "limit": { "context": 1_048_576, "output": 65_536 },
                        "capabilities": {
                            "reasoning": true,
                            "input": { "text": true, "image": true, "audio": true, "video": true, "pdf": true }
                        },
                        "variants": { "low": {}, "high": {} }
                    }
                }
            }
        ]
    });

    let probe_result = report(
        true,
        Some("1.19.6".into()),
        "ready",
        "authenticated",
        inventory_models(&inventory),
        None,
        None,
    )
    .probe;
    assert_eq!(
        probe_result.status,
        goat2_contracts::ServerProviderState::Ready
    );
    let by_slug = |slug: &str| {
        probe_result
            .models
            .iter()
            .find(|m| m.slug == slug)
            .unwrap_or_else(|| panic!("missing model {slug}"))
    };

    let astra = by_slug("openai/gpt-6.3-astra")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(astra.context_window_tokens, Some(400_000));
    assert_eq!(astra.max_output_tokens, Some(128_000));
    assert_eq!(astra.supports_reasoning, Some(true));
    assert_eq!(
        astra.input_modalities,
        Some(ModelInputModalities {
            image: Some(true),
            audio: None,
            pdf: Some(true),
            video: None,
        })
    );
    assert!(matches!(
        astra.option_descriptors.as_deref(),
        Some([ProviderOptionDescriptor::Select {
            id,
            role: Some(ProviderOptionRole::Reasoning),
            current_value,
            ..
        }]) if id == "variant" && current_value.as_deref() == Some("medium")
    ));

    let opus = by_slug("anthropic/claude-opus-5-6")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(opus.context_window_tokens, Some(1_000_000));
    assert_eq!(opus.max_output_tokens, Some(128_000));
    assert_eq!(opus.supports_reasoning, Some(true));
    assert_eq!(
        opus.input_modalities,
        Some(ModelInputModalities {
            image: Some(true),
            audio: None,
            pdf: Some(true),
            video: None,
        })
    );
    assert!(matches!(
        opus.option_descriptors.as_deref(),
        Some([ProviderOptionDescriptor::Select {
            role: Some(ProviderOptionRole::Reasoning),
            current_value,
            ..
        }]) if current_value.as_deref() == Some("high")
    ));

    let grok = by_slug("xai/grok-4.7").capabilities.as_ref().unwrap();
    assert_eq!(grok.context_window_tokens, Some(256_000));
    assert_eq!(grok.max_output_tokens, Some(64_000));
    assert_eq!(grok.supports_reasoning, Some(true));
    assert_eq!(
        grok.input_modalities,
        Some(ModelInputModalities {
            image: Some(true),
            audio: None,
            pdf: None,
            video: None,
        })
    );
    assert!(grok.option_descriptors.is_none());

    let gemini = by_slug("google/gemini-4-neon")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(gemini.context_window_tokens, Some(1_048_576));
    assert_eq!(gemini.max_output_tokens, Some(65_536));
    assert_eq!(gemini.supports_reasoning, Some(true));
    assert_eq!(
        gemini.input_modalities,
        Some(ModelInputModalities {
            image: Some(true),
            audio: Some(true),
            pdf: Some(true),
            video: Some(true),
        })
    );

    let mini = by_slug("openai/gpt-4.1-mini")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(mini.context_window_tokens, Some(128_000));
    assert_eq!(mini.max_output_tokens, Some(16_384));
    assert_eq!(mini.supports_reasoning, Some(false));
    assert_eq!(mini.input_modalities, None);
    assert!(mini.option_descriptors.is_none());

    assert_eq!(by_slug("openai/edge-limits").capabilities, None);
    assert_eq!(by_slug("openai/bad-numbers").capabilities, None);

    let boundary = by_slug("openai/safe-boundary")
        .capabilities
        .as_ref()
        .unwrap();
    assert_eq!(boundary.context_window_tokens, Some(MAX_SAFE_WIRE_INTEGER));
    assert_eq!(boundary.max_output_tokens, Some(32_768));
}

#[tokio::test]
async fn missing_cli_reports_missing_and_clears_usage() {
    let result = probe(ProbeParams {
        instance_id: "opencode".into(),
        cwd: None,
        launch: Some(
            LaunchSpec {
                binary: Some("/nonexistent/goat-opencode-test".into()),
                args: vec![],
                env: Default::default(),
            }
            .into(),
        ),
        external: None,
    })
    .await
    .unwrap();
    assert!(!result.probe.installed);
    assert_eq!(result.usage, UsageReport::Clear);
    assert_eq!(
        result.probe.cli,
        Some(goat2_contracts::ServerProviderCli::Missing)
    );
}

/// #5555 (E2E-Linux): OpenCode lists the model snapshot built into its binary until `<XDG cache>/opencode/models.json`
/// exists, and that snapshot can name models models.dev no longer serves (`opencode/flint-40b-free`). A first probe
/// therefore refreshes the catalog (`opencode models --refresh`) before its server reads the inventory.
#[cfg(unix)]
mod first_run_models {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A fake `opencode`: records each call in `$PWD/calls.txt`; `models --refresh` writes the cache file as OpenCode
    /// does; `serve` exits at once (the probe then reports it could not start the server).
    const FAKE: &str = r#"#!/bin/sh
echo "$*" >> "$PWD/calls.txt"
case "$1" in
--version) echo 1.19.6 ;;
models) mkdir -p "$XDG_CACHE_HOME/opencode" && printf '{}' > "$XDG_CACHE_HOME/opencode/models.json" ;;
*) exit 1 ;;
esac
"#;

    #[tokio::test]
    async fn a_first_probe_refreshes_the_model_catalog_before_the_server_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("opencode");
        std::fs::write(&binary, FAKE).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cache = dir.path().join("cache");
        let _ = probe(ProbeParams {
            instance_id: "opencode".into(),
            cwd: Some(dir.path().to_path_buf()),
            launch: Some(
                LaunchSpec {
                    binary: Some(binary),
                    args: vec![],
                    // Empty values hide the runner's own catalog settings, so only the cache folder decides.
                    env: [
                        ("XDG_CACHE_HOME", cache.display().to_string()),
                        ("OPENCODE_MODELS_PATH", String::new()),
                        ("OPENCODE_MODELS_URL", String::new()),
                        ("OPENCODE_DISABLE_MODELS_FETCH", String::new()),
                    ]
                    .into_iter()
                    .map(|(key, value)| (key.to_owned(), value))
                    .collect(),
                }
                .into(),
            ),
            external: None,
        })
        .await
        .unwrap();
        let calls = std::fs::read_to_string(dir.path().join("calls.txt")).unwrap();
        let calls: Vec<&str> = calls.lines().collect();
        assert_eq!(calls.first(), Some(&"--version"), "{calls:?}");
        assert_eq!(calls.get(1), Some(&"models --refresh"), "{calls:?}");
        assert!(
            calls.get(2).is_some_and(|line| line.starts_with("serve")),
            "{calls:?}"
        );
        assert!(cache.join("opencode/models.json").is_file());
    }
}
