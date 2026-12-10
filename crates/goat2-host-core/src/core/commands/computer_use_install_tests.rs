//! Settings > Computer use > Install driver (`computer_use_install_driver`): the answer for each
//! install result, and a real host that installs with an offline provisioner and never turns
//! computer use on.

#[cfg(target_os = "linux")]
use std::path::Path;
use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::Arc;
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(target_os = "linux")]
use std::time::Duration;

use crate::cua::driver_setup::{DriverInstallError, DriverMissingCause};
#[cfg(target_os = "linux")]
use crate::cua::provision::ProvisionOps;
use crate::cua::provision::{ProvisionError, ProvisionSource, ProvisionedDriver, TargetPlatform};

// The two real-host tests (and the provisioners below) run on Linux only: the platform with a downloadable
// driver and no bundled one.
#[cfg(target_os = "linux")]
use super::*;

#[test]
fn an_installed_driver_answers_its_pinned_version_and_source() {
    for (source, wire) in [
        (ProvisionSource::AutoInstalled, "installed"),
        (ProvisionSource::VerifiedCache, "verified_cache"),
        (ProvisionSource::Bundled, "bundled"),
        (ProvisionSource::BundledMaterialized, "bundled_materialized"),
    ] {
        let value = super::super::computer_use::driver_install_outcome(Ok(ProvisionedDriver {
            executable: PathBuf::from("/home/me/.goat2/cua-driver/x/cua-driver"),
            root_dir: PathBuf::from("/home/me/.goat2/cua-driver/x"),
            source,
            platform: TargetPlatform::LinuxX86_64,
        }))
        .expect("installed");
        let json = serde_json::to_value(&value).unwrap();
        assert_eq!(
            json["computerUseDriverInstall"],
            serde_json::json!({"driverVersion": crate::cua::pin::DRIVER_VERSION, "source": wire})
        );
        assert!(!json.to_string().contains("/home/me"), "{json}");
    }
}

#[test]
fn a_host_that_cannot_install_refuses_as_not_available_and_passes() {
    for err in [
        DriverInstallError::Unsupported(DriverMissingCause::MacOutsideApp),
        DriverInstallError::Unsupported(DriverMissingCause::UnsupportedPlatform),
        DriverInstallError::HostNotFound,
    ] {
        let refused = super::super::computer_use::driver_install_outcome(Err(err.clone()))
            .expect_err("refused");
        assert_eq!(refused.error.reason, "not_available", "{err:?}");
        assert!(refused.passing, "{err:?}: a retry runs again");
        assert!(refused.error.message.contains(err.next_step()), "{err:?}");
    }
}

#[test]
fn a_failed_install_is_retryable_and_never_leaks_paths_or_hashes() {
    for detail in [
        ProvisionError::Sha256Mismatch {
            expected: "aaaa".repeat(16),
            actual: "bbbb".repeat(16),
        },
        ProvisionError::DownloadFailed("connect /home/me/.goat2 refused".into()),
        ProvisionError::Io("rename /home/me/.goat2/cua-driver failed".into()),
    ] {
        let refused = super::super::computer_use::driver_install_outcome(Err(
            DriverInstallError::Failed(detail.clone()),
        ))
        .expect_err("refused");
        assert_eq!(refused.error.reason, "computer_use_driver_install_failed");
        assert!(refused.error.retryable);
        assert!(refused.passing);
        let msg = &refused.error.message;
        assert!(
            !msg.contains("/home/me") && !msg.contains("aaaa") && !msg.contains("bbbb"),
            "{msg}"
        );
        assert!(msg.contains("select Install driver again"), "{msg}");
    }
}

/// Fails every download (offline) and counts the attempts.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct OfflineOps {
    downloads: AtomicUsize,
}

