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
    let caps = variant_capabilities("other", &variants).unwrap();
    assert_eq!(
        serde_json::to_value(caps).unwrap()["optionDescriptors"][0]["currentValue"],
        "goat:default"
    );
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
