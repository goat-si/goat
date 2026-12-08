//! Probe against the fake CLI's `--version` and `auth status`.

use std::path::PathBuf;

use goat2_contracts::{ServerProviderAuthStatus, ServerProviderCli, ServerProviderState};
use goat2_engine_api::{EngineFactory, ProviderTarget};
use goat2_engine_claude::{ClaudeEngineFactory, ClaudeEngineOptions};

fn factory(logged_in: bool) -> ClaudeEngineFactory {
    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-fake-claude"));
    if logged_in {
        options.launch.env = vec![("GOAT2_FAKE_CLAUDE_LOGGED_IN".into(), "1".into())];
    }
    ClaudeEngineFactory::new(options)
}

#[tokio::test]
async fn signed_in_cli_is_ready_with_models() {
    let probe = factory(true).probe().await.unwrap();
    assert!(probe.installed);
    assert_eq!(probe.version.as_deref(), Some("2.1.332"));
    assert_eq!(probe.cli, Some(ServerProviderCli::Present));
    assert_eq!(probe.status, ServerProviderState::Ready);
    assert_eq!(probe.auth.status, ServerProviderAuthStatus::Authenticated);
    let default: Vec<&str> = probe
        .models
        .iter()
        .filter(|m| m.is_default == Some(true))
        .map(|m| m.slug.as_str())
        .collect();
    assert_eq!(default, vec!["claude-opus-5-5"]);
    let opus = probe
        .models
        .iter()
        .find(|m| m.slug == "claude-opus-5-5")
        .unwrap();
    assert_eq!(opus.name, "Claude Opus 5.5");
    assert!(
        opus.capabilities.is_some(),
        "profile capabilities come along"
    );
}

#[tokio::test]
async fn signed_out_cli_is_an_error_that_points_at_goats_sign_in() {
    let probe = factory(false).probe().await.unwrap();
    assert_eq!(probe.auth.status, ServerProviderAuthStatus::Unauthenticated);
    assert_eq!(probe.status, ServerProviderState::Error);
    assert_eq!(
        probe.message.as_deref(),
        Some("Claude Code is not signed in for GOAT. Sign in from Settings > Providers > Claude.")
    );
}

