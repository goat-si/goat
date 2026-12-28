use super::*;

#[test]
fn plan_support_delegates_to_factory_across_drivers() {
    let engine = crate::engine::fake::FakeEngine::new(crate::engine::fake::FakeScript::default());
    engine.set_supports_plan_mode(true);
    let probe = entry("codex", "codex", None, &[]).probe;
    for driver in ["codex", "opencode", "claudeAgent", "acpRegistry"] {
        assert!(
            plan_mode_support(driver, &engine, &probe, true).supported,
            "driver {driver} should inherit Plan support from its factory"
        );
    }
    engine.set_supports_plan_mode(false);
    for driver in ["codex", "pi", "unknown"] {
        let result = plan_mode_support(driver, &engine, &probe, true);
        assert!(!result.supported);
        assert_eq!(
            result.reason.as_deref(),
            Some("the selected provider does not support Plan mode")
        );
    }
    engine.set_supports_plan_mode(true);
    assert!(!plan_mode_support("codex", &engine, &probe, false).supported);
    for status in [ServerProviderState::Error, ServerProviderState::Disabled] {
        let mut failed = probe.clone();
        failed.status = status;
        failed.message = Some("probe unavailable".into());
        let support = plan_mode_support("codex", &engine, &failed, true);
        assert!(!support.supported);
        assert_eq!(support.reason.as_deref(), Some("probe unavailable"));
    }
    let checking = status_only(ServerProviderState::Warning, CHECKING);
    assert!(!plan_mode_support("codex", &engine, &checking, true).supported);
}

pub(super) fn entry(
    id: &str,
    driver: &str,
    agent: Option<&str>,
    models: &[&str],
) -> ServerProviderEntry {
    let models: Vec<serde_json::Value> = models
            .iter()
            .map(|m| serde_json::json!({ "slug": m, "name": m, "isCustom": false, "isDefault": false, "capabilities": null }))
            .collect();
    ServerProviderEntry {
        show_interaction_mode_toggle: false,
        workspace_snapshots: None,
        catalog_digest: None,
        plan_mode: goat2_contracts::ProviderPlanMode {
            supported: false,
            reason: Some("the selected provider does not support Plan mode".into()),
        },
        instance_id: id.into(),
        driver: driver.into(),
        display_name: None,
        account_name: None,
        enabled: true,
        acp_agent_id: agent.map(Into::into),
        setup: None,
        capabilities: crate::engine::codex::codex_capabilities(),
        probe: serde_json::from_value(serde_json::json!({
            "installed": true, "version": "1.0.0", "status": "ready",
            "auth": { "status": "authenticated", "type": "chatgpt" },
            "models": models, "checkedAt": "2026-11-29T00:00:00Z"
        }))
        .unwrap(),
        auth_flow: None,
        install: None,
        usage: None,
        config: Vec::new(),
        environment: Vec::new(),
        code_mode: None,
        code_mode_note: None,
        auto_compact_window: None,
        share_active_thread_mcp: false,
        account_health: None,
        capability_manifest: None,
    }
}

/// G9c review r2 P2: two ACP registry agents share the acpRegistry driver but are different
/// providers; a model only agent B lists is refused on agent A, and the reverse.
#[test]
fn registry_agents_are_providers_of_their_own() {
    let dir = tempfile::tempdir().unwrap();
    let providers = Providers::open(dir.path(), BTreeMap::new());
    providers.list.send_replace(Some(vec![
        entry("agent-a", ACP_REGISTRY, Some("a"), &["a-model"]),
        entry("agent-b", ACP_REGISTRY, Some("b"), &["b-model"]),
        entry("agent-a-2", ACP_REGISTRY, Some("a"), &["a-plus"]),
    ]));
    assert_eq!(
        providers.model_elsewhere("agent-a", "b-model").as_deref(),
        Some("agent-b")
    );
    assert_eq!(
        providers.model_elsewhere("agent-b", "a-model").as_deref(),
        Some("agent-a")
    );
    // Another instance of the same agent lists it: its own model.
    assert_eq!(providers.model_elsewhere("agent-a", "a-plus"), None);
    assert_eq!(providers.model_elsewhere("agent-a", "custom"), None);
}

/// G9c review r3 P2: a failed own probe can still carry fallback entries (Fx "Default"):
/// unknown, nothing refused. Another provider's custom entry is no proof it owns the id.
#[test]
fn failed_own_probes_and_custom_entries_refuse_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let providers = Providers::open(dir.path(), BTreeMap::new());
    let mut failed = entry("fx", "fx", None, &["Default"]);
    failed.probe.status = ServerProviderState::Error;
    let mut claude = entry(
        "claudeAgent",
        "claudeAgent",
        None,
        &["claude-sonnet-5-5", "typed-id"],
    );
    claude.probe.models[1].is_custom = true;
    providers.list.send_replace(Some(vec![
        failed,
        entry("codex", "codex", None, &["gpt-6.1-terra"]),
        claude,
    ]));
    assert_eq!(providers.model_elsewhere("fx", "claude-sonnet-5-5"), None);
    assert_eq!(providers.model_elsewhere("codex", "typed-id"), None);
    assert_eq!(
        providers
            .model_elsewhere("codex", "claude-sonnet-5-5")
            .as_deref(),
        Some("claudeAgent")
    );
}

