//! Real SDK launches and ACP sessions against only the instance's scratch PATH.
use super::*;
use goat2_contracts::{ProviderAuthPhase, ServerProviderState};
use std::os::unix::fs::{PermissionsExt, symlink};
use tokio::sync::mpsc;

const FAKE: &str = env!("CARGO_BIN_EXE_goat2-fake-cursor-acp");

fn machine(name: &str) -> (tempfile::TempDir, SessionSpec) {
    let dir = tempfile::tempdir().unwrap();
    let mut spec = spec(
        &dir,
        &dir.path().join("log"),
        "",
        RuntimeMode::FullAccess,
        &[],
        None,
    );
    let launch = spec.instance.as_mut().unwrap().launch.as_mut().unwrap();
    launch.binary = Some(name.into());
    let path = ["first", "second", "last"].map(|part| {
        let bin = dir.path().join(part);
        std::fs::create_dir(&bin).unwrap();
        bin
    });
    launch.env.insert(
        "PATH".into(),
        std::env::join_paths(path).unwrap().into_string().unwrap(),
    );
    launch
        .env
        .insert("HOME".into(), dir.path().to_string_lossy().into_owned());
    launch
        .env
        .insert("CURSOR_AUTH_TOKEN".into(), "fixture".into());
    launch
        .env
        .insert("CUSTOM_INSTANCE_SECRET".into(), "fixture".into());
    symlink(FAKE, dir.path().join("last").join(name)).unwrap();
    (dir, spec)
}

fn shim(dir: &tempfile::TempDir, name: &str, script: &str) -> PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

const FOREIGN: &str = r#"#!/bin/sh
if [ "$#" != 1 ] || [ "$1" != --version ] || [ -n "$CURSOR_AUTH_TOKEN$CURSOR_API_KEY$CUSTOM_INSTANCE_SECRET" ]; then
    echo unsafe > "$0.unsafe"
    exit 9
fi
echo checked >> "$0.checked"
echo "unrelated 4.0.0"
"#;

#[tokio::test]
async fn probe_skips_bad_interpreter_and_nonzero_even_with_a_cursor_banner() {
    let (dir, spec) = machine("cursor-agent");
    shim(
        &dir,
        "first/cursor-agent",
        "#!/nonexistent/goat-cursor-interpreter\n",
    );
    shim(
        &dir,
        "second/cursor-agent",
        "#!/bin/sh\necho 'cursor-agent 1.2.3'\nexit 1\n",
    );
    let probe = factory()
        .probe_instance(spec.instance.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(probe.status, ServerProviderState::Ready);
    assert_eq!(probe.version.as_deref(), Some("2026.12.01"));
    assert_eq!(
        probe.binary_path.as_deref(),
        dir.path().join("last/cursor-agent").to_str()
    );
    assert_eq!(probe.models.len(), 2);
}

#[tokio::test]
async fn ambiguous_agent_only_gets_an_isolated_version_check() {
    let (dir, spec) = machine("agent");
    let mut target = spec.instance.unwrap();
    let launch = target.launch.as_mut().unwrap();
    launch.args.push("--instance-only".into());
    launch.env.insert("CURSOR_API_KEY".into(), "fixture".into());
    shim(&dir, "first/agent", FOREIGN);
    shim(&dir, "second/agent", "#!/bin/sh\necho 'Grok Build 2.0.0'\n");
    let probe = factory().probe_instance(&target).await.unwrap();
    assert!(!dir.path().join("first/agent.unsafe").exists());
    assert!(dir.path().join("first/agent.checked").exists());
    assert_eq!(probe.status, ServerProviderState::Ready);
    assert_eq!(probe.models.len(), 2);
}

#[tokio::test]
async fn explicit_foreign_agent_cannot_fall_through_or_receive_auth() {
    let (dir, spec) = machine("agent");
    let mut target = spec.instance.unwrap();
    target.launch.as_mut().unwrap().binary = Some(shim(&dir, "first/agent", FOREIGN));
    let probe = factory().probe_instance(&target).await.unwrap();
    assert_eq!(probe.status, ServerProviderState::Error);
    assert!(factory().auth_logout(&target).await.is_err());
    assert!(!dir.path().join("first/agent.unsafe").exists());
    assert!(!dir.path().join("log").exists());
}

#[tokio::test]
async fn browser_login_verification_and_logout_use_cursor() {
    let (dir, spec) = machine("agent");
    let target = spec.instance.unwrap();
    shim(&dir, "first/agent", FOREIGN);
    let factory = factory();
    let (tx, mut rx) = mpsc::unbounded_channel();
    factory.auth_start(&target, None, tx).await.unwrap();
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Verifying);
    assert_eq!(rx.recv().await.unwrap().phase, ProviderAuthPhase::Succeeded);
    assert_eq!(
        factory.auth_logout(&target).await.unwrap().phase,
        ProviderAuthPhase::Idle
    );
    assert!(!dir.path().join("first/agent.unsafe").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("first/agent.checked")).unwrap(),
        "checked\nchecked\n"
    );
}

#[tokio::test]
async fn login_failure_is_never_replayed() {
    let (dir, spec) = machine("agent");
    let target = spec.instance.unwrap();
    shim(&dir, "first/agent", FOREIGN);
    shim(
        &dir,
        "second/agent",
        r#"#!/bin/sh
case "$1" in
    --version) echo '2026.11.11-b912975' ;;
    login) echo login >> "$0.calls"; exit 1 ;;
esac
"#,
    );
    let (tx, _rx) = mpsc::unbounded_channel();
    assert!(factory().auth_start(&target, None, tx).await.is_err());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("second/agent.calls")).unwrap(),
        "login\n"
    );
    assert!(!dir.path().join("log").exists());
}

