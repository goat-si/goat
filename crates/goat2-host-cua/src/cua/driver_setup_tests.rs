use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;

use super::*;
use crate::cua::provision::{ProvisionSource, WINDOWS_REQUIRED_ENTRIES};

/// Counts downloads and fails every one, so a test sees whether the verified installer ran
/// without touching the network.
#[derive(Default)]
struct CountingOps {
    downloads: AtomicUsize,
}

#[async_trait]
impl ProvisionOps for CountingOps {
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

/// A server archive layout: `<prefix>/goat2-host` beside `runtime-manifest.json`.
fn server_archive(root: &Path, exe_name: &str) -> PathBuf {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("runtime-manifest.json"), b"{}").unwrap();
    let exe = root.join(exe_name);
    std::fs::write(&exe, b"host").unwrap();
    exe
}

#[test]
fn classify_names_each_platform_and_install_kind() {
    let dir = tempfile::tempdir().unwrap();
    let mac_server = server_archive(&dir.path().join("mac"), "goat2-host");
    let win_server = server_archive(&dir.path().join("win"), "goat2-host.exe");
    let mac_app = Path::new("/Applications/GOAT 2.app/Contents/MacOS/goat2-host");
    let bare = Path::new("/home/me/.cargo/bin/goat2-host");
    use TargetPlatform as P;

    let cases: &[(Option<&Path>, Option<P>, DriverMissingCause)] = &[
        (None, Some(P::LinuxX86_64), DriverMissingCause::Unknown),
        (Some(bare), None, DriverMissingCause::UnsupportedPlatform),
        (
            Some(mac_app),
            Some(P::DarwinUniversal),
            DriverMissingCause::AppHelperMissing,
        ),
        // The Mac mini of #4145: a launchd server from the server archive.
        (
            Some(&mac_server),
            Some(P::DarwinUniversal),
            DriverMissingCause::MacOutsideApp,
        ),
        (
            Some(bare),
            Some(P::DarwinUniversal),
            DriverMissingCause::MacOutsideApp,
        ),
        (
            Some(&win_server),
            Some(P::WindowsX86_64),
            DriverMissingCause::BundledDriverIncomplete,
        ),
        (
            Some(&win_server),
            Some(P::WindowsArm64),
            DriverMissingCause::BundledDriverIncomplete,
        ),
        (
            Some(bare),
            Some(P::WindowsX86_64),
            DriverMissingCause::NotInstalled,
        ),
        (
            Some(bare),
            Some(P::LinuxX86_64),
            DriverMissingCause::NotInstalled,
        ),
        (
            Some(&mac_server),
            Some(P::LinuxArm64),
            DriverMissingCause::NotInstalled,
        ),
    ];
    for (exe, platform, want) in cases {
        assert_eq!(
            DriverMissingCause::classify(*exe, *platform),
            *want,
            "{exe:?} on {platform:?}"
        );
    }
    assert_eq!(
        DriverMissingCause::for_this_host(false),
        DriverMissingCause::Unknown
    );

    // A packaged Linux server omits the driver (verified install); one that carries a broken
    // driver entry is an incomplete bundle, refused fail closed before any cache or download.
    let linux_server = server_archive(&dir.path().join("linux"), "goat2-host");
    assert_eq!(
        DriverMissingCause::classify(Some(&linux_server), Some(P::LinuxX86_64)),
        DriverMissingCause::NotInstalled
    );
    std::fs::write(dir.path().join("linux").join("cua-driver"), b"corrupt").unwrap();
    assert_eq!(
        DriverMissingCause::classify(Some(&linux_server), Some(P::LinuxX86_64)),
        DriverMissingCause::BundledDriverIncomplete
    );
}

#[test]
fn every_cause_keeps_the_code_and_has_its_own_honest_next_step() {
    let all = [
        DriverMissingCause::UnsupportedPlatform,
        DriverMissingCause::AppHelperMissing,
        DriverMissingCause::MacOutsideApp,
        DriverMissingCause::BundledDriverIncomplete,
        DriverMissingCause::NotInstalled,
        DriverMissingCause::Unknown,
    ];
    let mut steps = std::collections::BTreeSet::new();
    let mut names = std::collections::BTreeSet::new();
    for cause in all {
        assert!(
            steps.insert(cause.next_step()),
            "{cause:?} repeats a next step"
        );
        assert!(names.insert(cause.as_str()));
        assert!(!cause.message().is_empty());
        // No cause points a person at an environment override: packaged hosts ignore them.
        assert!(!cause.next_step().contains("GOAT2_CUA_"), "{cause:?}");
    }
    // Only the causes the verified installer can fix name it; macOS never promises it.
    assert!(
        DriverMissingCause::NotInstalled
            .next_step()
            .contains(INSTALL_DRIVER_COMMAND)
    );
    assert!(
        DriverMissingCause::NotInstalled
            .next_step()
            .contains("does not turn computer use on")
    );
    for cause in [
        DriverMissingCause::MacOutsideApp,
        DriverMissingCause::AppHelperMissing,
        DriverMissingCause::BundledDriverIncomplete,
        DriverMissingCause::UnsupportedPlatform,
    ] {
        assert!(
            !cause.next_step().contains(INSTALL_DRIVER_COMMAND),
            "{cause:?}"
        );
    }
    // The generic text stays only for engines with nothing to judge by.
    assert_eq!(
        DriverMissingCause::Unknown.next_step(),
        "Install a GOAT 2 build that includes computer use."
    );
}

