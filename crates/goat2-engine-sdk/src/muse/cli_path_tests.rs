use super::*;
use crate::process::cli_path_fixture::*;
use goat2_engine_api::macos_asks::test_support::ask_about;

const WORKING: &str = r#"#!/bin/sh
if [ "$1" = --version ]; then echo 'muse 1.2.3'; exit 0; fi
while IFS= read -r line; do
    case "$line" in
        *initialized*) ;;
        *initialize*) echo init >> "$MARKER"
            echo '{"jsonrpc":"2.0","id":"g1","result":{"schema":{"version":1,"fingerprint":"test"}}}' ;;
        *model/list*) echo catalog >> "$MARKER"
            echo '{"jsonrpc":"2.0","id":"g2","result":{"providerId":"meta","models":[{"providerId":"meta","modelId":"model"}]}}' ;;
    esac
done
"#;

fn launch(path: &CliPath) -> MuseLaunch {
    MuseLaunch {
        env: path.env(),
        ..Default::default()
    }
}

#[tokio::test]
async fn muse_probe_pins_the_version_and_catalog_to_one_cli() {
    let path = CliPath::new(
        "muse",
        &[BROKEN, BAD_VERSION, UNREACHABLE, BAD_RPC, WORKING],
    );
    let _asks = ask_about(&path.programs[2]);
    let result = probe(&launch(&path)).await;
    assert_eq!(result.status, ServerProviderState::Ready);
    assert_eq!(result.version.as_deref(), Some("1.2.3"));
    assert_eq!(result.binary_path.as_deref(), path.programs[4].to_str());
    assert_eq!(path.marker(), "bad-version\nbad-rpc\ninit\ncatalog\n");
}

#[tokio::test]
async fn muse_session_can_recover_before_initialize() {
    // A person asks for a session, so macOS may ask about its program.
    let path = CliPath::new("muse", &[BROKEN, UNREACHABLE, BAD_RPC, WORKING]);
    let _asks = ask_about(&path.programs[1]);
    let host = spawn_and_initialize(
        &launch(&path),
        ServeMode::Session { full_access: true },
        MemoryLimit::default(),
        Duration::from_secs(20),
    )
    .await
    .unwrap();
    host.close().await;
    assert_eq!(path.marker(), "unexpected\nbad-rpc\ninit\n");
}

#[tokio::test]
async fn muse_pin_auth_protocol_and_post_init_failures_are_terminal() {
    for response in [
        r#"{"jsonrpc":"2.0","id":"g1","error":{"code":401,"message":"login","data":{"kind":"authRequired"}}}"#,
        "malformed",
        r#"{"jsonrpc":"2.0","id":"g1","result":{"schema":{"version":1,"fingerprint":"test"}}}"#,
    ] {
        // The third answer can be read before the exit is noticed. Then the probe asks for the skills as well.
        let script = format!(
            r#"#!/bin/sh
case "$1" in --version) exit 0 ;; skills) exit 1 ;; esac
read -r line
echo response >> "$MARKER"
echo '{response}'
exit 1
"#
        );
        let path = CliPath::new("muse", &[&script, BAD_VERSION, UNREACHABLE]);
        let mut pinned = launch(&path);
        pinned.binary = Some(path.programs[1].clone());
        assert_eq!(probe(&pinned).await.status, ServerProviderState::Error);
        assert_eq!(
            probe(&launch(&path)).await.status,
            ServerProviderState::Error
        );
        assert_eq!(path.marker(), "bad-version\nresponse\n");
    }
}

#[tokio::test]
async fn muse_reports_only_a_fixed_startup_cause() {
    let path = CliPath::new(
        "muse",
        &[r#"#!/bin/sh
if [ "$1" = --version ]; then echo 1.2.3; exit 0; fi
echo "Error: Cannot find module 'fixture-private'" >&2
exit 1
"#],
    );
    let result = probe(&launch(&path)).await;
    let message = result.message.unwrap();
    assert!(message.contains("Cannot find module"));
    assert!(!message.contains("fixture-private"));
}

#[tokio::test]
async fn muse_auth_diagnostic_before_initialize_is_terminal() {
    let path = CliPath::new("muse", &[LOGIN_REQUIRED, UNREACHABLE]);
    let result = spawn_and_initialize(
        &launch(&path),
        ServeMode::Session { full_access: true },
        MemoryLimit::default(),
        Duration::from_secs(20),
    )
    .await;
    assert!(matches!(result, Err(error) if error.looks_like_auth()));
    assert_eq!(path.marker(), "login\n");
}
