//! Exercise discovery through the real probe dispatch with an instance-specific PATH.
// discipline-allow: test-bloat-ratio these cover the checks of five agents, whose code is in files of their own
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::AcpEngineFactory;
use crate::agents::{antigravity::Antigravity, fx::Fx, grok::Grok};
use crate::registry::{RegistryAgentFlavor, local_preset};
use crate::test_script::write_script;
use goat2_contracts::{ServerProviderAuthStatus, ServerProviderState};
use goat2_engine_api::macos_asks::test_support::{AsksAbout, ask_about};

/// A check passes over the one that macOS would ask a person about.
fn setup(root: &Path, name: &str, working: &str) -> (ProbeConfig, AsksAbout) {
    let dirs = ["missing", "broken", "alias", "asks", "good"].map(|dir| root.join(dir));
    for dir in &dirs {
        std::fs::create_dir(dir).unwrap();
    }
    write_script(&dirs[0].join(name), "#!/goat-no-such-interpreter\n");
    write_script(
        &dirs[1].join(name),
        r#"#!/bin/sh
echo broken >> "$MARKER"
echo "Error: Cannot find module 'private text'" >&2
echo 'Node.js v24.0.0' >&2
exit 1
"#,
    );
    std::os::unix::fs::symlink(dirs[1].join(name), dirs[2].join(name)).unwrap();
    write_script(
        &dirs[3].join(name),
        "#!/bin/sh\necho asked >> \"$MARKER\"\nexit 1\n",
    );
    write_script(&dirs[4].join(name), working);
    let config = ProbeConfig {
        cwd: Some(root.into()),
        launch: Some(LaunchSpec {
            env: BTreeMap::from([
                (
                    "PATH".into(),
                    std::env::join_paths(dirs).unwrap().into_string().unwrap(),
                ),
                ("HOME".into(), root.display().to_string()),
                ("MARKER".into(), root.join("marker").display().to_string()),
            ]),
            ..Default::default()
        }),
        ..Default::default()
    };
    (config, ask_about(&root.join("asks").join(name)))
}

fn marker(root: &Path) -> String {
    std::fs::read_to_string(root.join("marker")).unwrap()
}

#[tokio::test]
async fn fx_pins_status_and_models_and_reports_only_safe_node_cause_on_explicit_failure() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut config, _asks) = setup(
        root,
        "fx",
        r#"#!/bin/sh
case "$1" in
  --version) echo 1.0.3 ;;
  status) echo '{"auth":"missing"}' ;;
  models) echo '{"ids":["from-winner"]}' ;;
esac
"#,
    );
    let factory = AcpEngineFactory::new(Arc::new(Fx::default()));
    let probe = fx::check_fx_provider_status(&factory, &config).await;
    assert_eq!(probe.binary_path.as_deref(), root.join("good/fx").to_str());
    assert_eq!(probe.auth.status, ServerProviderAuthStatus::Unauthenticated);
    assert!(probe.models.iter().any(|m| m.slug == "from-winner"));
    assert_eq!(marker(root), "broken\n");

    config.launch.as_mut().unwrap().binary = Some(root.join("broken/fx"));
    let probe = fx::check_fx_provider_status(&factory, &config).await;
    assert_eq!(probe.status, ServerProviderState::Error);
    assert_eq!(
        probe.binary_path.as_deref(),
        root.join("broken/fx").to_str()
    );
    let message = probe.message.unwrap();
    assert!(message.contains("Error: Cannot find module"));
    assert!(!message.contains("private") && !message.contains("Node.js"));
}

#[tokio::test]
async fn grok_pins_models_and_initialize_to_version_winner() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (config, _asks) = setup(
        root,
        "grok",
        r#"#!/bin/sh
case "$1" in
  --version) echo 1.2.3 ;;
  models) echo 'You are logged in.'; echo '  * grok-winner (default)' ;;
  agent) read -r request; echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}' ;;
esac
"#,
    );
    let factory = AcpEngineFactory::new(Arc::new(Grok::default()));
    let probe = grok::check_grok_provider_status(&factory, &config).await;
    assert_eq!(
        probe.binary_path.as_deref(),
        root.join("good/grok").to_str()
    );
    assert_eq!(probe.status, ServerProviderState::Ready);
    assert!(probe.models.iter().any(|m| m.slug == "grok-winner"));
    assert_eq!(marker(root), "broken\n");
}

#[tokio::test]
async fn agy_probe_selects_from_instance_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (config, _asks) = setup(
        root,
        "agy",
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 1.5.20\n",
    );
    let factory = AcpEngineFactory::new(Arc::new(Antigravity::default())).with_probe_config(config);
    let probe = probe_provider(&factory).await;
    assert_eq!(probe.binary_path.as_deref(), root.join("good/agy").to_str());
    assert!(!marker(root).contains("asked"));
}