#[tokio::test]
async fn install_refuses_macos_and_unknown_platforms_without_downloading() {
    let dir = tempfile::tempdir().unwrap();
    let mac_server = server_archive(&dir.path().join("prefix"), "goat2-host");
    let ops = CountingOps::default();

    let mac = install_pinned_driver(
        dir.path(),
        Some(&mac_server),
        Some(TargetPlatform::DarwinUniversal),
        &ops,
    )
    .await
    .unwrap_err();
    assert_eq!(
        mac,
        DriverInstallError::Unsupported(DriverMissingCause::MacOutsideApp)
    );
    assert_eq!(
        mac.next_step(),
        DriverMissingCause::MacOutsideApp.next_step()
    );

    let none = install_pinned_driver(dir.path(), None, None, &ops)
        .await
        .unwrap_err();
    assert_eq!(
        none,
        DriverInstallError::Unsupported(DriverMissingCause::UnsupportedPlatform)
    );
    // Windows without a goat2-host beside the CLI: the host's package is unknown, so nothing
    // is downloaded that a packaged host would refuse to use.
    let unknown_host =
        install_pinned_driver(dir.path(), None, Some(TargetPlatform::WindowsX86_64), &ops)
            .await
            .unwrap_err();
    assert_eq!(unknown_host, DriverInstallError::HostNotFound);
    assert_eq!(ops.downloads.load(Ordering::SeqCst), 0);
    assert!(!dir.path().join("cua-driver").exists());
}

#[test]
fn safe_summaries_never_carry_paths_or_raw_tool_output() {
    let secret = "/Users/secret/.goat2/cua-driver/goat2-host";
    let failures = [
        ProvisionError::PackagedDriverUnavailable(format!("expected beside {secret}")),
        ProvisionError::NotProvisioned(secret.into()),
        ProvisionError::InvalidUrl(secret.into()),
        ProvisionError::DownloadFailed(secret.into()),
        ProvisionError::DownloadTooLarge { max_bytes: 1 },
        ProvisionError::Sha256Mismatch {
            expected: secret.into(),
            actual: secret.into(),
        },
        ProvisionError::UnsafeArchiveEntry(secret.into()),
        ProvisionError::ExtractFailed(secret.into()),
        ProvisionError::MissingCompanion {
            rel_path: secret.into(),
        },
        ProvisionError::VersionMismatch {
            expected: secret.into(),
            actual: secret.into(),
        },
        ProvisionError::LockFailed(secret.into()),
        ProvisionError::Io(secret.into()),
    ];
    for failure in failures {
        let err = DriverInstallError::Failed(failure);
        assert!(!err.safe_summary().contains("secret"), "{err:?}");
        assert!(!err.next_step().contains("secret"), "{err:?}");
        assert!(!err.safe_summary().is_empty());
    }
    assert!(!DriverInstallError::HostNotFound.safe_summary().is_empty());
}

#[tokio::test]
async fn install_on_linux_server_runs_the_verified_installer_and_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let linux_server = server_archive(&dir.path().join("prefix"), "goat2-host");
    let ops = CountingOps::default();

    let err = install_pinned_driver(
        &data,
        Some(&linux_server),
        Some(TargetPlatform::LinuxX86_64),
        &ops,
    )
    .await
    .unwrap_err();
    // The packaged Linux server took the opt-in pinned download (it was asked for explicitly),
    // and a failed download leaves no driver behind.
    assert_eq!(ops.downloads.load(Ordering::SeqCst), 1);
    assert!(matches!(
        err,
        DriverInstallError::Failed(ProvisionError::DownloadFailed(_))
    ));
    assert!(err.next_step().contains("github.com"));
    assert!(
        !crate::cua::provision::cache_dir_for(&data, TargetPlatform::LinuxX86_64)
            .join("cua-driver")
            .exists()
    );
}

#[tokio::test]
async fn install_on_packaged_windows_verifies_the_bundle_and_never_downloads() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let prefix = dir.path().join("prefix");
    let win_server = server_archive(&prefix, "goat2-host.exe");
    let ops = CountingOps::default();

    let missing = install_pinned_driver(
        &data,
        Some(&win_server),
        Some(TargetPlatform::WindowsX86_64),
        &ops,
    )
    .await
    .unwrap_err();
    assert!(matches!(
        missing,
        DriverInstallError::Failed(ProvisionError::PackagedDriverUnavailable(_))
    ));
    assert_eq!(
        missing.next_step(),
        DriverMissingCause::BundledDriverIncomplete.next_step()
    );

    for entry in WINDOWS_REQUIRED_ENTRIES {
        std::fs::write(prefix.join(entry), b"bin").unwrap();
    }
    let bundled = install_pinned_driver(
        &data,
        Some(&win_server),
        Some(TargetPlatform::WindowsX86_64),
        &ops,
    )
    .await
    .unwrap();
    assert_eq!(bundled.source, ProvisionSource::Bundled);
    assert_eq!(ops.downloads.load(Ordering::SeqCst), 0);
}
