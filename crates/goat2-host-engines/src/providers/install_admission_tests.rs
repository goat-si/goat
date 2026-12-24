//! What an install is admitted for: a CLI that is there already, and a copy another package manager owns. No test
//! here reaches an installer.

use super::*;

/// A driver whose check finds what the test says.
#[derive(Default)]
struct Cli {
    row: Mutex<serde_json::Value>,
    checks: AtomicUsize,
}

#[async_trait::async_trait]
impl EngineFactory for Cli {
    async fn start(
        &self,
        _spec: goat2_engine_api::SessionSpec,
    ) -> Result<goat2_engine_api::EngineHandle, EngineError> {
        Err(EngineError::Unsupported("start".into()))
    }
    fn capabilities(&self) -> goat2_contracts::ProviderCapabilities {
        crate::engine::codex::codex_capabilities()
    }
    async fn probe_instance(
        &self,
        _target: &ProviderTarget,
    ) -> Result<ProviderProbeResult, EngineError> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        Ok(serde_json::from_value(self.row.lock().unwrap().clone()).unwrap())
    }
}

fn found(installed: bool, version: Option<&str>, path: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "installed": installed, "version": version, "binaryPath": path, "status": "ready",
        "auth": {"status": "authenticated"}, "models": [], "checkedAt": "2026-12-24T00:00:00Z",
    })
}

async fn codex(row: serde_json::Value) -> (TestHost, Arc<Cli>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let cli = Arc::new(Cli::default());
    *cli.row.lock().unwrap() = row;
    let factory = cli.clone() as Arc<dyn EngineFactory>;
    let providers = Providers::open(dir.path(), [(CODEX.to_owned(), factory)].into());
    providers.enable_install_recipes();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = TestHost {
        providers: Arc::new(providers),
        store: Arc::new(store),
        stopped: Arc::default(),
    };
    host.providers.refresh(&host, Some(CODEX)).await.unwrap();
    (host, cli, dir)
}

#[tokio::test]
async fn a_cli_installed_since_the_last_check_is_not_installed_again() {
    let (host, cli, _dir) = codex(found(false, None, None)).await;
    let after_all = async |seems_here| {
        let providers = &host.providers;
        let checks = cli.checks.load(Ordering::SeqCst);
        let here = providers
            .is_installed_after_all(&host, CODEX, seems_here)
            .await;
        (here, cli.checks.load(Ordering::SeqCst) - checks)
    };
    // Nothing by that name on PATH: the installer starts without waiting for a check.
    assert_eq!(after_all(false).await, (false, 0));
    assert_eq!(after_all(true).await, (false, 1), "still missing");
    // There, but it does not say its version: broken, which the installer repairs.
    *cli.row.lock().unwrap() = found(true, None, Some("/usr/local/bin/codex"));
    assert_eq!(after_all(true).await, (false, 1));
    *cli.row.lock().unwrap() = found(true, Some("0.180.0"), Some("/usr/local/bin/codex"));
    assert_eq!(after_all(true).await, (true, 1));

    let done = Providers::already_installed(install_recipes::recipe_for(CODEX).unwrap());
    assert_eq!(done.phase, ProviderInstallPhase::Succeeded);
    assert!(!done.can_remove, "GOAT did not install it");
}

#[tokio::test]
async fn a_copy_of_another_package_manager_is_refused_with_its_command() {
    let brew = "/opt/homebrew/Cellar/codex/0.170.0/bin/codex";
    let (host, _cli, _dir) = codex(found(true, Some("0.170.0"), Some(brew))).await;
    let refused = host.providers.update_provider(&host, CODEX).await;
    let Err(ProviderRefusal::Invalid(why)) = refused else {
        panic!("{refused:?}");
    };
    assert!(why.ends_with("brew upgrade codex"), "{why}");
    let state = host.providers.state.lock().unwrap();
    assert!(state.installs.is_empty(), "nothing was started");
}
