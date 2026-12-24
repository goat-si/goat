//! The Part 2 trait defaults: a driver that implements only the required methods reports
//! `Unsupported` for probe, set_config and read_item instead of pretending to succeed.

use goat2_contracts::{
    EngineConfig, EngineItemLocator, ModelSelection, ProviderCapabilities, ProviderInstanceId,
    RuntimeMode,
};
use goat2_engine_api::vault_fence::{FenceRequest, VaultFenceSupport};
use goat2_engine_api::*;

fn caps() -> ProviderCapabilities {
    let json = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../goat2-contracts/tests/fixtures/provider_capabilities/example.json"
    ))
    .expect("capabilities fixture");
    serde_json::from_str(&json).expect("capabilities decode")
}

struct MinimalFactory;

#[async_trait::async_trait]
impl EngineFactory for MinimalFactory {
    async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        Err(EngineError::Unavailable("test".into()))
    }
    fn capabilities(&self) -> ProviderCapabilities {
        caps()
    }
}

struct MinimalSession;

#[async_trait::async_trait]
impl EngineSession for MinimalSession {
    async fn start_turn(
        &self,
        _inputs: Vec<EngineInput>,
        _settings: &TurnSettings,
    ) -> TurnStartResult {
        TurnStartResult::Unknown {
            reason: "test".into(),
        }
    }
    async fn steer(&self, _turn_id: &str, _inputs: Vec<EngineInput>) -> SteerResult {
        SteerResult::Unknown {
            reason: "test".into(),
        }
    }
    async fn interrupt(&self, _turn_id: &str) -> Result<(), EngineError> {
        Ok(())
    }
    async fn answer_request(&self, _key: &str, _answer: RequestAnswer) -> Result<(), EngineError> {
        Ok(())
    }
    async fn shutdown(&self) {}
}

/// A driver has to say itself that it can start behind the fence, and a session has no fence unless the host asks.
#[test]
fn nothing_is_fenced_by_default() {
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    assert_eq!(
        MinimalFactory.vault_fence_support(&target),
        VaultFenceSupport::Unsupported
    );

    let model = ModelSelection {
        instance_id: ProviderInstanceId::from("codex"),
        model: "m".into(),
        options: None,
    };
    let engine = EngineConfig::new(model, RuntimeMode::FullAccess, "/tmp".into());
    let mcp = McpEndpoint {
        url: String::new(),
        bearer_token: String::new(),
    };
    let spec = SessionSpec::new("thread".into(), engine, mcp);
    assert_eq!(spec.vault_fence, None);
    let request = FenceRequest::new("/opt/goat/goat2-sandbox-exec", &b"/home/me/.goat2"[..]);
    let spec = spec.with_vault_fence(Some(request.clone()));
    assert_eq!(spec.vault_fence, Some(request));
    let printed = format!("{spec:?}");
    assert!(!printed.contains("/opt/goat"), "{printed}");
}

#[tokio::test]
async fn probe_and_set_config_default_to_unsupported() {
    let factory = MinimalFactory;
    assert!(matches!(
        factory.probe().await,
        Err(EngineError::Unsupported(_))
    ));
    assert!(factory.capabilities().turns.supports_interrupt);

    let settings = TurnSettings::new(
        ModelSelection {
            instance_id: ProviderInstanceId::from("claudeAgent"),
            model: "claude-opus-5-5".into(),
            options: None,
        },
        RuntimeMode::Auto,
    );
    assert!(matches!(
        MinimalSession.set_config(&settings).await,
        Err(EngineError::Unsupported(_))
    ));

    let locator = EngineItemLocator {
        turn_id: "turn-1".into(),
        item_id: "item-1".into(),
    };
    assert!(matches!(
        MinimalSession.read_item(&locator).await,
        Err(EngineError::Unsupported(_))
    ));

    // An engine that never offers continuations declines one, so the host drops its input.
    assert!(matches!(
        MinimalSession
            .start_continuation("wake-1", Vec::new(), &settings)
            .await,
        TurnStartResult::Declined { .. }
    ));

    // P0-01.8: an engine that keeps no copy of its instructions has nothing to withdraw.
    assert!(MinimalSession.withdraw_memory(None).await.is_ok());
    assert!(
        MinimalSession
            .withdraw_memory(Some(Instructions::default()))
            .await
            .is_ok()
    );
}

/// Overrides only probe_instance (as every driver did before probe options existed).
struct InstanceProbeFactory;

#[async_trait::async_trait]
impl EngineFactory for InstanceProbeFactory {
    async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        Err(EngineError::Unavailable("test".into()))
    }
    fn capabilities(&self) -> ProviderCapabilities {
        caps()
    }
    async fn probe_instance(
        &self,
        target: &ProviderTarget,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        Err(EngineError::Unavailable(format!(
            "probe_instance {}",
            target.instance_id
        )))
    }
}

#[tokio::test]
async fn probe_instance_with_defaults_to_probe_instance() {
    assert!(!ProbeOptions::default().refresh_models);
    let reload = ProbeOptions::default().with_refresh_models(true);
    assert!(reload.refresh_models);
    assert!(!reload.clone().with_refresh_models(false).refresh_models);
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("codex-2"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    for options in [ProbeOptions::default(), reload] {
        match InstanceProbeFactory
            .probe_instance_with(&target, &options)
            .await
        {
            Err(EngineError::Unavailable(why)) => assert_eq!(why, "probe_instance codex-2"),
            other => panic!("{options:?}: {other:?}"),
        }
        match InstanceProbeFactory
            .probe_instance_full(&target, &options)
            .await
        {
            Err(EngineError::Unavailable(why)) => assert_eq!(why, "probe_instance codex-2"),
            other => panic!("{options:?}: {other:?}"),
        }
    }
}

/// A driver that does not say where its sign-in lives is never signed out by the host itself.
#[test]
fn a_driver_does_not_claim_a_credential_home_by_default() {
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("cursor-2"),
        launch: None,
        home: Some("/home/of/cursor-2".into()),
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    assert_eq!(InstanceProbeFactory.credential_home(&target), None);
}

struct OkProbeFactory;

#[async_trait::async_trait]
impl EngineFactory for OkProbeFactory {
    async fn start(&self, _spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        Err(EngineError::Unavailable("test".into()))
    }
    fn capabilities(&self) -> ProviderCapabilities {
        caps()
    }
    async fn probe_instance(
        &self,
        _target: &ProviderTarget,
    ) -> Result<goat2_contracts::ProviderProbeResult, EngineError> {
        Ok(serde_json::from_value(serde_json::json!({
            "installed": true,
            "version": "1.0.0",
            "status": "ready",
            "auth": { "status": "authenticated" },
            "models": [],
            "checkedAt": "2026-11-30T00:00:00Z"
        }))
        .expect("probe result"))
    }
}

#[tokio::test]
async fn probe_instance_full_defaults_to_unchanged_usage() {
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::from("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let outcome = OkProbeFactory
        .probe_instance_full(&target, &ProbeOptions::default())
        .await
        .expect("probe ok");
    assert_eq!(outcome.probe.version.as_deref(), Some("1.0.0"));
    assert_eq!(outcome.usage, ProbeUsageUpdate::Unchanged);
}