#[test]
fn sanitize_probe_turns_blank_version_and_optional_strings_into_none() {
    let mut raw = entry("pi", "pi", None, &["default"]).probe;
    raw.version = Some("   ".into());
    raw.installed_version = Some(Some(" \t ".into()));
    raw.binary_path = Some("".into());
    raw.message = Some(" \n ".into());
    raw.auth.auth_type = Some("".into());
    raw.auth.label = Some("  Pro  ".into());
    raw.auth.email = Some(" ".into());
    raw.auth.profile_id = Some("".into());
    raw.auth.workspace_id = Some("  ".into());
    raw.auth.endpoint = Some("".into());
    raw.models[0].short_name = Some(" ".into());
    raw.models[0].sub_provider = Some("".into());
    raw.models[0].aliases = Some(vec![" ".into(), "  pi-def  ".into()]);

    let cleaned = sanitize_probe(raw);
    assert_eq!(cleaned.version, None);
    assert_eq!(cleaned.installed_version, Some(None));
    assert_eq!(cleaned.binary_path, None);
    assert_eq!(cleaned.message, None);
    assert_eq!(cleaned.auth.auth_type, None);
    assert_eq!(cleaned.auth.label.as_deref(), Some("Pro"));
    assert_eq!(cleaned.auth.email, None);
    assert_eq!(cleaned.auth.profile_id, None);
    assert_eq!(cleaned.auth.workspace_id, None);
    assert_eq!(cleaned.auth.endpoint, None);
    assert_eq!(cleaned.models[0].short_name, None);
    assert_eq!(cleaned.models[0].sub_provider, None);
    assert_eq!(cleaned.models[0].aliases, Some(vec!["pi-def".into()]));

    // Wire JSON must never carry blank strings for version/optional fields.
    let json = serde_json::to_value(&cleaned).unwrap();
    assert_eq!(json["version"], serde_json::Value::Null);
    assert_eq!(json["installedVersion"], serde_json::Value::Null);
    assert!(json.get("message").is_none());
    assert!(json.get("binaryPath").is_none());
}

/// A factory two accounts share, whose agent has Plan mode only in the account "with-plan".
pub(super) struct PlanInOneAccount(pub crate::engine::fake::FakeEngine);

#[async_trait::async_trait]
impl EngineFactory for PlanInOneAccount {
    async fn start(
        &self,
        spec: crate::engine::SessionSpec,
    ) -> Result<crate::engine::EngineHandle, EngineError> {
        self.0.start(spec).await
    }
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        self.0.capabilities()
    }
    fn supports_plan_mode(&self, instance_id: &str, _: &ProviderProbeResult) -> bool {
        instance_id == "with-plan"
    }
}

/// A host with nothing but accounts, that offers Plan mode.
#[derive(Clone)]
struct PlanHost {
    providers: Arc<Providers>,
    store: Arc<dyn goat2_host_store::ThreadStore>,
}

#[async_trait::async_trait]
impl crate::ProvidersHost for PlanHost {
    fn track(&self, _: &tokio::task::JoinHandle<()>) {}
    fn publish_refreshed(&self, _: &goat2_contracts::ThreadId) -> bool {
        false
    }
    fn signin_links(&self) -> Vec<crate::SigninLink> {
        Vec::new()
    }
    fn store(&self) -> &Arc<dyn goat2_host_store::ThreadStore> {
        &self.store
    }
    fn providers(&self) -> &Providers {
        &self.providers
    }
    fn sandbox_gate_reason(&self) -> Option<String> {
        None
    }
    fn plan_mode_enabled(&self) -> bool {
        true
    }
    async fn host_skills(
        &self,
        _: &str,
        _: Option<&str>,
    ) -> Vec<goat2_contracts::ServerProviderSkill> {
        Vec::new()
    }
    fn clone_host(&self) -> Arc<dyn crate::ProvidersHost> {
        Arc::new(self.clone())
    }
}

/// Every place the host asks about Plan mode names the account it asks for.
#[tokio::test]
async fn plan_mode_is_asked_for_the_account() {
    let dir = tempfile::tempdir().unwrap();
    let engine = crate::engine::fake::FakeEngine::new(crate::engine::fake::FakeScript::default());
    let factory: Arc<dyn EngineFactory> = Arc::new(PlanInOneAccount(engine));
    let (store, _) = goat2_host_store::LaneAStore::open(&dir.path().join("store")).unwrap();
    let host = PlanHost {
        providers: Arc::new(Providers::open(
            dir.path(),
            [("codex".to_owned(), factory)].into(),
        )),
        store: Arc::new(store),
    };
    {
        let mut state = host.providers.state.lock().unwrap();
        for id in ["with-plan", "without-plan"] {
            let mut instance = ProviderInstance::default_slot("codex");
            instance.instance_id = id.to_owned();
            state.instances.push(instance);
            let probe = entry(id, "codex", None, &[]).probe;
            state.probes.insert(id.to_owned(), probe);
        }
    }
    let listed = {
        let state = host.providers.state.lock().unwrap();
        host.providers.entries(&host, &state, &[])
    };
    for (id, supported) in [("with-plan", true), ("without-plan", false)] {
        let instance = ProviderInstanceId::new(id);
        let now = host.providers.instance_plan_mode_now(&instance, true);
        assert_eq!(now.supported, supported, "{id}: {now:?}");
        let waited = host
            .providers
            .instance_plan_mode_within(&host, &instance, true, Duration::from_secs(5))
            .await;
        assert_eq!(waited.supported, supported, "{id}: {waited:?}");
        let row = listed
            .iter()
            .find(|row| row.instance_id == instance)
            .unwrap();
        assert_eq!(row.plan_mode.supported, supported, "{id}");
    }
}