/// GOAT's own Claude home (`CLAUDE_CONFIG_DIR`) is named, so nobody signs in to their own
/// `~/.claude` from a terminal and wonders why GOAT still reads signed out.
#[tokio::test]
async fn signed_out_message_names_goats_claude_home() {
    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-fake-claude"));
    let home = std::env::temp_dir().join(format!("goat2-claude-probe-home-{}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    options.launch.env = vec![("CLAUDE_CONFIG_DIR".into(), home.display().to_string())];
    let probe = ClaudeEngineFactory::new(options).probe().await.unwrap();
    let message = probe.message.unwrap();
    assert!(
        message.starts_with(
            "Claude Code is not signed in for GOAT. Sign in from Settings > Providers > Claude."
        ),
        "{message}"
    );
    assert!(
        message
            .contains("GOAT keeps this sign-in in this instance's Claude home (CLAUDE_CONFIG_DIR)"),
        "{message}"
    );
    assert!(
        !message.contains(&home.display().to_string()),
        "no path in a relayed probe: {message}"
    );
    assert!(!message.contains("claude auth login"), "{message}");
    let _ = std::fs::remove_dir_all(home);
}

#[tokio::test]
async fn missing_cli_is_not_installed() {
    let mut options = ClaudeEngineOptions::default();
    options.launch.binary = PathBuf::from("/nonexistent/claude");
    let probe = ClaudeEngineFactory::new(options).probe().await.unwrap();
    assert!(!probe.installed);
    assert_eq!(probe.cli, Some(ServerProviderCli::Missing));
    assert!(probe.models.is_empty());
}

#[test]
fn models_follow_the_cli_version() {
    let old = goat2_engine_claude::probe::manifest_models(Some("2.1.200"));
    assert!(
        !old.iter().any(|m| m.slug == "claude-opus-5-5"),
        "needs 2.1.280"
    );
    assert!(
        old.iter().any(|m| m.slug == "claude-opus-4-6"),
        "no minimum"
    );
}

fn target(home: Option<PathBuf>, shared_home: Option<PathBuf>) -> ProviderTarget {
    ProviderTarget {
        instance_id: "claudeAgent-work".into(),
        launch: None,
        home,
        shared_home,
        server_url: None,
        server_password: None,
    }
}

/// Each instance's sign-in is read from its own Claude home (CLAUDE_CONFIG_DIR): the shared home
/// a person set wins over the host's private folder, as v1 homePath does.
#[tokio::test]
async fn probe_instance_reads_the_instance_home() {
    let dir = std::env::temp_dir().join(format!("goat2-claude-probe-{}", std::process::id()));
    let signed_in = dir.join("signed-in");
    let signed_out = dir.join("signed-out");
    std::fs::create_dir_all(&signed_in).unwrap();
    std::fs::create_dir_all(&signed_out).unwrap();
    std::fs::write(signed_in.join("goat2-fake-signed-in"), "").unwrap();
    let factory = factory(false);
    let status = |probe: goat2_contracts::ProviderProbeResult| probe.auth.status;
    assert_eq!(
        status(
            factory
                .probe_instance(&target(Some(signed_in.clone()), None))
                .await
                .unwrap()
        ),
        ServerProviderAuthStatus::Authenticated
    );
    assert_eq!(
        status(
            factory
                .probe_instance(&target(Some(signed_out.clone()), None))
                .await
                .unwrap()
        ),
        ServerProviderAuthStatus::Unauthenticated
    );
    assert_eq!(
        status(
            factory
                .probe_instance(&target(Some(signed_out.clone()), Some(signed_in.clone())))
                .await
                .unwrap()
        ),
        ServerProviderAuthStatus::Authenticated,
        "shared_home wins"
    );
    let probe = factory
        .probe_instance(&target(Some(signed_out.clone()), None))
        .await
        .unwrap();
    let printed = format!("{probe:?}");
    assert!(
        !printed.contains("signed-out"),
        "home path leaked: {printed}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn probe_reads_version_from_stderr_and_omits_blank_version() {
    let mut stderr_opts = ClaudeEngineOptions::default();
    stderr_opts.launch.binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-fake-claude"));
    stderr_opts.launch.env = vec![
        ("GOAT2_FAKE_CLAUDE_LOGGED_IN".into(), "1".into()),
        ("GOAT2_FAKE_CLAUDE_VERSION_STDERR".into(), "2.1.332".into()),
    ];
    let stderr_probe = ClaudeEngineFactory::new(stderr_opts).probe().await.unwrap();
    assert!(stderr_probe.installed);
    assert_eq!(stderr_probe.version.as_deref(), Some("2.1.332"));

    // Timestamped stderr warnings must not be misparsed as the CLI version.
    let mut timestamp_opts = ClaudeEngineOptions::default();
    timestamp_opts.launch.binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-fake-claude"));
    timestamp_opts.launch.env = vec![
        ("GOAT2_FAKE_CLAUDE_LOGGED_IN".into(), "1".into()),
        (
            "GOAT2_FAKE_CLAUDE_VERSION_STDERR".into(),
            "2026-12-04T12:00:00Z WARN starting\n2.1.332".into(),
        ),
    ];
    let timestamp_probe = ClaudeEngineFactory::new(timestamp_opts)
        .probe()
        .await
        .unwrap();
    assert_eq!(timestamp_probe.version.as_deref(), Some("2.1.332"));

    let mut warning_only_opts = ClaudeEngineOptions::default();
    warning_only_opts.launch.binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-fake-claude"));
    warning_only_opts.launch.env = vec![
        ("GOAT2_FAKE_CLAUDE_LOGGED_IN".into(), "1".into()),
        (
            "GOAT2_FAKE_CLAUDE_VERSION_STDERR".into(),
            "2026-12-04T12:00:00Z WARN no version here".into(),
        ),
    ];
    let warning_only_probe = ClaudeEngineFactory::new(warning_only_opts)
        .probe()
        .await
        .unwrap();
    assert_eq!(warning_only_probe.version, None);

    let mut empty_opts = ClaudeEngineOptions::default();
    empty_opts.launch.binary = PathBuf::from(env!("CARGO_BIN_EXE_goat2-fake-claude"));
    empty_opts.launch.env = vec![
        ("GOAT2_FAKE_CLAUDE_LOGGED_IN".into(), "1".into()),
        ("GOAT2_FAKE_CLAUDE_VERSION_EMPTY".into(), "1".into()),
    ];
    let empty_probe = ClaudeEngineFactory::new(empty_opts).probe().await.unwrap();
    assert!(empty_probe.installed);
    assert_eq!(empty_probe.version, None);
}

#[test]
fn parse_auth_status_drops_blank_optional_strings() {
    let parsed = goat2_engine_claude::probe::parse_auth_status(
        r#"{"loggedIn":true,"authMethod":"  ","email":"   ","subscriptionType":" ","orgName":"  Acme  "}"#,
    );
    assert_eq!(parsed.status, ServerProviderAuthStatus::Authenticated);
    assert_eq!(parsed.auth_type, None);
    assert_eq!(parsed.email, None);
    assert_eq!(parsed.label.as_deref(), Some("Acme"));

    let blank_label = goat2_engine_claude::probe::parse_auth_status(
        r#"{"loggedIn":true,"authMethod":"claude.ai","email":"","subscriptionType":"   ","orgName":""}"#,
    );
    assert_eq!(blank_label.auth_type.as_deref(), Some("claude.ai"));
    assert_eq!(blank_label.email, None);
    assert_eq!(blank_label.label, None);
}

#[test]
fn parse_auth_status_reads_the_organization_as_the_workspace() {
    let parsed = goat2_engine_claude::probe::parse_auth_status(
        r#"{"loggedIn":true,"authMethod":"claude.ai","email":"dev@example.com","orgId":" 6b1f-org ","orgName":"Acme"}"#,
    );
    assert_eq!(parsed.workspace_id.as_deref(), Some("6b1f-org"));
    let without = goat2_engine_claude::probe::parse_auth_status(
        r#"{"loggedIn":true,"authMethod":"claude.ai","email":"dev@example.com","orgId":"  "}"#,
    );
    assert_eq!(without.workspace_id, None);
}
