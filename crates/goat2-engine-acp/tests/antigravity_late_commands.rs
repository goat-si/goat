//! Antigravity lists its commands some time after it opened a session. The catalog check waits for them, or
//! the provider row would show none until a chat starts.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
use goat2_engine_acp::probe::ProbeConfig;
use goat2_engine_acp::probe::antigravity::catalog_check_within;
use goat2_engine_api::LaunchSpec;

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");
/// A guard against a hang, never a wait the test needs.
const GUARD: Duration = Duration::from_secs(20);

#[tokio::test]
async fn the_catalog_check_keeps_commands_listed_after_the_session_opened() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(MOCK.into()),
            profile: AntigravityProfile::new(&profile, "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let accounts = flavor.accounts.clone();
    // One model: no model switch gives the list time to arrive.
    let model = r#"[{"value":"gemini-4-neon","name":"Gemini 4 Neon"}]"#;
    let env = [
        ("GOAT_ACP_ANTIGRAVITY", "1"),
        ("GOAT_ACP_ANTIGRAVITY_CATALOG_JSON", model),
        ("GOAT_ACP_COMMANDS_DELAY_MS", "300"),
    ];
    let config = ProbeConfig {
        cwd: Some(dir.path().to_path_buf()),
        launch: Some(LaunchSpec {
            env: BTreeMap::from(env.map(|(name, value)| (name.to_owned(), value.to_owned()))),
            ..LaunchSpec::default()
        }),
        ..Default::default()
    };
    let factory =
        AcpEngineFactory::new(Arc::new(flavor)).with_advertisement_graces(Duration::ZERO, GUARD);
    let outcome = catalog_check_within(&factory, &config, Path::new(MOCK), GUARD * 2).await;
    assert_eq!(outcome, Ok(()));
    let commands = accounts.commands(&profile);
    let names: Vec<_> = commands.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["late"]);
}