#[tokio::test]
async fn omp_probe_keeps_preset_arguments_and_reports_handshake_winner() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut config, _asks) = setup(
        root,
        "omp",
        r#"#!/bin/sh
[ "$1" = acp ] && [ "$2" = --approval-mode ] && [ "$3" = always-ask ] || exit 2
while IFS= read -r request; do
    id=$(printf '%s' "$request" | /usr/bin/sed -n 's/.*"id":\([^,}]*\).*/\1/p')
    case "$request" in
        *initialize*) result='{"protocolVersion":1,"agentCapabilities":{},"authMethods":[{"id":"oauth","name":"Sign in","type":"terminal","args":["login"]}]}' ;;
        *session/new*)
            if [ "$ASK_LOGIN" = yes ]; then
                printf '{"jsonrpc":"2.0","id":%s,"error":{"code":-32000,"message":"Authentication required"}}\n' "$id"
                continue
            fi
            result='{"sessionId":"working","modes":{"currentModeId":"ask","availableModes":[{"id":"ask","name":"Ask"}]}}'
            ;;
        *) result='{}' ;;
    esac
    printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$result"
done
"#,
    );
    config.registry = Some(
        crate::registry::local_presets::LocalPreset::find("omp")
            .unwrap()
            .settings(),
    );
    let factory = AcpEngineFactory::new(Arc::new(RegistryAgentFlavor::new(
        "omp",
        local_preset("omp").unwrap(),
        true,
    )))
    .with_advertisement_graces(Duration::ZERO, Duration::ZERO);
    let probe = registry::check_registry_provider_status(&factory, &config, None)
        .await
        .provider;
    assert_eq!(probe.binary_path.as_deref(), root.join("good/omp").to_str());
    assert_eq!(probe.status, ServerProviderState::Ready);
    let launch = config.launch.as_mut().unwrap();
    launch.env.insert("ASK_LOGIN".into(), "yes".into());
    let denied = registry::check_registry_provider_status(&factory, &config, None).await;
    assert_eq!(
        denied.provider.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    assert_eq!(denied.provider.binary_path, probe.binary_path);
    assert!(
        denied.error.unwrap().auth_methods[0]
            .command
            .as_ref()
            .unwrap()
            .contains("good/omp")
    );
    assert!(!marker(root).contains("asked"));

    config.launch.as_mut().unwrap().binary = Some(root.join("broken/omp"));
    let broken = registry::check_registry_provider_status(&factory, &config, None).await;
    assert_eq!(
        broken.provider.message.as_deref(),
        Some("Error: Cannot find module")
    );
}

#[tokio::test]
async fn direct_agy_usage_checks_the_winner_before_sending_usage() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (config, _asks) = setup(
        root,
        "agy",
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo 1.5.19; exit 0; fi
echo unexpected >> "$MARKER"
"#,
    );
    let env = config.launch.unwrap().env;
    let run =
        crate::usage_antigravity::run_usage(Path::new("agy"), &env, None, Duration::from_secs(30))
            .await;
    assert_eq!(
        run,
        crate::usage_antigravity::UsageRun::UnsupportedVersion(Some((1, 5, 19)))
    );
    assert_eq!(marker(root), "broken\n");
}

#[tokio::test]
async fn version_auth_denial_stops_search_and_empty_path_never_uses_cwd() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut config, _asks) = setup(
        root,
        "fx",
        "#!/bin/sh\necho unexpected >> \"$MARKER\"\nexit 0\n",
    );
    write_script(
        &root.join("broken/fx"),
        "#!/bin/sh\necho 'Authentication required' >&2\nexit 1\n",
    );
    let factory = AcpEngineFactory::new(Arc::new(Fx::default()));
    let probe = fx::check_fx_provider_status(&factory, &config).await;
    assert_eq!(probe.status, ServerProviderState::Error);
    assert!(!root.join("marker").exists());
    config
        .launch
        .as_mut()
        .unwrap()
        .env
        .insert("PATH".into(), ".:".into());
    let probe = fx::check_fx_provider_status(&factory, &config).await;
    assert!(!probe.installed);
    assert!(probe.binary_path.is_none());
}

#[tokio::test]
async fn agy_found_outside_path_stays_available() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let bin = root.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_script(&bin.join("agy"), "#!/bin/sh\nexit 1\n");
    let factory =
        AcpEngineFactory::new(Arc::new(Antigravity::default())).with_probe_config(ProbeConfig {
            launch: Some(LaunchSpec {
                env: BTreeMap::from([
                    ("HOME".into(), root.display().to_string()),
                    ("PATH".into(), root.display().to_string()),
                ]),
                ..Default::default()
            }),
            ..Default::default()
        });
    let probe = probe_provider(&factory).await;
    assert_eq!(probe.binary_path.as_deref(), bin.join("agy").to_str());
}