#[cfg(target_os = "linux")]
#[async_trait::async_trait]
impl ProvisionOps for OfflineOps {
    async fn download_to_file(
        &self,
        url: &str,
        _dest_file: &Path,
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<String, ProvisionError> {
        crate::cua::provision::validate_https_url(url)?;
        self.downloads.fetch_add(1, Ordering::SeqCst);
        Err(ProvisionError::DownloadFailed("offline in tests".into()))
    }

    async fn read_driver_version(&self, _driver_exe: &Path) -> Result<String, ProvisionError> {
        Ok(format!("cua-driver {}", crate::cua::pin::DRIVER_VERSION))
    }
}

/// Linux (the platform with a downloadable driver and no bundled one): the command reaches the
/// verified installer through the host's provisioner, a failure is answered with its typed
/// reason, a repeat with the same key installs again (never a replayed failure), and computer
/// use stays off.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn install_runs_the_verified_installer_and_never_turns_computer_use_on() {
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let ops = Arc::new(OfflineOps::default());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_driver_provision_ops = Some(ops.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::default()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let frame = |v: serde_json::Value| serde_json::from_value::<Command>(v).unwrap();
    crate::api::WsHost::command(
        &host,
        frame(serde_json::json!({"type":"update_settings","reqId":"s","clientRequestId":"off","computerUseEnabled":false})),
    )
    .await
    .unwrap();

    for attempt in 1..=2 {
        let err = crate::api::WsHost::command(
            &host,
            frame(serde_json::json!({"type":"computer_use_install_driver","reqId":"i","clientRequestId":"install-1"})),
        )
        .await
        .expect_err("offline install fails");
        assert_eq!(err.reason, "computer_use_driver_install_failed", "{err:?}");
        assert!(err.retryable);
        assert_eq!(
            ops.downloads.load(Ordering::SeqCst),
            attempt,
            "the installer ran again"
        );
    }
    assert!(
        !host.inner.settings.get().computer_use_enabled,
        "installing a driver never turns computer use on"
    );
    assert!(
        !crate::cua::provision::cache_dir_for(dir.path(), TargetPlatform::current().unwrap())
            .join(TargetPlatform::current().unwrap().driver_file_name())
            .exists(),
        "a failed install leaves no driver behind"
    );
}

/// Holds each download until released, and says when one started.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct HeldOps {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

#[cfg(target_os = "linux")]
#[async_trait::async_trait]
impl ProvisionOps for HeldOps {
    async fn download_to_file(
        &self,
        _url: &str,
        _dest_file: &Path,
        _max_bytes: u64,
        _timeout: Duration,
    ) -> Result<String, ProvisionError> {
        self.started.notify_one();
        self.release.notified().await;
        Err(ProvisionError::DownloadFailed("offline in tests".into()))
    }

    async fn read_driver_version(&self, _driver_exe: &Path) -> Result<String, ProvisionError> {
        Ok(format!("cua-driver {}", crate::cua::pin::DRIVER_VERSION))
    }
}

/// Review P1: a download can take minutes, so the install never holds the host's command lock:
/// a settings change and a computer use stop answer while it waits.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_slow_install_never_blocks_other_commands() {
    use crate::core::HostOptions;
    use crate::engine::fake::FakeEngine;
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let ops = Arc::new(HeldOps::default());
    let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    opts.cua_driver_provision_ops = Some(ops.clone());
    let host = Host::open(
        opts,
        Arc::new(store),
        Arc::new(FakeEngine::default()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();
    let frame = |v: serde_json::Value| serde_json::from_value::<Command>(v).unwrap();

    let install_host = host.clone();
    let install = tokio::spawn(async move {
        crate::api::WsHost::command(
            &install_host,
            frame(serde_json::json!({"type":"computer_use_install_driver","reqId":"i","clientRequestId":"slow-install"})),
        )
        .await
    });
    // The download has started (bounded wait) before the other commands are timed.
    tokio::time::timeout(Duration::from_secs(10), ops.started.notified())
        .await
        .expect("the install reached its download");

    for (key, body) in [
        (
            "other-1",
            serde_json::json!({"type":"update_settings","reqId":"s","clientRequestId":"other-1","computerUseEnabled":false}),
        ),
        (
            "other-2",
            serde_json::json!({"type":"stop_computer_use","reqId":"t","clientRequestId":"other-2"}),
        ),
    ] {
        let answered = tokio::time::timeout(
            Duration::from_secs(5),
            crate::api::WsHost::command(&host, frame(body)),
        )
        .await;
        assert!(answered.is_ok(), "{key} waited behind the install");
    }

    ops.release.notify_one();
    let err = tokio::time::timeout(Duration::from_secs(10), install)
        .await
        .expect("install finished")
        .unwrap()
        .expect_err("offline install fails");
    assert_eq!(err.reason, "computer_use_driver_install_failed");
}
