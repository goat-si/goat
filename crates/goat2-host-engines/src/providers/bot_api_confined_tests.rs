//! B-08: the confined factory routes every start through the driver's confined launch.

use super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use goat2_engine_api::vault_fence::{AccountFiles, FILES_UNKNOWN, VaultFenceSupport};

fn spec() -> SessionSpec {
    let mut spec = SessionSpec::new(
        goat2_contracts::ThreadId::new("thr_api"),
        goat2_contracts::EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: goat2_contracts::ModelSelection {
                instance_id: "codex".into(),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/scratch/thr_api".into(),
        },
        crate::engine::McpEndpoint {
            url: "http://127.0.0.1:1/mcp".into(),
            bearer_token: "token".into(),
        },
    );
    spec.native_subagent_limit = Some(4);
    spec.skills.built_in_skills = vec!["screen-code".into()];
    spec.instructions = Some(Instructions {
        append_system_prompt: Some("owner context".into()),
        first_message_preamble: None,
    });
    spec
}

#[tokio::test]
async fn every_start_is_a_confined_start_with_nothing_to_act_with() {
    let fake = FakeEngine::new(FakeScript::default());
    fake.set_bot_api_confinement(true);
    let confined = ConfinedFactory::new(Arc::new(fake.clone()));
    assert!(!confined.send_gate_support());
    assert!(!confined.screen_approval_identity());
    assert!(confined.prewarm_new_thread(&spec()).is_none());
    let handle = confined.start(spec()).await;
    assert!(handle.is_ok());
    let starts = fake.confined_starts();
    assert_eq!(starts.len(), 1);
    let start = &starts[0];
    assert_eq!(start.runtime_mode, RuntimeMode::ApprovalRequired);
    assert_eq!(start.external_mcp_servers, 0);
    assert!(start.skills_empty);
    assert_eq!(start.native_subagent_limit, Some(0));
    assert_eq!(
        start.instructions.as_deref(),
        Some(BOT_API_CONFINED_INSTRUCTIONS)
    );
    assert_eq!(start.cwd, "/scratch/thr_api");
    // A gated start ignores the gate and is confined as well.
    let _ = confined.start_gated(spec(), None).await;
    assert_eq!(fake.confined_starts().len(), 2);
}

#[tokio::test]
async fn an_engine_without_confinement_refuses_before_starting() {
    let fake = FakeEngine::new(FakeScript::default());
    let confined = ConfinedFactory::new(Arc::new(fake.clone()));
    match confined.start(spec()).await {
        Err(EngineError::NotAllowed(why)) => assert_eq!(why, BOT_API_ENGINE_UNSUPPORTED),
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("started"),
    }
    assert!(fake.confined_starts().is_empty());
    assert!(fake.calls().is_empty(), "nothing started");
}

#[test]
fn confine_strips_every_tool_source() {
    let spec = confine(spec());
    assert!(spec.mcp.url.is_empty());
    assert!(spec.mcp.bearer_token.is_empty());
    assert!(spec.external_mcp_servers.is_empty());
    assert!(spec.skills == SessionSkills::default());
}

/// A card stamped by the key of `bot` in `dir`, owner or confined.
fn stamped_card(dir: &std::path::Path, owner: bool) -> goat2_contracts::ThreadCard {
    use goat2_host_gateway::gateway::bot_api::service;
    let bot = goat2_contracts::BotId::new("bot_1");
    let store = &service(dir).store;
    let (_, key) = store.enable(&bot, "device:test").unwrap();
    store.set_acts_as_owner(&bot, owner).unwrap();
    let stamp = store.verify(&bot, Some(&key)).unwrap().stamp();
    let mut card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    card.bot_id = Some(bot);
    card.bot_api_origin = Some(stamp);
    if !owner {
        card.execution_fence = goat2_contracts::bot_api::ExecutionFence::BotApiConfined;
    }
    card
}

