//! The host's UI bearer token (`GOAT2_HOST_TOKEN`) and GOAT's own identity never reach the Claude
//! CLI, from a session or a probe. Its own test binary: it sets the variables in this process's
//! environment, which the CLI would otherwise inherit.

mod support;

use std::path::PathBuf;

use goat2_contracts::{RuntimeMode, ServerProviderAuthStatus};
use goat2_engine_api::EngineFactory;
use goat2_engine_claude::{ClaudeEngineFactory, ClaudeEngineOptions};
use support::*;

#[tokio::test]
async fn the_host_token_never_reaches_claude() {
    // SAFETY: the only test in this binary, before any thread reads the environment.
    unsafe {
        std::env::set_var("GOAT2_HOST_TOKEN", "ui-secret");
        std::env::set_var("GOAT2_PASSKEY_BRIDGE_TOKEN", "passkey-secret");
        std::env::set_var("GOAT2_PASSKEY_BRIDGE_SOCKET", "/tmp/passkey.sock");
        std::env::set_var("GOAT2_PASSKEY_HELPER", "/tmp/passkey-helper");
        std::env::set_var("GOAT2_DATA_DIR", "/tmp/live-goat2-data");
        std::env::set_var("GOAT2_APP_OWNER_ID", "live-owner-id");
        std::env::set_var("GOAT2_FORGE_HELPER_ENTRY", "/app/forge-helper.js");
        std::env::set_var("ELECTRON_RUN_AS_NODE", "1");
        std::env::set_var("GOAT_THREAD_ID", "t1");
        std::env::set_var("OTEL_EXPORTER_OTLP_HEADERS", "Authorization=Bearer secret");
        std::env::set_var("AGY_LLM_GATEWAY_API_KEY_HELPER", "/usr/bin/helper");
        std::env::set_var("AGY_ADC_AUTH", "1");
    }

    // A session: the fake logs the variables it was started with.
    let run = Run::new("wire/ask_user_question.ndjson");
    let handle = run
        .start("claude-sonnet-5-5", RuntimeMode::ApprovalRequired, None)
        .await;
    handle.session.shutdown().await;
    let start = &run.starts()[0];
    assert!(start["env"]["GOAT2_HOST_TOKEN"].is_null(), "{start}");
    assert!(start["env"]["GOAT2_DATA_DIR"].is_null(), "{start}");
    assert!(start["env"]["GOAT2_APP_OWNER_ID"].is_null(), "{start}");
    assert!(
        start["env"]["GOAT2_FORGE_HELPER_ENTRY"].is_null(),
        "{start}"
    );
    assert!(start["env"]["ELECTRON_RUN_AS_NODE"].is_null(), "{start}");
    assert!(start["env"]["GOAT_THREAD_ID"].is_null(), "{start}");
    assert!(
        start["env"]["OTEL_EXPORTER_OTLP_HEADERS"].is_null(),
        "{start}"
    );
    assert!(
        start["env"]["AGY_LLM_GATEWAY_API_KEY_HELPER"].is_null(),
        "{start}"
    );
    assert!(start["env"]["AGY_ADC_AUTH"].is_null(), "{start}");

    // A probe: a stand-in CLI reports signed in only when none of the host/passkey/runtime variables reached it.
    #[cfg(unix)]
    let dir = run.dir.join("probe-bin");
    #[cfg(unix)]
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    let cli = dir.join("claude");
    #[cfg(unix)]
    std::fs::write(
        &cli,
        "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.332 (Claude Code)'; exit 0; fi\n\
         if [ -z \"$GOAT2_HOST_TOKEN$GOAT2_PASSKEY_BRIDGE_TOKEN$GOAT2_PASSKEY_BRIDGE_SOCKET$GOAT2_PASSKEY_HELPER$GOAT2_DATA_DIR$GOAT2_APP_OWNER_ID$GOAT2_FORGE_HELPER_ENTRY$ELECTRON_RUN_AS_NODE$GOAT_THREAD_ID$OTEL_EXPORTER_OTLP_HEADERS$AGY_LLM_GATEWAY_API_KEY_HELPER$AGY_ADC_AUTH\" ]; then echo '{\"loggedIn\": true}'; \
         else echo '{\"loggedIn\": false}'; fi\n",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut options = ClaudeEngineOptions::default();
    #[cfg(unix)]
    {
        options.launch.binary = PathBuf::from(&cli);
    }
    #[cfg(windows)]
    {
        options.launch.binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-fake-claude"));
        options
            .launch
            .env
            .push(("FAKE_CLAUDE_CHECK_HOST_ENV".into(), "1".into()));
        options.launch.env.push((
            "CLAUDE_CONFIG_DIR".into(),
            run.dir.join("probe-home").display().to_string(),
        ));
    }
    let probe = ClaudeEngineFactory::new(options).probe().await.unwrap();
    assert_eq!(probe.auth.status, ServerProviderAuthStatus::Authenticated);
}
