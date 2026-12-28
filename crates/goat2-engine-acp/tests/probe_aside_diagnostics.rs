//! The Aside status check: why the CLI gave no account, what the plan holds, and a slow bridge.
#![cfg(unix)]

use goat2_contracts::{ProviderProbeResult, ServerProviderAuthStatus, ServerProviderState};
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::aside::Aside;
use goat2_engine_acp::probe::{ProbeConfig, probe_provider};
use goat2_engine_api::LaunchSpec;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

fn script(path: &Path, body: &str) {
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A factory whose bridge answers `session/new` with `meta` on the model option, after `before` ran.
fn factory(dir: &Path, meta: &Value, before: &str) -> AcpEngineFactory {
    script(&dir.join("aside"), "exit 0");
    let session = json!({
        "sessionId": "acp_probe_1",
        "configOptions": [{"id": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": "aside/normal", "_meta": meta,
            "options": [{"value": "aside/normal", "name": "Normal"}]}]
    });
    std::fs::write(dir.join("session.json"), session.to_string()).unwrap();
    let bridge = dir.join("aside-acp");
    script(
        &bridge,
        &format!(
            r#"while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | awk -F'"id":' '{{split($2,a,/[,}}]/); print a[1]}}')
  [ -n "$id" ] || continue
  case "$line" in
    *'"initialize"'*) result='{{"protocolVersion":1,"agentCapabilities":{{}},"authMethods":[]}}' ;;
    *'"session/new"'*) {before}
      result=$(cat "{}") ;;
    *) result='{{}}' ;;
  esac
  printf '{{"jsonrpc":"2.0","id":%s,"result":%s}}\n' "$id" "$result"
done"#,
            dir.join("session.json").display()
        ),
    );
    AcpEngineFactory::new(Arc::new(Aside {
        binary_path: Some(bridge),
        ..Aside::default()
    }))
    .with_advertisement_graces(Duration::ZERO, Duration::ZERO)
    .with_probe_config(ProbeConfig {
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: BTreeMap::from([
                ("PATH".into(), format!("{}:/usr/bin:/bin", dir.display())),
                ("ASIDE_API_TOKEN".into(), String::new()),
            ]),
        }),
        ..ProbeConfig::default()
    })
}

fn meta(verified: bool, extra: Value) -> Value {
    let mut meta = json!({
        "providerSources": [{"id": "aside", "label": "Aside Pro Trial", "available": true}],
        "transport": "cli_fallback",
        "catalogVerified": verified
    });
    for (key, value) in extra.as_object().unwrap() {
        meta[key] = value.clone();
    }
    meta
}

async fn check(meta: &Value) -> ProviderProbeResult {
    let dir = tempfile::tempdir().unwrap();
    probe_provider(&factory(dir.path(), meta, "")).await
}

#[tokio::test]
async fn a_closed_browser_is_not_reported_as_a_sign_out() {
    let closed =
        json!({"diagnostic": {"kind": "browser_closed", "message": "Aside isn't running"}});
    let closed = check(&meta(false, closed)).await;
    assert_eq!(closed.status, ServerProviderState::Warning);
    assert_eq!(closed.auth.status, ServerProviderAuthStatus::Unknown);
    let message = closed.message.unwrap_or_default();
    assert!(message.contains("Open Aside"), "{message}");
    assert!(!message.contains("aside login"), "{message}");

    let signed_out = json!({"diagnostic": {"kind": "signed_out", "message": "Sign in first"}});
    let signed_out = check(&meta(false, signed_out)).await;
    assert_eq!(signed_out.status, ServerProviderState::Warning);
    assert_eq!(
        signed_out.auth.status,
        ServerProviderAuthStatus::Unauthenticated
    );
    let message = signed_out.message.unwrap_or_default();
    assert!(message.contains("signed out"), "{message}");
    assert!(message.contains("aside login"), "{message}");
}

#[tokio::test]
async fn the_account_label_names_the_trial_and_the_add_on_credits() {
    let usage = json!({"usage": {"planName": "Pro", "isTrial": true, "addOnCredits": 12.5}});
    let ready = check(&meta(true, usage)).await;
    assert_eq!(
        ready.status,
        ServerProviderState::Ready,
        "{:?}",
        ready.message
    );
    assert_eq!(
        ready.auth.label.as_deref(),
        Some("Aside Pro Trial · 12.5 add-on credits")
    );
}

/// The bridge can wait 17 s for Remote Control and then 19 s for the CLI. The clock is moved by hand once the bridge
/// holds the request, so no real time passes.
#[tokio::test]
async fn the_check_outlasts_the_bridges_wait_for_billing() {
    let dir = tempfile::tempdir().unwrap();
    let (held, release) = (dir.path().join("held"), dir.path().join("release"));
    let before = format!(
        r#": > "{}"; while [ ! -e "{}" ]; do sleep 0.02; done"#,
        held.display(),
        release.display()
    );
    let factory = factory(dir.path(), &meta(true, json!({})), &before);
    let checking = tokio::spawn(async move { probe_provider(&factory).await });
    wait_for_file(held).await;

    // A running blocking task keeps the paused clock from advancing by itself.
    let (hold, on_hold) = std::sync::mpsc::channel::<()>();
    let holder = tokio::task::spawn_blocking(move || {
        let _ = on_hold.recv();
    });
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(37)).await;
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    std::fs::write(&release, "").unwrap();
    tokio::time::resume();
    drop(hold);
    holder.await.unwrap();

    let result = checking.await.unwrap();
    assert_eq!(
        result.status,
        ServerProviderState::Ready,
        "{:?}",
        result.message
    );
}

/// Waits (bounded) until the fake bridge wrote `path`.
async fn wait_for_file(path: PathBuf) {
    let appeared = tokio::task::spawn_blocking(move || {
        (0..1000).any(|_| {
            if !path.exists() {
                // discipline-allow: test-fixed-sleep bounded readiness poll for the fake bridge's marker
                std::thread::sleep(Duration::from_millis(10));
            }
            path.exists()
        })
    })
    .await
    .unwrap();
    assert!(appeared, "the fake bridge never got session/new");
}