/// Review round 2 (P1): the stamp is checked again at the launch itself, for owner and confined
/// API threads alike; a refused launch starts nothing.
#[tokio::test]
async fn the_launch_rechecks_the_stamp_for_every_api_thread() {
    use goat2_host_gateway::gateway::bot_api::service;
    let dir = tempfile::tempdir().unwrap();
    let bot = goat2_contracts::BotId::new("bot_1");
    let fake = FakeEngine::new(FakeScript::default());
    fake.set_bot_api_confinement(true);
    let gate = |card| ApiGateFactory {
        inner: Arc::new(fake.clone()),
        data_dir: dir.path().to_path_buf(),
        card,
    };
    // Owner mode: starts while the grant holds.
    let owner = gate(stamped_card(dir.path(), true));
    assert!(owner.prewarm_new_thread(&spec()).is_none());
    assert!(owner.start(spec()).await.is_ok());
    let started = fake.calls().len();
    // The grant is withdrawn while the next session is prepared: the launch refuses.
    service(dir.path())
        .store
        .set_acts_as_owner(&bot, false)
        .unwrap();
    match owner.start_gated(spec(), None).await {
        Err(EngineError::NotAllowed(why)) => assert!(why.contains("act as the owner"), "{why}"),
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("started after the grant was withdrawn"),
    }
    assert_eq!(fake.calls().len(), started, "nothing started");
    // Confined: a replaced key refuses the confined launch too, inside ConfinedFactory.
    let confined = ConfinedFactory::new(Arc::new(gate(stamped_card(dir.path(), false))));
    assert!(confined.start(spec()).await.is_ok());
    service(dir.path()).store.disable(&bot).unwrap();
    let before = fake.confined_starts().len();
    assert!(matches!(
        confined.start(spec()).await,
        Err(EngineError::NotAllowed(_))
    ));
    assert_eq!(fake.confined_starts().len(), before);
}

/// A driver that answers per account, as the real ones do.
struct Fenceable(FakeEngine);

#[async_trait]
impl EngineFactory for Fenceable {
    async fn start(&self, spec: SessionSpec) -> Result<EngineHandle, EngineError> {
        self.0.start(spec).await
    }

    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        self.0.capabilities()
    }

    fn vault_fence_support(&self, target: &ProviderTarget) -> VaultFenceSupport {
        match target.home {
            Some(_) => VaultFenceSupport::Supported,
            None => VaultFenceSupport::KeychainSignIn,
        }
    }

    fn account_files(&self, target: &ProviderTarget) -> Result<AccountFiles, String> {
        Ok(AccountFiles {
            settings: Vec::new(),
            settings_unknown: None,
            paths: target.home.iter().cloned().collect(),
            runs_fenced: false,
        })
    }
}

/// Full access API threads can run behind the Vault fence like any other. A confined session never has full access.
#[test]
fn the_gate_passes_on_what_the_driver_says_about_the_vault_fence() {
    let account = |home: Option<&str>| ProviderTarget {
        instance_id: "codex".into(),
        launch: None,
        home: home.map(Into::into),
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let dir = tempfile::tempdir().unwrap();
    let gate = Arc::new(ApiGateFactory {
        inner: Arc::new(Fenceable(FakeEngine::new(FakeScript::default()))),
        data_dir: dir.path().to_path_buf(),
        card: stamped_card(dir.path(), true),
    });
    let confined = ConfinedFactory::new(gate.clone());
    let (own, system) = (account(Some("/accounts/2")), account(None));
    assert_eq!(gate.vault_fence_support(&own), VaultFenceSupport::Supported);
    assert_eq!(
        gate.vault_fence_support(&system),
        VaultFenceSupport::KeychainSignIn
    );
    for target in [&own, &system] {
        assert_eq!(
            confined.vault_fence_support(target),
            VaultFenceSupport::Unsupported
        );
    }
    let files = gate.account_files(&own).unwrap();
    assert_eq!(files.paths, [std::path::PathBuf::from("/accounts/2")]);
    assert_eq!(confined.account_files(&own), Ok(files));
    // A driver that says nothing is refused.
    let silent = FakeEngine::new(FakeScript::default()).account_files(&own);
    assert_eq!(silent, Err(FILES_UNKNOWN.to_owned()));
}

/// The launch check answers for Plan mode as the factory it wraps does, for the same account.
#[test]
fn the_launch_check_forwards_plan_mode_of_an_account() {
    let dir = tempfile::tempdir().unwrap();
    let gate = ApiGateFactory {
        inner: Arc::new(super::super::model_elsewhere_tests::PlanInOneAccount(
            FakeEngine::new(FakeScript::default()),
        )),
        data_dir: dir.path().to_path_buf(),
        card: stamped_card(dir.path(), true),
    };
    let probe = super::super::model_elsewhere_tests::entry("with-plan", "codex", None, &[]).probe;
    assert!(gate.supports_plan_mode_for("with-plan", &probe));
    assert!(!gate.supports_plan_mode_for("without-plan", &probe));
}