#[tokio::test]
async fn acp_skips_foreign_and_failed_candidates_before_start() {
    let (dir, spec) = machine("agent");
    shim(&dir, "first/agent", FOREIGN);
    shim(
        &dir,
        "second/agent",
        "#!/bin/sh\necho 'cursor-agent 1.0'\nexit 2\n",
    );
    let handle = factory().start(spec).await.unwrap();
    handle.session.shutdown().await;
    assert!(!dir.path().join("first/agent.unsafe").exists());
    assert!(dir.path().join("first/agent.checked").exists());
}

#[tokio::test]
async fn explicit_broken_cursor_reports_only_the_known_startup_cause() {
    let (dir, spec) = machine("cursor-agent");
    let mut target = spec.instance.unwrap();
    target.launch.as_mut().unwrap().binary = Some(shim(
        &dir,
        "first/cursor-agent",
        r#"#!/bin/sh
echo "Error: Cannot find module '/private/fixture'" >&2
exit 1
"#,
    ));
    let probe = factory().probe_instance(&target).await.unwrap();
    assert_eq!(probe.status, ServerProviderState::Error);
    let message = probe.message.unwrap();
    assert!(message.contains("Cannot find module"));
    assert!(!message.contains("fixture"));
    assert!(!dir.path().join("log").exists());
}

#[tokio::test]
async fn acp_after_early_eof_still_checks_identity_before_the_next_spawn() {
    let (dir, spec) = machine("agent");
    shim(
        &dir,
        "first/agent",
        r#"#!/bin/sh
if [ "$1" = --version ]; then echo 'Cursor Agent 1.0'; exit 0; fi
IFS= read -r request
echo attempted > "$0.started"
exit 1
"#,
    );
    shim(&dir, "second/agent", FOREIGN);
    let handle = factory().start(spec).await.unwrap();
    handle.session.shutdown().await;
    assert!(dir.path().join("first/agent.started").exists());
    assert!(dir.path().join("second/agent.checked").exists());
    assert!(!dir.path().join("second/agent.unsafe").exists());
}

#[tokio::test]
async fn rejected_credentials_do_not_switch_binaries() {
    let (dir, spec) = machine("cursor-agent");
    shim(&dir, "first/cursor-agent", FOREIGN);
    shim(
        &dir,
        "second/cursor-agent",
        r#"#!/bin/sh
case "$1" in
    --version) echo 'Cursor Agent 2.0.0' ;;
    status) echo 'Not logged in'; exit 1 ;;
    *) echo unexpected > "$0.unexpected"; exit 1 ;;
esac
"#,
    );
    let probe = factory()
        .probe_instance(spec.instance.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(
        probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Unauthenticated
    );
    assert!(!dir.path().join("second/cursor-agent.unexpected").exists());
    assert!(!dir.path().join("log").exists());
}

#[test]
fn terminal_resume_pins_the_identified_agent_before_returning_credentials() {
    let (dir, spec) = machine("agent");
    shim(&dir, "first/agent", FOREIGN);
    let session = EngineRef {
        driver: EngineDriver::Cursor,
        id: "cursor-session".into(),
    };
    let launch = factory()
        .terminal_resume(spec.instance.as_ref().unwrap(), &session, &spec.engine)
        .map(|_| ());
    assert!(
        matches!(launch, Err(EngineError::Unsupported(_))),
        "{launch:?}"
    );
    assert!(!dir.path().join("first/agent.checked").exists());
    assert!(!dir.path().join("first/agent.unsafe").exists());
    assert!(!dir.path().join("log").exists());
}

#[tokio::test]
async fn version_metadata_does_not_echo_untrusted_suffixes() {
    let (dir, spec) = machine("agent");
    shim(
        &dir,
        "first/agent",
        "#!/bin/sh\necho 'Cursor Agent 1.2.3/private-echo'\n",
    );
    let probe = factory()
        .probe_instance(spec.instance.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(probe.version.as_deref(), Some("2026.12.01"));
    assert_eq!(probe.status, ServerProviderState::Ready);
}

#[tokio::test]
async fn version_auth_refusal_stops_probes_login_and_acp() {
    for message in ["Unauthorized", "Authentication required", "Invalid API key"] {
        let (dir, spec) = machine("agent");
        let stream = if message == "Unauthorized" { "" } else { ">&2" };
        shim(
            &dir,
            "first/agent",
            &format!("#!/bin/sh\necho '{message} private-detail' {stream}\nexit 1\n"),
        );
        let target = spec.instance.as_ref().unwrap();
        let factory = factory();
        let probe = factory.probe_instance(target).await.unwrap();
        assert_eq!(probe.status, ServerProviderState::Error);
        assert!(!probe.message.unwrap().contains("private-detail"));
        let (tx, _rx) = mpsc::unbounded_channel();
        assert!(factory.auth_start(target, None, tx).await.is_err());
        assert!(factory.start(spec).await.is_err());
        assert!(!dir.path().join("log").exists());
    }
}

#[tokio::test]
async fn split_unified_banner_is_rejected_but_a_numeric_build_hash_is_allowed() {
    let (dir, spec) = machine("agent");
    shim(
        &dir,
        "first/agent",
        "#!/bin/sh\necho 'Cursor Agent 1.0'\necho '[unified]' >&2\n",
    );
    shim(&dir, "second/agent", "#!/bin/sh\necho '2026.11.11-401'\n");
    let probe = factory()
        .probe_instance(spec.instance.as_ref().unwrap())
        .await
        .unwrap();
    assert_eq!(probe.version.as_deref(), Some("2026.11.11-401"));
}
