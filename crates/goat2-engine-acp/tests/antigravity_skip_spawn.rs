//! Proves that background auto-refresh probes (`skip_heavy_spawn: true`) never launch the
//! heavy Antigravity ACP bundle when an account has not been observed yet, while explicit
//! `refresh_models: true` (e.g. after binary drift or user Refresh) still starts catalog discovery.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::ProviderInstanceId;
use goat2_engine_acp::AcpEngineFactory;
use goat2_engine_acp::agents::antigravity::{
    Antigravity, AntigravityInstallation, AntigravityLaunch,
};
use goat2_engine_acp::agents::antigravity_auth::AntigravityProfile;
use goat2_engine_acp::probe::ProbeConfig;
use goat2_engine_api::{EngineFactory, LaunchSpec, ProbeOptions, ProviderTarget};

const MOCK: &str = env!("CARGO_BIN_EXE_goat2-acp-mock-agent");
const GUARD: std::time::Duration = std::time::Duration::from_secs(20);

fn write_script(path: &std::path::Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn skip_heavy_spawn_prevents_bundle_start_until_refresh_models() {
    let dir = tempfile::tempdir().unwrap();
    let starts = dir.path().join("starts");
    let runtime = dir.path().join("counted-runtime");
    write_script(
        &runtime,
        &format!(
            "#!/bin/sh\necho start >> '{}'\nexec '{MOCK}' \"$@\"\n",
            starts.display()
        ),
    );

    let mut vars = BTreeMap::new();
    vars.insert("GOAT_ACP_ANTIGRAVITY".into(), "1".into());
    let flavor = Antigravity {
        launch: Some(AntigravityLaunch {
            installation: AntigravityInstallation::external(runtime),
            profile: AntigravityProfile::new(&dir.path().join("profile"), "true".into()),
            runtime_temp_directory: None,
            base_env: Some(Default::default()),
        }),
        ..Default::default()
    };
    let changed = Arc::new(tokio::sync::Notify::new());
    let changed_tx = Arc::clone(&changed);
    flavor
        .accounts
        .on_change(Arc::new(move |_| changed_tx.notify_one()));
    let factory = AcpEngineFactory::new(Arc::new(flavor)).with_probe_config(ProbeConfig {
        cwd: Some(dir.path().to_path_buf()),
        launch: Some(LaunchSpec {
            binary: None,
            args: Vec::new(),
            env: vars,
        }),
        ..Default::default()
    });

    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("antigravity"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };

    // Background probe with skip_heavy_spawn=true must NOT spawn any Antigravity process
    // across BOTH `probe_instance_with` and the host's `probe_instance_full` path (no preflight,
    // no login --status, no catalog bundle, no /usage).
    let skipped = factory
        .probe_instance_with(
            &target,
            &ProbeOptions::default().with_skip_heavy_spawn(true),
        )
        .await
        .unwrap();
    assert!(skipped.installed);
    assert!(
        !starts.exists(),
        "skip_heavy_spawn probe_instance_with must never spawn Antigravity"
    );

    let full_skipped = factory
        .probe_instance_full(
            &target,
            &ProbeOptions::default().with_skip_heavy_spawn(true),
        )
        .await
        .unwrap();
    assert!(full_skipped.probe.installed);
    assert!(
        !starts.exists(),
        "skip_heavy_spawn probe_instance_full must never spawn Antigravity"
    );

    // Explicit refresh_models=true (e.g. binary drift or user Refresh) DOES start the catalog check.
    let notified = changed.notified();
    tokio::pin!(notified);
    notified.as_mut().enable();
    let _ = factory
        .probe_instance_with(&target, &ProbeOptions::default().with_refresh_models(true))
        .await
        .unwrap();
    tokio::time::timeout(GUARD, notified)
        .await
        .expect("refresh_models catalog check completes");
    let count = std::fs::read_to_string(&starts)
        .unwrap_or_default()
        .lines()
        .count();
    assert_eq!(count, 1, "exactly one bundle start after refresh_models");
}
