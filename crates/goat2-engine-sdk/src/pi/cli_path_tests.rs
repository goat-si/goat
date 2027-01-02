use super::*;
use crate::pi::PiFactory;
use crate::process::cli_path_fixture::*;
use goat2_contracts::{EngineConfig, ModelSelection, RuntimeMode};
use goat2_engine_api::macos_asks::test_support::ask_about;
use goat2_engine_api::{
    EngineFactory, Instructions, LaunchSpec, McpEndpoint, ProviderTarget, SessionSpec,
    TextGenerationRequest,
};

const WORKING: &str = r#"#!/bin/sh
if [ "$1" = --version ]; then echo 1.2.3; exit 0; fi
while IFS= read -r line; do
    case "$line" in
        *get_state*) echo '{"type":"response","id":"goat-1","success":true,"data":{"sessionFile":"ok"}}' ;;
        *get_available_models*) echo '{"type":"response","id":"goat-2","success":true,"data":{"models":[{"provider":"p","id":"m"}]}}' ;;
        *get_commands*) echo commands >> "$MARKER"
            case "$line" in *goat-3*) id=goat-3 ;; *) id=goat-1 ;; esac
            echo '{"type":"response","id":"'"$id"'","success":true,"data":{"commands":[]}}' ;;
        *prompt*) echo consumed >> "$MARKER"; echo "$line" >&2; exit 1 ;;
    esac
done
"#;

fn target(path: &CliPath) -> ProviderTarget {
    ProviderTarget {
        instance_id: "pi".into(),
        launch: Some(LaunchSpec {
            binary: None,
            args: vec![],
            env: path.env().into_iter().collect(),
        }),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

#[tokio::test]
async fn pins_machine_and_folder_catalog_to_first_working_pi() {
    let path = CliPath::new("pi", &[BROKEN, BAD_VERSION, UNREACHABLE, BAD_RPC, WORKING]);
    let _asks = ask_about(&path.programs[2]);
    let (probe, catalog) = PiFactory::new(PiProfile::Pi)
        .probe_instance_with_catalog(&target(&path), Some(&path.root))
        .await
        .unwrap();
    assert_eq!(probe.status, ServerProviderState::Ready);
    assert_eq!(probe.version.as_deref(), Some("1.2.3"));
    assert_eq!(probe.binary_path.as_deref(), path.programs[4].to_str());
    assert!(matches!(catalog, ProbeCatalogUpdate::Listed(_)));
    assert_eq!(path.marker(), "bad-version\nbad-rpc\ncommands\ncommands\n");
}

fn session_spec(path: &CliPath) -> SessionSpec {
    let mut spec = SessionSpec::new(
        "test".into(),
        EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "pi".into(),
            model_selection: ModelSelection {
                instance_id: "pi".into(),
                model: "default".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: path.root.to_string_lossy().into_owned(),
        },
        McpEndpoint {
            url: "http://127.0.0.1:9/mcp".into(),
            bearer_token: "fixture".into(),
        },
    );
    spec.instance = Some(target(path));
    spec.instructions = Some(Instructions {
        append_system_prompt: Some("fixture-instructions".into()),
        first_message_preamble: None,
    });
    spec
}

#[tokio::test]
async fn preflights_before_sending_session_instructions() {
    // A person asks for a session, so macOS may ask about its program.
    let path = CliPath::new("pi", &[BROKEN, BAD_VERSION, UNREACHABLE, BAD_RPC, WORKING]);
    let _asks = ask_about(&path.programs[2]);
    let spec = session_spec(&path);
    let handle = PiFactory::new(PiProfile::Pi)
        .with_cache_dir(path.root.join("cache"))
        .start(spec)
        .await
        .unwrap();
    assert_eq!(handle.engine_ref.id, "ok");
    handle.session.shutdown().await;
    assert_eq!(path.marker(), "bad-version\nunexpected\nbad-rpc\n");
}

#[tokio::test]
async fn text_generation_never_replays_a_consumed_prompt() {
    let path = CliPath::new("pi", &[BAD_RPC, WORKING, UNREACHABLE]);
    let error = PiFactory::new(PiProfile::Pi)
        .generate_text(
            &target(&path),
            TextGenerationRequest {
                thread_id: None,
                model: "default".into(),
                reasoning_effort: None,
                prompt: "fixture-private".into(),
                output_schema: json!({}),
                cwd: path.root.clone(),
                timeout: Duration::from_secs(30),
            },
        )
        .await
        .unwrap_err();
    assert!(!error.to_string().contains("fixture-private"));
    assert_eq!(path.marker(), "bad-rpc\nconsumed\n");
}

#[tokio::test]
async fn explicit_pin_and_failed_state_reply_are_terminal() {
    let rejected = r#"#!/bin/sh
if [ "$1" = --version ]; then exit 0; fi
read -r line
echo rejected >> "$MARKER"
echo '{"type":"response","id":"goat-1","success":false,"error":"auth required"}'
exit 1
"#;
    let path = CliPath::new("pi", &[rejected, BAD_VERSION, UNREACHABLE]);
    let env = path.env().into_iter().collect();
    assert!(probe(&path.programs[1], PiProfile::Pi, &env).await.is_err());
    assert!(probe(Path::new("pi"), PiProfile::Pi, &env).await.is_err());
    assert_eq!(path.marker(), "bad-version\nrejected\n");
}

#[tokio::test]
async fn pi_reports_only_a_fixed_startup_cause() {
    let path = CliPath::new(
        "pi",
        &[r#"#!/bin/sh
echo "Error: Cannot find module 'fixture-private'" >&2
exit 1
"#],
    );
    let error = probe(
        Path::new("pi"),
        PiProfile::Pi,
        &path.env().into_iter().collect(),
    )
    .await
    .err()
    .unwrap()
    .to_string();
    assert!(error.contains("Cannot find module"));
    assert!(!error.contains("fixture-private"));
}

#[tokio::test]
async fn pi_auth_diagnostic_before_state_is_terminal() {
    let path = CliPath::new("pi", &[LOGIN_REQUIRED, UNREACHABLE]);
    let result = probe(
        Path::new("pi"),
        PiProfile::Pi,
        &path.env().into_iter().collect(),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(path.marker(), "login\n");
}

#[tokio::test]
async fn omo_starts_without_sending_a_prompt() {
    let path = CliPath::new("omo", &[BAD_RPC, WORKING, UNREACHABLE]);
    let result = PiFactory::new(PiProfile::Omo)
        .with_cache_dir(path.root.join("cache"))
        .start(session_spec(&path))
        .await;
    // The host answers no protocol command and leaves on a prompt: nothing was consumed.
    assert!(matches!(result, Err(EngineError::StartFailed(_))));
    assert_eq!(path.marker(), "bad-rpc\n");
}

#[tokio::test]
async fn a_refused_gate_prevents_even_the_disposable_probe() {
    struct Refuse;
    #[async_trait::async_trait]
    impl goat2_engine_api::SendGate for Refuse {
        async fn acquire(
            &self,
        ) -> Result<goat2_engine_api::SendPermit, goat2_engine_api::SendRefused> {
            Err(goat2_engine_api::SendRefused)
        }
    }
    let path = CliPath::new("pi", &[BAD_VERSION, UNREACHABLE]);
    let result = PiFactory::new(PiProfile::Pi)
        .with_cache_dir(path.root.join("cache"))
        .start_gated(session_spec(&path), Some(std::sync::Arc::new(Refuse)))
        .await;
    assert!(matches!(result, Err(EngineError::NotAllowed(_))));
    assert!(!path.root.join("marker").exists());
}
