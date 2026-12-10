use super::*;
use axum::{Json, Router, routing::get};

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
    assert!(result.probe.models[0].capabilities.is_some());
    assert!(
        matches!(result.catalog, ProbeCatalogUpdate::Listed(ref catalog) if catalog.skills.len() == 1 && catalog.slash_commands.len() == 2)
    );
    assert_eq!(result.usage, UsageReport::Unchanged);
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
        launch: Some(LaunchSpec {
            binary: Some("/nonexistent/goat-opencode-test".into()),
            args: vec![],
            env: Default::default(),
        }),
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
